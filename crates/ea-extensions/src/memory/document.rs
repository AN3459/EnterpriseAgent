//! MEMORY.md is an editable projection of the same rows used by recall.
//! Only the exact owner/bot pair participates in the private section.
use super::*;
use rusqlite::TransactionBehavior;

pub struct MemoryDocument {
    pub records: Vec<MemoryRecord>,
    pub summary: String,
    pub version: u64,
    pub updated_at_ms: i64,
}

pub struct DocumentEdit<'a> {
    pub agent: &'a str,
    pub actor: &'a str,
    pub expected_version: Option<u64>,
    pub summary: &'a str,
    pub entries: &'a [ParsedMemoryEntry],
    /// None for shared documents and older clients editing only the agent section.
    pub private_entries: Option<&'a [ParsedMemoryEntry]>,
}

/// Track edits, including deletion of the last fact, without ever copying
/// private text into a shared summary or changing another user's version.
pub(super) fn migrate(c: &Connection) -> anyhow::Result<()> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS memory_document_versions(
        scope TEXT PRIMARY KEY, version INTEGER NOT NULL, changed_at_ms INTEGER NOT NULL
    );",
    )?;
    for (event, row) in [("insert", "new"), ("update", "new"), ("delete", "old")] {
        c.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS memory_document_{event}
            AFTER {event} ON memories WHEN {row}.scope IN ('agent','user') BEGIN
            INSERT INTO memory_document_versions VALUES({row}.workspace_cwd,1,
                CAST((julianday('now')-2440587.5)*86400000 AS INTEGER))
            ON CONFLICT(scope) DO UPDATE SET version=version+1,changed_at_ms=excluded.changed_at_ms;
            END;"
        ))?;
    }
    Ok(())
}

fn load(c: &Connection, agent: &str, owner: Option<&str>) -> anyhow::Result<MemoryDocument> {
    let private = owner.map(|id| format!("user:{id}:{agent}"));
    let (version, mut updated, mut summary, model) = c
        .query_row(
            "SELECT memory_version, generated_at_ms, prose, summary_model
         FROM agent_memory_summaries WHERE agent_id=?",
            [agent],
            |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?
        .unwrap_or((1, 0, String::new(), String::new()));
    if model == "invalidated" || model.is_empty() || is_placeholder_summary(&summary) {
        summary = MemoryStore::render_deterministic_summary_on(c, agent)?;
    }
    let (fact_version, fact_time) = c
        .query_row(
            "SELECT COALESCE(SUM(version),0),COALESCE(MAX(changed_at_ms),0) FROM memory_document_versions WHERE scope IN (?,?)",
            params![format!("agent:{agent}"), private],
            |r| Ok((r.get::<_, u64>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    // A document can be edited as a whole. A recall/search limit here would
    // silently delete the tail on the next save.
    let mut stmt = c.prepare(&format!("SELECT {MEMORY_COLUMNS} FROM memories
        WHERE (expires_at_ms IS NULL OR expires_at_ms>unixepoch('subsec')*1000) AND agent_id=?1 AND (scope='agent' OR (scope='user' AND author_id=?2 AND workspace_cwd=?3))
        ORDER BY updated_at_ms DESC,id"))?;
    let records = stmt
        .query_map(params![agent, owner, private], map_mem_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    updated = updated.max(fact_time).max(
        records
            .iter()
            .map(|r| r.updated_at_ms)
            .max()
            .unwrap_or_default(),
    );
    Ok(MemoryDocument {
        records,
        summary,
        version: version + fact_version,
        updated_at_ms: updated,
    })
}

impl MemoryStore {
    pub fn memory_document(
        &self,
        agent: &str,
        owner: Option<&str>,
    ) -> anyhow::Result<MemoryDocument> {
        self.expire_rules(agent)?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let doc = load(&tx, agent, owner)?;
        tx.commit()?;
        Ok(doc)
    }

    /// Apply a single lesson against the exact snapshot used for classification.
    /// A stale decision cannot undo a later edit or resurrect a deleted rule.
    pub fn commit_coaching(
        &self,
        agent: &str,
        actor: &str,
        expected_version: u64,
        key: &str,
        content: &str,
        revise: bool,
    ) -> anyhow::Result<PreferenceResult> {
        self.commit_coaching_with_ttl(agent, actor, expected_version, key, content, revise, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn commit_coaching_with_ttl(
        &self,
        agent: &str,
        actor: &str,
        expected_version: u64,
        key: &str,
        content: &str,
        revise: bool,
        ttl_days: Option<u16>,
    ) -> anyhow::Result<PreferenceResult> {
        self.expire_rules(agent)?;
        use PreferenceResult::*;
        anyhow::ensure!(!agent.is_empty() && !actor.is_empty() && !key.is_empty());
        anyhow::ensure!(
            !content.is_empty()
                && !contains_credential_pattern(content)
                && !contains_credential_pattern(key)
        );
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let before = load(&tx, agent, None)?;
        if before.version != expected_version {
            return Ok(Skipped);
        }
        let manual: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_memory_summaries WHERE agent_id=? AND summary_model='markdown')",
            [agent], |row| row.get(0))?;
        let now = now_ms();
        let expires = lifecycle::expiry(content, ttl_days, now)?;
        let outcome = if let Some(r) = before.records.iter().find(|r| r.key == key) {
            if !r.tags.iter().any(|t| t == "admin_coaching") {
                return Ok(Skipped);
            }
            let old_expiry: Option<i64> = tx.query_row(
                "SELECT expires_at_ms FROM memories WHERE id=?",
                [&r.id],
                |r| r.get(0),
            )?;
            if r.content == content && old_expiry.is_some() == expires.is_some() {
                return Ok(Unchanged(r.id.clone()));
            }
            if !revise {
                return Ok(Skipped);
            }
            tx.execute(
                "UPDATE memories SET content=?,author_id=?,updated_at_ms=?,expires_at_ms=? WHERE id=?",
                params![content, actor, now.max(r.updated_at_ms + 1), expires, r.id],
            )?;
            Updated(r.id.clone())
        } else {
            if revise {
                return Ok(Skipped);
            }
            let id = format!("mem_{}", Uuid::new_v4());
            tx.execute("INSERT INTO memories (id,scope,workspace_cwd,agent_id,author_id,key,content,tags_json,updated_at_ms,tier,learned_at_ms,expires_at_ms)
                        VALUES (?1,'agent',?2,?3,?4,?5,?6,?7,?8,'profile',?8,?9)",
                params![id, format!("agent:{agent}"), agent, actor, key, content, r#"["admin_coaching"]"#, now,expires])?;
            Created(id)
        };
        if manual
            && !before
                .records
                .iter()
                .any(|r| r.key == key && before.summary.contains(&r.content))
        {
            Self::write_team_context_summary(&tx, agent, &before.summary, "markdown", now)?;
        } else {
            let prose = Self::render_deterministic_summary_on(&tx, agent)?;
            Self::write_team_context_summary(&tx, agent, &prose, "deterministic-v1", now)?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// Check the version and apply both sections in one SQLite transaction.
    /// None means that another writer changed the document.
    pub fn sync_memory_document(
        &self,
        edit: DocumentEdit<'_>,
    ) -> anyhow::Result<Option<MemoryDocument>> {
        let DocumentEdit {
            agent,
            actor,
            expected_version,
            summary,
            entries,
            private_entries,
        } = edit;
        self.expire_rules(agent)?;
        anyhow::ensure!(!agent.is_empty() && !actor.is_empty());
        anyhow::ensure!(
            !contains_credential_pattern(summary),
            "credential-like summary"
        );
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let owner = private_entries.map(|_| actor);
        let before = load(&tx, agent, owner)?;
        if expected_version.is_some_and(|v| v != before.version) {
            return Ok(None);
        }
        let now = now_ms();
        let mut agent_changed = false;
        for (scope, items) in [
            (MemoryScope::Agent, Some(entries)),
            (MemoryScope::User, private_entries),
        ] {
            let Some(items) = items else { continue };
            let mut old = before
                .records
                .iter()
                .filter(|r| r.scope == scope)
                .map(|r| (r.key.as_str(), r))
                .collect::<BTreeMap<_, _>>();
            let mut seen = std::collections::HashSet::new();
            let private = scope == MemoryScope::User;
            let ws = if private {
                format!("user:{actor}:{agent}")
            } else {
                format!("agent:{agent}")
            };
            for item in items {
                anyhow::ensure!(
                    !item.key.is_empty()
                        && !item.content.is_empty()
                        && seen.insert(&item.key)
                        && !contains_credential_pattern(&item.key)
                        && !contains_credential_pattern(&item.content),
                    "invalid or credential-like memory"
                );
                if let Some(r) = old.remove(item.key.as_str()) {
                    let tier = if private
                        || (r.tier == MemoryTier::Journal && item.tier == MemoryTier::Log)
                    {
                        r.tier
                    } else {
                        item.tier
                    };
                    if r.content == item.content && tier == r.tier {
                        continue;
                    }
                    if private && expected_version.is_none() {
                        return Ok(None);
                    }
                    tx.execute("UPDATE memories SET content=?,tier=?,updated_at_ms=?,author_id=? WHERE id=?",
                        params![item.content,tier_str(tier),now.max(r.updated_at_ms+1),actor,r.id])?;
                } else {
                    if private && expected_version.is_none() {
                        return Ok(None);
                    }
                    tx.execute("INSERT INTO memories(id,scope,workspace_cwd,agent_id,author_id,key,content,tags_json,updated_at_ms,tier,learned_at_ms)
                        VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                        params![format!("mem_{}",Uuid::new_v4()),scope_str(scope),ws,agent,actor,item.key,item.content,
                            serde_json::to_string(&item.tags)?,now,tier_str(item.tier),now])?;
                }
                agent_changed |= !private;
            }
            for r in old.values() {
                if private && expected_version.is_none() {
                    return Ok(None);
                }
                tx.execute("DELETE FROM memories WHERE id=?", [&r.id])?;
                agent_changed |= !private;
            }
        }
        if agent_changed || summary.trim() != before.summary.trim() {
            // Existing empty documents start at v1 even before their first
            // summary row exists. A first summary-only edit must advance it.
            tx.execute("INSERT OR IGNORE INTO agent_memory_summaries
                (agent_id,memory_version,generated_at_ms,prose,summary_model) VALUES(?,1,?,'','deterministic-v1')",
                params![agent,now])?;
            let generated = tx
                .query_row(
                    "SELECT summary_model FROM agent_memory_summaries WHERE agent_id=?",
                    [agent],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .is_none_or(|m| m == "deterministic-v1" || m == "invalidated");
            let withdrawn = before.records.iter().any(|r| {
                r.scope == MemoryScope::Agent
                    && (r.tags.iter().any(|tag| tag == "admin_coaching")
                        || agent.starts_with("group_boro:"))
                    && !entries
                        .iter()
                        .any(|item| item.key == r.key && item.content == r.content)
            });
            let (prose, model) = if withdrawn
                || is_placeholder_summary(summary)
                || (generated && summary.trim() == before.summary.trim())
            {
                (
                    Self::render_deterministic_summary_on(&tx, agent)?,
                    "deterministic-v1",
                )
            } else {
                (summary.trim().to_owned(), "markdown")
            };
            Self::write_team_context_summary(&tx, agent, &prose, model, now)?;
        }
        let doc = load(&tx, agent, owner)?;
        tx.commit()?;
        Ok(Some(doc))
    }
}

#[test]
fn document_preserves_full_scope_and_rolls_back_both_sections() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.db");
    let store = MemoryStore::open(&path).unwrap();
    let entries = (0..312)
        .map(|n| ParsedMemoryEntry {
            key: format!("policy_{n}"),
            content: format!("rule {n}"),
            tier: MemoryTier::Profile,
            tags: vec!["template".into()],
        })
        .collect::<Vec<_>>();
    let edit = |expected_version| DocumentEdit {
        agent: "personal",
        actor: "alice",
        expected_version,
        summary: "Hand-written summary",
        entries: &entries,
        private_entries: Some(&[]),
    };
    let before = store.memory_document("personal", Some("alice")).unwrap();
    let full = store
        .sync_memory_document(edit(Some(before.version)))
        .unwrap()
        .unwrap();
    assert_eq!(full.records.len(), 312);
    assert!(full.version > before.version);
    drop(store);
    let store = MemoryStore::open(&path).unwrap();
    let again = store
        .sync_memory_document(edit(Some(full.version)))
        .unwrap()
        .unwrap();
    assert_eq!(again.version, full.version);
    assert_eq!(again.records, full.records);
    let bad = ParsedMemoryEntry {
        content: "sk-0123456789abcdefghijkl".into(),
        ..entries[0].clone()
    };
    assert!(
        store
            .sync_memory_document(DocumentEdit {
                entries: &[],
                private_entries: Some(&[bad]),
                ..edit(Some(full.version))
            })
            .is_err()
    );
    let after = store.memory_document("personal", Some("alice")).unwrap();
    assert_eq!(full.records, after.records);
    assert_eq!(full.version, after.version);
    assert_eq!(after.summary, "Hand-written summary");
}

#[test]
fn coaching_preserves_manual_content_and_rejects_stale_changes() {
    use PreferenceResult::*;
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::open(&dir.path().join("memory.db")).unwrap();
    let bot = "oss";
    store
        .upsert_with_agent(
            MemoryScope::Agent,
            None,
            Some(bot),
            Some("admin"),
            "manual",
            "Template",
            vec![],
        )
        .unwrap();
    store
        .upsert_team_context_summary(bot, "Manual summary", "markdown")
        .unwrap();
    let doc = || store.memory_document(bot, None).unwrap();
    let write = |version, key, text, revise| {
        store
            .commit_coaching(bot, "alice", version, key, text, revise)
            .unwrap()
    };
    let initial = doc().version;
    assert_eq!(write(initial, "manual", "change", true), Skipped);
    let Created(id) = write(initial, "rule", "First rule", false) else {
        panic!()
    };
    let v = doc().version;
    assert_eq!(write(v, "rule", "First rule", false), Unchanged(id.clone()));
    assert_eq!(doc().version, v);
    assert_eq!(write(initial, "rule", "stale", true), Skipped);
    assert_eq!(write(v, "rule", "New rule", true), Updated(id.clone()));
    assert_eq!(doc().summary, "Manual summary");
    let latest = doc().version;
    store.delete(&id).unwrap();
    assert_eq!(write(latest, "rule", "stale", true), Skipped);
    assert_eq!(write(doc().version, "rule", "stale", true), Skipped);
    assert_eq!(doc().records.len(), 1);
    assert_eq!(doc().records[0].content, "Template");
}

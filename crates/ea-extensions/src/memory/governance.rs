use super::*;
use serde_json::{Value, json};

pub(super) fn migrate(c: &Connection) -> anyhow::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS memory_isolation AS SELECT * FROM memories WHERE 0;
 CREATE UNIQUE INDEX IF NOT EXISTS isolated_id ON memory_isolation(id);
 CREATE TABLE IF NOT EXISTS memory_sources(scope TEXT,source_kind TEXT,principal_id TEXT,session_id TEXT,client_message_id TEXT,source_revision INTEGER,fact_key TEXT,content_digest TEXT,state TEXT,at_ms INTEGER,PRIMARY KEY(scope,session_id,client_message_id,source_revision,fact_key));
 CREATE TABLE IF NOT EXISTS memory_events(seq INTEGER PRIMARY KEY, fact_id TEXT,actor TEXT,action TEXT,revision TEXT,at_ms INTEGER);
 CREATE TABLE IF NOT EXISTS memory_dirty(agent_id TEXT PRIMARY KEY);
 CREATE TRIGGER IF NOT EXISTS memory_added AFTER INSERT ON memories WHEN new.scope='agent' BEGIN
 INSERT INTO memory_dirty VALUES(new.agent_id) ON CONFLICT DO NOTHING;
 END;
 CREATE TRIGGER IF NOT EXISTS memory_summary_written AFTER UPDATE ON agent_memory_summaries BEGIN
 DELETE FROM memory_dirty WHERE agent_id=new.agent_id;
 END;
 CREATE TRIGGER IF NOT EXISTS memory_summary_created AFTER INSERT ON agent_memory_summaries BEGIN
 DELETE FROM memory_dirty WHERE agent_id=new.agent_id;
 END;
 CREATE TRIGGER IF NOT EXISTS memory_removed AFTER DELETE ON memories BEGIN
 INSERT INTO memory_events(fact_id,actor,action,revision,at_ms) VALUES(old.id,'','removed',old.updated_at_ms,unixepoch()*1000);
 UPDATE agent_memory_summaries SET prose='',summary_model='invalidated' WHERE old.scope='agent' AND agent_id=old.agent_id;
 END;
 CREATE TRIGGER IF NOT EXISTS memory_replaced AFTER UPDATE OF content ON memories WHEN old.content<>new.content BEGIN
 UPDATE agent_memory_summaries SET prose='',summary_model='invalidated' WHERE old.scope='agent' AND agent_id=old.agent_id;
 END;")?;
    Ok(())
}
fn digest(r: &MemoryRecord) -> anyhow::Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(r)?).to_hex().to_string())
}
fn suspect(r: &MemoryRecord) -> bool {
    r.key.starts_with("flush_")
        || r.content
            .trim_start()
            .starts_with("## Brief decision context")
        || r.content.contains("<context_summary>")
}
impl MemoryStore {
    /// Return metadata only. Preview never constructs or refreshes a derived summary.
    pub fn isolation_preview(&self, agent: &str) -> anyhow::Result<Vec<Value>> {
        let c = self.conn.lock();
        let mut out = vec![];
        for (table, isolated) in [("memories", false), ("memory_isolation", true)] {
            let mut stmt=c.prepare(&format!("SELECT {MEMORY_COLUMNS} FROM {table} WHERE scope='agent' AND agent_id=? ORDER BY id"))?;
            for row in stmt.query_map([agent], map_mem_row)? {
                let row = row?;
                if isolated || suspect(&row) {
                    out.push(json!({"id":row.id,"isolated":isolated,"revision":digest(&row)?,"updated_at_ms":row.updated_at_ms,"reason":if row.key.starts_with("flush_"){"legacy_flush"}else{"summary"}}))
                }
            }
        }
        Ok(out)
    }
    /// An exact revision moves atomically between active storage and its recovery copy.
    pub fn isolate_fact(
        &self,
        agent: &str,
        actor: &str,
        id: &str,
        revision: &str,
        restore: bool,
    ) -> anyhow::Result<()> {
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (from, to, action) = if restore {
            ("memory_isolation", "memories", "restore")
        } else {
            ("memories", "memory_isolation", "isolate")
        };
        let row = tx.query_row(
            &format!(
                "SELECT {MEMORY_COLUMNS} FROM {from} WHERE id=? AND scope='agent' AND agent_id=?"
            ),
            params![id, agent],
            map_mem_row,
        )?;
        anyhow::ensure!((restore || suspect(&row)) && digest(&row)? == revision);
        tx.execute(
            &format!(
                "INSERT INTO {to} ({MEMORY_COLUMNS}) SELECT {MEMORY_COLUMNS} FROM {from} WHERE id=?"
            ),
            [id],
        )?;
        tx.execute(&format!("DELETE FROM {from} WHERE id=?"), [id])?;
        tx.execute(
            "INSERT INTO memory_events(fact_id,actor,action,revision,at_ms) VALUES(?,?,?,?,?)",
            params![id, actor, action, revision, now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }
}
#[test]
fn quarantine_revision_and_no_churn() {
    let dir = tempfile::tempdir().unwrap();
    let m = MemoryStore::open(&dir.path().join("test.db")).unwrap();
    let save = |v, t| {
        m.upsert_detailed(
            MemoryScope::Agent,
            None,
            Some("a"),
            Some("admin"),
            "flush_test",
            v,
            vec![],
            MemoryTier::Log,
            t,
        )
        .unwrap()
    };
    let rec = save("old", 1);
    for i in 2..102 {
        assert_eq!(save("old", i).learned_at_ms, 1)
    }
    let first = m.bump_team_context_summary("a").unwrap();
    assert_eq!(
        m.bump_team_context_summary("a").unwrap().memory_version,
        first.memory_version
    );
    let v = m.isolation_preview("a").unwrap();
    assert!(m.isolation_preview("b").unwrap().is_empty());
    let rev = v[0]["revision"].as_str().unwrap();
    assert!(m.isolate_fact("b", "admin", &rec.id, rev, false).is_err());
    m.isolate_fact("a", "admin", &rec.id, rev, false).unwrap();
    assert!(m.format_bootstrap_block_for_agent_strict("a").is_none());
    m.isolate_fact("a", "admin", &rec.id, rev, true).unwrap();
    assert!(
        m.format_bootstrap_block_for_agent_strict("a")
            .unwrap()
            .contains("old")
    );
    save("new", 102);
    assert!(m.isolate_fact("a", "admin", &rec.id, rev, false).is_err());
    assert!(
        !m.format_bootstrap_block_for_agent_strict("a")
            .unwrap()
            .contains("old")
    );
    m.delete(&rec.id).unwrap();
    assert!(m.format_bootstrap_block_for_agent_strict("a").is_none());
}

fn revision(c: &Connection, agent: &str) -> anyhow::Result<String> {
    let mut hash = blake3::Hasher::new();
    let mut stmt = c.prepare(&format!(
        "SELECT {MEMORY_COLUMNS} FROM memories WHERE scope='agent' AND agent_id=? ORDER BY id"
    ))?;
    for rec in stmt.query_map([agent], map_mem_row)? {
        hash.update(digest(&rec?)?.as_bytes());
    }
    let version = c
        .query_row(
            "SELECT memory_version FROM agent_memory_summaries WHERE agent_id=?",
            [agent],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
        .unwrap_or_default();
    hash.update(&version.to_le_bytes());
    Ok(hash.finalize().to_hex().to_string())
}
impl MemoryStore {
    pub fn fact_revision(&self, agent: &str) -> anyhow::Result<String> {
        revision(&self.conn.lock(), agent)
    }
    pub fn commit_dream(
        &self,
        agent: &str,
        expected: &str,
        prose: &str,
        model: &str,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(!contains_credential_pattern(prose));
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        anyhow::ensure!(revision(&tx, agent)? == expected);
        Self::write_team_context_summary(&tx, agent, prose, model, now_ms())?;
        let changed = revision(&tx, agent)? != expected;
        tx.commit()?;
        Ok(changed)
    }
}

impl MemoryStore {
    /// Only explicit private preferences from authenticated, unformatted inputs.
    /// Keep the source key after deletion to suppress delayed/replayed writes.
    pub fn apply_private_preference(
        &self,
        agent: &str,
        principal: &str,
        session: &str,
        message: &str,
        text: &str,
    ) -> anyhow::Result<bool> {
        let input = text.trim().trim_end_matches(['。', '.']);
        let Some((key, content)) = language_preference(input) else {
            return Ok(false);
        };
        anyhow::ensure!([principal, session, message].iter().all(|s| !s.is_empty()));
        let scope = format!(
            "user:{principal}:{}",
            if agent.is_empty() { "*" } else { agent }
        );
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = now_ms();
        let revision = blake3::hash(input.as_bytes()).to_hex().to_string();
        if tx.execute("INSERT OR IGNORE INTO memory_sources(scope,source_kind,principal_id,session_id,client_message_id,source_revision,fact_key,content_digest,state,at_ms)
            VALUES(?1,'human',?2,?3,?4,1,?5,?6,?7,?8)", params![scope,principal,session,message,key,revision,if content.is_some(){"active"}else{"deleted"},now])?==0{return Ok(false)}
        tx.execute("UPDATE memory_sources SET state='superseded' WHERE scope=? AND fact_key=? AND state='active' AND NOT(session_id=? AND client_message_id=?)",params![scope,key,session,message])?;
        let changed = if let Some(value) = content {
            tx.execute("INSERT INTO memories(id,scope,workspace_cwd,agent_id,author_id,key,content,tags_json,updated_at_ms,tier,learned_at_ms)
              VALUES(?1,'user',?2,?3,?4,?5,?6,'[]',?7,'profile',?7) ON CONFLICT(scope,workspace_cwd,key) DO UPDATE SET
              content=excluded.content,updated_at_ms=excluded.updated_at_ms,learned_at_ms=excluded.learned_at_ms
              WHERE memories.author_id=excluded.author_id AND memories.content<>excluded.content",
              params![format!("mem_{}",Uuid::new_v4()),scope,agent,principal,key,value,now])?
        } else {
            tx.execute("DELETE FROM memories WHERE scope='user' AND workspace_cwd=? AND author_id=? AND key=?",params![scope,principal,key])?
        };
        tx.commit()?;
        Ok(changed == 1)
    }
}
#[test]
fn private_preference_source_and_tombstone() {
    let d = tempfile::tempdir().unwrap();
    let m = MemoryStore::open(&d.path().join("test.db")).unwrap();
    let apply = |mid, text| {
        m.apply_private_preference("a", "alice", "s", mid, text)
            .unwrap()
    };
    let list = |who| {
        m.list_for_context_scoped(None, Some("a"), Some(who), 20)
            .unwrap()
    };
    for text in [
        "这次先用日语回复",
        "为什么有必须就会保存？",
        "不要记住这段内容",
        "## 以后给我的周报请用日语",
    ] {
        assert!(!apply("1", text));
    }
    assert!(apply("2", "以后给我的周报请用日语"));
    assert!(list("bob").is_empty());
    assert_eq!(list("alice").len(), 1);
    assert!(apply("3", "以后给我的周报请用中文"));
    assert_eq!(list("alice").len(), 1);
    assert!(list("alice")[0].content.ends_with("Chinese"));
    assert!(apply("4", "忘记我的周报语言偏好"));
    assert!(!apply("2", "以后给我的周报请用日语"));
    assert!(list("alice").is_empty());
}

/// High precision grammar for durable language preferences. No inference from
/// quoted documents, temporary instructions, code, negations or free text.
fn language_preference(input: &str) -> Option<(String, Option<String>)> {
    let lower = input.to_lowercase();
    for (key, zh, en, ja) in [
        ("weekly_report", "周报", "weekly reports", "週報"),
        ("daily_report", "日报", "daily reports", "日報"),
        ("monthly_report", "月报", "monthly reports", "月報"),
        ("reply", "回复", "replies", "返信"),
        ("meeting_notes", "会议纪要", "meeting notes", "議事録"),
    ] {
        let key = format!("{key}_language");
        if input == format!("忘记我的{zh}语言偏好")
            || lower == format!("forget my {} language preference", en.trim_end_matches('s'))
            || input == format!("{ja}の言語設定を忘れてください")
        {
            return Some((key, None));
        }
        let language = lower
            .strip_prefix(&format!("以后给我的{zh}请用"))
            .or_else(|| lower.strip_prefix(&format!("以后我的{zh}请用")))
            .or_else(|| lower.strip_prefix(&format!("always write my {en} in ")))
            .or_else(|| {
                input
                    .strip_prefix(&format!("今後、私の{ja}は"))
                    .and_then(|v| v.strip_suffix("で書いてください"))
            });
        if let Some(value) = language {
            let lang = match value {
                "日语" | "日文" | "日本語" | "japanese" => "Japanese",
                "中文" | "汉语" | "中国語" | "chinese" => "Chinese",
                "英语" | "英文" | "英語" | "english" => "English",
                _ => return None,
            };
            return Some((key, Some(format!("Preferred language for {en}: {lang}"))));
        }
    }
    None
}

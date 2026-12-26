//! Active rule limits apply to all write paths, including document edits and restores.
use super::*;
use rusqlite::TransactionBehavior;

pub const MAX_ACTIVE_COACHING_RULES: usize = 12;
pub const MAX_ACTIVE_COACHING_BYTES: usize = 3200;
const DAY: i64 = 86_400_000;

pub fn temporary_rule(text: &str) -> bool {
    static MARKER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)\b(?:until (?:monday|tuesday|wednesday|thursday|friday|saturday|sunday)|this week|for (?:this|the current) sprint|temporarily|for (?:7|14) days)\b|\x{672c}\x{5468}|\x{8282}\x{524d}|\x{6682}\x{65f6}|\x{5148}\x{522b}|\x{4eca}\x{9031}|\x{4e00}\x{6642}\x{7684}").unwrap()
    });
    MARKER.is_match(text)
}

pub(super) fn expiry(text: &str, days: Option<u16>, now: i64) -> anyhow::Result<Option<i64>> {
    match (days, temporary_rule(text)) {
        (None, false) => Ok(None),
        (Some(d @ (7 | 14)), true) => Ok(Some(now + i64::from(d) * DAY)),
        _ => anyhow::bail!("invalid_rule_ttl"),
    }
}

pub(super) fn migrate(conn: &mut Connection) -> anyhow::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for table in ["memories", "memory_isolation"] {
        if !tx
            .prepare("SELECT 1 FROM pragma_table_info(?) WHERE name='expires_at_ms'")?
            .exists([table])?
        {
            tx.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN expires_at_ms INTEGER"
            ))?;
        }
    }
    tx.execute_batch("CREATE INDEX IF NOT EXISTS memory_sunset ON memories(agent_id,expires_at_ms) WHERE expires_at_ms IS NOT NULL;
        CREATE TABLE IF NOT EXISTS memory_expired AS SELECT * FROM memories WHERE 0;")?;
    // Archive legacy overflow for administrator review, preserving its IDs and authors.
    tx.execute_batch(&format!("CREATE TABLE IF NOT EXISTS memory_rule_archive AS SELECT * FROM memories WHERE 0;
        CREATE TEMP TABLE rule_overflow AS
        SELECT id,agent_id FROM (
          SELECT id,agent_id,row_number() OVER by_agent AS slot,sum(length(cast(content AS BLOB))) OVER by_agent AS total
          FROM memories WHERE scope='agent' AND tier='profile'
            AND (expires_at_ms IS NULL OR expires_at_ms>unixepoch('subsec')*1000)
            AND (agent_id GLOB 'group_boro:*' OR EXISTS(SELECT 1 FROM json_each(tags_json) WHERE value='admin_coaching'))
          WINDOW by_agent AS (PARTITION BY agent_id ORDER BY updated_at_ms DESC,id)
        ) WHERE slot>{MAX_ACTIVE_COACHING_RULES} OR total>{MAX_ACTIVE_COACHING_BYTES};
        INSERT INTO memory_rule_archive SELECT * FROM memories WHERE id IN (SELECT id FROM rule_overflow);
        DELETE FROM memories WHERE id IN (SELECT id FROM rule_overflow);
        "))?;
    let affected = tx
        .prepare("SELECT DISTINCT agent_id FROM rule_overflow")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for agent in affected {
        let summary = MemoryStore::render_deterministic_summary_on(&tx, &agent)?;
        MemoryStore::write_team_context_summary(
            &tx,
            &agent,
            &summary,
            "deterministic-v1",
            now_ms(),
        )?;
    }
    tx.execute_batch("DROP TABLE rule_overflow;")?;
    for op in ["insert", "update"] {
        tx.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS memory_active_cap_{op} AFTER {op} ON memories
            WHEN new.scope='agent' AND new.tier='profile' AND (new.agent_id GLOB 'group_boro:*'
              OR EXISTS(SELECT 1 FROM json_each(new.tags_json) WHERE value='admin_coaching'))
            BEGIN
              SELECT RAISE(ABORT,'coaching_cap_reached') WHERE EXISTS(
                SELECT agent_id FROM memories m WHERE scope='agent' AND agent_id=new.agent_id AND tier='profile'
                AND (expires_at_ms IS NULL OR expires_at_ms>unixepoch('subsec')*1000)
                AND (agent_id GLOB 'group_boro:*' OR EXISTS(SELECT 1 FROM json_each(m.tags_json) WHERE value='admin_coaching'))
                GROUP BY agent_id HAVING count(*)>{MAX_ACTIVE_COACHING_RULES} OR sum(length(cast(content AS BLOB)))>{MAX_ACTIVE_COACHING_BYTES}
              );
            END;"))?;
    }
    tx.commit()?;
    Ok(())
}

impl MemoryStore {
    /// Preserve the original records outside recall. Concurrent readers advance the
    /// document version only once and never publish a partially rebuilt summary.
    pub fn expire_rules(&self, agent: &str) -> anyhow::Result<usize> {
        let mut c = self.conn.lock();
        let now = now_ms();
        if !c
            .prepare(
                "SELECT 1 FROM memories WHERE scope='agent' AND agent_id=? AND expires_at_ms<=?",
            )?
            .exists(params![agent, now])?
        {
            return Ok(0);
        }
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO memory_expired SELECT * FROM memories WHERE scope='agent' AND agent_id=? AND expires_at_ms<=?",params![agent,now])?;
        let n = tx.execute(
            "DELETE FROM memories WHERE scope='agent' AND agent_id=? AND expires_at_ms<=?",
            params![agent, now],
        )?;
        if n > 0 {
            let summary = Self::render_deterministic_summary_on(&tx, agent)?;
            Self::write_team_context_summary(&tx, agent, &summary, "deterministic-v1", now)?;
        }
        tx.commit()?;
        Ok(n)
    }

    pub fn append_group_hypothesis(&self, scope: &str, text: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            scope.starts_with("group_boro:")
                && !text.trim().is_empty()
                && !contains_credential_pattern(text)
        );
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let key = format!(
            "group_hypothesis_{}",
            &blake3::hash(text.as_bytes()).to_hex()[..20]
        );
        let content = format!(
            "[bot_hypothesis] {}",
            text.chars().take(512).collect::<String>()
        );
        tx.execute("INSERT INTO memories(id,scope,workspace_cwd,agent_id,key,content,tags_json,updated_at_ms,tier,learned_at_ms,expires_at_ms)
           VALUES(?1,'agent',?2,?3,?4,?5,'[\"bot_hypothesis\"]',?6,'log',?6,?7) ON CONFLICT(scope,workspace_cwd,key) DO NOTHING",
           params![format!("mem_{}",Uuid::new_v4()),format!("agent:{scope}"),scope,key,content,now,now+7*DAY])?;
        tx.execute("DELETE FROM memories WHERE id IN (SELECT id FROM memories WHERE scope='agent' AND agent_id=? AND tier='log'
           AND tags_json='[\"bot_hypothesis\"]' ORDER BY updated_at_ms DESC,rowid DESC LIMIT -1 OFFSET 10)",[scope])?;
        let summary = Self::render_deterministic_summary_on(&tx, scope)?;
        Self::write_team_context_summary(&tx, scope, &summary, "deterministic-v1", now)?;
        tx.commit()?;
        Ok(())
    }
}

CREATE TABLE IF NOT EXISTS tool_profile_revisions (
    profile_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    department_id TEXT,
    job_code TEXT NOT NULL,
    name TEXT NOT NULL,
    parent_revision INTEGER,
    selection_mode TEXT NOT NULL,
    allowed_tools_json TEXT NOT NULL,
    denied_tools_json TEXT NOT NULL,
    updated_by TEXT NOT NULL,
    change_reason TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (profile_id, version)
);

CREATE INDEX IF NOT EXISTS idx_tool_profile_dept_job
    ON tool_profile_revisions (department_id, job_code, version DESC);

CREATE TABLE IF NOT EXISTS agent_tool_bindings (
    agent_id TEXT PRIMARY KEY,
    department_id TEXT,
    job_code TEXT,
    profile_id TEXT,
    profile_version INTEGER NOT NULL DEFAULT 1,
    selection_mode TEXT NOT NULL DEFAULT 'inherit',
    allowed_tools_json TEXT NOT NULL DEFAULT '[]',
    denied_tools_json TEXT NOT NULL DEFAULT '[]',
    revision INTEGER NOT NULL DEFAULT 1,
    updated_by TEXT NOT NULL,
    change_reason TEXT NOT NULL DEFAULT '',
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tool_policy_audit (
    audit_id TEXT PRIMARY KEY,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    department_id TEXT,
    actor_id TEXT NOT NULL,
    action TEXT NOT NULL,
    previous_revision INTEGER,
    new_revision INTEGER NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    payload_json TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tool_env_migrations (
    migration_key TEXT PRIMARY KEY,
    raw_value TEXT NOT NULL,
    applied_by TEXT NOT NULL,
    migrated_agents_json TEXT NOT NULL,
    applied_at_ms INTEGER NOT NULL
);

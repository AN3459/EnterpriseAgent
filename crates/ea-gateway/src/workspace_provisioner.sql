CREATE TABLE IF NOT EXISTS bot_workspace_configs (
    agent_id TEXT PRIMARY KEY REFERENCES agents(id) ON DELETE CASCADE,
    workspace_kind TEXT NOT NULL,
    default_project_id TEXT,
    pinned_baseline_ref TEXT,
    author_name TEXT NOT NULL,
    author_email TEXT NOT NULL,
    allow_remote_git INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    updated_by TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS session_workspace_meta (
    session_id TEXT PRIMARY KEY,
    agent_id TEXT,
    department_id TEXT,
    workspace_kind TEXT NOT NULL,
    git_initialized INTEGER NOT NULL DEFAULT 0,
    default_branch TEXT,
    baseline_sha TEXT,
    task_branch TEXT,
    project_id TEXT,
    author_name TEXT,
    author_email TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS project_metadata (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    write_policy TEXT NOT NULL DEFAULT 'publish_via_copy' CHECK (write_policy IN ('read_only', 'publish_via_copy')),
    created_at_ms INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS git_remote_approvals (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    department_id TEXT NOT NULL,
    requester_id TEXT NOT NULL,
    job_code TEXT NOT NULL,
    repo TEXT NOT NULL,
    target_ref TEXT NOT NULL,
    baseline_sha TEXT NOT NULL,
    commit_sha TEXT NOT NULL,
    diff_summary TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'rejected', 'revoked')),
    expires_at_ms INTEGER NOT NULL,
    decided_by TEXT,
    decided_at_ms INTEGER,
    consumed_at_ms INTEGER,
    reason TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_git_remote_approvals_session
    ON git_remote_approvals(session_id, created_at_ms DESC);

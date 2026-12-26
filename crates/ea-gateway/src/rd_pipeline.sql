CREATE TABLE IF NOT EXISTS rd_pinned_specs (
    entry_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version > 0),
    department_id TEXT NOT NULL,
    session_id TEXT,
    task_id TEXT,
    logical_path TEXT NOT NULL,
    digest TEXT NOT NULL,
    byte_size INTEGER NOT NULL DEFAULT 0,
    sections_json TEXT NOT NULL DEFAULT '[]',
    acceptance_json TEXT NOT NULL DEFAULT '[]',
    pinned_by TEXT NOT NULL,
    pinned_at_ms INTEGER NOT NULL,
    PRIMARY KEY(entry_id, version)
);

CREATE INDEX IF NOT EXISTS idx_rd_pinned_specs_dept
    ON rd_pinned_specs(department_id, pinned_at_ms DESC);

CREATE TABLE IF NOT EXISTS rd_webhook_configs (
    department_id TEXT PRIMARY KEY,
    hmac_secret TEXT NOT NULL,
    gitea_base_url TEXT,
    gitea_access_token TEXT,
    default_owner TEXT,
    auto_post_pr_review INTEGER NOT NULL DEFAULT 1,
    updated_by TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS rd_webhook_deliveries (
    department_id TEXT NOT NULL,
    delivery_id TEXT NOT NULL,
    event_type TEXT NOT NULL,
    payload_digest TEXT NOT NULL,
    pipeline_id TEXT,
    status TEXT NOT NULL,
    received_at_ms INTEGER NOT NULL,
    PRIMARY KEY(department_id, delivery_id)
);

CREATE TABLE IF NOT EXISTS rd_pipeline_runs (
    pipeline_id TEXT PRIMARY KEY,
    workflow_run_id TEXT NOT NULL UNIQUE,
    department_id TEXT NOT NULL,
    trigger_source TEXT NOT NULL,
    repo TEXT NOT NULL,
    branch TEXT NOT NULL,
    target_commit_sha TEXT NOT NULL,
    pr_number INTEGER,
    pr_url TEXT,
    spec_entry_id TEXT,
    spec_path TEXT,
    spec_version INTEGER,
    spec_digest TEXT,
    verdict TEXT NOT NULL,
    gitea_sync_status TEXT NOT NULL DEFAULT 'not_configured',
    gitea_review_event TEXT,
    requester_id TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_rd_pipeline_runs_dept
    ON rd_pipeline_runs(department_id, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_rd_pipeline_active
    ON rd_pipeline_runs(department_id,repo,branch,pr_number)
    WHERE verdict IN ('queued','running');

CREATE TABLE IF NOT EXISTS rd_gate_sessions(
    session_id TEXT PRIMARY KEY,
    workflow_run_id TEXT NOT NULL REFERENCES workflow_runs(workflow_run_id),
    target_sha TEXT NOT NULL,
    job_code TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_rd_gate_workflow ON rd_gate_sessions(workflow_run_id);

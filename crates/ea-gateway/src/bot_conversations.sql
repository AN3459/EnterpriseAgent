CREATE TABLE IF NOT EXISTS bot_conversations (
    conversation_id TEXT PRIMARY KEY,
    department_id TEXT NOT NULL REFERENCES departments(id),
    project_id TEXT,
    root_task_id TEXT,
    root_run_id TEXT,
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK(status IN ('open', 'closed', 'escalated')),
    next_seq INTEGER NOT NULL DEFAULT 1,
    budget_used INTEGER NOT NULL DEFAULT 0,
    budget_limit INTEGER NOT NULL DEFAULT 16,
    created_by_principal TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS bot_conversation_members (
    conversation_id TEXT NOT NULL REFERENCES bot_conversations(conversation_id) ON DELETE CASCADE,
    agent_id TEXT NOT NULL,
    job_code TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'participant',
    joined_at_ms INTEGER NOT NULL,
    left_at_ms INTEGER,
    visible_from_seq INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY(conversation_id, agent_id)
);

CREATE TABLE IF NOT EXISTS bot_messages (
    message_id TEXT PRIMARY KEY,
    conversation_id TEXT NOT NULL REFERENCES bot_conversations(conversation_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    sender_type TEXT NOT NULL,
    sender_id TEXT NOT NULL,
    sender_job_code TEXT NOT NULL,
    reply_to_message_id TEXT,
    kind TEXT NOT NULL CHECK(kind IN ('notice', 'question', 'reply', 'delegation', 'result')),
    body TEXT NOT NULL,
    payload_ref TEXT,
    action_required INTEGER NOT NULL DEFAULT 0 CHECK(action_required IN (0,1)),
    request_key TEXT,
    payload_hash TEXT,
    status TEXT NOT NULL DEFAULT 'persisted',
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER,
    UNIQUE(conversation_id, seq)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_bot_messages_idempotency
    ON bot_messages(conversation_id, sender_id, request_key)
    WHERE request_key IS NOT NULL;

CREATE TABLE IF NOT EXISTS bot_message_requests (
    scope_key TEXT NOT NULL,
    request_key TEXT NOT NULL CHECK(length(request_key) > 0),
    request_digest TEXT NOT NULL,
    request_version INTEGER NOT NULL CHECK(request_version IN (1, 2)),
    message_id TEXT NOT NULL REFERENCES bot_messages(message_id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY(scope_key, request_key)
);
CREATE INDEX IF NOT EXISTS bot_message_requests_by_message
    ON bot_message_requests(message_id);

CREATE TABLE IF NOT EXISTS bot_deliveries (
    delivery_id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES bot_messages(message_id) ON DELETE CASCADE,
    conversation_id TEXT NOT NULL REFERENCES bot_conversations(conversation_id) ON DELETE CASCADE,
    target_agent_id TEXT NOT NULL,
    target_job_code TEXT NOT NULL,
    caller_principal_id TEXT NOT NULL,
    depth INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK(status IN (
        'queued', 'processing', 'delivered', 'completed', 'failed',
        'dead_letter', 'expired', 'needs_human_review', 'cancelled'
    )),
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    lease_epoch INTEGER NOT NULL DEFAULT 0,
    lease_until_ms INTEGER,
    run_id TEXT,
    worker_session_id TEXT,
    last_error TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(message_id, target_agent_id)
);

CREATE INDEX IF NOT EXISTS idx_bot_deliveries_pending
    ON bot_deliveries(status, updated_at_ms);

CREATE TABLE IF NOT EXISTS bot_collab_policies (
    department_id TEXT NOT NULL REFERENCES departments(id),
    source_job_code TEXT NOT NULL,
    target_job_code TEXT NOT NULL,
    allowed INTEGER NOT NULL DEFAULT 1,
    allow_service_trigger INTEGER NOT NULL DEFAULT 1,
    max_turns_per_task INTEGER NOT NULL DEFAULT 16,
    max_depth INTEGER NOT NULL DEFAULT 6,
    max_fanout INTEGER NOT NULL DEFAULT 4,
    max_tokens_per_task INTEGER NOT NULL DEFAULT 200000,
    updated_at_ms INTEGER NOT NULL,
    updated_by TEXT NOT NULL,
    PRIMARY KEY(department_id, source_job_code, target_job_code)
);

CREATE TABLE IF NOT EXISTS shared_entries (
    entry_id TEXT PRIMARY KEY,
    department_id TEXT NOT NULL REFERENCES departments(id),
    project_id TEXT,
    task_id TEXT,
    logical_path TEXT NOT NULL,
    latest_version INTEGER NOT NULL DEFAULT 1,
    latest_digest TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    commit_sha TEXT,
    publisher_id TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS shared_path_by_project
 ON shared_entries(department_id, COALESCE(project_id,''), logical_path);

CREATE TABLE IF NOT EXISTS shared_versions (
    entry_id TEXT NOT NULL REFERENCES shared_entries(entry_id) ON DELETE CASCADE,
    version INTEGER NOT NULL CHECK(version > 0),
    logical_path TEXT NOT NULL,
    blob_rel_path TEXT NOT NULL,
    digest TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    commit_sha TEXT,
    source_run_id TEXT,
    publisher_id TEXT NOT NULL,
    revoked INTEGER NOT NULL DEFAULT 0,
    expires_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY(entry_id, version)
);

CREATE TABLE IF NOT EXISTS shared_grants (
    grant_id TEXT PRIMARY KEY,
    entry_id TEXT NOT NULL REFERENCES shared_entries(entry_id) ON DELETE CASCADE,
    version INTEGER,
    subject_kind TEXT NOT NULL CHECK(subject_kind IN ('agent', 'principal', 'project', 'conversation')),
    subject_id TEXT NOT NULL,
    permission TEXT NOT NULL DEFAULT 'read',
    granted_by TEXT NOT NULL,
    expires_at_ms INTEGER,
    revoked INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_shared_grants_lookup
    ON shared_grants(entry_id, subject_kind, subject_id, revoked);

CREATE TABLE IF NOT EXISTS message_artifacts (
    message_id TEXT NOT NULL REFERENCES bot_messages(message_id) ON DELETE CASCADE,
    entry_id TEXT NOT NULL REFERENCES shared_entries(entry_id) ON DELETE CASCADE,
    version INTEGER NOT NULL,
    digest TEXT NOT NULL,
    logical_path TEXT NOT NULL,
    byte_size INTEGER NOT NULL,
    PRIMARY KEY(message_id, entry_id, version)
);

CREATE TABLE IF NOT EXISTS proactive_messages (
    message_id TEXT PRIMARY KEY,
    event_key TEXT NOT NULL,
    run_id TEXT,
    step_key TEXT,
    department_id TEXT,
    origin_agent_id TEXT,
    speaker_agent_id TEXT NOT NULL,
    recipient_id TEXT NOT NULL,
    target_session_id TEXT,
    expected_revision INTEGER NOT NULL DEFAULT 1,
    action_kind TEXT NOT NULL,
    reply_required INTEGER NOT NULL DEFAULT 0,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    delivery_state TEXT NOT NULL DEFAULT 'pending',
    reply_state TEXT NOT NULL DEFAULT 'pending',
    expires_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(event_key, recipient_id)
);

CREATE INDEX IF NOT EXISTS idx_proactive_messages_recipient
    ON proactive_messages(recipient_id, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS proactive_message_items (
    message_id TEXT NOT NULL REFERENCES proactive_messages(message_id) ON DELETE CASCADE,
    item_key TEXT NOT NULL,
    project_id TEXT NOT NULL,
    run_id TEXT,
    step_key TEXT,
    expected_revision INTEGER NOT NULL DEFAULT 1,
    recipient_id TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending',
    PRIMARY KEY(message_id, item_key)
);

CREATE TABLE IF NOT EXISTS proactive_channel_deliveries (
    event_key TEXT NOT NULL,
    recipient_id TEXT NOT NULL,
    channel TEXT NOT NULL,
    message_id TEXT NOT NULL REFERENCES proactive_messages(message_id) ON DELETE CASCADE,
    state TEXT NOT NULL DEFAULT 'pending',
    target_record_id TEXT,
    attempts INTEGER NOT NULL DEFAULT 1,
    last_error TEXT,
    delivered_at_ms INTEGER,
    updated_at_ms INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(event_key, recipient_id, channel)
);

CREATE TABLE IF NOT EXISTS proactive_responses (
    response_key TEXT PRIMARY KEY,
    message_id TEXT NOT NULL REFERENCES proactive_messages(message_id) ON DELETE CASCADE,
    responder_id TEXT NOT NULL,
    action TEXT NOT NULL,
    reply_text TEXT NOT NULL,
    selected_item_keys_json TEXT NOT NULL DEFAULT '[]',
    outcome_state TEXT NOT NULL,
    outcome_json TEXT NOT NULL DEFAULT '{}',
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS proactive_delivery_prefs (
    principal_id TEXT PRIMARY KEY,
    timezone TEXT NOT NULL DEFAULT 'UTC',
    quiet_start_hour INTEGER,
    quiet_end_hour INTEGER,
    cooldown_secs INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL
);

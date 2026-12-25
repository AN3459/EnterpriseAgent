CREATE TABLE IF NOT EXISTS task_runs(
 run_id TEXT PRIMARY KEY, root_run_id TEXT NOT NULL, task_id TEXT, session_id TEXT NOT NULL,
 requester_id TEXT NOT NULL, agent_id TEXT NOT NULL, department_id TEXT NOT NULL, project_id TEXT,
 source TEXT NOT NULL, request_key TEXT NOT NULL, input_digest TEXT NOT NULL, payload_json TEXT NOT NULL,
 state TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1, deadline INTEGER NOT NULL,
 created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL, result_json TEXT,
 UNIQUE(session_id,requester_id,source,request_key)
);
CREATE TABLE IF NOT EXISTS queue_entries(
 enqueue_seq INTEGER PRIMARY KEY AUTOINCREMENT, queue_id TEXT NOT NULL UNIQUE,
 run_id TEXT NOT NULL UNIQUE REFERENCES task_runs(run_id), lane_id TEXT NOT NULL,
 lease_owner TEXT, lease_epoch INTEGER NOT NULL DEFAULT 0, lease_until INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS active_lane ON queue_entries(lane_id) WHERE lease_owner IS NOT NULL;
CREATE TABLE IF NOT EXISTS run_steps(
 run_id TEXT NOT NULL REFERENCES task_runs(run_id), revision INTEGER NOT NULL, state TEXT NOT NULL,
 recorded_at_ms INTEGER NOT NULL, PRIMARY KEY(run_id,revision)
);
CREATE TABLE IF NOT EXISTS delivery_outbox(
 event_key TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES task_runs(run_id), recipient_id TEXT NOT NULL,
 state TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0, next_attempt_ms INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS record_run_acceptance AFTER INSERT ON task_runs
BEGIN
 INSERT INTO run_steps VALUES(NEW.run_id,NEW.revision,NEW.state,NEW.updated_at_ms);
END;
CREATE TRIGGER IF NOT EXISTS record_run_transition AFTER UPDATE OF state ON task_runs WHEN NEW.state!=OLD.state
BEGIN
 INSERT INTO run_steps VALUES(NEW.run_id,NEW.revision,NEW.state,NEW.updated_at_ms);
 UPDATE queue_entries SET lease_owner=NULL,lease_until=NULL WHERE run_id=NEW.run_id
   AND NEW.state NOT IN ('running','waiting_approval','waiting_child','verifying');
 INSERT INTO delivery_outbox(event_key,run_id,recipient_id,next_attempt_ms)
   SELECT NEW.run_id||':'||NEW.revision,NEW.run_id,NEW.requester_id,NEW.updated_at_ms
   WHERE NEW.state IN ('needs_review','completed','failed','cancelled','interrupted','budget_exceeded');
END;
CREATE TABLE IF NOT EXISTS approval_requests(
 approval_id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES task_runs(run_id),
 lease_epoch INTEGER NOT NULL, action_digest TEXT NOT NULL, scope_digest TEXT NOT NULL,
 deadline INTEGER NOT NULL, status TEXT NOT NULL DEFAULT 'pending',
 approver_id TEXT, consumed_at_ms INTEGER,
 category TEXT NOT NULL DEFAULT '',
 action_summary TEXT NOT NULL DEFAULT '',
 baseline_digest TEXT,
 reconstructible_json TEXT
);
CREATE INDEX IF NOT EXISTS approvals_by_run ON approval_requests(run_id,status);
CREATE TRIGGER IF NOT EXISTS stop_pending_approvals AFTER UPDATE OF state ON task_runs
WHEN OLD.state='waiting_approval' AND NEW.state!='waiting_approval'
BEGIN
 UPDATE approval_requests SET status=CASE WHEN deadline<=NEW.updated_at_ms THEN 'expired' ELSE 'invalidated' END
 WHERE run_id=NEW.run_id AND status='pending';
END;
CREATE TABLE IF NOT EXISTS run_commands(
 run_id TEXT NOT NULL REFERENCES task_runs(run_id), request_key TEXT NOT NULL,
 operation TEXT NOT NULL, expected_revision INTEGER NOT NULL, accepted_at_ms INTEGER NOT NULL,
 PRIMARY KEY(run_id,request_key)
);
CREATE TABLE IF NOT EXISTS run_links(
 run_id TEXT PRIMARY KEY REFERENCES task_runs(run_id),
 parent_run_id TEXT NOT NULL REFERENCES task_runs(run_id),
 kind TEXT NOT NULL CHECK(kind IN ('steer','fallback','interjected','uncertain')),
 CHECK(run_id<>parent_run_id)
);
CREATE INDEX IF NOT EXISTS linked_inputs ON run_links(parent_run_id,kind);
CREATE INDEX IF NOT EXISTS runs_by_task ON task_runs(task_id,requester_id,session_id);
CREATE TABLE IF NOT EXISTS run_deliveries(
 delivery_id TEXT PRIMARY KEY,
 parent_run_id TEXT NOT NULL REFERENCES task_runs(run_id),
 child_run_id TEXT UNIQUE NOT NULL REFERENCES task_runs(run_id),
 callback_run_id TEXT UNIQUE REFERENCES task_runs(run_id),
 deadline INTEGER NOT NULL, mode TEXT NOT NULL,
 status TEXT NOT NULL DEFAULT 'dispatched'
);
CREATE INDEX IF NOT EXISTS run_delivery_parent ON run_deliveries(parent_run_id);
CREATE TRIGGER IF NOT EXISTS invalidate_run_delivery AFTER UPDATE OF state ON task_runs
WHEN NEW.state IN ('cancelled','interrupted','failed','budget_exceeded')
  OR (NEW.state='needs_review' AND NEW.result_json IS NULL)
BEGIN
 UPDATE run_deliveries SET status='invalidated'
 WHERE (parent_run_id=NEW.run_id OR child_run_id=NEW.run_id)
 AND status IN ('dispatched','queued');
END;
CREATE INDEX IF NOT EXISTS runs_by_root ON task_runs(root_run_id);
CREATE TABLE IF NOT EXISTS session_inputs(
 principal_id TEXT NOT NULL,
 session_id TEXT NOT NULL,
 client_message_id TEXT NOT NULL,
 client_stream_id TEXT,
 client_seq INTEGER,
 server_seq INTEGER NOT NULL,
 payload_json TEXT NOT NULL,
 payload_digest TEXT NOT NULL,
 attachments_json TEXT NOT NULL DEFAULT '[]',
 pending_attachment_count INTEGER NOT NULL DEFAULT 0,
 run_id TEXT,
 consumed_step INTEGER,
 state TEXT NOT NULL CHECK(state IN ('received','attached','consumed','completed','rejected','cancelled')),
 reason_code TEXT,
 version INTEGER NOT NULL DEFAULT 1,
 created_at_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(principal_id, session_id, client_message_id),
 UNIQUE(session_id, server_seq)
);
CREATE INDEX IF NOT EXISTS session_inputs_pending ON session_inputs(session_id, principal_id, state, server_seq);
CREATE INDEX IF NOT EXISTS session_inputs_by_run ON session_inputs(run_id, state, server_seq);
CREATE TABLE IF NOT EXISTS session_input_attachments(
 principal_id TEXT NOT NULL,
 session_id TEXT NOT NULL,
 client_message_id TEXT NOT NULL,
 attachment_id TEXT NOT NULL,
 filename TEXT NOT NULL,
 mime_type TEXT NOT NULL,
 byte_size INTEGER NOT NULL DEFAULT 0,
 expected_digest TEXT,
 state TEXT NOT NULL CHECK(state IN ('uploading','ready','failed','removed')),
 attachment_ref_json TEXT,
 delivered_to_model INTEGER NOT NULL DEFAULT 0,
 error TEXT,
 updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(principal_id, session_id, client_message_id, attachment_id)
);

CREATE TABLE IF NOT EXISTS input_file_digests(
 session_id TEXT NOT NULL, principal_id TEXT NOT NULL, client_message_id TEXT NOT NULL,
 digest TEXT NOT NULL, PRIMARY KEY(session_id,principal_id,client_message_id)
);

CREATE TABLE IF NOT EXISTS task_segments(
 business_task_id TEXT NOT NULL, root_run_id TEXT NOT NULL, run_id TEXT NOT NULL, session_id TEXT NOT NULL,
 segment_no INTEGER NOT NULL, checkpoint_revision INTEGER NOT NULL, input_seq INTEGER NOT NULL,
 lease_epoch INTEGER NOT NULL, phase TEXT NOT NULL, usage_json TEXT NOT NULL, updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(session_id,run_id,segment_no)
);
CREATE TABLE IF NOT EXISTS task_action_receipts(
 session_id TEXT NOT NULL, business_task_id TEXT NOT NULL, action_key TEXT NOT NULL,
 run_id TEXT NOT NULL, receipt_digest TEXT, updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(session_id,business_task_id,action_key)
);

CREATE INDEX IF NOT EXISTS inbox_source_key ON task_runs(request_key) WHERE source='delegation';

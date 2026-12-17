CREATE TABLE IF NOT EXISTS computer_policy_revisions(
 revision INTEGER PRIMARY KEY AUTOINCREMENT, parent INTEGER NOT NULL, actor TEXT NOT NULL,
 operation TEXT NOT NULL, reason TEXT NOT NULL, at_ms INTEGER NOT NULL, rules TEXT NOT NULL,
 UNIQUE(actor,operation));
CREATE TABLE IF NOT EXISTS computer_policy_bindings(
 scope TEXT NOT NULL, target TEXT NOT NULL, revision INTEGER NOT NULL REFERENCES computer_policy_revisions,
 rule TEXT NOT NULL, PRIMARY KEY(scope,target));
CREATE TABLE IF NOT EXISTS computer_decisions(
 id INTEGER PRIMARY KEY, session_id TEXT NOT NULL, revision TEXT NOT NULL, decision TEXT NOT NULL, at_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS desktop_hosts(
 host_id TEXT PRIMARY KEY, trust_domain TEXT NOT NULL, registration_id TEXT UNIQUE NOT NULL,
 bridge_instance TEXT NOT NULL,console_generation INTEGER NOT NULL,epoch INTEGER NOT NULL DEFAULT 0,
 state TEXT NOT NULL,policy_digest TEXT NOT NULL DEFAULT '',last_seen_ms INTEGER NOT NULL,revision INTEGER NOT NULL DEFAULT 1);
CREATE TABLE IF NOT EXISTS desktop_requests(
 request_id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES task_runs, business_epoch INTEGER NOT NULL, segment_id TEXT NOT NULL,
 agent_id TEXT NOT NULL,principal_id TEXT NOT NULL,host_pool TEXT NOT NULL,priority INTEGER NOT NULL,
 queued_ms INTEGER NOT NULL,deadline_ms INTEGER NOT NULL,state TEXT NOT NULL,checkpoint_ref TEXT,
 policy_digest TEXT NOT NULL,input_revision INTEGER NOT NULL,UNIQUE(run_id,segment_id));
CREATE UNIQUE INDEX IF NOT EXISTS one_pending ON desktop_requests(run_id) WHERE state IN ('queued','reserving','active','releasing');
CREATE INDEX IF NOT EXISTS by_pool ON desktop_requests(host_pool,state,queued_ms);
CREATE TABLE IF NOT EXISTS desktop_leases(
 host_id TEXT PRIMARY KEY REFERENCES desktop_hosts, epoch INTEGER NOT NULL,request_id TEXT UNIQUE NOT NULL REFERENCES desktop_requests,
 bridge_instance TEXT NOT NULL,console_generation INTEGER NOT NULL,grant_nonce TEXT NOT NULL,input_revision INTEGER NOT NULL,
 policy_digest TEXT NOT NULL,expires_ms INTEGER NOT NULL,phase TEXT NOT NULL,started_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS desktop_actions(
 action_id TEXT PRIMARY KEY,effect_key TEXT UNIQUE NOT NULL,run_id TEXT NOT NULL,request_id TEXT NOT NULL,host_id TEXT NOT NULL,
 epoch INTEGER NOT NULL,seq INTEGER NOT NULL,intent_digest TEXT NOT NULL,precondition_digest TEXT NOT NULL,
 state TEXT NOT NULL,receipt_ref TEXT,updated_ms INTEGER NOT NULL,approval_id TEXT,UNIQUE(host_id,epoch,seq));
CREATE INDEX IF NOT EXISTS by_desktop_run ON desktop_actions(run_id,state);
CREATE TABLE IF NOT EXISTS desktop_events(
 event_id TEXT PRIMARY KEY,run_id TEXT NOT NULL,event_seq INTEGER NOT NULL,action_id TEXT,kind TEXT NOT NULL,
 reason_code TEXT NOT NULL,safe_payload TEXT NOT NULL,at_ms INTEGER NOT NULL,UNIQUE(run_id,event_seq));
CREATE TRIGGER IF NOT EXISTS desktop_progress AFTER UPDATE OF state ON desktop_requests WHEN OLD.state!=NEW.state
BEGIN
 INSERT INTO desktop_events SELECT lower(hex(randomblob(16))),NEW.run_id,coalesce(max(event_seq),0)+1,NULL,NEW.state,'',NEW.segment_id,CAST(unixepoch('subsec')*1000 AS INTEGER)
 FROM desktop_events WHERE run_id=NEW.run_id;
END;
CREATE TRIGGER IF NOT EXISTS desktop_cancel AFTER UPDATE OF state ON desktop_requests WHEN NEW.state IN ('cancelled','quarantined')
BEGIN
 UPDATE desktop_actions SET state='unknown' WHERE request_id=NEW.request_id AND state='dispatching';
 UPDATE desktop_hosts SET state='quarantined' WHERE host_id IN (SELECT host_id FROM desktop_leases WHERE request_id=NEW.request_id);
 UPDATE desktop_leases SET phase='revoked' WHERE request_id=NEW.request_id;
END;
CREATE TRIGGER IF NOT EXISTS desktop_interrupt AFTER INSERT ON session_inputs
BEGIN
 UPDATE desktop_requests SET state='cancelled' WHERE run_id IN (SELECT run_id FROM task_runs WHERE session_id=NEW.session_id)
 AND state IN ('queued','active','reserving');
END;
CREATE TRIGGER IF NOT EXISTS desktop_retire AFTER UPDATE OF state ON task_runs WHEN NEW.state!='running'
BEGIN
 UPDATE desktop_requests SET state='cancelled' WHERE run_id=NEW.run_id AND state IN ('queued','active','reserving');
END;
CREATE TRIGGER IF NOT EXISTS desktop_revoke AFTER INSERT ON computer_policy_revisions
BEGIN
 UPDATE desktop_requests SET state='cancelled' WHERE state IN ('queued','active','reserving');
END;
CREATE TABLE IF NOT EXISTS desktop_pins(session_id TEXT PRIMARY KEY,revision INTEGER NOT NULL,tools TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS browser_steps(run_id TEXT NOT NULL REFERENCES task_runs,effect TEXT NOT NULL,state TEXT NOT NULL,receipt TEXT,PRIMARY KEY(run_id,effect));
CREATE TABLE IF NOT EXISTS desktop_commands(
 actor TEXT NOT NULL,operation TEXT NOT NULL,subject TEXT NOT NULL,command TEXT NOT NULL,reason TEXT NOT NULL,at_ms INTEGER NOT NULL,
 PRIMARY KEY(actor,operation));
CREATE INDEX IF NOT EXISTS by_desktop_subject ON desktop_commands(subject,command);
CREATE TRIGGER IF NOT EXISTS computer_revision_no_update BEFORE UPDATE ON computer_policy_revisions
BEGIN SELECT RAISE(ABORT,'immutable computer policy'); END;
CREATE TRIGGER IF NOT EXISTS computer_revision_no_delete BEFORE DELETE ON computer_policy_revisions
BEGIN SELECT RAISE(ABORT,'immutable computer policy'); END;
CREATE INDEX IF NOT EXISTS desktop_actions_on_host ON desktop_actions(host_id,state);
CREATE VIEW IF NOT EXISTS unresolved_computer_runs AS
 SELECT run_id FROM desktop_actions WHERE state IN ('unknown','dispatching','reviewed')
 UNION SELECT run_id FROM browser_steps WHERE state IN ('started','unknown');
CREATE TABLE IF NOT EXISTS desktop_reviews(
 action_id TEXT PRIMARY KEY REFERENCES desktop_actions(action_id), actor TEXT NOT NULL,
 operation TEXT NOT NULL, disposition TEXT NOT NULL, proof_digest TEXT NOT NULL, reviewed_ms INTEGER NOT NULL,
 UNIQUE(actor,operation));
CREATE TRIGGER IF NOT EXISTS desktop_reviews_immutable BEFORE UPDATE ON desktop_reviews
BEGIN SELECT RAISE(ABORT,'immutable review'); END;
CREATE TRIGGER IF NOT EXISTS desktop_reviews_keep BEFORE DELETE ON desktop_reviews
BEGIN SELECT RAISE(ABORT,'immutable review'); END;
CREATE TRIGGER IF NOT EXISTS desktop_fence_lease AFTER UPDATE OF lease_owner,lease_epoch ON queue_entries
 WHEN NEW.lease_epoch!=OLD.lease_epoch OR NEW.lease_owner IS NOT OLD.lease_owner
BEGIN
 UPDATE desktop_requests SET state='cancelled' WHERE run_id=NEW.run_id AND state IN ('active','reserving','queued','releasing');
END;
CREATE TRIGGER IF NOT EXISTS desktop_fence_console AFTER UPDATE OF bridge_instance,console_generation,registration_id ON desktop_hosts
 WHEN NEW.bridge_instance!=OLD.bridge_instance OR NEW.console_generation!=OLD.console_generation OR NEW.registration_id!=OLD.registration_id
BEGIN
 UPDATE desktop_requests SET state='quarantined' WHERE host_pool=NEW.host_id AND state IN ('active','reserving','releasing');
 UPDATE desktop_requests SET state='cancelled' WHERE host_pool=NEW.host_id AND state='queued';
END;
CREATE TRIGGER IF NOT EXISTS browser_reviews_immutable BEFORE UPDATE ON browser_steps
 WHEN OLD.state='reviewed' BEGIN SELECT RAISE(ABORT,'immutable browser review'); END;
CREATE TRIGGER IF NOT EXISTS browser_reviews_keep BEFORE DELETE ON browser_steps
 WHEN OLD.state='reviewed' BEGIN SELECT RAISE(ABORT,'immutable browser review'); END;
CREATE TABLE IF NOT EXISTS desktop_operation_metrics(
 request_id TEXT PRIMARY KEY REFERENCES desktop_requests(request_id),
 operation TEXT NOT NULL CHECK(operation IN ('inspect','edit_copy','export')));
CREATE INDEX IF NOT EXISTS desktop_segment_events ON desktop_events(run_id,safe_payload,kind,at_ms);
-- A browser call waiting for a slot must not overtake another effect or
-- continue on a manually closed run, even when the intents differ.
CREATE TRIGGER IF NOT EXISTS browser_exclusive_effect BEFORE INSERT ON browser_steps
 WHEN NEW.state='started' AND (
 EXISTS(SELECT 1 FROM unresolved_computer_runs WHERE run_id=NEW.run_id)
 OR EXISTS(SELECT 1 FROM browser_steps WHERE run_id=NEW.run_id AND state='reviewed')
 OR EXISTS(SELECT 1 FROM desktop_actions WHERE run_id=NEW.run_id AND state='reviewed')
 OR EXISTS(SELECT 1 FROM desktop_requests WHERE run_id=NEW.run_id AND state IN ('queued','reserving','active','releasing')))
 BEGIN SELECT RAISE(ABORT,'computer_effect_pending'); END;

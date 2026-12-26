CREATE TABLE IF NOT EXISTS collab_roots (
    root_id TEXT PRIMARY KEY,
    origin_key TEXT NOT NULL UNIQUE,
    requester_id TEXT NOT NULL,
    department_id TEXT NOT NULL,
    project_id TEXT,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    deadline_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('active','held','closed')),
    policy_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS collab_work_items (
    work_id TEXT PRIMARY KEY,
    root_id TEXT NOT NULL REFERENCES collab_roots(root_id),
    parent_id TEXT,
    intent_key TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    acceptance_json TEXT NOT NULL,
    eligibility_json TEXT NOT NULL,
    root_revision INTEGER NOT NULL,
    version INTEGER NOT NULL DEFAULT 1 CHECK(version > 0),
    state TEXT NOT NULL CHECK(state IN
        ('blocked','ready','assigned','review','satisfied','cancelled')),
    owner_agent_id TEXT,
    owner_epoch INTEGER NOT NULL DEFAULT 0 CHECK(owner_epoch >= 0),
    active_run_id TEXT UNIQUE REFERENCES task_runs(run_id),
    UNIQUE(root_id, work_id),
    UNIQUE(root_id, intent_key),
    FOREIGN KEY(root_id, parent_id) REFERENCES collab_work_items(root_id, work_id),
    CHECK(parent_id IS NULL OR parent_id <> work_id),
    CHECK((state='assigned' AND owner_agent_id IS NOT NULL AND active_run_id IS NOT NULL)
       OR (state<>'assigned' AND owner_agent_id IS NULL AND active_run_id IS NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS collab_one_top
    ON collab_work_items(root_id) WHERE parent_id IS NULL;
CREATE INDEX IF NOT EXISTS collab_ready
    ON collab_work_items(root_id, state, parent_id);
CREATE TABLE IF NOT EXISTS collab_dependencies (
    root_id TEXT NOT NULL, work_id TEXT NOT NULL, requires_id TEXT NOT NULL,
    PRIMARY KEY(root_id, work_id, requires_id),
    FOREIGN KEY(root_id, work_id) REFERENCES collab_work_items(root_id, work_id),
    FOREIGN KEY(root_id, requires_id) REFERENCES collab_work_items(root_id, work_id),
    CHECK(work_id <> requires_id)
);
CREATE INDEX IF NOT EXISTS collab_unblock
    ON collab_dependencies(root_id, requires_id);
CREATE TABLE IF NOT EXISTS collab_work_runs (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(run_id),
    work_id TEXT NOT NULL REFERENCES collab_work_items(work_id),
    root_revision INTEGER NOT NULL, owner_epoch INTEGER NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('origin','executor','discussion','callback')),
    bound_at_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS collab_one_executor_per_epoch
    ON collab_work_runs(work_id, owner_epoch) WHERE role='executor';

CREATE TABLE IF NOT EXISTS collab_schema(version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS collab_policy_revisions(
 department_id TEXT PRIMARY KEY REFERENCES departments(id), revision INTEGER NOT NULL CHECK(revision>=0)
);
CREATE TABLE IF NOT EXISTS collab_work_sources(
 source_kind TEXT NOT NULL, source_key TEXT NOT NULL, work_id TEXT NOT NULL REFERENCES collab_work_items(work_id),
 root_revision INTEGER NOT NULL, input_digest TEXT NOT NULL, authority_ref TEXT, source_job TEXT, target_job TEXT,
 PRIMARY KEY(source_kind,source_key)
);
CREATE INDEX IF NOT EXISTS collab_sources_work ON collab_work_sources(work_id);
CREATE TABLE IF NOT EXISTS collab_operations(
 operation_key TEXT PRIMARY KEY, work_id TEXT NOT NULL REFERENCES collab_work_items(work_id),
 root_revision INTEGER NOT NULL, owner_epoch INTEGER NOT NULL, input_digest TEXT NOT NULL,
 scope_digest TEXT NOT NULL, resource_key TEXT NOT NULL, approval_id TEXT, external_key TEXT NOT NULL,
 run_id TEXT NOT NULL REFERENCES task_runs(run_id), state TEXT NOT NULL CHECK(state IN
 ('reserved','in_flight','unknown','confirmed','no_effect')), receipt TEXT, updated_at_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS collab_exclusive_resource ON collab_operations(resource_key)
 WHERE state IN ('reserved','in_flight','unknown');
CREATE INDEX IF NOT EXISTS collab_work_operations ON collab_operations(work_id,state);
CREATE TABLE IF NOT EXISTS collab_operation_events(
 operation_key TEXT NOT NULL REFERENCES collab_operations(operation_key), event_key TEXT NOT NULL,
 digest TEXT NOT NULL, actor_id TEXT NOT NULL, owner_epoch INTEGER NOT NULL, recorded_at_ms INTEGER NOT NULL,
 PRIMARY KEY(operation_key,event_key)
);
CREATE TABLE IF NOT EXISTS collab_budget_events(
 root_id TEXT NOT NULL REFERENCES collab_roots(root_id), metric TEXT NOT NULL, event_key TEXT NOT NULL,
 parent_id TEXT, work_id TEXT, delta INTEGER NOT NULL, policy_revision INTEGER NOT NULL, recorded_at_ms INTEGER NOT NULL,
 PRIMARY KEY(root_id,metric,event_key)
);
CREATE INDEX IF NOT EXISTS collab_events_work ON collab_budget_events(work_id,metric);
CREATE TABLE IF NOT EXISTS collab_model_attempts(
 call_id TEXT NOT NULL, attempt_no INTEGER NOT NULL CHECK(attempt_no>0),
 root_id TEXT NOT NULL REFERENCES collab_roots(root_id), run_id TEXT NOT NULL, purpose TEXT NOT NULL,
 reserved_limit INTEGER NOT NULL CHECK(reserved_limit>0), completion_tokens INTEGER NOT NULL DEFAULT 0,
 reasoning_tokens INTEGER NOT NULL DEFAULT 0, pool_wait_ms INTEGER NOT NULL DEFAULT 0,
 prompt_tokens INTEGER NOT NULL DEFAULT 0, cached_tokens INTEGER NOT NULL DEFAULT 0,
 state TEXT NOT NULL CHECK(state IN ('reserved','sent','settled','released','unknown')),
 receipt_digest TEXT, would_reject INTEGER NOT NULL DEFAULT 0, sent_at_ms INTEGER, updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(call_id, attempt_no)
);
CREATE INDEX IF NOT EXISTS collab_attempts_root ON collab_model_attempts(root_id,state);

-- Include implicit parent waits in the prerequisite graph.
CREATE TRIGGER IF NOT EXISTS collab_no_cycle BEFORE INSERT ON collab_dependencies
BEGIN
 SELECT RAISE(ABORT,'dependency_cycle') WHERE EXISTS(
  WITH RECURSIVE reachable(id) AS (
    VALUES(NEW.requires_id)
    UNION SELECT d.requires_id FROM collab_dependencies d JOIN reachable r ON r.id=d.work_id
    UNION SELECT w.work_id FROM collab_work_items w JOIN reachable r ON r.id=w.parent_id
  ) SELECT 1 FROM reachable WHERE id=NEW.work_id
 );
END;
CREATE TRIGGER IF NOT EXISTS collab_work_terminal AFTER UPDATE OF state ON task_runs
 WHEN NEW.state<>OLD.state AND NEW.state IN ('failed','cancelled','interrupted','completed','needs_review','partially_completed','budget_exceeded','recovery_required')
BEGIN
 UPDATE collab_operations SET state=CASE state WHEN 'reserved' THEN 'no_effect' ELSE 'unknown' END,updated_at_ms=NEW.updated_at_ms
  WHERE run_id=NEW.run_id AND state IN ('reserved','in_flight');
 UPDATE collab_work_items SET state=CASE
    WHEN EXISTS(SELECT 1 FROM collab_operations o WHERE o.work_id=collab_work_items.work_id AND o.state IN ('unknown','in_flight')) THEN 'review'
    WHEN NEW.state='completed' AND CASE WHEN json_valid(NEW.result_json) THEN
      json_extract(NEW.result_json,'$.turn_finished')=1 AND coalesce(json_extract(NEW.result_json,'$.truncated'),0)=0
      AND json_array_length(NEW.result_json,'$.tools')>0 AND NOT EXISTS(
        SELECT 1 FROM json_each(NEW.result_json,'$.tools') WHERE json_extract(value,'$.reported_error')=1)
      AND json_extract(NEW.result_json,'$.verified')=1 AND json_extract(NEW.result_json,'$.verification.independent_evidence')=1
      AND json_extract(NEW.result_json,'$.verification.passed')=1 AND json_extract(NEW.result_json,'$.failure') IS NULL END THEN 'satisfied'
    WHEN NEW.state='cancelled' THEN 'cancelled' ELSE 'review' END,
    version=version+1,owner_agent_id=NULL,active_run_id=NULL
  WHERE active_run_id=NEW.run_id AND owner_agent_id=NEW.agent_id
    AND owner_epoch=(SELECT owner_epoch FROM collab_work_runs WHERE run_id=NEW.run_id)
    AND root_revision=(SELECT revision FROM collab_roots r WHERE r.root_id=collab_work_items.root_id);
END;
CREATE TRIGGER IF NOT EXISTS collab_release AFTER UPDATE OF state ON collab_work_items
 WHEN NEW.state IN ('satisfied','cancelled','review') AND NEW.state<>OLD.state
BEGIN
 INSERT OR IGNORE INTO collab_budget_events
  SELECT root_id,'release',event_key,parent_id,work_id,-1,policy_revision,CAST(unixepoch('subsec')*1000 AS INTEGER)
  FROM collab_budget_events b WHERE metric='branch' AND work_id=NEW.work_id AND NOT EXISTS(
    SELECT 1 FROM collab_budget_events r WHERE r.root_id=b.root_id AND r.metric='release' AND r.event_key=b.event_key)
    AND NOT EXISTS(
    SELECT 1 FROM collab_operations o WHERE o.work_id=NEW.work_id AND o.state IN ('in_flight','unknown'));
 UPDATE collab_work_items SET state='ready',version=version+1 WHERE state='blocked' AND root_id=NEW.root_id
 AND work_id IN (SELECT work_id FROM collab_dependencies WHERE requires_id=NEW.work_id)
 AND NOT EXISTS(SELECT 1 FROM collab_dependencies d JOIN collab_work_items w ON w.work_id=d.requires_id
    WHERE d.work_id=collab_work_items.work_id AND (w.state<>'satisfied' OR w.root_revision<>NEW.root_revision));
END;

CREATE UNIQUE INDEX IF NOT EXISTS collab_one_approval ON collab_operations(approval_id) WHERE approval_id IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS collab_fence_attempts AFTER UPDATE OF state ON task_runs
 WHEN NEW.state<>OLD.state AND NEW.state IN ('failed','cancelled','interrupted','completed','needs_review','partially_completed','budget_exceeded','recovery_required')
BEGIN
 UPDATE collab_model_attempts SET state=CASE state WHEN 'reserved' THEN 'released' ELSE 'unknown' END,updated_at_ms=NEW.updated_at_ms
 WHERE run_id=NEW.run_id AND state IN ('sent','reserved');
END;
CREATE INDEX IF NOT EXISTS collab_model_run ON collab_model_attempts(run_id,state);
CREATE TRIGGER IF NOT EXISTS collab_require_ready BEFORE INSERT ON collab_dependencies
BEGIN
 SELECT RAISE(ABORT,'invalid_dependency') WHERE NOT EXISTS(
 SELECT 1 FROM collab_work_items w JOIN collab_roots r USING(root_id) JOIN collab_work_items p USING(root_id)
 WHERE w.work_id=NEW.work_id AND p.work_id=NEW.requires_id AND r.root_id=NEW.root_id AND r.state='active'
 AND w.state IN ('blocked','ready') AND r.revision=w.root_revision AND p.root_revision=w.root_revision);
END;
CREATE TRIGGER IF NOT EXISTS collab_block AFTER INSERT ON collab_dependencies
BEGIN
 UPDATE collab_work_items SET state='blocked',version=version+1 WHERE work_id=NEW.work_id AND state='ready'
 AND EXISTS(SELECT 1 FROM collab_work_items WHERE work_id=NEW.requires_id AND state<>'satisfied');
END;
CREATE TRIGGER IF NOT EXISTS collab_fixed_dependency BEFORE UPDATE ON collab_dependencies
BEGIN SELECT RAISE(ABORT,'immutable_dependency'); END;

CREATE TABLE IF NOT EXISTS collab_approval_events(
 approval_id TEXT PRIMARY KEY, work_id TEXT NOT NULL REFERENCES collab_work_items(work_id),created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS collab_approval_window ON collab_approval_events(work_id,created_at_ms);
CREATE TABLE IF NOT EXISTS collab_employee_sessions(
 root_id TEXT PRIMARY KEY REFERENCES collab_roots(root_id),session_id TEXT NOT NULL,principal_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS collab_escalations(
 root_id TEXT PRIMARY KEY REFERENCES collab_roots(root_id),work_id TEXT NOT NULL REFERENCES collab_work_items(work_id),
 reason_code TEXT NOT NULL, session_id TEXT, principal_id TEXT NOT NULL, question TEXT, created_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS shared_findings(
 finding_id TEXT PRIMARY KEY,department_id TEXT NOT NULL REFERENCES departments(id),repo TEXT NOT NULL,file_path TEXT NOT NULL,
 symptom_digest TEXT NOT NULL,target_commit_sha TEXT NOT NULL,tool_digest TEXT NOT NULL,reported_by TEXT NOT NULL,created_at_ms INTEGER NOT NULL,
 UNIQUE(department_id,repo,file_path,symptom_digest)
);

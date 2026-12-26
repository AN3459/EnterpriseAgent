CREATE TABLE IF NOT EXISTS workflow_definitions(
 definition_id TEXT NOT NULL,
 version INTEGER NOT NULL CHECK(version > 0),
 department_id TEXT NOT NULL,
 name TEXT NOT NULL,
 script_body TEXT NOT NULL,
 script_digest TEXT NOT NULL,
 args_schema_json TEXT NOT NULL DEFAULT '{}',
 phases_json TEXT NOT NULL DEFAULT '[]',
 allowed_jobs_json TEXT NOT NULL DEFAULT '[]',
 allowed_tools_json TEXT NOT NULL DEFAULT '[]',
 budget_json TEXT NOT NULL DEFAULT '{}',
 approved_by TEXT,
 status TEXT NOT NULL DEFAULT 'draft' CHECK(status IN ('draft','published','revoked')),
 created_at_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL,
 PRIMARY KEY(definition_id, version)
);
CREATE TABLE IF NOT EXISTS workflow_runs(
 workflow_run_id TEXT PRIMARY KEY,
 root_run_id TEXT NOT NULL,
 definition_id TEXT NOT NULL,
 definition_version INTEGER NOT NULL,
 department_id TEXT NOT NULL,
 requester_id TEXT NOT NULL,
 current_phase TEXT,
 journal_path TEXT NOT NULL,
 args_json TEXT NOT NULL,
 state TEXT NOT NULL,
 result_json TEXT,
 created_at_ms INTEGER NOT NULL,
 updated_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_step_ledger(
 workflow_run_id TEXT NOT NULL REFERENCES workflow_runs(workflow_run_id),
 step_key TEXT NOT NULL,
 child_run_id TEXT,
 job_code TEXT NOT NULL,
 agent_id TEXT NOT NULL,
 input_digest TEXT NOT NULL,
 output_json TEXT,
 status TEXT NOT NULL,
 model_turn_status TEXT,
 run_state TEXT,
 verified INTEGER,
 evidence_json TEXT,
 external_receipt TEXT,
 tokens_used INTEGER NOT NULL DEFAULT 0,
 duration_ms INTEGER NOT NULL DEFAULT 0,
 recorded_at_ms INTEGER NOT NULL,
 PRIMARY KEY(workflow_run_id, step_key)
);
CREATE TABLE IF NOT EXISTS routine_bindings(
 routine_id TEXT PRIMARY KEY,
 definition_id TEXT NOT NULL,
 definition_version INTEGER NOT NULL,
 department_id TEXT NOT NULL,
 agent_id TEXT NOT NULL,
 authority_scope TEXT NOT NULL,
 created_at_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS routine_trigger_dedup(
 routine_id TEXT NOT NULL,
 schedule_key TEXT NOT NULL,
 workflow_run_id TEXT,
 session_id TEXT,
 status TEXT NOT NULL,
 triggered_at_ms INTEGER NOT NULL,
 PRIMARY KEY(routine_id, schedule_key)
);
CREATE TABLE IF NOT EXISTS maintenance_items(
 item_key TEXT PRIMARY KEY,
 department_id TEXT NOT NULL,
 project_id TEXT NOT NULL,
 advisory_id TEXT NOT NULL,
 package_name TEXT NOT NULL,
 status TEXT NOT NULL,
 owner_principal_id TEXT,
 pr_ref TEXT,
 deferred_until_ms INTEGER,
 updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS department_routines(
 routine_id TEXT PRIMARY KEY REFERENCES routine_bindings(routine_id), rotation_agent_ids TEXT NOT NULL,
 job_code TEXT NOT NULL, fire_index INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS routine_duty(
 routine_id TEXT NOT NULL,schedule_key TEXT NOT NULL,department_id TEXT NOT NULL,job_code TEXT NOT NULL,
 fire_index INTEGER NOT NULL,agent_id TEXT NOT NULL,
 PRIMARY KEY(routine_id,schedule_key),
 FOREIGN KEY(routine_id,schedule_key) REFERENCES routine_trigger_dedup(routine_id,schedule_key)
);

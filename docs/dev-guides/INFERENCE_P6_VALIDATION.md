# P6 Validation Report — Leader Dispatch, Skill Governance & Enterprise Rhai Workflow Host

Date: 2026-12-13  
Parent Guide: `docs/dev-guides/DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md` (Chapter 9)  
Handoff Track: `docs/dev-guides/INFERENCE_HANDOFF.txt` (Stage 2 / P6)

## 1. Implemented Scope

### 1.1 Enterprise Skill Governance
- **`crates/ea-protocol/src/lib.rs`**: Extended `SkillRecord` with `version`, `content_digest`, `allowed_job_codes`, `required_tools`, and `revoked` (default-compatible serde fields).
- **`crates/ea-extensions/src/skills.rs`**: Added BLAKE3 content digest computation, `.revoked` marker lifecycle (`SkillRegistry::revoke_skill`, `is_revoked`), enterprise execution resolution (`SkillRegistry::resolve_for_execution`) where global `<data_dir>/skills` takes precedence over workspace copies and checks allowlist + `allowed_job_codes` + version + revocation, and `format_catalog_block_scoped`.
- **`crates/ea-core/src/{session.rs, tools/mod.rs, tools/enterprise.rs}`**: Added `skill_job_code` and `skill_allowlist` to `SessionRuntimeConfig`/`ToolExecEnv`, and wired `execute_activate_skill` through `SkillRegistry::resolve_for_execution` so unauthorized/revoked activations return deterministic `Error: skill_unauthorized` / `Error: skill_revoked`.

### 1.2 Leader Dispatch, Group Routing & Delegation Guardrails
- **`crates/ea-gateway/src/dispatch.rs`**:
  - Added `POST /api/departments/{id}/dispatch` enforcing direct specialist bypass (`leader_calls == 0`), deterministic `/status` lookup from persisted `task_runs` (0 LLM calls), published workflow routing, invalid explicit recipient rejection without silent reroute, and Leader triage (`leader_calls == 1`).
  - Added shared `resolve_group_dispatch` enforcing Group `@mention` -> reply-to -> Group Primary fallback independent of `departments.leader_agent_id`, plus `resolve_independent_qa_job`.
- **`crates/ea-core/src/bot_router.rs` & `crates/ea-core/src/tools/bot_collab.rs` & `crates/ea-gateway/src/bot_router_impl.rs`**:
  - Added `root_run_id`, `parent_step_key`, `audience_scope`, and `expected_job_code` on `BotSendPromptRequest`.
  - Enforced same-job self-delegation blocking and strict independent QA job separation (`Independent QA job required; escalate to human review`) in scoped department delegations.
  - Transitioned blocking parent runs cleanly through `waiting_child` lease-keeping state in `ExecutionStore` (`execution.sql` & `execution_store.rs`).
- **Group Room & Queue Fixes Discovered Under E2E Testing**:
  - `crates/ea-gateway/src/workspace_resolver.rs`: Allowed shared Group Room workers (`gw_*`, `caller_id = None`, canonicalized inside `<data_dir>/workspaces/rooms`) in `WorkspaceResolver::check` while keeping private department isolation intact.
  - `crates/ea-gateway/src/team_bot_queue.rs`: Emitted `EventMsg::TurnDequeued` when `durable && lease.is_none()` prevents lease acquisition so waiting group/delegation callers fail fast instead of hanging.
  - `crates/ea-gateway/src/group_room.rs`: Updated `find_message_by_event_or_seq` to prefer exact `event_seq` match across all room history before falling back to sequential `seq` so newer human messages never shadow earlier agent `event_seq` reply targets.

### 1.3 Enterprise Rhai Workflow Gateway Host & Department Routines
- **`crates/ea-core/src/workflow.rs`**: Added async `WorkflowHost` trait (`spawn_agent`, `render_template`, `git_diff_since`, `on_phase`, `on_log`), `run_enterprise_workflow_with_host`, and explicit `Unsupported` returns for unimplemented host primitives.
- **`crates/ea-gateway/src/{workflow.sql, workflow_host.rs, lib.rs}`**:
  - Persisted `workflow_definitions` (draft/published/revoked, dry-run validation via `validate_script`), `workflow_runs`, `workflow_step_ledger`, `routine_bindings`, `routine_triggers`, and `maintenance_items`.
  - Implemented `GatewayWorkflowHost` rejecting script `model` overrides and `fork_context`, enforcing `allowed_jobs`, validating independent QA steps (`dev != qa`), recording child runs + step ledgers (`child_run_id`, `input_digest`, `tokens_used`, `output`), supporting cooperative cancel and ledger/journal replay.
  - Added gateway routes:
    - `POST /api/departments/{id}/workflows`
    - `POST /api/departments/{id}/workflows/{def_id}/runs`
    - `GET /api/workflow-runs/{id}`
    - `POST /api/workflow-runs/{id}/cancel`
    - `POST /api/routines/{id}/bind-workflow`
    - `GET /api/departments/{id}/maintenance-items`
  - Wired `execute_routine` workflow binding with trigger deduplication (`schedule:` keys), zero-pending-work noop completion (0 LLM calls, `last_session_id = None`), `source_unavailable` -> `needs_review` (0 LLM calls), and rejection of unbound inline `rhai:` scripts (`unapproved_rhai_script`).

## 2. Verified Flows & Automated Tests

All commands below were executed on 2026-12-13 after the final code edit and passed with **0 failures** and **0 warnings**:

1. **Integration & E2E Suites**
   ```bash
   cargo test --workspace --locked \
     --test leader_dispatch \
     --test workflow_gateway_host \
     --test department_routines \
     --test durable_run_recovery \
     --test group_boro_and_brain_docs \
     --test routine_main_chat_and_os_notification \
     --test team_bot_completion \
     --jobs 4
   ```
   - `department_routines`: **2 passed, 0 failed** (`routine_zero_pending_noop_and_trigger_dedup`, `flow_b_oss_scheduled_maintenance_two_projects_and_idempotent_prs`)
   - `durable_run_recovery`: **13 passed, 0 failed**
   - `group_boro_and_brain_docs`: **6 passed, 0 failed**
   - `leader_dispatch`: **3 passed, 0 failed** (`explicit_specialist_and_group_routing_zero_leader_calls`, `same_job_self_delegation_blocked_and_independent_qa_enforced`, `skill_version_scope_and_emergency_revocation`)
   - `routine_main_chat_and_os_notification`: **2 passed, 0 failed**
   - `team_bot_completion`: **5 passed, 0 failed**
   - `workflow_gateway_host`: **2 passed, 0 failed** (`workflow_security_cancel_budget_unsupported_and_replay`, `flow_a_bulk_employee_import_requirement_to_pr_with_qa_retry`)
   - **Total**: **33 passed, 0 failed, 0 ignored** (0 warnings)

2. **Library Unit Suites**
   ```bash
   cargo test -p ea-extensions -p ea-core -p ea-scheduler --lib --locked --jobs 4
   ```
   - `ea_core`: **24 passed, 0 failed**
   - `ea_extensions`: **12 passed, 0 failed**
   - `ea_scheduler`: **3 passed, 0 failed**
   - **Total**: **39 passed, 0 failed, 0 ignored**

### Verified Flows Summary
- **Flow A (`flow_a_bulk_employee_import_requirement_to_pr_with_qa_retry`)**: Multi-phase (`pm` -> `arch` -> `dev` -> `qa` reject -> `dev` fix -> `qa` approve -> PR delivery) completed with distinct `dev` and `qa` agents, per-step `child_run_id`, `input_digest`, `tokens_used`, and structured JSON outputs.
- **Flow B (`flow_b_oss_scheduled_maintenance_two_projects_and_idempotent_prs`)**: 2-project scheduled advisory scan persisted 2 `maintenance_items` with PR refs and updated item statuses across reruns idempotently without duplicate PRs.

## 3. Deferred to Subsequent Stages
- **P7 (Chapter 10)**: Proactive Leader messaging (`proactive.rs`, `proactive_messages`, reply-to-resume, `/api/proactive-messages/{id}/responses`), `apps/desktop` layered wiring (notification center, ops dashboard, department management console, 3-locale i18n, zero-emoji dual-theme polish), `npm test`, `npm run smoke`, and `leader_proactive_chat.rs`.
- **P8 (Chapters 11–12)**: Operations scripts (`deploy/mac-mini-daemon.sh`, `pack-daemon-bundle.sh`, `build-client-installer.{sh,ps1}`, `ea-daemon/src/main.rs`), preflight/drain/backup/restore/benchmark docs, and final full workspace verification (`cargo test --workspace --features notify/macos_kqueue --locked`).

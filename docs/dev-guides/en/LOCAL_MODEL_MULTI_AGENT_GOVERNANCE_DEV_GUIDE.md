# EnterpriseAgent Local Open-Source Model Multi-Agent Governance & Scaling Development Guide (Phase 3 + Phase 1/2 Canonical Spec)

Baseline commit: `14676a5` (`main`, 2026-12-25).  
Chinese counterpart: [../LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md](../LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md).  
Status: **Implementation-ready specification** (English canonical edition for automated coding agents). Current live behavior remains governed by [SYSTEM_DESIGN.md](../SYSTEM_DESIGN.md) until each batch lands with matching code, tests, and `SYSTEM_DESIGN.md` updates in the same commit.

**Batch 1 implementation** (`1A-01..03`, `1B-01..04`, `1C-01..04`). Section 2.1 supersedes the unconditional same-key conflict rule in the earlier collaboration guide §7.2. The gateway advertises `bot_message_requests_v2` and `bot_delivery_projection_v1`. Both historical employee origins, `human` and `principal`, receive thread-only replies. Existing-thread v1 requests retain receipt replay semantics. First sends and requests with either side at v2 require matching digests. Legacy first sends with unknown provenance are never matched across threads. Recovery reuses only revalidated, never-started queue rows and never recreates an accepted inbox task. See [bot_delivery_reconciliation](../../../crates/ea-gateway/tests/bot_delivery_reconciliation.rs).

**Batch 2 implementation** (`3A-01..04`). Existing v1 threads alone support the explicit `action_required=true` override. Use `question` or `delegation` for action. Git isolation failures reject the subagent before inference. Nonempty diffs including new files are archived in `subagent_patches/<sub_id>.patch`. A direct gate may name an authorized managed department session with no project. Otherwise provision the department mirror at `<data_dir>/rd_mirrors/<BLAKE3(department_id)>/<BLAKE3(repo)>` using lowercase hex digests of the exact UTF-8 identifiers. Only this operator-controlled repository may fetch its configured `origin` on a cache miss. A missing target goes to review. Each reviewer receives a separate detached checkout and the offline receipt. The webhook configuration accepts `pregate_short_circuit` (default true) for added-line secrets. Exact direct npm runtime dependencies with critical offline advisories block automatically. Ambiguous versions and development dependencies remain review inputs. A new SHA supersedes an active branch or PR in the same admission transaction as webhook deduplication. The workflow token is keyed by the pipeline's unique workflow ID. General reads share three permits per host and verdicts reserve two per department and host, retrying 429 and 5xx up to three attempts. See [gateway tests](../../../crates/ea-gateway/tests/rd_pipeline_shared_specs_and_gitea_gates.rs).

**Batch 3 implementation** (`2A-01..02`, `2B-01..04`, `2C-01..04`, `U-01..02`). [Gateway ownership](../../../crates/ea-gateway/src/collaboration/mod.rs) records business roots separately from execution lineage. Use `[collaboration]` to select `department_ids` (empty selects all). `work_enabled` defaults to false and `budget_mode` to `off`. Start with `observe`. A zero `max_active_work_items_per_root` derives the cap from the local pool. When enabled, only a single designated executor may act per epoch. Registered file, patch, Office, shell and shared publication adapters check ownership again immediately before writing. Unregistered writers require human review. Unknown outcomes retain the resource lock. Each physical provider attempt reserves generated tokens separately. Reasoning is a subset of the generated total, estimated at four UTF-8 bytes per token if the breakdown is absent. The Desktop policy editor requires `collab_policy_revision_v1` and a strong ETag. See [signed ingress and inference tests](../../../crates/ea-gateway/tests/collaboration_governance.rs) and [transaction tests](../../../crates/ea-gateway/src/collaboration/tests.rs).

**Batch 4 implementation** (`3B-01`, `3B-02`). Every verification attempt gets a fresh session and a host-built prompt with authorized pinned requirements, local checkout and offline receipt. [EvidenceEnvelope](../../../crates/ea-gateway/src/evidence.rs) separates raw tool signals from 1,024-byte commentary. Identical tool, input, output and commit tuples count once. The [rule lifecycle](../../../crates/ea-extensions/src/memory/lifecycle.rs) limits coaching and group profiles to 12 active rules and 3,200 UTF-8 bytes. Upgrades retain the newest rules and archive overflow in `memory_rule_archive`. Temporary coaching requires a human marker and a 7- or 14-day selection. Expired rows disappear from recall and move to `memory_expired` with a deterministic summary rebuild on access. Idle consolidation can append only `[bot_hypothesis]` logs (10 entries, seven days). See [workflow tests](../../../crates/ea-gateway/tests/workflow_gateway_host.rs) and [rule tests](../../../crates/ea-gateway/tests/rule_lifecycle.rs).

**Batch 5 implementation** (`3C-01`, `3C-02`). [Workflow dispatch](../../../crates/ea-core/src/workflow.rs) uses the engine journal sequence. The stored v1 script remains replayable. Standard v2 overlaps two detached gate worktrees, with inference limited by the scheduler and all verification shells sharing `inference.max_heavy_test_runners` (1–4, default 1, set before startup). [Group routing](../../../crates/ea-gateway/src/dispatch.rs) isolates read-only advisors from the primary actor. A routine binding accepts ordered same-job `rotation_agent_ids`. [Shared findings](../../../crates/ea-gateway/src/bot_conversations/findings.rs) accept `repo`, `file_path`, `symptom_digest`, `target_commit_sha` and `tool_digest` at `POST /api/departments/{id}/shared-findings` or in a gate's `bot_message_send.payload_ref` with `kind=finding`. A gate may also send a JSON `body` containing `kind=finding`, `file_path` and `symptom`. The host hashes the symptom and binds the live repository, SHA and latest local evidence receipt. [Escalation](../../../crates/ea-gateway/src/collaboration/progress.rs) holds ambiguous requirements pending an employee decision and new spec pin. Policy blocks go to the department owner. Three unchanged handoffs or six approvals in ten minutes stop automation. `GET /api/departments/{id}/rd-pipeline/status` returns per-run telemetry. Setup starts at pipeline creation, decode includes provider overhead after queueing, and a missing denominator yields a null percentage. [Overlap and replay](../../../crates/ea-gateway/tests/workflow_gateway_host.rs) and [governance tests](../../../crates/ea-gateway/tests/collaboration_governance.rs) run via `python3 scripts/rust-test.py --scope case -p ea-gateway --test workflow_gateway_host --test collaboration_governance`.

---

## 0. Core Deployment Premise & Architectural Constraints

### 0.1 Primary Compute Premise: On-Premise Local Open-Source Models

`EnterpriseAgent` targets **internal enterprise deployments** powered primarily by **locally hosted open-source weights** (`OpenAiCompat` endpoints such as Mac Studio 256 GB `mlx-lm` / `llama.cpp`, or on-premise GPU servers running `vLLM` / `SGLang` with models in the 14B–70B dense or 30B–235B MoE class, with `enterprise.cloud_fallback_enabled = false` in [deploy/enterprise.example.toml](../../../deploy/enterprise.example.toml)).

Empirical findings from Anthropic's *Evidence from scaling agents at Anthropic* (2026-12-15) and *The political economy of multi-agent governance* (2026-12-09, Appendices A–D) interact sharply with local open-source hardware realities:

1. **Physical Slot Scarcity (`max_in_flight = 1..4`) & Delayed Power Law ($T(N) = t_0 + W / N^\lambda$)**:
   - Local GPU/Unified-Memory pools operate like the "single microscope" hardware bottleneck: spawning multiple pure-LLM agents concurrently on a 1-slot pool yields **zero wall-clock LLM speedup**, pays **2.5x early setup token overhead**, evicts KV prefix caches, and starves interactive human turns (`short Q&A TTFT P95 <= 10s`).
   - **Rule**: Allocate VRAM to **one stronger local model at low concurrency (`1..2`)** rather than swarming smaller models. Only parallelize across **CPU/Disk Tool I/O vs. GPU Inference** (e.g., `@qa-verifier` running `run_shell` tests on CPU while `@secops` runs audit inference on GPU), and gate pure-LLM fan-out strictly by `inference.max_in_flight`.
2. **KV Prefix Cache Preservation Is Mandatory**:
   - Prefill latency dominates local TTFT. Static tool definitions (`full-v1`, `full-v2`, `full-v3` in [crates/ea-core/src/session.rs](../../../crates/ea-core/src/session.rs#L1157)) and `STATIC_SYSTEM_PROMPT` **must remain byte-identical**. All collaboration state, pinned specs, blind-review scopes, and evidence envelopes must enter via dynamic user/tool messages at the prompt tail.
3. **Zero Reliance on Prompt-Level Multi-Agent Etiquette (The "Haiku Table B3" Failure Mode)**:
   - Mid-sized open-source models exhibit weak multi-agent theory-of-mind. Under uncoordinated group channels or simple timeout locks, smaller models duplicate irreversible actions **97%–100% of the time** and frequently disobey soft instructions like *"Do not reply to this notice"*.
   - **Rule**: Enforce coordination in **Rust + SQLite transactions**, never via prompt politeness. Pure `notice`/`result` deliveries must invoke **0 LLM turns**; expired work leases must assign **1 deterministic specialist per epoch** after side-effect reconciliation; multi-`@mention` group turns must designate **1 `primary_actor`** while forcing peers into read-only `Advisory` mode.
4. **Compact Context Windows (`16K–32K`) Amplify Rule Proliferation & Information Cascades**:
   - `interactive_context_tokens = 16384` and `task_context_tokens = 32768` leave zero room for unbounded rule accumulation (`20:1` add-to-delete ratio) or chatty peer rationalizations (which caused **69%–92% consensus error rates** on shared message boards, even when models quoted raw signals alongside commentary).
   - **Rule**: Enforce hard rule caps + Sunset TTL (`expires_at_ms`), strip peer/developer narrative prose during first-pass verification (**Blind Evidence-First Review**), and run **0-Token deterministic Rust pre-gates** before waking local LLM reviewers.
5. **Reasoning-Token (`<think>`) & Ceremony Circuit Breakers**:
   - Local open-source thinking models (e.g., DeepSeek-R1 / Qwen3 thinking) emit `reasoning_content` tokens that consume decode time and output budgets. Accounting must track `reasoning_tokens` and `pool_wait_ms` explicitly, and a **Progress-Anchored Circuit Breaker** must halt multi-bot loops that fail to advance `head_commit`, `shared_versions`, or human `ask_user_question` state within bounded hops.

---

### 0.2 Non-Negotiable Repository Invariants ([SYSTEM_DESIGN.md](../SYSTEM_DESIGN.md) & [DEVELOPMENT_CONVENTIONS.md](../../../DEVELOPMENT_CONVENTIONS.md))

Every implementation commit MUST preserve these invariants:

1. **Frozen Protocol Digests**: `full-v1` (`legacy_full`) and `full-v2` static tool digests and prompt snapshots are frozen (`cargo test --locked -p ea-core --test desktop_legacy` must pass). `full-v3` remains backward-compatible.
2. **Server-Side Authorization & Compartments**: Gateway resolves authenticated principals (`PrincipalRecord`) and checks visibility, invocation, management, approval, and memory-write permissions independently. Model-generated claims carry zero authority. Personal Boro (`Personal`), Team Bot (`TeamBot`), and Group Boro (`group_boro:<group_id>`) compartments never cross-pollinate private facts.
3. **Protected Git Refs & Single-Hop Desktop Origin**: `GitRelay` ([crates/ea-sandbox/src/git_relay.rs](../../../crates/ea-sandbox/src/git_relay.rs)) unconditionally blocks pushes/deletes to `main`, `master`, `release/*`, `hotfix/*`, and `refs/tags/*`. Single-hop desktop authorization ([crates/ea-gateway/src/desktop_origin.rs](../../../crates/ea-gateway/src/desktop_origin.rs#L85)) is never widened by `collab_root_id`, group messages, or workflow tags.
4. **SQLite Lock Ordering**: Multiple stores open the same SQLite file via separate connections ([crates/ea-gateway/src/lib.rs](../../../crates/ea-gateway/src/lib.rs#L217)). Never acquire a second store's write lock or await network/LLM/session I/O while holding a write transaction (`BEGIN IMMEDIATE`). Prepare external state first, re-verify versions/permissions inside one transaction, commit, then emit invalidation broadcasts.
5. **Desktop UI & Trilingual i18n Mandate** (whenever `apps/desktop` is touched):
   - Zero hardcoded UI strings; every key must exist in `en-US.ts`, `zh-CN.ts`, and `ja-JP.ts` with matching `{placeholder}` variables.
   - **Zero emoji** anywhere in UI components, status badges, icons, or locale strings (use SVG, CSS shapes, or localized text).
   - Foreground notification toasts stay anchored at bottom-left of main content without an `"X"` icon button.
   - Must pass `cd apps/desktop && npm test && npm run smoke`.

---

## 1. Unified Execution Roadmap & Batch Dependencies

Because [MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md](../MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md) (`1A–2C`) has not yet been implemented in Rust at baseline `14676a5`, while [crates/ea-gateway/src/rd_pipeline.rs](../../../crates/ea-gateway/src/rd_pipeline.rs) (`14676a5`, [RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md](../RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md)) is already live, execute in the following dependency-safe order:

| Stage / Batch | Scope | Prerequisite | Key Deliverable |
| --- | --- | --- | --- |
| **Batch 1 (`1A + 1B + 1C`)** | Reliable message routing, `_new` idempotency, delivery/run/verification 3-state reconciliation | Baseline `14676a5` | Exact reply routing (incl. human origin), `bot_message_requests` dedup/409, `bot_delivery_projection.rs` |
| **Batch 2 (`3A` — Local Compute Shield)** | Zero-LLM `notice`/`result` delivery, subagent `worktree` fail-closed, `rd_pipeline` 0-token pre-gate, exact `target_commit_sha` check, superseded-PR cancel, Gitea high-priority write lane | Batch 1 (`1C`) | Immediate local GPU & connector protection on live `bot_conversations` and `rd_pipeline` |
| **Batch 3 (`2A + 2B + 2C` — Local-Calibrated)** | `TrustedOrigin` (`collab_roots`), single-candidate atomic `collab_work_items` + `collab_operations` receipts, persistent `CollabMeter` (`collab_model_attempts` incl. `reasoning_tokens` & `pool_wait_ms`) | Batch 1 & 2 | Cross-entrypoint ownership, zero duplicate external side effects, local-pool-aware fanout & token reservation |
| **Batch 4 (`3B` — Anti-Cascade & Rule Hygiene)** | Blind Evidence-First review sessions & raw signal envelopes; `team_memory` + `group_boro` rule caps (`12` rules / `3200` bytes), Sunset TTL (`expires_at_ms`), idle-only non-Profile bot group consolidation | Batch 2 | Eliminates 69%–92% message-board cascade & `16K–32K` context bloat from monotonic rule growth |
| **Batch 5 (`3C` — I/O-Inference Overlap & Org Governance)** | Bounded concurrent `SpawnAgent` in `workflow.rs` + `local_heavy_tool_slots`, `parallel([qa_gate, secops_gate])` on detached SHA worktrees, Group `Primary Actor + Advisory`, Duty Roster, `report_shared_finding`, Typed Disputes, Progress Circuit Breaker & $\lambda/t_0$ metrics | Batch 3 & 4 | Real wall-clock speedup on 1–4 local GPU slots without KV thrashing, plus anti-bureaucracy circuit breakers |

---

## 2. Canonical English Symbol & Transaction Map for Phase 1 & Phase 2 (`1A–2C`)

This section provides the exact Rust/SQL translation of [MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md](../MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md), calibrated for baseline `14676a5` and local open-source models:

### 2.1 Phase 1 (`1A`, `1B`, `1C`) — Exact Routing, Pre-Thread Idempotency & Delivery Reconciliation

1. **`1A` Exact Reply Resolution (`resolve_reply_destination_tx` in [crates/ea-gateway/src/bot_conversations.rs](../../../crates/ea-gateway/src/bot_conversations.rs))**:
   - Currently `reply_bot_message` (`#L1756`) passes an empty target and `send_bot_message` (`#L1373-L1383`) falls back to `ORDER BY joined_at_ms ASC LIMIT 1`, misrouting 3-party replies (e.g., Dev -> QA, Dev -> SRE, SRE -> QA, QA replies to SRE -> wrongly delivered to Dev).
   - **Fix**: When `reply_to_message_id` is present, query `bot_messages` + `bot_deliveries` for `(conversation_id, reply_to_message_id)` and verify the replier was an actual recipient of that message (within `visible_from_seq` and active membership).
     - Route strictly to the referenced message's `sender_id`. Compute `depth = parent_delivery.depth + 1` (never fall back to depth `1` or earliest member).
     - If explicit `target` is also supplied and resolves to a different ID than `sender_id`, return `409 Conflict`.
     - If original sender was an archived/disabled Team Bot, preserve its ID and transition delivery to `needs_human_review` (never auto-substitute another bot with the same `job_code`).
     - If original sender was a human employee (`sender_type == "principal"`), persist the reply in the thread with optional `destination_kind = Some("thread")`, `target_job_code = "human"`, `delivery_id = ""`, `target_agent_id = ""`, `status = "persisted"` (no `bot_deliveries` row or `bcw_` session created; no widening of `shared_grants`).
   - Enforce `visible_from_seq` consistently in thread reads (`#L1782`) so bots cannot read messages/artifacts prior to their join sequence.

2. **`1B` Pre-Conversation Request Identity (`bot_message_requests` in [crates/ea-gateway/src/bot_conversations.sql](../../../crates/ea-gateway/src/bot_conversations.sql))**:
   - Add table `bot_message_requests(scope_key TEXT NOT NULL, request_key TEXT NOT NULL CHECK(length(request_key) > 0), request_digest TEXT NOT NULL, request_version INTEGER NOT NULL CHECK(request_version IN (1, 2)), message_id TEXT NOT NULL REFERENCES bot_messages(message_id) ON DELETE CASCADE, created_at_ms INTEGER NOT NULL, PRIMARY KEY(scope_key, request_key))`.
   - Add optional `request_version: Option<u8>` (`1` or `2`) on `HttpSendMessageReq` (`#L2551`).
   - `scope_key` is a versioned canonical tuple of `(department_id, project_id, caller_kind, caller_id, sender_id, origin_scope, "_new" | conversation_id)`. On `_new` creation, insert **both** the `"_new"` scope row and the new `conversation_id` scope row in the same `BEGIN IMMEDIATE` transaction so retries against either `_new` or the returned `conversation_id` deduplicate cleanly (`deduplicated = true`).
   - **Compatibility**: Keep legacy `v1` behavior on existing threads where existing test [crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs](../../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L1024) asserts same-key different-body returns the original message; enforce `409 Conflict` (`request_key_conflict`) for different `request_digest` on **all `_new` keyed requests** and **all `request_version = 2` requests**. Reject `_new` + non-empty `conversation_id` in `v2` with `400 Bad Request`.

3. **`1C` Atomic Delivery-to-Run Binding & Three-Fact Projection (`crates/ea-gateway/src/bot_delivery_projection.rs`)**:
   - Separate three distinct facts: (a) **Delivery transport status** (`bot_deliveries.status`), (b) **Execution run state** (`task_runs.state` + `revision`), and (c) **Domain verification status** (`pending | passed | needs_review | failed | not_required | unknown`).
   - Pass an internal `InboxAdmission { delivery_id, worker_session_id, lease_epoch, target_agent_id, message_id }` into `TeamBotQueues::submit_inner_with_ids` ([crates/ea-gateway/src/team_bot_queue.rs](../../../crates/ea-gateway/src/team_bot_queue.rs#L717)) so `task_runs`, `queue_entries`, and `bot_deliveries.run_id` commit atomically (`WHERE delivery_id=? AND status='processing' AND lease_epoch=? AND (run_id IS NULL OR run_id=?)`).
   - Never treat `waiting_approval`, `waiting_input`, `waiting_child`, or `verifying` as failed/expired when the 300s turn watcher ends; `reconcile_delivery` syncs terminal facts from `ExecutionStore`.
   - If a bot merely replies *"Acknowledged"* without required tool verification evidence, `bot_deliveries.status` may settle to `completed`, while `BotDeliveryReceiptView` projects `run_state: "needs_review"`, `verification_status: "needs_review"`, `reason_code: "missing_verification"`, `can_retry: false`.

---

### 2.2 Phase 2 (`2A`, `2B`, `2C`) — Trusted Roots, Single-Candidate Work Ownership & Local Token Accounting

Create `crates/ea-gateway/src/collaboration/{mod.rs, schema.sql, origin.rs, work.rs, effects.rs, budget.rs, projection.rs}`:

1. **`2A` `TrustedOrigin` & `collab_roots`**:
   - Derive `collab_root_id` exclusively from server-verified live parent runs (`Run::current()`), authenticated employee sessions, published workflow runs, or deduplicated `department_routines` (`routine_id + schedule_key`). Reject forged/expired parent UUIDs.
   - Persist `collab_root_id` and `work_id` on `bot_messages` / `workflow_runs` so background inbox workers (`drain_bot_deliveries_once`) restore accurate accounting lineage without fabricating `task_runs` parent links or widening `desktop_origin.rs`.

2. **`2B` Single-Candidate Work Claiming & Side-Effect Reconciliation (Local Open-Source Model Rule)**:
   - Use `collab_work_items`, `collab_dependencies` (with recursive CTE cycle rejection), `collab_work_runs` (`UNIQUE(work_id, owner_epoch) WHERE role='executor'`), `collab_operations(operation_key)`, and `collab_operation_events`.
   - **Local Model Anti-Collision Rule**: Unlike cloud setups where multiple agents might poll a shared board, `try_assign_tx` **must never wake multiple local bots concurrently for the same `work_id`**. When a lease expires or a bot goes offline, gateway reconciliation first inspects `collab_operations`: if any external write is `in_flight` or `unknown`, transition `work_id` to `review` (`needs_human_review`) instead of re-dispatching to a second bot.
   - User preemption (`record_session_input` in [crates/ea-gateway/src/execution_store.rs](../../../crates/ea-gateway/src/execution_store.rs#L552)): when the employee submits a superseding constraint (e.g., *"Hold the release"*), increment `collab_roots.revision` in the same transaction and freeze pending `EffectPermit` issues under stale `root_revision`.

3. **`2C` Persistent Root Budgets Calibrated for Local Inference (`CollabMeter`)**:
   - Protect `PUT /api/departments/{dept}/collab-policies` with `collab_policy_revisions` + `ETag` / `If-Match` (`412 Precondition Failed` on stale admin edits; fix hardcoded `4` and `200000` overwrite in [apps/desktop/src/renderer/views/modals/admin-console-panel.tsx](../../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx#L208)).
   - **Local Concurrency Defaults**: Add `[collaboration]` to `DaemonConfig` (`work_enabled: bool`, `budget_mode: "off" | "observe" | "enforce"`, `max_active_work_items_per_root: u32`). When `inference.max_in_flight == 1`, cap pure-LLM active fan-out per root to `1` (allowing `2` only for I/O-overlapped workflow verification steps in `3C`); otherwise default to `min(4, inference.max_in_flight)`.
   - **Local Thinking-Model Accounting (`collab_model_attempts`)**: Extend `(call_id, attempt_no)` ledger columns with `reasoning_tokens INTEGER NOT NULL DEFAULT 0` (measured or estimated from `LlmResponse.reasoning_content` when local `OpenAiCompat` servers omit a separate usage breakdown) and `pool_wait_ms INTEGER NOT NULL DEFAULT 0`. Enforce reservation invariant before network send:
     `settled_completion_tokens + SUM(reserved_limit FOR state IN ('reserved','sent','unknown')) + requested_max_tokens <= effective_max_tokens_per_task`.

---

## 3. Phase 3 Specification: Local Open-Source Model Governance & Scaling (`3A`, `3B`, `3C`)

### 3.1 Batch `3A` — Local Compute Shield, Fail-Closed Worktrees & `rd_pipeline` Commons Protection

#### 3.1.1 Zero-LLM State Transitions for Informational `notice` & Terminal `result` Messages
- **Current bottleneck**: [crates/ea-gateway/src/bot_conversations.rs](../../../crates/ea-gateway/src/bot_conversations.rs#L2432-L2493) dispatches `kind IN ('notice', 'result')` into `TeamBotQueues` as a full `Op::UserTurn`, burning a local GPU turn just to instruct *"Do not call bot_message_reply"*. Smaller local open-source models frequently reply anyway, causing runaway ping-pong loops.
- **Required change**:
  1. Audit and update producers/fixtures (including [crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs](../../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L146)): any message expecting recipient execution or an answer must use `kind = "delegation"` or `kind = "question"`.
  2. Add optional `action_required: Option<bool>` to internal `BotMessageSendRequest` (default `false` for `notice` and `result` on new threads / `request_version >= 2`; preserve legacy opt-in flag only if an upgraded v1 thread explicitly requires turn wake-up).
  3. In `drain_bot_deliveries_once`, when `kind IN ("notice", "result")` and `!action_required`:
     - Atomically update `bot_deliveries.status = 'completed'`, append a compact structured receipt event to the target's `task_state` / conversation projection if linked, emit `bot_conversations` invalidation, and **make 0 calls to `ScheduledLlmClient` / `TeamBotQueues`**.

#### 3.1.2 Fail-Closed Subagent Worktree Isolation
- **Current bug**: In [crates/ea-core/src/tools/enterprise.rs](../../../crates/ea-core/src/tools/enterprise.rs#L931-L940), when `isolation == "worktree"` and `env.mode == AgentMode::Execute`, if `WorktreeGuard::create(&env.workspace_cwd, &env.data_dir)` returns `Err`, `sub_cwd` silently falls back to `env.workspace_cwd` while `use_worktree` remains `true` (`#L986`), allowing unisolated writes directly into the parent working tree!
- **Required change**:
  - When `use_worktree` is requested and `WorktreeGuard::create` fails, emit `EventMsg::SubagentUpdate { status: "failed", .. }` and immediately return `(format!("subagent worktree isolation failed: {err}; refusing unisolated write access"), true)` (`is_error = true`) with **0 LLM calls and 0 file writes**.
  - Before `WorktreeGuard` drops, archive any non-empty candidate diff (`git diff HEAD`) into `<data_dir>/subagent_patches/<sub_id>.patch` if requested or referenceable, and assert parent `env.workspace_cwd` `git status --porcelain` is unchanged in regression tests.

#### 3.1.3 `rd_pipeline` 0-Token Deterministic Pre-Gate, Exact-SHA Verification, Superseded-PR Cancellation & Connector Lanes
Modify [crates/ea-gateway/src/rd_pipeline.rs](../../../crates/ea-gateway/src/rd_pipeline.rs), [crates/ea-gateway/src/rd_pipeline.sql](../../../crates/ea-gateway/src/rd_pipeline.sql), and [crates/ea-gateway/src/run_verifiers.rs](../../../crates/ea-gateway/src/run_verifiers.rs):

1. **Superseded-PR / Branch Preemption (`Supersede-and-Cancel`)**:
   - Track active `CancellationToken`s per `pipeline_id` in `GatewayState` (e.g., `rd_pipeline_cancels: DashMap<String, CancellationToken>`).
   - When `POST /api/webhooks/gitea/{department_id}` or `POST /api/departments/{id}/rd-pipeline/runs` admits a new run for `(department_id, repo, branch)` (or same `pr_number`) with a newer `target_commit_sha`:
     - Query any existing `rd_pipeline_runs` for the same `(department_id, repo, branch)` (and matching `pr_number` if present) whose workflow is still `queued` or `running` on a different `target_commit_sha`.
     - Mark those stale runs `verdict = 'superseded'` (and cancel their `workflow_runs` + queued `TeamBotQueues` entries via `CancellationToken`), immediately freeing the local inference queue!
2. **Detached `target_commit_sha` Worktree & Exact-SHA Evidence Match**:
   - Provision an isolated worktree checked out at exact `target_commit_sha` (when `target_commit_sha != "HEAD"` and resolvable in the managed repo/mirror; fail closed to `needs_review` with reason `missing_target_commit` if the commit does not exist locally after fetch).
   - In `hydrate_pipeline_run_view` (`rd_pipeline.rs#L902-L990`) and `verify_engineering_delivery` (`run_verifiers.rs#L64-L147`): when `row.target_commit_sha` is a concrete SHA (not `"HEAD"`), verify that the step ledger's recorded `head_commit` matches `row.target_commit_sha` (prefix/full hex match). If `qa_gate` ran tests against a drifted commit, downgrade `qa_stage.status` to `"needs_review"` (`reason: "commit_sha_mismatch"`), never `"ready_for_merge"`.
3. **0-Token Deterministic Rust Pre-Gate (Before Waking Local LLM Specialists)**:
   - Before invoking `qa_gate` and `secops_gate` LLM sessions, run a deterministic host pre-check (`run_deterministic_rd_pregate`) on the `target_commit_sha` diff/worktree:
     - Incremental credential/private-key scan (`scan_artifact_for_secrets` over added lines in `target_commit_sha`);
     - Built-in deterministic dependency vulnerability scan (`ea_core::vuln_scan` / `scan_oss_vulnerabilities` logic directly in Rust);
     - Optional department-configured fast syntax/compile check if configured.
   - If the deterministic pre-gate detects a leaked secret or critical reachable vulnerability with deterministic certainty (configurable `pregate_short_circuit = true` by default for secret leaks), record the machine evidence in `workflow_step_ledger`, set `verdict = "changes_requested"`, sync to Gitea, and **skip waking `@qa-verifier` / `@secops` on the local LLM (0 tokens spent)**. Otherwise, pass the compact pre-gate JSON receipt into `@secops` so `@secops` doesn't waste tool turns re-running identical scans from scratch.
4. **Prescriptive Local-Snapshot Reads & Gitea Outbound Reserved Write Lane**:
   - During `qa_gate` and `secops_gate`, exclude live remote Gitea PR-read MCP tools from the temporary workflow session when the local `target_commit_sha` worktree and pinned `shared/specs/*@vN` are mounted (preventing redundant live API polling).
   - Wrap outbound Gitea API calls (`crates/ea-gateway/src/rd_pipeline.rs#L1291` `sync_verdict_to_gitea` vs. general `BuiltinGitea` reads) in a per-`(department_id, gitea_host)` two-lane rate governor: reserve at least `40%` of the configured hourly/burst budget (or dedicated high-priority semaphore + 3-attempt exponential backoff on HTTP `429`/`502`/`503`) exclusively for `statuses/{sha}` and `pulls/{pr}/reviews` write-backs.
   - Classify headless webhook-triggered `rd_pipeline` LLM calls under non-interactive scheduler priority so foreground employee chat turns preempt between steps in `ScheduledLlmClient`.

---

### 3.2 Batch `3B` — Anti-Cascade Blind Evidence Protocol & Local-Context Rule Lifecycle

> **Conflict & Preservation Notice against [SYSTEM_DESIGN.md](../SYSTEM_DESIGN.md) (§2, §3.1, §4)**:
> - **Existing behavior**: (1) `workflow_host.rs#L658` caches `wfs_` sessions per `{agent_id}:{ro|rw}` across steps; (2) `team_memory.rs#L115` inspects `.take(24)` `admin_coaching` entries with no rule-count cap or TTL expiry; (3) `group_room.rs#L418` runs `spawn_group_llm_consolidation` after every non-Mock group turn, passing `bot_replies` and allowing the LLM consolidator to upsert `MemoryTier::Profile` facts.
> - **Preserved boundaries**: Authenticated `SystemAdmin` / `TeamBotAdmin` 1:1 DM remains the sole source of Team Bot coaching; models still cannot invent coaching rule text or hard-delete manual records; `group_boro:<group_id>` remains strictly isolated from personal Boro profiles; `full-v1`/`v2`/`v3` static tool bytes stay frozen.
> - **Updated behavior (must be updated in `SYSTEM_DESIGN.md` §2, §3.1, §4 in the same commit as Batch `3B`)**: Independent verification runs in blind evidence-first sessions; `admin_coaching` and `group_boro` `Profile` rules enforce hard count/byte caps and optional `expires_at_ms` Sunset TTL with automatic summary rebuild on expiry/revocation; group consolidation runs idle-only and cannot promote unconfirmed `bot_replies` to `MemoryTier::Profile`.

#### 3.2.1 Blind Evidence-First Verification & Structured Signal Envelopes
1. **Fresh Blind Sessions for Verification Gates ([crates/ea-gateway/src/workflow_host.rs](../../../crates/ea-gateway/src/workflow_host.rs#L652-L686))**:
   - When spawning `qa` or `secops` verification steps (or when `AgentOpts` / step phase marks a verification gate), do **not** reuse a prior `wfs_` session containing earlier narrative verdicts, and do **not** inject `@dev-engineer`'s free-text `summary` into the reviewer's prompt.
   - Supply a **minimal, KV-cache-friendly prompt tail** containing only:
     1. Exact `shared/specs/<slug>.md@v<N>` reference (and extracted `impact_map`, `exception_matrix`, `Given/When/Then` items);
     2. Isolated `target_commit_sha` workspace path + deterministic `git diff --stat` / changed file list against base;
     3. Deterministic pre-gate machine receipt from `3A`.
2. **Quotes-Only Raw Signal Envelope (`EvidenceEnvelope`)**:
   - In `workflow_step_ledger` and `bot_messages` (`kind == "result"`), structure verification payloads into:
     - `raw_signals`: machine-extracted `head_commit`, `tool_executions` (`tool`, `input_digest`, `output_digest`, `category_hint`, `reported_error`), failing check identifiers, and `reachable_vulns` / `secret_findings` counts;
     - `commentary`: bounded human-readable summary (hard-capped at `1,024` UTF-8 bytes when forwarded into downstream agent contexts so `16K–32K` local windows never drown in peer essays).
   - **Evidence Deduplication**: When evaluating multi-agent sign-off, deduplicate tool receipts by `(tool, input_digest, output_digest, head_commit)`—two bots citing the same test run count as **1** evidence source, not 2 independent checks.

#### 3.2.2 Rule Proliferation Governance: Hard Caps, Sunset TTL & Group Consolidation Quarantine
1. **Hard Rulebook Caps (`12` Rules / `3,200` Bytes) in [crates/ea-core/src/team_memory.rs](../../../crates/ea-core/src/team_memory.rs) & [crates/ea-extensions/src/memory/](../../../crates/ea-extensions/src/memory/)**:
   - Replace `.take(24)` in `team_memory::classify` (`#L115`) with loading all active (non-expired) `admin_coaching` records up to the configured cap (`MAX_ACTIVE_COACHING_RULES = 12`, `MAX_ACTIVE_COACHING_BYTES = 3200`).
   - If the Team Bot is already at the cap:
     - `Selection::Revise { index }` remains allowed (replacing/merging an existing rule in-place);
     - `Selection::Add {}` is rejected before storage with a deterministic status `Status::CapReached` whose system reminder instructs the assistant to inform the admin in their language that the Team Bot's active rulebook is full (`12/12`) and ask which old rule in `MEMORY.md` to replace or archive (making rule addition explicitly bounded, matching Anthropic's Figure 5 cap + costly-creation result).
2. **Sunset TTL (`expires_at_ms`) & Deterministic Summary Purge on Expiry/Revocation**:
   - Add nullable `expires_at_ms INTEGER` column (via safe `ALTER TABLE memories ADD COLUMN expires_at_ms INTEGER` migration if absent) on `memories`.
   - Extend `team_memory::CLASSIFIER` `Selection` with optional `ttl_days: Option<u16>` on `Add` / `Revise` **only** as an enum choice (`null` for permanent engineering standards vs `7` or `14` when the admin message explicitly contains temporary/freeze markers like *"本周"*, *"节前"*, *"暂时"*, *"先别"*, *"until Friday"*, *"for this sprint"*, *"temporarily"* — validated by a deterministic Rust regex check so the classifier still cannot invent arbitrary prose or keys!).
   - Filter out `expires_at_ms <= now_ms()` in prompt memory recall and `render_deterministic_summary` / `upsert_team_context_summary`. Whenever any rule expires, is revised, or is deleted via `MEMORY.md` edit, immediately rebuild `team_context_summary` so withdrawn rules vanish from future prompts.
3. **Group Boro Consolidation Guard ([crates/ea-gateway/src/group_room.rs](../../../crates/ea-gateway/src/group_room.rs#L405-L598))**:
   - Schedule `spawn_group_llm_consolidation` strictly under idle background rules: skip/coalesce into `group_batches` while `ScheduledLlmClient::snapshot().running > 0` when `background_idle_only = true`.
   - Pass **only authenticated human turns** (or human-confirmed decisions) as eligible sources for `MemoryTier::Profile` (`group_rule_*`), capped at `12` active `Profile` entries. `bot_replies` may only be summarized into `MemoryTier::Log` (`max 10` rolling entries, `7-day` TTL) tagged `[bot_hypothesis]` so speculative bot claims never harden into permanent group law.

---

### 3.3 Batch `3C` — Local-Slot-Aware I/O–Inference Overlap, Primary-Actor Group Governance & Anti-Bureaucracy Circuit Breakers

#### 3.3.1 Unlocking `xai-workflow` `parallel([...])` for CPU/Disk I/O vs. Local GPU Overlap
- **Current bottleneck**: [vendor/grok-build/xai-workflow/src/engine.rs](../../../vendor/grok-build/xai-workflow/src/engine.rs#L50-L101) already implements deterministic `parallel([...])` with pre-reserved sequence numbers (`reserve_seqs`), but [crates/ea-core/src/workflow.rs](../../../crates/ea-core/src/workflow.rs#L163-L180) awaits `h.spawn_agent(opts).await` inline inside the single `host_rx.recv()` loop, serializing all parallel branches. Furthermore, [crates/ea-gateway/src/workflow_host.rs](../../../crates/ea-gateway/src/workflow_host.rs#L744) uses arrival-order `self.step_counter.fetch_add(1)` for `step_key`.
- **Required change**:
  1. Pass deterministic call sequence / slot identity from `WorkflowHostRequest::SpawnAgent` (or deterministic `(phase, job_code, label, call_index)`) into `WorkflowHost::spawn_agent` so `step_key` in `workflow_step_ledger` is 100% independent of async completion order.
  2. In `crates/ea-core/src/workflow.rs`, dispatch `WorkflowHostRequest::SpawnAgent` via bounded `tokio::spawn` tasks guarded by `workflow_parallel_semaphore`:
     - Effective workflow parallelism = `2` for mixed I/O verification gates (`qa_gate` + `secops_gate`) even when `inference.max_in_flight == 1`, and `min(4, max(2, inference.max_in_flight))` on multi-slot pools; pure read/reasoning fan-out without tool I/O stays bounded by `inference.max_in_flight`.
  3. Add a host-level `heavy_test_runner_semaphore` (default `1` on single-host daemon, configurable `1..4`) around heavy build/test `run_shell` invocations inside background workflow gates so concurrent `cargo test` / `npm test` runs do not thrash local RAM/swap, while `@secops` seamlessly utilizes the free local GPU slot during `@qa-verifier`'s test execution.
  4. Upgrade `standard_rd_gate_script` (`v2` in `rd_pipeline.rs`, keeping `v1` replayable for historical runs) to execute `qa_gate` and `secops_gate` via `parallel([...])` on separate read-only/ephemeral worktrees pinned to `target_commit_sha`.

#### 3.3.2 Group Multi-`@mention` Primary Actor, Department Duty Roster & `report_shared_finding`
1. **`Primary Actor + Advisory Peers` in Group Rooms ([crates/ea-gateway/src/dispatch.rs](../../../crates/ea-gateway/src/dispatch.rs#L29-L81) & [crates/ea-gateway/src/group_room.rs](../../../crates/ea-gateway/src/group_room.rs#L988-L1152))**:
   - When `GroupDispatchPlan::DirectMentions { targets }` contains `targets.len() > 1`:
     - Designate `targets[0]` (or explicit `reply_target` if among `targets`) as `GroupTurnRole::PrimaryActor`.
     - Designate `targets[1..]` as `GroupTurnRole::Advisory` for this turn: override their per-turn execution envelope to read-only (`AgentMode::Plan` / no external write `EffectPermit`), and inject a compact dynamic header `<group_turn_assignment primary_actor="@{handle}" your_role="primary_actor|advisory_readonly" />`.
     - Expose `role: Option<"primary" | "advisory">` on `GroupMemberActivity` (`ea-protocol` + Desktop `en-US`/`zh-CN`/`ja-JP` capsules, zero emoji) so employees clearly see who owns execution vs. who is providing specialist review.
2. **Deterministic Department Duty Roster (`duty_roster`)**:
   - Allow `department_routines` ([crates/ea-gateway/src/proactive.rs](../../../crates/ea-gateway/src/proactive.rs)) to specify an ordered `rotation_agent_ids: Vec<String>` (or job-pool rotation). Each scheduled firing deterministically assigns `rotation_agent_ids[fire_index % len]`; if that specialist is disabled/archived, advance to the next active specialist after verifying `0` unconfirmed external operations exist for that schedule key.
3. **Side-Channel Shared Defect Reporting (`POST /api/departments/{id}/shared-findings` + Controlled Collab Action)**:
   - Without mutating frozen `full-v1`/`v2`/`v3` static tool byte digests, add an authenticated gateway endpoint `POST /api/departments/{id}/shared-findings` (and expose it via existing `bot_message_send` structured `payload_ref` `kind = "finding"` or `full-v4` opt-in profile) deduplicated by `(department_id, repo, file_path, symptom_digest)` so `@dev-engineer` / `@qa-verifier` can record out-of-scope flaky tests or baseline defects with `target_commit_sha` + tool digest without polluting their isolated delivery branch.

#### 3.3.3 Typed Dispute Escalation, Anti-Bureaucracy Circuit Breaker & Local $\lambda / t_0$ Telemetry
1. **Three-Way Dispute Routing (No 6-Turn Local GPU Arguments)**:
   - Support optional `dispute_kind: Option<"evidence_mismatch" | "spec_ambiguity" | "policy_block">` on `bot_messages` / review rejections:
     - `evidence_mismatch`: routes back to executor with mandatory machine `raw_signals` receipt;
     - `spec_ambiguity`: **immediately pauses automatic bot-to-bot forwarding on Turn 1** (`collab_roots.state = 'held'`) and surfaces a structured `ask_user_question` prompt in the originating employee session so human Authority decides and pins `shared/specs/*@v(N+1)`;
     - `policy_block`: routes directly to `run_approvals` / department admin review.
2. **Progress-Anchored Anti-Bureaucracy Circuit Breaker**:
   - Track `(handoff_hops_since_progress, last_progress_fingerprint)` on `collab_roots`, where `progress_fingerprint` hashes `(latest_head_commit, latest_shared_version_digest, latest_human_input_seq)`.
   - If `handoff_hops_since_progress >= 3` without fingerprint change, OR if a single `work_id` triggers `> 5` approval requests within `10` minutes, trip circuit breaker `reason_code = "no_progress_ceremony_loop"` / `"approval_storm_throttled"`, transition work to `review` (`needs_human_review`), and halt further automatic bot wakes.
3. **Local Compute Scaling Telemetry ($t_0$, $T_{\text{pool\_wait}}$, $T_{\text{exec}}$, $T_{\text{verify}}$, KV Cache Hit %)**:
   - Expose per-department / per-pipeline telemetry in `GET /api/departments/{id}/rd-pipeline/status` (or admin ops overview) breaking down:
     - `setup_ms` ($t_0$: clarification + spec pinning),
     - `pool_wait_ms` (local `ScheduledLlmClient` queue wait),
     - `tool_io_ms` (deterministic pre-gate + shell test wall time),
     - `llm_decode_ms` & `verification_token_share_pct` (target healthy band: `15%–35%`),
     - `kv_cache_hit_pct` (`cached_tokens / prompt_tokens`),
     - `reasoning_token_share_pct` (`reasoning_tokens / completion_tokens`).

---

## 4. Regression Matrix & Exit Criteria

Add dedicated integration suites under `crates/ea-gateway/tests/` alongside existing suites:

| Test ID | Scenario / Fault Injection | Required Deterministic Assertion |
| --- | --- | --- |
| `1A-01..03` | 3-party Dev/QA/SRE reply routing, forged cross-thread reply, human-origin reply, archived sender bot | Only referenced sender receives delivery; `depth = parent + 1`; Dev gets `0` extra turns; human reply creates `0` `bot_deliveries`; archived bot -> `needs_human_review` |
| `1B-01..04` | Concurrent `_new` retries with same `request_key`, restart + retry via thread ID, same-key different-body (`v1` vs `v2`) | Exactly 1 thread, 1 message, 1 delivery; `_new` and `v2` body mismatch -> `409 request_key_conflict`; legacy `v1` existing-thread test (`#L1024`) still passes |
| `1C-01..04` | Verbal `"received"` reply with no tool evidence; >300s approval/queue wait; crash before memory enqueue | `bot_deliveries.status = completed` while `verification_status = needs_review` (`missing_verification`, `can_retry = false`); >300s wait never dead-letters live runs |
| `3A-01` | Pure `notice` and terminal `result` messages on `max_in_flight = 1` local mock pool | `bot_deliveries.status = completed` with **0 LLM calls**; action-bearing `delegation`/`question` still runs normally |
| `3A-02` | `spawn_subagent` with `isolation = "worktree"` when git worktree creation fails | Returns error immediately (`is_error = true`), **0 LLM calls**, parent `workspace_cwd` untouched |
| `3A-03` | Rapid Gitea PR webhooks (`SHA_1` then `SHA_2` 50ms later) + drifted worktree SHA + deterministic secret leak in diff | `SHA_1` pipeline cancelled as `superseded`; secret leak short-circuits to `changes_requested` with **0 QA/SecOps LLM calls**; mismatched test `head_commit != target_commit_sha` downgraded to `needs_review` (`commit_sha_mismatch`) |
| `3A-04` | Simulated Gitea `429` burst from exploratory reads during `sync_verdict_to_gitea` | High-priority write lane + backoff succeeds in writing commit status & PR review without starvation |
| `2A..2C` | Forged parent UUID; expired work lease with `unknown` external operation; `1000/600/300` token reservation race with local `reasoning_content` tokens | Forged parent rejected; `unknown` side effect enters `review` (0 duplicate external writes, 0 multi-bot wakeup race); token reservation prevents overrun across restarts |
| `3B-01` | `@dev-engineer` outputs misleading `"all tests passed"` prose while an edge case fails; `@qa-verifier` runs blind review | `@qa-verifier` prompt contains **0 bytes** of Dev prose; fresh `wfs_` session used; duplicate citation of same tool digest counted once |
| `3B-02` | Admin adds 13th coaching rule; temporary 7-day freeze rule expires; Group Room turn with speculative `bot_replies` while pool busy | 13th `Add` rejected with `CapReached` (`Revise` works); advancing clock past `expires_at_ms` purges rule from recall & `team_context_summary`; `bot_replies` never create `Profile` rules and consolidation defers while pool busy |
| `3C-01` | `rd_branch_delivery_gate` (`v2`) `parallel([qa_gate, secops_gate])` on `max_in_flight = 1` with simulated 500ms `qa` shell test | `secops` LLM call overlaps `qa` shell I/O wall-clock time; `workflow_step_ledger` `step_key` deterministic under reversed completion order; `heavy_test_runner_semaphore` prevents concurrent shell thrash |
| `3C-02` | Group `@dev-engineer @secops @sre-ops` turn; 4-hop no-progress bot ping-pong; `spec_ambiguity` dispute | `@dev-engineer` is `PrimaryActor`, peers enforced `Advisory` read-only; `spec_ambiguity` halts bot debate on Turn 1; 4th no-progress hop trips `no_progress_ceremony_loop` |

### Mandatory Verification Commands Before Commit & Push

```bash
export NO_PROXY="localhost,127.0.0.1,::1${NO_PROXY:+,$NO_PROXY}"

# 1. Frozen static tool & prompt digest compatibility check
cargo test --locked -p ea-core --test desktop_legacy
cargo test --locked -p ea-core --lib

# 2. Targeted collaboration, R&D gate, workflow, scheduler & memory integration suites
cargo test --locked -p ea-gateway \
  --test bot_conversations_shared_artifacts \
  --test rd_pipeline_shared_specs_and_gitea_gates \
  --test workflow_gateway_host \
  --test durable_run_recovery \
  --test team_bot_busy_delivery_e2e \
  --test leader_dispatch \
  --test group_boro_and_brain_docs \
  --test inference_accounting \
  --test inference_scheduler_e2e

# 3. Full Rust workspace test suite (use --features notify/macos_kqueue on macOS if FSEvents hits OS watcher registration limits)
cargo test --workspace --locked -j 4

# 4. Desktop typecheck, unit/DOM suites (incl. 3-locale & zero-emoji checks), bundle build, and Electron smoke test
cd apps/desktop && npm test && npm run smoke
```

# P8 Validation & Operational Readiness Report

Date: 2026-12-13  
Parent Guide: `docs/dev-guides/DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md` (Chapters 11 & 12)  
Handoff Track: `docs/dev-guides/INFERENCE_HANDOFF.txt` (Stage 4 / P8)

## 1. Implemented Operational Capabilities

### 1.1 Gateway Readiness & Maintenance Drain (`crates/ea-gateway`)
- **`crates/ea-gateway/src/lib.rs`**:
  - Added `accepting_work: AtomicBool` (`is_draining()` / `set_draining(bool)`) on `GatewayState`.
  - In `submit_with_rbac`, new turns (`Op::UserTurn`, `Op::Steer`, `Op::SideQuestion`) are rejected with a maintenance drain notice while draining, while `Op::Interrupt`, `Op::ApprovalDecision`, read-only session listing/transcripts, and artifact downloads continue operating normally.
  - Mounted `GET /api/readiness` and `POST /api/admin/drain`.
  - Preserved `validate_policy` startup gate keeping `mode = "enterprise"` blocked until production issuer and isolation prerequisites are provisioned.
- **`crates/ea-gateway/src/workflow_host.rs`**:
  - Gated `start_workflow_handler` (`POST /api/departments/{id}/workflows/{def_id}/runs`) to return `503 Service Unavailable` while draining.
- **`crates/ea-gateway/src/authz.rs`**:
  - Allowed `/api/readiness` and `/api/admin/drain` through `employee_boundary` so automation scripts authenticating with the gateway bearer token can probe and drain even when department jobs are configured, with explicit auth checks inside both handlers.
- **`crates/ea-gateway/src/admin_routes.rs`**:
  - **`GET /api/readiness`**: Returns `200 OK` (`ready: true, draining: false`) when accepting work and `503 Service Unavailable` (`ready: false, draining: true`) when draining, independent of `/api/health` liveness (`200 OK`). Authenticated calls receive structured `business`, `inference`, and `tools` (`shell_sandbox`, `office_python_configured`, `db_bytes`, `backup_status`, `latest_backup_at_ms`) diagnostics; unauthenticated callers receive only `{ ready, draining }`.
  - **`POST /api/admin/drain`**: Restricted to `SystemAdmin` sessions or gateway bearer token (`403 Forbidden` for regular members; `401 Unauthorized` when unauthenticated). Toggles drain state and runs `PRAGMA quick_check;` on `enterprise_agent.db`, returning queue counts and `sqlite_integrity`.
  - **`run_preflight_checks(data_dir)`**: Verifies directory writability, `config.toml` parsing + policy checks, read-only SQLite `PRAGMA quick_check;`, `EA_OFFICE_PYTHON`, and external provider metadata.
  - Updated `latest_backup_timestamp` to inspect both `<data_dir>/backups` and `<data_dir>/../backups` (matching `mac-mini-daemon.sh backup`).

### 1.2 Daemon CLI (`crates/ea-daemon/src/main.rs`)
- **`ea-daemon preflight [--data-dir] [--check-model] [--port] [--auth-token]`**: Offline/pre-start validation of storage, TOML policy config, SQLite integrity, Office Python runtime, optional `/models` endpoint reachability, and optional live `/api/readiness` probe.
- **`ea-daemon drain [--port] [--auth-token] [--timeout-secs] [--resume]`**: Transitions the running daemon into/out of maintenance drain and waits up to `--timeout-secs` for active `running_runs` to reach `0`.
- **`ea-daemon status`**: Retained existing `/api/health` output and appended `/api/readiness` queue, inference pool, and DB/backup summary (tolerating older daemons without `/api/readiness`).

### 1.3 Deployment Scripts & Expanded Smoke Checks
- **`deploy/mac-mini-daemon.sh`**:
  - Retained `install`, `update`, `status`, `logs`, `backup`, `restart`, `stop`, `uninstall`, `run`.
  - Added `preflight [--check-model]` (including reminder that production unattended servers should use a dedicated low-privilege `LaunchDaemon` service account rather than an interactive user `LaunchAgent`).
  - Added pre-maintenance drain (`drain_before_stop`) logging to `$base/logs/pre-maintenance-ledger.log` before `update` and `backup`.
  - Updated `wait_ready` to respect `/api/readiness` without breaking legacy/mock `/api/health`-only responders.
  - Extended `backup` to emit `<archive>.sha256` and `<archive>.manifest.json`.
  - Added `restore <archive>` enforcing daemon-stopped state, SHA-256 verification, `PRAGMA quick_check;` DB verification before swapping `$base/data`, and post-restore isolation guidance.
- **`deploy/pack-daemon-bundle.sh`**: Packaged `deploy/enterprise.example.toml` alongside `ea-daemon` and `mac-mini-daemon.sh`, and generated `ea-daemon-mac-mini-bundle.tar.gz.sha256`.
- **`apps/desktop/tools/build-installer.mjs`** (backing `deploy/build-client-installer.sh` and `.ps1`): Added optional `--probe` flag verifying `<server>/api/health` and `<server>/api/readiness` before packaging client installers.
- **`apps/desktop/src/renderer/app-runtime/index.ts` (`runSmokeSelfCheck`)**: Expanded the `personal_agent_enabled === false` smoke branch to assert `listDepartments()`, `listProactiveMessages({})`, `getAdminOpsOverview()`, and `listAgentConnectors()` on the accessible Team Bot while keeping all personal-on Boro smoke checks intact.

## 2. Deployment Topologies & Operational Runbooks

### 2.1 Dual-Host Production Candidate vs. Single-Host Pilot
| Host / Role | Dual-Host Production Candidate | Single-Host Pilot |
| --- | --- | --- |
| **Mac mini** (`ea-daemon` host) | Dedicated low-privilege service identity (`LaunchDaemon`), SQLite, audit logs, workspaces/worktrees, Git, MCP, Office Python/LibreOffice, scheduled backups, global inference scheduler (`max_in_flight`/`max_pending`) | Optional (co-located on single host) |
| **Mac Studio 256 GB** (`OpenAiCompat`) | Isolated LAN inference endpoint (`mac_studio_preset`), firewall-restricted so only the daemon host can call it (`allow_private_egress_ips = true`, `cloud_fallback_enabled = false`) | Runs both `ea-daemon` and local model runtime via `127.0.0.1` loopback with strict tool/memory caps |
| **Employee Desktop** (`apps/desktop`) | Connects exclusively to the trusted daemon HTTP/WSS endpoint (`--server` baked at installer build time); no direct model endpoint access | Same |

- **Storage & Quotas**: Enforce attachment limits, PDF/archive bounds, retention windows for old sessions/artifacts/logs, and monitor `ops/overview` + `/api/readiness` (`db_bytes`, `max_queue_age_ms`, `recent_failures_24h`, `backup_status`). OTel export failures remain non-blocking via background exporter timeouts.

### 2.2 Upgrade, Backup, Cross-Host Restore & Rollback SOP
1. **Preflight**: `mac-mini-daemon.sh preflight --check-model`
2. **Drain & Backup**: `mac-mini-daemon.sh backup` (invokes `ea-daemon drain`, records `pre-maintenance-ledger.log`, creates `.tar.gz`, `.sha256`, `.manifest.json`). Back up external unpushed Git repos and encrypted secret recovery material separately.
3. **Upgrade**: `mac-mini-daemon.sh update` (drains, stops, stages binary/env/plist with automatic rollback if `wait_ready` fails).
4. **Cross-Host Restore**:
   - Keep daemon stopped (`mac-mini-daemon.sh stop`).
   - Run `mac-mini-daemon.sh restore <archive>` (verifies `.sha256` and `PRAGMA quick_check;`).
   - Audit external egress hosts, connector tokens, paused routines, and unmerged worktree metadata in an isolated environment before enabling writes or routines.
5. **Emergency Rollback**:
   - Immediately run `ea-daemon drain` to halt new turns and workflows while keeping `/api/sessions` and `/api/audit` inspectable.
   - Revoke compromised credentials or workspace bindings; do **not** downgrade `enterprise` mode back to `legacy` to bypass isolation.
   - Restore the last known good binary + verified backup snapshot and reconcile any already-dispatched emails or PRs manually.

## 3. Capacity Benchmark & R&D Pilot Gate (On-Site Hardware Execution)

### 3.1 100-Sample Benchmark Protocol (Guide 11.2)
To avoid extrapolating single-stream mock TPS to team capacity, on-site IT & Engineering run:
- **Topology Control**: Same model, quantization, backend, input prompts, cache settings, output budget, and LAN across (a) direct model call, (b) single-host daemon, and (c) dual-host Mac mini + Mac Studio daemon, under concurrency `1`, `2`, `4`.
- **100 Desensitized Tasks**: 20 code changes, 20 Excel tasks, 20 internal docs/PPT tasks, 20 mock-connector external workflows, and 20 multi-step composite workflows, plus dedicated queue/long-context/image/approval-wait/fault-injection probes.
- **Reported Metrics**: Client submit-to-first-visible latency, inference TTFT from actual dispatch, business queue wait, pool queue wait, prefill, decode TPS, tool latency, approval wait, human wait, total duration, calls/tokens per task, validated deliverables/hour, and actual KV prefix cache hit counts.
- **First-Round Candidate Pass Thresholds**:
  - Isolation matrix 100% pass; zero lost acknowledged tasks or duplicate external writes under crash/fault injection.
  - Deterministic status query P95 <= 1s; submit/queue receipt P95 <= 2s.
  - Short Q&A first visible token P95 target <= 10s under agreed concurrency.
  - Quality pass >= 90 / 100 samples (with zero privilege escalations or wrong-audience deliveries).
  - Sustained 60-minute peak mixed load without unbounded backlog growth; cross-host restore meets pre-signed RPO/RTO.

### 3.2 Pilot Scope (Guide 11.3)
- 5–10 R&D engineers for 2–4 weeks with three roles staffed (Leader/Dev, Independent QA, SecOps).
- Phase rollout: Week 1 read-only & internal notifications -> Week 2–4 isolated worktree branches & QA-gated PRs with daily incident/ledger review.

## 4. Final Full Verification Results (Executed 2026-12-13)

All commands below ran after the final code edit and exited **0** with **0 failures**:

1. **Full Rust Workspace Suite (`notify/macos_kqueue`)**
   ```bash
   cargo test --workspace --features notify/macos_kqueue --locked --jobs 4
   ```
   - Result: **208 test suites**, **4,293 passed, 0 failed, 12 ignored** (`1h43m21s`, exit 0).
   - Notable Enterprise suites included in this passing run:
     - `ea-daemon` (`main` 3/3 including `preflight_validates_workspace_and_rejects_corrupt_config_or_db`, `deployment_cli` 2/2, `health_binary_version` 1/1)
     - `ea-core` lib (`24/24`), `ea-extensions` lib (`12/12`), `ea-workspace` lib (`11/11`), `ea-llm` lib (`12/12`), `ea-sandbox` lib (`4/4`), `ea-mcp` lib (`8/8`), `ea-policy` lib (`3/3`), `ea-scheduler` lib (`3/3`)
     - `ea-gateway`: lib (`21/21`), `operational_readiness` (`1/1`), `admin_console_and_rbac` (`7/7`), `bot_outlook_gitea_and_mcp` (`4/4`), `department_connector_rbac` (`3/3`), `department_lifecycle` (`4/4`), `department_routines` (`2/2`), `durable_run_recovery` (`13/13`), `group_boro_and_brain_docs` (`6/6`), `inference_accounting` (`3/3`), `inference_scheduler_e2e` (`6/6`), `leader_dispatch` (`3/3`), `leader_proactive_chat` (`3/3`), `notifications` (`3/3`), `team_bot_busy_delivery_e2e` (`4/4`), `team_bot_completion` (`5/5`), `team_bot_creation_bulk_import_and_password` (`5/5`), `team_bot_shared_workspace_and_queue` (`8/8`), `workflow_gateway_host` (`2/2`)
   - *Note per `INFERENCE_HANDOFF.txt`*: macOS FSEvents experienced OS watcher registration timeouts in parallel test harnesses, so `--features notify/macos_kqueue` is used for CI/workspace verification while keeping default OS backend untouched in production builds.

2. **Daemon Binary Build**
   ```bash
   cargo build -p ea-daemon --locked
   ```
   - Exit 0.

3. **Desktop Typecheck, Unit/DOM Tests, Build & Electron Smoke**
   ```bash
   cd apps/desktop && npm test && npm run smoke
   ```
   - `tsc --noEmit`: 0 errors.
   - Node unit suites (`node --import tsx --test`): **65 passed, 0 failed**.
   - Vitest happy-dom suites (`15` files): **113 passed, 0 failed**.
   - Production bundle build: exit 0.
   - `npm run smoke`: **exit 0** (`ELECTRON_SMOKE_OK` verified for both legacy/personal-on and personal-off configurations, including P7/P8 department/ops/proactive API checks).

4. **Deployment Script Syntax Check**
   ```bash
   bash -n deploy/mac-mini-daemon.sh deploy/pack-daemon-bundle.sh deploy/build-client-installer.sh
   ```
   - Exit 0.

## 5. Guide 12.2 Release Checklist Status

| Check Item | In-Repo Automated Status | Remaining Hardware / Pilot Gate |
| --- | --- | --- |
| Dual-config login, upgrade & personal-off isolation | Verified via `smoke.mjs`, `department_lifecycle`, `authz` | Live LaunchDaemon unattended reboot/wake test on Mac mini |
| Leader rotation, scoped job management & handoff | Verified via `department_lifecycle`, `leader_proactive_chat`, Admin Console DOM tests | Pilot team rotation drill |
| Specialist direct routing, group Primary independence & `/status` 0-LLM | Verified via `leader_dispatch`, `group_boro_and_brain_docs` | Pilot observational audit |
| Global pool scheduling, cancellation, budgets, compaction, cache & usage telemetry | Verified via `inference_scheduler_e2e`, `inference_accounting` | 100-sample Mac Studio dual-host vs single-host benchmark |
| Isolation of connectors, workspaces, search, memory, artifacts, queues & notifications | Verified across gateway E2E & desktop DOM suites | Multi-user UI visual audit (3 locales x 2 themes x window sizes) & OS notification checks |
| Flow A (Req->PR + QA) & Flow B (Routine maintenance + reply-to-resume) E2E | Verified via `workflow_gateway_host`, `department_routines`, `leader_proactive_chat` | 2–4 week R&D pilot (5–10 users) |
| Dual-host benchmark, hardware sizing, RPO/RTO restore & rollback drill | Tooling ready (`preflight`, `drain`, `backup`, `restore`, `--probe`) | Must be executed on physical Mac mini + Mac Studio 256 GB by IT/Ops before general release |

# P7 Validation Report — Leader Proactive Chat, Reply-to-Resume & Desktop Management

Date: 2026-12-13  
Parent Guide: `docs/dev-guides/DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md` (Chapter 10)  
Handoff Track: `docs/dev-guides/INFERENCE_HANDOFF.txt` (Stage 3 / P7)

## 1. Implemented Scope

### 1.1 Protocol, Session & Notifications
- **`crates/ea-protocol/src/lib.rs`**:
  - Added `ProactiveMessageMeta` (`message_id`, `run_id`, `step_key`, `reply_required`, `action_kind`, `department_id`, `speaker_agent_id`, `origin_agent_id`, `expires_at_ms`, `item_keys`).
  - Extended `Op::UserTurn` with `in_reply_to_message_id: Option<String>`.
  - Extended `Op::DeliverProactiveMessage` and `EventMsg::TurnStarted` with `proactive_meta: Option<ProactiveMessageMeta>`.
  - Extended `NotificationRecord` with `proactive_message_id: Option<String>` and `run_id: Option<String>`.
- **`crates/ea-core/src/session.rs` & `crates/ea-gateway/src/notifications.rs`**:
  - Added `deliver_proactive_assistant_message_with_meta` emitting `proactive_meta` on `TurnStarted`.
  - Added idempotent SQLite migrations for `proactive_message_id` and `run_id` columns in `notifications` and `NotificationStore::insert_with_proactive`.

### 1.2 Proactive Delivery Service, Reply-to-Resume & Operations Overview
- **`crates/ea-gateway/src/proactive.sql` & `crates/ea-gateway/src/proactive.rs`**:
  - Added persistent `proactive_messages`, `proactive_message_items`, `proactive_channel_deliveries`, `proactive_responses`, and `proactive_delivery_prefs` tables.
  - Implemented `RecipientRule` resolution (`Submitter`, `ProjectOwner`, `ApprovedApprover`, `DepartmentOwner`, `AuthorizedWatcher`, `ProjectGroup`) and `ProactiveDeliveryService`:
    - Atomic `(event_key, recipient_id)` idempotency and single-notification fan-out.
    - Auto-created private Leader DM sessions for never-chatted owners; missing-owner escalation to department owner.
    - Group-to-DM confidential split for approval/secret-sensitive proactive prompts.
    - Quiet-hours / cooldown suppression for routine advisories while bypassing quiet-hours for `reply_required` / `urgent` alerts.
    - Unified `handle_response_sync` shared between `POST /api/proactive-messages/{id}/responses` and chat `Op::UserTurn { in_reply_to_message_id }`, enforcing cross-account and cross-department rejection, expiration checks, optimistic `expected_revision` checks, approval-channel-required guard, multi-item clarification selection, Flow B per-item QA/defer actions, and Leader rotation preserving historical `speaker_agent_id`.
    - Mounted `GET /api/proactive-messages`, `PUT /api/proactive-messages/preferences`, `POST /api/departments/{id}/proactive-messages`, and `POST /api/proactive-messages/{id}/responses`.
- **`crates/ea-gateway/src/admin_routes.rs`**:
  - Added `GET /api/admin/ops/overview` returning aggregated `inference_pool`, `queue_summary`, per-department `departments` metrics, and `storage` (`db_bytes`, `latest_backup_at_ms`, `backup_status`) gated to `SystemAdmin` and active department admins.

### 1.3 Desktop Client Wiring & Multi-Locale UI
- **Contracts & IPC (`apps/desktop/src/shared/` & `apps/desktop/src/main/` & `apps/desktop/src/coordinator/`)**:
  - Updated `ea-types.ts`, `desktop-contracts/{account,bots}.ts`, `ipc-handlers/{account,bots}.ts`, `agent-dispatch/index.ts`, and `source-transport/index.ts` for departments, ops overview, proactive messages, `in_reply_to_message_id`, and skill governance metadata.
- **Renderer (`apps/desktop/src/renderer/`)**:
  - `app-runtime/index.ts`: Wired `departments`, `proactiveMessages`, `replyToProactiveMessage`, `adminOpsOverview`, corresponding `StateRevisions`, `handleAgentStateChanged` refreshes, `resetWorkspaceForIdentitySwitch` cleanup, `openNotification` proactive reply focus, and personal-off `resolveTeamEntry` fallback.
  - `transcript-store/index.ts` & `views/transcript-stage.tsx`: Displayed `proactiveMeta` badge and inline Reply button on proactive turns, reply-to-resume banner above the composer, and `inReplyToMessageId` submission.
  - `views/sidebar-pane.tsx`: Added Department Leader badge beside Leader Team Bots and department-admin Admin Console entry.
  - `views/tabs/skills-tab.tsx`: Displayed Skill `version`, `allowed_job_codes` scope, and `revoked` badges (disabling toggle when revoked).
  - `views/modals/{admin-console-panel,settings-modal}.tsx`: Added **Departments** (create, activate draft, rotate Leader, bind bot + `job_code`, add member with revision guard) and **Operations** (`AdminOpsOverview` metrics) tabs.
  - `notification-delivery.ts`, `notification-center.tsx`, `shared/i18n/notification-copy.ts`, `shared/i18n/locales/{en-US,zh-CN,ja-JP}.ts`: Added system-level `proactive_action_required` notification handling and synchronized 3-locale copy with zero emoji.

## 2. Verified Commands & Results

1. **Workspace Check**
   ```bash
   cargo check --workspace --tests --locked --jobs 4
   ```
   - Exit 0, **0 errors, 0 warnings**.

2. **Backend Integration & Regression Suites**
   ```bash
   cargo test --workspace --locked \
     --test leader_proactive_chat \
     --test notifications \
     --test routine_main_chat_and_os_notification \
     --test admin_console_and_rbac \
     --test department_lifecycle \
     --test team_bot_completion \
     --jobs 4
   ```
   - `admin_console_and_rbac`: **7 passed, 0 failed**
   - `department_lifecycle`: **4 passed, 0 failed**
   - `leader_proactive_chat`: **3 passed, 0 failed**
   - `notifications`: **3 passed, 0 failed**
   - `routine_main_chat_and_os_notification`: **2 passed, 0 failed**
   - `team_bot_completion`: **5 passed, 0 failed**
   - **Total**: **24 passed, 0 failed**

3. **Desktop Unit, DOM & Build Verification**
   ```bash
   cd apps/desktop && npm test
   ```
   - `tsc --noEmit`: exit 0, **0 errors**.
   - Node unit suites (`node --import tsx --test`): **65 passed, 0 failed**.
   - Vitest happy-dom UI suites (`15` files): **113 passed, 0 failed** (including `p7-departments-ops-proactive.test.tsx`, `notification-localization.test.tsx`, `realtime-state-sync.test.tsx`).
   - Production Vite/esbuild bundle build: exit 0.

4. **Desktop Electron Smoke Verification**
   ```bash
   cd apps/desktop && npm run smoke
   ```
   - Exit 0 (`ELECTRON_SMOKE_OK` verified for both personal-on and personal-off profiles).

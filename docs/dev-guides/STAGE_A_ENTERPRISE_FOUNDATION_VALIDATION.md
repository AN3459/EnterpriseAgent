# Stage A 验收与验证记录（企业基础能力与上一轮 P0～P8 遗留问题）

> **依据指南**：[BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md) 第 2、3、4 节及第 9 节阶段 A
> **总台账**：[BOT_COLLAB_GUIDE_PROGRESS.md](BOT_COLLAB_GUIDE_PROGRESS.md)

---

## 一、实现清单

### 1. 后端企业模式、执行闭环与运维隔离（`crates/ea-gateway`）

1. **企业模式真实前置检查（不降低安全门槛）**：
   - `crates/ea-gateway/src/lib.rs`（`validate_policy` + `validate_enterprise_runtime`）与 `crates/ea-gateway/src/admin_routes.rs`（`run_preflight_checks`、`get_readiness`）：
     - `DeploymentMode::Enterprise` 启动必须满足：`SecurityPreset::StrictAsk`、关闭 `cloud_fallback_enabled`、远端 HTTP 模型基址或校验开关满足合规、非空 `auth_token` 授权令牌以及激活受控 shell sandbox（非 `"none"` / `"unrestricted"`）。
     - `GET /api/readiness` 补全 `deployment_mode` 与 `enterprise_prerequisites_ok` 诊断字段。
2. **交付判据与执行状态分离（`workflow_host.rs` + `workflow.sql`）**：
   - 新增 `model_turn_status`、`run_state`、`verified`、`evidence_json`、`external_receipt` 列（含幂等 `ALTER TABLE` 兼容升级）。
   - 子任务在出现 `tool_error`、`output_truncated` 或明确开启 `require_verified_evidence: true` 而未验证时真实标记 `needs_review` 并拒绝伪完成。
   - 对 `execute_published_workflow` 与 `spawn_agent` 补齐 `is_draining()` 准入拒绝。
3. **主动消息响应闭环、冷会话加载、独立 QA 子任务与渠道投递跟踪（`proactive.rs` + `proactive.sql` + `execution_store.rs` + `lib.rs`）**：
   - 彻底移除 `handle_response_sync` 中的 `tokio::task::block_in_place`（避免单线程运行时 panic），在 `lib.rs` 新增 `submit_with_rbac_receipt_async` 供 HTTP `routes_ext.rs` 与 WebSocket `handle_ws_connection` 直接异步调用。
   - `proactive_channel_deliveries` 初始写为 `'pending'`，成功交付 chat / inbox 后迁移至 `'delivered'` / `'suppressed'` / `'failed'` 并回填 `target_record_id`。
   - `handle_response_async` 在 `resolve_single_reply` 中真实加载冷会话或新建受权会话并经 `team_bot_queues.submit_with_run` 派发真实运行；在 `resolve_multi_item_actions` (`"qa"`) 中为每条确认项拉起独立受限 `"qa_"` 会话与 `qa_run_id`；`draining` 期间返回 `503 daemon_draining`。
   - 新增 `GET /api/proactive-messages` 查询过滤（`reply_state`、`department_id`）及 `GET /api/proactive-messages/preferences`。
   - 新增 `GatewayState::drain_delivery_outbox_once`（2s 后台轮询）：子运行（`delegation` / `callback`）静默归档不唤醒 Leader，受权根任务终态按 `event_key` 幂等发送单次 `task_terminal` 通知。
4. **部门运维指标作用域隔离与连接器/委派路由完善（`admin_routes.rs` + `identities.rs`）**：
   - `GET /api/admin/ops/overview` 为非系统管理员仅返回其管理的部门，且 `queue_summary` 严格仅统计受管部门（不再泄漏全系统统计），`storage` 返回 `{ db_bytes: 0, restricted: true, backup_status: "restricted" }`；各部门统计新增真实 `queued_runs`、`running_runs`、`waiting_approval_runs`、`waiting_child_runs`、`pending_approvals`、`max_queue_age_ms`、`failed_runs_24h` 及顶层 `draining`。
   - 完善 `/api/departments/{id}/identities`、`/connectors`、`/grants` 元数据，新增 `POST /api/departments/{id}/connectors/{cid}/test` 与 `GET/POST/DELETE /api/departments/{id}/delegations[/{did}]`。

### 2. 桌面端类型、IPC 与 UI 缺口修复（`apps/desktop`）

1. **契约与运行时（`ea-types.ts`、`desktop-contracts/{account,bots}.ts`、`ipc-handlers/{account,bots}.ts`、`app-runtime/index.ts`、`main/index.ts`）**：
   - 补全 `getDepartment`、`getDepartmentMigrationPreview`、`retireAgent`、部门服务身份/连接器测试/授权/委派 CRUD、`getDaemonReadiness`、`setDaemonDrain`、`getProactivePreferences`、`updateProactivePreferences` 与 `placement` 字段转发。
   - 修复 `main/index.ts` `--smoke-test` 启动强制清空 `authToken` 的问题，改读 `process.env.EA_AUTH_TOKEN` 以支持企业模式冒烟测试；更新 `app-runtime/index.ts` Smoke 自检以验证 `enterprise` 模式与 `/api/readiness`。
2. **界面能力与权限修复**：
   - `settings-modal.tsx`：修复部门管理员无法打开 `AdminConsolePanel` 的权限判断（`canCreate || isDeptAdmin`）；在 Daemon 页增加企业就绪状态与维护排空（Drain/Resume）控制；在 Security 页补全企业部署模式与推理并发池策略配置；在 Notifications 页增加主动消息免打扰时段与冷却设置。
   - `admin-console-panel.tsx`：修复 Ops 卡片错误复用全局统计及 `active_runs` 的问题，展示按部门隔离的真实排队/审批/等待子任务与排空切换按钮；在 Bots 页增加归档停用（Retire）操作；在 Departments 页补全组织改名、停用/启用、成员角色与主部门切换/移出、Leader 变更原因与本部门 Bot 筛选、旧组织迁移预览卡片以及可展开的服务身份 / 连接器测试 / 授权与后台委派面板。
   - `create-team-bot-modal.tsx`：支持选择受管部门归属（`placement`：`department_id`、`job_code`、`workspace_policy`），选中部门后自动置空并锁定自定义工作区路径。
   - `notification-center.tsx`：增加「待办跟进 / Follow-ups」标签页，展示 `proactiveMessages` 状态徽章、快速跳转回复与逐项 `Run QA` / `Defer 24h` 动作。
   - 三语言（`en-US`、`zh-CN`、`ja-JP`）100% 键与占位符对齐，零 emoji。

---

## 二、实测结果

### 1. Rust 后端集成测试（`ea-gateway`）

- `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test leader_proactive_chat --test workflow_gateway_host --test department_routines --locked --jobs 4`：
  - `department_routines`：**2 passed; 0 failed**（17.69s）
  - `leader_proactive_chat`：**3 passed; 0 failed**（18.40s）
  - `workflow_gateway_host`：**2 passed; 0 failed**（18.31s）
- `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test department_lifecycle --test department_connector_rbac --test operational_readiness --test inference_accounting --locked --jobs 4`：
  - `department_connector_rbac`：**3 passed; 0 failed**（24.99s）
  - `department_lifecycle`：**4 passed; 0 failed**（18.11s）
  - `inference_accounting`：**3 passed; 0 failed**（20.05s）
  - `operational_readiness`：**1 passed; 0 failed**（19.29s；随后在 `admin_routes.rs` 补全 `db_bytes: 0` 后再次运行 **1 passed; 0 failed**，16.64s）
- 新增集成测试 `crates/ea-gateway/tests/stage_a_enterprise_foundation.rs`：
  - `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test stage_a_enterprise_foundation --test operational_readiness --locked --jobs 4`：**5 passed; 0 failed**（26.71s）+ `operational_readiness` **1 passed; 0 failed**（16.64s）
- `cargo build -p ea-daemon --bin ea-daemon --locked --jobs 4`：编译成功（0 warnings）。

### 2. 桌面端测试与 3 Profile Electron Smoke（`apps/desktop`）

- `cd apps/desktop && npm test`：
  - `tsc --noEmit`：**0 errors**
  - `node tools/test-unit.mjs`：Node 单元测试（含三语言键/占位符全量校验与零 emoji 规则）与全部 **17 个 Vitest DOM 测试文件 / 118 项测试**（含新增 `stage-a-admin-proactive.test.tsx`）**全部通过**
  - `node tools/build.mjs`：打包通过
- `cd apps/desktop && npm run smoke`：
  - `default` profile（port 19800）：**ELECTRON_SMOKE_OK**
  - `personal_off` profile（port 19801）：**ELECTRON_SMOKE_OK**
  - `enterprise` profile（`deploy/enterprise.example.toml` + `EA_AUTH_TOKEN` + `StrictAsk`，port 19802）：**ELECTRON_SMOKE_OK**

### 3. Electron 真实桌面端视觉验证（3 语言 × 双主题 × 常规/最小窗口）

使用本地 Electron 真实进程捕获并人工核查 6 组 Stage A 核心页面截图（`overflowX: false`）：
- `zh-CN` · Dark · `1280×800`：组织管理 -> 部门与可展开的身份/连接器/委派治理面板
- `en-US` · Light · `1280×800`：运营监控面板 -> 维护排空与单部门队列/审批指标卡
- `ja-JP` · Dark · `1080×700`：安全与审计 -> 企业部署模式与推理并发池配置
- `zh-CN` · Light · `1080×700`：守护进程 -> 企业就绪检查与排空按钮
- `en-US` · Dark · `1280×800`：通知中心 -> Follow-ups 主动待办多条目 QA / Defer 交互
- `ja-JP` · Light · `1280×800`：新建数字员工 -> 部门归属与受管工作区联动锁定

---

## 三、待真实企业环境验证项（Mock 替代范围说明）

- 企业真实 AD/LDAP/OIDC 目录登录、外部企业邮箱/OAuth2/GitHub 生产连接器及物理双机（Mac Studio LAN + 客户端）联调依赖现场基础设施与企业凭据，已在本地集成测试与 Smoke 中通过隔离 SQLite 与 Mock HTTP 验证，留待企业试点环境现场验收。

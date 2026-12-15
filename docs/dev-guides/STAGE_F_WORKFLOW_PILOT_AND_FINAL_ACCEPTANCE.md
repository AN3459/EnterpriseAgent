# 阶段 F：完整工作流、知识双人审批、运维可观测性与最终验收报告

> **依据指南**：[BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md) 第 4 节、第 9 节（阶段 F）及第 9.1 节  
> **台账索引**：[BOT_COLLAB_GUIDE_PROGRESS.md](BOT_COLLAB_GUIDE_PROGRESS.md)  
> **验收日期**：2026-12-15

---

## 1. 阶段 F 核心实施范围与代码落点

### 1.1 后端（`crates/ea-gateway`）

| 能力域 | 实现文件与符号 | 关键行为与安全不变量 |
| --- | --- | --- |
| **工作流列表、取消、恢复与维护巡检** | [workflow_host.rs](../../crates/ea-gateway/src/workflow_host.rs) | 新增 `WorkflowStore::list_workflows`、`WorkflowStore::list_workflow_runs`、`cancel_workflow_run` 状态流转（`running/queued/waiting_approval -> cancelled`）及路由 `GET /api/departments/{id}/workflows`、`GET /api/departments/{id}/workflow-runs`、`POST /api/workflow-runs/{id}/resume`（仅恢复 `cancelled/failed/needs_review`，`completed` 返回 `409 Conflict`，维护排空期间拒绝 `503 Service Unavailable`；成员仅看本人运行记录，部门管理员看本部门全量） |
| **运维遥测明细、协作健康与磁盘空间** | [admin_routes.rs](../../crates/ea-gateway/src/admin_routes.rs) | 扩展 `get_admin_ops_overview` 返回：`failure_breakdown`（近 24 小时 `failed` / `needs_review` / `budget_exceeded`）、`bot_collab_health`（`open_conversations` / `escalated_conversations` / `queued_deliveries` / `needs_review_deliveries`）、`storage.shared_blobs_bytes`（`shared_blobs/` 目录递归大小）及 `storage.free_disk_bytes`（`df -Pk` 可用磁盘字节）；严格按 `SystemAdmin` 全系统 vs 部门管理员仅本部门隔离 |
| **群聊/跨会话附件与内部消息 403 对齐** | [lib.rs](../../crates/ea-gateway/src/lib.rs#L1341-L1606) | 全量回归期间发现 Stage B `submit_with_rbac_receipt` 重构时三处权限拒绝误用 `400 BAD_REQUEST`：`DeliverProactiveMessage` 内部接口限制（`L1342`）、群聊禁止 `AllowForSession`（`L1467`）及跨会话未上传附件访问（`L1605`），均统一恢复为 `StatusCode::FORBIDDEN (403)`，并分别经 `group_chat_primary_delegation_direct_mention_and_standing_grant_lock_e2e` 与 `multimodal_vision_e2e` 验证通过 |
| **阶段 F 端到端集成测试** | [stage_f_workflow_pilot_e2e.rs](../../crates/ea-gateway/tests/stage_f_workflow_pilot_e2e.rs) | 3 项端到端测试：`stage_f_workflows_list_run_cancel_resume_dispatch_and_maintenance`（Leader 分诊 `dispatch` + 工作流注册/运行/取消/恢复 + 例程绑定工作流 + 维护项查询）、`stage_f_department_knowledge_propose_review_search_and_revoke`（员工提案 → 检索不可见 → 管理员审批队列 → 四眼审批禁止自审 → 批准后可检索 → 撤销后立即排除）、`stage_f_ops_overview_telemetry_scoping_and_backup_recovery`（遥测权限隔离 + `VACUUM INTO` 热备份数据库与 `shared_blobs/` 异目录冷恢复验证） |

### 1.2 桌面端全链路贯通（`apps/desktop`）

- **类型与协议契约**：[ea-types.ts](../../apps/desktop/src/shared/ea-types.ts)（扩展 `AdminOpsOverview` 含 `failure_breakdown`、`bot_collab_health`、`shared_blobs_bytes`、`free_disk_bytes`，新增 `WorkflowDefinitionRecord`、`WorkflowRunRecord`、`MaintenanceItemRecord`、`RoutineBindingRecord`、`DepartmentDispatchPreview`、`KnowledgeEntryView`、`KnowledgeProposalReceipt`）→ [bots.ts (contracts)](../../apps/desktop/src/shared/desktop-contracts/bots.ts)（新增 14 项 `BotMethods` RPC 声明）→ [bots.ts (main IPC)](../../apps/desktop/src/main/ipc-handlers/bots.ts)（完整实现 14 项 Gateway HTTP 转发）→ [app-runtime/index.ts](../../apps/desktop/src/renderer/app-runtime/index.ts)（暴露同名运行时方法并在变更后派发 `handleAgentStateChanged`）。
- **三语本地化与无 Emoji 约束**：[en-US.ts](../../apps/desktop/src/shared/i18n/locales/en-US.ts)、[zh-CN.ts](../../apps/desktop/src/shared/i18n/locales/zh-CN.ts)、[ja-JP.ts](../../apps/desktop/src/shared/i18n/locales/ja-JP.ts) 新增 `stageF.*` 词条，键名、插值占位符 `{var}` 100% 对齐，零 Emoji。
- **管理台（[admin-console-panel.tsx](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx)）**：
  - 部门治理卡片接入**部门工作流与维护巡检**（注册发布工作流、一键运行、查看最近运行记录、取消活动运行、恢复重跑 `cancelled/failed/needs_review`、查看维护巡检发现项）。
  - **运维监控（Ops）**展示 `24h 失败明细`（`OpsFailureBreakdownCard`）、`跨 Bot 协作健康度`（`OpsCollabHealthCard`）及共享交付目录占用与磁盘剩余空间。
- **Bot 详情面板（[bot-details-pane.tsx](../../apps/desktop/src/renderer/views/bot-details-pane.tsx)）**：
  - 新增 **Leader 路由分诊预览**（`bot-dispatch-preview-card`，仅部门 Leader Bot 展示）。
  - 新增 **部门知识库**（`bot-knowledge-card`，支持关键词检索已发布知识、提交新知识提案，管理员可见审批队列，前端按四眼原则禁用自审批准按钮，支持批准发布与撤销）。
- **例程管理（[automations-tab.tsx](../../apps/desktop/src/renderer/views/tabs/automations-tab.tsx)）**：为可管理的部门 Team Bot 例程增加**绑定已审批工作流**选择器与保存反馈。
- **样式（[components.css](../../apps/desktop/src/renderer/styles/components.css)）**：补齐 `.sand-input`、`.sand-stagef-input-row`、`.sand-stagef-row`、`.sand-stagef-textarea` 主题变量样式，保证按钮不换行与长 ID/路径安全折行。

---

## 2. 自动化测试验证结果（实测记录）

### 2.1 桌面端验证（于最终代码与样式微调后执行）

- **命令**：`cd apps/desktop && npm test && npm run smoke`（退出码 `0`）
- **结果**：
  - `tsc --noEmit`：0 错误。
  - Node 单元测试（`node tools/test-unit.mjs`）：**65 项用例全部通过**（含三端协议一致性、RBAC、三语词条与占位符契约、Notification 本地化、WireFrame v3、工作区与鉴权模块）。
  - Vitest DOM 套件：**21/21 文件、134/134 用例全部通过**（含新增 [stage-f-workflows-knowledge-ops.test.tsx](../../apps/desktop/src/renderer/__tests__/stage-f-workflows-knowledge-ops.test.tsx)：三语零 Emoji 校验、14 项 Stage F 契约→Main IPC Handler→AppRuntime 方法三端对齐校验、`AdminConsolePanel` 工作流/运行/维护/Ops UI 交互、`BotDetailsPane` 知识四眼审批与 Leader 分诊、`AutomationsTab` 例程绑定工作流）。
  - Electron Smoke（`npm run smoke`）：`ELECTRON_SMOKE_OK`（覆盖全形态启动与核心就绪探针）。

### 2.2 Rust 后端验证与 Workspace 回归

> **运行环境诊断备注**：本机 `target/debug/deps` 目录累积了 625,666 个历史构建产物，导致 macOS `rustls_native_certs` 首次调用 `CFBundleGetMainBundle()`（`SecTrustSettingsCopyCertificates`）时遍历目录约耗时 15–20 秒/二进制；经进程采样确认并非死锁（参见 `hooks.rs` / `xai_grok_extra_ca` 调用栈）。

- **Stage F 专项端到端**：`NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test stage_f_workflow_pilot_e2e --locked --jobs 4` → **3/3 通过**（`18.06s`）。
- **多模态视觉 403 对齐复验**：`NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test multimodal_vision_e2e --locked --jobs 4` → **3/3 通过**（`18.77s`）。
- **全工作区回归（`NO_PROXY=localhost,127.0.0.1,::1 cargo test --workspace --locked --jobs 4 --no-fail-fast`）** 实测统计（运行到 vendored `xai_workflow` doc-tests 后按用户指令停止等待）：
  - **已统计通过**：`194` 组测试套件、`4,202` 项测试通过（`ea-core` `27/27`、`ea-daemon` 库测 `3/3` + `deployment_cli` `2/2` + `health_binary_version` `1/1`、`ea-extensions` `12/12`、`ea-llm` `12/12`、`ea-mcp` `8/8`、`ea-policy` `3/3`、`ea-sandbox` `6/6`、`ea-scheduler` `3/3`、`ea-workspace` `33/33`）。
  - **`ea-gateway`（30 组套件中 29 组全绿）**：`lib` `21/21`、`admin_console_and_rbac` `7/7`、`bot_conversations_shared_artifacts` `4/4`、`bot_outlook_gitea_and_mcp` `4/4`、`continuous_chat` `10/10`、`department_connector_rbac` `3/3`、`department_lifecycle` `4/4`、`department_routines` `2/2`、`durable_run_recovery` `13/13`、`enterprise_office_excel_ppt_e2e` `2/2`、`group_boro_and_brain_docs` `6/6`、`inference_accounting` `3/3`、`inference_scheduler_e2e` `6/6`、`leader_dispatch` `3/3`、`leader_proactive_chat` `3/3`、`managed_git_workspace` `6/6`、`multi_user_identity` `5/5`、`multimodal_vision_e2e` `3/3`、`notifications` `3/3`、`operational_readiness` `1/1`、`realtime_bidirectional_sync` `3/3`、`routine_main_chat_and_os_notification` `2/2`、`soul_memory` `4/4`、`stage_a_enterprise_foundation` `5/5`、`stage_f_workflow_pilot_e2e` `3/3`、`team_bot_busy_delivery_e2e` `4/4`、`team_bot_completion` `5/5`、`team_bot_creation_bulk_import_and_password` `5/5`、`tool_profile_enforcement` `2/2`、`workflow_gateway_host` `2/2`、`workspace_visibility_matrix` `3/3`。
  - **2 项暴露出的失败（如实记录）**：
    1. `crates/ea-gateway/tests/team_bot_shared_workspace_and_queue.rs:437`（`team_bot_replies_to_duplicate_and_notifies_watcher_in_their_own_chat`，同文件其余 7/8 通过）：在高负载 workspace 并行下断言 `server.work(BOB).await.active.is_some()` 失败（需单独排查竞态或 Stage B 入队时序，待后续回归收敛）。
    2. vendored `watcher::tests::integration::project_dir_nested_worktrees_cost_no_extra_watches`（1/114 失败）。

---

## 3. 12 组合真实 Electron 视觉验收（`zh-CN` / `en-US` / `ja-JP` × `dark` / `light` × `1280x800` / `960x640`）

通过独立 Electron 实屏脚本渲染完整构建产物（`apps/desktop/build/app/renderer`），并通过 `read_file` 逐一核对全部 12 张 PNG 截图（首轮发现 `.sand-input` 缺少圆角与主题边框导致渲染为系统灰矩形及并排间距偏紧；随即在 [components.css](../../apps/desktop/src/renderer/styles/components.css)、[admin-console-panel.tsx](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx) 与 [bot-details-pane.tsx](../../apps/desktop/src/renderer/views/bot-details-pane.tsx) 中修复并重建复拍 12 张截图，复检全数通过）：

| 编号 | 视图 | 语言 | 主题 | 窗口尺寸 | 横向溢出 | 实屏检查结论 |
| --- | --- | --- | --- | --- | --- | --- |
| 01 | Bot 详情（Leader 分诊 + 知识库） | `zh-CN` | `dark` | `1280x800` | `false` | 检索、已发布知识、提案表单、待审队列（批准/撤销）、Leader 按钮居中对齐无裁剪 |
| 02 | Bot 详情（紧凑布局） | `zh-CN` | `light` | `960x640` | `false` | 浅色对比度清晰，按钮完整展示无换行溢出 |
| 03 | Bot 详情（紧凑布局） | `en-US` | `dark` | `960x640` | `false` | `Department Knowledge`、`Submit Proposal`、`Publish`/`Revoke` 正常折行 |
| 04 | Bot 详情 | `ja-JP` | `light` | `1280x800` | `false` | `部門ナレッジ`、`公開承認`/`失効` 日文翻译自然无截断 |
| 05 | 管理台 → 部门工作流与维护 | `zh-CN` | `light` | `1280x800` | `false` | 两列输入框对齐、Rhai 脚本框与运行/恢复重跑/维护项卡片层次清晰 |
| 06 | 管理台 → 部门工作流与维护 | `en-US` | `dark` | `1280x800` | `false` | `Dependency Security Audit`、`Run`/`Resume` 与维护发现项清晰易读 |
| 07 | 管理台 → 工作流（紧凑） | `ja-JP` | `dark` | `960x640` | `false` | `ワークフロー公開`、`再開` 在 960x640 下无挤压裁剪 |
| 08 | 管理台 → 工作流（紧凑） | `en-US` | `light` | `960x640` | `false` | 表单与运行历史卡片响应式贴合 |
| 09 | 管理台 → Ops 运维监控 | `zh-CN` | `dark` | `1280x800` | `false` | 展示推理池、队列积压、DB + 共享对象 + 磁盘余量、24h 失败明细、协作健康度 |
| 10 | 管理台 → Ops 运维监控 | `ja-JP` | `light` | `1280x800` | `false` | 五张监控卡在浅色 2x3 自适应网格下排列整齐，无遮挡 |
| 11 | Bot 设置 → 定时任务（工作流绑定） | `en-US` | `light` | `1280x800` | `false` | `Bind Approved Workflow` 下拉框与 `Bind` 按钮可交互且无溢出 |
| 12 | Bot 设置 → 定时任务（紧凑） | `ja-JP` | `dark` | `960x640` | `false` | `承認済みワークフローを紐付け` 下拉框与按钮完整可见 |

---

## 4. 角色 × 入口 × 结果权限矩阵

| 角色 | 入口 / 接口 | 允许与拒绝结果 |
| --- | --- | --- |
| **System Admin** | 全部管理台标签页、全系统 Ops、工作流发布/运行/取消/恢复 | 允许查看全系统统计、注册工作流、审批非本人提案知识（4-Eyes） |
| **部门管理员（非 System Admin）** | 管理台部门与本部门 Ops、工作流发布/运行/取消/恢复 | 允许管理所属部门工作流与维护项；Ops 仅返回所属部门指标；禁止访问他部门数据 |
| **普通部门成员** | 部门工作流列表、发起运行、查看本人运行与知识检索/提案 | 可列出/运行已发布工作流并恢复/取消**本人**运行；禁止查看他人运行记录；知识批准返回 `403 FORBIDDEN` |
| **提案人本人（即使为管理员）** | 知识审批队列 `Publish` | 受 4-Eyes 策略阻止（服务端返回 `403`，前端按钮禁用并提示 `knowledgeSelfReviewHint`） |
| **跨部门 / 未授权主体** | 工作流 / 知识 / 协作会话 / 群聊 `AllowForSession` / 跨会话附件 | 返回 `403 FORBIDDEN` 或 `404` 隐身拒绝，不泄露目标实体存在性 |

---

## 5. 需真实企业环境 / 硬件现场签收的清单（不得以测试替身代签）

以下项目依赖真实生产外部服务或物理算力硬件，已在代码层面完成协议、校验、预检与隔离边界，留待客户现场试点阶段实测签收：

1. **真实企业认证接入**：企业 IdP / ADID / LDAP 同步、真实部门服务身份与 Outlook / 企业邮箱 / OAuth 令牌轮换及 HTTPS/TLS 双向认证。
2. **Mac Studio 实体推理压测**：Qwen / vLLM / MLX 实机首 Token 延迟（TTFT）、KV Cache 实际前缀命中率、双常驻模型峰值并发抢占与服务端显式取消耗时基准测试。
3. **真实企业 Git 与 CI/PR 交付闭环**：连接企业内网 Gitea / GitLab / GitHub 仓库的 SHA 绑定远端 Push、受保护分支 Webhook 回执对账及多员工实体 Git 冲突发布试点。
4. **多机持久化恢复与 RPO/RTO 演练**：Mac mini 守护进程跨机备份（`sqlite3 .backup` / `VACUUM INTO` + `shared_blobs/` 镜像）与冷重启无人登录自动恢复演练。
5. **待单独收敛项**：排查 `team_bot_shared_workspace_and_queue.rs:437` 在并行负载下 `work(BOB).active` 提前结束还是等待时序的竞态问题；在 CI/本机通过定期清理 `target/debug/deps` 或独立 `CARGO_TARGET_DIR` 消除 `rustls_native_certs` 扫描历史产物耗时。

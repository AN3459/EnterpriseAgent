# 跨岗位 Bot 协作、沙盒 Git、工具管理与实时对话实施进度台账

> **依据指南**：[BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md)
> **维护原则**：每完成一个阶段并通过适用验证后更新本台账并提交推送，确保跨会话/压缩后无断点接续。

## 2026-12-16 企业验收复核

本节更新下方历史阶段的验收口径。历史“已验收”限于当时的本地测试。分项状态见[企业修复与验收记录](ENTERPRISE_ACCEPTANCE_REMEDIATION_VALIDATION.md)，性能数据见[Rust 测试报告](RUST_TEST_PERFORMANCE_VALIDATION.md)。

- A 至 C 已复核严格沙盒能力、HOME 读边界、队列重复提交、未确认出箱及按供应商标注的工具开销估算。对应提交为 `c6e6a3f` 和 Batch 3。
- D 至 E 已接入部门服务身份、固定基线、推送审批、会话项目隔离、共享发布与版本差异、投递续租及终态过滤。对应提交为 `66119bb` 和 Batch 3。
- F 已验证取消后恢复、父运行关联、复用回执及服务端证据约束。单凭模型返回的 PR 进入复核。已补齐例程计划、预算与运维时间字段。详见 Batch 3 的本机与现场边界。
- 桌面 65 项 Node、137 项 Vitest 和三种 Smoke 通过。Electron 三语、双色、两种窗口共 120 张截图已检查。真实 IdP、受控 Git、跨机恢复及目标硬件仍待现场验收。

---

## 阶段总览

| 阶段 | 名称 | 状态 | 验证记录文档 | 关键交付与待办 |
| --- | --- | --- | --- | --- |
| **B** | 实时连续对话（§6 + 阶段 B） | **已完成并验收** | [CONTINUOUS_CHAT_STAGE_B_VALIDATION.md](CONTINUOUS_CHAT_STAGE_B_VALIDATION.md) | 统一输入框移除投递模式、WS/HTTP 幂等回执、`session_inputs` 持久化、步骤/审批/工具重评估、Ordering A/B 竞争、慢附件不阻塞、BotDetailsPane 持久运行视图、三语视觉检查 |
| **A** | 企业基础能力与上一轮 P0～P8 遗留问题（§2 + §4 相关缺口） | **已完成并验收** | [STAGE_A_ENTERPRISE_FOUNDATION_VALIDATION.md](STAGE_A_ENTERPRISE_FOUNDATION_VALIDATION.md) | 企业模式启动前置校验/Readiness、`workflow_host` 真实证据状态、主动响应异步闭环/QA/Outbox 消费/Draining、Ops 部门作用域指标、管理台/设置/通知中心/创建向导 UI 全补全 + 三端测试与 Enterprise Smoke 通过 |
| **C** | 工具配置、Skill 治理与上下文优化（§5） | **已完成并验收** | [STAGE_C_TOOL_SKILL_GOVERNANCE_VALIDATION.md](STAGE_C_TOOL_SKILL_GOVERNANCE_VALIDATION.md) | `ToolCatalogEntry`/`ToolProfileRevision`/`ToolBinding`/`EffectiveTools`、OpenAI wire schema 与 `cl100k_estimate` Token 精确预览、Capability Block 0 前缀 + `blake3` `schema_hash`、向导/部门/Bot 共用 `ToolPolicyEditor`、运行时/MCP 实时交集拦截、会话期间收紧横幅、`Skill` 版本/岗位作用域/依赖检查/吊销与恢复、三语三端测试与视觉验证 |
| **D** | 受管工作区、Git 与沙盒开发环境（§8） | **已完成并验收** | [STAGE_D_MANAGED_GIT_WORKSPACE_VALIDATION.md](STAGE_D_MANAGED_GIT_WORKSPACE_VALIDATION.md) | `WorkspaceKind` 四分类与按岗位默认、`workspace_provisioner.rs/.sql` 宿主受控 `git init`、macOS Seatbelt Fail-Closed 与只读 Plan Git 查询、安全构建 dotfile 与多文件事务冲突/发布、`legacy_shared` 显式迁移/回退、SHA 绑定远端 Git Push 审批、`GitRelay` pkt-line 校验、桌面端管理/诊断/发布 UI 与三端视觉验收 |
| **E** | 跨岗位 Bot 会话与共享交付目录（§7） | **已完成并验收** | [STAGE_E_BOT_COLLAB_SHARED_ARTIFACTS_VALIDATION.md](STAGE_E_BOT_COLLAB_SHARED_ARTIFACTS_VALIDATION.md) | `bot_conversations.rs/.sql` 持久收件箱与多轮线程、`bot_message_send/reply/read`、`shared_entries/versions/grants/message_artifacts` 与 `shared/` 逻辑路径映射、协作矩阵与防死锁防刷预算、桌面端协作线程与交付物面板 |
| **F** | 完整工作流、企业可用性与最终验收（§9） | **已完成并验收** | [STAGE_F_WORKFLOW_PILOT_AND_FINAL_ACCEPTANCE.md](STAGE_F_WORKFLOW_PILOT_AND_FINAL_ACCEPTANCE.md) | Leader 分诊预览 + 部门工作流/取消/恢复/维护项 + 例程绑定 + 知识双人审批 + Ops 失败明细/协作健康度/`shared_blobs` 与热备份恢复 + 三端单测/Smoke/12 组合全状态视觉验收 & `ea-gateway` 403 状态码对齐 |

---

## 待推进各阶段详细清单

### 阶段 A：企业基础与历史欠项（已完成并验收）
1. **交付判据与执行闭环修复（§2.1）**
   - [x] `workflow_host.rs`：分离模型回合、步骤执行、受控测试验证与外部回执；交付型步骤强制绑定实际提交/测试证据，缺证据落入 `needs_review`。
   - [x] `proactive.rs`：答复先校验原待办及版本、持久化续办意图、取得真实 `run_id` 后更新状态；支持冷会话按当前权限加载、换任移交及 QA 独立受限会话运行（异步无阻塞）。
   - [x] 终态发件箱与渠道闭环：打通 `execution.sql::delivery_outbox` 与 `proactive.sql::proactive_channel_deliveries`（初始 `pending`、成功取得目标回执后置 `delivered`、按规则路由避免子回合唤醒 Leader）。
   - [x] 统一维护排空准入：`execute_routine`、渠道入站、Workflow、`run_deliveries` 及收件队列在 draining 期间阻止新根任务与新租约。
2. **企业模式与基础设施加固（§2 & §3 & §4）**
   - [x] 核查 `validate_policy` 企业模式启用条件，对接真实生产鉴权前置校验与明确错误信息，保留安全拒绝而非移除检查。
   - [x] 管理台运营与组织管理闭环（§4 对应部分）：修复 `admin_routes.rs` 部门统计字段错位（如 `active_runs` vs 等待子任务）；补齐 `migration-preview` UI、组织改名/停用/成员角色/主部门/负责人安全转移、服务身份登记/停用/测试、资源授权（授予/撤销）、岗位置换（`placement`）/归档 (`/api/agents/{id}/retire`) 与部署诊断页。
   - [x] 主动通知中心多选/逐项处理、待办筛选与过期/被替代状态可视化。
3. **验证门槛**：阶段 A 后端单元/集成测试 + `apps/desktop` 测试 + 3-profile Smoke + 视觉验证 + 提交推送已全部完成。

### 阶段 C：工具配置、Skill 治理与上下文优化（已完成并验收）
1. [x] 统一工具目录（`ea-core::context::tool_catalog`）、部门岗位模板修订/回滚/乐观锁、Bot 绑定（`inherit` / `explicit` 含合法空集 `[]`）及有效工具集交集解析。
2. [x] 共用 `ToolPolicyEditor` 接入 Bot `Tools & Permissions`、管理台部门岗位模板（含 `EA_REVIEW_TOOL_AGENTS` 迁移）与新建向导；实时计算 OpenAI wire schema 字节与 Token 增减、依赖缺失警告一键补齐。
3. [x] 执行层（`execute_single_tool_with_images` & `mcp_tools::execute_mcp_route`）实时权限拦截与冷重启持久化，会话收紧检测并弹出开启新会话横幅。
4. [x] `Skill` 补齐 `version`、`allowed_job_codes`、`required_tools` 及 `revoke` / `restore` 接口与前端管理界面；保留固定前缀与 `schema_hash` KV Cache 友好性。

### 阶段 D：受管工作区、Git 与沙盒开发环境（已完成并验收）
1. [x] `workspace_provisioner.rs` & `.sql`：受管文档目录、受管本地 Git 仓库（`git init` 受控内部作者身份）、授权项目副本（含安全 build dotfile，屏蔽 `.env`/私钥/宿主 `.git/worktrees`）与旧共享工作区兼容/迁移与回退。
2. [x] 研发岗位默认本地 Git 环境、文件读写/构建/测试/分支提交与差异检查；收紧 macOS Seatbelt 隔离（Fail-Closed、独立沙盒 `$HOME`、屏蔽宿主机 `.ssh`/`.gitconfig`/数据库/兄弟会话）与 Plan/Viewer 只读 `git` 查询白名单。
3. [x] 多文件基线冲突检测、事务式发布/回滚、`GitRelay` pkt-line 解析与 SHA 绑定远端 Push/受保护分支审批门控；桌面端工作区诊断（含复制脱敏报告）、项目管理与多文件发布 UI 全闭环。

### 阶段 E：跨岗位 Bot 会话与共享交付目录（已完成并验收）
1. [x] `bot_conversations.rs/.sql` 持久收件箱与多轮线程、`bot_message_send`/`reply`/`read` 工具及免在线例程/事件触发（移除 `usr_alice` 默认回退）。
2. [x] `shared_entries`/`versions`/`grants`/`message_artifacts` 与 `shared/` 统一逻辑路径映射（`read_file` 透明拦截）、SHA-256 完整性、密钥扫描、乐观锁与撤权机制。
3. [x] 协作矩阵、循环委派深度检测与预算治理，以及桌面端管理台策略矩阵、协作记录与 `shared/` 交付物预览/撤权面板。

### 阶段 F：完整工作流、企业可用性与最终验收（已完成并验收）
1. [x] Leader 分诊预览、部门工作流注册/列表/运行/取消/恢复、维护巡检列表、例程绑定已审批工作流与部门知识双人提案/审批/撤销前后端全闭环。
2. [x] 运维监控台补齐 24h 失败分类、跨 Bot 协作健康度、共享对象存储占用及磁盘余量遥测，并验证 SQLite `VACUUM INTO` + `shared_blobs/` 热备份冷恢复与 403 权限状态码对齐。
3. [x] 完成桌面端三语契约/单测/Smoke、12 组合真实 Electron 视觉复检、分阶段与工作区回归（已如实记录 `team_bot_shared_workspace_and_queue:437` 竞态及需现场实测清单）。

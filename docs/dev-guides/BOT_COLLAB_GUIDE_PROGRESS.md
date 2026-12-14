# 跨岗位 Bot 协作、沙盒 Git、工具管理与实时对话实施进度台账

> **依据指南**：[BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md)
> **维护原则**：每完成一个阶段并通过适用验证后更新本台账并提交推送，确保跨会话/压缩后无断点接续。

---

## 阶段总览

| 阶段 | 名称 | 状态 | 验证记录文档 | 关键交付与待办 |
| --- | --- | --- | --- | --- |
| **B** | 实时连续对话（§6 + 阶段 B） | **已完成并验收** | [CONTINUOUS_CHAT_STAGE_B_VALIDATION.md](CONTINUOUS_CHAT_STAGE_B_VALIDATION.md) | 统一输入框移除投递模式、WS/HTTP 幂等回执、`session_inputs` 持久化、步骤/审批/工具重评估、Ordering A/B 竞争、慢附件不阻塞、BotDetailsPane 持久运行视图、三语视觉检查 |
| **A** | 企业基础能力与上一轮 P0～P8 遗留问题（§2 + §4 相关缺口） | **已完成并验收** | [STAGE_A_ENTERPRISE_FOUNDATION_VALIDATION.md](STAGE_A_ENTERPRISE_FOUNDATION_VALIDATION.md) | 企业模式启动前置校验/Readiness、`workflow_host` 真实证据状态、主动响应异步闭环/QA/Outbox 消费/Draining、Ops 部门作用域指标、管理台/设置/通知中心/创建向导 UI 全补全 + 三端测试与 Enterprise Smoke 通过 |
| **C** | 工具配置、Skill 治理与上下文优化（§5） | **待开始（下一阶段）** | — | `ToolCatalogEntry`/`ToolProfileRevision`/`ToolBinding`/`EffectiveTools`、向导/部门/Bot 共用编辑器、Token 预览对比、运行时交集校验、`Skill` 岗位作用域/依赖/撤销 |
| **D** | 受管工作区、Git 与沙盒开发环境（§8） | **待开始** | — | 文档目录/受管本地 Git 仓/授权项目副本/旧共享迁移、`workspace_provisioner.rs`、`git init` 受控作者、macOS Seatbelt 收紧、多文件基线事务发布与远端推送/PR 审批 |
| **E** | 跨岗位 Bot 会话与共享交付目录（§7） | **待开始** | — | `bot_conversations.rs/.sql` 持久收件箱与多轮线程、`bot_message_send/reply/read`、`shared_entries/versions/grants/message_artifacts` 与 `shared/` 逻辑路径映射、协作矩阵与防死锁防刷预算 |
| **F** | 完整工作流、企业可用性与最终验收（§9） | **待开始** | — | Leader 分诊 + 开发/QA 独立验收证据闭环 + Workflow 宿主强约束 + 运维健康/备份/排空监控台 + 全工作区回归 & 12 组合全状态视觉验收 |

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

### 阶段 C：工具配置、Skill 治理与上下文优化（下一阶段聚焦）
1. 建立统一工具目录、策略模板、部门与 Bot 工具配置修订及有效工具集交集解析。
2. 打通向导/部门/Bot 共用工具选择器与 Token 预算开销对比预览。
3. 补齐 Skill 版本、岗位作用域、依赖、发布/撤销与上下文前缀 KV Cache 稳定性优化。

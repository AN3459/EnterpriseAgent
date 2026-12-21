# 五大标准研发 Team Bot 套件、受管 Git 分支约束与结构化主动澄清（`ask_user_question`）开发指南

本文档记录 `EnterpriseAgent` 面向真实企业软件研发落地的第一阶段重构设计与实现：用覆盖**需求分析、开发、测试、安全性对应、运维**五大核心环节的默认内置 Team Bot 替换早期两个示例 Team Bot，补齐岗位 `ToolProfile` 与 `GitRelay` 受保护分支硬约束，并对齐 Codex / Grok Build / Antigravity 最佳实践实现**代码库感知的多轮结构化主动询问（`ask_user_question`）**。

---

## 1. 背景与设计目标

1. **研发岗位闭环开箱即用**：早期系统仅预置 `@sec-fixer` 与 `@release-steward` 两个偏向局部场景的默认 Team Bot，且内置岗位模板与 `ToolProfile` 存在断点（缺少 `ba` / `secops` / `sre` 专用工具集，部分岗位缺少 `search_tool`/`use_tool` 与 `office_*` 能力）。现统一升级为覆盖软件工程全生命周期的 **5 个默认内置 Team Bot** 与对应全局 `SKILL.md` 作业手册。
2. **模糊需求的“先读代码、再问关键细节”交互体验**：在需求分析与研发准备阶段，人类提出的需求往往简短模糊，遗漏边界条件、异常系处理（失败回滚 vs 部分成功清单）、权限边界与兼容要求。Agent 不能盲目脑补冗长空洞的 PRD，也不能不看现有代码就机械反问；必须**先只读检索工作区代码与 Office 文档**，收敛出基于真实架构的候选方案，再通过交互式卡片向用户确认关键决策（推荐方案置顶 + 权衡说明 + 单选/多选 + 自定义自由输入 + 一键按推荐继续 + 直接打字回复自动抢占）。
3. **受管 Git 远端分支硬隔离**：任何 Team Bot 推送远端代码时，宿主机 `GitRelay` 必须在协议层无条件拦截向 `main`、`master`、`release/*`、`hotfix/*`、`refs/tags/*` 的直接推送与任何远端引用删除，确保数字员工只能在 `bot/<handle>/<task>` 隔离分支交付并经人工评审合并。

---

## 2. 五大默认内置研发 Team Bot 与迁移机制

### 2.1 内置岗位矩阵

| Agent ID | Handle | 岗位代码 (`role`) | 模板 ID (`template_id`) | 默认预置 Skill | 核心职责与工具边界 |
| --- | --- | --- | --- | --- | --- |
| `agt_team_req_analyst` | `@req-analyst` | `ba` | `req_analyst` | `req-impact-discovery` + `office_*` | **需求与影响面分析官**：默认绑定 `builtin_ba`（代码/图谱/Office 只读 + `ask_user_question` + Mermaid/文件交付），**禁止**直接修改源码或执行 Shell；多轮澄清后输出影响面地图、异常系矩阵与 Given/When/Then 验收标准。 |
| `agt_team_dev_engineer` | `@dev-engineer` | `dev` | `dev_engineer` | `dev-branch-delivery` + `office_*` | **软件研发工程师**：阅读定版规格或向用户澄清实现歧义，在隔离工作分支执行编码、单元测试、静态检查并发布变更摘要。 |
| `agt_team_qa_verifier` | `@qa-verifier` | `qa` | `qa_verifier` | `qa-adversarial-verification` + `office_*` | **独立测试验证官**：与开发岗位职责分离，对照验收标准与异常系矩阵编写/运行正向、边界与故障注入测试，输出结构化通过/阻塞证据。 |
| `agt_team_secops` | `@secops` | `secops` | `secops_guardian` | `oss-vuln-remediation` + `office_*` | **安全与漏洞响应官**：负责依赖锁文件漏洞扫描、调用链可达性分析、凭据泄露排查、最小化安全补丁验证与安全公告起草。 |
| `agt_team_sre_ops` | `@sre-ops` | `sre` | `sre_ops` | `sre-triage-and-release` + `office_*` | **运维与发版管家**：负责发版准入核对、回滚预案审查、运行态健康巡检与事故时间线复盘。 |

### 2.2 幂等升级迁移（不复活管理员已删 Bot）

- `crates/ea-gateway/src/agents.rs` 新增 `agent_seed_migrations` 表，以 `five_builtin_team_bots_v1` 作为一次性迁移水位：
  - 全新数据库直接写入上述 5 个内置 Team Bot，不再创建 `agt_team_sec_fixer` 与 `agt_team_release_steward`。
  - 既有数据库首次升级启动时，自动清理旧的 `agt_team_sec_fixer` 与 `agt_team_release_steward`，补齐 5 个标准研发 Team Bot 及 5 份全局 `SKILL.md`，随后写入 `five_builtin_team_bots_v1`。此后管理员在后台删除任意内置 Bot，重启守护进程绝不会再次复活。
- `crates/ea-gateway/src/templates.rs` 同步暴露五大研发模板，并通过 `resolve_builtin_template` 兼容历史模板别名（`product_analyst -> req_analyst`、`backend_maintainer -> dev_engineer`、`release_steward -> sre_ops`）。
- `crates/ea-gateway/src/tool_profiles.rs` 在初始化时通过 `seed_builtin_ba_req_analyst_v1` 为 `agt_team_req_analyst` 一次性写入 `builtin_ba` 绑定，保证开箱即具备源码只读硬约束，同时允许管理员后续在工具策略面板自由调整。

---

## 3. 受管 Git 保护引用硬约束

- `crates/ea-sandbox/src/git_relay.rs` 与 `crates/ea-gateway/src/workspace_provisioner.rs` 统一将默认受保护引用集合扩展为：`main`、`master`、`release/*`、`hotfix/*`、`refs/tags/*`（同时匹配 `refs/heads/<pattern>` 与精确引用名）。
- 在 `GitRelay::forward` 处理 `git-receive-pack` 时，**在调用 `approve_push` 审批钩子之前**无条件解析 pkt-line 并拦截两类危险操作（直接返回 `403 FORBIDDEN`）：
  1. 目标引用命中任意受保护分支或标签规则；
  2. `new_sha` 为全 `0`（40 位零 SHA，即删除远端分支或标签）。

---

## 4. 结构化主动询问（`ask_user_question`）架构与调用链

### 4.1 协议与工具模型

- **协议层（`crates/ea-protocol/src/lib.rs`）**：
  - `UserQuestionOption { label, description }`
  - `UserQuestionItem { id, header, question, multi_select, options }`
  - `UserQuestionAnswer { selected_labels, custom_text }`
  - `UserQuestionResponse`（`#[serde(tag = "outcome", rename_all = "snake_case")]`）：`Submitted { answers: BTreeMap<String, UserQuestionAnswer> }`、`Skipped`、`SupersededByChat`
  - `Op::AnswerUserQuestion { request_id, response, answered_by }`
  - `EventMsg::UserQuestionRequired { request_id, call_id, questions, speaker, requested_by }`
  - `EventMsg::UserQuestionResolved { request_id, response, answered_by }`
- **工具规范化与结果格式化（`crates/ea-core/src/user_question.rs`）**：
  - 每次调用支持 1～4 道问题，每题 2～5 个预设选项；宽容解析 `multi_select` / `is_multi_select` / `multiSelect`，自动去重题号，并自动剥离模型偶发生成的冗余 `"Other"` / `"其他"` 占位项（前端原生提供自定义输入框）。
  - 严格冻结旧版静态工具集字节哈希：`base_definitions(false)`（`full-v1` / `legacy_full`）与 `full_v2_tool_definitions()`（`full-v2`）保持一字不改；新创建的未锁定会话自动演进至包含 `ask_user_question` 的 `full-v3`。

### 4.2 会话挂起、直接聊天抢占、权限与恢复不变量

1. **无头/非交互安全降级**：当会话无交互用户（定时例程 `rtw_*`、后台异步跨 Bot 委派 `bcw_*`）时，`ask_user_question` 不挂起等待，立即返回 `NO_INTERACTIVE_USER_TEXT` 指示模型采用最稳妥的推荐默认值并在摘要中注明假设。
2. **直接打字回复自动抢占（`SupersededByChat`）**：用户在看到提问卡片后，若不点击卡片而是直接在底部聊天框发送补充文本，`session.rs` 中的挂起等待器监听 `input_feed` 通知，立即发出 `EventMsg::UserQuestionResolved { response: SupersededByChat }` 收起待答卡，向工具返回“用户已直接在对话中回复”提示，并在下一推理步无缝消费该条新用户消息，彻底杜绝工具挂起与连续输入死锁。
3. **Team Bot 队列超时豁免**：`crates/ea-gateway/src/team_bot_queue.rs` 在收到 `UserQuestionRequired` 时同 `ApprovalRequired` 一样暂停工作项的执行超时计时器，收到 `UserQuestionResolved` 后恢复计时，避免等待人工思考确认期间误触发任务超时。
4. **严格 RBAC 与群聊路由**：
   - 1:1 私聊与任务线程中，`Op::AnswerUserQuestion` 列入 `ownership_sensitive`，非会话所属员工或只读 `Viewer` 提交一律拒绝并返回 `403 FORBIDDEN`；`answered_by` 始终由网关从已认证会话令牌注入，零信任客户端声明。
   - 群聊房间中，`group_room.rs` 将子工作会话发出的 `UserQuestionRequired` 冒泡至群事件流并记录于 `group_pending_questions`；群内任何非只读成员既可点击卡片回答（路由回原工作会话），也可在群内再次发消息触发抢占关闭。
5. **跨重启优雅续跑**：若守护进程在待答期间重启（内存中无活跃 `oneshot` 通道），网关从会话 `rollout.jsonl` 中检索未决的 `UserQuestionRequired`，持久化追加 `UserQuestionResolved`，并通过 `format_fallback_user_turn_prompt` 自动转化为一条结构化续跑 `Op::UserTurn` 继续完成需求定版。

### 4.3 桌面端交互组件与三语本地化

- 新增 `apps/desktop/src/renderer/components/user-question-card.tsx`（无任何 Emoji，纯矢量 `Icon` 与主题令牌样式）：
  - 单选题若首项带 `(Recommended)` / `(推荐)` / `(推奨)` 标记则默认预选并提取高亮推荐徽标，支持一键确认；多选题支持独立勾选；每题均附带可选的自定义方案/补充约束输入框；底部支持“确认提交”与“按推荐方案继续”。
  - 已决状态（`submitted` / `skipped` / `superseded_by_chat`）保留在对话流中渲染为紧凑只读摘要卡片，使多轮需求讨论的每一轮拍板结论清晰可追溯。
- `en-US.ts`、`zh-CN.ts`、`ja-JP.ts` 完整补齐 `chat.userQuestion.*`、`toolsCatalog.tools.ask_user_question.*` 与五大岗位模板文案。

---

## 5. 关键文件清单与回归验证

- **协议与核心运行时**：
  - `crates/ea-protocol/src/lib.rs`
  - `crates/ea-core/src/user_question.rs`
  - `crates/ea-core/src/context.rs`
  - `crates/ea-core/src/tools/mod.rs`
  - `crates/ea-core/src/session.rs`
- **沙盒 Git 与网关治理**：
  - `crates/ea-sandbox/src/git_relay.rs`
  - `crates/ea-gateway/src/agents.rs`
  - `crates/ea-gateway/src/templates.rs`
  - `crates/ea-gateway/src/tool_profiles.rs`
  - `crates/ea-gateway/src/group_room.rs`
  - `crates/ea-gateway/src/team_bot_queue.rs`
  - `crates/ea-gateway/src/lib.rs`
- **桌面客户端**：
  - `apps/desktop/src/shared/ea-types.ts`
  - `apps/desktop/src/coordinator/agent-dispatch/index.ts`
  - `apps/desktop/src/renderer/source-transport/index.ts`
  - `apps/desktop/src/renderer/app-runtime/index.ts`
  - `apps/desktop/src/renderer/transcript-store/index.ts`
  - `apps/desktop/src/renderer/components/user-question-card.tsx`
  - `apps/desktop/src/renderer/views/transcript-stage.tsx`
  - `apps/desktop/src/renderer/views/modals/create-team-bot-modal.tsx`
  - `apps/desktop/src/shared/i18n/locales/{en-US,zh-CN,ja-JP}.ts`
- **验证命令**：
  - `NO_PROXY=localhost,127.0.0.1,::1 cargo test --workspace --locked -j 4`
  - `cd apps/desktop && npm test`
  - `cd apps/desktop && npm run smoke`

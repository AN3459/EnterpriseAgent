# EnterpriseAgent Team Bot 完备化增量开发指南（对标 Grok Bot 0.75 Team Bot 全链路能力）

> **致下一会话开发模型的执行指令（Read First）**
> 本文档基于 `/Users/zhangchenhao/Documents/ChatGPT/grokbot/docs/team-bot-reverse`（`01` 至 `11-room-bots` 共 16 份 Team Bot 专项分析报告）与当前工作区 `/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent` 的最新代码，制定了将 Grok Team Bot 核心产品机制完整融入本项目的增量实施规范。
>
> **三大工程铁律（编码前必读）**：
> 1. **既有测试 100% 向后兼容**：当前仓库已落地 [GROK_BOT_DEV_GUIDE.md](./GROK_BOT_DEV_GUIDE.md) 与 [MULTI_USER_CONCURRENCY_DEV_GUIDE.md](./MULTI_USER_CONCURRENCY_DEV_GUIDE.md)。任何改动不得破坏既有 REST/WS JSON 兼容性和现有端到端测试（特别是 `team_bot_approval_escalation_blocks_collaborator_until_approver_signs_off`、`team_bot_isolated_worktree_concurrency_and_oss_vuln_patching_e2e` 等），全流程必须通过 `make test` 与 `cd apps/desktop && npm run build`。
> 2. **严守 Block 0 & Block 1 KV Cache 前缀稳定性**：`STATIC_SYSTEM_PROMPT`、`static_tool_definitions()`（Block 0）以及会话启动时生成的 `bootstrap`（Block 1）**严禁在会话中途变更**。群聊增量上下文（`new_messages`、`reply_to`）与任务线程引用必须作为当轮 User 消息或尾部 `<system-reminder>` 注入，确保内网 Mac Studio（`Qwen 3.8 Next`）的多并发 KV Cache 命中率。
> 3. **权限最小化与审批链完整保留**：在收紧“成员与 Team Bot 的 1v1 私聊仅本人可见”的同时，**必须保留** Team Bot 指定的 `approver_ids` / `managers` 对升级审批单（`Op::ApprovalDecision`）的跨会话签批能力，以及群聊内禁用 `AllowForSession` 的安全铁律。

---

## 1. 全景差距对照表（11 大报告能力域 vs 当前 `EnterpriseAgent`）

| 报告章节 | Grok Team Bot 核心机制 | 当前 `EnterpriseAgent` 现状与缺口 | 本次融合改造目标 |
| :--- | :--- | :--- | :--- |
| **01 成员私聊与名册投影** | 共享同一个 `agentId`，名册按当前访问者投影 `viewerIsOwner`、`viewerCanManage`、`viewerSessionId`；各成员私聊严格只对本人可见；支持原地分享与独立复制（`clone-receipt`）。 | **严重缺口**：`GET /api/sessions`（`lib.rs:749`）未按调用者过滤私聊会话，`app-runtime` 会把员工 B 直接塞进员工 A 与 Team Bot 的私聊会话；缺少 `viewer_*` 名册投影与 Bot 复制接口。 | 1. 严格隔离成员 1v1 私聊会话与转录访问；<br>2. 名册动态注入 `viewer_is_owner` / `viewer_can_manage` / `viewer_role` / `viewer_session_id`；<br>3. 新增 `POST /api/agents/{id}/clone` 安全复制蓝图（不泄露原密钥）。 |
| **02 & 11 桌面群聊与房间 Bot** | 房间创建与发消息带 `clientNonce` 幂等去重；席位控制并保护最后 1 位 Bot；支持非房主受控加 Bot；每个成员回合接收结构化 `room` + `peers` + 带 `is_self` 的增量 `new_messages` + `reply_to` 引用（回复某 Bot 即路由给该 Bot）；支持成员回合单点取消、`PASS` 静默跳过与群共享文档/画布读取。 | 1. 群成员某轮发言未同步进其他成员 Worker 的历史（跨专员失忆）；<br>2. `reply_to_seq` 被忽略（`_`），未用于路由或注入引用；<br>3. 建群强制 `>=2` Bot（不支持“多人类 + 1 个 Team Bot”协作群）；<br>4. 缺少成员回合单独取消与群共享产物文档库。 | 1. 按 `(room_sid, member_id)` 维护 `last_seen_seq` 游标，注入带 `is_self` 的增量 `new_messages` 与 `reply_to` 引用并支持回复自动点名；<br>2. 支持 `client_nonce` 幂等、保护最后 1 位 Bot、非房主加 Bot；<br>3. 支持取消单成员回合、`[PASS]` 跳过及群共享文档/画布面板。 |
| **03 多任务线程 (`Task Threads`)** | 同一个 Bot 下可并行维护多条任务线程（`task:<taskId>:<parentSessionId>`），支持**从任意消息拉起任务线程**、置顶、未读消除、标记 `open/done`、已完成未置顶项保留 3 天，且不同成员的任务阻塞状态完全独立。 | 当前仅有扁平 `sessions` 列表，无父子任务线程关联、无“从消息开启任务线程”、无 `open/done` 状态机与 3 天自动归档过滤。 | 新增 `agent_tasks` 表与全套 REST 接口 + 消息气泡「开启任务线程」动作 + 侧栏/详情页任务线程面板（含置顶、未读、阻塞/运行态投影、3 天归档过滤）。 |
| **04 后台工作胶囊 (`Background Work`)** | 统一按 Agent 聚合展示 `asyncTasks`、`subagents`（带 `freshUntilMs` 与 10s 补读）、`agentTasks`、`automations`。 | `SubagentUpdate` 仅作为瞬时事件流过，无按 Agent 汇总查询 `asyncTasks`（跨 Bot 异步投递）与活跃 `subagents` 的后台工作视图。 | 新增 `GET /api/agents/{id}/work` 聚合四类后台工作流，前端详情面板实时呈现活跃子代理、异步派单、任务线程与例程。 |
| **06 发布、可见性与细粒度授权** | 区分 `visibility`、`published` 与显式授权表（支持个人、部门/团队分组、全组织；角色分 `Owner` / `Manager` / `Collaborator` / `Viewer`），发布带明确回执。 | 仅有布尔值 `published` 和 `managers` 数组；一旦发布则全公司所有人均获 `Execute` 权限，缺少按部门受限可见与只读 `Viewer` 角色。 | 扩展 `BotVisibility`、`BotAccessRole`（含锁定 `Plan` 只读模式的 `Viewer`）与 `BotAccessGrant`（个人/部门/全员），升级 `AccessTab` 与发布回执。 |
| **07 共享记忆与学习审核** | 严格隔离个人会话上下文与团队共享学习；协作者提交的共享记忆/技能先进入待审核队列（上限 100 待审 / 20 已批），由 Owner/Manager 批准后才生效。 | **治理漏洞**：`promote_memory`（`routes_ext.rs:688`）与 `memory_save(scope="agent")` 允许任何普通员工未经审核直接覆写 Team Bot 全局共享记忆。 | 新增 `team_review_items` 审核表与审批流：非管理员写入/提升团队记忆或技能自动转入 `pending` 队列，Owner/Manager 审批通过后原子落盘生效。 |
| **08 Slack 与 Teams 渠道接入** | 按 `agentId + workspace/tenant` 独立维护安装状态机（未连接/待管理员批准/已连接/需更新）及外部账号身份映射，状态绝不跨 Bot 混用。 | 暂无多渠道安装状态管理与外部 IM 事件入站适配层。 | 新增 `channel_installations` 与身份绑定表、每 Bot 独立的 `ChannelsTab` 配置页（Slack / Teams / 企业 Webhook 状态机与管理员审批）及统一入站消息桥接端点。 |
| **09 共享工具与执行身份** | 私聊用成员独立工作区，群聊/频道用 Bot 专属共享工作区；共享会话的审批默认可由当次触发提问的成员（或指定 Approver）处理。 | 群聊默认落到发起人个人沙箱而非群固定共享工作区；审批未标注当轮触发人身份。 | 群房间固定分配 `<data_dir>/workspaces/rooms/<group_id>` 共享工作空间；审批事件携带 `requested_by` 并在未锁死专职审批人时允许当轮提问人签批。 |
| **10 Team Bot 例程 (`Routines`)** | 每条例程带 `runAs` 身份与服务端计算的 `viewerCapabilities`；手动触发按 `agentId + routineId` 防重入并带 3 秒冷却，实时回写运行完结状态。 | `RoutineScheduler` 触发后 `last_status` 永远停留在 `"dispatched"` / `"running"`（完结未回写）；缺少 `run_as`、`viewer_capabilities` 与 3 秒防重入保护。 | 补齐例程 `TurnCompleted` 状态回写、`run_as` 与 `viewer_capabilities` 投影、服务端在途去重 + 前后端 3 秒手动触发冷却。 |

---

## 2. Phase 1：成员私聊隔离、名册访问者投影、Bot 复制与细粒度授权（对应报告 `01` & `06`）

### 2.1 协议扩展（`crates/ea-protocol/src/lib.rs` & `apps/desktop/src/shared/ea-types.ts`）

1. **新增可见范围与四级访问角色结构**：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
   #[serde(rename_all = "snake_case")]
   pub enum BotVisibility {
       /// Visible only to owner and explicit managers.
       Private,
       /// Visible only to principals/departments listed in `access_grants` (when `published == true`).
       Restricted,
       /// Visible to principals in the same `department` as the owner (plus `access_grants`) when `published == true`.
       Department,
       /// Visible to all authenticated enterprise employees when `published == true` (default for existing Team Bots).
       #[default]
       Organization,
   }

   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "snake_case")]
   pub enum BotAccessRole {
       Owner,
       Manager,
       Collaborator,
       Viewer,
   }

   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "snake_case")]
   pub enum GrantSubjectKind {
       User,
       Department,
       Organization,
   }

   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct BotAccessGrant {
       pub subject_kind: GrantSubjectKind,
       /// Principal ID (e.g. `"usr_bob"`), exact department name (e.g. `"SRE & Reliability"`), or `"*"` for Organization.
       pub subject_id: String,
       pub role: BotAccessRole,
   }
   ```
2. **在 `AgentProfile` 上补充向后兼容字段（全部加 `#[serde(default)]`）**：
   - 持久化字段：
     - `pub visibility: BotVisibility`（Personal 默认 `Private`，TeamBot/Group 反序列化缺省为 `Organization` 以 100% 兼容旧数据）；
     - `pub access_grants: Vec<BotAccessGrant>`；
     - `pub allow_member_add_bot: bool`（供 Group 房间控制非房主成员是否可添加同团队 Bot）。
   - **每次按访问者动态计算的名册投影字段**（加 `#[serde(default, skip_serializing_if = "Option::is_none")]`，落库时可置 `None`，在 `GET /api/agents`、`GET /api/agents/{id}`、`POST /api/agents/{id}/publish` 返回前由网关调用 `project_agent_for_viewer(&mut profile, &caller, viewer_session_id, live_activity)` 填充）：
     - `pub viewer_is_owner: Option<bool>`
     - `pub viewer_can_manage: Option<bool>`
     - `pub viewer_role: Option<BotAccessRole>`
     - `pub viewer_session_id: Option<String>`（当前登录员工与该 Bot 最近活跃的主 1v1 会话 ID；对 Group 房间则是该房间的共享主会话 ID！）
     - `pub running_session_ids: Vec<String>`（当前访问者可见的活跃会话 ID）
     - `pub awaiting_session_ids: Vec<String>`（当前访问者可见或待其审批的阻塞会话 ID）
     - `pub active_group_room_ids: Vec<String>`（该 Team Bot 当前正在参与发言的群聊房间 ID 列表，严格与私聊 `running_session_ids` 区分，对齐报告 `11-room-bots/05`！）
     - `pub last_publish_receipt: Option<String>`（`"published"` | `"already_published"` | `"unpublished"`，既提供明确发布回执，又保持 `POST /api/agents/{id}/publish` 返回类型仍是 `Json<AgentProfile>`，零破坏现有调用方！）
3. **升级 `AgentProfile` 权限判定方法**：
   - 新增 `pub fn effective_role_for(&self, principal: &PrincipalRecord) -> Option<BotAccessRole>`：
     1. `principal.id == self.owner_id` -> `Some(BotAccessRole::Owner)`；
     2. `self.can_manage_by(principal)` 或命中 `access_grants` 中 `Manager` -> `Some(BotAccessRole::Manager)`；
     3. 若 `self.kind == AgentKind::Personal`：非本人一律返回 `None`；
     4. 若 `self.kind == AgentKind::Group`：命中 `human_member_ids` 或 `access_grants` 返回对应角色，否则若 `published && visibility == Organization` 返回 `Some(BotAccessRole::Collaborator)`；
     5. 若 `self.kind == AgentKind::TeamBot`：未 `published` 时非管理员返回 `None`；已 `published` 时，先查显式 `access_grants`（个人匹配优先于部门匹配，部门匹配优先于组织匹配），未命中显式条目时按 `visibility` 裁决（`Organization` -> `Some(Collaborator)`，`Department` 且同部门非空 -> `Some(Collaborator)`，`Restricted` / `Private` -> `None`）。
   - **强制执行 `Viewer` 只读边界**：在 `GatewayState::submit_with_rbac` 与 `create_session_for_agent` 中，若调用者对该 Team Bot 的有效角色为 `BotAccessRole::Viewer`：
     - 创建会话时强制锁定 `mode = AgentMode::Plan`；
     - 拒绝 `Op::ConfigureSession { mode: Some(AgentMode::Execute), .. }` 并返回 `403` 错误说明 `"Read-only Viewer access permits Plan mode inspection only"`。

### 2.2 严格隔离成员 1v1 私聊会话（修复串会话漏洞！）
1. **`GET /api/sessions`（`crates/ea-gateway/src/lib.rs:749`）**：
   - 解析当前调用者 `caller = routes_ext::resolve_caller_principal(&state, &headers)?`（注意：若无 session token 则回退 `X-EA-Principal`，默认 `"usr_alice"`，与现有逻辑完全一致）。
   - 过滤返回的 `SessionMeta` 列表：
     - **隐藏群内部 Worker 会话**：跳过 `session_id.starts_with("gw_")` 的内部桥接会话；
     - **群聊房间会话（`agent_kind == Some(AgentKind::Group)`）**：当该群对 `caller` 可见时保留；
     - **例程会话（`title.starts_with("[Routine]")`）**：当 `s.caller_id == Some(caller.id)` 或 `caller` 可管理对应 `agent_id` 时保留；
     - **个人助手与 Team Bot 的 1v1 私聊会话（含任务子线程）**：**仅当 `s.caller_id.as_deref() == Some(caller.id.as_str())`（或历史无主会话 `s.caller_id.is_none()`）时才返回**！员工 Bob 绝不能在会话列表里看到员工 Alice 与 `@sec-fixer` 的私聊记录！
2. **单会话读写与审批边界（`/ws`、`/attachments`、`/worktree-diff`、`/submit`）**：
   - 对非群聊的 1v1 私聊会话：
     - 普通员工仅能连接/读取自己创建的私聊会话（`meta.caller_id == Some(caller.id)`）；
     - **特例保留（兼容审批升级链！）**：当该会话绑定了 Team Bot 且调用者属于 `agent.can_approve(&caller.id)` 或 `agent.can_manage_by(&caller)` 时，允许其调用 `POST /api/sessions/{id}/submit` 提交 `Op::ApprovalDecision`（确保 `team_bot_approval_escalation_blocks_collaborator_until_approver_signs_off` 测试 100% 通过！）。
3. **前端 `apps/desktop` 适配**：
   - 在 `apps/desktop/src/renderer/app-runtime/index.ts`（如 `selectAgent` 与 `sendOrCreateAndSend` 约 873 行）查找默认会话时，优先使用服务端投影的 `agent.viewer_session_id`，或匹配 `s.agent_id === agent.id && (!s.caller_id || s.caller_id === currentPrincipalId) && !s.parent_session_id && !s.title.startsWith('[Routine]')`。

### 2.3 新增 Team Bot 安全复制接口（`POST /api/agents/{id}/clone`）
- 路由：`POST /api/agents/{id}/clone`，请求体 `{ "name": Option<String>, "handle": Option<String>, "as_personal": Option<bool> }`，返回 `{ "agent": AgentProfile, "clone_receipt_id": "clone-receipt-<uuid>" }`。
- 逻辑：只要调用者对源 Bot 可见，即可复制其 `description`、`instructions`、`skill_names`、`mcp_inheritance`、`default_mode`、`default_security`、`isolate_worktree`、`suggested_prompts`，生成新的 `id`、`owner_id = caller.id`、`published = false`（草稿态），**绝不复制源 Bot 的 `bot_secrets` 私密凭据值**。
- 前端在 `OverviewTab` / `BotDetailsPane` 增加「复制 Bot 副本 (Duplicate Bot)」按钮，遵循报告 `01` 的回执守卫：仅当用户当前仍停留在源 Bot 视图时才自动跳转到新副本。

---

## 3. Phase 2：多任务线程（`Task Threads`）与后台工作胶囊（对应报告 `03` & `04`）

### 3.1 新增持久化任务线程存储（`crates/ea-gateway/src/tasks.rs`）
在 `enterprise_agent.db` 中新建 `agent_tasks` 表：
```sql
CREATE TABLE IF NOT EXISTS agent_tasks (
    task_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL,
    owner_principal_id TEXT NOT NULL,
    parent_session_id TEXT,
    thread_session_id TEXT NOT NULL UNIQUE,
    source_entry_seq INTEGER,
    source_quote TEXT,
    title TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open', -- 'open' | 'done'
    pinned_at_ms INTEGER,
    last_read_seq INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    completed_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_agent_tasks_agent_owner ON agent_tasks(agent_id, owner_principal_id, updated_at_ms DESC);
```

1. **会话元数据扩展**：
   在 `ea_protocol::SessionMeta`（及 `store.rs` 的扩展 JSON、`ea-types.ts`）中增加可选字段：
   - `#[serde(default, skip_serializing_if = "Option::is_none")] pub parent_session_id: Option<String>`
   - `#[serde(default, skip_serializing_if = "Option::is_none")] pub task_id: Option<String>`
2. **核心任务接口（挂载于 `build_router`）**：
   - **`POST /api/agents/{id}/tasks`（新建任务线程 / 从消息拉起任务线程 `CreateThreadFromMessage`）**：
     - 请求体：`{ "title": Option<String>, "parent_session_id": Option<String>, "source_entry_seq": Option<u64>, "initial_prompt": Option<String>, "cwd": Option<PathBuf> }`
     - 校验调用者对 `agent_id` 可见；若传了 `parent_session_id`，校验调用者有权读取该父会话（可以是员工自己的 1v1 私聊会话，也可以是员工所在的群聊房间！）；
     - 若传了 `parent_session_id` + `source_entry_seq`，从父会话 `rollout.jsonl` 提取对应事件摘要/正文作为 `source_quote`（自动截取前 1,200 字符，并取首句作为默认 `title`）；
     - 为该任务创建独立的 `thread_session_id`（继承父会话的 `source_repo_cwd` 或分配独立 worktree，会话地址逻辑等价于 `task:<task_id>:<parent_session_id>`，保证不同成员哪怕针对同一条群消息拉起任务线程，也拥有各自独立的 `thread_session_id` 与隔离状态！）；
     - 若有 `source_quote` 或 `initial_prompt`，首轮自动拼装 `<thread_origin parent_session_id="..." entry_seq="...">引用内容</thread_origin>` 提交给 `thread_session_id`；
     - 返回 `AgentTaskView`（包含持久化字段 + 实时计算的运行投影 `runtime_state: "blocked" | "in_progress" | "idle" | "done"` 与 `unread_count: u64`）。
   - **`GET /api/agents/{id}/tasks?include_recently_done=true`**：
     - 仅返回 `owner_principal_id == caller.id` 的任务线程（成员间任务列表严格隔离）；
     - **排序与 3 天保留过滤（对齐报告 `03`）**：置顶项（`pinned_at_ms.is_some()`）优先按 `pinned_at_ms DESC` 置顶；未置顶的 `done` 任务若 `include_recently_done == false` 则隐藏，若 `include_recently_done == true` 则仅保留 `completed_at_ms >= now_ms() - 3 * 24 * 3600 * 1000`（72 小时内）的完成项！
     - **独立阻塞态计算**：根据 `thread_session_id` 对应的 `SessionHandle` 实时计算：若 `has_any_pending_approval()` 则 `runtime_state = "blocked"`；否则若 `is_turn_active()` 或有运行中子代理则 `"in_progress"`；否则按 `status` 返回 `"open"` / `"done"`。
   - **`PATCH /api/agents/{id}/tasks/{task_id}`**：
     - 支持原子更新 `status`（`"open"` <-> `"done"`，更新 `completed_at_ms`）、`pinned: Option<bool>`、`last_read_seq: Option<u64>`、`title: Option<String>`。

### 3.2 后台工作胶囊聚合接口（`GET /api/agents/{id}/work`，对应报告 `04`）
1. 在 `SessionHandle` 中维护轻量级活跃/近期子代理表 `subagents: Arc<DashMap<String, SubagentRecord>>`（在 `run_subagent` 发射 `EventMsg::SubagentUpdate` 时同步更新 `status`、`summary`、`started_at_ms` 以及 `fresh_until_ms = now_ms() + 10_000`）。
2. 在 `GatewayBotRouter`（`crates/ea-gateway/src/bot_router_impl.rs`）中提供 `list_async_deliveries_for_agent(agent_id: &str) -> Vec<AsyncBotTaskView>`，导出该 Bot 发起或接收的 `async` / `fire_and_forget` 跨 Bot 任务记录。
3. 新增 `GET /api/agents/{id}/work`，一次性返回：
   ```rust
   pub struct AgentWorkSnapshot {
       pub agent_id: String,
       pub tasks: Vec<AgentTaskView>,
       pub subagents: Vec<SubagentRecord>,
       pub async_tasks: Vec<AsyncBotTaskView>,
       pub routines: Vec<RoutineView>,
       pub generated_at_ms: i64,
   }
   ```
4. **桌面端 UI 接入（`apps/desktop`）**：
   - 在聊天消息行操作栏（`transcript-stage.tsx` / `transcript-row-actions`）新增 **「开启任务线程 (Start Thread)」** 图标按钮；
   - 在右侧 `BotDetailsPane`（当选中个人助手或 Team Bot 时）展示 **「任务线程 (Task Threads)」**（支持置顶、标为完成、未读红点、点击切换子线程对话）与 **「后台工作 (Background Work)」**（有活跃子代理时按 `fresh_until_ms` / 10 秒间隔自动刷新状态）。

---

## 4. Phase 3：团队共享记忆与技能学习审核队列（对应报告 `07`）

### 4.1 治理规则（彻底堵住普通成员未审污染 Team Bot 记忆的漏洞）
对标报告 `07-team-memory`：个人私聊上下文、待审核学习建议、已批准团队共享记忆三者严格分离：
- **Owner / Manager 操作**：在 UI 或会话中写入 Team Bot 的 `MemoryScope::Agent` 记忆或专属技能时，直接生效，同时记一条 `status = "approved"` 的审计记录便于团队回溯。
- **普通协作者（`Collaborator`）操作**：
  1. 调用 `POST /api/memories/{id}/promote` 将个人/工作区记忆推送给某个 Team Bot；
  2. 在 Team Bot 的 `MemoriesTab` 提交团队规则建议；
  3. 普通协作者发起的 Team Bot 会话在工具执行中调用 `memory_save(scope="agent", ...)` 或 `save_skill(...)`：
  -> **全部自动拦截并写入 `team_review_items` 待审核表（`status = "pending"`）**，绝不直接改写线上共享记忆库！工具向模型返回友好提示：`"Learning proposal '<key>' has been queued for @<handle> Owner/Manager review (id=rev_xxx)."`。

### 4.2 数据表与 API（`crates/ea-gateway/src/reviews.rs` 或 `ea-extensions`）
1. SQLite 表 `team_review_items`：
   - 字段：`id` (`rev_<uuid>`), `agent_id`, `kind` (`"memory"` | `"skill"`), `status` (`"pending"` | `"approved"` | `"rejected"`), `key_or_name`, `summary`, `proposed_content`, `tags_json`, `proposer_id`, `proposer_name`, `source_session_id`, `reviewer_id`, `reviewer_name`, `review_note`, `created_at_ms`, `reviewed_at_ms`。
2. REST 端点：
   - `GET /api/agents/{id}/reviews?status=pending|approved|rejected`（对齐报告 `07` 默认上限：`pending` 默认 `limit=100` 按 `created_at_ms DESC`；`approved` 默认 `limit=20` 按 `COALESCE(reviewed_at_ms, created_at_ms) DESC` 排序）；
   - `POST /api/agents/{id}/reviews`：显式提交一条记忆或技能建议；
   - `POST /api/agents/{id}/reviews/{review_id}/resolve`：请求 `{ "decision": "approve" | "reject", "note": Option<String> }`（仅 `agent.can_manage_by(&caller)` 可调用）：
     - 若 `"approve"` 且 `kind == "memory"`：原子调用 `memory_store.upsert_with_agent(MemoryScope::Agent, None, Some(&agent_id), Some(&proposer_id), ...)`；
     - 若 `"approve"` 且 `kind == "skill"`：调用 `SkillRegistry::save_skill` 并将技能名去重加入 `agent.skill_names`！
3. **前端 `MemoriesTab`（`apps/desktop/src/renderer/views/tabs/memories-tab.tsx`）升级**：
   - 当 `agent.kind === 'team_bot'` 时：
     - 顶部展示 **「待审核学习建议 (Pending Review Queue)」**（Owner/Manager 可一键「批准生效」或「驳回」，提交决定后同时重刷待审与已批列表）；
     - 下方 **「已批准团队共享记忆」** 按更新日期分组展示，支持展开/收起长内容；
     - 底部表单对非管理员显示为「向团队提交共享记忆建议」，对管理员显示为「直接保存共享记忆」。

---

## 5. Phase 4：群聊房间协作协议完备化（对应报告 `02`、`05` & `11-room-bots`）

### 5.1 建群幂等、席位上限与非房主加 Bot（`01-add-bot` & `02-group-chat`）
1. **幂等 `client_nonce`**：
   - `CreateGroupRequest` 支持可选 `pub client_nonce: Option<String>`：网关用内存 `DashMap<(String, String), String>`（`(caller_id, nonce) -> group_id`）去重，重复提交返回同一房间 `AgentProfile`；
   - `Op::UserTurn` 若携带已在该会话成功落盘过的 `client_turn_id`，直接幂等忽略避免网络重传触发双倍推理。
2. **房间席位与最后一位 Bot 保护规则**：
   - 调整 `create_group` 与 `update_group_members`（`crates/ea-gateway/src/routes_ext.rs:1146, 1262`）：
     - 允许 **“多人类成员 + 1 个 Team Bot”**（即当 `human_member_ids.len() >= 2` 时，`member_agent_ids.len() >= 1` 即可建群！纯单人建多专员群仍保持总参与者 `human + bot >= 2` 且至少保留 `1` 个 Bot）；
     - 强制上限校验：单个房间最多 `6` 个 Bot（`MAX_ROOM_BOTS = 6`）、最多 `20` 名人类成员（`MAX_ROOM_HUMANS = 20`），移除成员时始终保护最后 1 位 Bot 不可被移除。
   - **非房主安全追加单个 Bot 入口**：新增 `POST /api/groups/{id}/members/add`（请求 `{ "agent_id": "agt_..." }`）：当调用者是房间内人类成员且 `group.allow_member_add_bot == true`（或调用者是管理员），且目标为已发布可见的 `TeamBot` 且未满 6 席位时，服务端在互斥保护下读取最新 `member_agent_ids` 并**追加**该单项 ID，彻底解决两个群成员同时加人时的覆盖竞态！

### 5.2 引用回复自动点名 + 带 `is_self` 的结构化增量共享上下文（`02-task-dispatch` & `03-shared-context`）
解决当前群聊中“专员 A 说完话后，下一轮点名专员 B 时专员 B 看不到群里刚发生了什么”以及“点击回复某专员气泡未自动路由给该专员”的核心痛点：

1. **解析被引用消息（`reply_to_seq`）与隐式路由**：
   - 在 `crates/ea-gateway/src/group_room.rs` 的 `spawn_group_user_turn` 中传入 `reply_to_seq: Option<u64>`；
   - 从房间 `rollout.jsonl` 查找 `seq == reply_to_seq`（或包含该 seq 的最近一条用户/助手消息）提取 `ReplyQuote { speaker: MessageAuthor, text: String }`；
   - **路由优先级（对齐报告 `11-room-bots/02`）**：
     1. 若消息正文或 `mentioned_agent_ids` 显式 `@` 点名了群内成员 Bot -> 路由给被显式 `@` 的所有成员 Bot（可并行）；
     2. 否则，若 `reply_to_seq` 指向的消息发言人是群内某位成员 Bot `@X` -> **自动将 `@X` 作为本轮目标成员 Bot**！
     3. 否则（普通未点名群发言）-> 路由给房间的 `Primary Bot` 先接话分诊。
2. **按 `(room_session_id, member_agent_id)` 注入增量 `<room_shared_context>`（含 `is_self` 标记！）**：
   - 在 `GatewayBotRouter` 或 `GatewayState` 中维护 `room_member_cursors: DashMap<(String, String), u64>`，记录每个成员 Bot 在该房间上次已消费到的房间 `rollout.jsonl` 最大 `seq`；
   - 每次调用 `run_single_group_member_turn` 前，从房间 `rollout.jsonl` 读取 `(last_cursor..current_room_seq]` 之间的已完成用户发言与各 Bot 发言，为当前目标成员 `member.id` 组装结构化上下文块（严格对齐报告 `11-room-bots/03` 的字段合同）：
     ```xml
     <room_shared_context room_id="agt_group_..." room_session_id="sess_..." room_name="...">
       <peers>
         <peer id="agt_team_..." handle="@..." name="...">...</peer>
       </peers>
       <new_messages>
         <msg speaker_kind="human" speaker_name="Alice Chen" is_self="false">刚才的扫描结果如何？</msg>
         <msg speaker_kind="agent" speaker_name="@sec-fixer" is_self="true">已发现 1 个高危依赖。</msg>
       </new_messages>
       <reply_to speaker_kind="agent" speaker_name="@sec-fixer" is_self="true">已发现 1 个高危依赖。</reply_to>
     </room_shared_context>
     ```
   - 当本轮成功投递后，推进 `(room_session_id, member.id)` 的游标至 `current_room_seq`！

### 5.3 成员回合结算状态（含 `[PASS]`）、单成员取消与群共享文档（`04-shared-resources` & `05-turn-settlement`）
1. **单成员回合精准取消接口**：
   - 新增 `POST /api/sessions/{room_session_id}/group-turns/{agent_id}/cancel`（请求 `{ "reason": Option<String> }`）：查找 `(room_worker:<room_session_id>, agent_id)` 对应的 `worker_handle` 发送 `Op::Interrupt`，仅中止该位 Bot 的群内回合，不影响同房间并行工作的其他专员，返回 `{ "delivered": true, "agent_id": ... }`。
2. **`[PASS]` 静默跳过支持**：
   - 若群成员 Bot 回复内容去空白后等于 `"[PASS]"`，不在群主屏刷无意义废话气泡，而是在 `GroupTurnStateChanged` / `TurnCompleted` 中记录结算状态为 `"pass"`。
3. **群房间共享文档/画布读取（`GET /api/sessions/{id}/artifacts`）**：
   - 自动扫描该房间会话工作区（`<data_dir>/workspaces/rooms/<group_id>` 或绑定目录）内由 Bot 生成的 `.md`、`.html`、`.svg`、`.json`、`.csv` 报告产物（排除源码依赖目录），在 `BotDetailsPane` 新增 **「群共享文档与画布 (Shared Docs & Canvases)」** 列表，支持一键弹窗预览 Markdown / HTML Canvas 或下载。

---

## 6. Phase 5：执行身份边界、当轮提问人审批权与 Team Bot 例程增强（对应报告 `09` & `10`）

### 6.1 群房间专属共享工作空间与当轮应答审批归属（`09-tools-and-execution-identity`）
1. **私聊 vs 群聊工作空间边界**：
   - 成员与 Team Bot 的 1v1 私聊：未指定仓库时分配成员专属沙箱 `<data_dir>/workspaces/<caller_id>/<session_id>`，指定仓库且 `isolate_worktree == true` 时分配成员会话独占 worktree；
   - `AgentKind::Group` 群聊房间：未指定外部代码仓库时，固定挂载到**该群房间持久共享工作空间 `<data_dir>/workspaces/rooms/<group_agent_id>`**，使房间内所有人类与多位成员 Bot 在多轮协作中共享同一份生成文档与中间脚本产物！
2. **共享会话中的当轮提问人审批权**：
   - 在 `EventMsg::ApprovalRequired` 中增加可选字段 `#[serde(default, skip_serializing_if = "Option::is_none")] pub requested_by: Option<String>`（填入触发当前 Turn 的人类 `caller_id`）；
   - 在 `GatewayState::submit_with_rbac` 处理群聊审批 `Op::ApprovalDecision` 时：若群房间未由管理员显式锁死窄名单 `approver_ids`，允许**触发本轮对话的提问成员本人（`requested_by == Some(caller_id)`）**或房间管理员点击 `ApproveOnce` / `Deny`（仍然严格禁止 `AllowForSession`！）。

### 6.2 Team Bot 例程 `runAs`、`viewerCapabilities`、完结状态回写与 3 秒防抖（`10-routines`）
1. **修复例程完结状态未回写 Bug**：
   - 在 `GatewayState::execute_routine`（`crates/ea-gateway/src/lib.rs:480`）启动例程会话后，派生一个轻量后台监听协程订阅该 `meta.session_id` 的 `TurnCompleted` 事件：一旦收到 `TurnCompleted`，立即根据 `TurnEndStatus` 调用 `self.scheduler.update_run_result(&routine.id, Some(&meta.session_id), "completed" | "interrupted" | "failed: ...")`！
2. **丰富例程返回投影（兼容原 `RoutineRecord` JSON 字段，直接附加可选投影字段）**：
   - 在 `ea_protocol::RoutineRecord`（及 `ea-types.ts`）中补充：
     - `pub run_as_display_name: Option<String>`
     - `pub run_as_is_viewer: Option<bool>`（`routine.created_by.as_deref() == Some(caller.id.as_str())`）
     - `pub viewer_can_trigger: Option<bool>`
     - `pub viewer_can_toggle: Option<bool>`
     - `pub viewer_can_delete: Option<bool>`
   - 在 `GET /api/routines` 中按当前登录员工与绑定 Bot 的 `allow_collaborator_routines` / `can_manage_by` 动态填充上述字段。
3. **手动触发（`POST /api/routines/{id}/run`）在途去重与 3 秒冷却**：
   - 在 `GatewayState` 维护 `routine_manual_runs: DashMap<(String, String), (i64, Option<String>)>`（Key 为 `(agent_id_or_global, routine_id)`，记录 `(last_triggered_ms, active_session_id)`）；
   - 若距上次手动触发不足 `3,000 ms` 或上一轮手动运行会话仍在 `is_turn_active()`，直接幂等返回在途 `session_id` 与 `"cooldown_or_running": true`，不重复拉起双份会话；前端 `automations-tab.tsx` 同步为「立即运行」按钮增加 3 秒冷却态与在途 Spinner。

---

## 7. Phase 6：Slack / Microsoft Teams 渠道安装状态机与入站桥接（对应报告 `08`）

为每个 Team Bot 提供独立的企业 IM 渠道接入管理与真实入站 Webhook 路由（状态严格按 `agent_id` 隔离，绝不跨 Bot 混用）：

1. **新增 `crates/ea-gateway/src/channels.rs`（SQLite 持久化）**：
   - 表 `channel_installations`：
     - `id`, `agent_id`, `provider` (`"slack"` | `"teams"`), `workspace_or_tenant_id`, `workspace_name`, `status` (`"not_connected"` | `"pending_admin_approval"` | `"connected"` | `"update_required"` | `"error"`), `bot_token_secret_name`, `signing_secret`, `installed_by`, `approved_by`, `updated_at_ms`（`UNIQUE(agent_id, provider, workspace_or_tenant_id)`）。
   - 表 `channel_identity_links`：
     - `(provider, external_user_id) -> principal_id`（支持将 Slack/Teams 用户映射回企业员工工号，使外部私信继承正确的员工 RBAC 身份！）。
2. **REST 接口**：
   - `GET /api/agents/{id}/channels`：列出该 Team Bot 名下所有 Slack Workspace 与 Teams Tenant 的连接状态；
   - `POST /api/agents/{id}/channels/{provider}/connect`：请求连接指定 `workspace_or_tenant_id` 与 `workspace_name`。若调用者是 `SystemAdmin`，状态可直接设为 `"connected"`；若调用者是 `TeamBotAdmin` 或 Bot `Manager`，状态进入 `"pending_admin_approval"` 等待系统管理员审批；
   - `POST /api/agents/{id}/channels/{provider}/approve`（仅 `SystemAdmin`）：批准待审安装，状态流转为 `"connected"`；
   - `DELETE /api/agents/{id}/channels/{provider}?workspace_id=...`：卸载断开连接；
   - `POST /api/channels/{provider}/{agent_id}/events`：**真实入站消息桥接 Webhook**！接收标准化事件 `{ "workspace_id": "...", "external_user_id": "...", "channel_type": "dm" | "channel", "external_thread_id": "...", "text": "..." }`：
     - 校验该 `(agent_id, provider, workspace_id)` 已处于 `"connected"` 状态；
     - 解析映射后的 `principal_id`；若是 `"dm"` 则路由至该员工与该 Team Bot 的专属私聊会话，若是 `"channel"` / 线程则路由至按 `(agent_id, provider, external_thread_id)` 绑定的共享频道会话并投递 `Op::UserTurn`！
3. **桌面端 `ChannelsTab`（`apps/desktop/src/renderer/views/tabs/channels-tab.tsx`）**：
   - 在 `BotConfigureDialog`（`bot-configure-dialog.tsx`）的 `TEAM_BOT_TABS` 中新增 `channels` 标签页（Slack & Microsoft Teams 卡片、Workspace/Tenant 绑定表单、待管理员审批徽章、`SystemAdmin` 一键批准按钮、以及入站 Webhook 调试地址展示，切换不同 Bot 对话框时严格按 `agent.id` 隔离状态）。

---

## 8. Phase 7：端到端验收测试清单（Acceptance Criteria）

完成上述 6 个实施阶段后，请编写并通过以下核心自动化测试：

1. **`member_private_dm_isolation_viewer_projection_and_clone_e2e`（验证报告 `01` & `06`）**：
   - `usr_alice` 与 `usr_bob` 分别同 `@sec-fixer` 开启 1v1 私聊；
   - 断言 `GET /api/sessions` 对 Alice 只返回 Alice 的私聊会话、对 Bob 只返回 Bob 的私聊会话，且 `GET /api/agents` 返回给两人的 `viewer_session_id` 各自指向本人的私聊会话；
   - 将某 Team Bot 设为 `visibility = Restricted` 并给 `usr_bob` 授予 `BotAccessRole::Viewer`，断言 Bob 可查看该 Bot 并发起 `Plan` 只读对话，但尝试切换 `Execute` 模式被 `403` 拦截；
   - 调用 `POST /api/agents/{id}/clone`，断言生成独立草稿副本且不泄露原 Bot 的 `bot_secrets`。
2. **`task_threads_from_message_independent_blocking_and_retention_e2e`（验证报告 `03` & `04`）**：
   - 从会话某条消息 `seq` 调用 `POST /api/agents/{id}/tasks` 拉起任务子线程，验证引用上下文写入、置顶排序、`open -> done` 状态切换、超过 72 小时的未置顶 `done` 任务自动过滤；
   - 验证成员 A 的任务线程处于 `ApprovalRequired`（`runtime_state == "blocked"`）时，成员 B 的任务线程仍独立运行并保持 `"in_progress"` / `"open"`；验证 `GET /api/agents/{id}/work` 准确聚合 `tasks`、`subagents`、`async_tasks` 与 `routines`。
3. **`team_learning_review_queue_blocks_unapproved_memory_poisoning_e2e`（验证报告 `07`）**：
   - 普通成员 `usr_bob` 调用 `promote_memory`（或在会话内触发 `memory_save(scope="agent")`）向 `@sec-fixer` 提交规则；
   - 断言提交后 `@sec-fixer` 的已生效共享记忆中**尚未包含**该条目，而 `GET /api/agents/agt_team_sec_fixer/reviews?status=pending` 出现该待审项；
   - 管理员 `usr_carol` 调用 `/resolve` 选择 `approve` 后，断言该记忆正式进入 `MemoryStore`（`MemoryScope::Agent`）并出现在 `status=approved` 列表中。
4. **`group_room_incremental_is_self_context_reply_routing_and_member_cancel_e2e`（验证报告 `02`、`05` & `11`）**：
   - 创建“2 人类 + 2 Bot”房间（带 `client_nonce` 验证重复提交幂等）；
   - 第 1 轮 `@bot_a` 发言后，第 2 轮不写 `@` 但携带 `reply_to_seq` 指向 `@bot_a` 或点名 `@bot_b`，断言回复路由生效且 `@bot_b` 收到的 `<room_shared_context>` 中准确包含第 1 轮增量消息及 `is_self` 布尔标记；
   - 验证单成员回合取消接口 `/group-turns/{agent_id}/cancel` 与保护最后 1 位 Bot 不可移除规则。
5. **`routine_completion_sync_cooldown_and_slack_teams_channel_state_e2e`（验证报告 `08`、`09` & `10`）**：
   - 触发 Team Bot 例程运行，验证运行结束后 `RoutineRecord.last_status` 自动从 `"running"` 更新为 `"completed"`，且 3 秒内重复点击 `/run` 命中防重入冷却保护；
   - 验证 Team Bot 连接 Slack Workspace 进入 `"pending_admin_approval"`、`SystemAdmin` 批准后变为 `"connected"`，并通过 `/api/channels/slack/{agent_id}/events` 成功将外部私信路由至映射员工的隔离会话。
6. **全仓回归命令**：
   ```bash
   cargo test --workspace
   cd apps/desktop && npm test && npm run build
   ```

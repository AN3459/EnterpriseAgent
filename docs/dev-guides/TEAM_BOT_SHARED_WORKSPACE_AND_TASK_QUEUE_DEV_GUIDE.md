# Team Bot 共通代码工作区、跨员工任务判重、FIFO 串行队列与全员透明任务看板增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **文档位置约定**：遵守 [AGENTS.md](../../AGENTS.md) 与 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)，本指南存放于 `docs/dev-guides/`。
> **业务定位**：将 `Team Bot` 真正塑造成企业内**“拥有唯一固定工位（共通代码目录）、按序专注办事、自动拒绝重复派单、工作队列全员透明”**的数字员工。

---

## 一、现状核查与差距复盘（为什么当前实现未满足预期）

经过对现有会话分配、工作区挂载、并发账本与工作快照接口的逐行核查，当前实现与目标预期存在 **4 处结构性差距**：

1. **工作区按“员工 + 会话”碎片化隔离，未共享同一代码目录**：
   - 桌面端发起 Team Bot 对话时默认传 `cwd: ""`（`apps/desktop/src/renderer/app-runtime/index.ts:1213-1220`）；
   - 后端 `create_session_for_agent_with_prefix`（`crates/ea-gateway/src/lib.rs:337-361`）仅对 `AgentKind::Group` 分配了持久目录，而把 `AgentKind::TeamBot` 与个人助手混为一谈，分配到 **`<data_dir>/workspaces/<caller_id>/<session_id>`**；
   - 此外，预置 OSS 修复数字员工 `@sec-fixer` 默认开启了 `isolate_worktree: true`（`crates/ea-gateway/src/agents.rs:952`）。结果不同员工（甚至同一员工的不同会话）与同一个 Team Bot 对话时各自落在独立空目录或独立临时 Worktree 中，导致重复拉取仓库、无法复用已有代码沉淀。
2. **多员工同时派单时直接并发抢跑，缺少按 Team Bot 维度的 FIFO 串行任务队列**：
   - 每个员工与 Team Bot 的私聊对应独立的 `SessionHandle` Actor（`crates/ea-core/src/session.rs:346`），各自独立消费 `sq_rx`；
   - Alice 与 Bob 同时向同一个 Team Bot 发送不同任务时，两个会话会同时并行调用 LLM 与 Shell 工具，既无队列先后顺序，也会在共享仓库做 `git checkout` / 构建时互相踩踏（现有的 `RepoTaskLedger::raw_dir_mutex` 仅在单次 `write_file` 落盘瞬间加几毫秒锁，不具备任务级排队能力）。
3. **缺少跨员工“同一任务”拦截与直接回复机制**：
   - 现有 `RepoTaskLedger::compute_prompt_or_file_overlap`（`crates/ea-core/src/repo_ledger.rs:341-387`）仅在并发执行时向 `<system-reminder>` 注入一句软提示，**不会拦截重复任务**，仍会完整跑完第二遍重复的 LLM 与工具调用，也不会直接回复“已在处理来自 xxx 的相同任务”。
4. **员工看不到 Team Bot 正在处理的他人任务与等待队列**：
   - `GET /api/agents/{id}/work`（`crates/ea-gateway/src/task_routes.rs:360-388`）对 `tasks`、`subagents`、`async_tasks` 全部按 `caller.id` 做了私有过滤，导致员工 B 打开 Team Bot 时，既看不到该 Bot 正在执行员工 A 的哪项任务，也看不到队列里还有多少待办任务。

---

## 二、目标架构与交互效果

```mermaid
flowchart TD
    A["员工 Alice 会话 (sess_alice)"] -->|提交任务 T1| Q["TeamBotWorkCoordinator (按 agent_id 单例)"]
    B["员工 Bob 会话 (sess_bob)"] -->|提交任务 T2| Q
    C["员工 Carol 会话 (sess_carol)"] -->|提交与 T1 相同的任务 T3| Q

    Q -->|"1. 判重检测 (active + queue)"| D{"是否同一任务?"}
    D -->|"是 (如 T3 ≈ T1)"| R["不入队执行，直接在 Carol 会话内即时回复：<br/>已在处理来自 Alice Chen (E1001) 的相同任务"]
    D -->|"否 (新任务)"| E{"Bot 当前是否空闲?"}
    E -->|"空闲 (T1)"| W["立即进入 Active 执行<br/>读写共通工作区 workspaces/team_bots/<agent_id>"]
    E -->|"繁忙 (T2)"| F["进入 FIFO 等待队列 (#1)<br/>会话气泡显示排队位次，前序完成后自动出队执行"]
    W -->|"实时广播 AgentStateChanged(work, queue)"| V["所有可见员工实时看到：<br/>1. 正在处理的任务 (发起人/摘要/当前步骤/耗时)<br/>2. 队列中所有等待任务 (#1, #2...)"]
    F -->|"实时广播"| V
```

1. **会话独立、代码工作区共通**：
   - Alice、Bob、Carol 与某 Team Bot 的聊天记录与会话（`SessionMeta`）仍然彼此独立隔离（互不窥探完整私聊上下文）；
   - 但该 Team Bot 名下的所有会话默认指向**同一个持久化共通代码工作区**：
     - 若管理员为该 Team Bot 配置了自定义服务端路径 `default_workspace_cwd`（如 `/Users/macmini/repos/oss-workspace`），统一使用该目录；
     - 若未配置，自动统一挂载到守护进程托管的 **`<data_dir>/workspaces/team_bots/<sanitized_agent_id>`**（永不按 `<caller_id>/<session_id>` 拆分！）；
     - 新建与预置 Team Bot（含 `@sec-fixer`）的 `isolate_worktree` 默认统一设为 `false`（仅当请求显式传 `use_worktree: true` 或管理员特意开启 Worktree 隔离开关时才切分独立 Worktree）。
2. **跨员工“同一任务”智能拦截与即时礼貌回复**：
   - 当员工提交新任务时，协调器先与该 Team Bot **正在执行的任务**以及**队列中所有等待任务**逐一比对；
   - 若判定为同一任务（来自其他员工，或本人重复点击提交）：
     - **不入队、不重复跑工具与仓库操作**；
     - 保留该员工发送的用户消息气泡，并由 Team Bot 立即在该员工会话中回复：
       > `已在处理来自 **Alice Chen (E1001)** 的相同任务：「修复 fast-xml-parser 的 CVE 安全漏洞」（当前状态：正在执行中 / 位于队列第 1 位），无需重复提交。你可以在右侧「当前任务与队列」实时查看进度。`
     - 同时将该员工自动加入原任务的 `watchers` 关注列表，原任务完成时通过通知中心提醒该员工“你关注的相同任务已处理完成”。
3. **非重复任务严格按 FIFO 队列依次串行执行**：
   - 若 Team Bot 当前空闲，任务立即开始执行；
   - 若 Team Bot 正在处理其他任务，新任务进入 FIFO 队列，员工聊天窗口立即展示排队状态（如 `排队中 · 第 2 位，前方还有 2 项任务`），支持发起人或 Bot 管理员一键**「取消排队」**；
   - 当前任务执行完毕（无论成功、失败或中止）后，自动唤醒队列头部下一个任务在共通工作区中接续执行，无需人工干预。
4. **全员透明的「当前任务 + 等待队列」实时视图**：
   - 所有对该 Team Bot 有可见权限（`is_visible_to_principal`）的员工，均可在**聊天顶部状态横幅**与**右侧详情栏置顶卡片**实时看到：
     - **正在处理的任务**：发起员工姓名与工号、脱敏任务摘要、当前实时动作（如 `思考中` / `执行工具: run_shell` / `等待审批`）、已运行时长；
     - **等待队列列表**：按 `#1`、`#2`、`#3` 顺序列出所有排队任务的发起人、任务摘要与等待时长；
     - **共通工作区路径标识**：展示当前 Team Bot 共享代码目录位置。

---

## 三、具体代码修改清单

### 3.1 协议层扩展（`crates/ea-protocol/src/lib.rs` & `apps/desktop/src/shared/ea-types.ts`）

1. **`AgentProfile` 新增可选固定工作区字段**：
   ```rust
   /// Team Bot 绑定的共通服务端工作区目录；为空时自动使用 `<data_dir>/workspaces/team_bots/<agent_id>`。
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub default_workspace_cwd: Option<String>,
   ```
2. **新增 Team Bot 任务队列快照协议结构**：
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(rename_all = "snake_case")]
   pub enum TeamBotQueueStatus {
       Running,
       WaitingApproval,
       Queued,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct TeamBotQueueItemView {
       pub queue_id: String,
       pub agent_id: String,
       pub session_id: String,
       pub caller_id: String,
       pub caller_display_name: String,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub caller_employee_id: Option<String>,
       /// 经单行裁剪（≤ 140 字符）与凭据脱敏后的任务标题/摘要，跨员工安全可见。
       pub prompt_summary: String,
       pub status: TeamBotQueueStatus,
       /// `0` 表示正在执行；`1..=N` 表示在等待队列中的 1-based 顺位。
       pub position: usize,
       /// 实时阶段描述，如 `"thinking"`、`"tool:run_shell"`、`"waiting_approval"`。
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub current_step: Option<String>,
       pub enqueued_at_ms: i64,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub started_at_ms: Option<i64>,
       /// 当前查看者是否允许取消该排队项（本人或该 Bot 管理员/系统管理员为 `true`）。
       pub can_cancel: bool,
   }

   #[derive(Debug, Clone, Default, Serialize, Deserialize)]
   pub struct TeamBotQueueSnapshot {
       pub shared_workspace_cwd: String,
       pub active: Option<TeamBotQueueItemView>,
       pub queued: Vec<TeamBotQueueItemView>,
   }
   ```
3. **嵌入 `AgentWorkSnapshot` 与会话流事件**：
   - 在 `AgentWorkSnapshot` 中新增 `#[serde(default)] pub queue: Option<TeamBotQueueSnapshot>`；
   - 在 `EventMsg` 中新增会话级排队状态事件（供发起人聊天页实时感知排队进度）：
     ```rust
     TurnQueued {
         queue_id: String,
         position: usize,
         active_caller_name: String,
         active_prompt_summary: String,
     },
     TurnDequeued {
         queue_id: String,
         reason: String, // "started" | "cancelled"
     },
     ```
   - 同步在 `apps/desktop/src/shared/ea-types.ts` 更新上述 TypeScript 类型定义。

---

### 3.2 共通代码工作区挂载改造（`crates/ea-gateway/src/lib.rs` & `agents.rs` & `routes_ext.rs`）

1. **新增统一工作区解析函数 `GatewayState::resolve_team_bot_shared_workspace(&self, agent: &AgentProfile) -> anyhow::Result<(PathBuf, bool)>`**：
   - 若 `agent.default_workspace_cwd` 非空：校验目录存在且不越界覆盖守护进程敏感数据库文件（`*.db`、`sessions/`、`mcp_credentials.json`），返回 `(canonical_dir, false)`；
   - 若 `agent.default_workspace_cwd` 为空：构造并创建 `<data_dir>/workspaces/team_bots/<sanitize_workspace_component(&agent.id)>`，返回 `(canonical_dir, true)`。
2. **修改 `create_session_for_agent_with_prefix`（`crates/ea-gateway/src/lib.rs:314-378`）**：
   - 当 `agent_profile` 为 `Some(agent)` 且 `agent.kind == AgentKind::TeamBot` 时：
     - 若请求未显式传入外部 `cwd`（或传入的 `cwd` 与 `agent.default_workspace_cwd` 一致），统一调用 `self.resolve_team_bot_shared_workspace(agent)?`，使所有员工与该 Team Bot 的会话共享同一个 `base_cwd`！
     - 修正第 327–334 行的 `data_dir` 重叠保护白名单：除 `workspaces/<caller>` 外，允许 `<data_dir>/workspaces/team_bots/<agent_id>` 与 `<data_dir>/workspaces/rooms/<group_id>`（例如任务线程子会话继承父会话 `cwd` 或定时任务复用 Team Bot `cwd` 时不会误触发 `"Workspace overlaps daemon-private storage"` 报错）！
3. **调整默认 `isolate_worktree` 策略**：
   - 将 `crates/ea-gateway/src/agents.rs:952` 中预置 `@sec-fixer` 的 `isolate_worktree` 默认值由 `true` 改为 **`false`**（并对老库中未手动定制过的默认托管场景确保 `managed_sandbox` 下不切分 Worktree）；
   - 注意兼容保留显式 Worktree 隔离测试：将 `crates/ea-gateway/src/lib.rs:2340,2350`（`team_bot_isolated_worktree_concurrency_and_oss_vuln_patching_e2e`）专门测试隔离 Worktree 的请求加上 `"use_worktree": true`，使其继续验证可选的高级隔离模式，同时为默认的“共通工作区 + 队列”模式新增完整集成测试。
4. **支持管理员在 Team Bot「运行策略」页查看与绑定共通工作区**：
   - 在 `CreateAgentRequest` / `UpdateAgentRequest`（`routes_ext.rs`）中支持读写 `default_workspace_cwd: Option<String>`；
   - 在 `apps/desktop/src/renderer/views/tabs/overview-tab.tsx`（Team Bot 运行策略页）增加「共通代码工作区」选择器（默认选项为“守护进程托管共享工作区 `workspaces/team_bots/<id>`”，也可下拉选择 `listServerWorkspaces()` 中的服务端固定目录）。

---

### 3.3 跨员工任务判重与 FIFO 队列调度器（新增 `crates/ea-gateway/src/team_bot_queue.rs`）

在 `GatewayState` 中挂载 `pub team_bot_queues: Arc<TeamBotWorkCoordinator>`，拦截所有目标为 `AgentKind::TeamBot`（且非独立隔离 Worktree 会话，即共享工作区会话）的 `Op::UserTurn`：

#### 3.3.1 双阶段混合“同一任务”判重算法（兼顾离线确定性与真实 LLM 语义理解）

定义 `detect_duplicate_task(state: &GatewayState, incoming_prompt: &str, candidates: &[QueueCandidate]) -> Option<(QueueCandidate, String)>`：

1. **第一阶段：零延迟确定性锚点与相似度匹配（0ms，Mock 与真实环境均生效）**：
   - **文本归一化**：去除首尾空白、统一小写、剔除常见礼貌前缀（如 `你好`、`请帮我`、`帮忙`、`please`、`can you`、`@handle`）与标点后若完全相等 -> **直接判定为同一任务**；
   - **关键技术锚点提取**：提取提示词中的：
     - CVE 编号（`cve-\d{4}-\d+`）
     - Git 仓库标识 / URL（`https?://[^\s]+` 或 `[\w.-]+/[\w.-]+`）
     - Issue / PR 编号（`#\d+`、`pr\s*\d+`）
     - 明确的包名/文件名标识符（如 `fast-xml-parser`、`lodash`、`cargo.toml`、`package.json` 等，复用并增强 `repo_ledger::tokenize_for_overlap` 的 ASCII 标识符 + 中文二元组分词）；
   - **冲突锚点快速排除**：若新任务与候选任务各自包含明确的 CVE 编号、PR/Issue 编号或不同仓库名且彼此不一致（例如 `CVE-2024-1111` vs `CVE-2024-2222`，或 `repo-a` vs `repo-b`），**直接判定为不同任务**（绝不误杀！）；
   - **高置信度命中**：
     - 共享相同 CVE 编号或相同 `仓库 + PR/Issue 编号`；
     - 或分词集合 Jaccard 相似度 `>= 0.50`（或共享 `>= 2` 个高区分度技术实体标识符且 Jaccard `>= 0.32`） -> **判定为同一任务**。
2. **第二阶段：模糊区间轻量级 LLM 语义判重（仅当 `provider.kind != ProviderKind::Mock` 且处于模糊相似区间时触发）**：
   - 当第一阶段未直接命中也未因冲突锚点排除，但存在一定词汇重叠（例如 `0.15 <= Jaccard < 0.50`，如 `"帮我升级 fast-xml-parser 解决安全告警"` vs `"修复仓库里 xml 解析库的漏洞"`）时：
   - 以 `timeout = 4s`、`temperature = 0.0`、`max_output_tokens = 80` 调用当前配置的 `state.llm` 进行一次极轻量 JSON 判定：
     ```text
     判断“新提交任务”与列表中的“已有在途任务”是否在请求同一个 Team Bot 执行完全相同的实质性任务（例如修复同一仓库的同一问题、产出同一份相同范围的报告）。若只是操作同一仓库但目标不同，必须返回 false。
     只输出 JSON：{"matched_queue_id": "<id 或 null>", "same_task": true|false}
     ```
   - 若超时或解析失败，自动回退采用第一阶段结果，绝不阻塞提交链路。

#### 3.3.2 命中“同一任务”时的即时回复与完成订阅

当 `detect_duplicate_task` 命中在途任务 `matched`（无论是 `Running`、`WaitingApproval` 还是 `Queued`）时：
1. 在提交者自己的会话 `handle` 中正常写入用户发言并立即闭合本轮回复（不进执行队列、不触发底层工具）：
   - 先调用 `handle.deliver_duplicate_task_reply(...)`（或在 `SessionHandle` 新增 `Op::DeliverSystemTurnReply { user_prompt, attachments, author, reply_markdown, speaker }`）：
     1. 发射 `EventMsg::TurnStarted { user_prompt, author, attachments, .. }`（保证用户刚发出的气泡和附件在自己聊天记录里正常落盘显示）；
     2. 发射 `EventMsg::TextDelta` + 写入 `history` + `EventMsg::TurnCompleted`，回复内容清晰包含**原任务发起人**与**当前所处状态/位次**：
        - 若原任务正在执行：`已在处理来自 **{owner_name}** 的相同任务：「{matched.prompt_summary}」（当前状态：正在执行中），无需重复提交。你可以在右侧「当前任务与队列」实时查看进度，处理完成后也会通知你。`
        - 若原任务在队列等待：`队列中已有来自 **{owner_name}** 的相同任务：「{matched.prompt_summary}」（当前位于队列第 {matched.position} 位），无需重复提交。`
2. 将当前员工 `caller.id` 加入 `matched.watcher_user_ids`（若非发起人本人）；当 `matched` 任务最终执行完成时，向 `watcher_user_ids` 发送一条通知中心提醒，点击可直接查看结果摘要或与 Team Bot 继续追问。

#### 3.3.3 非重复任务的 FIFO 串行调度与生命周期推进

当判定为**新任务**时：
1. 生成 `queue_id = format!("tbq_{}", &Uuid::new_v4().to_string()[..10])`，对 `prompt` 做单行裁剪与凭据脱敏（若含 `contains_credential_pattern` 则将敏感 token 掩码为 `[REDACTED]`）生成全员安全可见的 `prompt_summary`。
2. **若该 Team Bot 当前无 `active` 任务**：
   - 将该任务设为 `active`（`status = Running`，`position = 0`，`started_at_ms = Some(now)`）；
   - 广播 `state.notify_agent_state_changed(&agent.id, &["work", "queue"])`；
   - 立即将 `Submission` 送入目标 `handle.submit(sub)`，并启动后台监听协程订阅 `handle.subscribe()`：
     - 监听到 `EventMsg::ToolCallBegin { tool_name, .. }` -> 更新 `active.current_step = Some(format!("tool:{tool_name}"))` 并广播 `["work", "queue"]`；
     - 监听到 `EventMsg::ApprovalRequired { .. }` -> 更新 `active.status = WaitingApproval`、`current_step = Some("waiting_approval")` 并广播；
     - 监听到 `EventMsg::ApprovalResolved { .. }` -> 恢复 `active.status = Running` 并广播；
     - 监听到 `EventMsg::TurnCompleted { .. }`（或会话通道关闭 / 超时保护） -> 清理当前 `active`，通知 `watcher_user_ids`，然后**自动从该 Bot 的 `VecDeque` 弹出队首任务**，发射 `EventMsg::TurnDequeued { reason: "started" }` 并启动下一轮执行，同时向剩余排队会话重新发射最新 `EventMsg::TurnQueued { position, .. }` 及全局 `["work", "queue"]` 广播！
3. **若该 Team Bot 当前已有 `active` 任务**：
   - 将任务推入该 Team Bot 的 `VecDeque` 队尾，计算 `position = queue.len()`；
   - 在提交者自己的会话 `handle` 上预先发射排队通知事件 `EventMsg::TurnQueued { queue_id, position, active_caller_name, active_prompt_summary }`（注意：**此时不把 `Op::UserTurn` 送入 `SessionHandle`**，但把用户已提交的文本和队列卡片立即回显在发起人界面上，或由前端根据 `TurnQueued` + 乐观消息展示“排队等待执行中”）；
   - 广播 `state.notify_agent_state_changed(&agent.id, &["work", "queue"])`。
4. **支持取消排队任务**：
   - 新增 `DELETE /api/agents/{id}/queue/{queue_id}`：允许该排队任务的发起人 `caller_id`、该 Team Bot 管理员或系统管理员在任务尚未开始执行前将其从队列移除，向对应会话发射 `EventMsg::TurnDequeued { queue_id, reason: "cancelled" }` 并重算后续任务顺位、全局广播 `["work", "queue"]`。
5. **定时任务与群聊 `@team_bot` 统一纳入同一队列**：
   - 当 Team Bot 的定时任务（`execute_routine`）或群聊中 `@team_bot`（`group_room.rs`）触发该 Team Bot 执行时，同样向 `TeamBotWorkCoordinator` 登记 `active` / 排队槽位，确保全公司员工在私聊界面也能如实看到“该 Bot 正在处理定时巡检 / 群聊协作任务”。

---

### 3.4 后端工作快照接口开放全员队列可见性（`crates/ea-gateway/src/task_routes.rs`）

修改 `GET /api/agents/{id}/work`（`task_routes.rs:343-410`）：
1. 只要当前登录员工对该 Team Bot 具备可见权限（`agent.is_visible_to_principal(&caller)`），无论该员工是否是管理员，返回的 `AgentWorkSnapshot.queue` **必须完整包含**：
   - `shared_workspace_cwd`：该 Team Bot 的共通工作区路径；
   - `active`：当前正在执行的任务（无论发起人是 Alice、Bob 还是定时任务）；
   - `queued`：队列中**所有**等待执行的任务列表（按 `position: 1..=N` 排序，并根据 `item.caller_id == caller.id || can_manage_agent` 计算每项的 `can_cancel`）。
2. 同时新增轻量只读端点 `GET /api/agents/{id}/queue` 与取消端点 `DELETE /api/agents/{id}/queue/{queue_id}`，并在桌面端 RPC（`desktop-contracts/bots.ts` & `ipc-handlers/bots.ts`）暴露 `cancelAgentQueuedTask({ agentId, queueId })`。

---

### 3.5 桌面客户端交互与防插话保护改造

#### 3.5.1 修正 `AppRuntime` 发送与实时刷新逻辑（`apps/desktop/src/renderer/app-runtime/index.ts`）

1. **实时同步 `queue` / `work` 状态**：
   - 在 `handleAgentStateChanged(agentId, scopes)` 中识别 `'work'` 与 `'queue'` scope，立即递增 `stateRevisions.byAgent[agentId]`（及新增 `stateRevisions.work`），驱动聊天页顶部队列条与右侧详情栏**毫秒级实时刷新**（不再依赖 10 秒轮询）。
2. **禁止在排队等待期误触发 `steerAgentRun` 插话（`app-runtime/index.ts:1255-1264`）**：
   - 当前 1v1 聊天在 `turnActive === true` 时会走 `shouldSendAsSteer` 发送 `Op::Steer`；
   - 对于 `agent.kind === 'team_bot'`：
     - 当本会话处于 `queued` 排队等待态，或者该用户想追加发送另一项新任务时，若误走 `Op::Steer` 会绕过判重与队列；
     - 因此当目标为 `team_bot` 且本会话当前并非正在执行中的 `active` 任务（或处于 `queued` 态）时，`shouldSendAsSteer` 必须返回 `false`，统一走正式 `sendPrompt` 进入 `TeamBotWorkCoordinator` 判重与入队！

#### 3.5.2 聊天区顶部「当前任务与排队看板」横幅（`apps/desktop/src/renderer/views/transcript-stage.tsx`）

当当前选中会话对应 `activeAgent?.kind === 'team_bot'`，且 `agentWork?.queue` 存在 `active` 或 `queued.length > 0` 时，在消息列表顶部渲染紧凑清晰的 **`TeamBotLiveQueueBanner`**（`data-testid="team-bot-queue-banner"`）：
1. **主行（正在执行）**：
   - 显示状态呼吸圆点 + `正在处理：{active.caller_display_name} ({active.caller_employee_id}) —「{active.prompt_summary}」` + 当前动作胶囊（如 `思考中` / `运行工具: git` / `等待审批`）；
2. **队列折叠/展开区（`queued.length > 0` 时显示）**：
   - 显示 `等待队列 ({queued.length})` 徽章，列出 `#1 {caller_display_name} —「{prompt_summary}」`、`#2 ...`；
   - 若当前登录员工自己的任务在队列中，高亮标注 `你的任务位于队列第 {pos} 位`，并在右侧提供 **`[取消排队]`** 按钮（调用 `cancelAgentQueuedTask`）。

#### 3.5.3 右侧详情栏置顶「当前任务与队列」及「共通工作区」卡片（`apps/desktop/src/renderer/views/bot-details-pane.tsx`）

在 `isTeamBot` 分支（`bot-details-pane.tsx:858-885`），紧跟 `<BotBrainDocsCards />` 下方置顶展示：
1. **「当前任务与队列」卡片组（`data-testid="details-team-bot-queue"`）**：
   - **共通代码工作区行**：展示文件夹图标与 `queue.shared_workspace_cwd` 末级目录名（悬停显示完整路径），副标题说明“所有员工会话共享此代码工作区，无需重复拉取仓库”；
   - **当前执行任务行**：有任务时展示发起人、摘要、当前步骤与耗时；空闲时展示“当前空闲 · 新任务将立即执行”；
   - **排队列表（`#1` .. `#N`）**：逐项展示所有排队中的任务（发起人姓名工号、任务摘要、等待时间；`item.can_cancel` 为真时显示取消按钮）。
2. **三语国际化（`zh-CN` / `en-US` / `ja-JP`）**：
   - 新增词条全部写入三语词典，严格校验占位符一致，且不使用任何 Emoji（遵守 `DEVELOPMENT_CONVENTIONS.md` §2）。

---

## 四、自动化验收测试清单

1. **后端端到端核心测试（新增 `crates/ea-gateway/tests/team_bot_shared_workspace_and_queue.rs`）**：
   - **用例 1 — 跨员工共通代码工作区验证**：
     - Alice（`E1001`）与 Bob（`E1003`）分别不传 `cwd` 创建与 `@sec-fixer` 的独立会话 `sess_alice` 与 `sess_bob`；
     - 断言 `sess_alice.session_id != sess_bob.session_id`（会话严格隔离），但 **`sess_alice.cwd == sess_bob.cwd`**，且路径位于 `<data_dir>/workspaces/team_bots/agt_team_sec_fixer`；
     - Alice 让 Bot 在工作区创建/克隆 `oss-repo/patched.txt` 后，Bob 在自己的会话中无需重新拉取即可直接读取并继续修改 `oss-repo/patched.txt`。
   - **用例 2 — 多员工不同任务 FIFO 串行队列与全员可见验证**：
     - 使用可控门闩 Mock `LlmClient`（阻塞 Alice 的任务 `T1: 修复 repo-alpha 的鉴权问题`）；
     - 在 `T1` 执行期间，Bob 提交不同任务 `T2: 审计 repo-beta 的依赖许可证`，Carol 提交不同任务 `T3: 生成月度安全汇总`；
     - 断言 `T1` 未释放前，`T2` 与 `T3` 的 LLM 调用次数为 `0`（严格排队不抢跑）；
     - 分别以 Alice、Bob、Carol 身份请求 `GET /api/agents/agt_team_sec_fixer/work`，断言三人**都能看到** `queue.active` 为 Alice 的 `T1`，且 `queue.queued` 依次为 `#1 Bob (T2)`、`#2 Carol (T3)`；
     - 释放 `T1` 门闩后，断言系统严格按 `T1 -> T2 -> T3` 顺序依次完成全部三个会话的回复，最终 `queue.active == None` 且 `queue.queued.is_empty()`。
   - **用例 3 — 跨员工“同一任务”自动拦截与直接回复验证**：
     - Alice 的任务 `T1: 升级 fast-xml-parser 修复 CVE-2024-41818 漏洞` 正在执行（或位于队列中）；
     - Bob 在自己的会话提交相同目标任务 `请帮我修复 fast-xml-parser 的 CVE-2024-41818 安全漏洞`；
     - 断言 Bob 的请求**不会入队触发第二次 LLM/工具执行**，而是在 Bob 会话内立即收到包含 `Alice Chen` 姓名与该任务状态的提示回复；
     - 断言 Bob 提交针对**另一个不同漏洞** `升级 lodash 修复 CVE-2021-23337` 时不会被误判为同一任务，而是正常进入 `#1` 等待队列！
   - **用例 4 — 排队任务取消验证**：
     - Bob 在 `T2` 处于 `Queued (#1)` 时调用 `DELETE /api/agents/agt_team_sec_fixer/queue/{queue_id}`，断言 `T2` 被移除、`T3` 自动前移至 `#1`，且 `T1` 完成后直接执行 `T3`。
2. **前端组件与状态测试（新增 `apps/desktop/src/renderer/__tests__/team-bot-queue-visibility.test.tsx`）**：
   - 渲染 Team Bot 聊天页与右侧 `BotDetailsPane`，注入含 `active`（Alice）+ 2 条 `queued`（Bob `#1`、Carol `#2`）的 `AgentWorkSnapshot`；
   - 断言聊天顶部 `team-bot-queue-banner` 与右侧栏 `details-team-bot-queue` 同时准确展示共通工作区路径、正在处理的 Alice 任务及 `#1`、`#2` 队列顺序；
   - 断言当前登录为 Bob 时仅 `#1` 显示「取消排队」按钮，点击后正确触发 `cancelAgentQueuedTask`；
   - 断言收到 `AgentStateChanged(['work', 'queue'])` 时界面无需等待定时器立即刷新队列快照。

---

## 五、执行验收命令

```bash
cargo test --workspace
cd apps/desktop && npm test
```

全部通过后按 [AGENTS.md](../../AGENTS.md) 约定提交变更并推送至当前工作分支对应远端。

# 对话侧与 UI 侧全状态实时双向同步（定时任务 / 记忆 / 人设 / 技能 / 审批 / 活跃会话）增量修复开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **前置衔接**：可在 `GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md` 与 `SYSTEM_ADMIN_CONSOLE_AND_RBAC_DEV_GUIDE.md` 基础上直接增量落地。
> **架构铁律**：严守 **Block 0 字节级静态不变性**（`STATIC_SYSTEM_PROMPT` 与 `static_tool_definitions` 对所有 Agent 完全一致，确保 `block_zero_tool_definitions_are_byte_identical_across_agents_and_filters` 通过）；已打开会话感知 UI 手动修改时，统一走尾部 `<system-reminder>` 动态增量注入，绝不篡改已缓存的历史消息前缀。

---

## 一、全链路排查结论：根因全景与同类隐患清单

经对 `ea-core`、`ea-scheduler`、`ea-gateway` 与 `apps/desktop` 进行端到端源码审计，共定位出 **8 处“对话修改 <-> UI 手动修改”未实时同步的根因与同类问题**：

| 编号 | 问题域 | 根因定位（精确到文件与行号） | 用户可感知故障表现 |
| :--- | :--- | :--- | :--- |
| **#1** | **对话创建/管理定时任务 -> UI 未同步（本次主问题）** | • `crates/ea-core/src/tools.rs` (`"schedule_routine"`) 写入 SQLite 后未触发任何 `AgentStateChanged` 广播；<br>• `apps/desktop/src/renderer/app-runtime/index.ts` 中 `state.routines` 仅在登录启动和切换会话时拉取，对话轮次结束（`turn_completed`）与打开 `AutomationsTab` 时均未刷新；<br>• `handleAgentStateChanged` 仅白名单放行了 `memoryFacts/teamSummary/soulProfile`，丢弃了 `routines` 等所有其他家族。 | 通过对话让 Agent 创建定时提醒/报告后，右侧栏“定时任务 (0)”和弹窗列表中均不显示，必须重启应用才出现。 |
| **#2** | **对话缺乏取消/暂停定时任务与删除错误记忆能力** | • `static_tool_definitions()` 仅有 `schedule_routine` / `list_routines` 和 `memory_save` / `memory_search`，缺少 `manage_routine`（暂停/恢复/删除）和 `memory_delete`；<br>• 且 `list_routines` 工具直接调 `sched.list()` 未按当前 `agent_id` / `caller_id` 过滤。 | 用户在 UI 手动建了定时任务或记忆后，无法在对话中让 Agent 暂停/删除它，反之亦然。 |
| **#3** | **对话修改 Memory -> 右侧计数、`MemoriesTab` 与 `MEMORY.md` 同步断链** | • `app-runtime/index.ts` 的 `runMemoryRefreshPass` 拉回最新 `memories` 和 `summary` 后，只写入了私有缓存 `this.memorySlotCache`，**漏掉了 `this.appStore.update({ memories })`**！<br>• 压缩前 `flush_memories_before_compaction` 与 `PersonalOwner` 的 `memory_save` 未统一走网关全局 `state_change_notifier`。 | 对话中新增/更新记忆后，右侧详情栏记忆条数、`MemoriesTab` 列表及 `TeamContextSummary` 不实时刷新。 |
| **#4** | **UI 手动修改 Memory / SOUL / Skills -> 已打开的活跃对话会话不生效** | • `crates/ea-core/src/session.rs` 在会话首次加载时将 `bootstrap`（含 `<agent_identity>`、`<active_memory>`、`<available_skills>`）固化在局部变量中；<br>• 当用户在右侧 `MEMORY.md`、`SOUL.md`、`MemoriesTab`、`OverviewTab` 或 `SkillsTab` 手动增删改后，内存里已驻留的 `SessionHandle` 仍沿用旧快照。 | 手动在 UI 新增/删除一条记忆或修改人设后，回到当前聊天框继续提问，Agent 仍然按旧记忆/旧人设回答，直到重启守护进程或删会话重建。 |
| **#5** | **对话保存技能 (`save_skill`) -> UI 技能列表未同步** | • `tools.rs` 的 `"save_skill"` 写盘后未广播 `"skills"` 事件；<br>• `POST /api/skills` 与 `DELETE /api/skills/{name}` 也未广播全局状态变更。 | 对话中沉淀生成新技能后，右侧面板与 `SkillsTab` 看不到新技能，需重启才出现。 |
| **#6** | **`BotDetailsPane` 与 `AutomationsTab` 过滤口径及权限不一致** | • `bot-details-pane.tsx` 用 `!r.agent_id \|\| r.agent_id === boro.id`，而 `automations-tab.tsx` 严格要求 `r.agent_id === agent.id`；<br>• 群聊 Boro 调用 `schedule_routine` 时 `env.agent_id` 若为 worker 作用域 ID 会导致群详情查不到；<br>• Team Bot 右侧详情栏缺少“定时任务”卡片入口；`AutomationsTab` 的 `canManage` 漏判了 `SystemAdmin` / `TeamBotAdmin`。 | 右侧显示条数与点开弹窗后的列表条数可能不一致；Team Bot 右侧无法直观看到新增的定时任务。 |
| **#7** | **HTTP 手动写接口缺少跨窗口/跨组件全局广播** | • `routes_ext.rs` / `memory_routes.rs` / `review_routes.rs` / `task_routes.rs` 中对 Routines、Memories（非 Agent 域及 Delete）、Skills、Secrets、Agent 配置、MCP/Hooks、Tasks 的增删改接口未统一调用 `notify_agent_state_changed`。 | 在一个面板（如 `MemoriesTab`）手动改了记忆，右侧并排展示的 `MEMORY.md` 卡片预览不刷新；或多客户端/管理端修改后另一端不同步。 |
| **#8** | **定时任务后台触发运行后，状态与执行历史未实时同步** | • `deliver_routine_notification`（`crates/ea-gateway/src/lib.rs`）在后台跑完定时任务、更新 `last_status` / `next_run_ms`（一次性 `Once` 任务自动置为 `enabled = false`）并写入主动消息后，未广播 `["routines", "sessions"]`。 | 一次性提醒跑完后，`AutomationsTab` 里仍显示“启用中”，侧边栏最近执行记录也不刷新。 |

---

## 二、Phase 1：建立统一的后端全家族状态变更总线（`ea-core` + `ea-scheduler` + `ea-gateway`）

### 2.1 定义标准状态变更家族常量与通用回调 `StateChangeNotifierFn`

在 `crates/ea-core/src/tools.rs`（或 `ea-protocol`）中定义统一的状态家族命名规范与通知闭包类型，替代原先仅能传单个 `agent_id` 的窄接口 `memory_change_notifier`（可保留兼容包装）：

```rust
/// Canonical invalidation family names shared between Rust Gateway and Desktop AppRuntime:
/// - `"routines"`     : Scheduled cron/interval/once/webhook automations
/// - `"memoryFacts"`  : MemoryStore records (agent / user / workspace / global)
/// - `"teamSummary"`  : Versioned TeamContextSummary prose
/// - `"memoryDoc"`    : Rendered MEMORY.md card & modal
/// - `"soulProfile"`  : AgentProfile identity/instructions/config/permissions
/// - `"soulDoc"`      : Rendered SOUL.md card & modal
/// - `"skills"`       : SkillRegistry catalog & bound skill_names
/// - `"secrets"`      : Redacted BotSecretView list
/// - `"reviews"`      : TeamReviewStore pending/resolved items
/// - `"tasks"`        : AgentTaskStore threads & background work
/// - `"artifacts"`    : Workspace generated artifacts, checkpoints & worktree diff
/// - `"sessions"`     : Session list & routine execution sessions
/// - `"integrations"` : Global MCP servers, Lifecycle Hooks & DaemonConfig
pub type StateChangeNotifierFn = Arc<dyn Fn(&str, &[&str]) + Send + Sync>;
```

在 `SessionRuntimeConfig`（`crates/ea-core/src/session.rs`）与 `ToolExecEnv`（`crates/ea-core/src/tools.rs`）中注入：
```rust
pub state_change_notifier: Option<StateChangeNotifierFn>,
```
在 `GatewayState` 创建/加载任何会话（1v1 会话、`ensure_session_loaded`、群聊 `ensure_group_worker_session`、定时任务会话）时，统一注入闭包：
```rust
let weak = self.self_weak.clone();
let state_change_notifier: StateChangeNotifierFn = Arc::new(move |agent_id, families| {
    if let Some(st) = weak.upgrade() {
        st.notify_agent_state_changed(agent_id, families);
    }
});
```

### 2.2 补齐双向对话工具（`manage_routine` 与 `memory_delete`）并打通全部工具广播

修改文件：`crates/ea-core/src/context.rs`、`crates/ea-core/src/tools.rs`、`crates/ea-scheduler/src/lib.rs`

1. **在 `crates/ea-scheduler/src/lib.rs` 中确保每次变更唤醒调度循环**：
   - 检查 `set_enabled`、`delete` 与更新方法，在修改 SQLite 后统一调用 `self.wake.notify_one()`，保证无论是对话还是 UI 暂停/恢复/删除定时任务，后台调度器毫秒级响应。

2. **在 `crates/ea-core/src/context.rs` 的 `static_tool_definitions()` 中静态注册两个管理配对工具**（所有会话一致，严格保持 Block 0 字节级静态不变性）：
   - **`manage_routine`**：
     - 参数：`action: "pause" | "enable" | "delete"`，`routine_id: string`（支持按 ID 或精确名称匹配当前 Agent/用户名下的定时任务）。
     - 归属添加到 `is_mutating_tool` 中，受 Plan 模式只读锁与 RBAC 保护（普通协作者仅能操作 `created_by == caller_id` 的任务；管理员可操作该 Bot 下的任务）。
   - **`memory_delete`**：
     - 参数：`key_or_id: string`（支持传入 `mem_xxx` ID 或记忆 `key`）。
     - 归属添加到 `is_mutating_tool` 中，严格遵守 `MemoryWritePolicy`（`LockedReadOnly` 下直接拒绝删除 Team Bot 记忆；`PersonalOwner` 仅可删本人/本助手记忆；`TeamBotAdminCoaching` 可删该 Team Bot 记忆；`GroupBoro` 可删本群 `group_boro:<group_id>` 记忆）。

3. **修复 `list_routines` 与 `schedule_routine` 的 Agent 归属和实时广播（`crates/ea-core/src/tools.rs`）**：
   - 计算当前会话对应的权威 `effective_routine_agent_id`：
     - 若 `env.memory_write_policy` 为 `MemoryWritePolicy::GroupBoro { group_id, .. }` -> `Some(group_id.clone())`（绑定到群聊房间 ID，而非内部 worker ID）；
     - 否则 -> `env.agent_id.clone()`。
   - **`schedule_routine`**：
     - 使用 `effective_routine_agent_id` 调用 `sched.create_full(...)`；
     - 创建成功后，**立即调用**：
       ```rust
       let target_id = effective_routine_agent_id.as_deref().unwrap_or("*");
       if let Some(notify) = &env.state_change_notifier {
           notify(target_id, &["routines"]);
       }
       ```
   - **`manage_routine`**：
     - 执行 `set_enabled` 或 `delete` 后，立即调用 `notify(target_id, &["routines"])`！
   - **`list_routines`**：
     - 改为仅列出当前 `effective_routine_agent_id`（以及个人助手下 `agent_id IS NULL AND created_by == caller_id`）的定时任务，绝不跨用户泄露其他员工的私人提醒！

4. **打通所有其他对话工具的实时广播（`crates/ea-core/src/tools.rs` & `session.rs`）**：
   - **`memory_save` & `memory_delete`**（含 `PersonalOwner`、`GroupBoro`、`TeamBotAdminCoaching` 所有分支）：
     - 成功后统一调用 `notify(target_agent_id_or_star, &["memoryFacts", "teamSummary", "memoryDoc"])`（若走提案队列则调用 `notify(agent_id, &["reviews"])`）。
   - **`flush_memories_before_compaction` & `capture_admin_coaching_directives`**（`crates/ea-core/src/session.rs`）：
     - 当实际写入 ≥ 1 条记忆时，立即调用 `state_change_notifier(target_id, &["memoryFacts", "teamSummary", "memoryDoc"])`。
   - **`save_skill`**：
     - 写盘成功后立即调用 `notify(env.agent_id.as_deref().unwrap_or("*"), &["skills"])`（若走提案则广播 `&["reviews"]`）。
   - **`update_bot_soul`**：
     - 确保 `GatewaySoulUpdater` 更新后广播 `state.notify_agent_state_changed(&agent_id, &["soulProfile", "soulDoc"])`，并同步更新内存中的活跃 `SessionHandle`（见 Phase 2）。
   - **`edit_file` / `apply_patch` / `run_shell`（当 `workspace_touched == true` 生成新 Checkpoint 时）**：
     - 轮次结束生成 Checkpoint 后调用 `notify(env.agent_id.as_deref().unwrap_or("*"), &["artifacts"])`。

### 2.3 补齐所有 HTTP 写接口与后台调度器的 `notify_agent_state_changed` 广播

逐一检查并在以下所有网关处理函数成功落库后追加广播：

1. **定时任务路由（`crates/ea-gateway/src/routes_ext.rs` & `lib.rs`）**：
   - `create_routine` (`POST /api/routines`) -> `state.notify_agent_state_changed(rec.agent_id.as_deref().unwrap_or("*"), &["routines"]);`
   - `patch_routine` (`PATCH /api/routines/{id}`) -> `state.notify_agent_state_changed(agent_id_or_star, &["routines"]);`
   - `delete_routine` (`DELETE /api/routines/{id}`) -> 删除前先 `scheduler.get(&id)` 拿到 `agent_id`，删除后广播 `&["routines"]`；
   - `trigger_routine` (`POST /api/routines/{id}/run`) & 后台调度执行完毕 `deliver_routine_notification` (`crates/ea-gateway/src/lib.rs`) -> 广播 `state.notify_agent_state_changed(routine.agent_id.as_deref().unwrap_or("*"), &["routines", "sessions"]);`！
2. **记忆路由（`crates/ea-gateway/src/memory_routes.rs`、`routes_ext.rs`、`soul_memory_docs.rs`）**：
   - `upsert_memory` (`POST /api/memories`) -> **无论 `scope` 是 `Agent`、`User`、`Workspace` 还是 `Global`**，一律广播 `state.notify_agent_state_changed(req.agent_id.as_deref().unwrap_or("*"), &["memoryFacts", "teamSummary", "memoryDoc"])`！
   - `delete_memory` (`DELETE /api/memories/{id}`) -> 先 `memory_store.get(&id)` 取出所属 `agent_id`（若为 `"group_boro:<gid>"` 则映射回 `<gid>`），删除并重算摘要后广播 `&["memoryFacts", "teamSummary", "memoryDoc"]`！
   - `import_memory` / `promote_memory` / `promote_batch` / `dream` / `put_memory_doc` -> 全部统一包含 `&["memoryFacts", "teamSummary", "memoryDoc", "reviews"]`。
3. **Agent / 群组 / 技能 / 密钥 / 审批 / 任务 / 全局集成路由**：
   - `create_agent` / `update_agent` / `delete_agent` / `publish_agent` / `clone_agent` / `create_group` / `update_group_members` / `put_soul_doc` -> `state.notify_agent_state_changed(&id, &["soulProfile", "soulDoc", "skills"])`；
   - `save_skill` / `delete_skill` -> `state.notify_agent_state_changed("*", &["skills"])`；
   - `put_agent_secret` / `delete_agent_secret` -> `state.notify_agent_state_changed(&id, &["secrets"])`；
   - `resolve_review` -> `state.notify_agent_state_changed(&agent_id, &["reviews", "memoryFacts", "teamSummary", "memoryDoc", "soulProfile", "soulDoc", "skills"])`；
   - `create_task` / `patch_task` -> `state.notify_agent_state_changed(&agent_id, &["tasks", "sessions"])`；
   - `upsert_mcp_server` / `delete_mcp_server` / `refresh_mcp_server` / `upsert_hook` / `delete_hook` / `put_config_handler` -> `state.notify_agent_state_changed("*", &["integrations"])`。

---

## 三、Phase 2：反向热同步——让运行中的对话会话即时感知 UI 手动修改（不破坏 KV Cache）

修改文件：`crates/ea-core/src/session.rs`、`crates/ea-core/src/context.rs`、`crates/ea-gateway/src/lib.rs`

### 3.1 `SessionHandle` 持有可热更新的 `live_agent_profile`

1. 在 `SessionHandle`（`crates/ea-core/src/session.rs`）中将 `agent_profile` 包装为 `Arc<parking_lot::RwLock<Option<AgentProfile>>>`，对外暴露：
   ```rust
   pub fn update_live_agent_profile(&self, updated: AgentProfile) {
       *self.live_agent_profile.write() = Some(updated);
   }
   ```
2. 在 `GatewayState` 新增 `sync_agent_profile_to_live_sessions(&self, updated: &AgentProfile)`：
   - 当 `update_agent`、`put_soul_doc`、`update_soul`（工具）、`publish_agent`、`update_group_members` 修改了某个 `AgentProfile` 时：
     - 遍历 `self.sessions`：对所有 `meta.agent_id == Some(updated.id)` 的活跃会话调用 `handle.update_live_agent_profile(updated.clone())`；
     - 若 `updated.kind == AgentKind::Group`（群聊人设 `SOUL.md` 或成员变更）：同步更新/淘汰该群空闲的 `gw_*` Boro worker 会话的 `live_agent_profile`！

### 3.2 尾部 `<system-reminder>` 增量感知最新记忆、人设与技能（零前缀污染）

在 `run_session_actor`（`crates/ea-core/src/session.rs`）中：
1. 会话初始化构建 `bootstrap`（Block 1）时，同时记录初始指纹：
   - `initial_soul_hash: u64`（对初始 `agent_profile` 的 `name/title/role/description/instructions/skill_names` 计算哈希）
   - `initial_memory_hash: u64`（对初始 `<active_memory>` 字符串计算哈希）
   - `initial_skills_hash: u64`（对初始 `<available_skills>` 字符串计算哈希）
2. 在每轮调用模型组装 `assemble_messages_for_call_with_peers` 前（`session.rs` 约第 912 行）：
   - 读取最新的 `current_agent_profile = live_agent_profile.read().clone()`（并同步将其最新的 `effective_mcp_inheritance()` 用于本轮 `ToolExecEnv`！）；
   - 重新计算当前生效的 `<active_memory>`、人设块与 `<available_skills>` 哈希：
     - **若人设发生变更**（用户在 UI 编辑了 `SOUL.md` 或 `OverviewTab`）：在尾部 reminder 中附加：
       ```xml
       <live_soul_updated>
       The user/administrator updated your SOUL configuration during this session. Follow these latest persona & operating instructions strictly (superseding earlier <agent_identity> instructions):
       Title: ...
       Role: ...
       Instructions:
       ...
       Preferred Skills: ...
       </live_soul_updated>
       ```
     - **若记忆发生变更**（用户在 `MemoriesTab` / `MEMORY.md` 手动新增、编辑、删除了记忆，或跨会话新增了记忆）：在尾部 reminder 中附加：
       ```xml
       <live_memory_synced>
       Active memory was updated since this session started. Use this authoritative current snapshot (entries removed from here were intentionally deleted by the user/admin):
       ...最新 active_memory 内容（若全部被删空则明确注明 "All prior memories were cleared."）...
       </live_memory_synced>
       ```
     - **若技能目录发生变更**（用户在 `SkillsTab` 新建了技能）：附加 `<live_skills_updated>...</live_skills_updated>`。
   - **关键收益**：
     - 若用户没改配置，哈希相等 -> **零额外 Token 开销**；
     - 若用户在 UI 手动改了记忆/人设/技能 -> **Block 0 和 Block 1 依然 100% 字节不变（KV Cache 前缀完全命中），而当前聊天窗口下一句话立即按最新修改生效**！

---

## 四、Phase 3：前端响应式状态中心重构与全视图即时联动（`apps/desktop`）

### 4.1 在 `AppStateSnapshot` 中引入 `stateRevisions` 版本计数器

修改文件：`apps/desktop/src/renderer/app-runtime/index.ts`

1. 在 `AppStateSnapshot` 中新增响应式修订号（供任何子弹窗、Tab、右侧卡片作为 `useEffect` 依赖订阅）：
   ```ts
   export interface StateRevisions {
     routines: number;
     memories: number;
     soul: number;
     skills: number;
     secrets: number;
     reviews: number;
     tasks: number;
     artifacts: number;
     integrations: number;
     byAgent: Record<string, number>;
   }
   ```
2. **彻底重构 `handleAgentStateChanged(agentId: string, families: string[])`**（修复原先只认 3 个 family 且不更新 `appStore` 的核心缺陷）：
   - 支持全部标准 family（`routines`, `memoryFacts`, `teamSummary`, `memoryDoc`, `soulProfile`, `soulDoc`, `skills`, `secrets`, `reviews`, `tasks`, `artifacts`, `sessions`, `integrations`），并使用 80ms 微批防抖（避免单轮连续多次工具调用产生重复请求风暴）：
   - **当包含 `'routines'` 时**：
     - 确定当前需要刷新的目标 `targetAgentId`（若 `agentId !== '*'` 则取 `agentId`，同时若当前 `selectedAgentId` 或当前打开的 `bot-config` 弹窗 `modal.agentId` 匹配或为个人 Boro，立即调用 `coord.getAgentAutomations(activeTargetId)` 更新 `appStore.routines`！），并自增 `stateRevisions.routines` 与 `stateRevisions.byAgent[agentId]`。
   - **当包含 `'memoryFacts' | 'teamSummary' | 'memoryDoc'` 时**：
     - 执行 `runMemoryRefreshPass`：**不仅更新 `memorySlotCache`，当 `agentId === '*' || agentId === selectedAgentId || agentId === modalBotId` 时，必须调用 `this.appStore.update((prev) => ({ ...prev, memories, stateRevisions: bump(...) }))`**！
   - **当包含 `'soulProfile' | 'soulDoc'` 时**：
     - 调用轻量 `refreshAgentsCatalog()`（拉取最新 `agents` 更新 `appStore.agents`，不打断当前正在进行的输入草稿或流式聊天！）并自增 `stateRevisions.soul` 与 `byAgent[agentId]`。
   - **当包含 `'skills'` 时**：
     - 重新拉取 `listSkillsCatalog` 更新 `appStore.skills`，若同时涉及绑定变更则同步刷新 `agents`，自增 `stateRevisions.skills`。
   - **当包含 `'secrets'` 时**：
     - 若匹配当前查看/配置的 Agent，拉取 `listGrokBotSecrets` 更新 `appStore.secrets`，自增 `stateRevisions.secrets`。
   - **当包含 `'reviews' | 'tasks' | 'artifacts'` 时**：
     - 自增对应 `stateRevisions`（驱动 `BotDetailsPane` 与 `MemoriesTab` 立即重拉 `pendingReviews`、`taskThreads`、`agentWork`、`sharedArtifacts` 与 `worktreeDiff`）。
   - **当包含 `'sessions'` 时**：
     - 静默刷新 `sessions` 列表（使后台刚跑完的 `[Routine]` 会话或新建的 Task Thread 立即出现在侧边栏，不切换用户当前选中的 `selectedSessionId`）。
   - **当包含 `'integrations'` 时**：
     - 调用 `this.refreshGlobalIntegrations()` 同步更新 MCP、Hooks 与模型配置。

3. **在 `'transcript-event'` 的 `turn_completed` 事件上增加兜底同步钩子**（`app-runtime/index.ts` 约第 477 行）：
   - 当收到当前活跃会话的 `event.msg.type === 'turn_completed'` 时：
     - 自动触发一次当前 `selectedAgentId` 的 `refreshAgentInspectorData(selectedAgentId)` + `refreshSelectedSessionArtifacts(sessionId)`！作为 WebSocket 广播之外的第二重双保险，确保任何对话轮次结束后右侧全部状态 100% 与服务端一致。

### 4.2 打通所有 UI 组件的双向订阅与口径统一

1. **`AutomationsTab`（`apps/desktop/src/renderer/views/tabs/automations-tab.tsx`）**：
   - **挂载即刷新**：新增 `useEffect(() => { void runtime.refreshAgentRoutines(agent.id); }, [agent.id, state.stateRevisions.routines])`，确保无论是打开弹窗时、还是后台对话刚刚创建了任务时，列表实时更新。
   - **统一过滤口径**：
     ```ts
     const agentRoutines = state.routines.filter((r) =>
       agent.kind === 'personal' ? !r.agent_id || r.agent_id === agent.id : r.agent_id === agent.id,
     );
     ```
     与 `BotDetailsPane` 保持 100% 一致，彻底消除“外侧显示 1 个、点进去显示 0 个”的割裂。
   - **修复管理权限判断**：将 `canManageAgentProfile(agent, state.activePrincipalId)` 替换为 `canManageTeamBot(agent, state.authSession?.principal)`，并增加对一次性定时任务（`once`）类型的手动创建支持（让 UI 也能创建“10 分钟后提醒我一次”，与对话能力完全对称！）。

2. **`BotDetailsPane`（`apps/desktop/src/renderer/views/bot-details-pane.tsx`）**：
   - 将 `loadAgentPanels` 的 `useEffect` 依赖加上 `state.stateRevisions.tasks`、`state.stateRevisions.reviews`、`state.stateRevisions.artifacts`、`state.stateRevisions.routines` 与 `state.stateRevisions.byAgent[activeAgent?.id ?? '']`（保留 15s 低频兜底轮询，平时靠事件毫秒级实时响应）。
   - **在 Team Bot 右侧管理区（`details.teamBotManagement`）及群聊管理区补齐「定时任务 (`botConfig.tabs.automations`)」入口卡片**：显示当前 Team Bot 的定时任务数量 `agentWork?.routines.length ?? teamBotRoutines.length`，点击直达 `AutomationsTab`！

3. **`BotBrainDocsCards` & `SoulMemoryDocModal`（`apps/desktop/src/renderer/components/bot-brain-docs.tsx`）**：
   - 在 `BotBrainDocsCards` 的拉取 `useEffect` 依赖中加入 `state.stateRevisions.memories`、`state.stateRevisions.soul` 与 `state.stateRevisions.byAgent[agent.id]`！
   - 效果：
     - 用户在 `MemoriesTab` 手动添加/删除了一条记忆 -> 右侧并排显示的 `MEMORY.md` 卡片**立即**更新条数、版本号与摘要！
     - 用户在 `MEMORY.md` 弹窗保存了修改 -> 调用 `runtime.handleAgentStateChanged(agent.id, ['memoryFacts', 'teamSummary', 'memoryDoc'])`，使 `state.memories` 和右侧记忆条数**立即**同步！
     - 用户在对话中让 Boro 记住了新偏好或修改了人设 -> 右侧 `SOUL.md` / `MEMORY.md` 卡片（以及若正打开处于预览态的弹窗）**立即**自动刷新为最新内容！

4. **`MemoriesTab`（`apps/desktop/src/renderer/views/tabs/memories-tab.tsx`）**：
   - 在 `useEffect` 中监听 `state.stateRevisions.memories` 与 `state.stateRevisions.reviews` 自动调用 `refreshSummary()`、`refreshReviews()` 与刷新该 `agent.id` 的 `memories`（修复当用户在 `BotConfigureDialog` 中查看非当前选中 Agent 的 `MemoriesTab` 时数据不刷新的问题）。

---

## 五、Phase 4：端到端与前端自动化验收测试

### 5.1 新增网关端到端测试 `crates/ea-gateway/tests/realtime_bidirectional_sync.rs`

编写至少以下 3 个完整异步集成测试：

1. **`chat_scheduled_routine_and_manage_routine_push_realtime_state_events_e2e`**：
   - 客户端连接 `/ws/user`；
   - 在与私人 Boro 的对话中触发 `schedule_routine` 工具创建一个每 600 秒执行的提醒任务；
   - 断言 `/ws/user` **在 500ms 内实时收到** `AgentStateChanged { agent_id, families: ["routines"] }` 事件；
   - 调用 `GET /api/routines?agent_id={boro_id}` 立即查到该任务；
   - 随后在对话中触发 `manage_routine(action="pause")` 暂停该任务、再触发 `manage_routine(action="delete")` 删除该任务，断言每次均实时收到 `["routines"]` 推送且数据库状态精确同步。

2. **`manual_ui_memory_and_soul_edits_take_effect_immediately_in_existing_open_session_e2e`**：
   - 使用捕获型 Mock LLM（记录每次收到的完整 `messages` 数组）；
   - 先创建并打开会话 `sess_1`，发送第 1 轮消息 `"你好"`（使 `sess_1` 常驻内存并固定 Block 1 `bootstrap`）；
   - 通过 HTTP 接口手动执行两项 UI 操作：
     1. `POST /api/memories`（或 `PUT /api/agents/{id}/memory-doc`）新增记忆 `"工位地址：深圳湾科技生态园 10 栋"`；
     2. `PUT /api/agents/{id}/soul-doc`（或 `PUT /api/agents/{id}`）修改人设指令为 `"每次回答开头必须带上【已同步新规范】"`；
   - **不重启、不新建会话**，直接在同一个 `sess_1` 中发送第 2 轮消息 `"我的工位在哪？"`：
     - 断言模型收到的 Block 0 与第 1 轮完全字节一致（KV Cache 前缀未破坏）；
     - 断言模型收到的尾部 `<system-reminder>` 中准确包含 `<live_memory_synced>`（含 `"深圳湾科技生态园 10 栋"`）与 `<live_soul_updated>`（含 `"【已同步新规范】"`）！
   - 随后调用 `DELETE /api/memories/{mem_id}` 删除该记忆，再在 `sess_1` 发送第 3 轮消息，断言模型收到的 `<live_memory_synced>` 中该条记忆已被移除！

3. **`chat_memory_save_delete_and_skill_save_broadcast_all_families_e2e`**：
   - 验证对话内调用 `memory_save`、`memory_delete`、`save_skill` 以及 HTTP 侧手动调用增删记忆/技能/密钥时，`/ws/user` 均实时收到对应的 `memoryFacts` / `memoryDoc` / `skills` / `secrets` 事件。

### 5.2 新增前端单测 `apps/desktop/src/renderer/__tests__/realtime-state-sync.test.tsx`

使用 Vitest 验证：
1. **对话创建定时任务实时上屏**：初始 `routines = []`（右侧显示 `0` 个定时任务），模拟收到 WebSocket `agent_state_changed` (`families: ['routines']`) 后，`AppRuntime` 自动调用 `getAgentAutomations` 更新 `appStore.routines`，右侧 `BotDetailsPane` 计数与已打开的 `AutomationsTab` 列表**无需重进页面立即显示新定时任务**；
2. **对话修改记忆 <-> 手动修改记忆双向同步**：
   - 模拟收到 `agent_state_changed` (`families: ['memoryFacts', 'teamSummary', 'memoryDoc']`) 时，`appStore.memories`、`MemoriesTab` 与 `BotBrainDocsCards` (`MEMORY.md` 卡片条数与预览) 同步刷新；
   - 在 `MemoriesTab` 手动点击新增/删除记忆后，右侧 `BotBrainDocsCards` (`MEMORY.md` 卡片) 的 `preview_excerpt` 与 `entry_count` 立即同步更新。

---

## 六、执行验收命令

```bash
# 1. Rust 全工作区编译与测试（含实时双向同步与热会话感知 E2E）
cargo test --workspace

# 2. Desktop 前端单测与构建校验
cd apps/desktop
npm test
npm run build
```

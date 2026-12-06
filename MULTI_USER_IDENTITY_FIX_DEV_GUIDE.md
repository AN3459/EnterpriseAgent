# EnterpriseAgent 多员工登录身份隔离、服务端权威署名与群聊左右气泡归属修复指南

> **致下一会话开发模型的执行指令（Read First — 高优线上体验缺陷修复）**
> 在真实多账号切换测试（如先登录 `Bob` 与 Team Bot 私聊及群聊，退出后再登录 `Alice`）中，暴露了极其严重的**跨员工身份混淆与会话继承缺陷**：
> 1. **Team Bot 1v1 私聊串会话与记忆混淆**：`Alice` 登录后点开同一个 Team Bot，竟然继承看到了 `Bob` 之前发过的聊天记录（且显示在右侧当作 `Alice` 自己的发言），Bot 上下文也把所有人当成同一个身份；
> 2. **多人类 + Team Bot 群聊全员同一身份**：在群聊房间中，不同员工发送的消息在模型侧与 UI 侧完全没有区分身份——UI 把所有人类成员的发言统统画在右侧且无姓名/工号署名，模型侧群 Worker 更是把第一次唤醒它的人永久锁死在了 `<current_user>` 中。
>
> 请优先按本文档从后端鉴权、模型上下文、前端状态冲洗到聊天舞台左右气泡渲染，彻底根治上述全部漏洞，并确保 `cargo test --workspace` 与 `cd apps/desktop && npm test && npm run build` 100% 通过。

---

## 1. 根因全景诊断（已精确到文件与行号）

| 缺陷编号 | 故障现象 | 源码根因定位 | 修复原则 |
| :--- | :--- | :--- | :--- |
| **BUG-1** | **群聊中所有员工发言都靠右显示为“我自己发的”，无姓名无头像** | `apps/desktop/src/renderer/views/transcript-stage.tsx:772-848` 渲染 `case 'user':` 时**完全未读取 `item.author`**，所有人类消息一律套用 `.sand-user-row` 靠右深色气泡，甚至点击引用回复时写死了 `author: 'user'`（第 805 行）。 | 对比 `item.author.principal_id === currentPrincipal.id`：**本人发言靠右**，**其他同事发言靠左**（展示同事头像、姓名、工号/职位徽章与浅色同事气泡）。 |
| **BUG-2** | **群聊里不管谁登录发言，Bot 在模型上下文里始终把对方当成第一个说话的人** | `crates/ea-gateway/src/group_room.rs:157` 与 `bot_router_impl.rs:206` 在首次创建复用的群 Worker（`gw_xxx`）时，把首位发言人（如 `Bob`）传给了 `caller_profile`，导致 `session.rs:407` 将 `<current_user principal_id="usr_bob">Bob Wu</current_user>` **永久焊死在 `gw_xxx` 的 Block 1 `bootstrap` 中**！后续 `Alice` 发言复用 `gw_xxx` 时，Bot 依然以为自己在跟 `Bob` 说话。 | 群聊 Worker 创建时 `caller_profile` 必须传 `None`（Block 1 声明多员工共享房间模式）；每轮发言在当轮消息头部动态注入权威 `<current_speaker ... />`。 |
| **BUG-3** | **服务端信任客户端自报的 `author`，且 1v1 会话未强制盖章权威身份、未拦截跨人发言** | `group_room.rs:276` 写了 `author.unwrap_or(...)` 优先采用客户端传参；`lib.rs:603` 对非群聊 `Op::UserTurn` 既未校验提交者必须等于 `meta.caller_id`，也未用服务端鉴权身份覆写 `author`；前端 `app-runtime/index.ts:985` 从 `principals` 数组间接查 `activePrincipalId` 易产生脱节。 | **零信任客户端 `author`**：服务端 `submit_with_rbac` 统一根据 Token 解析出的权威 `PrincipalRecord` 强制覆写 `Op::UserTurn.author`，并禁止非会话拥有者向他人 1v1 会话发送 `UserTurn` / `Steer`。 |
| **BUG-4** | **`Alice` 登录后在 Team Bot 1v1 对话里继承看到 `Bob` 的聊天记录** | 三处叠加所致：<br>1. `crates/ea-gateway/src/lib.rs:396-399` 与 `routes_ext.rs:1211` 使用了 `meta.caller_id.is_none_or(\|cid\| cid == caller.id)`，导致任何历史 `caller_id == None` 的会话被所有员工共享并投影为各自的 `viewer_session_id`；<br>2. `app-runtime/index.ts:289-306` 的 `logout()` **未清空内存中的 `this.transcripts` 聊天记录缓存**；<br>3. `account.ts:61` 登出时调了 `notifyEndpointChanged() -> ws.reconnectAll()`，反而把旧会话 WS 重新连上；且 `setActivePrincipal`（第 67 行）只改 `activePrincipalId` 未同步清除/切换 `activeSessionToken`，导致请求头仍携带上一个人的登录 Token！ | 1. 已认证请求下严禁将 `caller_id == None` 的 Team Bot 会话跨员工共享；<br>2. 登出/切号时彻底执行 `transcripts.clearAll()` + `ws.closeAllStreams()`；<br>3. 消除 `activePrincipalId` 与 `X-EA-Session-Token` 的双轨分裂。 |
| **BUG-5** | **群聊中某专员正在输出时，另一名员工发言被静默吞掉身份变成 `Op::Steer`** | `apps/desktop/src/renderer/app-runtime/index.ts:997-1000` 只要看到 `turnActive === true` 就调用无身份的 `coord.steerAgentRun(sessionId, text)`，不仅丢失第二位发言人的 `author` 身份，还会发往不运行单聊循环的群房间句柄。 | 群聊会话（`agent_kind === 'group'`）**严禁**将人类新消息降级为 `Op::Steer`，每一条人类发言都必须作为带完整身份的 `Op::UserTurn` 提交。 |

---

## 2. Phase 1：服务端权威身份盖章与 1v1 会话严格归属隔离（`ea-protocol` & `ea-gateway`）

### 2.1 丰富 `MessageAuthor::Human` 字段（`crates/ea-protocol/src/lib.rs` & `ea-types.ts`）
在 `MessageAuthor::Human` 中增加向后兼容的可选工号与职位字段，供群聊气泡头部精准展示同事身份：
```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageAuthor {
    Human {
        principal_id: String,
        display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        employee_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        department: Option<String>,
    },
    Agent {
        agent_id: String,
        handle: String,
        name: String,
    },
}
```
辅助构造函数 `MessageAuthor::from_principal(p: &PrincipalRecord) -> Self`：自动填入非空的 `employee_id`、`role_title`、`department`（同步更新 `apps/desktop/src/shared/ea-types.ts` 中的 `MessageAuthor` 类型）。

### 2.2 服务端强制覆写 `Op::UserTurn.author` 并封堵 1v1 越权发言（`crates/ea-gateway/src/lib.rs`）
修改 `GatewayState::submit_with_rbac`（约 470–605 行）：
1. 在入口统一解析权威调用者：`let caller = self.agent_store.resolve_principal(caller_id);` 与 `let authoritative_author = MessageAuthor::from_principal(&caller);`。
2. **非群聊（1v1 私聊与任务线程）写入所有权校验**：
   - 当 `!is_group` 且 `sub.op` 为 `Op::UserTurn { .. }`、`Op::Steer { .. }`、`Op::UndoToCheckpoint { .. }`、`Op::CompactNow` 时：
     - 若 `meta.caller_id.is_some()` 且 `meta.caller_id.as_deref() != Some(caller.id.as_str())`：立即拒绝并返回错误 `"Session belongs to another employee; start your own conversation with this bot."`！（注：`Op::ApprovalDecision` 仍继续走上方的 `can_approve` 校验，确保管理员/审批人跨会话签批测试 100% 兼容）。
3. **强制服务端权威署名（忽略客户端伪造或陈旧的 `author`）**：
   - 将传入的 `mut sub: Submission` 中 `Op::UserTurn { ref mut author, .. }` 的 `author` **无条件覆写为 `Some(authoritative_author.clone())`**！
   - 在 `crates/ea-gateway/src/group_room.rs` 的 `spawn_group_user_turn`（约 275 行）中，直接采用 `MessageAuthor::from_principal(&principal)` 作为 `resolved_author`，**删除**原本信任客户端传参的 `author.unwrap_or(...)`！

### 2.3 修复 `caller_id == None` 历史会话跨员工串读（`lib.rs` & `routes_ext.rs`）
1. **升级 `GatewayState::can_read_session`（`crates/ea-gateway/src/lib.rs:382-399`）**：
   - 当会话不是 `Group` 且不是 `[Routine]` 时：
     - 对于绑定了 `TeamBot`（`meta.agent_kind == Some(AgentKind::TeamBot)`）或 `Personal` 的会话：**必须严格匹配 `meta.caller_id.as_deref() == Some(caller.id.as_str())`**！
     - 仅当 `meta.agent_id.is_none()` 且 `meta.caller_id.is_none()`（纯后端无 Agent 裸工作区单测创建的会话）时才保留无主兼容。
   - 同时在 `GatewayState::initialize` 启动时执行一次轻量幂等数据修复：扫描 `session_store.list()` 中所有 `agent_id.is_some()` 但 `caller_id.is_none()` 的历史遗留非群聊会话，将其 `caller_id` 回填为对应 Agent 的 `owner_id`（默认 `"usr_alice"`），彻底消灭本地旧数据库中的“公共幽灵私聊会话”！
2. **升级 `project_agent_for_viewer`（`crates/ea-gateway/src/routes_ext.rs:1202-1216`）**：
   - 计算非群聊 Bot 的 `viewer_session_id` 时，将 `meta.caller_id.as_deref().is_none_or(|cid| cid == caller.id)` 收紧为严格的 **`meta.caller_id.as_deref() == Some(caller.id.as_str())`**！这样 `Bob` 聊过之后，`Alice` 登录拉取 `/api/agents` 时拿到的 `viewer_session_id` 必为 `None`（直到 `Alice` 自己发起属于她本人的独立 1v1 会话），绝不可能再指向 `Bob` 的会话！

---

## 3. Phase 2：彻底修复群聊 Worker 模型侧身份焊死问题（`ea-core` & `ea-gateway`）

1. **禁止在群聊共享 Worker 的 Block 1 中焊死单个员工身份**：
   - 在 `crates/ea-gateway/src/group_room.rs` 的 `ensure_group_worker_session`（约 157 行）以及 `crates/ea-gateway/src/bot_router_impl.rs`（约 206 行，创建群内委派 Worker 时）中：
     - 将 `SessionRuntimeConfig.caller_profile` 固定设为 **`None`**！
     - 将 `worker_meta.caller_id` 设为 **`None`**（因为该 `gw_*` Worker 服务于整个群聊房间的所有人类成员，不属于某一个单独员工）。
2. **在群聊 Block 1 声明多员工房间规则，并在每轮消息动态注入 `<current_speaker>`**：
   - 在 `crates/ea-core/src/context.rs` 的 `capture_workspace_bootstrap_full`（约 426–458 行）中：
     - 若 `caller_profile` 为 `Some(user)`（即 **1v1 专属会话**）：保持注入 `<current_user ...>`，使 1v1 私聊中 Bot 始终准确知道对面的唯一员工是谁；
     - 若 `caller_profile` 为 `None` 且 `group_roster_block.is_some()`（即 **群聊房间 Worker**）：固定输出一段静态说明（保护 Block 1 KV Cache 不变）：
       ```xml
       <group_human_context>
       This is a shared multi-employee group room. Different turns may be sent by different employees. Always check the `<current_speaker>` tag at the top of each message and the speaker names in `<room_shared_context>` to address the actual sender accurately.
       </group_human_context>
       ```
   - 在 `crates/ea-gateway/src/group_room.rs` 的 `spawn_group_user_turn` 组装 `contextual_prompt` 时，将原本简陋的 `[Group Message from ...]` 升级为清晰完整的员工身份头：
     ```xml
     <current_speaker principal_id="usr_alice" employee_id="E1001" name="Alice Chen" role="SecOps Lead · Platform Admin" department="SecOps & AI Platform" />
     ```
     同时确保 `<room_shared_context>` 的 `<new_messages>` 中每条人类历史发言都准确携带当时的 `speaker_name` 与 `principal_id`（例如 `speaker_name="Bob Wu (E1003)"` vs `speaker_name="Alice Chen (E1001)"`）。

---

## 4. Phase 3：登录/登出/切号全链路状态冲洗与鉴权单轨化（`apps/desktop`）

### 4.1 彻底清理登出与切换账号时的内存残留与幽灵 WebSocket
1. **`apps/desktop/src/coordinator/transport/gateway-ws.ts`**：
   - 新增 `closeAllStreams(): void`（遍历 `this.#subs` 关闭所有活跃 WebSocket 并清除所有重连定时器，清空 `#subs`）。
2. **`apps/desktop/src/coordinator/orchestration/index.ts` & `agent-dispatch/index.ts`**：
   - 新增 `resetSessionStreams` 命令（或在 `CoordinatorRuntime` 增加 `resetSessionStreams(): void` 调用 `ws.closeAllStreams()`）；
   - 在 `apps/desktop/src/main/ipc-handlers/account.ts` 的 `logoutAuthSession`（第 51–63 行）中：登出时调用 `host.coordinator.ws.dispose()`（或 `closeAllStreams()`）**断开全部旧会话流**，**不要**在清空 Token 后调用会把旧订阅重连到默认账号上的 `ws.reconnectAll()`！
3. **`apps/desktop/src/renderer/transcript-store/index.ts`**：
   - 在管理各会话 `MutableStore<SessionTranscriptState>` 的注册表类（`TranscriptStoreRegistry`）中新增 `clear(): void`，彻底清空内部 `Map` 中的所有历史会话聊天记录内存快照！
4. **`apps/desktop/src/renderer/app-runtime/index.ts`**：
   - 新增私有辅助方法 `resetWorkspaceForIdentitySwitch()`：
     - 关闭当前 tail 流并调用 `this.transcripts.clear()`；
     - 重置 `appStore` 中的账号敏感数据：`agents: []`, `sessions: []`, `sessionAttachments: {}`, `agentTasks: {}`, `agentWork: {}`, `memories: []`, `routines: []`, `selectedAgentId: null`, `selectedSessionId: null`, `worktreeDiff: null`, `worktreeApplyResult: null`。
   - 在 `logout()`（第 289 行）和 `completeLogin(session)`（第 270 行，开始加载新员工数据前）**均先调用 `resetWorkspaceForIdentitySwitch()`**！
   - 修复 `subscribeMainEvents` 中 `'principal-changed'` 事件与 `completeLogin` 的竞态：在 `loginWithEmployeeId` 流程中由 `completeLogin` 统一负责刷新，避免用旧 `selectedSessionId` 抢跑。

### 4.2 统一前端身份真值源并修复群聊 `Steer` 误拦截
1. **消除 `activePrincipalId` 与 `authSession` 双轨不一致**：
   - 在 `apps/desktop/src/main/ipc-handlers/account.ts` 的 `setActivePrincipal`（第 67 行）：若管理员通过调试接口切换员工，除了更新 `activePrincipalId` 外，必须清除旧员工不匹配的 `sessionToken`（或为目标员工签发对应的 `auth_session`），防止 `X-EA-Session-Token` 与 `X-EA-Principal` 指向两个不同的人！
   - 在 `apps/desktop/src/renderer/app-runtime/index.ts` 的 `sendOrCreateAndSend`（约 984–994 行）：构造前端发送 `author` 时，**直接优先读取 `freshState.authSession?.principal`**（回退再查 `principals`），确保 100% 匹配当前已登录员工！
2. **禁止群聊将人类新发言转成无主 `Op::Steer`**：
   - 在 `sendOrCreateAndSend`（约 996–1000 行）中修改条件：
     ```ts
     const targetSession = freshState.sessions.find((s) => s.session_id === sessionId);
     const isGroupChat = targetSession?.agent_kind === 'group';
     if (
       !isGroupChat &&
       uploadedRefs.length === 0 &&
       this.transcripts.getOrCreate(sessionId!).get().turnActive
     ) {
       await coord.steerAgentRun(sessionId!, text);
       return;
     }
     ```
     群聊中无论是否有 Bot 正在思考输出，任何员工发送的新消息都必须走完整的 `coord.sendPrompt(...)`（`Op::UserTurn`），确保每条发言都有独立的发送者署名与气泡！
3. **开发态本机守护进程二进制过期自动热重启（`apps/desktop/src/main/local-exec-health/index.ts`）**：
   - 当连接本机 `127.0.0.1:9800` 且本地编译出了比当前运行进程更新的 `target/release/ea-daemon`（或在 `/api/health` 中暴露构建标识/能力字段）时，确保能平滑重启到最新守护进程，避免前端跑新代码而后台驻留旧版守护进程。

---

## 5. Phase 4：聊天舞台左右分栏与多人同事气泡 UI 重构（`transcript-stage.tsx` & `components.css`）

彻底改造 `apps/desktop/src/renderer/views/transcript-stage.tsx` 中 `case 'user':`（约 772–848 行）的渲染逻辑：

### 5.1 精确判定“我的发言” vs “其他同事的发言”
```tsx
const viewerId = state.authSession?.principal.id ?? state.activePrincipalId;
const humanAuthor = item.author?.kind === 'human' ? item.author : null;
const isSelfMessage = humanAuthor
  ? humanAuthor.principal_id === viewerId
  : !isGroupRoom && (!activeSession?.caller_id || activeSession.caller_id === viewerId);
```

- 为每位人类员工计算稳定且高辨识度的头像配色（如按 `principal_id` 哈希从精选调色板 `['#0ea5e9', '#10b981', '#f59e0b', '#ec4899', '#8b5cf6', '#14b8a6']` 取色），绝不与 Bot 混同。
- 修复第 805 行引用回复署名：`author: humanAuthor?.display_name ?? currentPrincipal?.display_name ?? t('chat.you')`。

### 5.2 双形态渲染规范
1. **当 `isSelfMessage === true`（当前登录员工本人的发言 -> 保持靠右）**：
   - 沿用右侧 `.sand-user-row` 布局；
   - **群聊增强**：当 `isGroupRoom === true` 时，在右侧气泡上方显示一行轻量右对齐署名微标（如 `Alice Chen (我)`），让群聊截屏或多人同屏演示时归属一目了然；1v1 私聊保持极简无冗余标题。
2. **当 `isSelfMessage === false`（其他同事如 `Bob Wu` 的发言 -> 靠左同事气泡！）**：
   - 使用左侧 `.sand-author-run.sand-peer-human-row` 布局（与左侧对齐，**绝不靠右**！）：
     - **左侧头像槽（`.sand-author-run__gutter`）**：渲染圆形员工首字母徽章（带同事姓名缩写与专属配色）；
     - **顶部身份行（`.sand-sender-header`）**：显示加粗同事姓名 `humanAuthor?.display_name` + 同事身份胶囊徽章（如 `E1003 · Senior Backend Engineer` 或 `同事` 标签，视觉上与 Bot 的 `@handle` 机器标签清晰区分）；
     - **正文气泡（`.sand-peer-human-bubble`）**：在 `apps/desktop/src/renderer/styles/components.css` 中新增样式——采用圆角气泡框（左贴齐、`max-width: 78%`、`background: var(--sand-bg-secondary)`、`border: 1px solid var(--sand-border-primary)`），既区别于右侧本人的主色气泡，又区别于无气泡底色的 Bot 流式回答；
     - **附件与悬浮操作栏**：附件网格传 `align="left"`，悬浮操作栏支持「引用回复该同事」与「复制」及「从此消息开启任务线程」。

---

## 6. Phase 5：必过验收测试清单（Acceptance Criteria）

完成全部修复后，请编写并通过以下端到端与前端单测（确保真实复现路径 100% 闭环）：

1. **`multi_employee_team_bot_1v1_strict_isolation_on_relogin_e2e`（Rust 网关集成测试）**：
   - `usr_bob` 登录（获取 `bob_session_token`），与 `@sec-fixer` 创建/发起 1v1 对话并发送 `"我是 Bob，正在排查订单模块"`；
   - `usr_alice` 登录（获取 `alice_session_token`），调用 `GET /api/agents` 与 `GET /api/sessions`：
     1. 断言 `@sec-fixer` 对 Alice 投影的 `viewer_session_id` 为 `None`（绝不等于 Bob 的 `session_id`）；
     2. 断言 `GET /api/sessions` 返回列表中**不包含** Bob 的 1v1 会话；
     3. 断言 Alice 若强行连接 Bob 的 1v1 `/ws?session_id=<bob_sid>&session_token=<alice_tok>` 或发送 `Op::UserTurn` 返回 `403 Forbidden`；
     4. Alice 自己与 `@sec-fixer` 发起对话时获得全新的独立 `session_id`，且 `TurnStarted.author` 被服务端权威盖章为 `Alice Chen (E1001)`（即使客户端故意伪造传入 `author = Bob` 也会被服务端强制纠正为 `Alice`！）。
2. **`group_room_multi_human_distinct_identities_and_current_speaker_e2e`（Rust 群聊多员工集成测试）**：
   - 创建包含 `usr_bob` 与 `usr_alice` 及 `@boro` + `@sec-fixer` 的群聊房间；
   - 先用 `bob_session_token` 在群内发送第 1 条消息，再用 `alice_session_token` 在同一群内发送第 2 条消息；
   - 读取房间 `rollout.jsonl` 与 Worker 历史断言：
     1. 第 1 条 `TurnStarted.author` 为 `Bob Wu (usr_bob, E1003)`，第 2 条 `TurnStarted.author` 为 `Alice Chen (usr_alice, E1001)`；
     2. 群 Worker 的 Block 1 `bootstrap` 中**不包含**写死的 `<current_user principal_id="usr_bob">`，而两轮投递给模型的消息头部分别准确携带了 `<current_speaker principal_id="usr_bob" ... />` 与 `<current_speaker principal_id="usr_alice" ... />`！
3. **前端 `apps/desktop` Vitest 单测（身份冲洗与左右气泡归属测试）**：
   - 验证 `AppRuntime` 从 `usr_bob` 登出并登录 `usr_alice` 时，内存中的 `transcripts` 注册表被彻底清空，不会残留 Bob 的聊天记录；
   - 验证群聊渲染逻辑：当 `viewerId === 'usr_alice'` 时，`author.principal_id === 'usr_alice'` 的消息判定为右侧本人气泡（`isSelfMessage === true`），而 `author.principal_id === 'usr_bob'` 的消息判定为左侧同事气泡（`isSelfMessage === false`）且展示 `Bob Wu` 姓名与工号；同时验证群聊 `turnActive === true` 时第二名员工发消息仍走 `sendPrompt` 而非无身份 `steerAgentRun`。
4. **全仓编译与回归验证**：
   ```bash
   cargo test --workspace
   cd apps/desktop && npm test && npm run build
   ```

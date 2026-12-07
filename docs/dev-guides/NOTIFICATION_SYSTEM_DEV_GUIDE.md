# EnterpriseAgent 跨平台通知系统与后台托盘常驻开发指南（Windows 10/11 + macOS 双端全链路方案）

> **致下一会话开发模型的执行指令（Read First）**
> 本文档定义 `EnterpriseAgent` 的完整跨平台通知架构，目标是完美支撑 **“每隔 10 分钟提醒我一次”**、**“每隔 10 分钟整理一份报告并通知我”**、**“长耗时任务完成提醒”** 与 **“高危操作待审批提醒”** 四大核心场景，且同时兼容：
> - **客户端双操作系统**：**Windows 10/11** 与 **macOS** 桌面端均原生可用；
> - **本机与跨机两种部署拓扑**：无论 `ea-daemon` 作为本机 Sidecar 运行，还是独立部署在远端 Mac Mini 服务器上（员工电脑通过局域网连接），通知都必须精准弹在**该员工自己的电脑屏幕**上，绝不能弹在远端服务器本机。
>
> **三大已确认交互决策与工程铁律**：
> 1. **关窗后台托盘常驻（Windows + macOS 统一）**：用户点击窗口关闭按钮（`×` / 红灯）时，默认**隐藏窗口至系统托盘（Windows System Tray）/ 菜单栏（macOS Menu Bar）后台常驻**，确保关闭主窗口后依然能准时收到 10 分钟定时提醒；仅通过托盘右键菜单「彻底退出」或系统退出信号（`Cmd+Q` / 安装器升级 / `--smoke-test` 模式）才真正退出进程！
> 2. **双通道结果触达（系统/应用内通知 + 聊天窗主动留言）**：定时提醒或定期报告完成时，除了弹出系统通知/应用内 Toast 并收入右上角「通知中心」外，**必须同步向用户的来源对话（`origin_session_id`）或主助手（`@boro`）对话流投递一条主动助手消息**（像真人秘书一样直接在聊天窗留言汇报，并写入会话 `history.json` 以便用户直接追问）。
> 3. **严守既有基线与 KV Cache 不变性**：所有新增内置工具（`notify_user`）与 `schedule_routine` 参数扩展必须在 `static_tool_definitions()` 中对所有会话 100% 静态一致，且 `cargo test --workspace`、`cd apps/desktop && npm test` 与 `npm run smoke` 必须全部绿灯通过。

---

## 1. 全链路架构总览

```mermaid
flowchart LR
    subgraph Daemon["ea-daemon (本机 Sidecar 或远端 Mac Mini)"]
        RT["RoutineScheduler / SessionActor<br/>notify_user 工具 & 完结钩子"]
        DB[("SQLite notifications 表<br/>按 recipient_principal_id 持久化")]
        PRO["主动留言注入器<br/>写入 origin_session / @boro 会话"]
        UWS["/ws/user 用户级实时推送流<br/>+ 断线休眠重连补拉"]
        RT --> DB & PRO & UWS
    end

    subgraph Main["Electron Main 主进程 (Windows & macOS)"]
        TRAY["SystemTrayController<br/>托盘常驻 · 未读角标 · 右键菜单"]
        OSN["Electron Native Notification<br/>Win AppUserModelId + 任务栏闪烁<br/>Mac Dock Badge + Bounce"]
    end

    subgraph Renderer["React 19 桌面工作台"]
        TOAST["前台轻量悬浮 Toast"]
        BELL["顶部铃铛 + 通知中心抽屉<br/>未读/已读 · 免打扰 · 一键测试"]
        CHAT["主对话窗实时收到主动汇报消息"]
    end

    UWS --> Renderer
    PRO --> CHAT
    Renderer -- "IPC: dispatchOsNotification / syncBadge" --> Main
    Main --> TRAY & OSN
    OSN -- "点击系统横幅唤醒窗口并深链跳转" --> Renderer
```

---

## 2. Phase 1：Agent 侧工具升级与例程来源会话绑定（`ea-protocol`、`ea-scheduler`、`ea-core`）

### 2.1 升级 `schedule_routine` 工具并记录 `origin_session_id`
1. **协议与数据库迁移（`crates/ea-protocol/src/lib.rs` & `crates/ea-scheduler/src/lib.rs`）**：
   - 在 `RoutineRecord` 中新增两个向后兼容字段：
     ```rust
     /// Originating interactive session where the user asked to schedule this routine,
     /// used to deliver proactive reminder/report messages back into the same chat thread.
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub origin_session_id: Option<String>,
     /// Whether to push desktop/in-app notifications when this routine completes (default `true`).
     #[serde(default = "default_true")]
     pub notify_on_complete: bool,
     ```
   - 在 `RoutineScheduler::open` 中执行幂等迁移：
     ```sql
     ALTER TABLE routines ADD COLUMN origin_session_id TEXT;
     ALTER TABLE routines ADD COLUMN notify_on_complete INTEGER NOT NULL DEFAULT 1;
     ```
     同步扩展 `create_with_agent`（或新增 `create_full`）保存 `origin_session_id` 与 `notify_on_complete`（同步更新 `apps/desktop/src/shared/ea-types.ts`）。
2. **在 `schedule_routine` 工具 Schema 中补齐一次性延时提醒（`"once"`）与最短间隔支持（`crates/ea-core/src/context.rs` & `tools.rs`）**：
   - 修改 `static_tool_definitions()` 中的 `schedule_routine`：
     - `trigger_kind` 枚举扩展为 `["cron", "interval", "once", "webhook"]`；
     - 新增可选参数 `"delay_seconds": { "type": "integer", "description": "Required when trigger_kind=once (e.g. 600 for 10 minutes from now)." }`；
     - 新增可选参数 `"notify_on_complete": { "type": "boolean", "description": "Send desktop notification and chat message on completion (default true)." }`；
   - 在 `crates/ea-core/src/tools.rs` 处理 `"schedule_routine"` 时：
     - 支持 `"once"` -> `RoutineTrigger::Once { run_at_ms: now_ms() + (delay_secs.max(5) * 1000) as i64 }`；
     - 自动将当前对话 `Some(env.session_id.clone())` 作为 `origin_session_id` 传入保存！

### 2.2 新增内置主动通知工具 `notify_user`（`crates/ea-core/src/context.rs` & `tools.rs`）
1. 在 `static_tool_definitions()` 中固定注册 `notify_user`（保证所有会话 Block 0 工具表字节级一致）：
   ```rust
   ToolDefinition {
       name: "notify_user".to_string(),
       description: "Send an immediate desktop & in-app notification to the user (use for scheduled reminders, completed report alerts, or important milestones).".to_string(),
       parameters: json!({
           "type": "object",
           "properties": {
               "title": { "type": "string", "description": "Concise notification headline (<= 80 chars)." },
               "body": { "type": "string", "description": "Clear notification message or report summary (<= 400 chars)." },
               "priority": { "type": "string", "enum": ["info", "success", "warning", "urgent"], "description": "Notification urgency (default 'info')." }
           },
           "required": ["title", "body"]
       }),
   }
   ```
   同时在 `STATIC_SYSTEM_PROMPT` 原则列表的自然工具枚举中补入 `notify_user`，引导模型在执行提醒任务时调用它生成精炼友好的弹窗标题与正文。
2. 在 `ToolExecEnv` 中注入通知发射回调 `pub notify_sink: Option<NotificationSinkFn>`（并在当前 Turn 记录原子标记 `explicit_notified: Arc<AtomicBool>`，避免同一轮 `[Routine]` 既由模型调了 `notify_user` 又在 `TurnCompleted` 时重复发第二条一模一样的通知）。

---

## 3. Phase 2：服务端持久通知收件箱、双通道主动留言与 `/ws/user` 实时推送（`ea-gateway`）

### 3.1 新建持久通知中心 `crates/ea-gateway/src/notifications.rs`

1. **协议结构（`crates/ea-protocol/src/lib.rs` & `ea-types.ts`）**：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
   #[serde(rename_all = "snake_case")]
   pub enum NotificationPriority {
       #[default]
       Info,
       Success,
       Warning,
       Urgent,
   }

   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct NotificationRecord {
       pub id: String,
       pub recipient_principal_id: String,
       /// `"reminder"` | `"routine_report"` | `"approval_required"` | `"turn_completed"` | `"system"`
       pub kind: String,
       pub priority: NotificationPriority,
       pub title: String,
       pub body: String,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub agent_id: Option<String>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub agent_name: Option<String>,
       /// Primary chat session to open when the user clicks the notification.
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub target_session_id: Option<String>,
       /// Underlying `[Routine]` execution session ID when detailed tool/report logs exist separately.
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub report_session_id: Option<String>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub routine_id: Option<String>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub read_at_ms: Option<i64>,
       pub created_at_ms: i64,
   }

   /// Real-time envelope pushed over `/ws/user`.
   #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
   #[serde(tag = "type", rename_all = "snake_case")]
   pub enum UserPushEvent {
       Connected {
           principal_id: String,
           unread_count: usize,
       },
       NotificationCreated {
           notification: NotificationRecord,
           unread_count: usize,
       },
       NotificationsSynced {
           unread_count: usize,
       },
       AgentStateChanged {
           agent_id: String,
           families: Vec<String>,
           changed_at_ms: i64,
       },
   }
   ```

2. **SQLite `notifications` 表与 `NotificationStore`**：
   ```sql
   CREATE TABLE IF NOT EXISTS notifications (
       id TEXT PRIMARY KEY,
       recipient_principal_id TEXT NOT NULL,
       kind TEXT NOT NULL,
       priority TEXT NOT NULL DEFAULT 'info',
       title TEXT NOT NULL,
       body TEXT NOT NULL,
       agent_id TEXT,
       agent_name TEXT,
       target_session_id TEXT,
       report_session_id TEXT,
       routine_id TEXT,
       read_at_ms INTEGER,
       created_at_ms INTEGER NOT NULL
   );
   CREATE INDEX IF NOT EXISTS idx_notifications_recipient ON notifications(recipient_principal_id, created_at_ms DESC);
   ```
   - 提供方法：`insert(...)`（自动裁剪保留每位员工最近 500 条）、`list_for_principal(principal_id, unread_only, limit)`、`count_unread(principal_id)`、`mark_read(principal_id, id)`、`mark_all_read(principal_id)`、`clear_read(principal_id)`。
   - **同时保留外部 Webhook 联动**：若 `DaemonConfig.notification_webhook_url` 已配置，在 `NotificationStore::insert` 后异步调用 `send_outbound_notification`。

3. **REST 与用户级实时 WebSocket 接口（挂载于 `build_router`）**：
   - `GET /api/notifications?unread_only=false&limit=50`：返回 `{ notifications: Vec<NotificationRecord>, unread_count: usize }`（严格按当前鉴权 `caller.id` 过滤，员工之间 100% 隔离！）；
   - `POST /api/notifications/{id}/read`：单条标为已读并返回最新 `unread_count`；
   - `POST /api/notifications/read-all`：当前员工全部标为已读；
   - `DELETE /api/notifications/read`：清空当前员工已读历史；
   - `POST /api/notifications/test`：发送一条当前员工专属的测试通知（供用户在 Windows / macOS 设置页一键验证系统弹窗与声音权限！）；
   - **`GET /ws/user`（用户级长连接推送流）**：
     - 鉴权方式与 `/ws` 一致（优先校验 `session_token` 查询参数或 `X-EA-Session-Token` 请求头，回退 `principal_id`）；
     - 握手成功后立即下发一帧 `UserPushEvent::Connected { principal_id, unread_count }`；
     - 订阅 `GatewayState::user_push_tx: broadcast::Sender<(String, UserPushEvent)>`，**仅当 `target_principal_id == caller_id`（或 `"*"` 广播）时才写入当前员工的 WebSocket**，严防跨员工串推通知！

### 3.2 双通道送达：主动将提醒/报告投递回用户主对话（`origin_session_id` / `@boro`）

这是让定时提醒与定期报告体验像真人助理一样自然的核心环节：

1. **在 `SessionHandle`（`crates/ea-core/src/session.rs`）新增无阻塞主动消息注入方法 `deliver_proactive_assistant_message`**：
   - 新增内部 `Op::DeliverProactiveMessage { title: String, markdown_body: String, speaker: Option<MessageAuthor>, report_session_id: Option<String> }`（仅由守护进程内部调用，外部 `/submit` 拒绝该内部 Op）：
   - 当 `run_session_actor` 收到该指令时：
     1. 发射 `EventMsg::TurnStarted { turn_id, user_prompt: String::new(), display_text: Some(format!("⏰ {title}")), initiator: Some("proactive_routine".into()), .. }`；
     2. 发射 `EventMsg::TextDelta { delta: markdown_body.clone(), speaker }`；
     3. 将 `LlmMessage::Assistant { content: format!("[Scheduled Routine Delivery: {title}]\n{markdown_body}"), reasoning_content: None, tool_calls: Vec::new() }` 追加进该会话的 `history` 并调用 `save_session_history` 持久化落盘！（**极关键**：这样用户看到报告后直接在输入框回复“帮我把这份报告导出成表格”，模型上下文里已经有这份报告的全部内容！）；
     4. 发射 `EventMsg::TurnCompleted` 收尾。
2. **完善 `GatewayState::execute_routine`（`crates/ea-gateway/src/lib.rs:690`）完结回调**：
   - 在后台监听协程捕获 `[Routine]` 会话的流式 `TextDelta`（拼接为 `assistant_reply`）直到 `TurnCompleted`：
   - 确定接收人 `recipient_id = routine.created_by`（若为空则取绑定 Agent 的 `owner_id`，默认 `"usr_alice"`）；
   - 查找或准备接收人的目标主聊天会话 `target_chat_sid`：
     1. 若 `routine.origin_session_id` 存在且在 `session_store` 中仍有效 -> 直接选用该来源对话；
     2. 否则查找该员工与 `routine.agent_id`（或该员工的个人 `@boro` 助手）最近活跃的主 1v1 会话（若尚未创建则自动为其创建一个个人主会话）；
   - **执行双通道投递**（当 `routine.notify_on_complete` 为 `true` 时）：
     1. **通道 A（聊天窗主动留言）**：组装干净的留言正文（若是简短提醒则直接展示正文；若是长篇报告则展示完整结论或前 1,500 字摘要 + 底部注明可查看独立执行记录 `sid`），调用 `target_handle.deliver_proactive_assistant_message(...)`！
     2. **通道 B（通知收件箱 + OS 弹窗推送）**：若本轮模型未手动调用过 `notify_user`（或调用后仍需关联 `target_chat_sid`），向 `NotificationStore` 插入一条 `kind = "routine_report"`（或 `"reminder"`）记录，`target_session_id = Some(target_chat_sid)`、`report_session_id = Some(sid)`，并通过 `/ws/user` 立即推给该员工的所有在线客户端！
3. **顺手打通审批与后台长任务通知**：
   - **待审批提醒（`ApprovalRequired`）**：当任意会话触发 `EventMsg::ApprovalRequired` 时，向会话发起人及该 Team Bot 授权的 `approver_ids` 写入 `kind = "approval_required", priority = Urgent` 的通知（点击直达待审批会话！）；
   - **长耗时对话完成提醒**：当用户普通对话单轮执行耗时 `>= 15 秒` 完成时，自动推送一条轻量瞬时事件（或通知），若此时用户切到了浏览器/IDE 窗口，Electron 立即在后台弹系统提示告知“任务已完成”。

---

## 4. Phase 3：Electron 主进程跨平台系统托盘常驻与 Windows/macOS 原生通知（`apps/desktop/src/main`）

### 4.1 Windows 10/11 与 macOS 原生兼容性关键实现（新建 `apps/desktop/src/main/tray-and-notifications.ts`）

1. **Windows 通知必配项 `AppUserModelId`（`apps/desktop/src/main/index.ts`）**：
   - 在 `bootstrap()` 最顶部（`app.whenReady()` 之前或紧随其后，创建任何通知前）必须执行：
     ```ts
     export const APP_USER_MODEL_ID = 'com.enterprise.agent.desktop';
     if (process.platform === 'win32') {
       app.setAppUserModelId(APP_USER_MODEL_ID);
     }
     ```
     *(注：缺少这一行会导致 Windows 10/11 操作中心直接静默丢弃 Electron 的 `new Notification()`！)*
   - 同时检查 `apps/desktop/src/main/local-exec-health/index.ts:44` 的 `findBinary()`：兼容 Windows 可执行文件后缀 `const binName = process.platform === 'win32' ? 'ea-daemon.exe' : 'ea-daemon'`；并在 `main/index.ts:146` 创建 `BrowserWindow` 时仅在 `darwin` 使用 `titleBarStyle: 'hiddenInset'`，在 `win32` 使用标准窗口或 `titleBarOverlay`，保证双平台窗口控制按钮 100% 正常可用。

2. **零外部文件依赖的程序化高清托盘图标与常驻控制器（`SystemTrayController`）**：
   - 为了避免 Windows `.ico` / macOS Template `.png` 打包路径丢失导致 `new Tray()` 崩溃，使用纯 TypeScript 生成内存 `16x16` & `32x32` PNG Buffer（或内嵌精简 Base64 PNG 数据 URL）通过 `nativeImage.createFromDataURL(...)` 构造图标：
     - 在 `process.platform === 'darwin'` 上调用 `img.setTemplateImage(true)` 自适应 macOS 浅色/深色菜单栏，并可通过 `tray.setTitle(unread > 0 ? String(unread) : '')` 在菜单栏图标旁直接显示精巧未读数字；
     - 在 `process.platform === 'win32'` 上使用高对比度品牌圆角图标（未读 `> 0` 时切换带醒目橙红角标点的 `nativeImage`），并更新 `tray.setToolTip(...)` 显示当前未读数。
   - **托盘交互与右键菜单**：
     - 左键单击托盘图标（Windows 与 macOS）：若窗口隐藏或最小化则 `restore() + show() + focus()`；
     - 右键菜单项：
       1. `打开 EnterpriseAgent 工作台`
       2. `未读通知 (${unreadCount})`（点击打开主窗口并展开通知中心抽屉）
       3. `免打扰模式 (Do Not Disturb)`（Checkbox 双向同步 `HostSettings`）
       4. 分隔线
       5. `彻底退出 EnterpriseAgent`（设置 `isQuitting = true; app.quit();`）

3. **关窗隐藏到托盘（Close-to-Tray）与 Smoke 测试豁免守卫**：
   - 在 `HostSettings`（`apps/desktop/src/main/settings/index.ts`）中新增持久化偏好：
     - `minimizeToTray: boolean`（默认 `true`）
     - `desktopNotifications: boolean`（默认 `true`）
     - `notificationSound: boolean`（默认 `true`）
     - `doNotDisturb: boolean`（默认 `false`）
   - 在 `main/index.ts` 中维护 `let isQuitting = false;`，在 `app.on('before-quit', () => { isQuitting = true; ... })` 中置真；
   - 在 `win.on('close', (event) => ...)` 中：
     ```ts
     if (!isQuitting && !isSmokeTest && settings.get().minimizeToTray) {
       event.preventDefault();
       win.hide();
       return;
     }
     ```
   - 在 `ipc-handlers/shell.ts` 的 `closeWindow` RPC（供前端自定义标题栏关闭按钮调用）中遵守完全相同的规则（`minimizeToTray` 开启时调用 `win.hide()`，否则 `win.close()`）；同时新增 `quitApplication` RPC 供用户需要彻底退出时调用！
   - 修改 `app.on('window-all-closed')`：当托盘启用且 `!isSmokeTest && !isQuitting` 时，在 Windows 上也不要调用 `app.quit()`，保持主进程与 `/ws/user` 通知流后台常驻！

4. **原生系统通知派发与双平台视觉提醒（`dispatchNativeNotification`）**：
   - 在 `desktop-contracts/shell.ts` 新增主进程 RPC 方法：
     - `showNativeNotification({ id, title, body, priority, targetSessionId, unreadCount })`
     - `setUnreadBadgeCount({ count })`
     - `getNotificationPreferences()` / `updateNotificationPreferences(...)`
   - 当主进程执行 `showNativeNotification` 时：
     1. 同步更新未读角标：
        - macOS：`app.dock?.setBadge(unreadCount > 0 ? (unreadCount > 99 ? '99+' : String(unreadCount)) : '')`；
        - Windows & macOS：更新托盘图标状态与 Tooltip；
     2. 若 `settings.get().doNotDisturb` 或 `!settings.get().desktopNotifications` 或 `isSmokeTest` 为真 -> 跳过系统弹窗；
     3. 检查 `Notification.isSupported()`，构造 `new Notification({ title, body, silent: !settings.get().notificationSound, urgency: priority === 'urgent' ? 'critical' : 'normal' })`：
        - 绑定 `notification.on('click', () => { showAndFocusMainWindow(); emitMainEvent('notification-clicked', { id, targetSessionId }); })`；
        - 调用 `notification.show()`；
     4. 若当前窗口未聚焦：
        - Windows：`win.flashFrame(true)`（并在 `win.once('focus', () => win.flashFrame(false))` 自动停止闪烁）；
        - macOS：`app.dock?.bounce(priority === 'urgent' ? 'critical' : 'informational')`。

---

## 5. Phase 4：桌面工作台前景/背景智能分流、通知中心抽屉与主动留言渲染（`apps/desktop/src/renderer`）

### 5.1 Coordinator `/ws/user` 长连接与断线补拉（`apps/desktop/src/coordinator`）
1. 在 `GatewayWsManager`（或新建 `UserNotificationStream`）中维护 `/ws/user` 长连接（携带当前员工的 `session_token` 与 `principal_id`）：
   - 登录成功（`completeLogin`）时自动连接，登出（`logout`）时立即断开并清空前端通知状态与系统角标（`setUnreadBadgeCount({ count: 0 })`）！
   - 每次连接/断线重连成功时，自动调用一次 `GET /api/notifications?limit=50` 同步最新通知列表与 `unread_count`（确保笔记本合盖休眠醒来后不漏掉休眠期间产出的定时报告！）。

### 5.2 前台悬浮 Toast vs 后台系统原生通知智能分流（`AppRuntime`）
当 `/ws/user` 收到实时 `UserPushEvent::NotificationCreated { notification, unread_count }` 时：
1. 更新 `appStore` 中的 `notifications` 列表与 `unreadNotificationCount`，并调用 `mainRpc.setUnreadBadgeCount({ count: unread_count })`。
2. 判断当前窗口状态（`document.visibilityState === 'visible' && document.hasFocus()`）：
   - **情况 A：窗口处于隐藏（托盘常驻中）、最小化、或未聚焦（用户在看其他软件）** -> 调用 `mainRpc.showNativeNotification(...)` 弹出 **Windows / macOS 原生系统通知 + 任务栏闪烁/Dock 弹跳**！
   - **情况 B：窗口正处于前台聚焦状态**：
     - 若用户当前正好打开着 `notification.target_session_id` 对话窗（消息已经直接出现在他眼前了） -> 自动调用 `markNotificationRead(notification.id)` 或仅展示一条极轻量的顶部提示条，不弹多余系统框打扰；
     - 若用户正在看别的会话或配置页 -> 在工作台右上角弹出 **应用内悬浮 Toast 卡片**（显示标题、摘要、「立即查看」跳转按钮与关闭按钮，6 秒自动收起，`urgent` 审批类常驻至点击）。
3. 监听主进程 `'notification-clicked'` 事件：自动标记该通知已读，关闭遮挡弹窗，调用 `selectSession(targetSessionId)` 直接定位到收到了提醒/报告的聊天窗口！

### 5.3 UI 组件落地清单
1. **顶部标题栏/侧边栏「通知铃铛按钮 + 通知中心抽屉」（新建 `apps/desktop/src/renderer/components/notification-center.tsx`）**：
   - 带未读数字红点徽章与免打扰月亮小图标；
   - 点击展开抽屉：支持切换「全部 / 未读」、一键「全部已读」、一键「清空已读」、免打扰快捷开关；
   - 每条通知卡片展示类型图标（⏰ 提醒 / 📊 报告 / 🛡️ 待审批）、来源 Bot 名称、相对时间、摘要正文；若存在独立的 `report_session_id`（后台详细执行会话），同时提供 **「打开对话」** 与 **「查看执行详情」** 两个快捷入口！
2. **聊天流中的主动送达分割提示（`transcript-store` & `transcript-stage.tsx`）**：
   - 当 `TurnStarted` 的 `initiator === 'proactive_routine'` 时，不在右侧渲染空白用户气泡，而是在助手主动汇报气泡上方渲染一条精致的居中/左对齐胶囊徽章（如 `⏰ 定时报告送达 · 每10分钟服务巡检`），紧接着展示 Bot 的完整 Markdown 汇报内容！
3. **全局设置页新增「通知与后台运行 (Notifications & Tray)」配置卡片（`settings-modal.tsx`）**：
   - 提供四个直观开关与一个测试按钮：
     - `关闭窗口时最小化到系统托盘后台运行（Windows / macOS）`
     - `启用系统桌面通知横幅`
     - `通知提示音`
     - `免打扰模式（仅静默记录到通知中心）`
     - **「🔔 发送测试通知」按钮**：点击调用 `POST /api/notifications/test` 并立即触发一次原生系统通知 + 应用内 Toast，方便用户在 Windows 10/11 或 macOS 上当场验收效果！

---

## 6. Phase 5：必过验收测试清单（Acceptance Criteria）

完成全部阶段后，请新增以下自动化测试并验证全仓构建与 Smoke 通过：

1. **`scheduled_interval_reminder_dual_channel_delivery_e2e`（Rust 端到端测试）**：
   - `usr_alice` 登录并在与 `@boro` 的主会话 `sess_main` 中创建一个短周期 `RoutineTrigger::Interval { seconds: 1 }`（或手动调用 `/run` 模拟 10 分钟定时触发，绑定 `origin_session_id = Some(sess_main)`）；
   - `usr_alice` 同时连接 `/ws/user` 用户通知流；
   - 断言触发执行完成后：
     1. `/ws/user` 实时收到 `UserPushEvent::NotificationCreated`（`recipient_principal_id == "usr_alice"`，`target_session_id == Some(sess_main)`，`unread_count >= 1`），且此时连接 `/ws/user` 的另一员工 `usr_bob` **绝对收不到** Alice 的通知；
     2. `sess_main` 的 `rollout.jsonl` 与 `history.json` 中自动新增了 `initiator == "proactive_routine"` 的助手主动留言消息；
     3. 调用 `POST /api/notifications/{id}/read` 后 `unread_count` 准确归零。
2. **`notify_user_tool_and_approval_urgent_notification_e2e`（Rust 工具与审批通知单测）**：
   - 验证会话内调用 `notify_user({ title, body, priority: "warning" })` 成功持久化通知并推送到 `/ws/user`，且同一轮 `[Routine]` 完结时不会重复产生冗余完结通知；
   - 验证触发 `ApprovalRequired` 时自动向授权审批人投递 `priority == Urgent` 的待审批通知。
3. **`apps/desktop` 跨平台通知分流与托盘状态 Vitest 单测**：
   - 验证前后台分流逻辑：窗口未聚焦/隐藏时调用 `showNativeNotification`，窗口聚焦且正在浏览目标会话时不弹冗余系统框并自动更新已读态，开启 `doNotDisturb` 时拦截弹窗但保留通知中心记录；
   - 验证登出切换账号（`usr_bob -> usr_alice`）时，旧 `/ws/user` 连接关闭、内存通知列表清空、系统角标重置为新登录账号的真实未读数；
   - 验证 `transcript-store` 对 `initiator: 'proactive_routine'` 回合正确生成定时送达提示条与助手消息气泡（不渲染空用户气泡）。
4. **全仓测试、打包与 Electron Smoke 验证命令**：
   ```bash
   cargo test --workspace
   cd apps/desktop && npm test && npm run smoke
   ```

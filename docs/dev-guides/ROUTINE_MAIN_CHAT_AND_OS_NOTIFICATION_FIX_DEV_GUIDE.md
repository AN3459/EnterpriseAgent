# 定时任务归并主会话（移除后台会话堆积）与 macOS / Windows 系统级原生通知修复开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **解决的两个核心问题**：
> 1. **消除 `[Routine]` 会话泛滥**：定时任务执行不再向会话列表写入新建会话，彻底移除左侧栏【后台定时记录】列表并自动清理历史残留，**所有定时提醒与定期报告仅以助手消息形式整洁保留在主 Boro（或对应 Bot）的主会话中**。
> 2. **打通真正的 macOS / Windows 系统级原生通知**：修复前台抑制逻辑、macOS 未签名开发态 `UNUserNotificationCenter` 静默丢弃、以及 Windows 未注册 `AppUserModelID` 快捷方式导致系统弹窗完全不显示的三大根因，实现 **macOS 右上角系统横幅 + Windows 右下角系统通知中心弹窗** 100% 稳定触发。

---

## 一、问题根因深度诊断

### 1.1 为什么定时任务会不断新建会话并堆满【后台定时记录】？
- 在 `crates/ea-gateway/src/lib.rs` 的 `RoutineExecutor::execute_routine` 中，每次定时触发都会调用 `create_session_for_agent(Some("[Routine] ..."), ...)`，在 SQLite `sessions` 表和磁盘 `<data_dir>/sessions/` 下永久创建一个新会话（10 分钟一次的任务一天就会产生 144 个会话）。
- 同时 `apps/desktop/src/renderer/views/sidebar-pane.tsx` 专门把 `title.startsWith('[Routine]')` 渲染成了【后台定时记录】区块，且 `deliver_routine_notification` 还在消息末尾拼接了 `_View the full execution record in session sess_xxx._`。

### 1.2 为什么当前无法弹出系统层面的通知？（3 处叠加根因）
1. **前端策略直接拦截了前台窗口的系统通知**（`apps/desktop/src/renderer/notification-delivery.ts`）：
   - 原代码判断只要应用窗口处于可见聚焦状态（`foreground === true`），就只返回 `'read'`（正在看当前会话时连应用内提示都不弹！）或 `'toast'`（仅网页内浮层），**根本没有调用 `showNativeNotification` 发送系统级通知**！
2. **macOS 系统通知中心（`UNUserNotificationCenter`）对未打包 `Electron.app` 的静默丢弃**：
   - 通过 `npm start` / `npm run dev` 启动时，运行的是 `node_modules/electron/dist/Electron.app`。在 macOS Ventura / Sonoma / Sequoia 上，未签名或未在「系统设置 -> 通知」中显式授权横幅的 `Electron` 进程调用 `new Notification().show()` 会**被系统静默吞掉且不抛任何 JS 错误**。
3. **Windows 10 / 11 的 `AppUserModelID`（AUMID）强校验丢弃**：
   - `apps/desktop/src/main/index.ts` 第 31 行设置了 `app.setAppUserModelId('com.enterprise.agent.desktop')`，但未打包运行时开始菜单中不存在携带该 AUMID 的 `.lnk` 快捷方式——Windows WinRT `ToastNotificationManager` **会 100% 拒绝所有未注册开始菜单快捷方式 AUMID 的系统通知**！

---

## 二、Phase 1：定时任务统一归入主会话，彻底移除 `[Routine]` 会话堆积（`ea-gateway` + `ea-core` + `apps/desktop`）

### 2.1 后端瞬态无痕执行 + 直接投递主 Boro 会话（`crates/ea-gateway/src/lib.rs`）

1. **瞬态内部执行器命名（`rtw_<uuid>`）与自动垃圾回收**：
   - 修改 `RoutineExecutor::execute_routine`（`crates/ea-gateway/src/lib.rs` 约第 876 行）：
     - 将临时执行会话 ID 生成规则改为内部前缀 `let exec_session_id = format!("rtw_{}", &Uuid::new_v4().to_string()[..12]);`（需要在 `create_session_for_agent` 或新增内部辅助方法 `create_ephemeral_routine_runner` 中指定 `rtw_` 前缀，且不计入普通用户会话列表）。
     - 在 `can_read_session` / `list_sessions`（`routes_ext.rs`）中，像过滤群聊内部 worker `gw_*` 一样，**一律过滤掉 `meta.session_id.starts_with("rtw_") || meta.title.starts_with("[Routine]")`**，保证 `GET /api/sessions` 永远干干净净，只返回用户真正的主对话！
     - **注意兼容已有 Webhook 单测**（`crates/ea-gateway/src/lib.rs` 第 2029 行 `POST /api/webhooks/{id}` 会用返回的 `session_id` 连 `/ws` 读取 `TurnCompleted`）：
       - 允许管理员 Token 通过 `/ws?session_id=rtw_...` 订阅该瞬态执行流；
       - 在定时任务 `TurnCompleted` 并完成向主会话投递后，延迟 **5 秒**自动执行清理：从 `self.sessions` 移除 `rtw_*`，从 `self.session_store` 删除元数据，并 `std::fs::remove_dir_all(self.data_dir.join("sessions").join(&sid))` 彻底删除临时目录！这样既 100% 兼容现有 Webhook 测试，又保证成千上万次定时任务**零会话残留、零磁盘膨胀**！

2. **消息与跳转目标 100% 锚定主会话（`deliver_routine_notification` & `notify_sink`）**：
   - 在 `deliver_routine_notification`（`crates/ea-gateway/src/lib.rs` 约第 981 行）中：
     - 目标主会话 `target_sid` 查找优先级：
       1. `routine.origin_session_id`（若该主会话仍存在且非 `rtw_*` / `[Routine]*`）；
       2. 该用户在 `routine.agent_id`（默认个人主 Boro）下的主连续对话会话；
       3. 若用户清空过所有会话，自动为其创建一个干净的主对话（标题为 `agent.name`，如 `"Boro · 波拉桑"`，**绝不使用 `Proactive · ...` 或 `[Routine] ...` 标题**！）。
     - **移除小尾巴提示**：去掉消息正文末尾的 `"_View the full execution record in session `...`._"`，完整保留助手整理的报告正文（上限放宽至 `12_000` 字符），通过 `handle.deliver_proactive_assistant_message(&routine.name, &body, speaker, None)` 直接写入主 Boro 会话的聊天流与 `history.json`！
     - 广播 `state.notify_agent_state_changed(routine.agent_id.as_deref().unwrap_or("*"), &["routines"])`（不再产生多余的新会话）。
   - **修复工具内主动调 `notify_user` 时的跳转会话 ID**：
     - 当 `rtw_*` 瞬态任务内部的模型主动调用了 `notify_user` 工具时，`notify_sink`（`crates/ea-gateway/src/notifications.rs`）检测到 `req.session_id.starts_with("rtw_")`，自动将通知记录的 `target_session_id` 解析并替换为上述**用户主 Boro 会话 ID**！确保点击系统通知时永远跳回主 Boro 聊天框。

3. **启动时自动清理历史遗留的 `[Routine]` 会话**：
   - 在 `GatewayState::initialize` 中新增 `purge_legacy_routine_sessions(&session_store, &data_dir)`：
     - 扫描 `session_store.list()` 中所有 `meta.title.starts_with("[Routine]") || meta.session_id.starts_with("rtw_")` 的旧记录，从 SQLite `sessions` 表和 `<data_dir>/sessions/<id>` 目录一并清理干净，用户升级重启后历史堆积立即清零！

### 2.2 前端移除【后台定时记录】侧边栏区块并优化主会话定时卡片展示（`apps/desktop`）

1. 修改 `apps/desktop/src/renderer/views/sidebar-pane.tsx`：
   - 删除 `routineSessions` 计算逻辑（第 95–101 行）以及底部 `/* Background Routine Runs */` 整个渲染区块（第 485–511 行）。
2. 检查主会话中 `initiator === 'proactive_routine'` 消息渲染（`transcript-stage.tsx`）：
   - 确保定时任务投递到主 Boro 会话的消息不渲染空白的右侧用户提问气泡，仅在左侧展示带有精致 `⏰ 定时汇报 · <任务名称>` 胶囊标题的 Boro 助手消息卡片，上下文浑然一体，用户可直接在下方继续追问 Boro！

---

## 三、Phase 2：真正跨平台可靠的系统级通知（macOS + Windows 10/11，开发态与打包态通吃）

### 3.1 修正前端分发策略：提醒、定时报告与审批一律触发系统级通知

修改文件：`apps/desktop/src/renderer/notification-delivery.ts` 与 `apps/desktop/src/renderer/app-runtime/index.ts`

1. 将决策函数升级为返回结构化动作（允许**同时**触发系统级通知 + 应用内处理）：
   ```ts
   export interface NotificationDeliveryPlan {
     sendNativeOsNotification: boolean;
     showInAppToast: boolean;
     autoMarkReadInActiveChat: boolean;
   }

   export function planNotificationDelivery(input: {
     kind: string; // 'reminder' | 'routine_report' | 'approval_required' | 'turn_completed' | 'system'
     isVisible: boolean;
     isFocused: boolean;
     activeSessionId: string | null;
     targetSessionId?: string | null;
     doNotDisturb: boolean;
     desktopNotifications: boolean;
   }): NotificationDeliveryPlan {
     if (input.doNotDisturb) {
       return {
         sendNativeOsNotification: false,
         showInAppToast: false,
         autoMarkReadInActiveChat: false,
       };
     }
     const foreground = input.isVisible && input.isFocused;
     const sameActiveChat = Boolean(
       foreground && input.targetSessionId && input.activeSessionId === input.targetSessionId,
     );
     // 定时提醒、定期报告、高危审批、系统通知：即使窗口在前台，只要开启了桌面通知，一律弹出操作系统级通知横幅 + 系统提示音！
     const alwaysSystemLevel =
       input.kind === 'reminder' ||
       input.kind === 'routine_report' ||
       input.kind === 'approval_required' ||
       input.kind === 'system';

     return {
       sendNativeOsNotification:
         input.desktopNotifications && (!foreground || alwaysSystemLevel),
       showInAppToast: foreground && !sameActiveChat,
       autoMarkReadInActiveChat: sameActiveChat && input.kind === 'turn_completed',
     };
   }
   ```
   > 保留原 `decideNotificationDelivery` 导出兼容旧单测，或同步升级单测以覆盖新的 `planNotificationDelivery`！

### 3.2 Windows 10 / 11 系统级通知根治：自动注册开始菜单 AUMID 快捷方式 + 托盘气泡兜底

修改文件：`apps/desktop/src/main/index.ts` 与 `apps/desktop/src/main/tray-and-notifications.ts`

1. **在 `apps/desktop/src/main/index.ts` 启动时修复 Windows AUMID 注册陷阱**：
   ```ts
   import fs from 'node:fs';
   import { BrowserWindow, app, ipcMain, shell } from 'electron';

   function ensureWindowsNotificationAumid(desktopRootPath: string): void {
     if (process.platform !== 'win32') return;
     if (app.isPackaged) {
       app.setAppUserModelId(APP_USER_MODEL_ID);
       return;
     }
     // 开发态 / 未打包态：Windows 10/11 要求开始菜单存在携带相同 AppUserModelID 的 .lnk 快捷方式，否则 WinRT Toast 会被系统静默丢弃！
     try {
       const startMenuPrograms = path.join(
         app.getPath('appData'),
         'Microsoft',
         'Windows',
         'Start Menu',
         'Programs',
       );
       fs.mkdirSync(startMenuPrograms, { recursive: true });
       const lnkPath = path.join(startMenuPrograms, 'EnterpriseAgent.lnk');
       const ok = shell.writeShortcutLink(lnkPath, 'create', {
         target: process.execPath,
         args: `"${desktopRootPath}"`,
         cwd: desktopRootPath,
         description: 'EnterpriseAgent AI Workspace',
         appUserModelId: APP_USER_MODEL_ID,
       });
       app.setAppUserModelId(ok ? APP_USER_MODEL_ID : process.execPath);
     } catch {
       app.setAppUserModelId(process.execPath);
     }
   }
   ```
   在 `app.whenReady()` 后立即调用 `ensureWindowsNotificationAumid(desktopRoot)`，并在 `app.setName('EnterpriseAgent')` 统一设置应用名。

2. **在 `SystemTrayController`（`tray-and-notifications.ts`）中增加 Windows `displayBalloon` 系统托盘原生弹窗双保险**：
   - 在 `this.#tray` 初始化时绑定 `balloon-click` 事件（点击右下角系统通知气泡立即唤醒窗口并跳转到对应主会话）：
     ```ts
     this.#tray.on('balloon-click', () => {
       this.#showWindow();
       if (this.#lastClickedTarget) {
         this.#emit('notification-clicked', this.#lastClickedTarget);
       }
     });
     ```
   - 在 `dispatch(input)` 中：调用 Electron `new Notification(...)` 并监听 `show` 与 `failed` 事件；若在 Windows 上 `400ms` 内未触发 `show`（或触发了 `failed`），立即自动调用 `this.#tray?.displayBalloon({ iconType: input.priority === 'urgent' ? 'warning' : 'info', title: input.title, content: input.body, noSound: !settings.notificationSound })`，确保在任何 Windows 10/11 环境下 100% 弹出右下角系统级通知！

### 3.3 macOS 系统级通知根治：Electron `UNUserNotificationCenter` + 原生 `osascript` 自动无重兜底

修改文件：`apps/desktop/src/main/tray-and-notifications.ts`

1. **双通道无重复守护机制（`dispatchMacNativeNotification`）**：
   - 先尝试标准 `new Notification({ title: input.title, subtitle: 'EnterpriseAgent', body: input.body, silent: !settings.notificationSound })`：
     - 监听 `notification.on('show', () => { shownByElectron = true; })`；
     - 监听 `notification.on('click', ...)` 唤醒窗口并路由会话。
   - 同时设置 `350ms` 检测器（针对 `process.platform === 'darwin'`）：
     - 如果应用已签名授权，Electron 会在 `<50ms` 内触发 `'show'`（`shownByElectron = true`），直接结束，绝不重复弹窗；
     - 如果处于 `npm start` / `npm run dev` 未签名开发态或 `Electron.app` 被 macOS 静默拦截（`350ms` 后 `shownByElectron === false`），**自动调用 macOS 系统原生 `/usr/bin/osascript` 弹出系统右上角通知横幅与清脆的 `Glass` 提示音**！
   - **安全无注入的 `execFile` 实现（严禁拼接字符串进脚本源码）**：
     ```ts
     import { execFile } from 'node:child_process';

     const MAC_NOTIFY_APPLESCRIPT = [
       'on run argv',
       '  set notifTitle to item 1 of argv',
       '  set notifBody to item 2 of argv',
       '  set withSound to item 3 of argv',
       '  if withSound is "1" then',
       '    display notification notifBody with title "EnterpriseAgent" subtitle notifTitle sound name "Glass"',
       '  else',
       '    display notification notifBody with title "EnterpriseAgent" subtitle notifTitle',
       '  end if',
       'end run',
     ].join('\n');

     function fallbackMacOsNotification(title: string, body: string, sound: boolean): Promise<boolean> {
       return new Promise((resolve) => {
         execFile(
           '/usr/bin/osascript',
           [
             '-e',
             MAC_NOTIFY_APPLESCRIPT,
             title.slice(0, 120),
             body.slice(0, 300),
             sound ? '1' : '0',
           ],
           { timeout: 4000 },
           (err) => resolve(!err),
         );
       });
     }
     ```
   - 同时保留 `app.dock?.bounce(input.priority === 'urgent' ? 'critical' : 'informational')` 图标跳动提醒与 Dock 红点角标 `app.dock?.setBadge(...)`。

### 3.4 新增「打开操作系统通知权限设置」快捷入口与主进程窗口保活修复

1. **macOS 关闭窗口不销毁后台通知通道**（`apps/desktop/src/main/index.ts`）：
   - 检查 `win.on('close')`（第 197 行）：当前只要 `minimizeToTray` 为 `true`（默认开启），点关闭按钮会执行 `win.hide()` 驻留托盘与后台，保证定时任务到点时能随时弹出系统级通知；同时补充当 `mainWindow === null`（例如用户关掉了最小化到托盘开关但应用仍在 macOS Dock 运行）时，收到通知点击可自动调用 `createMainWindow()` 恢复窗口。
2. **在设置页「通知设置 (`settings-modal.tsx` -> `notifications`)」中增加系统级诊断与一键跳转系统权限页**：
   - 新增 IPC 方法 `openSystemNotificationSettings`：
     - macOS 调用：`shell.openExternal('x-apple.systempreferences:com.apple.Notifications-Settings.extension')`
     - Windows 调用：`shell.openExternal('ms-settings:notifications')`
   - 点击「发送测试通知」按钮时，直接返回 `{ deliveredVia: 'electron' | 'macos_osascript' | 'win_balloon' | 'blocked' }` 并在界面显示明确反馈（例如：`已发送系统级通知（通道：macOS 原生通知中心）`；若用户在系统设置中开启了“专注模式/勿扰模式”，提示检查系统右上角专注模式开关）。

---

## 四、Phase 3：自动化验收测试清单

### 4.1 后端测试更新与新增（`crates/ea-gateway/tests/notifications.rs`）

1. **`routine_runs_do_not_pollute_session_list_and_only_record_in_main_boro_session_e2e`**：
   - 用户 Alice 创建主 Boro 会话 `main_sid`；
   - 连续触发某定时任务运行 **3 次**；
   - 调用 `GET /api/sessions`（带 Alice 身份）：
     - **断言返回的会话列表中只有 1 个会话（即 `main_sid`），完全不存在任何 `[Routine]` 或 `rtw_` 会话**！
   - 读取 `main_sid` 的 `rollout.jsonl` 与 `history.json`：
     - **断言 3 次定时提醒/报告均已整洁写入 `main_sid` 主会话记录中**，且正文中不含 `View the full execution record in session` 字样！
   - 等待清理窗口过后，断言 `<data_dir>/sessions/` 下不存在残留的 `rtw_*` 临时目录。

2. **历史清理验证 `legacy_routine_sessions_are_purged_on_gateway_init`**：
   - 在 SQLite `sessions` 表预置 2 条旧版 `[Routine] Daily Report` 会话与 1 条正常主会话，重新 `GatewayState::initialize` 后，断言仅保留正常主会话，旧 `[Routine]` 会话已被自动清除。

### 4.2 前端单测更新与新增（`apps/desktop`）

1. 更新/新增 `notification-delivery.test.ts`：
   - 验证当窗口处于前台聚焦且正在浏览主 Boro 会话时，`kind === 'reminder'`、`'routine_report'`、`'approval_required'` 依然返回 `sendNativeOsNotification === true`（触发真正的系统级通知），而普通对话 `kind === 'turn_completed'` 在当前会话前台时静默已读不打扰。
2. 新增 `tray-and-notifications.test.ts` & `sidebar-no-routine-clutter.test.tsx`：
   - 验证 `SidebarPane` 不再渲染【后台定时记录】区块；
   - 验证 macOS 下当 Electron `Notification` 未触发 `show` 事件时，自动回退调用 `/usr/bin/osascript` 且参数通过 `argv` 数组安全传递；当触发了 `show` 事件时不会重复调用 `osascript`。

---

## 五、执行验收命令

```bash
# 1. Rust 全工作区测试（验证定时任务仅写入主会话、零 [Routine] 会话残留且兼容已有 Webhook 测试）
cargo test --workspace

# 2. Desktop 前端单测、类型检查与构建校验
cd apps/desktop
npm test
npm run build
```

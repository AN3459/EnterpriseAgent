# 管理台员工资料编辑、`MEMORY.md` 占位摘要污染与系统通知多语言修复增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **文档位置约定**：遵守 [AGENTS.md](../../AGENTS.md) 与 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)，本指南存放于 `docs/dev-guides/`。
> **背景与根因复盘**：基于全量代码审查识别出的 3 项真实功能/交互与规范问题，供独立会话按步骤一次性闭环修复并通过全量回归验证。

---

## 一、待修复问题清单与根因定位

### 问题 1：系统管理台「资料」按钮为空操作，且无法修改已有员工邮箱（阻塞个人 Boro 绑定真实企业 Outlook）

1. **前端管理台空操作（`apps/desktop/src/renderer/views/modals/admin-console-panel.tsx:430-446`）**：
   - 用户卡片上的「资料」（`adminConsole.adminProfile`）按钮点击后没有展开任何编辑表单，而是直接将未修改的 `display_name`、`department`、`role_title` 原样发回 `runtime.mainRpc.patchUserRoleAndProfile(...)`，属于无效空操作。
   - 同时，同一卡片权限面板底部的「取消」按钮（第 548 行）误用了 `{t('adminConsole.adminMember')}`（显示为“普通成员”而非“取消”）。
2. **与个人 Boro Outlook 校验联动导致的投产阻塞**：
   - 个人 Boro 绑定 Outlook 时，`crates/ea-gateway/src/connector_routes.rs:170-177` 强制传入 `expected_email: Some(caller.email)`，`crates/ea-mcp/src/lib.rs:91-95` 与 `501-509` 校验微软 Graph 返回的真实邮箱必须与员工目录 `caller.email` 一致（防止跨员工冒用邮箱）。
   - 系统初始化预置账号（`E1001` Alice、`E1002` Carol、`E1003` Bob，见 `crates/ea-gateway/src/agents.rs:21-57`）默认邮箱为 `*@enterprise.local`。由于 UI 既不支持管理员编辑存量员工邮箱，也不支持员工在「设置 -> 账号」更新本人企业邮箱，导致存量员工无法绑定真实 Microsoft 365 邮箱。
   - 注：后端 `PATCH /api/admin/users/{id}/role`（`crates/ea-gateway/src/admin_routes.rs:169-227`）与桌面端 RPC 契约 `patchUserRoleAndProfile`（`apps/desktop/src/shared/desktop-contracts/account.ts:63-72`）**已具备** `email`、`display_name`、`department`、`role_title`、`location` 字段支持，仅差邮箱唯一性校验、员工本人自助更新接口与前端表单闭环。

### 问题 2：首次编辑空 `MEMORY.md` 时，默认占位提示词被当作正式摘要持久化

1. **渲染侧注入中文占位提示（`crates/ea-gateway/src/soul_memory_docs.rs:119-128`）**：
   - 当 `summary.prose` 为空时，`render_memory_markdown` 在 `## Summary` 段落输出默认提示文案（群 Boro 为 `"暂无沉淀记忆。群聊 Boro 会随群内讨论自动演进记忆。"`，其余统一输出 `"暂无沉淀记忆。Team Bot 仅记录管理员指导内容。"`——连个人 Boro 也误用了 Team Bot 提示语）。
2. **解析与落库侧未剔除占位提示（`soul_memory_docs.rs:300-333` & `crates/ea-extensions/src/memory.rs:635-640`）**：
   - 管理员打开初始为空的 `MEMORY.md`，直接在 `## Standing Directives` 下新增 `- [rule] ...` 条目而未手动删除 `## Summary` 下的占位句子时，`parse_memory_markdown` 会将该占位句子作为非空 `summary` 返回；
   - `MemoryStore::sync_agent_memory_markdown` 判断 `!summary_prose.trim().is_empty()`，直接将 `"暂无沉淀记忆。..."` 作为正式 `TeamContextSummary` 写入 `agent_memory_summaries` 表并注入后续对话的 `<active_memory>`，既污染上下文又跳过了 `render_deterministic_summary` 自动摘要生成。

### 问题 3：后端落库系统通知与原生系统通知未完整按客户端 Locale 本地化

1. **规范要求**：`DEVELOPMENT_CONVENTIONS.md` 第 2 节第 4 条要求“后端产生但由 UI 展示的系统文案，必须按客户端 locale 生成，或在渲染层按通知类型做本地化映射”。
2. **现状缺口**：
   - `apps/desktop/src/renderer/components/notification-center.tsx:17-50` 的 `displayTitle` / `displayBody` 仅映射了 `Reminder: `、`Report: `、`Approval required: `、`Task completed` 与 `connector_approval_required`；
   - 以下后端通知仍为单语种硬编码直出，切换 `en-US` / `ja-JP` 时不会随界面语言切换：
     - `crates/ea-gateway/src/admin_routes.rs:230-241`：`"账号权限已更新"` / `"系统管理员已将你的系统角色调整为：..."`
     - `crates/ea-gateway/src/admin_routes.rs:357-368`：`"已将你加入群聊「...」"` / `"系统管理员已将你加入该群聊，可进入群内查看历史并参与协作。"`
     - `crates/ea-gateway/src/routes_ext.rs:1847-1858`：`"{caller} 邀请你加入群聊「{group}」"`
     - `crates/ea-gateway/src/routes_ext.rs:2049-2060`：`"已加入群组：{group}"` / `"你已被加入该群组，可进入群聊查看历史并参与协作。"`
     - `crates/ea-gateway/src/lib.rs:1120`：`"Routine **{name}** finished with status \`{status}\`."`
     - `crates/ea-gateway/src/notifications.rs:302`：`"Approval \`{id}\` is waiting for your decision."`
   - 此外，`apps/desktop/src/renderer/app-runtime/index.ts:1695-1707` 触发操作系统级原生通知 `showNativeNotification` 时仅转换了 `connector_approval_required`，未复用统一的标题/正文本地化映射函数。

---

## 二、具体代码修改方案

### 2.1 修复问题 1：补齐管理台员工资料编辑 + 员工自助邮箱更新闭环

#### 2.1.1 后端邮箱规范化、唯一性校验与本人资料自助接口

1. **邮箱校验辅助函数（`crates/ea-gateway/src/admin_routes.rs` 或公共模块）**：
   - 编写统一的 `validate_and_check_unique_email(principals: &[PrincipalRecord], current_id: &str, raw_email: &str) -> Result<String, (StatusCode, String)>`：
     - `trim()` 后若非空，必须包含 `@` 且不含空白字符（否则返回 `400 Bad Request`）；
     - 检查 `principals` 中是否存在 `p.id != current_id && !trimmed.is_empty() && p.email.eq_ignore_ascii_case(trimmed)`，若冲突返回 `409 Conflict`（`"Email is already bound to another employee"`），从根源杜绝员工 A 将自己邮箱改成员工 B 的邮箱来绕过个人 Outlook 绑定校验。
2. **增强管理员更新接口 `patch_user_role`（`crates/ea-gateway/src/admin_routes.rs:187-245`）**：
   - 对 `req.email` 调用 `validate_and_check_unique_email` 后再赋值 `target.email`；
   - 对 `display_name`、`role_title`、`department`、`location` 做 `trim()`（其中 `display_name` 非空时才更新，空白报错 `400`）；
   - 更新成功后调用 `state.notify_permissions_updated(&target.id, "profile_updated")`，使目标员工在线客户端立即刷新 `authSession.principal`（含最新 `email`）。
3. **新增员工本人邮箱/基础资料自助更新路由（`crates/ea-gateway/src/routes_ext.rs` & `crates/ea-gateway/src/lib.rs`）**：
   - 新增 `PATCH /api/auth/me/profile`（由 `resolve_caller_principal` 鉴权，普通成员亦可更新本人邮箱与展示信息，**不可**修改 `system_role`）：
     ```rust
     #[derive(Deserialize)]
     pub struct PatchMyProfileRequest {
         pub email: Option<String>,
         pub display_name: Option<String>,
         pub location: Option<String>,
     }
     ```
   - 同样走 `validate_and_check_unique_email` 唯一性校验，落库后调用 `state.notify_permissions_updated(&caller.id, "profile_updated")` 并返回更新后的 `PrincipalRecord`。
   - 注：**保持** `connector_routes.rs:170-177` 个人 Boro Outlook 的 `expected_email: Some(caller.email)` 严格校验逻辑不变，确保现有安全回归测试 `crates/ea-gateway/tests/bot_outlook_gitea_and_mcp.rs` 100% 兼容。

#### 2.1.2 桌面端 RPC 与前端交互闭环

1. **RPC 契约与 IPC 转发**：
   - 在 `apps/desktop/src/shared/desktop-contracts/account.ts` 新增：
     ```ts
     updateMyProfile: rpcMethod<PrincipalRecord>().args({
       email: rpcOptional(rpcString()),
       display_name: rpcOptional(rpcString()),
       location: rpcOptional(rpcString()),
     }),
     ```
   - 在 `apps/desktop/src/main/ipc-handlers/account.ts` 实现 `updateMyProfile: async (body) => http.patch<PrincipalRecord>('/api/auth/me/profile', body)`。
2. **修复管理台「资料」内联编辑面板（`apps/desktop/src/renderer/views/modals/admin-console-panel.tsx`）**：
   - 新增状态 `editingProfileUserId: string | null` 与 `profileDraft: { display_name: string; email: string; department: string; role_title: string; location: string } | null`；
   - 点击用户卡片上的「资料」（`data-testid={`admin-profile-${user.principal.id}`}`）按钮时：
     - 切换展开该用户的内联资料编辑表单（关闭同卡片的 `editingUserId` 权限面板以避免双面板堆叠），预填当前 `user.principal` 的 `display_name`、`email`、`department`、`role_title`、`location`；
   - 点击保存（`data-testid="admin-profile-save"`）时调用 `runtime.mainRpc.patchUserRoleAndProfile({ userId: user.principal.id, ...profileDraft })`，成功后执行 `await load()` 与 `await runtime.refreshAuthAndCatalog()`，折叠编辑面板并显示保存成功提示；
   - **顺手修复第 548 行文案 Bug**：将权限分配面板底部取消按钮的 `{t('adminConsole.adminMember')}` 修正为 `{t('common.cancel')}`。
3. **支持员工在「设置 -> 账号」直接修改本人企业邮箱（`apps/desktop/src/renderer/views/modals/settings-modal.tsx:339-362`）**：
   - 在 `section === 'account'` 的邮箱卡片处提供内联编辑输入框与保存按钮（`data-testid="account-email-input"` / `data-testid="account-email-save"`）；
   - 当检测到 `currentPrincipal.email` 为空或以 `@enterprise.local` 结尾时，显示温和提示（三语国际化配置），引导用户在绑定个人 Boro Outlook 前先填入真实企业邮箱；保存后调用 `runtime.refreshAuthAndCatalog()` 即时刷新当前会话 `authSession.principal.email`。

---

### 2.2 修复问题 2：剔除 `MEMORY.md` 空白占位提示词并保证往返幂等

1. **统一定义占位常量与识别函数（`crates/ea-gateway/src/soul_memory_docs.rs`）**：
   ```rust
   pub const EMPTY_MEMORY_SUMMARY_GROUP: &str = "暂无沉淀记忆。群聊 Boro 会随群内讨论自动演进记忆。";
   pub const EMPTY_MEMORY_SUMMARY_TEAM: &str = "暂无沉淀记忆。Team Bot 仅记录管理员指导内容。";
   pub const EMPTY_MEMORY_SUMMARY_PERSONAL: &str = "暂无沉淀记忆。私人助手会在协作中记录你的长期偏好与事实。";
   pub const EMPTY_DIRECTIVES_HINT: &str = "暂无长期指令。";
   pub const EMPTY_FACTS_HINT: &str = "暂无学习事实。";

   fn is_placeholder_summary(text: &str) -> bool {
       let trimmed = text.trim();
       trimmed.is_empty()
           || matches!(
               trimmed,
               EMPTY_MEMORY_SUMMARY_GROUP
                   | EMPTY_MEMORY_SUMMARY_TEAM
                   | EMPTY_MEMORY_SUMMARY_PERSONAL
           )
   }
   ```
2. **修正 `render_memory_markdown`（`soul_memory_docs.rs:119-128`）**：
   - 按 `AgentKind::Group` / `AgentKind::TeamBot` / `AgentKind::Personal` 分别选用上述三个准确的 `empty_hint`（修复原先个人 Boro 误显示 `"Team Bot 仅记录管理员指导内容"` 的问题）；
   - 同时检查数据库中若因历史编辑已误存入上述占位字符串（`is_placeholder_summary(&summary.prose)`），视为无有效摘要，统一按空态处理。
3. **修正 `parse_memory_markdown`（`soul_memory_docs.rs:300-333`）**：
   - 提取 `Summary` / `摘要` 段落后，若 `is_placeholder_summary(&summary)` 为 `true`，将 `summary` 置为空字符串 `String::new()`；
   - 在第 322–331 行 `entries.is_empty()` 分支中：若全文包含 `# MEMORY.md` 标准标题结构且除标题外仅含占位提示（`EMPTY_DIRECTIVES_HINT` / `EMPTY_FACTS_HINT` / 空白），返回 `(String::new(), Vec::new())`，绝不把整个 Markdown 骨架原文塞进 `summary`！
4. **修正 `MemoryStore::sync_agent_memory_markdown`（`crates/ea-extensions/src/memory.rs:635-640`）**：
   - 当 `summary_prose.trim().is_empty()` 时：
     - 若 `entries.is_empty()`：直接将 `prose` 存为 `""`（空字符串），保持空记忆干净状态；
     - 若 `!entries.is_empty()`：调用 `self.render_deterministic_summary(agent_id)?` 自动根据新录入的 `Standing Directives` 与 `Learned Facts` 生成结构化摘要！

---

### 2.3 修复问题 3：统一通知渲染与系统原生通知的三语本地化映射

遵循 `DEVELOPMENT_CONVENTIONS.md` §2.4（“在渲染层按通知类型做本地化映射”）且保持向后兼容历史通知记录：

1. **抽取共享通知文案本地化模块 `apps/desktop/src/shared/i18n/notification-copy.ts`**：
   - 导出纯函数 `formatLocalizedNotification(notification: { kind: string; title: string; body: string }, t: TranslateFn): { title: string; body: string }`；
   - 将原 `notification-center.tsx` 中的 `displayTitle` / `displayBody` 迁入该函数，并补齐以下全部后端系统通知模板的模式匹配与参数提取（兼容中英文落库原文）：
     - **角色变更通知**（匹配 `title === '账号权限已更新'`）：
       - 标题映射为 `t('notifications.systemRoleUpdatedTitle')`
       - 正文提取角色名（`系统管理员` / `虚拟员工管理员` / `普通成员` 或 `system_admin` / `team_bot_admin` / `member`），映射为 `t('notifications.systemRoleUpdatedBody', { role: localizedRole })`
     - **管理员拉人入群通知**（匹配 `已将你加入群聊「(.+)」`）：
       - 标题映射为 `t('notifications.adminAddedToGroupTitle', { group })`
       - 正文映射为 `t('notifications.adminAddedToGroupBody')`
     - **成员建群邀请通知**（匹配 `(.+) 邀请你加入群聊「(.+)」`）：
       - 标题映射为 `t('notifications.invitedToGroupTitle', { inviter, group })`
     - **群成员变更入群通知**（匹配 `已加入群组：(.+)`）：
       - 标题映射为 `t('notifications.addedToGroupTitle', { group })`
       - 正文映射为 `t('notifications.addedToGroupBody')`
     - **定时任务无文本输出兜底正文**（匹配 `^Routine \*\*(.+)\*\* finished with status \`(.+)\`\.$`）：
       - 正文映射为 `t('notifications.routineFinishedBody', { name, status })`
     - **审批等待默认兜底正文**（匹配 `^Approval \`(.+)\` is waiting for your decision\.$`）：
       - 正文映射为 `t('notifications.approvalWaitingBody', { id })`
2. **三语词典同步补齐（`zh-CN` / `en-US` / `ja-JP`）**：
   - 在 `apps/desktop/src/shared/i18n/messages/zh-CN.ts`、`en-US.ts`、`ja-JP.ts` 中同步新增上述 `notifications.*` 词条及管理台/账号页邮箱编辑相关词条；
   - 严禁在 UI 文案中使用任何 Emoji（遵守 `DEVELOPMENT_CONVENTIONS.md` §2.6），并确保 `{group}`、`{inviter}`、`{role}`、`{name}`、`{status}`、`{id}` 占位符在三语中 100% 对齐。
3. **打通应用内通知中心、Toast 与 OS 原生通知（两处统一调用）**：
   - `apps/desktop/src/renderer/components/notification-center.tsx`：抽屉列表与右上角 Toast 统一使用 `formatLocalizedNotification(item, t)`；
   - `apps/desktop/src/renderer/app-runtime/index.ts:1694-1725`：`showNativeNotification` 发送 macOS / Windows 系统级通知前，同样调用 `formatLocalizedNotification(notification, t)` 生成本地化后的 `title` 与 `body`，实现应用内与系统通知栏语言完全一致。

---

## 三、自动化回归与验收测试要求

1. **Rust 后端测试**：
   - 在 `crates/ea-gateway/tests/admin_console_and_rbac.rs` 新增用例：
     - 验证管理员调用 `PATCH /api/admin/users/usr_bob/role` 修改 `email`、`department`、`location` 成功并触发 `PermissionsUpdated`；
     - 验证员工调用 `PATCH /api/auth/me/profile` 可将本人占位邮箱 `bob@enterprise.local` 更新为 `bob.wu@company.com`，且尝试改成他人已占用的 `alice@enterprise.local` 时返回 `409 Conflict`。
   - 在 `crates/ea-gateway/tests/group_boro_and_brain_docs.rs` 新增用例：
     - 获取新创建的空 Team Bot 的 `GET /api/agents/{id}/docs/memory`（含默认 `"暂无沉淀记忆..."` 占位文案）；
     - 不删除 `## Summary` 占位文字，仅将 `## Standing Directives` 下的 `"暂无长期指令。"` 替换为 `- [code_style] 统一使用 Rust 2024` 后 `PUT /api/agents/{id}/docs/memory`；
     - 断言保存后的 `TeamContextSummary.prose` **不包含** `"暂无沉淀记忆"`，而是自动生成的包含 `code_style` 的有效确定性摘要；再次清空所有条目保存后，`entry_count == 0` 且不会残留伪造摘要。
2. **Desktop 前端单测与组件测试**：
   - 在 `apps/desktop/tools/test-unit.mjs` 新增 `formatLocalizedNotification` 三语（`zh-CN` / `en-US` / `ja-JP`）断言，覆盖角色变更、拉人入群、建群邀请、定时任务状态兜底、审批等待兜底及原有提醒/报告类型；同时确保三语词典 key 与 `{placeholder}` 完整性测试通过。
   - 在 `apps/desktop/src/renderer/__tests__/` 新增或扩展管理台组件测试：
     - 点击用户卡片「资料」按钮展开内联编辑表单，修改邮箱为 `alice.real@company.com` 并点击保存，断言 `patchUserRoleAndProfile` 收到 `{ userId: 'usr_alice', email: 'alice.real@company.com', ... }`；
     - 断言权限面板取消按钮文案为本地化的“取消 / Cancel / キャンセル”。

---

## 四、执行验收命令

```bash
cargo test --workspace
cd apps/desktop && npm test
```

全部通过后按 [AGENTS.md](../../AGENTS.md) 约定提交变更并推送至当前分支对应远端。

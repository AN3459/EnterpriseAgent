# 创建群聊支持添加系统人类用户（修复 `NewConversationStage` 入口断层）增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **问题定性与根因复盘（文档遗漏 + 历史入口切换断层）**：
> 1. **代码现状断层**：仓库中原本有弹窗组件 `apps/desktop/src/renderer/views/modals/create-group-modal.tsx`（第 157–179 行写有人类成员选择 `state.principals`），但后来侧边栏「群聊 `+`」按钮（`sidebar-pane.tsx:355`）和左上角「新建对话」统一改为了打开内联 `To:` 页面 **`apps/desktop/src/renderer/views/new-conversation-stage.tsx`**，导致旧弹窗入口悬空。
> 2. **`NewConversationStage` 与 `AppRuntime` 的三处实现缺陷**：
>    - `new-conversation-stage.tsx:47` 只加载了 `selectableBots`（虚拟员工），**完全没有渲染 `state.principals`（系统中的人类用户）**；
>    - `new-conversation-stage.tsx:135` 写死了 `const isCreatingGroup = selectedBots.length >= 2`，导致**“1 个 Bot（如 Boro）+ 多个真实同事”**这种最常见的群聊组合无法进入建群模式；
>    - `app-runtime/index.ts:1295` 的 `launchConversationFromComposer` 写死了 `human_member_ids: [state.activePrincipalId]`，丢弃了其他人类成员。
> 3. **前序文档遗漏**：上一份 `SYSTEM_ADMIN_CONSOLE_AND_RBAC_DEV_GUIDE.md` 只补齐了**“群创建之后在右侧详情栏拉人”**和**“系统管理台拉人”**，漏掉了对创建入口 `NewConversationStage` 的改造说明。本指南专门彻底补齐创建群聊时的选人闭环。

---

## 一、目标交互效果

1. 点击左侧栏顶部「新建对话」图标，或点击「群聊」右侧的 **`+` 号**（进入 `NewConversationStage`）：
   - 若从「群聊 `+`」进入，直接激活**新建群聊模式**（自动预选群聊 `@boro` 作为默认群助手，可随时增删替换为任意 Team Bot）。
2. 在 `To:` 搜索框及下方候选列表中，同时清晰展示两类可选成员（支持按姓名、工号、部门、邮箱、`@handle` 统一实时检索）：
   - **团队成员（真实人类用户 `state.principals`）**：展示系统中所有已注册员工（自动标记本人为“创建者·默认在群”），点击即可加入 `To:` 收件人胶囊；
   - **虚拟员工与助手（Bots）**：展示 `@boro` 与所有可见 Team Bot。
3. **建群触发条件全面覆盖真实场景**：
   - 选了 **≥ 2 个 Bot**（多专员协作群）；
   - 或选了 **≥ 1 个人类同事 + ≥ 1 个 Bot**（如 `Alice + Bob + @boro`，标准多人协作群）；
   - 或只选了 **≥ 1 个人类同事（尚未选 Bot）**：自动补入群专属 `@boro` 席位（提示“已自动加入群助手 @boro”），一键即可创建多人+Boro 群聊！
4. 创建成功后：
   - 全部选中的人类用户 ID 完整写入 `AgentProfile.human_member_ids`；
   - 支持在建群条选择群可见性：**「仅群成员可见 (`restricted`)」** 或 **「全员公开 (`organization`)」**；
   - 被拉入的同事通过 `/ws/user` 立即收到入群通知并在其客户端侧边栏实时出现该群聊。

---

## 二、具体代码修改清单

### 2.1 后端建群实时通知被邀请同事（`crates/ea-gateway/src/routes_ext.rs`）

修改 `create_group`（`POST /api/groups`，约第 1739–1825 行）：
1. 对传入的 `req.human_member_ids` 去重、去空，校验用户存在于 `state.agent_store.list_principals()`（兼容保留 `caller.id` 必在其中）。
2. 群组落库 `state.agent_store.upsert(&profile)` 后：
   - 遍历 `profile.human_member_ids` 中所有 `uid != caller.id` 的被邀请人类用户：
     - 调用 `state.notify_permissions_updated(uid, "invited_to_group")`（若尚未合并 `notify_permissions_updated`，则发送 `state.notify_agent_state_changed(&profile.id, &["soulProfile"])` 并推送用户通知）；
     - 调用 `state.create_user_notification(uid, "system", NotificationPriority::Info, &format!("{} 邀请你加入群聊「{}」", caller.display_name, profile.name), &profile.description, Some(&profile.id), Some(&profile.name), None, None, None)`。

### 2.2 扩展 `AppRuntime` 建群编排方法（`apps/desktop/src/renderer/app-runtime/index.ts`）

1. **支持带意图打开新建页**：
   - 在 `AppStateSnapshot` 新增 `composingGroupMode?: boolean`（默认 `false`）。
   - `startNewConversation(options?: { groupMode?: boolean })`：设置 `composingNewChat: true, composingGroupMode: Boolean(options?.groupMode), modal: null`，并顺手异步刷新一次 `this.mainRpc.listEnterprisePrincipals()` 写入 `appStore.principals`，确保管理员刚新增的员工无需刷新立即可选！
2. **修复 `launchConversationFromComposer` 传递 `recipientHumanIds` 与 `visibility`**：
   ```ts
   async launchConversationFromComposer(input: {
     recipientAgentIds: string[];
     recipientHumanIds?: string[];
     groupName?: string;
     primaryAgentId?: string | null;
     visibility?: BotVisibility;
     prompt: string;
     stagedAttachments?: StagedAttachment[];
     workspaceCwd?: string;
   }): Promise<void>
   ```
   - 计算去重后的 `humanIds = Array.from(new Set([state.activePrincipalId, ...(input.recipientHumanIds ?? [])].filter(Boolean)))`；
   - 计算 `botIds`：若 `(input.recipientHumanIds?.length ?? 0) > 0 && ids.length === 0`，自动取 `resolvePrimaryBoroAgent(state.agents)?.id` 加入 `botIds`；
   - **判定是否为群聊**：`const isGroup = Boolean(this.appStore.get().composingGroupMode) || botIds.length >= 2 || (input.recipientHumanIds?.length ?? 0) >= 1;`
   - 当 `isGroup === false`（仅选了 1 个 Bot 且未选其他同事、非强制群模式）时，保持原有 1v1 私聊逻辑；
   - 当 `isGroup === true` 时：
     - 调用 `this.createGroup({ name: groupName, member_agent_ids: botIds, primary_agent_id: ..., human_member_ids: humanIds, visibility: input.visibility, workspaceCwd: input.workspaceCwd })`！
   - 同步在 `this.createGroup(...)` 参数与 `createGrokBotGroup` IPC 契约中透传可选的 `visibility?: BotVisibility`。

### 2.3 升级侧边栏「群聊 `+`」按钮（`apps/desktop/src/renderer/views/sidebar-pane.tsx`）

修改 `sidebar-pane.tsx` 第 355 行与第 363 行：
- 将「群聊」标题右侧的 `+` 按钮以及空状态「新建群聊」按钮从 `runtime.startNewConversation()` 改为：
  ```ts
  onClick={() => runtime.startNewConversation({ groupMode: true })}
  ```

### 2.4 升级 `NewConversationStage` 支持选择人类同事 + 虚拟员工（`apps/desktop/src/renderer/views/new-conversation-stage.tsx`）

1. **状态扩展**：
   - 新增 `const [recipientHumanIds, setRecipientHumanIds] = useState<string[]>([]);`
   - 新增 `const [visibility, setVisibility] = useState<BotVisibility>('organization');`
   - 若 `state.composingGroupMode === true` 且初始 `recipientIds.length === 0`，默认将当前用户的 `boro.id` 预填入 `recipientIds`（用户可随时移除或换成其他 Team Bot）。
   - 组件挂载时执行一次 `runtime.mainRpc.listEnterprisePrincipals().then(...)` 刷新 `state.principals`，确保系统内所有存量与新增用户 100% 在列。

2. **候选数据源与搜索过滤**：
   - `selectableHumans`：`state.principals.filter((p) => p.id !== currentPrincipalId)`；
   - `filteredHumans`：按 `query` 匹配 `p.display_name`、`p.employee_id`、`p.department`、`p.role_title`、`p.email`（排除已在 `recipientHumanIds` 中的用户）；
   - **建群态判定**：
     ```ts
     const isCreatingGroup =
       Boolean(state.composingGroupMode) ||
       selectedBots.length >= 2 ||
       selectedHumans.length >= 1;
     ```
   - **可执行发送/建群按钮启用条件**：
     `const canLaunch = selectedBots.length > 0 || selectedHumans.length > 0;`（取代原先 `recipientIds.length === 0` 禁用逻辑）。

3. **UI 渲染完善**：
   - **`To:` 收件人胶囊栏（`.sand-new-chat-to-tokens`）**：
     - 除渲染已选 `selectedBots` 胶囊外，并排渲染已选人类同事 `selectedHumans` 胶囊（使用人物图标/暖色圆点标识 `👤 {user.display_name}` + 点击 `×` 移除）；
     - 若选了同事但尚未选任何 Bot，在胶囊栏末尾显示柔和提示标签：`+ @boro (自动加入群助手)`。
   - **建群配置条（`isCreatingGroup` 时显示）**：
     - 保留群名称输入框与主责 Lead Bot 选择胶囊；
     - 新增群可见性下拉框：`全员公开 (organization)` / `仅受邀成员可见 (restricted)`（当用户主动挑选了特定同事时，可快捷切为仅受邀成员可见）。
   - **下方候选列表分区展示（`.sand-new-chat-body`）**：
     - **第一分区：「团队成员 · 同事 (`Team Members`)」**（`data-testid="new-chat-human-candidates"`）：
       - 列出 `filteredHumans`，每项展示头像首字母、**姓名 (`p.display_name`)**、工号标签 (`p.employee_id`)、职位与部门 (`{p.role_title} · {p.department}`)，点击即加入 `recipientHumanIds`！
     - **第二分区：「虚拟员工与助手 (`Bots & Assistants`)」**：
       - 保留原有的 `filteredCandidates`（`@boro` 与各 Team Bot）。

4. **同步保持命令面板 `CreateGroupModal` 一致**：
   - 在 `create-group-modal.tsx` 挂载时同样调用 `listEnterprisePrincipals()` 刷新用户列表，并增加用户搜索框，确保无论从主界面 `NewConversationStage` 还是弹窗建群，体验完全一致。

---

## 三、自动化验收测试

1. **后端集成测试（`crates/ea-gateway/tests/group_creation_humans.rs` 或并入群聊测试集）**：
   - 验证 Alice 调用 `POST /api/groups` 传入 `member_agent_ids: [boro_id]`（仅 1 个 Bot）+ `human_member_ids: ["usr_alice", "usr_bob", "usr_carol"]` + `visibility: "restricted"` 成功创建群聊；
   - 验证 `usr_bob` 与 `usr_carol` 均在 `group.human_member_ids` 中，可正常拉取该群并发送群消息，且收到入群通知；未受邀的第四名员工 `usr_dave` 看不到该 `restricted` 群。
2. **前端组件单测（`apps/desktop/src/renderer/__tests__/new-conversation-group-humans.test.tsx`）**：
   - 渲染 `<NewConversationStage />`，预置 `principals: [Alice, Bob, Carol]` 与 `agents: [Boro, SecFixer]`；
   - 验证候选列表中同时渲染出人类用户 `Bob Wu (E1003)` 与 `Carol Lin (E1002)`；
   - 验证点击 `Bob Wu` + `Boro`（1 人 + 1 Bot）即可激活 `isCreatingGroup` 显示“创建群聊”按钮，点击后调用 `createGrokBotGroup` 请求体准确包含 `human_member_ids: ['usr_alice', 'usr_bob']`！
   - 验证仅点击 `Bob Wu`（未手动点 Bot）点击创建时，自动补入 `Boro` 并成功携带 `human_member_ids: ['usr_alice', 'usr_bob']` 创建群聊。

---

## 四、执行验收命令

```bash
cargo test --workspace
cd apps/desktop && npm test && npm run build
```

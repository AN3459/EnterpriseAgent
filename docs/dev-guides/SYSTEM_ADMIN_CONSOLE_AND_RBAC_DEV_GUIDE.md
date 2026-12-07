# 系统管理员全局控制台、全员/虚拟员工总览、任意拉群与细粒度权限授予增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **前置衔接**：本指南与 `GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md` 无缝衔接（可在其完成后直接增量执行，也可一并落地）。
> **核心目标**：
> 1. **系统管理员（`SystemAdmin`）登录后全局可观测**：一站式查看当前系统中的**所有真实用户（含部门、工号、系统角色、管辖范围）**、**所有虚拟员工（Team Bots，含未发布草稿/私有/部门受限 Bot）**与**所有协作群组（Groups）**。
> 2. **将任意用户拉入群组**：支持在**群聊右侧详情栏**以及**系统管理员控制台**中查看群内人类成员，并将系统中任意员工一键拉入/移出任意群组，或设为群管理员。
> 3. **双层级赋予“Bot 管理员”权限**：
>    - **全局层级**：将普通成员（`Member`）升级为全局虚拟员工管理员（`TeamBotAdmin`）或系统管理员（`SystemAdmin`）；
>    - **单 Bot 精准授权层级（最小权限原则）**：保持员工为普通成员（`Member`），但将其指定为**某一个或多个特定 Team Bot 的专属管理员（`managers`）**——使其获得对该特定 Bot 的 1v1 对话训练记忆权、右侧 `SOUL.md` / `MEMORY.md` 编辑权、技能与密钥配置权。
> 4. **全套权限赋予能力与实时热生效**：涵盖审批人（`approver_ids`）、只读观察者/协作者访问授权（`access_grants` + `BotVisibility`）、定时任务创建权（`allow_collaborator_routines`）、群内拉 Bot 权（`allow_member_add_bot`）、Bot/群主所有权移交（`owner_id`）及密码重置，并通过 `/ws/user` 实时推送给被授权员工客户端即时生效。

---

## 一、权限体系全景设计（系统管理员可授予的全部权限维度）

| 权限维度 | 存储位置 | 被授予后的实际效果 | 谁有权授予/回收 |
| :--- | :--- | :--- | :--- |
| **1. 系统级角色 (`SystemRole`)** | `principals.system_role` (`system_admin` / `team_bot_admin` / `member`) | • `SystemAdmin`：最高权限（模型/守护进程/安全策略/MCP/Hooks/审计/全员与全 Bot 管控）<br>• `TeamBotAdmin`：可创建新 Team Bot、管理全局技能、管理所有可见 Team Bot<br>• `Member`：默认普通员工 | 仅 `SystemAdmin`（内置防自锁：禁止降级或删除系统中最后一名 `SystemAdmin`） |
| **2. 指定 Bot 专属管理员 (`managers`)** | `AgentProfile.managers: Vec<String>` | 让指定普通成员成为**该特定 Team Bot 或群组**的管理员：可编辑其 `SOUL.md` / `MEMORY.md`、1v1 对话自动记入该 Bot 记忆、管理其 Skills/Secrets/Reviews | `SystemAdmin`、`TeamBotAdmin`、该 Bot/群的 `Owner` |
| **3. 高危操作审批人 (`approver_ids`)** | `AgentProfile.approver_ids: Vec<String>` | 当该 Team Bot / 群聊触发高风险 Shell、外网请求或 Worktree 写回审批时，收到通知并有权点击“批准/拒绝” | `SystemAdmin`、`TeamBotAdmin`、该 Bot/群的 `Owner` / `Manager` |
| **4. 群组人类成员资格 (`human_member_ids`)** | `AgentProfile.human_member_ids: Vec<String>` | 可看见受限/私有群聊、进入群会话阅读历史、在群内发言并与群内虚拟员工协作 | `SystemAdmin`、`TeamBotAdmin`、该群的 `Owner` / `Manager` |
| **5. 可见范围与细粒度访问角色 (`visibility` + `access_grants`)** | `AgentProfile.visibility` + `access_grants` | 按**用户 / 部门 / 全公司**授予：<br>• `Manager`（管理）<br>• `Collaborator`（正常对话协作）<br>• `Viewer`（**纯只读权限**：会话强制锁定为 `Plan` 模式，禁止任何写操作） | `SystemAdmin`、`TeamBotAdmin`、该 Bot/群的 `Owner` / `Manager` |
| **6. 协作者定时任务权 (`allow_collaborator_routines`)** | `AgentProfile.allow_collaborator_routines` | 允许非管理员的普通协作成员基于该 Team Bot 创建定时提醒/巡检报告 | `SystemAdmin`、`TeamBotAdmin`、该 Bot 的 `Owner` / `Manager` |
| **7. 所有权移交 (`owner_id`)** | `AgentProfile.owner_id` | 员工转岗/离职时，将 Team Bot 或群组的 Owner 移交给指定员工 | `SystemAdmin` 或当前 `Owner` |

---

## 二、Phase 1：协议扩展与实时权限变更推送（`ea-protocol`）

修改文件：`crates/ea-protocol/src/lib.rs`

1. **在 `UserPushEvent` 枚举中新增 `PermissionsUpdated` 事件**（复用已有的 `/ws/user` 用户级实时通道，无需新增额外 WebSocket）：
   ```rust
   pub enum UserPushEvent {
       // ... 保持现有 Connected / NotificationCreated / NotificationsSynced / AgentStateChanged 不变
       PermissionsUpdated {
           principal_id: String,
           reason: String,
           updated_at_ms: i64,
       },
   }
   ```

2. **新增系统管理员全局总览数据结构**：
   ```rust
   /// Rich per-employee governance summary returned to System Administrators.
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct AdminUserSummary {
       pub principal: PrincipalRecord,
       /// Team Bot IDs where this user is Owner or explicitly listed in `managers` / `Manager` grant.
       pub managed_bot_ids: Vec<String>,
       /// Group IDs where this user is Owner or explicitly listed in `managers`.
       pub managed_group_ids: Vec<String>,
       /// Agent IDs where this user is listed in `approver_ids`.
       pub approver_agent_ids: Vec<String>,
       /// Group IDs where this user is in `human_member_ids`.
       pub joined_group_ids: Vec<String>,
       /// Whether this employee's private 1:1 Boro has been provisioned (metadata only).
       pub has_personal_boro: bool,
   }

   /// Metadata-only summary of a Personal Assistant (never exposes private 1:1 transcripts or memories).
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct AdminPersonalBotSummary {
       pub id: String,
       pub name: String,
       pub owner_id: String,
       pub owner_display_name: String,
       pub owner_department: String,
       pub updated_at_ms: i64,
   }

   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
   pub struct AdminSystemStats {
       pub total_users: usize,
       pub system_admin_count: usize,
       pub team_bot_admin_count: usize,
       pub bot_scoped_manager_count: usize,
       pub total_team_bots: usize,
       pub published_team_bots: usize,
       pub total_groups: usize,
       pub total_personal_bots: usize,
   }

   /// Full organization & virtual-employee inventory returned by `GET /api/admin/overview`.
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct AdminSystemOverview {
       pub users: Vec<AdminUserSummary>,
       /// ALL Team Bots in the deployment (including drafts, private, restricted, department, org).
       pub virtual_employees: Vec<AgentProfile>,
       /// ALL Group Chat Rooms in the deployment.
       pub groups: Vec<AgentProfile>,
       /// Metadata-only list of provisioned Personal Assistants.
       pub personal_bots: Vec<AdminPersonalBotSummary>,
       pub stats: AdminSystemStats,
       pub generated_at_ms: i64,
   }
   ```

---

## 三、Phase 2：后端系统管理员总览、拉人进群与细粒度授权 API（`ea-gateway`）

### 3.1 新建 `crates/ea-gateway/src/admin_routes.rs` 并在 `lib.rs` 注册路由

在 `crates/ea-gateway/src/lib.rs` 中声明 `pub mod admin_routes;`，并在 `build_router` 中挂载以下路由：

```rust
.route("/api/admin/overview", get(admin_routes::get_admin_overview))
.route("/api/admin/users/{id}/role", axum::routing::patch(admin_routes::patch_user_role))
.route("/api/admin/users/{id}/assignments", put(admin_routes::put_user_assignments))
.route("/api/agents/{id}/owner", post(admin_routes::transfer_agent_owner))
```

同时在 `GatewayState`（`crates/ea-gateway/src/lib.rs`）新增辅助方法：
```rust
pub fn notify_permissions_updated(&self, principal_id: &str, reason: &str) {
    let _ = self.user_push_tx.send((
        principal_id.to_string(),
        ea_protocol::UserPushEvent::PermissionsUpdated {
            principal_id: principal_id.to_string(),
            reason: reason.to_string(),
            updated_at_ms: ea_protocol::now_ms(),
        },
    ));
}
```

### 3.2 各接口精确逻辑与安全护栏

1. **`GET /api/admin/overview`（`get_admin_overview`）**：
   - **鉴权**：校验 `caller.system_role.can_configure_system()`（仅限 `SystemAdmin`，否则返回 `403 FORBIDDEN`）。
   - **聚合逻辑**：
     - 调用 `state.agent_store.list_principals()` 获取全部员工账号；
     - 调用 `state.agent_store.list_all()` 获取系统中所有 `AgentProfile`；
     - 将所有 `AgentKind::TeamBot`（经 `project_agent_for_viewer` 填充运行状态后）放入 `virtual_employees`；
     - 将所有 `AgentKind::Group` 放入 `groups`；
     - 将所有 `AgentKind::Personal` 投影为仅含元数据的 `AdminPersonalBotSummary`（绝不返回私人 `instructions` 或聊天内容）；
     - 为每位用户计算 `managed_bot_ids`、`managed_group_ids`、`approver_agent_ids`、`joined_group_ids`、`has_personal_boro` 并汇总 `stats`。

2. **`PATCH /api/admin/users/{id}/role`（`patch_user_role` — 修改用户全局角色、基础信息与重置密码）**：
   - 请求体：
     ```rust
     #[derive(Deserialize)]
     pub struct PatchUserRoleRequest {
         pub system_role: Option<SystemRole>,
         pub display_name: Option<String>,
         pub role_title: Option<String>,
         pub department: Option<String>,
         pub email: Option<String>,
         pub location: Option<String>,
         pub reset_password: Option<String>,
     }
     ```
   - **鉴权与防自锁护栏**：
     - 仅限 `SystemAdmin` 调用（否则 `403`）。
     - **防自锁检查**：若目标用户原先是 `SystemRole::SystemAdmin`，且请求将其改为 `TeamBotAdmin` 或 `Member`，先统计 `list_principals()` 中 `SystemAdmin` 的总人数——若 `<= 1`，返回 `400 BAD_REQUEST`（`"Cannot demote the last System Administrator"`）！同理在 `delete_principal`（`routes_ext.rs`）中也补上该保护：禁止删除最后一名 `SystemAdmin` 或删除当前登录者自己！
   - 保存后：
     - 调用 `state.notify_permissions_updated(&target.id, "system_role_changed")`；
     - 若角色发生变化，发送一条系统通知 `state.create_user_notification(&target.id, "system", NotificationPriority::Info, "账号权限已更新", &format!("系统管理员已将你的系统角色调整为：{}", next_role_label), ...)`。

3. **`PUT /api/admin/users/{id}/assignments`（`put_user_assignments` — 从“员工视角”一键批量赋予 Bot 管理员、审批人与群组成员资格）**：
   - 请求体：
     ```rust
     #[derive(Deserialize)]
     pub struct PutUserAssignmentsRequest {
         /// Full target set of Team Bot IDs this user should manage (`managers` list).
         pub managed_bot_ids: Option<Vec<String>>,
         /// Full target set of Group IDs this user should belong to (`human_member_ids`).
         pub joined_group_ids: Option<Vec<String>>,
         /// Optional Group IDs where this user should also be a Group Manager (`managers`).
         pub managed_group_ids: Option<Vec<String>>,
         /// Optional Team Bot / Group IDs where this user should be an Approver (`approver_ids`).
         pub approver_agent_ids: Option<Vec<String>>,
     }
     ```
   - **鉴权**：仅限 `SystemAdmin` 调用。
   - **执行逻辑**：
     - 遍历 `state.agent_store.list_all()`：
       - 若传入 `managed_bot_ids`：对所有 `AgentKind::TeamBot` 同步增删 `bot.managers` 中的 `target_user_id`（注意保留每个 Bot 的 `bot.owner_id` 不被意外清空）；
       - 若传入 `joined_group_ids`：对所有 `AgentKind::Group` 同步增删 `group.human_member_ids` 中的 `target_user_id`（上限放宽至支持企业大群如 `100` 人，同步更新 `routes_ext.rs` 中 `human_members.len() > 20` 放宽到 `200`！）；对于新拉入的群组，自动给该员工创建一条 `"已将你加入群聊「{group.name}」"` 的通知（点击通知可直接跳转到该群会话！）；
       - 若传入 `managed_group_ids`：对所有 `AgentKind::Group` 同步增删 `group.managers`（若设为群管理员但尚未在 `human_member_ids` 中，自动一并加入 `human_member_ids`）；
       - 若传入 `approver_agent_ids`：同步增删 `approver_ids`。
     - 对所有发生变更的 Agent 更新 `updated_at_ms` 并 `upsert`；
     - 调用 `state.notify_permissions_updated(&target_user_id, "assignments_updated")`！

4. **`POST /api/agents/{id}/owner`（`transfer_agent_owner` — 移交虚拟员工或群组 Owner）**：
   - 请求体：`{ "new_owner_id": "usr_carol", "keep_previous_as_manager": true }`
   - 鉴权：`caller.system_role.can_configure_system() || agent.owner_id == caller.id`（仅限 `SystemAdmin` 或当前 `Owner`）。
   - 校验 `new_owner_id` 存在于 `principals` 表中；更新 `agent.owner_id`、`agent.owner_display_name`、`agent.owner_department`，确保 `new_owner_id` 加入 `agent.managers`（群组则同时确保加入 `human_member_ids`），若 `keep_previous_as_manager == true` 则保留原 Owner 在 `managers` 中。
   - 分别向新旧 Owner 推送 `notify_permissions_updated`。

5. **增强现有群成员更新接口 `PUT /api/groups/{id}/members`（`crates/ea-gateway/src/routes_ext.rs`）**：
   - 请求体 `UpdateGroupMembersRequest` 新增可选字段 `pub managers: Option<Vec<String>>` 和 `pub visibility: Option<BotVisibility>`：
     - 当 `can_manage`（`SystemAdmin` / `TeamBotAdmin` / 群 `Owner` / 群 `managers`）调用时：
       - 允许拉入系统中**任意真实用户**到 `human_member_ids`（校验每个 `uid` 为有效用户，放宽人数上限至 `200`）；
       - 允许同时设置哪些群人类成员拥有本群管理权 `group.managers`；
       - 对比新旧 `human_member_ids`：对**新被拉入群的用户**自动触发 `notify_permissions_updated(uid, "added_to_group")` + 应用内通知（`title: format!("已加入群组：{}", group.name)`），对被移出群的用户同样触发 `notify_permissions_updated(uid, "removed_from_group")` 使其客户端侧边栏实时同步！

---

## 四、Phase 3：前端权限判断修复、实时刷新与系统管理交互落地（`apps/desktop`）

### 4.1 修复 `AccessTab` 权限漏洞并补齐前端契约

1. **修复 `apps/desktop/src/renderer/views/tabs/access-tab.tsx` 第 12 行的严重权限遗漏**：
   - 原代码：
     ```ts
     const editable = canManageAgentProfile(agent, state.activePrincipalId);
     ```
     导致 `SystemAdmin` 和 `TeamBotAdmin` 打开别人创建的 Team Bot / 群组权限页时全部变成灰色不可编辑！
   - **修复为**：
     ```ts
     const currentPrincipal = state.authSession?.principal ?? null;
     const isSysAdmin = canConfigureSystem(currentPrincipal);
     const editable = canManageTeamBot(agent, currentPrincipal);
     const canTransferOwner = isSysAdmin || agent.owner_id === currentPrincipal?.id;
     ```
   - 同时优化 `AccessTab` 交互体验：
     - **新增「Owner 所有权移交」下拉选择与移交按钮**（当 `canTransferOwner` 为真时可见，可直接从 `state.principals` 下拉选择新负责人一键移交）；
     - **「指定 Bot 管理员 (`managers`)」区块增强**：增加搜索过滤框、员工工号与部门标签、当前全局角色徽章（若某员工已经是 `SystemAdmin` 或 `TeamBotAdmin`，清晰显示 `"全局管理员（默认拥有管理权）"`；若为普通员工 `Member`，勾选后高亮显示 `"已授权为本 Bot 专属管理员"`）；
     - **「细粒度访问控制 (`access_grants`)」优化**：当 `subject_kind === 'user'` 时，提供 `state.principals` 下拉选择器（不再需要手动背诵输入 `usr_xxx` ID！）；当 `subject_kind === 'department'` 时，自动聚合现有员工部门列表供下拉选择或输入！

2. **扩展 IPC 类型与契约**：
   - `apps/desktop/src/shared/ea-types.ts`：补齐 `AdminUserSummary`、`AdminPersonalBotSummary`、`AdminSystemStats`、`AdminSystemOverview`，并在 `UserPushEvent` 联合类型中加入 `{ type: 'permissions_updated'; principal_id: string; reason: string; updated_at_ms: number }`。
   - `apps/desktop/src/shared/desktop-contracts/account.ts` & `apps/desktop/src/main/ipc-handlers/account.ts`（或 `bots.ts`）：
     - `getAdminSystemOverview`: `GET /api/admin/overview`
     - `patchUserRoleAndProfile`: `PATCH /api/admin/users/{id}/role`
     - `putUserAssignments`: `PUT /api/admin/users/{id}/assignments`
     - `transferAgentOwner`: `POST /api/agents/{id}/owner`
   - `updateGroupMembers`（`bots.ts`）参数补齐可选 `managers?: string[]` 与 `visibility?: BotVisibility`。

3. **`AppRuntime` 实时监听 `permissions_updated`（`apps/desktop/src/renderer/app-runtime/index.ts`）**：
   - 在处理 `/ws/user` 的 `onUserStreamEvent` 分支中，新增：
     ```ts
     if (event.type === 'permissions_updated') {
       void this.refreshAuthAndCatalog(); // 重新拉取 getCurrentAuthSession() + listGrokBotAgents() + listEnterprisePrincipals() + listSessions()
     }
     ```
   - 效果：当系统管理员把普通员工 Bob 设为 `@sec-fixer` 的 Bot 管理员、升级为 `TeamBotAdmin`、或把 Bob 拉进某个新群组时，**Bob 正在打开的桌面客户端会在 100ms 内自动出现新群组、自动点亮配置按钮与 `SOUL.md` / `MEMORY.md` 的「编辑 Markdown」按钮，全程无需重新登录**！

### 4.2 在群聊右侧详情栏新增「群组人类成员 (Human Members)」管理卡片（`bot-details-pane.tsx`）

修改文件：`apps/desktop/src/renderer/views/bot-details-pane.tsx`

在 `isGroupRoom && activeAgent` 分支中，紧接在「虚拟员工成员 (`details.members`)」卡片下方，新增 **「群组人类成员 (`群成员 · {humanMembers.length} 人`)」** 区块：

1. **当前群内人类成员列表**：
   - 将 `activeAgent.human_member_ids` 映射为 `state.principals` 中的完整员工信息（显示姓名、工号 `employee_id`、部门 `department`、角色徽章：`群主` / `系统管理员` / `群管理员` / `成员`）。
   - 若当前登录者拥有本群管理权（`canTuneTeamBot`，对 `SystemAdmin`、`TeamBotAdmin`、群主及群管理员均为 `true`）：
     - 每位非群主成员右侧提供：
       - **「设为群管理员 / 取消群管理员」** 快捷按钮（切换 `activeAgent.managers` 中的该用户 ID）；
       - **「移出群聊」** 按钮（更新 `human_member_ids`）。
2. **「拉用户进群（添加成员）」选择器**：
   - 对拥有群管理权的用户（尤其是 `SystemAdmin`），展示搜索输入框 + 未入群员工列表（`candidateHumans = state.principals.filter(p => !humanMemberIds.includes(p.id))`，支持按姓名/工号/部门/邮箱搜索）：
   - 点击员工右侧 **「拉入群组」** 按钮（或勾选多人点击「批量拉入」），调用 `runtime.setGroupMembers(activeAgent.id, { member_agent_ids: groupMemberIds, primary_agent_id: activeAgent.primary_agent_id, human_member_ids: [...humanMemberIds, user.id], managers: activeAgent.managers })` 立即生效！
3. **群可见性快捷切换**（仅管理员可见）：
   - 支持切换 `仅受邀群成员可见 (restricted)` 与 `全员公开群组 (organization)`，让“拉指定用户进私密项目群”成为真正闭环的企业工作流！

### 4.3 全新升级系统管理员「组织与虚拟员工权限中心」（`AdminConsoleSection` + 侧边栏快捷入口）

1. **侧边栏快捷入口（`apps/desktop/src/renderer/views/sidebar-pane.tsx`）**：
   - 当 `isSysAdmin === true` 时，在左侧栏底部员工工牌区（以及收起态图标栏）显示专属的 **「系统管理台 · 组织与权限」** 按钮（`data-testid="open-admin-console-btn"`），点击直接打开 `runtime.openModal({ kind: 'settings', section: 'principals' })`。

2. **新建组件 `apps/desktop/src/renderer/views/modals/admin-console-panel.tsx`**（挂载到 `SettingsModal` 的 `section === 'principals'` 分支，替代原先简陋的列表）：
   调用 `getAdminSystemOverview()`，顶部展示 **4 张全局统计概览卡**（全系统用户数、管理员分布、虚拟员工总数 [已发布/草稿]、协作群组总数），下方提供 **3 个清晰的子视图 Tab**：

   - **子视图 1：全系统用户与权限分配（Users & RBAC）**
     - 搜索与角色筛选栏（全部 / 系统管理员 / 全局 Bot 管理员 / 指定单 Bot 管理员 / 普通成员）+ 「+ 新增企业用户」折叠表单。
     - 每个用户卡片清晰展示：
       - 姓名、工号（`E1003`）、部门、职位、邮箱；
       - 当前身份徽章（如 `普通成员` + 若有单 Bot 授权则额外显示紫色徽章 `管理 2 个虚拟员工`、`已加入 3 个群组`）；
       - **行内快捷角色切换器**（下拉直选：`普通成员 Member` / `全局 Bot 管理员 TeamBotAdmin` / `系统管理员 SystemAdmin`，最后一名系统管理员自动禁用降级并提示原因）；
       - **「分配权限与拉群」按钮**：点击展开该员工的精细化授权面板（或抽屉）：
         1. **赋予指定虚拟员工管理员权限（`managed_bot_ids`）**：列出全系统所有 Team Bot，勾选任意 Bot 即赋予该员工成为该 Bot 的**专属管理员**（无需给全局管理员也能精准放权！）；
         2. **拉入协作群组 & 赋予群管理员（`joined_group_ids` / `managed_group_ids`）**：列出全系统所有群组，勾选即可一键将该用户拉入任意群组，并可顺手勾选是否设为该群管理员；
         3. **赋予高危审批权（`approver_agent_ids`）**：勾选允许该员工担任审批人的虚拟员工/群组；
         4. **编辑资料 / 重置登录密码**；
         5. 点击「保存授权」，调用 `putUserAssignments` 一次性原子提交！

   - **子视图 2：全系统虚拟员工总览（All Virtual Employees / Team Bots）**
     - 展示系统中**所有虚拟员工**（含他人创建的未发布草稿、私有 Bot、部门限定 Bot）：
     - 每行展示头像、`@handle`、Owner、当前可见范围（`公开` / `部门` / `受限` / `私有`）、已指定的专属 Bot 管理员人数、审批人人数、运行状态；
     - 右侧提供快捷按钮：
       - **「配置与权限」**：直接跳转到该 Bot 的 `BotConfigureDialog`（`initialTab: 'access'`），系统管理员可直接修改其管理员名单、访问控制、人设与技能；
       - **「进入对话」**：一键打开与该虚拟员工的会话进行巡检与指导。

   - **子视图 3：全系统协作群组总览（All Group Rooms）**
     - 展示系统中**所有群组**（包括系统管理员尚未加入的私有/受限项目群）：
     - 每行展示群名称、虚拟员工数（含主责 Lead Bot）、人类成员数、可见性；
     - 右侧提供 **「拉人 / 管理成员」** 快捷展开器（直接勾选任意系统用户或虚拟员工拉入该群）与 **「进入群聊」** 按钮！

---

## 五、Phase 4：自动化验收测试（Rust E2E + Desktop Vitest）

### 5.1 新增网关端到端测试 `crates/ea-gateway/tests/admin_console_and_rbac.rs`

编写至少以下 4 个完整集成测试：

1. **`system_admin_overview_sees_all_users_private_bots_and_restricted_groups_e2e`**：
   - `usr_carol`（`TeamBotAdmin`）创建一个未发布的私有草稿 Team Bot `agt_private_draft` 以及一个仅含 Carol 自己的 `Restricted` 私密群组 `Secret Ops Group`；
   - 普通成员 `usr_bob` 调用 `GET /api/admin/overview` 返回 `403 FORBIDDEN`，调用 `GET /api/agents` 看不到上述私有 Bot 与私密群；
   - 系统管理员 `usr_alice`（`SystemAdmin`）调用 `GET /api/admin/overview` 返回 `200 OK`：
     - `users` 包含全系统所有用户（Alice、Carol、Bob）及其权限统计；
     - `virtual_employees` 包含 `agt_private_draft` 在内的所有虚拟员工；
     - `groups` 包含 `Secret Ops Group` 在内的所有群组；
     - `personal_bots` 仅暴露元数据，不包含任何私人会话消息或私密记忆。

2. **`admin_pulls_arbitrary_user_into_restricted_group_with_live_push_e2e`**：
   - 创建一个 `visibility: "restricted"` 的群组 `Project Titan`（初始只有 `usr_alice`）；
   - 验证 `usr_bob` 初始通过 `GET /api/agents` 看不到 `Project Titan`，尝试创建会话返回失败；
   - `usr_bob` 连接 `/ws/user` 实时推送流；
   - 系统管理员 `usr_alice` 通过 `PUT /api/groups/{group_id}/members`（及测试另一路径 `PUT /api/admin/users/usr_bob/assignments`）将 `usr_bob` 拉入 `Project Titan`；
   - 断言 `usr_bob` 的 `/ws/user` 立即收到 `permissions_updated` 与入群通知 `notification_created`；
   - 断言 `usr_bob` 再次调用 `GET /api/agents` 立即可见 `Project Titan`，并可在群内正常发送消息！

3. **`admin_promotes_member_to_scoped_bot_manager_and_global_bot_admin_with_last_admin_guard_e2e`**：
   - **单 Bot 精准授权闭环**：保持 `usr_bob` 全局角色为 `SystemRole::Member`，系统管理员 `usr_alice` 调用 `PUT /api/admin/users/usr_bob/assignments` 将 `usr_bob` 设为 `agt_team_sec_fixer` 的专属管理员（`managed_bot_ids: ["agt_team_sec_fixer"]`）：
     - 验证 `usr_bob` 调用 `GET /api/auth/me` 返回 `capabilities.managed_team_bot_ids` 包含 `"agt_team_sec_fixer"`；
     - 验证 `usr_bob` 现在可以编辑 `agt_team_sec_fixer` 的 `SOUL.md` / `MEMORY.md`（若已合并上一指南则测 `PUT /soul-doc`，同时测 `PUT /api/agents/agt_team_sec_fixer` 返回 `200 OK`），且对**未授权**的 `agt_team_release_steward` 执行修改仍返回 `403 FORBIDDEN`！
   - **全局角色升降级与防自锁保护**：
     - `usr_alice` 调用 `PATCH /api/admin/users/usr_bob/role` 将 `usr_bob` 升级为 `team_bot_admin`，验证此时 `usr_bob` 也可管理 `agt_team_release_steward` 并可新建 Team Bot；
     - `usr_alice` 尝试将系统中唯一的 `SystemAdmin`（自己）降级为 `member` 或删除自己 -> 断言返回 `400 BAD_REQUEST` 被安全拦截！

4. **`owner_transfer_and_fine_grained_viewer_collaborator_approver_grants_e2e`**：
   - 系统管理员将某 Team Bot 的 `owner_id` 移交给 `usr_carol`（`POST /api/agents/{id}/owner`）；
   - 为 `usr_bob` 配置 `BotAccessRole::Viewer` 访问授权，断言 `usr_bob` 创建的会话被强制锁定在只读 `AgentMode::Plan`；改为 `Collaborator` + 加入 `approver_ids` 后，可正常执行 `Execute` 会话并审批敏感操作。

### 5.2 新增前端单测 `apps/desktop/src/renderer/__tests__/admin-console-and-access.test.tsx`

使用 Vitest 验证：
1. `SystemAdmin` 登录时，`AccessTab` 对非自己创建的 Team Bot 处于可编辑状态（修复回归验证），且侧边栏显示「系统管理台」入口；
2. `AdminConsolePanel` 正确渲染全系统用户、全部虚拟员工与全部群组列表，支持切换用户全局角色、勾选指定 Team Bot 专属管理员与勾选拉入群组并触发对应 RPC；
3. 群聊右侧 `BotDetailsPane` 正确展示「群组人类成员」列表，点击「拉入群组」调用 `setGroupMembers` 将选中员工加入 `human_member_ids`。

---

## 六、执行验收命令

```bash
# 1. Rust 全工作区测试（含新增管理员总览、拉群与细粒度授权 E2E）
cargo test --workspace

# 2. Desktop 前端单测与完整构建校验
cd apps/desktop
npm test
npm run build
```

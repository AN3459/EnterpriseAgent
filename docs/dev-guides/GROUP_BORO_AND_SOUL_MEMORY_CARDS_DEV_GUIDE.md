# 群聊专属 Boro 演进记忆、Team Bot 管理员受控记忆与右侧 `SOUL.md` / `MEMORY.md` 档案卡片增量开发指南

> 历史设计。Team Bot 已改为从管理员私聊中按语义学习，不要求“记住”口令。个人助手类型、长期记忆来源与团队记忆权限的现行约定见 [系统关键设计](SYSTEM_DESIGN.md)。与该文档冲突的旧方案已废止。

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **前置基线**：已完成 `TEAM_BOT_COMPLETION_DEV_GUIDE.md`、`MULTI_USER_IDENTITY_FIX_DEV_GUIDE.md`、`SOUL_AND_MEMORY_DEV_GUIDE.md` 与 `NOTIFICATION_SYSTEM_DEV_GUIDE.md` 全部阶段。
> **架构铁律（严禁破坏）**：
> 1. **Block 0 字节级静态不变性**：严禁修改 `STATIC_SYSTEM_PROMPT` 动态拼接或改变静态工具 JSON Schema（确保 `block_zero_tool_definitions_are_byte_identical_across_agents_and_filters` 单测 100% 通过，保护本地 `Qwen 3.8 Next` / 云端模型的 KV Cache 命中率）。
> 2. **动态演进信息走尾部注入或新建轮次读取**：群聊 Boro 在同一 worker 会话中跨轮次读取最新演进记忆时，仅通过群聊增量上下文（`<group_living_memory>`）注入尾部用户消息，绝不篡改已缓存的旧历史前缀。
> 3. **全量兼容现有回归集**：完成后必须通过 `cargo test --workspace`、`cd apps/desktop && npm test` 与构建校验。

---

## 一、核心业务目标与权限矩阵

### 1.1 四类会话场景的记忆（MEMORY）与人设（SOUL）写入策略

| 场景 | 对应 `MemoryWritePolicy` | `SOUL.md`（人设配置）来源 | `MEMORY.md`（长期记忆）作用域 | 对话中是否允许写入/演进记忆与人设？ |
| :--- | :--- | :--- | :--- | :--- |
| **个人 1v1 Boro** (`AgentKind::Personal`) | `PersonalOwner` | 个人 `AgentProfile` (`agt_personal_*`) | `agent_id = agt_personal_*` (+ 本人 `User` scope) | **允许**（仅限本人 1v1 会话自动保存/更新） |
| **群聊中的 Boro** (`AgentKind::Group` 内的 Boro 席位) | `GroupBoro { group_id, scope_agent_id }` | **群专属人设**（存储在 `group: AgentProfile` 的 `title` / `role` / `description` / `instructions`） | **群专属隔离记忆** `scope_agent_id = "group_boro:<group.id>"`（与任何人的私人 1v1 Boro 完全隔离） | **自动随群聊内容演进**：允许群 Boro 调用 `memory_save` 写入群记忆，且**每轮群聊结束后后台自动提炼群内新决策/规范/进展更新 `group_boro:<group.id>`** |
| **Team Bot 1v1（调用者为系统管理员 `SystemAdmin` / `TeamBotAdmin` / 该 Bot `Owner` 或 `Manager`）** | `TeamBotAdminCoaching { agent_id }` | Team Bot `AgentProfile` | `MemoryScope::Agent` (`agent_id = bot.id`) | **允许指导与规范写入**：管理员对话可通过 `memory_save`、`update_bot_soul`、压缩前 Flush 及**管理员指导自动提炼**直接记入该 Team Bot 的 `MEMORY.md` 与 `SOUL.md` |
| **Team Bot 1v1（普通员工 `Member` / `Collaborator` / `Viewer`）或 群聊中的任何 Team Bot** | `LockedReadOnly` | Team Bot `AgentProfile`（只读） | `MemoryScope::Agent` (`agent_id = bot.id`)（只读） | **绝对锁定（零写入）**：禁止写入任何 scope（含 `Agent` / `User` / `Workspace` / `Global`），禁止生成对话侧提案噪音，禁止 Pre-Compaction Flush，禁止修改 `SOUL` 或 `Skill` |

### 1.2 右侧详情栏 `SOUL.md` 与 `MEMORY.md` 卡片权限矩阵（类 Muse 体验）

| 当前选中的会话对象 | 右侧卡片展示内容 | 查看权限 (`GET`) | 编辑与保存权限 (`PUT`) |
| :--- | :--- | :--- | :--- |
| **Team Bot** (`team_bot`) | 该 Team Bot 的 `SOUL.md`（人设/职责规范）与 `MEMORY.md`（管理员受控记忆账本） | **所有对该 Bot 可见的员工均可点击查看** | **仅 `SystemAdmin`、`TeamBotAdmin` 及该 Bot 的 `Owner` / `managers` 可编辑** (`can_edit = true`) |
| **群聊房间** (`group`) | **本群专属 Boro** 的 `SOUL.md`（群聊人设）与 `MEMORY.md`（随群聊实时演进的群记忆） | **群内所有可见成员均可点击查看** | **仅 `SystemAdmin`、`TeamBotAdmin` 及该群的 `Owner` / `managers` 可编辑** (`can_edit = true`) |
| **私人 Boro** (`personal`) | 个人 Boro 的 `SOUL.md` 与 `MEMORY.md` | 仅 Owner 本人可见 | Owner 本人可编辑 (`can_edit = true`) |

---

## 二、Phase 1：严格锁定 Team Bot 记忆与人设写入路径（`ea-protocol` + `ea-core` + `ea-extensions`）

### 2.1 在 `ea-protocol` 中新增统一文档视图与记忆写入策略类型

修改文件：`crates/ea-protocol/src/lib.rs`

1. 新增记忆治理策略枚举 `MemoryWritePolicy`（供 `ea-core` 与 `ea-gateway` 共享）：
   ```rust
   /// Authoritative runtime governance policy controlling whether a session may mutate
   /// persistent bot memory (`MEMORY.md`) or persona (`SOUL.md`).
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
   #[serde(tag = "mode", rename_all = "snake_case")]
   pub enum MemoryWritePolicy {
       /// Legacy raw workspace session or 1:1 Personal Bot owned by the caller.
       #[default]
       PersonalOwner,
       /// Boro operating inside a Group Chat Room: reads/writes ONLY `group_boro:<group_id>`,
       /// completely isolated from any user's 1:1 personal Boro.
       GroupBoro {
           group_id: String,
           scope_agent_id: String,
       },
       /// 1:1 coaching session between a Team Bot and an authorized administrator
       /// (`SystemAdmin`, `TeamBotAdmin`, or explicit Bot `Owner`/`Manager`).
       TeamBotAdminCoaching {
           agent_id: String,
       },
       /// Locked read-only mode: used for ALL non-admin 1:1 Team Bot chats AND for ALL
       /// Team Bots participating inside Group Chat Rooms. Zero memory/SOUL mutation allowed.
       LockedReadOnly,
   }

   impl MemoryWritePolicy {
       pub fn allows_memory_write(&self) -> bool {
           !matches!(self, Self::LockedReadOnly)
       }

       pub fn allows_soul_or_skill_write(&self) -> bool {
           matches!(
               self,
               Self::PersonalOwner | Self::TeamBotAdminCoaching { .. }
           )
       }

       pub fn allows_compaction_flush(&self) -> bool {
           !matches!(self, Self::LockedReadOnly)
       }
   }
   ```

2. 新增右侧卡片与弹窗使用的 `BotMarkdownDocView` 结构：
   ```rust
   /// Muse-style `SOUL.md` / `MEMORY.md` document view returned by
   /// `GET/PUT /api/agents/{id}/soul-doc` and `/api/agents/{id}/memory-doc`.
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct BotMarkdownDocView {
       pub agent_id: String,
       /// `"soul"` | `"memory"`
       pub doc_kind: String,
       /// `"SOUL.md"` | `"MEMORY.md"`
       pub filename: String,
       pub subtitle: String,
       pub markdown: String,
       pub preview_excerpt: String,
       pub entry_count: usize,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub memory_version: Option<u64>,
       pub can_edit: bool,
       pub governance_hint: String,
       pub updated_at_ms: i64,
   }
   ```

### 2.2 在 `ea-extensions::MemoryStore` 中隔离 Team Bot 读取并支持 `MEMORY.md` 双向同步

修改文件：`crates/ea-extensions/src/memory.rs`

1. **新增仅列出指定 `agent_id` 专属 `MemoryScope::Agent` 条目的精准方法**（避免把 `global` 或其他杂项混入 `MEMORY.md` 或 Team Bot 上下文）：
   ```rust
   pub fn list_agent_scoped_only(
       &self,
       agent_id: &str,
       limit: usize,
   ) -> anyhow::Result<Vec<MemoryRecord>> {
       let aid = agent_id.trim();
       if aid.is_empty() {
           return Ok(Vec::new());
       }
       let conn = self.conn.lock();
       let limit_i64 = i64::try_from(limit.min(1000)).unwrap_or(200);
       let mut stmt = conn.prepare(&format!(
           "SELECT {MEMORY_COLUMNS}
            FROM memories
            WHERE scope = 'agent' AND agent_id = ?1
            ORDER BY CASE tier WHEN 'profile' THEN 0 WHEN 'log' THEN 1 ELSE 2 END,
                     updated_at_ms DESC
            LIMIT ?2"
       ))?;
       let rows = stmt.query_map(params![aid, limit_i64], map_mem_row)?;
       let mut out = Vec::new();
       for r in rows {
           out.push(r?);
       }
       Ok(out)
   }
   ```

2. **新增 `format_bootstrap_block_for_agent_strict(agent_id: &str)`**（供 `TeamBot` 和 `GroupBoro` 会话使用）：
   - 当会话目标是 **Team Bot**（`agt_team_*` 或 `AgentKind::TeamBot`）或 **群聊 Boro**（`group_boro:<group_id>`）时，Bootstrap 块 `<active_memory>` **只加载该 `agent_id` 的 `MemoryScope::Agent`（Profile + Log/Journal）与 `TeamContextSummary`**，**绝不混入普通员工私自写入的 `Workspace` / `Global` / `User` 记忆**，彻底杜绝普通员工通过旁路作用域篡改 Team Bot 行为设置！
   - 个人 1v1 Boro（`AgentKind::Personal`）保持原有 `format_bootstrap_block_for_session`（包含 Workspace + Personal Agent + Owner User 偏好）。

3. **新增 `replace_agent_memories_from_entries` 原子同步辅助方法**（供管理员在 UI 编辑保存 `MEMORY.md` 时写回 SQLite）：
   ```rust
   pub struct ParsedMemoryEntry {
       pub key: String,
       pub content: String,
       pub tier: MemoryTier,
       pub tags: Vec<String>,
   }

   /// Replaces the `MemoryScope::Agent` entries of `agent_id` with the parsed entries from
   /// an admin-edited `MEMORY.md` document and updates the `TeamContextSummary`.
   pub fn sync_agent_memory_markdown(
       &self,
       agent_id: &str,
       summary_prose: &str,
       entries: &[ParsedMemoryEntry],
       author_id: Option<&str>,
       model_label: &str,
   ) -> anyhow::Result<TeamContextSummaryView>
   ```
   - 先校验 `summary_prose` 和每条 `entry.content` / `entry.key` 不含凭证（调用 `contains_credential_pattern`，命中则 `anyhow::bail!`）。
   - 在单次锁/事务内删除该 `agent_id` 下旧的 `scope = 'agent' AND agent_id = ?1` 记录，按 `entries` 重新写入（保留已有同 `key` 的 `learned_at_ms`），并调用 `upsert_team_context_summary`（如果 `summary_prose` 为空则用 `render_deterministic_summary(agent_id)` 自动生成摘要），使版本号 `memory_version + 1`。

### 2.3 在 `ea-core` 中全面执行 `MemoryWritePolicy`（工具调用 + Flush + 管理员对话自动沉淀）

修改文件：
- `crates/ea-core/src/session.rs`
- `crates/ea-core/src/context.rs`
- `crates/ea-core/src/tools.rs`

1. **`SessionRuntimeConfig` 新增两个字段**（位于 `crates/ea-core/src/session.rs`）：
   ```rust
   /// Overrides `meta.agent_id` for memory lookup/storage (e.g. `"group_boro:<group_id>"`).
   pub memory_agent_id: Option<String>,
   /// Strict governance policy for memory/SOUL writes in this session.
   pub memory_write_policy: ea_protocol::MemoryWritePolicy,
   /// Optional callback invoked after an admin coaching turn or memory mutation so Gateway
   /// can refresh summaries and broadcast `AgentStateChanged`.
   pub memory_change_notifier: Option<Arc<dyn Fn(&str) + Send + Sync>>,
   ```
   （默认值：`memory_agent_id: None`, `memory_write_policy: MemoryWritePolicy::PersonalOwner`, `memory_change_notifier: None`，保证现有所有测试构造零破坏）。

2. **Bootstrap 记忆加载分支（`crates/ea-core/src/context.rs`）**：
   - 新增 `capture_workspace_bootstrap_for_policy(...)`（或扩展 `capture_workspace_bootstrap_with_repo_root`）：
     - 若 `memory_write_policy` 为 `GroupBoro { scope_agent_id, .. }`：使用 `mem.format_bootstrap_block_for_agent_strict(&scope_agent_id)` 加载该群专属记忆（绝不读取个人 Boro 记忆，也不读取其他群记忆）。
     - 若 `agent_profile.kind == AgentKind::TeamBot`（无论是管理员 1v1、普通员工 1v1 还是群内 worker）：使用 `mem.format_bootstrap_block_for_agent_strict(&agent.id)`，确保所有员工面对的 Team Bot 只受管理员审定过的 `MemoryScope::Agent` 记忆指导！

3. **工具层硬门禁（`crates/ea-core/src/tools.rs`）**：
   在 `ToolExecEnv` 中传入 `memory_agent_id: Option<String>`、`memory_write_policy: MemoryWritePolicy` 与 `memory_change_notifier`。
   - **`memory_save` 工具分支**：
     ```rust
     match &env.memory_write_policy {
         MemoryWritePolicy::LockedReadOnly => {
             return Ok((
                 "MEMORY_LOCKED: This Team Bot's memory is strictly read-only in non-admin and group conversations. Only System Administrators or designated Team Bot Managers can record memories or rules for this bot in 1:1 coaching chats. Continue assisting the user normally without saving memory.".to_string(),
                 false,
             ));
         }
         MemoryWritePolicy::GroupBoro { group_id, scope_agent_id } => {
             // 强制归入本群专属隔离作用域 (MemoryScope::Agent, scope_agent_id = "group_boro:<group_id>")
             let rec = store.upsert_detailed(
                 MemoryScope::Agent,
                 None,
                 Some(scope_agent_id.as_str()),
                 env.caller_id.as_deref(),
                 key,
                 content,
                 tags,
                 tier,
                 learned_at_ms,
             )?;
             let prose = store.render_deterministic_summary(scope_agent_id).unwrap_or_default();
             let _ = store.upsert_team_context_summary(scope_agent_id, &prose, &env.provider.model);
             if let Some(notify) = &env.memory_change_notifier {
                 notify(group_id);
             }
             // 返回保存成功确认...
         }
         MemoryWritePolicy::TeamBotAdminCoaching { agent_id } => {
             // 管理员/Bot 管理员与 Team Bot 的 1v1 指导对话：无论模型传了什么 scope，统一记入该 Team Bot 的共享权威记忆
             let rec = store.upsert_detailed(
                 MemoryScope::Agent,
                 None,
                 Some(agent_id.as_str()),
                 env.caller_id.as_deref(),
                 key,
                 content,
                 tags,
                 tier,
                 learned_at_ms,
             )?;
             let prose = store.render_deterministic_summary(agent_id).unwrap_or_default();
             let _ = store.upsert_team_context_summary(agent_id, &prose, &env.provider.model);
             if let Some(notify) = &env.memory_change_notifier {
                 notify(agent_id);
             }
             // 返回保存成功确认...
         }
         MemoryWritePolicy::PersonalOwner => {
             // 保持个人 1v1 Boro 原有逻辑，并在保存后触发 memory_change_notifier
         }
     }
     ```
   - **`update_bot_soul` 与 `save_skill` 工具分支**：
     - 当 `!env.memory_write_policy.allows_soul_or_skill_write()` 时（即普通员工与 Team Bot 对话，或任何群内 worker 会话）：**直接拦截返回只读提示**（`"SOUL_LOCKED: Only System Administrators or designated Team Bot Managers may modify this bot's SOUL or skills in a 1:1 management session."`），**不再自动向 `team_review_items` 塞入未授权对话产生的 `soul` / `skill` 提案**！
     - 同时更新 `crates/ea-gateway/src/soul.rs` 中的 `GatewaySoulUpdater::update_soul`：当 `agent.kind == AgentKind::TeamBot && !agent.can_manage_by(&caller)` 时直接 `anyhow::bail!("SOUL_LOCKED: Only System Administrators or Team Bot Managers may modify this Team Bot's SOUL")`。（同步更新 `crates/ea-gateway/tests/soul_memory.rs` 第 256–306 行断言：验证普通员工 `BOB` 发送 `SOUL_BOB` 时 `agt_team_sec_fixer` 的 `title` / `instructions` 完全不变且不会绕过管理员锁，而管理员 `ALICE` 发送指导指令可直接更新 Team Bot SOUL）。

4. **Pre-Compaction Flush 与管理员对话自动记忆沉淀（`crates/ea-core/src/context.rs` & `session.rs`）**：
   - 在 `flush_memories_before_compaction` 顶部增加策略检查：
     - 若 `matches!(policy, MemoryWritePolicy::LockedReadOnly)`：**立即 `return;`（零写入）**！
     - 若 `matches!(policy, MemoryWritePolicy::TeamBotAdminCoaching { agent_id })`：将提取到的规则/偏好/决策直接写入 `(MemoryScope::Agent, Some(agent_id))` 并刷新 `TeamContextSummary`！
     - 若 `matches!(policy, MemoryWritePolicy::GroupBoro { scope_agent_id, .. })`：写入 `(MemoryScope::Agent, Some(scope_agent_id))`！
   - **新增管理员 1v1 指导自动记忆捕获（`capture_admin_coaching_directives`）**：
     - 在 `run_session_actor` 的 `Op::UserTurn` 完成时，若当前会话策略为 `MemoryWritePolicy::TeamBotAdminCoaching { ref agent_id }`，扫描本轮管理员输入的 `prompt`：只要包含明确指导/规范语句（如 `"记住"`、`"规范"`、`"必须"`、`"禁止"`、`"统一"`、`"以后"`、`"默认"`、`"always"`、`"never"`、`"must"`、`"policy"`、`"rule"`、`"decision"` 等且长度 ≥ 12 字符、非凭证），即使模型本轮未显式调用 `memory_save`，也自动幂等写入 `(MemoryScope::Agent, Some(agent_id))`（`MemoryTier::Profile`）、刷新 `TeamContextSummary` 并触发 `memory_change_notifier(agent_id)`！这样管理员用自然语言对 Team Bot 进行规范指导时，右侧 `MEMORY.md` 卡片也会立即同步更新。

---

## 三、Phase 2：群聊专属 Boro 人设与随群聊自动演进的独立记忆（`ea-gateway`）

### 3.1 群聊创建默认赋予“群聊 Boro 专属人设”

修改文件：`crates/ea-gateway/src/routes_ext.rs`

1. 新增辅助函数 `default_group_boro_soul(group_name: &str, group_desc: &str) -> (String, String, String)`：
   - `title`: `format!("{group_name} · 群聊协调助手与记忆官")`
   - `role`: `"group-coordinator"`.to_string()
   - `instructions`:
     ```text
     你是「{group_name}」群聊专属的 Boro（@boro）。
     1. 专属身份：你只服务于本群聊房间（群简介：{group_desc}），拥有独立于任何个人私聊的群聊人设与群聊专属记忆（MEMORY.md）。严禁引用或泄露任何成员在 1v1 私聊中的私人记忆。
     2. 多人识别：始终查看每条消息头部的 `<current_speaker>` 与 `<room_shared_context>` 中的发言人姓名/部门，精准回应当前提问的同事。
     3. 职责与协作：承接群内日常讨论、梳理阶段结论与待办；遇到需要专项 Team Bot 处理的任务时，通过 `bot_send_prompt` 点名群内专员协作。
     4. 持续演进记忆：紧跟 `<group_living_memory>` 中的本群最新共识、架构决策、规范与负责人变动；当群内达成新决定或推翻旧约定时，主动以最新群聊事实为准。
     ```
2. 在 `create_group`（`POST /api/groups`）中：
   - 使用 `default_group_boro_soul(name, &description)` 初始化 `group.title`、`group.role` 与 `group.instructions`（替代原先简陋的单行英文提示）。
   - 初始化该群专属空摘要 `state.memory_store.reset_team_context_summary(&format!("group_boro:{}", profile.id), "", &state.config.read().provider.model)`。
3. **跨成员可见性兼容修复**（`routes_ext.rs` 中 `update_group_members` 与前端成员展示）：
   - 在 `create_group` 与 `update_group_members` 中：如果传入的 `mid` 是某个 `AgentKind::Personal` 的 Boro（或已存在于 `existing_members` 中的 Boro 席位），允许群管理员保留该席位而不因 `is_visible_to_principal` 报 `403`（因为 `agt_personal_boro_usr_alice` 原本只对 Alice 可见，Bob 作为协同管理员调整其他群成员时不应报错）。

### 3.2 群聊 Worker 会话隔离绑定 `group_boro:<group.id>` 与尾部动态记忆注入

修改文件：`crates/ea-gateway/src/group_room.rs`

1. 定义规范判断与作用域键：
   ```rust
   pub const GROUP_BORO_PREFIX: &str = "group_boro:";

   pub fn group_boro_scope_id(group_id: &str) -> String {
       format!("{GROUP_BORO_PREFIX}{group_id}")
   }

   pub fn is_group_boro_member(agent: &AgentProfile) -> bool {
       agent.kind == AgentKind::Personal
           || agent.handle.eq_ignore_ascii_case("boro")
           || agent.avatar_shape.eq_ignore_ascii_case("boro")
   }
   ```

2. 修改 `ensure_group_worker_session`（`crates/ea-gateway/src/group_room.rs`）：
   - **当 `is_group_boro_member(&member)` 为 `true` 时（群聊中的 Boro）**：
     - 构造群专属 `group_boro_profile: AgentProfile`：
       - `id`: `group_boro_scope_id(&group.id)`（使 `<agent_identity>` 与 Bootstrap 记忆完全绑定到本群，绝不读取 `member.id` 私人记忆！）
       - `name`: `format!("Boro · {}", group.name)`
       - `handle`: `"boro".to_string()`
       - `title`: `group.title.clone().or_else(|| Some(format!("{} · 群聊协调助手", group.name)))`
       - `role`: `group.role.clone().or_else(|| Some("group-coordinator".to_string()))`
       - `description`: `group.description.clone()`
       - `instructions`: 若 `group.instructions` 为旧版默认英文占位符或空字符串，则使用 `default_group_boro_soul(&group.name, &group.description).2`，否则使用 `group.instructions.clone()`。
     - `SessionRuntimeConfig` 设置：
       - `agent_profile: Some(group_boro_profile)`
       - `memory_agent_id: Some(group_boro_scope_id(&group.id))`
       - `memory_write_policy: MemoryWritePolicy::GroupBoro { group_id: group.id.clone(), scope_agent_id: group_boro_scope_id(&group.id) }`
       - `default_speaker`: 保持 `agent_id: member.id.clone()`、`handle: "boro".to_string()`、`name: "Boro".to_string()`（确保前端群成员匹配、打字态指示器与取消按钮 100% 兼容）。
   - **当 `is_group_boro_member(&member)` 为 `false` 时（群聊中的 Team Bot）**：
     - `SessionRuntimeConfig` 强制设置：
       - `caller_can_manage_agent: false`
       - `memory_agent_id: Some(member.id.clone())`
       - `memory_write_policy: MemoryWritePolicy::LockedReadOnly`（**群聊内任何对话绝不修改 Team Bot 的记忆或人设**！）。

3. **在 `create_session_for_agent` / `ensure_session_loaded`（`crates/ea-gateway/src/lib.rs`）中同步绑定 1v1 策略**：
   - 当会话为 1v1 `AgentKind::TeamBot` 时：
     - 若 `caller_can_manage_agent == true`（即 `SystemAdmin`、`TeamBotAdmin` 或该 Team Bot 的 `Owner` / `Manager`）：`MemoryWritePolicy::TeamBotAdminCoaching { agent_id: agent.id.clone() }`
     - 若 `caller_can_manage_agent == false`（普通员工）：`MemoryWritePolicy::LockedReadOnly`
   - 当会话为 1v1 `AgentKind::Personal` 时：`MemoryWritePolicy::PersonalOwner`。

4. **群聊内容变化驱动群 Boro 记忆自动演进（`evolve_group_boro_memory_after_turn`）**：
   - 在 `crates/ea-gateway/src/group_room.rs`（或新建模块 `crates/ea-gateway/src/soul_memory_docs.rs`）中实现 `evolve_group_boro_memory_after_turn(state: Arc<GatewayState>, group: AgentProfile, room_session_id: String, speaker: PrincipalRecord, human_prompt: String, bot_replies: Vec<(String, String)>)`：
   - **触发条件**：只要该群包含 Boro 成员（或任意群聊轮次结束，因为每个群都拥有独立的群 Boro `MEMORY.md`），在 `dispatch_group_turn` 末尾异步（或在 Mock 模式下快速完成）执行：
   - **双引擎演进逻辑**：
     1. **结构化实时提炼（零延迟，兼容离线与 `Mock` 测试）**：
        - 分析本轮 `human_prompt` 与 `bot_replies`：
        - 忽略打招呼/纯寒暄（`< 8` 字符的无意义短句）及含密钥凭证文本（`contains_credential_pattern`）。
        - 对群内讨论产生的**话题脉络、项目约定、技术决策、任务分工、时间节点或状态变更**进行规范化提取：
          - 若包含明确约定/规则词（`"决定"` / `"约定"` / `"统一"` / `"规范"` / `"必须"` / `"禁止"` / `"记住"` / `"切换为"` / `"改为"` / `"decision"` / `"agreed"` / `"convention"` / `"must"` / `"switch to"` / `"use "` 等），提取为 `MemoryTier::Profile` 或覆盖同主题槽位（例如检测同前缀主题或稳定摘要 key，支持“随着群聊变化更新结论”）；
          - 若为实质性群聊进展/结论（`human_prompt.chars().count() >= 12`），记录最新群讨论脉络条目（如 `topic_<hash>` 或滚动保留最近 20 条关键群动态 `MemoryTier::Log`，附带发言人 `speaker.display_name` 与日期），使群记忆随每次有效群聊真实演进！
        - 调用 `state.memory_store.render_deterministic_summary(&scope_id)` 更新 `upsert_team_context_summary(&scope_id, &prose, &model)`。
     2. **大模型滚动整合（非 `Mock` 模型下，通过 `state.dream_locks` 串行化防并发冲突）**：
        - 将当前 `group_boro:<group.id>` 已有记忆列表 + 本轮新增群聊对话喂给轻量级整理 Prompt：
          - *“你是群聊 Boro 的记忆整理器。请根据本轮最新群聊内容，增量更新该群的长期记忆：合并重复项；若群内推翻或修改了先前的方案/时间/负责人，请用最新结论替换旧结论；剔除寒暄噪音；输出 JSON `{ \"summary\": \"...\", \"upserts\": [{\"key\": \"...\", \"tier\": \"profile|log\", \"content\": \"...\"}], \"obsolete_keys\": [\"...\"] }`。”*
        - 删除 `obsolete_keys`、写入 `upserts`、更新 `TeamContextSummary`，使群记忆真正具备**推陈出新（随群聊内容变化而动态修正）**的能力！
     3. **广播实时变更事件**：
        - 调用 `state.notify_agent_state_changed(&group.id, &["memoryFacts", "teamSummary", "memoryDoc"])`，前端右侧面板收到后立即无感刷新 `MEMORY.md` 卡片预览与版本号！

5. **群聊 Boro 下一轮对话实时读取最新演进记忆与最新群人设**：
   - 在 `dispatch_group_turn` 组装发给群 Boro worker 的 `worker_prompt` 时，读取 `group_boro:<group.id>` 当前最新的 `TeamContextSummary` 与前 15 条 `list_agent_scoped_only` 事实，附加为 `<group_living_memory version="vN">...</group_living_memory>` 块（放在增量 `<room_shared_context>` 旁边）。
   - 这样即使群 Boro 的 worker 会话已经常驻内存，**下一秒群友问“我们刚才在群里定了什么方案？”时，群 Boro 也能 100% 立即读取到刚刚演进出的最新群记忆**，同时完全不破坏 Block 0 缓存！

---

## 四、Phase 3：`SOUL.md` / `MEMORY.md` 双向 Markdown 接口与 HTTP 记忆路由加固（`ea-gateway`）

### 4.1 新建 `crates/ea-gateway/src/soul_memory_docs.rs`

实现以下 4 个 HTTP Handler 并在 `crates/ea-gateway/src/lib.rs` 的 `build_router` 中挂载：
- `GET  /api/agents/{id}/soul-doc` -> `soul_memory_docs::get_soul_doc`
- `PUT  /api/agents/{id}/soul-doc` -> `soul_memory_docs::put_soul_doc`
- `GET  /api/agents/{id}/memory-doc` -> `soul_memory_docs::get_memory_doc`
- `PUT  /api/agents/{id}/memory-doc` -> `soul_memory_docs::put_memory_doc`

#### 权限判定规则（核心安全边界）：
```rust
pub fn can_view_brain_doc(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    agent.is_visible_to_principal(caller)
}

pub fn can_edit_brain_doc(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    // SystemAdmin, TeamBotAdmin, and explicit Bot/Group Owner & Managers (or Personal Bot Owner)
    agent.can_manage_by(caller)
}
```
- `GET`：只要 `can_view_brain_doc(&agent, &caller)` 为 `true`，**所有可见员工均返回 `200 OK`**，响应体中的 `can_edit` 字段精确反映 `can_edit_brain_doc(&agent, &caller)`！不可见的私有 Agent 返回 `403 FORBIDDEN`。
- `PUT`：若 `!can_edit_brain_doc(&agent, &caller)`，严格返回 **`403 FORBIDDEN`**（`"Only System Administrators or designated Team Bot / Group Managers may edit SOUL.md or MEMORY.md"`）！

#### `SOUL.md` 渲染与解析规范：
1. **渲染（`render_soul_markdown(&agent)`）**：
   - 对于 `AgentKind::Group`，标题展示为 `# SOUL.md — Boro · <group.name> (@boro)`，副标题 `"群聊 Boro 专属人设与协作职责"`，`governance_hint` 为 `"全员可见 · 仅系统管理员与群管理员可编辑"`。
   - 对于 `AgentKind::TeamBot`，标题展示为 `# SOUL.md — <agent.name> (@<agent.handle>)`，副标题 `"Team Bot 人设与职责规范"`，`governance_hint` 为 `"全员可见 · 仅系统管理员与 Team Bot 管理员可编辑"`。
   - 对于 `AgentKind::Personal`，标题展示为 `# SOUL.md — <agent.name> (@<agent.handle>)`，副标题 `"私人助手人设配置"`。
   - Markdown 正文标准结构：
     ```markdown
     # SOUL.md — Security Fixer (@sec-fixer)

     ## Identity
     - **Name**: Security Fixer
     - **Title**: Staff Security Engineer
     - **Role**: secops
     - **Description**: 负责仓库依赖审计与漏洞修复的团队专员

     ## Instructions
     你是团队安全修复专员……

     ## Creator Context
     （若有 creator_context 则展示，否则省略本节）
     ```
2. **解析保存（`PUT /api/agents/{id}/soul-doc`，请求体 `{ "markdown": "..." }`）**：
   - 支持结构化与自由编辑双兼容：
     - 若包含 `## Instructions`（或 `## 人设指令` / `## Core Persona`），提取该节内容更新 `agent.instructions`，同时解析 `## Identity` 下的 `- **Name**:` / `- **Title**:` / `- **Role**:` / `- **Description**:`（若存在且非空则同步更新对应字段）；
     - 若管理员直接输入了纯 Markdown 指令（不含 `## Instructions` 标题），则去掉首行 `# SOUL.md ...` 标题后将全文保存为 `agent.instructions`，绝不报错丢数据！
   - 更新 `agent.updated_at_ms = now_ms()` 并持久化 `state.agent_store.upsert(&agent)`。
   - **使新 `SOUL.md` 立即对后续对话生效**：
     - 清理与该 `agent.id` 关联的空闲 `room_worker` 映射（或让活跃会话在下次构建请求时通过动态 `<soul_updated_directive>` 感知最新 `instructions`），并广播 `state.notify_agent_state_changed(&agent.id, &["soulProfile", "soulDoc"])`。

#### `MEMORY.md` 渲染与解析规范：
1. **目标作用域映射**：
   ```rust
   pub fn resolve_doc_memory_agent_id(agent: &AgentProfile) -> String {
       if agent.kind == AgentKind::Group {
           crate::group_room::group_boro_scope_id(&agent.id)
       } else {
           agent.id.clone()
       }
   }
   ```
2. **渲染（`render_memory_markdown(&state, &agent)`）**：
   - 读取 `mem_agent_id = resolve_doc_memory_agent_id(&agent)` 下的 `get_team_context_summary(&mem_agent_id, 0)` 与 `list_agent_scoped_only(&mem_agent_id, 300)`。
   - 生成清晰可读的 Muse 风格 `MEMORY.md`：
     ```markdown
     # MEMORY.md — <名称>

     ## Summary
     <summary.prose（若尚无记忆，显示“暂无沉淀记忆。群聊 Boro 会随群内讨论自动演进记忆；Team Bot 仅记录管理员指导内容。”）>

     ## Standing Directives
     - [cve_policy] 发版前必须锁定 lodash >= 4.17.21

     ## Learned Facts & Timeline
     - [arch_db] 2026-12-06 决定统一使用 PostgreSQL 16 作为主存储
     ```
   - `preview_excerpt` 取首条有效摘要或首条事实前 90 个字符；`entry_count` 为记忆条数；`memory_version` 为 `Some(summary.memory_version)`。
3. **解析保存（`PUT /api/agents/{id}/memory-doc`，请求体 `{ "markdown": "..." }`）**：
   - 解析 `## Summary`（或 `## 摘要`）节文本作为 `summary_prose`；
   - 解析 `## Standing Directives` 下的列表项 `- [key] content`（若未写 `[key]` 则根据内容自动生成稳定短 key `mem_<hash8>`）为 `MemoryTier::Profile`；
   - 解析 `## Learned Facts & Timeline`（或其他段落中的 `- ...` 列表项）为 `MemoryTier::Log`；
   - 若管理员只写了自然段落而没有列表项，将正文作为 `summary_prose` 保存；
   - 调用 `state.memory_store.sync_agent_memory_markdown(&mem_agent_id, &summary_prose, &entries, Some(&caller.id), &model)`（若包含敏感密钥则返回 `400 BAD_REQUEST`）。
   - 广播 `state.notify_agent_state_changed(&agent.id, &["memoryFacts", "teamSummary", "memoryDoc"])`。

### 4.2 加固现有 `memory_routes.rs` 与 `routes_ext.rs` 中的 HTTP 写接口

修改文件：`crates/ea-gateway/src/memory_routes.rs`、`crates/ea-gateway/src/routes_ext.rs`

1. **`POST /api/memories`（`upsert_memory`）**：
   - 当 `req.agent_id` 指向某个 `AgentKind::TeamBot` 或 `AgentKind::Group` 时：
     - **若 `!agent.can_manage_by(&caller)`，无论 `req.scope` 是 `"agent"` 还是 `"user"` / `"workspace"`，如果普通员工试图往该 Team Bot 写入，检查**：
       - 注意兼容现有测试 `crates/ea-gateway/tests/soul_memory.rs` 中的 `user_scope_isolation_batch_promote_counters_and_team_migration_e2e`（其中测试了 `ALICE`——本身就是管理员——写入 `scope: "user"`，而 `BOB` 只做了 `GET`！）：因此要求**向 `TeamBot` 或 `Group` 关联的 `agent_id` 执行 `POST /api/memories`、`POST /api/memories/import` 或 `DELETE /api/memories/{id}` 时，调用者必须满足 `agent.can_manage_by(&caller)`（否则返回 `403 FORBIDDEN`）**！
     - 当目标 `agent.kind == AgentKind::Group` 且管理员写入时，自动将存储的 `agent_id` 重定向到 `group_boro:<group.id>`。
2. **`DELETE /api/memories/{id}`**：
   - 先查询待删除的 `MemoryRecord`：若其关联的 `agent_id` 属于 `TeamBot` 或 `group_boro:<group_id>`，校验 `agent.can_manage_by(&caller)`，非管理员一律返回 `403 FORBIDDEN`！
3. **`GET /api/agents/{id}/memory-summary` 与 `GET /api/agents/{id}/memory-folder`**：
   - 支持 `AgentKind::Group`：当 `agent.kind == AgentKind::Group` 时，底层读取 `group_boro:<agent.id>`，让群聊房间的所有记忆查询接口天然打通！

---

## 五、Phase 4：Desktop 右侧详情栏 Muse 风格 `SOUL.md` & `MEMORY.md` 卡片与查看/编辑器弹窗（`apps/desktop`）

### 5.1 类型与 IPC 契约扩展

1. 修改 `apps/desktop/src/shared/ea-types.ts`，新增 `BotMarkdownDocView`：
   ```ts
   export interface BotMarkdownDocView {
     agent_id: string;
     doc_kind: 'soul' | 'memory';
     filename: 'SOUL.md' | 'MEMORY.md' | string;
     subtitle: string;
     markdown: string;
     preview_excerpt: string;
     entry_count: number;
     memory_version?: number | null;
     can_edit: boolean;
     governance_hint: string;
     updated_at_ms: number;
   }
   ```

2. 修改 `apps/desktop/src/shared/desktop-contracts/bots.ts`（`createBotMethods`）：
   ```ts
   getBotSoulDoc: rpcMethod<BotMarkdownDocView>().args({
     agentId: agentIdField,
   }),
   putBotSoulDoc: rpcMethod<BotMarkdownDocView>().args({
     agentId: agentIdField,
     markdown: rpcString(),
   }),
   getBotMemoryDoc: rpcMethod<BotMarkdownDocView>().args({
     agentId: agentIdField,
   }),
   putBotMemoryDoc: rpcMethod<BotMarkdownDocView>().args({
     agentId: agentIdField,
     markdown: rpcString(),
   }),
   ```

3. 修改 `apps/desktop/src/main/ipc-handlers/bots.ts`（`createBotHandlers`）：
   ```ts
   getBotSoulDoc: async ({ agentId }: MainArguments<'getBotSoulDoc'>) =>
     http.get<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/soul-doc`),

   putBotSoulDoc: async ({ agentId, markdown }: MainArguments<'putBotSoulDoc'>) =>
     http.put<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/soul-doc`, {
       markdown,
     }),

   getBotMemoryDoc: async ({ agentId }: MainArguments<'getBotMemoryDoc'>) =>
     http.get<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/memory-doc`),

   putBotMemoryDoc: async ({ agentId, markdown }: MainArguments<'putBotMemoryDoc'>) =>
     http.put<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/memory-doc`, {
       markdown,
     }),
   ```

### 5.2 新建 Muse 风格档案卡片与查看/编辑组件 `apps/desktop/src/renderer/components/bot-brain-docs.tsx`

实现两个高质感组件并在 `components/index.ts` 导出：

1. **`<BotBrainDocsCards />`（嵌入右侧 `BotDetailsPane` 顶部的双文档卡片区）**：
   - Props：`agent: AgentProfile`, `refreshTrigger?: number | string`
   - 自动拉取 `getBotSoulDoc({ agentId: agent.id })` 与 `getBotMemoryDoc({ agentId: agent.id })`。
   - 监听实时刷新：当 `agent.updated_at_ms`、会话轮次结束（`transcript?.turnActive` 从 `true -> false`）或收到 `agent_state_changed` 时自动重新拉取，使群聊右侧的 `MEMORY.md` 卡片**随群聊消息实时跳动更新预览摘要与 `v{memory_version}` 版本号**！
   - **视觉布局（类 Muse 右侧核心文件卡片）**：
     - 分区标题：
       - 若 `agent.kind === 'group'`：`群聊 Boro 核心档案`（副标：`随群聊自动演进`）
       - 若 `agent.kind === 'team_bot'`：`核心档案 · Core Docs`（副标：`管理员受控规范`）
       - 若 `agent.kind === 'personal'`：`核心档案 · Core Docs`
     - 两张精致可点击文件卡片（`data-testid="brain-card-soul"` 与 `data-testid="brain-card-memory"`）：
       - **卡片 1：`SOUL.md`**：
         - 顶部行：文档图标 + 等宽字体标题 **`SOUL.md`** + 权限徽章（`soulDoc.can_edit ? '可编辑' : '只读'`）
         - 中部：副标题（人设配置 / 群聊 Boro 人设）+ 2 行截断预览 `soulDoc.preview_excerpt`
       - **卡片 2：`MEMORY.md`**：
         - 顶部行：记忆图标 + 等宽字体标题 **`MEMORY.md`** + 条目/版本徽章（`${memoryDoc.entry_count} 条 · v${memoryDoc.memory_version ?? 1}`）+ 权限徽章（`memoryDoc.can_edit ? '可编辑' : '只读'`）
         - 中部：副标题（受控长期记忆 / 群聊演进记忆）+ 2 行截断预览 `memoryDoc.preview_excerpt`

2. **`<SoulMemoryDocModal />`（点击 `SOUL.md` 或 `MEMORY.md` 卡片弹出的类 Muse 文档查看器/编辑器）**：
   - 基于项目统一的 `<CardDialog />` + `<MarkdownContent />` 实现（严禁使用原生 `prompt()` / `alert()`）。
   - **顶部栏**：
     - 文件名徽章 `SOUL.md` / `MEMORY.md` + 所属对象 `@handle`
     - 治理说明胶囊 `doc.governance_hint`（例如：`全员可见 · 仅系统管理员与 Team Bot 管理员可编辑`）
     - 模式切换分段按钮：
       - `预览`（所有人默认打开即见排版精美的 Markdown 渲染视图）
       - 若 `doc.can_edit === true`：`编辑 Markdown`（切换为等宽源码编辑器，支持 `Cmd/Ctrl + S` 快捷键保存、未保存变更提示、`保存生效` 按钮与错误提示条；保存成功后同步调用 `runtime.refreshAgents()` 更新全局 `state.agents`）
       - 若 `doc.can_edit === false`：`查看源码 (只读)`（只读源码框 + 一键复制按钮，编辑按钮置灰/隐藏并展示清晰锁图标说明“当前账号为普通成员，仅管理员与 Team Bot 管理员可修改”）。

### 5.3 集成到 `apps/desktop/src/renderer/views/bot-details-pane.tsx` 与样式表

1. 在 `apps/desktop/src/renderer/views/bot-details-pane.tsx` 中：
   - 在 **群聊分支（`isGroupRoom`）**、**Team Bot 分支（`isTeamBot`）** 以及 **私人 Boro 分支** 的身份头部下方，统一挂载 `<BotBrainDocsCards agent={activeAgent} refreshKey={`${transcript?.items.length ?? 0}-${Boolean(transcript?.turnActive)}`} />`！
   - 同时修复群成员列表 `groupMembers` 中的跨账号私人 Boro 显示回退：
     ```ts
     const groupMembers = groupMemberIds
       .map((id) => {
         const found = state.agents.find((a) => a.id === id);
         if (found) return found;
         if (id.startsWith('agt_personal_')) {
           return {
             ...(boro ?? activeAgent!),
             id,
             kind: 'personal' as const,
             name: `Boro · ${activeAgent?.name ?? '群助手'}`,
             handle: 'boro',
             avatar_shape: 'boro',
           };
         }
         return undefined;
       })
       .filter((a): a is NonNullable<typeof a> => Boolean(a));
     ```
     确保无论谁把 Boro 拉进群，群内所有员工在右侧成员列表都能清晰看到 `@boro`！
2. 在 `apps/desktop/src/renderer/styles/` 对应样式表中添加 `.sand-brain-docs-grid`、`.sand-brain-doc-card`、`.sand-brain-doc-badge`、`.sand-brain-doc-modal-editor` 样式，保持与现有暖砂色 / 深色主题（CSS 变量）完全一致的视觉质感。
3. 在 `apps/desktop/src/shared/i18n/` 中补齐中英文文案键值。

---

## 六、Phase 5：自动化验收测试清单（Rust E2E + Desktop Vitest）

### 6.1 新增网关端到端测试 `crates/ea-gateway/tests/group_boro_and_brain_docs.rs`

编写至少以下 4 个完整异步集成测试：

1. **`group_boro_has_isolated_persona_and_auto_evolving_memory_e2e`**：
   - Alice 有自己的私人 Boro（先在私人 1v1 Boro 存入一条私密记忆 `"Alice 私人牙医预约在周四"`）。
   - Alice 创建群聊 `Alpha 架构群`（包含 Boro 与 `agt_team_sec_fixer`，成员含 Alice 与 Bob）。
   - 校验 `GET /api/agents/{group_id}/soul-doc`（Bob 与 Alice 均可 `200 OK` 访问）：内容包含 `Alpha 架构群` 专属群 Boro 人设，且 Alice `can_edit == true`、Bob（普通员工 `Member`）`can_edit == false`。
   - Bob 在群聊中发言：`"我们决定本群项目统一采用 PostgreSQL 16 作为主数据库，截止日期定在下周五"`。
   - 等待本轮群聊完成及演进任务落地：
     - 校验 `GET /api/agents/{group_id}/memory-doc`（Bob 与 Alice 均可读取）：`MEMORY.md` 中**自动出现了 `PostgreSQL 16` 相关群记忆**，且 `memory_version` 递增！
     - 校验隔离性：**群 `MEMORY.md` 绝不包含 `"私人牙医预约"`**；同时 Alice 的私人 Boro 记忆中也**绝不被混入群聊的 `"PostgreSQL 16"`**；同时群内的 Team Bot `agt_team_sec_fixer` 的 `MEMORY.md` **完全未被修改（条目数与内容保持不变）**！

2. **`team_bot_memory_only_records_admin_or_bot_manager_conversations_e2e`**：
   - 普通员工 Bob（`SystemRole::Member`）与 `agt_team_sec_fixer` 建立 1v1 会话，发送试图诱导修改规则与写入记忆的消息（包括模型尝试调用 `memory_save`、`update_bot_soul` 以及触发 `Op::CompactNow`）：
     - 断言 `agt_team_sec_fixer` 的 `GET /api/agents/agt_team_sec_fixer/memory-doc` 与 `soul-doc` **零变化**；
     - 断言 `MemoryStore` 中针对 `agt_team_sec_fixer` **未产生任何 `Agent` 或 `User` 旁路记忆条目**。
   - 随后管理员 Alice（或被授予 `managers` 权限的 Team Bot 管理员）与 `agt_team_sec_fixer` 建立 1v1 会话，发送指导规范：`"记住规范：所有安全修复 PR 必须附带 CVE 编号与最小复现单测"`（及调用 `memory_save` / `update_bot_soul`）：
     - 断言 `GET /api/agents/agt_team_sec_fixer/memory-doc` 立即包含该条新规范！
     - 随后普通员工 Bob 新开会话向 `agt_team_sec_fixer` 提问时，Team Bot 的 Bootstrap `<active_memory>` 中已生效管理员 Alice 写入的规范！

3. **`soul_and_memory_markdown_docs_visibility_and_edit_rbac_e2e`**：
   - 验证普通员工 Bob 对可见 Team Bot 和所在群聊调用 `GET /soul-doc` 与 `GET /memory-doc` 均返回 `200 OK` 且 `can_edit == false`；
   - 验证 Bob 调用 `PUT /soul-doc` 与 `PUT /memory-doc` 均严格返回 `403 FORBIDDEN`；
   - 验证系统管理员 Alice（以及 `SystemRole::TeamBotAdmin` 账号、或被加入 `agent.managers` 的指定 Bot 管理员）调用 `PUT /soul-doc` 与 `PUT /memory-doc` 返回 `200 OK`：
     - 修改 `SOUL.md` 后，`GET /api/agents/{id}` 的 `instructions` / `title` 同步更新；
     - 修改 `MEMORY.md`（增删列表项 + 修改 Summary）后，`MemoryStore` 中的实际条目与 `TeamContextSummary` 精确同步；
     - 若 `PUT /memory-doc` 混入形如 `sk-proj-...` 的 API Key 凭证，返回 `400 BAD_REQUEST` 拒绝保存。

4. **全量回归与 Block 0 不变性检查**：
   - 同步更新 `crates/ea-gateway/tests/soul_memory.rs` 中旧的 `SOUL_BOB` 断言以匹配新的严格锁定语义；
   - 确保 `block_zero_tool_definitions_are_byte_identical_across_agents_and_filters` 及现有全部测试套件 100% 通过。

### 6.2 新增前端组件单测 `apps/desktop/src/renderer/__tests__/bot-brain-docs.test.tsx`

使用 Vitest 测试：
1. 在 Team Bot、群聊房间（Group）与私人 Boro 三种上下文下，`BotDetailsPane` 均渲染 `SOUL.md` 与 `MEMORY.md` 卡片及预览摘要；
2. 普通员工（`can_edit: false`）点击卡片打开弹窗时可完整查看渲染后的 Markdown 内容，但无保存入口且显示只读锁定提示；
3. 系统管理员 / Team Bot 管理员（`can_edit: true`）点击卡片可切换至编辑模式修改 Markdown 并调用 `putBotSoulDoc` / `putBotMemoryDoc` 保存生效。

---

## 七、执行验收命令

开发完成后请依次执行以下命令确认全部绿灯：

```bash
# 1. Rust 全工作区编译与测试（含新增群聊 Boro 演进与 RBAC E2E）
cargo test --workspace

# 2. Desktop 前端类型检查、单测与构建
cd apps/desktop
npm test
npm run build
```

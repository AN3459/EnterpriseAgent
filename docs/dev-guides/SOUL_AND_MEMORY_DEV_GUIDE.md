# EnterpriseAgent Bot SOUL 与 MEMORY 生成体系完备化开发指南

> 历史设计。Team Bot 已改为从管理员私聊中按语义学习，不要求“记住”口令。个人助手类型、长期记忆来源与团队记忆权限的现行约定见 [系统关键设计](SYSTEM_DESIGN.md)。与该文档冲突的旧方案已废止。

> **致下一会话开发模型的执行指令（Read First）**
> 本文档基于本机两份专项分析报告 `/Users/zhangchenhao/Documents/ChatGPT/grokbot/docs/grok-bot-feature-reverse/08-soul-generation`、`/Users/zhangchenhao/Documents/ChatGPT/grokbot/docs/grok-bot-feature-reverse/09-memory-generation`（含 `soul-memory-evidence.json` 中 `0.75.0` 与 `1.4.0` 的 50 处字节证据与探针断言），并结合本地开源执行端 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build/crates/codegen/xai-grok-memory`（补齐桌面端报告中标注“待执行端取证”的自动抽取与归并算法），制定了融入当前 `/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent` 项目的完整增量开发规范。
>
> **核心铁律（编码前必读）**：
> 1. **100% 保持既有测试绿灯**：当前仓库已完成 `GROK_BOT_DEV_GUIDE.md`、`MULTI_USER_CONCURRENCY_DEV_GUIDE.md` 与 `TEAM_BOT_COMPLETION_DEV_GUIDE.md`。新增字段一律通过 `#[serde(default)]` 与 SQLite `ALTER TABLE ... ADD COLUMN` 向后兼容迁移，确保 `cargo test --workspace` 与 `cd apps/desktop && npm test && npm run build` 全部通过。
> 2. **严守 Block 0 KV Cache 字节级一致性**：若在 `crates/ea-core/src/context.rs` 的 `static_tool_definitions()` 中扩展工具参数或新增内置工具，**必须对所有会话、所有个人/团队/群聊 Bot 保持 100% 静态一致**（确保 `block_zero_tool_definitions_are_byte_identical_across_agents_and_filters` 单测持续通过，守护内网 Mac Studio `Qwen 3.8 Next` 显存前缀复用）。
> 3. **隐私、凭据与治理红线**：
>    - 外部记忆导入与 `memory_save` 必须拦截 API Key / 私钥等凭据类文本；
>    - 员工与 Team Bot 交互产生的个人偏好必须落入 `MemoryScope::User`（按 `(principal_id, agent_id)` 隔离），绝不跨员工泄露；
>    - 非管理员对 Team Bot 发起的 SOUL 修改或共享记忆写入必须进入现有的 `team_review_items` 待审队列（`untrusted_team_memory`）；
>    - 实时变更通知帧（`AgentStateChanged`）只允许携带 `agent_id` 与 `families` 类别名，**严禁在广播帧中夹带任何记忆明文**。

---

## 1. 核心机制还原与差距对标（`08-soul` + `09-memory` + `xai-grok-memory`）

通过交叉比对 Grok Bot `0.75.0` / `1.4.0` 桌面端报告与 `grok-build` 执行端源码，可以明确：**Grok Bot 并非在客户端硬编码读写静态的 `SOUL.md` 或 `MEMORY.md` 文件**，而是采用了一套结构化身份初始化 + 分层记忆文件夹（`Profile` + `Logs/Journal`）+ 多通道自动生成与归并体系：

| 模块域 | Grok Bot 真实产品与技术机制 | 当前 `EnterpriseAgent` 现状与差距 | 本次增量落地目标 |
| :--- | :--- | :--- | :--- |
| **A. Bot SOUL 生成与初始化 (`08-soul-generation`)** | 1. 身份模型包含四元组 `name`、`description`、`title`（职位头衔）、`role`（职能标签）；<br>2. 角色与工具选择经字面量安全的 `creatorContext` 构造器（保留 `$` 原义）送入 `CreateFromTemplate`；<br>3. 模板配方包含 `routines`、`plugins(MCP)`、`memories`、`skills`（入门技能受信任源门控）；支持**服务端原子接管（`setup_handled_by_server`）**与**桌面双文本回退（`template_import`：`modelText` 与 `visibleRichText` 分离，带 `isSetupSendSuppressed` 防重发）**；<br>4. 普通新 Bot 支持首条指令、提示词式名称直发、或空输入 Kickstart 引导；个人 Bot 支持在聊天中直接嘱咐修改长期职责，Team Bot 仅允许 Owner/Manager 修改身份。 | 1. `AgentProfile` 缺少 `title`、`role`、`creator_context`、`template_id`、`setup_completed`；<br>2. 无模板配方中心（`BotTemplateRecipe`）与 `from-template` 初始化链路；<br>3. `Op::UserTurn` 不支持“模型输入提示词（`prompt`）”与“气泡展示富文本（`display_text`）”分离；<br>4. 个人 Bot 缺少在对话中自我更新职责边界的结构化工具（`update_bot_soul`）。 | 1. 补齐四元身份 Schema、字面量安全 `creatorContext` 构造器与企业模板库；<br>2. 实现 `POST /api/agents/from-template`（服务端接管 + `template_import` 回退 + 防重发守卫）；<br>3. 支持 `Op::UserTurn.display_text` 双通道消息与 Kickstart 首轮职责引导；<br>4. 新增 RBAC 受控的 `update_bot_soul` 工具。 |
| **B. 记忆分层结构与团队摘要 (`09-memory-generation` §2)** | 1. 单条事实 `MemoryFact` 含 `fact_id`、`text`、`learned_at_ms`；<br>2. 存储形态为 `MemoryFolder { profile, logs }`（`profile` 存长期核心准则，`log/journal` 存带日期的事件观察）；<br>3. 严格区分用户的 `user` 私有范围与团队共享范围；<br>4. 服务端维护带 `memory_version`、`generated_at_ms`、`prose`、`summary_model` 的 `TeamContextSummary` 散文摘要及待审 `untrusted_team_memory`。 | 1. `MemoryScope` 仅有 `Global | Workspace | Agent`，**缺失 `User`（员工与某 Bot 之间的个人偏好层）**；<br>2. 所有记忆扁平堆叠，无 `Profile` vs `Log/Journal` 分层，也未保留历史 `learned_at_ms`；<br>3. 无版本化的 `TeamContextSummary` 凝练摘要。 | 1. 新增 `MemoryScope::User`（按 `principal_id + agent_id` 隔离）与 `MemoryTier`（`Profile` / `Log` / `Journal`）及 `learned_at_ms`；<br>2. 新增 `agent_memory_summaries` 表生成版本化 `TeamContextSummary`，优化 Block 1 记忆注入结构。 |
| **C. 三大记忆生成管线 (`09-memory` §1, §4 + `xai-grok-memory`)** | 1. **从其他助手导入**：提供导出提示词，表单严格限制 `100,000` UTF-16 码元并拦截纯空白；目标优先级为 主个人 Bot -> 当前选中可用 Bot -> 最近活跃可用 Bot；发送双文本提示词逐条写 `user` 范围（`profile`/`log` 分层、保留日期、跳过重复与凭据）；<br>2. **模板初始化日志**：逐条以 `tier=journal` 写入并保留原日期，单条失败继续；<br>3. **自动抽取与归并（`flush.rs` & `dream.rs`）**：上下文压缩前静默提取新增决策/经验（`Pre-Compaction Flush`），后台/管理员触发 `Dream` 消解矛盾、相对日期转绝对日期并重算摘要。 | 1. 无跨助手记忆导入 UI、无 10 万 UTF-16 码元校验与目标 Bot 选择器；<br>2. 上下文达到 72% 触发 `maybe_compact_history` 时直接丢弃原文生成临时摘要，未将关键事实沉淀进持久 `MemoryStore`；<br>3. 无 `Dream` 反思归并与矛盾清理能力。 | 1. 在设置页落地完整的「从其他助手导入记忆」工作流（含 100,000 UTF-16 上限、目标选择算法、凭据过滤与双文本发送）；<br>2. 接入压缩前自动记忆提取（`Pre-Compaction Flush`）；<br>3. 实现 `POST /api/agents/{id}/dream` 反思归并与团队摘要重算。 |
| **D. 批量推广、转正迁移与 `1.4.0` 变更广播 (`09-memory` §3, §4)** | 1. 按 `fact_ids` 批量提交团队推广，回包精确区分 `新建`、`团队已有`、`保留私有` 三个计数；<br>2. 个人 Bot 转为 Team Bot 包含专门的 `MEMORY` 迁移阶段并展示保留/共享数量；<br>3. `1.4.0` 服务端推送仅含 `agent_id` 与 `families: ["memoryFacts"]` 的通知帧，协调器合并重复刷新，前端按账号槽位同时刷新个人事实与团队摘要双缓存。 | 1. 仅支持单条 `promote_memory`，无批量推广与三计数去重/脱敏统计；<br>2. `publish_agent(promote_to_team=true)` 直接改 `kind`，未隔离原主人的私人偏好记忆；<br>3. 无 `memoryFacts` 轻量级失效通知与账号槽位双缓存合并刷新。 | 1. 新增 `POST /api/memories/promote-batch` 返回三计数回执；<br>2. 升级个人转 Team Bot 的 `MEMORY` 清洗迁移阶段；<br>3. 新增 `EventMsg::AgentStateChanged` 与前端 `AppRuntime` 合并失效双缓存刷新器。 |

---

## 2. Phase 1：Bot SOUL 生成、角色上下文与模板配方初始化（对应 `08-soul-generation`）

### 2.1 扩展 Bot 四元身份 Schema 与双文本消息协议（`crates/ea-protocol/src/lib.rs` & `ea-types.ts`）

1. **在 `AgentProfile` 中新增向后兼容的 SOUL 身份与初始化字段**（均加 `#[serde(default)]`）：
   ```rust
   /// Job title displayed on profile cards and injected into `<agent_identity>` (e.g. "Staff Security Engineer").
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub title: Option<String>,
   /// Functional role tag (e.g. "secops", "sre", "backend", "product", "chief_of_staff").
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub role: Option<String>,
   /// Literal-preserved onboarding / template creator context.
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub creator_context: Option<String>,
   /// Source template ID and version when provisioned via `CreateFromTemplate`.
   #[serde(default, skip_serializing_if = "Option::is_none")]
   pub template_id: Option<String>,
   /// Marks whether server-side or `template_import` setup has already completed (`isSetupSendSuppressed` guard).
   #[serde(default)]
   pub setup_completed: bool,
   ```
   - 同步在 `UpdateAgentRequest`（`crates/ea-gateway/src/routes_ext.rs`）中支持局部更新 `title`、`role`；
   - 在 `crates/ea-core/src/context.rs` 的 `capture_workspace_bootstrap_full` 构造 `<agent_identity>` 时，若 `title` 或 `role` 非空，将其一并注入标签属性与正文中（不影响 Block 0）。

2. **支持“模型提示词 vs 用户可见富文本”双通道提交（`Op::UserTurn` & `EventMsg::TurnStarted`）**：
   - 在 `Op::UserTurn` 中增加两个可选字段：
     ```rust
     /// Clean human-facing text rendered in the chat transcript bubble when the underlying `prompt`
     /// carries verbose `template_import` or `memory_import` instructions for the model.
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub display_text: Option<String>,
     /// Origin tag: `"user"` | `"template_import"` | `"memory_import"` | `"kickstart"`.
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub initiator: Option<String>,
     ```
   - 在 `EventMsg::TurnStarted` 中同样透传 `display_text: Option<String>` 与 `initiator: Option<String>`：
     - 当 `display_text` 存在时，前端 `transcript-store` 渲染用户消息气泡优先显示 `display_text`，而后端 `SessionActor` 推入 `history` 发给 LLM 的仍然是完整的 `prompt`！
     - **防重复初始化守卫（对齐 `soul-template-send-guard`）**：若 `initiator.as_deref() == Some("template_import")` 且绑定的 `AgentProfile.setup_completed == true`，网关直接幂等忽略或返回已完成提示，绝不重复灌入模板指令！

### 2.2 字面量安全的 `creatorContext` 构造器与内置模板中心（新建 `crates/ea-gateway/src/templates.rs`）

1. **实现 `build_creator_context(role_label: Option<&str>, tool_labels: &[String]) -> String`（对齐报告 `08` 离线断言）**：
   - 若 `role_label`（去空白后）为空且 `tool_labels`（过滤空串后）为空，返回空字符串 `""`；
   - 若仅有 `role_label`，输出 `"Creator role: {role}"`；若仅有 `tool_labels`，输出 `"Preferred tools & connectors: {joined_tools}"`；若两者皆有则分两行拼接；
   - **关键细节**：全程使用纯字符串拼接而非正则替换，确保角色或工具名中包含 `$`（如 `"$PATH auditor"`、`"Cost <$100 Ops"`）时 **100% 保持字面量原样输出**！

2. **定义模板配方结构 `BotTemplateRecipe` 与内置目录**：
   ```rust
   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct TemplateMemorySeed {
       pub key: String,
       pub content: String,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub created_at_ms: Option<i64>,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct TemplateRoutineSeed {
       pub name: String,
       pub prompt: String,
       pub cron_expr: String,
       #[serde(default)]
       pub mode: AgentMode,
   }

   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct BotTemplateRecipe {
       pub id: String,
       pub version: String,
       pub kind: AgentKind,
       pub name: String,
       pub handle: String,
       pub title: String,
       pub role: String,
       pub description: String,
       pub instructions: String,
       pub avatar_color: String,
       /// Only recipes with `trusted_source == true` are allowed to auto-install/bind starter skills!
       pub trusted_source: bool,
       #[serde(default)]
       pub skills: Vec<String>,
       #[serde(default)]
       pub mcp_servers: Vec<String>,
       #[serde(default)]
       pub routines: Vec<TemplateRoutineSeed>,
       #[serde(default)]
       pub memories: Vec<TemplateMemorySeed>,
       #[serde(default)]
       pub suggested_prompts: Vec<String>,
   }
   ```
   - 内置至少 4 个高质量模板（如：`tpl_chief_of_staff` 个人幕僚助手、`tpl_secops_guardian` 安全漏洞巡检专员、`tpl_sre_oncall` 稳定性值班专员、`tpl_release_pm` 版本发布协调官）。
   - 暴露路由：
     - `GET /api/templates`：返回可用模板列表；
     - `POST /api/agents/from-template`：请求 `{ "template_id": String, "expected_version": Option<String>, "custom_name": Option<String>, "role_label": Option<String>, "tool_labels": Vec<String>, "prefer_server_setup": Option<bool>, "custom_recipe": Option<BotTemplateRecipe> }`：
       - **安全门控（对齐探针断言）**：若通过 `custom_recipe` 传入非受信外部配方（`trusted_source == false`），强制忽略其中的入门 `skills` 自动绑定，仅保留 `memories` 与基础人设；内置受信模板（`trusted_source == true`）正常绑定 `skills`；
       - 当 `prefer_server_setup.unwrap_or(true) == true`：服务端直接创建 `AgentProfile`（含拼好的 `creator_context`、`setup_completed = true`）、创建模板附带的 `routines`、并将每条 `memories` 以 `MemoryScope::Agent` + `MemoryTier::Journal` + 原始 `created_at_ms` 写入 `MemoryStore`（单条写入失败记日志并继续下一条 `continue-on-error`），返回 `{ "agent": profile, "setup_handled_by_server": true, "fallback_prompt": null, "visible_rich_text": null }`；
       - 当 `prefer_server_setup == false`：创建 `setup_completed = false` 的 `AgentProfile`，并生成供桌面端以 `initiator = "template_import"` 发送的 `{ "fallback_prompt": model_text, "visible_rich_text": summary_text }`（指示模型逐条以 `tier="journal"` 写入记忆并结合自身 `title`/`role` 向用户做首次自我介绍）。

### 2.3 普通新建 Bot 首轮 Kickstart 与对话式 `update_bot_soul` 工具
1. **新建自定义 Bot 的三种首轮分流（`apps/desktop` 新建 Bot 流程）**：
   - 有首条消息正文 -> 创建 Bot 后立即发送该首条消息；
   - 无正文但输入的 Bot 名称本身形似指令/提示词（长度 `>= 18` 字符或含动词短语如 `"帮我盯紧..."` / `"Monitor ..."`） -> 自动提取简短显示名创建 Bot，并将原长文本作为首条职责定义消息发出；
   - 仅有简短名称且无首条正文 -> 进入 **Kickstart 引导态**（在空会话舞台展示职责/数据源/审批边界三合一引导卡片，点击即可发出首轮职责设定）。
2. **新增内置静态工具 `update_bot_soul`（`crates/ea-core/src/context.rs` & `tools.rs`）**：
   - Schema 参数：`{ "title": string?, "role": string?, "description": string?, "instructions": string? }`（固定注册在 `static_tool_definitions()` 中，确保所有会话 Block 0 完全一致）。
   - **执行权限分流（严格遵循报告 `08` 规范）**：
     - 若当前会话绑定的是 **`Personal` 个人 Bot** 且 `caller_id == agent.owner_id`：直接更新 SQLite `AgentStore` 中该 Bot 的 `title` / `role` / `description` / `instructions`，发射 `EventMsg::AgentStateChanged { agent_id, families: vec!["soulProfile".into()], changed_at_ms }`，实现“主人在聊天里一句话调整个人 Bot 长期职责与风格”；
     - 若当前会话绑定的是 **`TeamBot`**：
       - 若调用者是该 Team Bot 的 `Owner` 或 `Manager`：允许直接更新并记录审计日志；
       - 若调用者是普通 `Collaborator`：**严禁直接修改线上 Team Bot 资料**，而是调用 `ReviewStore` 创建一条 `kind = "soul"` 的待审提案，向模型返回 `"Queued SOUL update proposal for Team Bot Owner/Manager approval."`（并在 `review_routes.rs` 的 `resolve_review` 中增加对 `"soul"` 类型的批准落库支持！）。

---

## 3. Phase 2：分层记忆架构（`User` 范围 + `Profile/Log/Journal` 层 + `TeamContextSummary`）

### 3.1 升级 `MemoryScope`、`MemoryTier` 与 `MemoryStore`（`crates/ea-protocol` & `crates/ea-extensions/src/memory.rs`）

1. **协议类型升级**：
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
   #[serde(rename_all = "snake_case")]
   pub enum MemoryScope {
       Global,
       #[default]
       Workspace,
       /// Shared operational memory scoped to a Personal Bot or Team Bot (approved items only for Team Bots).
       Agent,
       /// Per-employee private collaboration memory & facts (`principal_id` + optional `agent_id`).
       User,
   }

   #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
   #[serde(rename_all = "snake_case")]
   pub enum MemoryTier {
       /// Core identity, standing instructions, and evergreen preferences (always prioritized in bootstrap).
       Profile,
       /// Standard learned facts and observations.
       #[default]
       Log,
       /// Chronological seeded or dated event records preserving original `learned_at_ms`.
       Journal,
   }
   ```
   在 `MemoryRecord` 中新增：
   - `#[serde(default)] pub tier: MemoryTier`
   - `#[serde(default)] pub learned_at_ms: i64`（若反序列化旧数据为 `0` 则回退显示 `updated_at_ms`）。

2. **SQLite `memories` 表平滑迁移与隔离规则**：
   - 在 `MemoryStore::open` 中执行幂等迁移：
     ```sql
     ALTER TABLE memories ADD COLUMN tier TEXT NOT NULL DEFAULT 'log';
     ALTER TABLE memories ADD COLUMN learned_at_ms INTEGER NOT NULL DEFAULT 0;
     ```
   - **`MemoryScope::User` 主键编码**：当 `scope == MemoryScope::User` 时，要求传入非空 `principal_id`（即 `author_id`），内部 `ws_canon` 编码为 `format!("user:{principal}:{agent_or_star}")`。
     - **关键隐私保证**：`list_for_context` 与 `search_for_context` 增加 `viewer_principal_id: Option<&str>` 参数——查询时仅合并：
       1. `scope = 'global'`
       2. `scope = 'workspace' AND workspace_cwd = ?ws`
       3. `scope = 'agent' AND agent_id = ?aid`（团队共享已批准记忆）
       4. `scope = 'user' AND (workspace_cwd = 'user:<viewer>:<aid>' OR workspace_cwd = 'user:<viewer>:*')`（**仅限当前对话员工本人的私有事实**，员工 A 的个人偏好绝不会进入员工 B 的上下文或搜索结果！）。
   - **凭据防泄露守卫（`contains_credential_pattern`）**：
     在 `MemoryStore`（或导入/工具入口）新增轻量检测函数：若 `content` 命中典型密钥特征（如 `sk-[A-Za-z0-9]{20,}`、`gh[pousr]_[A-Za-z0-9]{20,}`、`AKIA[0-9A-Z]{16}`、`-----BEGIN [A-Z ]*PRIVATE KEY-----`、`xox[baprs]-`），拒绝作为明文记忆写入（导入管线中自动跳过并计入 `skipped_credentials`），防止密码令牌混入 Prompt。
   - **新增 `MemoryFolderView` 导出**：提供 `get_memory_folder(agent_id, viewer_id)`，将 `tier == Profile` 条目聚合为 `profile` 文本，将 `Log` / `Journal` 按 `YYYY-MM-DD`（基于 `learned_at_ms`）归组为 `logs` 映射（对齐 `GrokBotMemoryFolder`）。

### 3.2 团队上下文摘要 `TeamContextSummary`（对齐 `GrokBotTeamContextSummary`）
1. 在 `MemoryStore` 同库新增表：
   ```sql
   CREATE TABLE IF NOT EXISTS agent_memory_summaries (
       agent_id TEXT PRIMARY KEY,
       memory_version INTEGER NOT NULL DEFAULT 1,
       generated_at_ms INTEGER NOT NULL,
       prose TEXT NOT NULL,
       summary_model TEXT NOT NULL
   );
   ```
2. 暴露接口 `GET /api/agents/{id}/memory-summary`，返回 `TeamContextSummaryView`：
   ```rust
   #[derive(Debug, Clone, Serialize, Deserialize)]
   pub struct TeamContextSummaryView {
       pub agent_id: String,
       pub memory_version: u64,
       pub generated_at_ms: i64,
       pub prose: String,
       pub summary_model: String,
       pub approved_fact_count: usize,
       pub pending_review_count: usize,
   }
   ```
   - 当某 Bot 尚未运行过 LLM `Dream` 摘要时，自动用确定性结构化 Markdown 渲染当前已批准的 `Profile` + 核心 `Agent` 记忆作为初始 `prose`，一旦触发新增批准记忆或 `Dream` 归并则递增 `memory_version`！
3. **优化 Block 1 `<active_memory>` 组装（`crates/ea-extensions/src/memory.rs` & `ea-core/src/context.rs`）**：
   按优先级清晰分区输出（控制在预算字节内）：
   - `[Profile Directives]`（`tier == Profile` 的常驻核心规则）
   - `[Team Context Summary v{version}]`（若绑定了 Team Bot 且存在摘要）
   - `[Personal Collaboration Preferences]`（当前登录员工的 `MemoryScope::User` 偏好）
   - `[Recent Workspace & Journal Facts]`（按 `learned_at_ms` / `updated_at_ms` 排序的近期观察）。

---

## 4. Phase 3：三大记忆生成管线（跨助手导入 + 压缩前自动 `Flush` + `Dream` 归并）

### 4.1 管线一：从其他助手导入记忆（`Import Memory from Another Assistant`，对齐报告 `09` §1）
1. **常量与校验契约**：
   - `pub const MAX_MEMORY_IMPORT_UTF16_UNITS: usize = 100_000;`（严格按 `text.encode_utf16().count() <= 100_000` 校验，与 JavaScript `str.length <= 1e5` 完全等价！）；
   - `trim()` 后为空白字符串的一律拒绝提交（`400 Bad Request`）。
2. **目标 Bot 选择器（前后端一致的 `resolve_memory_import_target`）**：
   - 候选池过滤：仅保留对当前员工可见、非 `Group`、非隐藏内部 Worker、且当前员工拥有写权限的 Bot；
   - 选择顺序：① 可用的主个人 Bot（`@boro` / `agt_personal_*`） -> ② 当前选中的可用 Bot -> ③ 最近有会话活动的可用 Bot。
3. **导入接口 `POST /api/memories/import`（支持双模式：真实模型对话式导入 + 确定性结构化落库）**：
   - 请求：`{ "exported_text": String, "target_agent_id": Option<String> }`
   - 服务端校验 `100,000` UTF-16 上限与非空后，解析目标 `agent_id` 并确保存在当前员工与该 Bot 的会话 `session_id`；
   - 构造两份文本（严格还原报告 `09` 的 `modelText` 与 `visibleRichText` 分离设计）：
     - `visible_rich_text`：简短干净的展示文本（例如 `"已提交外部助手记忆导入请求（共 X 条候选内容）"`）；
     - `model_prompt`：包含用户粘贴内容及明确写入指令——要求模型逐条调用 `memory_save`（优先使用 `scope="user"`，长期指令与核心身份使用 `tier="profile"`，其余带时间事件使用 `tier="log"` 并保留 `learned_at_ms` 日期，跳过重复项与密码/API Key 凭据）；
   - 同时：若当前会话使用的是离线 `ProviderKind::Mock`（或开启快速预解析兜底），服务端可直接按行/段落预提取非凭据事实写入 `MemoryScope::User`（长期偏好标 `Profile`、日期事件标 `Log`），确保无外网 Key 环境下导入功能同样开箱即用；随后向 `session_id` 投递 `Op::UserTurn { prompt: model_prompt, display_text: Some(visible_rich_text), initiator: Some("memory_import"), .. }` 并发射 `AgentStateChanged(["memoryFacts"])`，返回 `{ session_id, target_agent_id, imported_char_count }` 供前端立即打开目标会话！

### 4.2 管线二：压缩前自动记忆提取（`Pre-Compaction Memory Flush`，移植自 `xai-grok-memory/src/flush.rs`）
解决长对话压缩时丢失关键架构结论与用户偏好的问题：
1. 在 `crates/ea-core/src/context.rs`（或新建 `crates/ea-core/src/memory_gen.rs`）引入移植自 `xai-grok-memory/src/flush.rs` 的提取提示词与解析器：
   - 在 `maybe_compact_history`（`crates/ea-core/src/context.rs:603`）真正裁剪 `to_compact` 历史片段前（且每个压缩周期仅运行 1 次，非 `Mock` 或 `Mock` 命中特定关键词时）：
   - 让模型从即将被压缩掉的对话片段中提取值得跨会话保留的 `JSON` 或 `## 标题` 条目（无实质新知则返回 `NO_REPLY` 立即跳过）：
     - 用户个人习惯/汇报偏好 -> 写入 `MemoryScope::User`（`caller_id + agent_id`）；
     - 仓库级编译/架构事实 -> 写入 `MemoryScope::Workspace`（`memory_workspace_cwd`）；
     - Team Bot 通用运维规律 -> 若当前员工是该 Bot 管理员则写入 `MemoryScope::Agent`（`tier = Log`），若当前员工是普通协作者则**自动投入 `ReviewStore` 待审队列（`untrusted_team_memory`）**，防止未经审核的对话幻觉污染团队公共记忆！

### 4.3 管线三：`Dream` 记忆反思归并与摘要生成（`POST /api/agents/{id}/dream`，移植自 `xai-grok-memory/src/dream.rs`）
对标报告 `09` 中的 `AdminStartGrokBotDreamRequest` 与 `grok-build` 的 `DREAM_SYSTEM_PROMPT`：
1. 路由：`POST /api/agents/{id}/dream`（请求 `{ "kind": Option<String> }`，仅限该 Bot 的 Owner / Manager 或 `SystemAdmin` 调用；个人 Bot 允许主人本人调用）。
2. 执行流程（使用进程内每 `agent_id` 的异步互斥锁 `dream_locks: DashMap<String, Arc<tokio::sync::Mutex<()>>>` 防并发重入）：
   - 读取该 Bot 名下现有的 `Profile` 条目与全部 `Log` / `Journal` 记忆（上限截取 `32,000` 字符，与 `MAX_DREAM_INPUT_CHARS` 对齐）；
   - 调用当前配置的 LLM（在 `Mock` 模式下执行确定性去重合并、相对日期标准化与 Markdown 分节汇总）：
     1. 合并同类碎片条目，**消解矛盾**（近期事实推翻旧事实时仅保留当前真相）；
     2. 将 `"昨天"` / `"上周"` 等相对时间结合条目的 `learned_at_ms` 转换为绝对日期 `YYYY-MM-DD`；
     3. 剔除寒暄与临时进度噪声，生成精炼的 `TeamContextSummary` 正文；
   - 将更新后的摘要写入 `agent_memory_summaries`（`memory_version = prev + 1`、`generated_at_ms = now_ms()`、`summary_model = provider.model`），并发射 `EventMsg::AgentStateChanged { agent_id, families: vec!["memoryFacts".into(), "teamSummary".into()], changed_at_ms }`！

---

## 5. Phase 4：批量推广三计数、转正 `MEMORY` 迁移阶段与 `1.4.0` 合并失效广播

### 5.1 按 `fact_ids` 批量提交团队推广（`POST /api/memories/promote-batch`，对齐报告 `09` §2）
1. 请求体：
   ```rust
   #[derive(Debug, Deserialize)]
   pub struct BatchPromoteMemoriesRequest {
       pub fact_ids: Vec<String>,
       pub target_agent_id: String,
   }
   ```
2. 响应体（精确对齐报告 `09` 的三类计数）：
   ```rust
   #[derive(Debug, Serialize)]
   pub struct BatchPromoteMemoriesResponse {
       pub target_agent_id: String,
       /// Newly promoted (for managers) or newly queued in `team_review_items` (for collaborators).
       pub created_count: usize,
       /// Skipped because an identical key/content is already in the Team Bot's approved memory or pending queue.
       pub already_shared_count: usize,
       /// Kept strictly private (e.g. contains credential patterns or tagged `"private"`).
       pub kept_private_count: usize,
       pub queued_for_review: bool,
   }
   ```
3. 广播联动：当 `created_count > 0` 时发射目标 Bot 的 `AgentStateChanged(["memoryFacts"])`。

### 5.2 个人 Bot 转为 Team Bot 的 `MEMORY` 迁移阶段（升级 `POST /api/agents/{id}/publish`）
1. 在 `PublishAgentRequest`（`crates/ea-gateway/src/routes_ext.rs`）中增加可选字段：
   - `#[serde(default)] pub memory_migration_mode: Option<String>`（`"filter_and_share"` 默认 | `"keep_all_private"`）。
2. 当 `promote_to_team == Some(true)` 且原 `agent.kind == AgentKind::Personal` 时，执行显式的 **`MEMORY` 迁移阶段**：
   - 扫描原绑定在该 `agent_id` 下的记忆条目：
     - 若 `memory_migration_mode == Some("keep_all_private")`：将所有原记忆全部迁移至原主人的 `MemoryScope::User`（`user:<owner_id>:<agent_id>`），`retained_private_count = all, shared_count = 0`；
     - 默认 `"filter_and_share"`：包含敏感特征、或带 `"personal"` / `"private"` 标签、或原本就是 `User` 范围的条目归入原主人的 `MemoryScope::User`（计入 `retained_private_count`）；其余可复用的领域/工作流条目保留为 Team Bot 的 `MemoryScope::Agent` 已批准记忆（计入 `shared_count`），并立即生成 `memory_version = 1` 的初始 `TeamContextSummary`！
   - 在返回的 `AgentProfile` 上通过新增可选投影字段 `pub memory_migration_receipt: Option<MemoryMigrationReceipt>`（含 `stage: "completed"`, `shared_count`, `retained_private_count`）回传给前端展示转换结果！

### 5.3 `1.4.0` 同款 `AgentStateChanged` 事件广播与前端双缓存合并刷新（对齐报告 `09` §3）
1. **后端事件定义与全局推送**：
   - 在 `ea_protocol::EventMsg`（及 `ea-types.ts`）中新增：
     ```rust
     AgentStateChanged {
         agent_id: String,
         families: Vec<String>,
         changed_at_ms: i64,
     },
     ```
   - 在 `GatewayState` 中维护一个全局轻量广播通道 `pub global_events_tx: broadcast::Sender<Event>`；每当某个 Bot 的记忆（新增/删除/导入/批量推广/审核批准/Dream）或 SOUL 身份发生变更时，调用 `state.notify_agent_state_changed(&agent_id, &["memoryFacts"])`（仅推送 `agent_id` 和 `families` 字符串数组，**严禁包含任何记忆正文**），并在活跃的 `/ws` 连接上转发该帧。
2. **前端合并防抖刷新与账号槽位隔离（`apps/desktop/src/renderer/app-runtime/index.ts`）**：
   - 建立按账号槽位寻址的缓存键：`${activePrincipalId}::${agentId}`，分别存储：
     - `userBotMemoriesCache: Record<string, MemoryRecord[]>`（个人与可见记忆事实）
     - `teamSummaryCache: Record<string, TeamContextSummaryView>`（团队上下文摘要）
   - 实现**合并失效门控（Coalescing Refresh Gate，对齐探针 `probe-memory-refresh` 全部 6 条语义）**：
     1. 仅对已知受支持的 `family`（`"memoryFacts"` | `"teamSummary"` | `"soulProfile"`）触发刷新；
     2. 当针对同一 `(principalId, agentId)` 的刷新请求正在飞行中（in-flight）时，后续重叠到达的多个 `memoryFacts` 事件合并标记为 `pendingExtraPass = true`，最多只补跑 **1 次** 额外读取，绝不产生请求风暴；
     3. 收到 `"memoryFacts"` 时，同时触发该 `(principalId, agentId)` 槽位下的 **个人事实列表** 与 **团队共享摘要** 双缓存刷新；切换登录员工账号（`switchPrincipal`）时天然落入不同的 `${principalId}::${agentId}` 槽位，彻底杜绝跨账号缓存串读！

---

## 6. Phase 5：桌面端工作台 UI 落地清单（`apps/desktop`）

1. **新建对话 / 创建 Bot 模板与角色中心（`new-conversation-stage.tsx`）**：
   - 增加「从角色模板创建 Bot (Templates)」快捷栏，拉取 `GET /api/templates` 展示卡片，支持填入角色标签与工具偏好生成 `creatorContext` 并一键调用 `POST /api/agents/from-template`；
   - 自定义创建普通 Bot 时接入「首条消息直发 / 提示词名称自动转首轮指令 / 空内容 Kickstart 职责引导卡」三分支体验。
2. **Bot 概览页（`apps/desktop/src/renderer/views/tabs/overview-tab.tsx`）**：
   - 增加 `Title`（职位头衔）与 `Role`（职能角色）输入框；展示个人 Bot 转 Team Bot 后的 `memory_migration_receipt`（保留私有 X 条 / 团队共享 Y 条）。
3. **Bot 记忆与学习页重构（`apps/desktop/src/renderer/views/tabs/memories-tab.tsx`）**：
   - **顶部（Team Bot 专属）**：展示 `TeamContextSummary` 卡片（显示 `v{memory_version}`、生成时间、`prose` 摘要正文，管理员可见「✨ 运行 Dream 整理摘要」按钮）；
   - **中部**：待审核学习建议队列（`Pending Reviews`）+ 分层筛选器（全部 / `Profile` 核心层 / `Journal & Log` 日志层 / `User` 我的个人偏好）；
   - **批量推广交互（Personal Bot 专属）**：支持勾选多条个人事实调用 `promote-batch`，弹窗或吐司清晰反馈「新增共享/待审 X 条 · 团队已有 Y 条 · 保留私有 Z 条」；
   - **手动新增表单**：支持选择 `Scope`（含新增的 `User (仅对我生效)`）与 `Tier`（`Profile` / `Log` / `Journal`）。
4. **全局设置页新增「记忆导入 (Memory Import)」栏目（`apps/desktop/src/renderer/views/modals/settings-modal.tsx`）**：
   - 在左侧导航栏新增所有登录员工可见的 `memory` 栏目：
     - 步骤 1：展示可一键复制的「外部 AI 助手记忆导出提示词」；
     - 步骤 2：多行粘贴文本框 + 实时 UTF-16 字符数指示器（`{len.toLocaleString()} / 100,000`，超限或纯空白时禁用提交按钮并高亮提示）；
     - 步骤 3：目标接收 Bot 下拉选择器（默认按 `resolveMemoryImportTarget` 自动预选 `@boro` 或当前可用 Bot）；
     - 点击「开始导入」后调用 `POST /api/memories/import`，自动关闭设置弹窗并跳转至目标 Bot 会话查看干净的导入卡片与流式落库反馈。

---

## 7. Phase 6：必过验收测试清单（Acceptance Criteria）

完成上述开发后，请新增以下单元与端到端测试并确保全仓绿灯：

1. **`soul_creator_context_template_provisioning_and_kickstart_e2e`（验证报告 `08`）**：
   - 单元测试验证 `build_creator_context`：空角色与空工具输出空串、单角色/单工具正确格式化、含 `$100` / `$&` / `$PATH` 的角色文本 **100% 字面量保留**；
   - 验证 `POST /api/agents/from-template`：受信模板自动绑定 `skills`、创建 `routines` 并以 `tier = Journal` 种入初始记忆（保留历史 `created_at_ms`），返回 `setup_handled_by_server == true`；非受信自定义配方自动剥离入门 `skills`；重复发送 `initiator = "template_import"` 被服务端幂等抑制；
   - 验证 `update_bot_soul` 工具：个人 Bot 主人调用直接更新 `title`/`role`/`instructions`，普通协作者对 Team Bot 调用自动转入 `team_review_items` 待审队列而不篡改线上 Team Bot。
2. **`memory_import_utf16_cap_dual_text_and_credential_skip_e2e`（验证报告 `09` §1）**：
   - 验证纯空白导入返回 `400`，超过 `100,000` UTF-16 码元（含 Emoji 代理对边界）返回 `400/413`；
   - 提交混合了“长期身份偏好 + 历史日期事件 + 模拟 `sk-proj-...` API Key”的导入文本，验证：会话 `TurnStarted` 的 `display_text` 仅包含简短展示文案而非长篇导入指令，合法条目按 `Profile` / `Log` 写入调用者的 `MemoryScope::User`，模拟 API Key 被安全跳过不入库！
3. **`user_scope_isolation_batch_promote_counters_and_team_migration_e2e`（验证报告 `09` §2 & §3）**：
   - 验证 `usr_alice` 在 `@sec-fixer` 下保存的 `MemoryScope::User` 偏好只对 Alice 的会话可见，`usr_bob` 调用 `GET /api/memories` 或会话内 `memory_search` 均不可见；
   - 验证 `POST /api/memories/promote-batch`：传入 3 条个人记忆（1 条全新规则、1 条目标 Team Bot 已有重复项、1 条带敏感 token/private 标签），断言精确返回 `created_count == 1, already_shared_count == 1, kept_private_count == 1`；
   - 验证个人 Bot 调用 `publish(promote_to_team=true)` 时自动执行 `MEMORY` 迁移阶段并返回正确的 `shared_count` 与 `retained_private_count`。
4. **`pre_compaction_flush_dream_consolidation_and_watch_invalidation_e2e`（验证报告 `09` §4 & `xai-grok-memory`）**：
   - 验证触发 `POST /api/agents/{id}/dream` 后，`agent_memory_summaries` 的 `memory_version` 递增并生成合并后的 `prose` 摘要，同时 WebSocket 收到仅含 `agent_id` 与 `families: ["memoryFacts", "teamSummary"]`（不含记忆明文）的 `EventMsg::AgentStateChanged`；
   - 在 `apps/desktop` 新增 Vitest 单测验证 `AppRuntime` 的合并失效门控（重叠 `memoryFacts` 事件合并刷新、同时失效个人事实与团队摘要双缓存、不同 `principalId` 账号槽位严格隔离）。
5. **全仓回归命令**：
   ```bash
   cargo test --workspace
   cd apps/desktop && npm test && npm run build
   ```

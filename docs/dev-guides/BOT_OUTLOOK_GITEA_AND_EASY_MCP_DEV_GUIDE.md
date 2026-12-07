# 个人 Boro 专属 Outlook、Team Bot 独立员工 Outlook & Gitea 连接器与极简 MCP 配置中心增量开发指南

> **目标仓库**：`/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent`
> **前置基线**：衔接已完成的个人/团队双形态 Agent、3 层 RBAC（`SystemAdmin` / `TeamBotAdmin` / `Member` + 单 Bot `managers`）以及实时双向状态同步总线。
> **架构铁律**：
> 1. **Block 0 字节级静态不变性**：所有新增的 Outlook、Gitea 及自定义 MCP 工具一律通过 `McpHub` 的动态目录机制（`search_tool` + `use_tool`）暴露，**严禁修改 `STATIC_SYSTEM_PROMPT` 或向 `static_tool_definitions()` 动态拼接单个 Agent 的工具定义**，保证本地/云端模型 KV Cache 100% 命中。
> 2. **严格的身份与凭据隔离**：
>    - **个人 Boro** 连接的是**当前登录员工本人的 Outlook 账号与个人 MCP**，任何其他员工、系统管理员、群聊 Boro 或 Team Bot 均不可见、不可调用；
>    - **Team Bot** 作为**独立的数字员工**，绑定其**专属的企业员工 Outlook 邮箱账号与专属 Gitea 账号**；所有与该 Team Bot 协作的员工触发邮件/代码操作时，均以该 Team Bot 自身的独立员工身份执行，且底层 Token/密钥在所有 API 响应与对话上下文中全程脱敏隔离。
> 3. **严格的权限边界**：
>    - **个人 Boro（`AgentKind::Personal`）**：普通员工本人（`agent.owner_id == caller.id`）可自由添加、编辑、测试、启停和删除 Outlook 及各类 MCP 连接；
>    - **Team Bot（`AgentKind::TeamBot`）**：**仅系统管理员（`SystemAdmin`）、全局虚拟员工管理员（`TeamBotAdmin`）或该 Bot 的指定管理员（`agent.can_manage_by(&caller)`）可配置**；普通成员仅能看到已连接能力摘要并在授权会话中通过对话协作使用。

---

## 一、核心架构演进总览

### 1.1 为什么需要升级现有 `McpHub`？

当前 `crates/ea-mcp/src/store.rs` 中的 `mcp_servers` 表采用全局唯一表结构（`name TEXT NOT NULL UNIQUE`），且 `routes_ext.rs` 中所有 MCP 增删改接口均写死仅允许 `SystemAdmin` 调用。这导致三个阻塞点：
1. 不同员工无法各自为自己的 Boro 配置名为 `outlook` 的个人邮箱连接器，Team Bot 也无法拥有独立的员工级 `outlook` / `gitea` 实例；
2. 普通员工无法给自己的 Boro 配 MCP，单 Bot 管理员也无法给管辖的 Team Bot 配连接器；
3. 现有 UI 仅有原始的 `command + args` 文本框，既不支持 `env` / `headers` 可视化配置，也没有预设模板、JSON 一键粘贴导入或账号身份回显。

### 1.2 升级后的双层作用域 + 原生内置连接器架构

```text
┌───────────────────────────────────────────────────────────────────────────┐
│                         McpHub (Unified Tool Router)                      │
├───────────────────────────────────┬───────────────────────────────────────┤
│ 1. Agent-Scoped Connectors        │ 2. Global Shared MCP Servers          │
│    (owner_agent_id = "agt_...")   │    (owner_agent_id = "")              │
│  • Personal Boro (Owner 自助配置): │  • 仅 SystemAdmin 在全局设置中管理      │
│    - BuiltinOutlook (个人邮箱)     │  • 按 Agent 的 McpInheritance 继承     │
│    - 个人 Stdio / HTTP MCP        │                                       │
│  • Team Bot (仅管理员/Bot管理员配置):│                                       │
│    - BuiltinOutlook (数字员工邮箱) │                                       │
│    - BuiltinGitea   (数字员工代码号)│                                       │
│    - 专属 Stdio / HTTP MCP        │                                       │
└───────────────────────────────────┴───────────────────────────────────────┘
                 │  search_tool("outlook" / "gitea" / ...)
                 │  use_tool("outlook__list_messages", ...)
                 ▼
  严格按会话当前 `agent_id` 路由到该 Bot 绑定的专属账号实例（绝不跨 Bot 串号）
```

---

## 二、Phase 1：支持 Agent 级隔离的 `McpStore` 与内置原生 `Outlook` / `Gitea` 连接器（`ea-protocol` + `ea-mcp`）

> **零额外依赖优势**：`crates/ea-mcp/Cargo.toml` 已内置 `reqwest`（`json` + `rustls`）、`oauth2`、`url`、`serde_json`、`tokio` 与 `axum`（测试 Mock 用），**无需引入任何外部 Node/Python 二进制或新增第三方 crate**，在 Windows 与 macOS 上开箱即用！

### 2.1 扩展协议类型（`crates/ea-protocol/src/lib.rs`）

1. **扩展 `McpTransportSpec`，加入一等公民内置连接器 `BuiltinOutlook` 与 `BuiltinGitea`**：
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(tag = "mode", rename_all = "snake_case")]
   pub enum OutlookAuthConfig {
       /// OAuth 2.0 Delegated / Device Code token pair (ideal for Personal Boro & delegated Bot accounts).
       DelegatedOAuth {
           tenant_id: String, // e.g. "common" or enterprise tenant UUID
           client_id: String,
           #[serde(default, skip_serializing_if = "Option::is_none")]
           access_token: Option<String>,
           #[serde(default, skip_serializing_if = "Option::is_none")]
           refresh_token: Option<String>,
           #[serde(default, skip_serializing_if = "Option::is_none")]
           expires_at_ms: Option<i64>,
       },
       /// Unattended Enterprise Application credentials bound to a dedicated employee/bot mailbox
       /// (`https://graph.microsoft.com/v1.0/users/{mailbox_email}/...`).
       ClientCredentials {
           tenant_id: String,
           client_id: String,
           client_secret: String,
           mailbox_email: String,
       },
   }

   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   #[serde(tag = "transport", rename_all = "snake_case")]
   pub enum McpTransportSpec {
       Stdio {
           command: String,
           #[serde(default)]
           args: Vec<String>,
           #[serde(default)]
           env: BTreeMap<String, String>,
       },
       Http {
           url: String,
           #[serde(default)]
           headers: BTreeMap<String, String>,
       },
       BuiltinOutlook {
           /// Graph base URL (defaults to `"https://graph.microsoft.com/v1.0"` — customizable for sovereign clouds / mock tests).
           #[serde(default = "default_graph_base_url")]
           graph_base_url: String,
           /// Optional custom OAuth authority base URL (defaults to `"https://login.microsoftonline.com"`).
           #[serde(default = "default_ms_login_base_url")]
           authority_base_url: String,
           /// Verified or configured email address (e.g. `"alice@company.com"` or `"sec-bot@company.com"`).
           #[serde(default)]
           account_email: String,
           #[serde(default)]
           account_display_name: String,
           pub_auth: OutlookAuthConfig,
           /// When true, `outlook__send_email` / `reply_email` / `create_event` trigger human confirmation in AutoSafe mode.
           #[serde(default)]
           require_write_approval: bool,
       },
       BuiltinGitea {
           /// Enterprise Gitea server root URL, e.g. `"https://gitea.enterprise.local"`.
           base_url: String,
           /// Gitea Personal Access Token belonging to the Team Bot's employee account.
           access_token: String,
           /// Default organization or owner slug (optional convenience for tool calls).
           #[serde(default)]
           default_owner: String,
           /// Verified Gitea username & email populated on connection test (e.g. `"sec-fixer-bot"`).
           #[serde(default)]
           account_login: String,
           #[serde(default)]
           account_email: String,
           #[serde(default)]
           require_write_approval: bool,
       },
   }
   ```

2. **扩展 `McpServerRecord` 与 `McpServerStatus`**：
   - 在 `McpServerRecord` 中增加：
     ```rust
     /// `None` (or empty in DB) = Global shared MCP server; `Some(agent_id)` = Agent-exclusive connector/MCP.
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub owner_agent_id: Option<String>,
     /// Connector template/preset identifier (`"outlook"`, `"gitea"`, `"filesystem"`, `"github"`, `"custom"`, etc.).
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub preset_id: Option<String>,
     /// Human-readable bound account badge (e.g. `"alice@enterprise.local"` or `"@sec-fixer-bot"`).
     #[serde(default, skip_serializing_if = "Option::is_none")]
     pub account_identity: Option<String>,
     ```
   - 新增脱敏辅助方法 `McpServerRecord::redacted(&self) -> Self`：
     - 将 `Stdio.env` 中含 `KEY / TOKEN / SECRET / PASSWORD / AUTH / DSN`（或全部非空敏感值）、`Http.headers` 中的 `Authorization / X-Api-Key / Cookie`、`BuiltinOutlook` 中的 `access_token / refresh_token / client_secret`、`BuiltinGitea` 中的 `access_token` 统一脱敏为 `"••••••••abcd"`（仅保留末尾 4 位，长度不足 8 位则全掩码 `"••••••••"`）！
     - **铁律**：所有 HTTP 查询接口返回给前端前一律调用 `.redacted()`；前端二次编辑保存时，若字段值等于掩码或以 `"••••••••"` 开头，后端自动保留数据库中原有的真实密钥！

### 2.2 迁移 `McpStore` 支持 `(owner_agent_id, name)` 联合唯一索引（`crates/ea-mcp/src/store.rs`）

1. 在 `McpStore::open` 中检测 `mcp_servers` 表是否已有 `owner_agent_id` 列；若无（旧库只有 `name TEXT NOT NULL UNIQUE`），执行安全的 SQLite 表重建迁移：
   ```sql
   CREATE TABLE IF NOT EXISTS mcp_servers_v2 (
       id TEXT PRIMARY KEY,
       owner_agent_id TEXT NOT NULL DEFAULT '',
       name TEXT NOT NULL,
       preset_id TEXT NOT NULL DEFAULT '',
       account_identity TEXT NOT NULL DEFAULT '',
       enabled INTEGER NOT NULL,
       spec_json TEXT NOT NULL,
       created_at_ms INTEGER NOT NULL,
       UNIQUE(owner_agent_id, name)
   );
   ```
   将旧表数据平滑拷入 `mcp_servers_v2`（`owner_agent_id = ''`）并重命名为 `mcp_servers`。
   这样：
   - Alice 的 Boro 可以拥有 `(owner_agent_id = "agt_personal_boro_usr_alice", name = "outlook")`；
   - Bob 的 Boro 可以同时拥有 `(owner_agent_id = "agt_personal_boro_usr_bob", name = "outlook")`；
   - 安全专员 Team Bot 可以同时拥有 `(owner_agent_id = "agt_team_sec_fixer", name = "outlook")` 和 `(owner_agent_id = "agt_team_sec_fixer", name = "gitea")`！

### 2.3 实现内置 `OutlookConnectorClient`（`crates/ea-mcp/src/builtins/outlook.rs`）

基于 Microsoft Graph REST API v1.0 实现跨平台原生客户端：

1. **双模式自动令牌管理**：
   - `DelegatedOAuth`：
     - 提供设备码发起函数 `start_device_code_flow(authority_base_url, tenant_id, client_id)`（请求 `{authority}/{tenant}/oauth2/v2.0/devicecode`，scope 为 `"offline_access User.Read Mail.ReadWrite Mail.Send Calendars.ReadWrite Contacts.Read"`），返回 `device_code`、`user_code`、`verification_uri`、`expires_in`、`interval`。
     - 提供设备码轮询兑换函数 `poll_device_code_token(...)`：用户扫码/输入验证码完成个人或员工 Outlook 登录后，拿到 `access_token` + `refresh_token`，立即调用 `GET {graph_base_url}/me` 获取真实邮箱 `mail` / `userPrincipalName` 与 `displayName` 写入 `account_email` / `account_identity`！
     - 调用工具时若 `expires_at_ms` 临近过期（`< 60s`）且存在 `refresh_token`，自动静默刷新并回写 `McpStore`！
   - `ClientCredentials`（非常适合 IT 管理员为 Team Bot 虚拟员工批量开通独立邮箱）：
     - 自动通过 `{authority}/{tenant}/oauth2/v2.0/token`（`grant_type=client_credentials`, `scope=https://graph.microsoft.com/.default`）换取 App Token 并缓存至过期前 60s；
     - 所有 Graph 请求自动定向到 `{graph_base_url}/users/{urlencoding(mailbox_email)}/...`（而 `DelegatedOAuth` 定向到 `{graph_base_url}/me/...`）！

2. **暴露的标准工具清单（限定名自动为 `outlook__<tool>`）**：
   | 工具名 | 读写属性 | 功能与核心参数 |
   | :--- | :--- | :--- |
   | `outlook__get_profile` | 只读 | 获取当前绑定的 Outlook 账号邮箱、显示名与连接状态 |
   | `outlook__list_messages` | 只读 | 列出或搜索邮件：`folder`（默认 `inbox`）、`unread_only: bool`、`search: string`、`top: integer`（默认 15，最大 50） |
   | `outlook__read_message` | 只读 | 读取单封邮件详情（主题、发件人、收件人、抄送、时间、纯文本化正文摘要、附件列表）：`message_id: string` |
   | `outlook__send_email` | **写操作** | 以当前绑定的个人/虚拟员工邮箱发送邮件：`to: string[]`, `cc?: string[]`, `subject: string`, `body: string`, `is_html?: bool` |
   | `outlook__reply_email` | **写操作** | 回复或全部回复指定邮件：`message_id: string`, `comment: string`, `reply_all?: bool` |
   | `outlook__list_events` | 只读 | 查询日历日程：`start_iso: string`, `end_iso: string`, `top?: integer` |
   | `outlook__create_event` | **写操作** | 创建日历会议邀约：`subject: string`, `start_iso: string`, `end_iso: string`, `attendees?: string[]`, `location?: string`, `body?: string`, `is_online_meeting?: bool` |

### 2.4 实现内置 `GiteaConnectorClient`（`crates/ea-mcp/src/builtins/gitea.rs`）

针对企业私有化部署 Gitea（支持 HTTPS 及内网 HTTP `http://192.168.x.x:3000`）实现完整代码与研发协作工具集：

1. **鉴权与连通性探测**：
   - 请求头统一携带 `Authorization: token {access_token}` 与 `Accept: application/json`。
   - 连接握手（`connect` / `doctor`）调用 `GET {base_url}/api/v1/user`：验证 Token 有效性，提取虚拟员工在 Gitea 上的真实身份 `login`、`full_name`、`email`，自动回填 `account_login` 与 `account_identity = format!("@{} ({})", login, email_or_url)`！
2. **暴露的标准工具清单（限定名自动为 `gitea__<tool>`）**：
   | 工具名 | 读写属性 | 功能与核心参数 |
   | :--- | :--- | :--- |
   | `gitea__whoami` | 只读 | 查看当前 Team Bot 登录的 Gitea 员工账号信息 |
   | `gitea__list_repos` | 只读 | 搜索/列出有权限的仓库：`query?: string`, `owner?: string`, `limit?: integer` |
   | `gitea__get_file` | 只读 | 读取仓库文件内容或目录结构：`owner?: string`（缺省用 `default_owner`）, `repo: string`, `filepath: string`, `ref?: string` |
   | `gitea__list_branches` | 只读 | 列出仓库分支与最新 Commit SHA：`owner?: string`, `repo: string` |
   | `gitea__list_issues` | 只读 | 列出仓库 Issue：`owner?: string`, `repo: string`, `state?: "open"\|"closed"\|"all"`, `query?: string` |
   | `gitea__get_issue` | 只读 | 获取 Issue 详情及全部评论上下文：`owner?: string`, `repo: string`, `index: integer` |
   | `gitea__list_pull_requests` | 只读 | 列出 PR 列表：`owner?: string`, `repo: string`, `state?: "open"\|"closed"\|"all"` |
   | `gitea__get_pull_request` | 只读 | 获取 PR 元数据、变更文件列表及 `.diff` 补丁详情：`owner?: string`, `repo: string`, `index: integer` |
   | `gitea__create_or_update_file` | **写操作** | 直接在远端分支（或自动新建分支 `new_branch`）提交单文件修改：`owner?: string`, `repo: string`, `filepath: string`, `branch?: string`, `new_branch?: string`, `content: string`, `message: string` |
   | `gitea__create_issue` | **写操作** | 提交新 Issue：`owner?: string`, `repo: string`, `title: string`, `body: string`, `assignees?: string[]` |
   | `gitea__comment_issue` | **写操作** | 在 Issue 或 PR 下以虚拟员工身份发表评论：`owner?: string`, `repo: string`, `index: integer`, `body: string` |
   | `gitea__create_pull_request` | **写操作** | 发起 Pull Request：`owner?: string`, `repo: string`, `head: string`, `base: string`, `title: string`, `body?: string` |
   | `gitea__review_pull_request` | **写操作** | 提交代码审查结论：`owner?: string`, `repo: string`, `index: integer`, `event: "APPROVE"\|"REQUEST_CHANGES"\|"COMMENT"`, `body: string` |

### 2.5 `McpHub` 按 `agent_id` 严格隔离路由与安全门禁（`crates/ea-mcp/src/lib.rs` & `ea-core/src/tools.rs`）

1. **路由表隔离**：
   - `McpHub::tool_routes` 的键改为 `(owner_agent_id: String, qualified_name: String)`（其中全局 MCP 的 `owner_agent_id == ""`）。
   - 新增按 Agent 检索与调用接口：
     - `search_tools_for_agent(&self, query: &str, agent_id: Option<&str>, inheritance: &McpInheritance, limit: usize) -> Vec<McpToolMatch>`
     - `call_tool_for_agent(&self, qualified_name: &str, args: Value, agent_id: Option<&str>, inheritance: &McpInheritance) -> anyhow::Result<String>`
   - **路由优先级与隔离铁律**：
     - 若会话带有 `agent_id = Some("agt_xxx")`（注意：群聊 Boro `group_boro:<gid>` 仅匹配 `<gid>` 的群级连接器，**绝不匹配任何成员的 `agt_personal_*` 个人连接器**！）：
       1. 该 `agent_id` 专属的连接器（`owner_agent_id == "agt_xxx"`）始终对该 Agent 可用，且同名时优先于全局连接器；
       2. 其他任何 Agent 的专属连接器（`owner_agent_id != "" && owner_agent_id != "agt_xxx"`）**100% 不可见、不可搜索、不可调用（直接报错拒绝）**；
       3. 全局连接器（`owner_agent_id == ""`）按该 Agent 的 `inheritance` 过滤。
2. **Plan 模式只读锁与写操作审批护栏（`crates/ea-core/src/tools.rs` 中 `execute_use_tool`）**：
   - 在 `RegisteredToolRoute` 上标记 `is_write_tool: bool` & `require_write_approval: bool`（内置 `outlook__send_email / reply_email / create_event`、`gitea__create_* / comment_* / review_*` 为 `is_write_tool = true`；外部第三方 MCP 若非明确只读前缀 `list_ / get_ / read_ / search_`，在 `Plan` 模式下同样视为写操作保护）：
   - 当 `env.mode == AgentMode::Plan && route.is_write_tool` 时：直接拦截返回只读模式提示（允许在 Plan 模式下查收邮件、查看 PR diff，但禁止发邮件或提 PR！）。
   - 当 `route.require_write_approval` 为 `true`（或会话处于 `SecurityPreset::StrictAsk` 且 `route.is_write_tool`）时：弹出审批卡片（清晰显示将使用哪个账号执行何种外部动作，例如 `"确认以 sec-bot@company.com 发送邮件: <subject>"`），批准后方可执行！
3. **上下文提示联动（不触碰 Block 0）**：
   - 在 `McpHub` 新增 `format_agent_connectors_summary(agent_id: Option<&str>, inheritance: &McpInheritance) -> Option<String>`：输出简短已连接摘要（如 `<connected_integrations>\n- outlook (Account: alice@company.com, 7 tools) — call search_tool("outlook") to inspect\n</connected_integrations>`），放入 Block 1（并在连接器运行期增删时通过尾部 `<live_integrations_synced>` 动态同步），让大模型无需猜测即可主动调用邮箱与 Gitea 工具！
   - 对于配置了 `BuiltinGitea` 的 Team Bot，在 `GatewayState::create_session_for_agent` / `ensure_session_loaded` 构建 `extra_egress_headers` 时，自动将该 Gitea 域名与认证头加入当前会话的受控代理白名单，使沙箱内 `git fetch / push` 也能无缝使用该虚拟员工的 Gitea 身份！

---

## 三、Phase 2：权限分明的连接器管理与极简预设 API（`ea-gateway`）

新建模块 `crates/ea-gateway/src/connector_routes.rs` 并在 `crates/ea-gateway/src/lib.rs` 注册路由：

```rust
// 1. 内置预设模板目录与宿主机运行环境探测（所有登录员工可读，降低 MCP 使用门槛）
.route("/api/mcp/presets", get(connector_routes::list_mcp_presets))
.route("/api/mcp/runtimes", get(connector_routes::check_mcp_runtimes))
.route("/api/mcp/parse-snippet", post(connector_routes::parse_mcp_snippet))

// 2. Agent 专属连接器与 MCP CRUD（个人 Boro 归本人管；Team Bot 仅归系统管理员与 Bot 管理员管）
.route(
    "/api/agents/{id}/connectors",
    get(connector_routes::list_agent_connectors).post(connector_routes::upsert_agent_connector),
)
.route(
    "/api/agents/{id}/connectors/{cid}",
    delete(connector_routes::delete_agent_connector),
)
.route(
    "/api/agents/{id}/connectors/{cid}/test",
    post(connector_routes::test_agent_connector),
)
.route(
    "/api/agents/{id}/connectors/outlook/device-code",
    post(connector_routes::start_outlook_device_code),
)
.route(
    "/api/agents/{id}/connectors/outlook/device-poll",
    post(connector_routes::poll_outlook_device_code),
)
```

### 3.1 精确的 RBAC 鉴权函数（核心要求落实）

```rust
/// Who may configure (create / edit / test / OAuth / delete) connectors & MCPs on `agent`?
pub fn can_configure_agent_connectors(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    match agent.kind {
        // 个人的 Boro 由个人本人自由配置（其他人包括管理员也不代配私人邮箱）
        AgentKind::Personal => agent.owner_id == caller.id,
        // Team Bot（及群组）严格仅允许系统管理员、TeamBotAdmin 或该 Bot 的指定管理员配置！
        AgentKind::TeamBot | AgentKind::Group => {
            caller.system_role == SystemRole::SystemAdmin
                || caller.system_role == SystemRole::TeamBotAdmin
                || agent.owner_id == caller.id
                || agent.managers.iter().any(|m| m == &caller.id)
        }
    }
}
```
- **查询（`GET /api/agents/{id}/connectors`）**：
  - 若 `can_configure_agent_connectors(&agent, &caller) == true`：返回脱敏后的完整 `McpServerStatus` 列表（`can_configure: true`），供配置表单回显编辑；
  - 若当前员工仅对该 Team Bot 有普通访问权（`agent.is_visible_to_principal(&caller) == true` 但非管理员）：仅返回只读公开摘要（连接器名称、图标类型、`account_identity` [如 `sec-bot@company.com`]、`connected` 状态、工具数量，**清空 `spec` 细节**，`can_configure: false`）；
  - 若无访问权（例如 Bob 请求 Alice 的私人 Boro）：直接返回 **`403 FORBIDDEN`**！
- **写入/测试/删除/OAuth（`POST / DELETE`）**：
  - 若 `!can_configure_agent_connectors(&agent, &caller)`：一律返回 **`403 FORBIDDEN`**！
  - 子进程安全加固（`crates/ea-mcp/src/stdio.rs`）：启动任何 `Stdio` MCP 子进程时，使用干净环境变量（仅保留系统基础 `PATH / HOME / TMPDIR / LANG / SYSTEMROOT / USERPROFILE` + 该连接器自身显式配置的 `env`），绝不将宿主守护进程的环境变量或其他 Bot 的密钥泄漏给子进程。
- **实时状态同步**：
  - 每次增删改或完成 OAuth 绑定后，立即调用 `state.notify_agent_state_changed(&agent.id, &["connectors", "integrations", "soulProfile"])`！

### 3.2 内置极简预设模板库（`GET /api/mcp/presets`）与智能片段解析（`POST /api/mcp/parse-snippet`）

1. **预设目录（`McpPresetTemplate`）**：返回开箱即用的卡片定义（包含图标、适用对象 `personal / team_bot / both`、通俗中文表单字段定义）：
   - **`outlook`**（推荐置顶 · 内置原生零依赖）：
     - 在 Personal Boro 上标题为 **「个人 Outlook 邮箱与日历」**（提示：绑定你本人的工作邮箱）；
     - 在 Team Bot 上标题为 **「虚拟员工 Outlook 专属邮箱」**（强提示：请绑定为该 Team Bot 单独开设的员工邮箱账号，作为独立员工收发邮件与管理日程）。
   - **`gitea`**（Team Bot 推荐置顶 · 内置原生零依赖）：
     - 标题 **「Gitea 企业代码仓与 PR 协作」**（填入 Gitea 地址 + 该虚拟员工的 Access Token + 默认组织，自动识别员工账号）。
   - **精选常用标准 MCP 一键模板**（用户只需填 1 个参数，后端/前端自动拼好 `command / args / env`）：
     - `filesystem`（本地指定目录读写 · 仅需选择/填入目录路径）
     - `fetch`（网页内容提取 MCP）
     - `github`（GitHub 协作 · 仅需填 `GITHUB_PERSONAL_ACCESS_TOKEN`）
     - `gitlab`（GitLab 协作 · 仅需填 `GITLAB_PERSONAL_ACCESS_TOKEN` + `GITLAB_API_URL`）
     - `postgres`（PostgreSQL 数据库只读/查询 · 仅需填连接串 `DATABASE_URL`）
     - `slack` / `notion` / `custom_http` / `custom_stdio`
2. **智能配置粘贴解析器（`parse_mcp_snippet`，前端本地也可同步实现即时解析）**：
   - 支持直接粘贴：
     - Claude Desktop / Cursor 风格的 `{ "mcpServers": { "xxx": { "command": "...", "args": [...], "env": {...} } } }`；
     - 单个 Server JSON `{ "command": "...", "args": [...] }` 或 `{ "url": "https://...", "headers": {...} }`；
     - 纯命令行字符串（如 `npx -y @modelcontextprotocol/server-filesystem /Users/me/Docs`）或纯 URL（`https://mcp.internal/mcp`）。
   - 自动拆解出规范的 `name`、`McpTransportSpec` 及敏感字段列表，一键填入可视化表单！
3. **宿主机运行时自检（`GET /api/mcp/runtimes`）**：
   - 探测 `node`、`npx`、`uvx`、`python3`、`docker` 是否在服务端 `PATH` 可用并返回版本号，在 UI 选择 `Stdio` 模板时提前给出绿色就绪标识或友好安装提示。

---

## 四、Phase 3：桌面端极简「连接与 MCP」体验落地（`apps/desktop`）

### 4.1 路由、契约与 `AppRuntime` 集成

1. 修改 `apps/desktop/src/shared/link-registry/index.ts`：
   - 在 `BotConfigurationTab` 与 `ALLOWED_TABS` 中加入 `'connectors'`。
2. 修改 `apps/desktop/src/shared/ea-types.ts`、`apps/desktop/src/shared/desktop-contracts/bots.ts` 与 `apps/desktop/src/main/ipc-handlers/bots.ts`：
   - 新增类型：`OutlookAuthConfig`、`McpPresetTemplate`、`McpRuntimeCheck`、`AgentConnectorsResponse`、`DeviceCodeChallenge`；扩展 `McpTransportSpec` 支持 `builtin_outlook` 与 `builtin_gitea`。
   - 新增 RPC 方法：`listMcpPresets`、`checkMcpRuntimes`、`listAgentConnectors`、`upsertAgentConnector`、`deleteAgentConnector`、`testAgentConnector`、`startOutlookDeviceCode`、`pollOutlookDeviceCode`。
3. 修改 `apps/desktop/src/renderer/app-runtime/index.ts`：
   - 在 `StateRevisions` 与 `handleAgentStateChanged` 中支持 `'connectors'` 家族，任何连接器变更立即触发右侧详情栏与打开中的连接面板同步刷新。

### 4.2 新建零门槛可视化组件 `apps/desktop/src/renderer/views/tabs/connectors-tab.tsx`

将该 Tab 同时挂载到 `BotConfigureDialog` 的 **`PERSONAL_TABS`**（个人 Boro）与 **`TEAM_BOT_TABS`**（Team Bot）：

1. **顶部权限感知横幅**：
   - **个人 Boro 视图**：提示 *“自由配置你的个人工具连接。绑定的个人 Outlook 与个人 MCP 仅对你本人的 Boro 可见，绝不会共享给其他同事或群聊。”*
   - **Team Bot 视图（管理员态 `canConfigure === true`）**：提示 *“当前虚拟员工拥有独立的员工身份。请为其绑定专属的企业 Outlook 邮箱账号与专属 Gitea 员工账号。”*
   - **Team Bot 视图（普通成员只读态 `canConfigure === false`）**：展示干净的只读已连接能力列表（如 `Outlook · sec-fixer@enterprise.local [已连接]`、`Gitea · @sec-fixer-bot [已连接]`），明确标注 *“连接配置仅限系统管理员与该 Team Bot 管理员修改；你可在对话中直接请该虚拟员工协助收发邮件或处理 Gitea 仓库任务。”*

2. **第一屏：核心业务连接器向导卡（Outlook & Gitea 一键配置）**：
   - **Outlook 专属连接卡**（Personal Boro 与 Team Bot 均展示，文案随身份自动适配）：
     - 已连接时：高亮展示绿色状态点、绑定的邮箱账号（如 `bob@enterprise.local` 或虚拟员工 `sec-bot@enterprise.local`）、`测试连通性`、`重新授权`、`断开` 按钮，以及 `发信/建日程前需人工确认` 安全开关。
     - 点击配置时：提供极简分段引导：
       - **方式 A（个人与通用推荐）：Microsoft 登录验证码一键授权（Device Code）** —— 填入或使用预设 `Client ID` / `Tenant ID`（默认 `common`），点击「获取登录验证码」，界面直接展示大号验证码 + 「在浏览器打开微软登录页」按钮，后台自动轮询并在授权成功瞬间回显邮箱地址！
       - **方式 B（企业虚拟员工推荐）：企业应用凭据直连（Client Credentials / 令牌）** —— 填入 `Tenant ID`、`Client ID`、`Client Secret` 与 **虚拟员工邮箱地址 (`sec-bot@company.com`)**，点击「一键验证并保存」即可完成无人值守绑定！
   - **Gitea 企业代码平台连接卡**（Team Bot 默认醒目展示；Personal Boro 也可在模板中选用）：
     - 仅需 3 个直观输入项：
       1. `Gitea 服务地址`（如 `https://gitea.company.local`）
       2. `虚拟员工访问令牌 (Access Token)`（密码脱敏框）
       3. `默认组织 / Owner（选填）`
     - 点击 **「验证账号并连接」** -> 立即调用测试接口并在卡片上回显验证通过的 Gitea 虚拟员工身份（如 `已绑定独立员工账号：@sec-fixer-bot <sec-fixer@company.local> · 13 个工具就绪`）！

3. **第二屏：极简 MCP 扩展中心（让 MCP 配置像装插件一样简单）**：
   - 提供三种零门槛添加方式切换：
     1. **「精选模板一键添加」**：网格展示 `Filesystem`、`Fetch`、`GitHub`、`GitLab`、`PostgreSQL`、`Slack`、`Notion` 等卡片 -> 点击卡片只弹出 1~2 个必填项（如文件夹选择或 Token 输入），自动隐藏底层复杂的 `npx` 参数！
     2. **「粘贴 JSON / 命令智能识别」**：大输入框支持直接粘贴任意 Cursor/Claude 的 `mcpServers` JSON 或一行命令，点击「自动解析」立即生成可视化配置！
     3. **「高级自定义 (Stdio / HTTP)」**：提供清晰的动态 Key-Value 行编辑器用于配置 `环境变量 (Env)`（敏感键值自动掩码显示）与 `HTTP Headers`，顶部附带宿主机 `Node/npx`、`uvx`、`Python` 环境就绪绿标检测。
   - 每个已添加的 MCP 服务均带有状态徽章（`已连接 · N 个工具` / `离线`）、一键重连/诊断（展示延迟与展开查看具体工具列表）与删除按钮。

### 4.3 右侧详情栏 `BotDetailsPane` 增加「已连接账号与 MCP」快捷卡片

修改文件：`apps/desktop/src/renderer/views/bot-details-pane.tsx` & `modals/bot-configure-dialog.tsx`
- 在 `BotConfigureDialog` 中：
  - `PERSONAL_TABS` 加入 `{ id: 'connectors', labelKey: 'botConfig.tabs.connectors' }`；
  - `TEAM_BOT_TABS` 加入 `{ id: 'connectors', labelKey: 'botConfig.tabs.connectors' }`（注：允许普通成员也点开看到只读的已绑定员工邮箱/Gitea 身份说明，而修改表单与 `secrets / access` 严格仅管理员可见可改！）。
- 在右侧 `BotDetailsPane` 中（Personal Boro 与 Team Bot 均展示）：
  - 显示 **「应用连接与 MCP (`connectors`)」** 卡片：直观列出当前已激活的连接（如 `Outlook (alice@...)`、`Gitea (@sec-bot)` 及已启用的 MCP 数量），点击直接打开 `BotConfigureDialog` 的 `'connectors'` 标签页！

---

## 五、Phase 4：自动化验收测试清单（Rust Mock Server E2E + Desktop Vitest）

### 5.1 新增端到端集成测试 `crates/ea-gateway/tests/bot_outlook_gitea_and_mcp.rs`

在测试进程内用 `axum` 启动本地轻量 **Mock Microsoft Graph Server** 与 **Mock Gitea v1 API Server**，真实跑通全套网络协议、工具路由与权限隔离：

1. **`personal_boro_outlook_is_self_service_and_strictly_isolated_per_employee_e2e`**：
   - 普通员工 `usr_bob`（`SystemRole::Member`）无需任何管理员权限，调用 `POST /api/agents/{bob_boro_id}/connectors` 为自己的 Boro 配置个人 Outlook（连接本地 Mock Graph Server，身份回显 `bob@enterprise.local`）；
   - 同时 `usr_alice` 为自己的 Boro 配置 `alice@enterprise.local` 的 Outlook；
   - 验证隔离性：
     - `usr_bob` 访问 `GET /api/agents/{alice_boro_id}/connectors` 返回 `403 FORBIDDEN`；
     - API 返回给 `usr_bob` 自己的配置中，`access_token` / `refresh_token` 已被严格脱敏为 `"••••••••..."`；
     - `usr_bob` 在与自己 Boro 的会话中调用 `search_tool("outlook")` + `use_tool("outlook__list_messages")` 与 `use_tool("outlook__send_email")`，Mock Graph Server 收到的请求携带的 100% 是 **Bob 本人的 Token**，返回 Bob 的收件箱邮件；Alice 的会话则 100% 路由到 **Alice 本人的邮箱**，零串号！
     - 在包含 Boro 的群聊房间中调用 `search_tool("outlook")`，断言**绝不会暴露 Alice 或 Bob 的私人 Outlook 工具**！

2. **`team_bot_outlook_and_gitea_act_as_independent_employee_and_enforce_admin_rbac_e2e`**：
   - 普通员工 `usr_bob`（`Member`）尝试调用 `POST /api/agents/agt_team_sec_fixer/connectors` 为 Team Bot 修改或添加 Outlook / Gitea / MCP -> **断言严格返回 `403 FORBIDDEN`**！
   - 系统管理员 `usr_alice`（以及测试被授予单 Bot `managers` 权限的指定 Bot 管理员 `usr_carol`）调用接口为 `agt_team_sec_fixer` 配置：
     1. 虚拟员工专属 Outlook（`ClientCredentials` 模式，绑定 `sec-fixer-bot@enterprise.local`）；
     2. 虚拟员工专属 Gitea（绑定本地 Mock Gitea Server，Token 对应员工账号 `@sec-fixer-bot`）；
   - 调用 `/test` 验证连通性，断言自动写回 `account_identity`（`sec-fixer-bot@enterprise.local` 与 `@sec-fixer-bot`）；
   - 随后**普通员工 `usr_bob`** 打开与 `agt_team_sec_fixer` 的对话：
     - `GET /api/agents/agt_team_sec_fixer/connectors` 对 Bob 仅返回脱敏无密文的只读能力徽章（`can_configure: false`）；
     - Bob 在 `Execute` 模式下请 `@sec-fixer` 查看 Gitea PR、评论 Issue 并发送汇总邮件 -> `@sec-fixer` 成功调用 `gitea__get_pull_request`、`gitea__comment_issue` 与 `outlook__send_email`，且 Mock Server 验证发信人与评论人均是独立员工 **`sec-fixer-bot`**！
     - 当会话切为只读 `Plan` 模式时，调用 `gitea__list_pull_requests`（只读）允许通过，而调用 `outlook__send_email` 或 `gitea__create_pull_request`（写操作）被安全拦截！

3. **`smart_mcp_snippet_parser_and_block_zero_invariance_e2e`**：
   - 测试 `POST /api/mcp/parse-snippet` 对 Cursor/Claude `mcpServers` JSON、单对象 JSON、命令行字符串三种输入均能准确解析并识别需脱敏的环境变量；
   - 断言配置任意数量的个人/Team Bot Outlook、Gitea 与自定义 MCP 后，`tool_definitions_for_session_with_filter` 生成的 Block 0 JSON 与空状态下**逐字节完全一致**！

### 5.2 新增前端单测 `apps/desktop/src/renderer/__tests__/connectors-and-easy-mcp.test.tsx`

使用 Vitest 验证：
1. 普通员工打开个人 Boro 的「连接与 MCP」标签页时，`canConfigure === true`，可完成个人 Outlook 绑定、点击精选 MCP 模板卡片及通过「粘贴 JSON 智能识别」自动填充命令与脱敏环境变量；
2. 普通员工打开 Team Bot 的「连接与 MCP」标签页时，仅展示虚拟员工已绑定的独立 Outlook / Gitea 账号只读状态卡，无编辑/删除入口；而系统管理员或该 Team Bot 管理员打开时可完整配置并一键验证 Outlook 与 Gitea 连接。

---

## 六、执行验收命令

```bash
# 1. Rust 全工作区编译与测试（含 Mock Graph + Mock Gitea 端到端集成测试）
cargo test --workspace

# 2. Desktop 前端类型检查、Vitest 单测与构建校验
cd apps/desktop
npm test
npm run build
```

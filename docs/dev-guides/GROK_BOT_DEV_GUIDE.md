# EnterpriseAgent 进阶开发指南：基于 `grok-build` 构建通用数字员工、全功能 MCP 与多 Bot 群聊工作台

> **致下一会话开发模型的执行指令（Read First）**
> 本文档是跨会话架构交接规范。在开始编码前，请先阅读本文件与项目根目录 `README.md`，并在对应阶段按需查阅本机参考源码库 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build`（SpaceXAI 官方开源的 `grok-build` 仓库，Apache-2.0 协议）。
> **核心铁律**：
> 1. 任何改动必须保持现有工作区 `make test`（`cargo test --workspace` + `apps/desktop` 单测与打包）和 `make smoke` 100% 通过；
> 2. 严禁将 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build/crates/codegen/xai-grok-shell` 等重耦合顶层包整包拉入工作区，必须遵循本文档第 2 节的「精准 Vendor + 模块拆骨移植 + 依赖隔离」策略；
> 3. 严格保护 `crates/ea-core/src/context.rs` 中的 **Block 0 静态前缀缓存（KV Cache Prefix Stability）**，确保多 Bot 在公司内网 Mac Studio（`Qwen 3.8 Next`）上共享同一静态 System Prompt 与 Tool 定义前缀。

---

## 1. 当前工作区现状与目标差距盘点

### 1.1 当前已落地能力（Baseline）
当前工作区 `/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent` 已具备完整的 Rust 守护进程（11 个 `ea-*` crate + 7 个已从 `grok-build` vendor 的基础 crate）与 Electron + React 19 桌面端（`apps/desktop`）：
- **已 Vendor 的 `grok-build` Crate（位于 `vendor/grok-build/`）**：
  `xai-token-estimation`、`xai-interjection-core`、`xai-grok-compaction`、`xai-tool-types`、`xai-sandbox-net`、`xai-grok-egress-proxy`（含宿主代持凭据 `HeaderInjector`）、`xai-hooks-plugins-types`。
- **已有核心链路**：
  `ea-protocol`（SQ/EQ 协议）+ `ea-llm`（DeepSeek / Mac Studio `Qwen 3.8 Next` OpenAI 兼容流式推理）+ `ea-policy`（Sentinel 审批与 SQLite 审计）+ `ea-workspace`（文件读写、3-pass `apply_patch`、Shadow Git Checkpoint、基础 Git Worktree）+ `ea-sandbox`（macOS Seatbelt + 出网代理桥）+ `ea-mcp`（极简版 JSON-RPC 客户端）+ `ea-extensions`（三层记忆/Skills/Hooks）+ `ea-scheduler`（Cron/Interval/Webhook）+ `ea-gateway`（Axum REST/WS + 单 Bot 会话管理）。

### 1.2 本次迭代三大核心目标与现有差距

| 目标域 | 现有实现短板 | 对标 `grok-build` 的升级目标 |
| :--- | :--- | :--- |
| **A. 通用数字员工与工业级 MCP 体系** | 1. `ea-mcp` 仅 400 行手写 JSON-RPC：无 OAuth 2.1/凭据持久化、无 SSE 退避重连、无健康巡检（`doctor`）、不支持 `.grok/config.toml` / `.mcp.json` / Cursor 配置多源发现与 `${ENV}` 展开；<br>2. 直接把所有 MCP 工具拼进 `tool_definitions_for_session`，既容易突破 64 字符函数名限制，又破坏跨 Bot 的 Block 0 KV Cache，且超大返回结果直塞上下文；<br>3. `run_shell` 仅支持一次性短命令，缺乏常驻交互式 PTY 终端。 | 1. 在 `ea-mcp` 内部隔离引入官方 `rmcp` SDK，移植 `xai-grok-mcp` 的多源配置合并、OAuth 凭据仓、SSE 退避重连、健康探针与 `McpInheritance`；<br>2. 落地 **`search_tool` + `use_tool` 两阶段元工具** + **>20KB 输出自动落盘 `mcp/`（Concise Namespace 双通道）**；<br>3. Vendor `ptyctl` 提供常驻交互式终端与实时终端流，引入 APFS `reflink-copy` 毫秒级零拷贝工作区克隆。 |
| **B. 跨 Bot 协同通信与子智能体升级** | 1. `ea-core/src/tools.rs` 中的 `run_subagent` 只是同步阻塞 8 步循环玩具，不支持后台异步运行、不支持运行中插话、不支持完结后原地唤醒；<br>2. 不同持久 Bot 之间完全隔离，无法互相发现、派活或查阅进度。 | 1. Vendor `xai-message-delivery-core` + `xai-tool-protocol` + `xai-computer-hub-core/src/bot_tools.rs`；<br>2. 实现全套 **`bot_list_agents` / `bot_search_agents` / `bot_send_prompt`（`fire_and_forget` \| `blocking` \| `async`） / `bot_await_turn` / `bot_transcript_offbox`**；<br>3. 实现 `Steer` / `Queue` / `Interject` 安全点消息注入、完成态原地唤醒及 **`4` 在途 / `32` 累计防死循环配额熔断**。 |
| **C. 自研类 Grok 多 Bot 群聊工作台** | 1. 会话与 `AgentProfile` 严格 1:1 绑定，无“群房间”模型；<br>2. 前端 `apps/desktop` 仅支持单 Bot 对话视图，无建群、群成员管理、`@Bot` 点名、多 Bot 头像气泡与多专员并行状态条。 | 1. 采用 Grok 源码同款 **「群即 `is_group = true` 的聚合 Agent」组合模式（Composite Pattern）**，复用单聊会话与 `rollout.jsonl` 基础设施；<br>2. **固定主控分诊策略**：群内 `@专员` 消息直达目标专员；**未点名消息固定路由给群内的 `Primary Bot` 先接话，再由 `Primary Bot` 调用 `bot_send_prompt` 点名群内其他专员协助并在群聊冒泡**；<br>3. 强制执行 **`group-chat` 权限降级铁律**（群聊内禁用 `AllowForSession` 长期免批，仅允许单次审批 `ApproveOnce`）。 |

---

## 2. 需要新增引入的 Crate 清单与依赖边界规范

### 2.1 第一类：从本机 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build` 直接 Vendor 到 `vendor/grok-build/` 的 Crate

这些 Crate 在原仓库均为 Apache-2.0 协议且依赖极干净，可直接拷贝至 `vendor/grok-build/` 并加入根 `Cargo.toml` 的 `[workspace.members]`：

| 待 Vendor Crate 名称 | 本机源路径（相对于 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build`） | 外部依赖复杂度 | 引入用途与裁剪说明 |
| :--- | :--- | :--- | :--- |
| **`xai-message-delivery-core`** | `crates/common/xai-message-delivery-core` | **0 外部依赖（纯 `std`）** | 提供跨重启持久身份 `AgentId`（`ag1.*` / UUIDv7）、单次激活 `AttemptId`（`at1.*`）、防伪能力地址 `AgentAddress`（`aa1.*`）、`DeliveryEnvelope` 以及 `TurnBinding` 安全点投递状态机（`Pending -> Projecting -> Delivered`）。原样拷贝即可编译。 |
| **`xai-tool-protocol`** | `crates/common/xai-tool-protocol` | 极轻（仅依赖已有的 `xai-tool-types`, `serde`, `uuid`） | 提供完整的 `bot_relay` 协议结构（`BotRosterEntry`, `BotBindConversationParams`, `BotEventEnvelope`, `HubChannel`, `HUB_KIND_BOT_AGENT_TURN_COMPLETED` 等）与标准 `ToolId`/`ToolCapabilities`。注：若无需跨语言生成 Swift/Kotlin，可将 `#[typeshare]` 属性替换为条件编译或保留 `typeshare = "1"` 依赖，并删去 `generated/` 目录减小体积。 |
| **`xai-computer-hub-core`**（重点取 `bot_tools.rs` 与 Registry） | `crates/common/xai-computer-hub-core` + `crates/common/xai-tool-runtime` | 轻（见下方 Protobuf 避坑说明） | **`src/bot_tools.rs` 是跨 Bot 协同工具的唯一标准 Schema 真相源**（含 `bot_list_agents`, `bot_search_agents`, `bot_send_prompt`, `bot_await_turn`, `bot_transcript_offbox` 等 12 个工具定义与 6KB 上下文预算单测）。<br>**编译避坑**：`xai-tool-runtime` 原生依赖了需要 `dotslash + protoc` 编译的 `xai-grok-tools-api`；vendor 时请直接移除 `xai-tool-runtime` 中未使用的 gRPC proto 转换模块，保持纯 Rust 零 `protoc` 构建！ |
| **`ptyctl`** | `crates/codegen/ptyctl` | 独立干净（**零 `xai-*` 内部依赖**，仅依赖 `portable-pty`, `alacritty_terminal`, `terminput`, `tokio`, `axum`） | 数字员工必备的**常驻交互式 PTY 终端控制器**。内置 VT100 屏幕网格状态机（随时读取干净终端快照而不被进度条刷爆上下文）与 `broadcast::Sender<Vec<u8>>` WebSocket 实时终端流推送。 |
| **`xai-prompt-queue`** | `crates/codegen/xai-prompt-queue` | 极轻（仅 `serde`, `serde_json`） | 前后端共享的排队/插队消息队列线协议结构。 |
| **`xai-sqlite-journal`** | `crates/codegen/xai-sqlite-journal` | 极轻（`rusqlite 0.37`, `strum`, `libc`） | 自动检测文件系统类型：本地 NVMe/APFS 启用 `WAL`，NFS/SMB 网络挂载盘自动降级为安全日志模式，防止多容器共享存储时 `-shm` mmap 损坏数据库。 |
| **`xai-grok-file-lock`** | `crates/codegen/xai-grok-file-lock` | 极轻（`fs2`, `libc`） | 有界轮询跨进程文件排他锁，保护多 Bot 共享工作区与配置文件原子写入。 |
| **`xai-circuit-breaker`** | `crates/common/xai-circuit-breaker` | 极轻（仅 `log`，关闭 `grpc` feature 即可） | 保护对 Mac Studio 推理节点及外部不稳定 MCP HTTP 服务的调用熔断与半开恢复。 |

> **⚠️ 严禁整包 Vendor 的黑名单（请勿踩坑）**：
> 不要直接将 `xai-grok-shell`、`xai-grok-agent`、`xai-grok-mcp`、`xai-grok-sampler` 整包拖进 `vendor/`！它们耦合了 xAI 内部账号体系（`xai-grok-login`）、云端配置（`gcloud-storage`）、混淆宏（`obfstr`）以及 `async-openai` 私有 Git Fork。对于这些包中的优秀逻辑，请按第 3~4 节指导**精准移植具体 `.rs` 算法模块**到我们自己的 `ea-mcp`、`ea-core` 与 `ea-policy` 中。

---

### 2.2 第二类：需要新增引入到 `Cargo.toml` 的外部生态 Crate（crates.io）

请在根 `/Users/zhangchenhao/Documents/Gemini/EnterpriseAgent/Cargo.toml` 或对应子 Crate 中补充以下生产级依赖：

```toml
# --- 1. 工业级 MCP 协议栈（注意：rmcp 3.4 与 reqwest 0.13 必须严格封闭在 crates/ea-mcp 内部！） ---
# 在 crates/ea-mcp/Cargo.toml 中单独声明，绝不导出 reqwest 0.13 类型到公共 API（其余 workspace 继续用 reqwest 0.12）：
# rmcp = { version = "3.4", features = ["auth", "client", "transport-async-rw", "transport-streamable-http-client-reqwest", "reqwest"] }
# reqwest = { version = "0.13", default-features = false, features = ["json", "rustls", "stream"] }
# sse-stream = "0.2"
# oauth2 = "5"

# --- 2. 持久交互式终端 (供 vendor/grok-build/ptyctl 与 ea-sandbox 使用) ---
alacritty_terminal = "0.26.0"
portable-pty = "0.9"
terminput = "0.3"

# --- 3. macOS APFS 零拷贝工作区克隆、热重载监听与无损配置编辑 ---
reflink-copy = "0.1"              # 在 macOS APFS 上调用 clonefile 实现 <1ms 零额外空间工作区克隆（参考 xai-fast-worktree）
notify = "8"                      # 监听 .ea/config.toml, .grok/config.toml, .mcp.json, SKILL.md 实时热重载
notify-debouncer-mini = "0.6"
fs2 = "0.4"                       # 配合 xai-grok-file-lock 做跨进程文件锁
toml_edit = "0.22"                # CLI/UI 增删改 MCP 配置时完整保留用户手写的 TOML 注释

# --- 4. Shell AST 级安全审计与高并发基础设施 ---
tree-sitter = "0.26"              # 参考 xai-grok-permission-rules，将复合 Shell 命令解析为 AST 逐条过 Sentinel 策略
tree-sitter-bash = "0.25"
backon = "1.6"                    # 异步指数退避重试（替代手写 sleep，用于推理排队与 MCP SSE 重连）
arc-swap = "1.7"                  # 热切换 DaemonConfig 与活跃 MCP 路由快照而无需加全局读锁
strum = { version = "0.27", features = ["derive"] }
blake3 = "1"                      # 记忆条目与附件内容哈希去重
```

*(可选扩展)*：
- 若后续对接 Mac Studio 本地 Embedding 模型做语义记忆混合检索，可在 `ea-extensions` 引入 `sqlite-vec = "=0.1.7-alpha.2"`（参考 `grok-build/crates/codegen/xai-grok-memory/Cargo.toml`），与 `rusqlite` 内置 FTS5 组成单文件混合检索引擎。
- 若后续需要让 VS Code / Zed 编辑器直连企业 Bot 员工，可引入 `agent-client-protocol = { version = "0.10.4", features = ["unstable"] }` 并 vendor `xai-acp-lib`。

---

## 3. 模块一开发规范：通用数字员工底座与全功能 MCP 体系（`ea-mcp` & `ea-core`）

### 3.1 升级 `crates/ea-mcp`（对标 `xai-grok-mcp`）
请参考 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build/crates/codegen/xai-grok-mcp/src/` 与文档 `07-mcp-servers.md`，对 `crates/ea-mcp` 进行以下重构：

1. **版本隔离封装（Quarantine Pattern）**：
   仿照 `xai-grok-mcp/Cargo.toml`，在 `ea-mcp` 内部使用 `rmcp 3.4`（`TokioChildProcess` 处理 `stdio` + `StreamableHttpClientTransport` 处理远程 `http`/`sse`）并搭配退避客户端包装器（参考 `xai-grok-mcp/src/mcp_http_client.rs` 修复零退避 SSE 重连死循环）。
2. **多源配置自动发现与优先级合并**：
   除了现有的 SQLite `mcp_servers` 表（代表用户在桌面 GUI 手动添加的全局服务），新增配置文件扫描器，按以下优先级从低到高自动合并（同名高优覆盖）：
   - 全局配置：`<data_dir>/config.toml` 的 `[mcp_servers.<name>]`
   - 兼容生态配置（可通过开关启停）：项目根或用户目录下的 `.mcp.json`、`.cursor/mcp.json`、`~/.claude.json`
   - 项目级配置（最高优）：从 `workspace_cwd` 向上回溯至 Git 根目录的 `.ea/config.toml` 或 `.grok/config.toml`
   - **环境变量安全展开**：支持在 `headers` 和 `env` 中写 `"Bearer ${GITHUB_TOKEN}"`，在连接建立时从宿主环境变量动态解析，落盘时用 `toml_edit` 原样保留占位符不泄密。
   - **超时与精细控制**：支持 `startup_timeout_sec`（默认 30s，冷启动 `npx`/`uvx` 必备）、`tool_timeout_sec`（默认 600s）以及按工具名覆盖的 `tool_timeouts = { slow_query = 120 }`。
3. **严格的 `server__tool` 命名规范（移植 `xai-grok-mcp/src/tool_name.rs`）**：
   - 将当前 `ea-mcp/src/lib.rs:192` 的 `mcp__{}__{}` 统一对齐为 Grok 标准双下划线格式 **`<server>__<tool>`**（例如 `github__create_issue`、`postgres__query`）：
     - `server` 必须以字母或 `_` 开头，仅含 ASCII 字母、数字、`_`、`-`，且不能以 `_` 结尾（避免产生 `___` 歧义）；
     - 完整目录键 `<server>__<tool>` 最长允许 **256 字符**。
4. **核心改造：用 `search_tool` + `use_tool` 替代全量拼接，守护 Mac Studio KV Cache！**
   - **删除** `crates/ea-core/src/context.rs:221` 中将所有 MCP 工具直接 `defs.extend(...)` 塞进每次 LLM 请求的做法！
   - 改为在 `static_tool_definitions()` 中固定注册两个标准元工具（保证所有个人 Bot、专员 Bot、群聊总管 Bot 的 Block 0 工具列表 **100% 字节级一致**！）：
     - `search_tool({ query: string, server?: string })`：在当前会话可见的已启用 MCP 工具目录中按名称/描述做关键词 + BM25 检索，返回匹配工具的 `qualified_name`、描述与 JSON Schema；
     - `use_tool({ tool_name: string, tool_input?: object, tool_input_file?: string })`：调用指定 `<server>__<tool>`（支持像 Grok 一样传 `tool_input_file` 本地 JSON 文件路径以处理超大写入负载，见 `07-mcp-servers.md:244-270`）。
5. **大输出双通道截断落盘（Concise Namespace + Spill-to-Disk）**：
   当 `use_tool` 返回文本超过 `max_output_bytes`（默认 `20_000` 字节，可配置）时：
   - 向前端 UI 推送完整 `EventMsg::ToolOutputDelta` 供人类查阅；
   - 将完整原始响应落盘至 `sessions/<session_id>/mcp/<call_id>.json`，仅向模型上下文返回前 `20_000` 字节摘要 + `"Full output saved to <path>; use read_file / search_files to inspect specific ranges."`。
6. **Agent 级 `McpInheritance` 与连接健康诊断（`doctor`）**：
   在 `ea_protocol::AgentProfile` 中升级现有的 `mcp_server_ids: Vec<String>` 为向后兼容的 `McpInheritance` 策略（`All` | `None` | `Named(Vec<String>)` | `Except(Vec<String>)`），并在 `ea-gateway` 增加 `POST /api/mcp/:id/doctor` 与 OAuth 授权状态端点供桌面端调试。

### 3.2 引入 `ptyctl` 常驻终端与 APFS 零拷贝工作区
1. **常驻终端工具集**：基于 `vendor/grok-build/ptyctl` 在 `ea-core` 注册会话级 PTY 管理器，新增内置工具 `pty_exec_or_open`、`pty_send_input`、`pty_snapshot`、`pty_kill`（同样受 `ea-policy` + `tree-sitter-bash` AST 审批门控），并通过 `ea-gateway` WebSocket 暴露实时终端流供桌面端右侧 Inspector 面板实时观看。
2. **APFS `clonefile` 极速隔离**：在 `crates/ea-workspace/src/checkpoint.rs` 中，优先尝试 `reflink_copy::reflink_or_copy` 对工作目录进行 CoW 克隆（macOS APFS 下零额外空间、毫秒级完成），回退路径保留现有 Git Worktree。

---

## 4. 模块二开发规范：跨 Bot 通信总线（`BotRouter` & 安全点投递）

参考 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build/crates/common/xai-computer-hub-core/src/bot_tools.rs` 与 `crates/codegen/xai-grok-tools/src/implementations/grok_build/task/coordinator/`，在 `ea-core` 新建 `bot_router.rs` 并在 `ea-gateway` 注入全局实例：

### 4.1 注册标准 `bot_*` 协同工具（放入 `static_tool_definitions`）
直接使用 `bot_tools.rs` 中的规范，为智能体注册以下核心跨 Bot 协同工具（通过 `AgentProfile` 上的 `allow_bot_collaboration: bool` 控制执行权限，不改变 Block 0 Schema）：
1. **`bot_list_agents({})`**：列出当前用户/团队可见的所有活跃及常驻专员 Bot（返回精确 `agent_id`、`handle`、`name`、`description`、`status: "running" | "idle"`）。提示词强制约束模型：**严禁凭记忆手打名字或截断 ID，必须原样复制 `bot_list_agents` 返回的 `agent_id` 或 `<group_roster>` 中的 ID**。
2. **`bot_search_agents({ query, status?, limit? })`**：按职责描述或名字检索最匹配的专员 Bot。
3. **`bot_send_prompt({ agent_id, prompt, mode?, on_busy?, paths?, room_session_id? })`**：
   - `mode` 支持三种语义：
     - `"fire_and_forget"`（默认）：目标会话入队接收后立即返回 `{ accepted: true, handle }`；
     - `"blocking"`：挂起等待目标专员完成当前 Turn，直接返回其最终回复文本（若超时则返回未完结 `handle`）；
     - `"async"`：立即返回 `{ accepted: true, handle: { target_agent_id, target_session_id, turn_id } }`，当目标专员完成该 Turn 时，自动通过 `xai-interjection-core` 向调用方的安全点投递完成通知！
   - `on_busy` 支持三种冲突策略：`"queue"`（排在空闲后新开一轮）、`"supersede"`（注入当前轮安全点 `Steer`）、`"reject"`（正忙则拒绝）。
   - `paths`：支持携带最多 8 个工作区文件（≤25 MiB/个），自动拷贝/硬链接至目标 Bot 会话的 `attachments/` 目录。
4. **`bot_await_turn({ agent_id, handle?, timeout_ms? })`**：
   当 `blocking` 超时或 `async` 尚未收到回执时，凭原 `handle` 续等结果——**严禁模型二次重发 `bot_send_prompt`**。
5. **`bot_get_agent_transcript_tail({ agent_id, limit, before_seq? })` / `bot_transcript_offbox({ agent_id, cursor? })`**：
   直接从 SQLite / `rollout.jsonl` 分页冷读其他专员的历史工作记录，无需唤醒空闲会话 Actor。

### 4.2 安全点消息投递与 `4 / 32` 防死循环风暴熔断
1. 使用 `xai-message-delivery-core` 管理每条跨 Bot 消息的 `DeliveryEnvelope<AgentSource, ...>` 与 `MessageDeliveryLifecycle`（支持 `Queue`、`Steer`、`Interject` 三种投递操作）。
2. 在 `BotRouter` 内置配额守卫（照搬 `coordinator/agent_quotas.rs`）：
   - 同一对 `(sender_session_id, target_session_id)` 同时在途未决消息上限 **`MAX_SENDER_TARGET_IN_FLIGHT = 4`**；
   - 单次主任务激活链路中，单个 Bot 累计外发跨 Bot 消息上限 **`MAX_ATTEMPT_OUTBOUND = 32`**；
   - 触发上限立即返回结构化错误 `QuotaExceeded`，彻底阻断两个 Bot 互相礼貌回复导致的算力死循环。

---

## 5. 模块三开发规范：类 Grok 多 Bot 群聊工作台全栈设计

### 5.1 核心架构：「群即虚拟 Agent」组合模式（Composite Room Pattern）
对齐 `grok-build` 源码中的 `createGroup -> SandAgentSummary(isGroup = true)` 设计，**不要另建一套平行的群聊消息表与群聊 WebSocket 接口**，而是直接扩展现有 `AgentProfile` 与 `SessionMeta`：

#### `crates/ea-protocol/src/lib.rs` 协议扩展设计
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    #[default]
    Personal,
    TeamBot,
    /// 多 Bot + 多人类协同群聊房间（Composite Agent Room）
    Group,
}

/// 扩展 AgentProfile 新增字段（全部加 #[serde(default)] 保持旧库 100% 兼容）：
pub struct AgentProfile {
    // ... 保留全部原有字段 ...
    #[serde(default)]
    pub is_group: bool,
    /// 群内绑定的所有专员 Bot ID 列表（含 Primary Bot）
    #[serde(default)]
    pub member_agent_ids: Vec<String>,
    /// 群内固定主控总管 Bot ID（未 @ 点名的群消息一律固定由它先接话分诊！）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_agent_id: Option<String>,
    /// 拉入群聊的人类同事 Principal ID 列表
    #[serde(default)]
    pub human_member_ids: Vec<String>,
}

/// 消息发言人归属信封（用于群聊多角色气泡渲染）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageAuthor {
    Human {
        principal_id: String,
        display_name: String,
    },
    Agent {
        agent_id: String,
        handle: String,
        name: String,
        avatar_shape: String,
        avatar_color: String,
        is_primary: bool,
    },
}
```

同时扩展 `Op` 与 `EventMsg`（保持向后兼容）：
- `Op::UserTurn` 增加可选字段：
  - `author: Option<MessageAuthor>`（记录是哪位人类成员发的消息）
  - `mentioned_agent_ids: Vec<String>`（前端解析输入框中的 `@handle` 填入）
  - `reply_to_seq: Option<u64>`（支持群聊引用回复 / 子线程）
- `EventMsg` 新增/扩展：
  - 在 `TurnStarted`、`ReasoningDelta`、`TextDelta`、`ToolCallStarted`、`TurnCompleted` 中附带可选的 `speaker: Option<MessageAuthor>`（单聊时可省略或填当前 Bot，群聊时明确标识这段流式输出属于群里的哪一位专员 Bot！）；
  - 新增 `EventMsg::GroupTurnStateChanged { active_member_agent_id: Option<String>, member_activities: Vec<GroupMemberActivity> }`（对应 Grok 源码的 `activeGroupMemberId` + `SandAgentGroupTurn`，实时向前端广播群里谁在执麦、谁在后台思考或调工具！）。

---

### 5.2 群聊核心路由与调度流转（Primary Bot 固定接话 + `bot_send_prompt` 点名协作）

这是已确认的核心产品交互逻辑，请在 `ea-gateway` 与 `ea-core` 中按以下精确状态机实现：

```mermaid
sequenceDiagram
    participant User as 人类成员 (Desktop 工作台)
    participant GW as ea-gateway 群房间协调器
    participant Primary as Primary Bot (群总管 Actor)
    participant SpecA as 专员 Bot A (如 @架构师)
    participant SpecB as 专员 Bot B (如 @安全审计)

    alt 情况 1: 人类显式 @点名某个专员 (mentioned_agent_ids 非空)
        User->>GW: UserTurn("@sec-fixer 检查一下刚改的鉴权中间件")
        GW->>GW: 设置 active_member_agent_id = @sec-fixer
        GW->>SpecB: 直接投递群上下文 + 本条指令
        SpecB-->>GW: 流式输出 (speaker = @sec-fixer) 追加写入群 rollout.jsonl
        GW-->>User: 实时渲染 @sec-fixer 头像与回复气泡
    else 情况 2: 人类发送未点名群消息 (默认固定主控分诊路径)
        User->>GW: UserTurn("帮我们评审当前分支的新接口并补齐安全单测")
        GW->>GW: 未检测到 @点名 -> 固定路由至群配置的 primary_agent_id
        GW->>Primary: 注入群历史摘要 + <group_roster> 花名册 + 用户指令
        Primary-->>User: 先接话 (speaker = Primary Bot): "收到，我先拆解任务并请架构与安全专员协同处理..."
        par Primary Bot 调用 bot_send_prompt 点名群内专员
            Primary->>GW: bot_send_prompt(agent_id=SpecA, room_session_id=群ID, mode="async", prompt="...")
            Primary->>GW: bot_send_prompt(agent_id=SpecB, room_session_id=群ID, mode="async", prompt="...")
        end
        GW-->>User: 广播 GroupTurnStateChanged (@架构师 正在读文件 · @sec-fixer 正在扫描依赖)
        SpecA-->>GW: 专员完成推理 -> 回复以 speaker=SpecA 直接冒泡写入群 rollout.jsonl
        SpecB-->>GW: 专员完成推理 -> 回复以 speaker=SpecB 直接冒泡写入群 rollout.jsonl
        GW->>Primary: 触发 bot_agent_turn_completed 唤醒 Primary Bot 收尾
        Primary-->>User: 汇总两位专员结论给出最终 Checkpoints 审批建议
    end
```

#### 群聊实现的 4 个关键工程细节
1. **自动注入 `<group_roster>` 系统块**：
   当会话属于 `is_group == true` 的群聊时，在 Block 1（`capture_workspace_bootstrap_for_agent` 之后、不影响 Block 0！）动态注入 `<group_roster room_id="..." primary_agent_id="...">`，列出本群所有 `member_agent_ids` 的精确 `id`、`@handle`、`name` 与职责描述，让 `Primary Bot` 无需额外多调一次 `bot_list_agents` 就能零延迟精准调用 `bot_send_prompt` 点名群内队友！
2. **记忆隔离 × 工作区共享**：
   - 群内的每位专员 Bot 在执行任务时，加载的是**该专员自己的 `AgentProfile.instructions`、专属 Skills、专属 `MemoryScope::Agent` 记忆以及专属 `McpInheritance` 工具白名单**（绝不发生角色串味）；
   - 同时，同一群会话下的所有群成员 Bot **共享该群会话的 `workspace_cwd`（或基于 APFS `reflink-copy` 的群级隔离工作树）**，因此专员 A 生成的分析报告或补丁文件，专员 B 和 Primary Bot 可以直接原地读取接力！
3. **群内发言互斥锁（防同时刷屏乱序）**：
   多个专员可在后台**并行**执行推理与只读工具调用（此时状态栏展示多个 Bot 的 `GroupMemberActivity`），但向群主时间线（`rollout.jsonl`）写入完整回复气泡时，由群协调器按完成先后顺序原子追加（每个专员的流式块携带各自的 `turn_id` + `speaker.agent_id`，前端 `transcript-reducer.ts` 按 `(turn_id, speaker.agent_id)` 聚合气泡，互不交错混字）。
4. **`group-chat` 权限降级铁律（对标 Grok `SandStandingGrantUnavailableReason::GroupChat`）**：
   在 `ea-gateway::submit_with_rbac` 与 `ea-core::tools` 中强制校验：当目标会话为群聊（`is_group == true`）时，**一律拦截拒绝 `DecisionKind::AllowForSession`（会话级永久免审）**，仅接受有审批权限的负责人发出的单次 `DecisionKind::ApproveOnce` 或 `Deny`，并在 `EventMsg::ApprovalRequired` 中下发 `standing_grant_disabled_reason: Some("group-chat")`。

---

### 5.3 桌面端工作台改造清单（`apps/desktop` — TypeScript + React 19）

请在保持现有 UI 设计语言与 `StandardSchema` IPC 契约规范的前提下，在 `apps/desktop` 完成以下界面与状态闭环：

1. **协议与状态层（`src/shared/ea-types.ts` & `src/renderer/transcript-store/`）**：
   - 同步新增 `AgentKind = 'personal' | 'team_bot' | 'group'`、`MessageAuthor`、`GroupMemberActivity` 以及群管理 REST 接口（`POST /api/groups` 对应 `createGroup`、`PUT /api/groups/:id/members` 对应 `setGroupMembers`）；
   - 升级 `transcript-reducer.ts`：支持同一会话内按 `(turn_id, speaker.agent_id)` 维护多个并发/串行角色消息气泡，不再假设所有 `assistant` 消息都是同一个固定头像。
2. **左侧导航栏（`src/renderer/views/sidebar-pane.tsx`）**：
   - 新增 **「群聊协作空间（Groups）」** 分组与 `+ 新建群聊` 按钮；
   - 新建群聊弹窗支持：输入群名称、多选拉入群的专员 Bot（≥2 个）、下拉指定 **1 个 `Primary Bot`（群总管，默认高亮）**、勾选参与的人类同事（`Principals`）以及绑定工作区目录。
3. **中间主对话舞台（`src/renderer/views/transcript-stage.tsx` & `chat-composer-input/`）**：
   - **多角色群聊消息流**：每条消息展示对应人类同事或具体专员 Bot 的专属几何头像（`agent-avatar.tsx`）、名称、`@handle` 徽章（Primary Bot 带 `Lead` 标识）以及跨 Bot 委派折叠提示行（如 `⚡ @总管 委派了 @架构师、@安全专员`）；
   - **`@` 点名自动补全**：在群聊输入框敲 `@` 时弹出本群 `member_agent_ids` 候选浮层，选中后插入高亮胶囊并在提交时填入 `mentioned_agent_ids`；不敲 `@` 直接回车则提示 `将由主控 @<PrimaryBot> 接话统筹`；
   - **顶部/底部并行动态指示器**：根据 `GroupTurnStateChanged` 实时渲染群内各专员当前状态（如 `🟢 @架构师 正在调用 search_files · 🟡 @安全专员 正在思考...`）；
   - **群聊审批卡片**：当收到 `standing_grant_disabled_reason === 'group-chat'` 时，自动隐藏“本会话始终允许”按钮，仅展示“批准本次执行”与“拒绝”。
4. **右侧详情抽屉（`src/renderer/views/bot-details-pane.tsx`）**：
   - 当当前选中实体为群聊（`kind === 'group'`）时，展示 **「群成员花名册（支持随时拉新 Bot 进群 / 移出 / 切换 Primary Bot）」「共享工作区 Diff & Checkpoints」「群活跃 MCP 工具视图」**。

---

## 6. 建议的 4 阶段编码推进顺序与验收标准

为确保开发过程稳扎稳打、每一步都有自动化测试兜底，请下一会话模型严格按以下 **4 个 Phase** 顺序推进：

### Phase 1：基础设施 Vendor 与工业级 MCP 升级
- **动作**：
  1. 从 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build` vendor `xai-message-delivery-core`、`xai-tool-protocol`、`xai-computer-hub-core`（含 `bot_tools.rs`）、`ptyctl`、`xai-prompt-queue`、`xai-sqlite-journal`、`xai-grok-file-lock`、`xai-circuit-breaker` 到 `vendor/grok-build/`；
  2. 在 `crates/ea-mcp` 内部封装 `rmcp 3.4` + 多源配置合并（`.ea/config.toml`, `.grok/config.toml`, `.mcp.json`, `.cursor/mcp.json`）+ `<server>__<tool>` 命名校验 + `McpInheritance`；
  3. 在 `ea-core` 切换为固定 `search_tool` + `use_tool` 元工具（附 >20KB 自动落盘 `mcp/`），并接入 `ptyctl` 常驻终端与 `reflink-copy` 快照。
- **验收标准**：`cargo test --workspace` 全绿；编写单测验证不同 `McpInheritance` 的两个 Bot 生成的 Block 0 工具 Schema 字节完全一致，且 `search_tool` / `use_tool` 能按权限隔离调用并截断超大输出。

### Phase 2：跨 Bot 通信总线（`BotRouter` + 安全点投递 + 配额熔断）
- **动作**：
  1. 在 `ea-core` 实现 `BotRouter`，打通 `bot_list_agents`、`bot_search_agents`、`bot_send_prompt`（`fire_and_forget` / `blocking` / `async` + 文件 `paths` 传递）、`bot_await_turn` 与 `bot_transcript_offbox`；
  2. 集成 `xai-message-delivery-core` 安全点投递（`Queue` / `Steer` / `Interject`）及 `4 / 32` 防死循环配额守卫。
- **验收标准**：编写 Rust 集成测试（使用 `Mock` Provider），验证 Bot A 通过 `bot_send_prompt(mode="async")` 唤醒 Bot B、收到完成通知拉取结果，以及超出配额时精准触发 `QuotaExceeded` 熔断。

### Phase 3：后端群聊房间模型与 `Primary Bot` 分诊状态机
- **动作**：
  1. 扩展 `ea-protocol`、`ea-gateway` 与 SQLite 存储支持 `AgentKind::Group`、`createGroup`、`setGroupMembers`；
  2. 实现群会话协调器：显式 `@专员` 直达路由 + 未点名消息固定路由 `Primary Bot` + `<group_roster>` 自动注入 + 专员回复冒泡回群 `rollout.jsonl` + `group-chat` 禁用 `AllowForSession` 安全锁。
- **验收标准**：网关集成测试验证：① 未 `@` 消息固定触发 `Primary Bot` 并成功调用 `bot_send_prompt` 驱动两名专员在群时间线依次发言；② 显式 `@专员` 直接由对应专员回复；③ 群聊内提交 `AllowForSession` 被服务端明确拦截拒绝。

### Phase 4：Electron 桌面端群聊工作台全链路联调与端到端冒烟
- **动作**：
  1. 升级 `apps/desktop` 的 `ea-types.ts`、`transcript-reducer.ts`、新建群聊弹窗、`@` 点名输入框、多头像消息舞台、群专员并行状态条与群成员侧边栏；
  2. 在 `apps/desktop/tests/` 补充群聊状态归约与权限降级单测，并更新 `tools/smoke.mjs` 增加建群与多 Bot 群聊冒烟用例。
- **验收标准**：运行 `make test` 与 `make smoke` 全部零警告、零报错一次性通过。

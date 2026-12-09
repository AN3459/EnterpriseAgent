# Grok-Build 全量非 TUI Crates 解析与“应用尽用、去自研轮子”重构开发指南

> **架构目标**
> 对上游 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build` 仓库中的 **全部 107 个 Workspace Crates**（另含 1 个 fuzz 子包）进行全量解构；**除纯终端 TUI 视图层外，凡是 `EnterpriseAgent` 需要的底层与中台能力一律“应用尽用”**，彻底淘汰仓库内重复手写的简陋轮子，将研发精力聚焦于 `EnterpriseAgent` 独有的**企业多员工身份隔离、群聊多 Bot 协同、Team Bot RBAC 与审批治理、企业办公套件（Excel/PPT/Outlook/Gitea）以及 Electron 桌面体验**。

---

## 一、现状审计：为什么必须做这次底座重构？

对当前 `EnterpriseAgent`（11 个 `crates/ea-*` + 16 个 `vendor/grok-build/*`）的代码审计暴露出两类突出问题：

### 1.1 “引而未用”与“浅尝辄止”
当前 `vendor/grok-build/` 目录下已经迁入了 **16 个 crate**（对应上游 15 个原始 crate + 1 个拆分的 `xai-sandbox-net`），但实际利用率极低：
- **6 个已引入 crate 在业务 `.rs` 代码中 `0` 直接引用**：
  - `xai-message-delivery-core`（已在 `ea-core/Cargo.toml` 声明，0 引用）
  - `xai-prompt-queue`（已在 `ea-core/Cargo.toml` 声明，0 引用）
  - `xai-tool-runtime`（0 引用）
  - `xai-tool-types`（0 引用）
  - `xai-tool-protocol`（业务层 0 直接引用）
  - `xai-grok-file-lock`（甚至未被任何子 crate 的 `Cargo.toml` 引用）
- **4 个已引入 crate 仅停留在“调用一两个辅助函数”或覆盖不全**：
  - `xai-computer-hub-core`：全仓仅在 `ea-core/src/context.rs` 调用了 `grok_bot_tool_description` 两个静态字符串函数，其核心 `ToolRegistry`、`LocalTransport`、`Resolver` 完全未启用。
  - `xai-interjection-core`：仅在 `ea-core/src/session.rs` 用了裸文本 `InterjectionBuffer<()>`，丢弃了图片泛型与回合结束竞态回退，且在 Team Bot 忙碌时被 `ea-gateway/src/team_bot_queue.rs` 完全绕过。
  - `xai-sqlite-journal`：仅在 `ea-gateway`、`ea-mcp`、`ea-policy` 使用，而 `ea-extensions`（`hooks.rs` / `memory.rs` / `reviews.rs`）和 `ea-scheduler` 仍在裸调 `Connection::open` + 硬编码 `PRAGMA journal_mode = WAL`（在企业 SMB/NFS 挂载盘上有 `-shm` 损坏隐患）。
  - `xai-circuit-breaker`：仅用于 `ea-mcp`，而 `ea-llm` 调大模型 API 与外部 Webhook 完全没有熔断保护。

### 1.2 典型的“重复造轮子”重灾区
由于未充分利用 `grok-build` 现成组件，`EnterpriseAgent` 在以下模块手写了大量脆弱代码：
1. **工具调度巨石**：`ea-core/src/tools.rs` 膨胀至 **2,621 行**手写 `match tool_name` 分支，手写 JSON Schema 与参数解析，缺少统一 `Tool` trait、流式进度通知与容错参数反序列化。
2. **Team Bot 忙碌态死锁队列**：`ea-gateway/src/team_bot_queue.rs`（809 行）用单一 FIFO 队列拦截一切消息，导致群聊 `@bot 询问当前进度` 也被迫排队到长任务结束才回复“当前没做任何任务”，缺少 Grok 原生的 `/btw` 旁路问答（Side-Call）、`OperationSet` 权限分级插话与排队消息合并。
3. **LLM 流式采样裸奔**：`ea-llm/src/openai_compat.rs`（736 行）手写 SSE 解析，缺少指数退避重试、`429 Retry-After` 退避、**Doom-Loop（大模型复读/死循环调工具）自动检测与恢复**、以及企业自签根证书（Extra CA）支持。
4. **会话历史局部变量锁定**：`ea-core/src/session.rs`（1,655 行）把 `history: Vec<LlmMessage>` 锁在异步任务局部变量内，回合运行中外部无法安全读取实时对话快照，且手写 `OpenOptions` 拼接 JSONL，压缩后也不落盘可回查的分段 Markdown 归档。
5. **简化版权限与沙盒**：`ea-policy`（387 行）仅做表层命令匹配，缺少 `xai-grok-permission-rules` 的 39 模块复合 Bash AST 拆解、环境变量风险、Git filter 投毒拦截与域名规则；`ea-sandbox` 缺少脱离控制终端防卡死（`xai-tty-utils`）与 `.git/hooks` 写保护自检（`xai-grok-sandbox`）。
6. **高开销 Worktree 与缺失的代码智能**：`ea-workspace/src/checkpoint.rs` 靠递归复制或裸调 `git` 命令管理 Worktree，无孤儿进程扫描 GC、无文件级 Hunk 归因追踪（区分 Agent 改的还是人工改的）、无防抖文件系统事件流、无基于 Tree-sitter 的代码定义/引用图谱（仅靠文本 `grep`）。

---

## 二、`grok-build` 全量 107 个 Workspace Crates 分类解析总表

我们对 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build/Cargo.toml` 声明的全部 **107 个 workspace 成员**（外加 `xai-grok-markdown/fuzz` 测试包）按耦合度与架构职责划分为 **五大处置类别（总计 15 + 39 + 20 + 12 + 21 = 107，零遗漏）**：

```mermaid
flowchart TD
    GB["OSS/grok-build 全量 107 Crates"] --> C1["类别 I：已 Vendored (15个)\n消灭 0 引用，全面接管核心链路"]
    GB --> C2["类别 II：新增整包直接引入 (39个)\n低耦合高内聚，直接替换自研轮子"]
    GB --> C3["类别 III：剥离单机耦合后内核吸收 (20个)\n去 ~/.grok 单例与云遥测，嫁接多租户 RBAC"]
    GB --> C4["类别 IV：纯 TUI 终端渲染层 (12个)\n显式排除，由 Electron 桌面端承担"]
    GB --> C5["类别 V：xAI 专有云 / CLI 自更新壳 (21个)\n显式排除，避免 SaaS 耦合与编译膨胀"]
```

### 类别 I：已 Vendored 的 15 个 Crates（另含 `xai-sandbox-net`）—— 全面激活与深度接管

| # | Crate 名称 | 上游路径 | 当前状态 | 重构接管方向 |
| :- | :--- | :--- | :--- | :--- |
| 1 | `xai-message-delivery-core` | `crates/common/xai-message-delivery-core` | **0 引用** | **核心接管**：用 `Operation`、`OperationSet`、`authorize_operation` 与 `MessageDeliveryLifecycle`（`TurnBinding` + 完成竞态自动回退）重构 `team_bot_queue.rs` 与 `session.rs` 消息投递 |
| 2 | `xai-interjection-core` | `crates/common/xai-interjection-core` | 仅单会话裸文本 | **深度升级**：启用 `PendingInterjection<AttachmentRef>` 支持带图插话，打通跨会话/群聊对运行中 Team Bot 的安全点引导及 `flush_stranded_interjections` 队首回退 |
| 3 | `xai-prompt-queue` | `crates/codegen/xai-prompt-queue` | **0 引用** | **核心接管**：在 `TeamBotWorkCoordinator` 与会话队列启用 `CombineGate` + `combine_prefix_len` + `join_texts`，自动合并同一发送方排队期间连续追发的纯文本补充 |
| 4 | `xai-tool-types` | `crates/common/xai-tool-types` | **0 引用** | **核心接管**：替换 `ea-llm` / `ea-core` 手写 `ToolDefinition`，全面使用 `schema_utils` 与 `serde_lenient`（容忍开源模型输出弱类型 JSON 参数） |
| 5 | `xai-tool-protocol` | `crates/common/xai-tool-protocol` | **0 直接引用** | **核心接管**：统一内置工具、MCP 工具与跨 Bot 路由（`bot_relay`、`HUB_KIND_BOT_AGENT_TURN_COMPLETED`、`ToolOutputWire`、`ToolErrorWire`）的协议帧 |
| 6 | `xai-tool-runtime` | `crates/common/xai-tool-runtime` | **0 引用** | **核心接管**：拆解 `ea-core/src/tools.rs` 2621 行 `match`，所有内置工具实现 `Tool` trait，统一接入 `ToolDispatch`、`ToolStream`、`ToolSearchIndex` 与 `mcp_structured_content` |
| 7 | `xai-computer-hub-core` | `crates/common/xai-computer-hub-core` | 仅调 2 个描述函数 | **核心接管**：启用统一 `ToolRegistry`、`LocalTransport` 与 `Resolver`，把内置工具、Office 工具、Bot 协同工具、MCP 工具收敛到同一注册与鉴权平面 |
| 8 | `xai-grok-file-lock` | `crates/codegen/xai-grok-file-lock` | **0 引用** | **核心接管**：替换附件索引、记忆文件 `MEMORY.md`、`SOUL.md` 与共享工作区元数据写入的进程内 `Mutex`，提供防网络盘卡死的有界非阻塞跨进程文件锁 |
| 9 | `xai-sqlite-journal` | `crates/codegen/xai-sqlite-journal` | 部分使用 | **全量补齐**：强制 `ea-extensions`（Hooks/Memory/Reviews）与 `ea-scheduler` 全部改用 `JournalMode::for_db_path`，禁止任何裸 `PRAGMA journal_mode = WAL` |
| 10 | `xai-circuit-breaker` | `crates/common/xai-circuit-breaker` | 仅 `ea-mcp` 使用 | **全量补齐**：扩展至 `ea-llm` 多模型端点调用与外部 IM Webhook 投递，实现故障端点自动快速失败与半开探测恢复 |
| 11 | `xai-grok-compaction` | `crates/common/xai-grok-compaction` | 基础摘要已接入 | **深度升级**：配合新增引入的 `xai-chat-state` 与 `xai-compaction-transcript`，支持图片上下文压缩与分段历史落盘归档 |
| 12 | `xai-token-estimation` | `crates/codegen/xai-token-estimation` | 基础估算已接入 | **全量补齐**：统一接管 MCP 输出截断、记忆检索预算、System Prompt 预算与预检门控，清理各处手写字符除法 |
| 13 | `xai-grok-egress-proxy` | `crates/codegen/xai-grok-egress-proxy` | `ea-sandbox` 已接入 | **同步升级**：与完整引入的 `xai-grok-sandbox` 对齐，退役临时拆分的 `vendor/grok-build/xai-sandbox-net`，恢复上游同源结构 |
| 14 | `xai-hooks-plugins-types` | `crates/codegen/xai-hooks-plugins-types` | 仅用 `HookEvent` | **深度升级**：完整启用插件清单、Hook 触发上下文与阻断决策 DTO，支撑插件市场与外部配置迁移 |
| 15 | `ptyctl` | `crates/codegen/ptyctl` | `ea-core` 已接入 | **深度升级**：结合 `xai-tty-utils` 强化进程组生命周期清理，并向桌面端暴露 `styled` 终端快照用于可视化预览 |

---

### 类别 II：新增直接整包 Vendoring 引入的非 TUI Crates（39 个）—— 低耦合高价值，直接替代自研

这 39 个 crate **不依赖 TUI、不强绑 xAI 单用户云配置**（或仅依赖同批引入的纯数据底座），应直接迁入 `vendor/grok-build/` 并接入对应 `ea-*` 模块：

#### A. 进程安全、路径、证书、脱敏、电源与守护进程底座（13 个）
| # | Crate 名称 | 上游路径 | 核心能力 | 在 `EnterpriseAgent` 中替换/赋能的目标 |
| :- | :--- | :--- | :--- | :--- |
| 16 | `xai-tty-utils` | `crates/codegen/xai-tty-utils` | 脱离控制终端 `detach_from_tty`、抑制交互式 pager、`KillOnDrop`、`ProcessScope`、`wait_child_bounded` | 全面接管 `ea-sandbox`、`ea-mcp/src/stdio.rs`、`ea-workspace` Git 调用的子进程派生，杜绝子进程弹密码提示卡死守护进程或残留孤儿进程 |
| 17 | `xai-grok-paths` | `crates/codegen/xai-grok-paths` | 类型安全 `AbsPathBuf` / `RelPathBuf` 与词法路径归一化 | 替换 `ea-workspace`、`ea-core`、`ea-gateway` 手写的路径拼接与防目录穿越校验 |
| 18 | `xai-dirs` | `crates/codegen/xai-dirs` | 跨平台（Windows `USERPROFILE` 优先 + Unix）主目录与应用目录解析 | 替换 `ea-sandbox` / `ea-daemon` 中硬编码的 `$HOME` 回退逻辑（将环境变量前缀配置化为 `EA_HOME`） |
| 19 | `xai-grok-extra-ca` | `crates/codegen/xai-grok-extra-ca` | Rustls 根证书池 + 企业自定义 CA 证书包加载 | **企业内网刚需**：统一构建 `ea-llm`、`ea-mcp`、`ea-gateway` 的 `reqwest::Client`，原生支持企业自签 TLS 证书的内部 Gitea、Exchange/Outlook 网关与私有模型服务 |
| 20 | `xai-grok-image` | `crates/codegen/xai-grok-image` | 真实字节嗅探、PNG CRC/IDAT 校验、JPEG EOI 检测、WebP RIFF 校验及像素解码验证 | 替换 `ea-core/src/attachments.rs` 与 `ea-llm` 中仅凭后缀判断 MIME 的逻辑，拦截残损图片避免多模态请求 400 崩溃 |
| 21 | `xai-grok-secrets` | `crates/codegen/xai-grok-secrets` | 高性能正则敏感凭证（Token/Key/密码/URL 凭据）脱敏器 | 接入 `ea-policy` 审计落盘、对外通知摘要、日志输出与问题诊断包导出，防止密钥写入审计库或外发 |
| 22 | `xai-grok-markdown-core` | `crates/codegen/xai-grok-markdown-core` | 零 TUI 依赖的无头 `pulldown-cmark` GFM 解析与结构完整性诊断 | 用于后端流式分块校验、外部 IM 渠道长 Markdown 消息安全切分（防切碎表格/代码块）及报告导出校验 |
| 23 | `xai-crash-handler` | `crates/codegen/xai-crash-handler` | Unix `sigaction` (`SIGSEGV/SIGBUS/SIGABRT`) + Windows SEH 崩溃捕获与符号化报告 | 直接装入 `ea-daemon` 入口，保障 Mac mini 7×24 守护进程与 Windows 本地 sidecar 异常崩溃时留存完整堆栈诊断文件 |
| 24 | `xai-system-power` | `crates/codegen/xai-system-power` | 零依赖跨平台（macOS/Windows/Linux）休眠/唤醒监听 `SystemPowerListener` 与防休眠锁 `hold_awake` | ① Team Bot 执行长任务时 `hold_awake` 防止主机休眠断连；② 睡眠唤醒后立即触发 `ea-scheduler` 补调校准与 `ea-mcp` OAuth Token 安全刷新 |
| 25 | `xai-grok-feedback` | `crates/codegen/xai-grok-feedback` | 零内部依赖的反馈分类体系、本地持久化草稿与有界会话诊断归档打包器 | 赋能桌面端“一键导出脱敏会话诊断包”给系统管理员/Bot 管理员排查线上 Bad Case |
| 26 | `xai-grok-diag-server` | `crates/codegen/xai-grok-diag-server` | 本地回环 / 0600 Unix Socket 诊断服务（`/ready`、`/statusz`、`/logs`） | 接入 `ea-daemon`，为 Mac mini `launchd` 服务监控与一键部署脚本提供标准探针接口 |
| 27 | `xai-grok-lifecycle` | `crates/codegen/xai-grok-lifecycle` | 优雅停机事件总线 `LifecycleBroker`（并发有界截止时间执行 `PreStopHandler`） | 接入 `ea-daemon`，在重启/升级/关机信号到达时并发刷盘所有活跃会话记忆、保存排队队列状态与关闭 MCP 子进程 |
| 28 | `xai-grok-workspace-daemon` | `crates/codegen/xai-grok-workspace-daemon` | 自守护进程化、单实例 `pidfile` 锁与附属子进程监督器 | 替换 `ea-daemon` 手工进程管理，防止同一数据目录误启动双守护进程导致 SQLite 锁冲突 |

#### B. 会话状态 Actor、生命周期、压缩归档与大模型采样层（7 个）
| # | Crate 名称 | 上游路径 | 核心能力 | 在 `EnterpriseAgent` 中替换/赋能的目标 |
| :- | :--- | :--- | :--- | :--- |
| 29 | `xai-chat-state` | `crates/codegen/xai-chat-state` | 独立 `ChatStateActor` 会话历史管理、无锁快照读取、思维链剥离与图片上下文压缩 | **核心重构**：替换 `ea-core/src/session.rs` 局部 `Vec<LlmMessage>`，支持回合运行中随时并发拉取对话快照以支撑 `/btw` 旁路秒回 |
| 30 | `xai-compaction-transcript` | `crates/codegen/xai-compaction-transcript` | 将被压缩的历史片段渲染为带 `INDEX.md` 的分段 Markdown 归档文件 | 解决当前 `ea-core` 压缩后早期精确细节永久丢失的问题，压缩段自动落盘供 Agent 按需回查 |
| 31 | `xai-grok-session-events` | `crates/codegen/xai-grok-session-events` | 强类型 `events.jsonl` 追加写入器 `EventWriter` 与回合状态追踪器 `EventTracker` | 替换 `session.rs` 手写 JSONL 文件追加与回合耗时/Token 统计代码 |
| 32 | `xai-agent-lifecycle` | `crates/codegen/xai-agent-lifecycle` | 宿主无关的会话/回合输入/回合结束插件化 Contributor 钩子总线 | 解耦 `session.rs` 主循环中硬编码穿插的记忆 Flush、审计记账、通知推送与 Repo 账本更新 |
| 33 | `xai-grok-sampling-types` | `crates/codegen/xai-grok-sampling-types` | 纯数据采样协议层（统一消息、工具覆盖、错误可重试判定 `is_retryable`、Doom-Loop 类型） | 替换 `ea-llm/src/types.rs` 简陋消息结构（引入时对齐官方 `async-openai` 特性即可） |
| 34 | `xai-grok-sampler` | `crates/codegen/xai-grok-sampler` | Actor 化 HTTP 流式推理引擎、指数退避重试、Doom-Loop 死循环检测与自动恢复、Prompt Cache 观测 | **核心重构**：替换 `ea-llm/src/openai_compat.rs` 手写流循环，外层保留 `think_split.rs` 兼容本地 Qwen/DeepSeek `<think>` 标签 |
| 35 | `xai-grok-auth` | `crates/codegen/xai-grok-auth` | `AuthCredentialProvider` + 带凭据指纹防并发踩踏的 `AuthRetryMiddleware`（401 自动刷新重试） | 统一管理模型网关动态 Token 与企业连接器 HTTP 401 无感刷新重试 |

#### C. 极速 CoW Worktree、Hunk 归因、文件监听、模糊搜索与代码图谱层（6 个）
| # | Crate 名称 | 上游路径 | 核心能力 | 在 `EnterpriseAgent` 中替换/赋能的目标 |
| :- | :--- | :--- | :--- | :--- |
| 36 | `xai-fast-worktree` | `crates/codegen/xai-fast-worktree` | 基于 APFS/Btrfs/Overlay CoW 克隆的毫秒级 Git Worktree 池与存活进程扫描自动 GC | **核心重构**：彻底替换 `ea-workspace/src/checkpoint.rs` 中慢速手工递归拷贝与裸 `git worktree` 管理 |
| 37 | `xai-gix-status` | `crates/codegen/xai-gix-status` | 受 `RLIMIT_NPROC` 保护的 `gix` 并行状态扫描线程预算器 | 支撑 `xai-fast-worktree` 与 `xai-hunk-tracker`，防止多会话并发扫描 Git 状态时耗尽系统线程崩溃 |
| 38 | `xai-hunk-tracker` | `crates/codegen/xai-hunk-tracker` | `HunkTrackerActor` 行级 Diff Hunk 追踪，精确区分 Agent 改动与外部人工改动 | 升级 `ea-core/src/repo_ledger.rs`，赋能 Team Bot 共通工作区多任务变更归因与前端 Diff 审查面板 |
| 39 | `xai-fsnotify` | `crates/codegen/xai-fsnotify` | 感知 `.gitignore` 与 `.git` 元数据的防抖合并单一因果 `FsEvent` 广播流 | 接入 `ea-gateway` 与 `ea-core`，实现 `SOUL.md` / `MEMORY.md` / `SKILL.md` 及工作区外部文件变更的实时毫秒级推送，淘汰轮询哈希对比 |
| 40 | `xai-fuzzy-file-search` | `crates/codegen/xai-fuzzy-file-search` | 基于 `ignore` + `nucleo` 的后台非阻塞极速目录树模糊文件检索器 | 暴露为网关检索接口与内置找文件工具，支撑桌面端输入框 `@文件` 瞬时模糊补全 |
| 41 | `xai-codebase-graph` | `crates/codegen/xai-codebase-graph` | 基于 Tree-sitter Scope Graph（Rust/TS/JS/Python/Go）的高性能定义跳转、引用查找与符号图谱 | **研发 Bot 质变升级**：注册为内置代码导航工具，终结 Agent 仅靠正则 `grep` 盲搜大型代码库的历史 |

#### D. 动态工作流、纯 Rust Mermaid 渲染栈、Hub SDK 与可观测/测试基建（13 个）
| # | Crate 名称 | 上游路径 | 核心能力 | 在 `EnterpriseAgent` 中替换/赋能的目标 |
| :- | :--- | :--- | :--- | :--- |
| 42 | `xai-workflow` | `crates/codegen/xai-workflow` | 零内部耦合的 `Rhai` 脚本化多 Agent 动态工作流引擎（并发/流水线/预算控制/断点日志） | 直接赋能 `ea-core` 与 `ea-scheduler`，无需宿主机装 Python 即可安全编排跨 Team Bot 多阶段批处理工作流 |
| 43 | `xai-grok-mermaid` | `crates/codegen/xai-grok-mermaid` | 零 Node / 零浏览器的纯 Rust Mermaid 转高清 PNG 光栅化引擎 | ① 嵌入 `ea-core/src/office/ppt.rs` 让生成的汇报 PPT 直接插入高清架构/流程图；② 赋能外部通知/邮件附图与离线报告导出 |
| 44 | `mermaid-to-svg` | `third_party/mermaid-to-svg` | 纯 Rust Mermaid 语法转 SVG 矢量图核心（支持流程图、时序图、类图、状态图、ER 图、甘特图等） | 作为 `xai-grok-mermaid` 底层及前端/报告 SVG 矢量直出引擎 |
| 45 | `dagre_rust` | `third_party/dagre_rust` | Dagre 有向层次图自动布局算法纯 Rust 移植 | 支撑 `mermaid-to-svg` |
| 46 | `graphlib_rust` | `third_party/graphlib_rust` | 有向多图数据结构与图遍历算法支撑库 | 支撑 `dagre_rust` 与 `mermaid-to-svg` |
| 47 | `ordered_hashmap` | `third_party/ordered_hashmap` | 保持插入顺序的确定性哈希表 | 支撑 `dagre_rust` 布局输出稳定性 |
| 48 | `xai-computer-hub-mcp-adapter` | `crates/common/xai-computer-hub-mcp-adapter` | 将任意 MCP Server 工具自动桥接注册为 `xai-computer-hub-core` 原生工具 | 消除 `ea-core` 内置工具与 `ea-mcp` 外部工具之间的双轨胶水代码，统一享受 `ToolSearchIndex` 与流式通知 |
| 49 | `xai-computer-hub-sdk` | `crates/common/xai-computer-hub-sdk` | Computer Hub 连接池、断线透明重连、请求多路复用、取消传播与工具执行 Harness | 近期支撑 `xai-computer-hub-mcp-adapter` 与统一 Tool Server；中期直接打通“Mac mini 中心守护进程 $\leftrightarrow$ 员工本机工作区”远程安全执行通道 |
| 50 | `xai-grok-workspace-types` | `crates/codegen/xai-grok-workspace-types` | 零 I/O 纯数据工作区请求/流分块/变更事件协议类型 | 统一工作区文件、Git 与终端流事件前后端协议定义 |
| 51 | `xai-grok-workspace-client` | `crates/codegen/xai-grok-workspace-client` | 基于 `xai-computer-hub-sdk` 的强类型远程 `workspace.*` RPC 客户端 | 配合 `xai-computer-hub-sdk` 支撑远程节点工作区代理模式 |
| 52 | `xai-tracing-macros` | `crates/codegen/xai-tracing-macros` | 零依赖耗时自动埋点宏 `timed!` 与带时间戳诊断宏 | 替换关键路径（工具执行、压缩、Worktree 克隆、Office 渲染）手工 `Instant::now()` 计时日志 |
| 53 | `xai-tracing` | `crates/common/xai-tracing` | `fastrace` + OpenTelemetry 跨 Tokio 任务与 HTTP 客户端的 Span 自动传播 | 为网关请求 $\rightarrow$ 会话回合 $\rightarrow$ LLM/MCP/子 Agent 全链路提供统一 TraceID 串联 |
| 54 | `xai-test-utils` | `crates/common/xai-test-utils` | 零内部依赖的隔离 Git 测试沙盒与 `tracing` 日志断言捕获工具 | 作为 workspace `dev-dependencies` 标准化所有涉及 Git 与异步日志的单元测试 |

---

### 类别 III：剥离单机 `~/.grok` 耦合后内核吸收的非 TUI Crates（20 个）—— 取其精华，嫁接企业多租户 RBAC

这类 crate 内部包含了极其宝贵的核心算法与工程积累，但在上游代码中直接 `use xai_grok_config`（假设全局只有一个单机 `~/.grok` 用户）或引用了 `xai-grok-telemetry`（上报 Mixpanel）。**重构原则是：严禁把单用户全局单例带入多租户守护进程，而是通过解耦配置入参（注入 `&Path` / 多租户 Scope Trait）将核心模块完整吸收进对应 crate：**

| # | Crate 名称 | 上游路径 | 耦合点说明 | 吸收内核与重构落点 |
| :- | :--- | :--- | :--- | :--- |
| 55 | `xai-grok-permission-rules` | `crates/codegen/xai-grok-permission-rules` | 依赖 `xai-grok-config` 读取单机规则路径 | **深度吸收进 `ea-policy`**：完整迁入 39 个规则评估模块（Tree-sitter `bash_command_splitting`、`env_risk`、`exec_risk`、`git_content_filters`、`domain`、`managed_policy`），路径与策略源改为按企业全局策略 + Team Bot 级策略 + 会话授权注入，保留 `AuditStore` |
| 56 | `xai-grok-sandbox` | `crates/codegen/xai-grok-sandbox` | 依赖 `xai-grok-config` 读配置目录 | **深度吸收进 `ea-sandbox`**：完整吸收其 51 个模块中的 macOS Seatbelt / Linux Landlock 生成器、`.git/hooks` 写保护 `hook_write_deny`、`read_deny_verify` 启动自检与 `network_policy`，与现有 Windows 沙盒及 `GitRelay` 融合，同时退役 `xai-sandbox-net` |
| 57 | `xai-grok-session-search` | `crates/codegen/xai-grok-session-search` | 轻度引用 `xai-grok-config` 与 `xai-grok-telemetry` | **去遥测后引入 `vendor/` 并接入 `ea-gateway`**：将埋点替换为 `tracing`，启用其 SQLite FTS5 + BM25 租约索引引擎，在查询层叠加企业多员工 `user_id` 与群组成员可见性过滤 |
| 58 | `xai-grok-mcp` | `crates/codegen/xai-grok-mcp` | 耦合 `xai-grok-config` 与 `xai-grok-telemetry` | **补齐 `ea-mcp` 缺失模块**：`ea-mcp` 已参考其 `rmcp` 隔离架构，下一步吸收其 **MCP Elicitation（服务端交互补参）**、**Liveness 健康探活重连** 与标准 **OAuth PKCE 动态注册流**，保留企业内置 Outlook/Gitea 连接器 |
| 59 | `xai-grok-memory` | `crates/codegen/xai-grok-memory` | 双管线耦合单用户 `~/.grok/memory` 与云端 API | **吸收进 `ea-extensions/src/memory.rs`**：引入其 `sqlite-vec` 向量分块检索（`chunker` + `embedding`）与防崩溃的批量整理状态机（`batch_dream_*` + `dream_lock`），底层存储继续严格执行 `EnterpriseAgent` 的个人/群聊 Boro/Team Bot 管理员只写三层权限隔离 |
| 60 | `xai-grok-hooks` | `crates/codegen/xai-grok-hooks` | 依赖 `xai-grok-config` | **吸收进 `ea-extensions/src/hooks.rs`**：引入其文件级 Hook 自动发现、`env_expand`、通配符 `matcher` 与沙盒化命令/HTTP 执行器，与管理台 SQLite Hook 表双源合并 |
| 61 | `xai-grok-tools` | `crates/codegen/xai-grok-tools` | 23 个内部依赖的重型集合包 | **按 `xai-tool-runtime::Tool` 模块化拆解吸收至新 `ea-tools` crate**：重点迁入 **`pdf_oxide` 原生 PDF 解析与渲染工具**（与 Excel/PPT 构成企业文档三剑客）、**`async-lsp` 代码语义工具**、**`htmd`+`scraper` 网页提取工具**、**`encoding_rs` 多编码（GBK/Shift-JIS）文本读取**、**`mcp_truncate`** 及 **`task` 子 Agent 消息协调器** |
| 62 | `xai-grok-agent` | `crates/codegen/xai-grok-agent` | 依赖单机 config 与 telemetry | **吸收进 `ea-core`**：采用其 `AgentBuilder`、`minijinja` 系统提示词模板组装与插件目录发现规范，统一装配 `SOUL.md`、工具集、System Reminder 与压缩策略 |
| 63 | `xai-grok-subagent-resolution` | `crates/codegen/xai-grok-subagent-resolution` | 依赖 `xai-grok-agent` / `xai-grok-tools` | **吸收进 `ea-core` 子 Agent 调度层**：复用其纯逻辑的角色/人设合并、模型与工具权限降级覆盖（`overrides`）及子会话恢复解析（`resume`） |
| 64 | `xai-grok-bundle` | `crates/codegen/xai-grok-bundle` | 依赖 `xai-grok-config` | **吸收进 `ea-gateway/src/templates.rs`**：采用其 `BundleManifest` SHA-256 校验和机制管理内置 Team Bot 模板与预置 Skills——版本升级时仅自动更新管理员未手工改过的默认模板，保护用户自定义修改 |
| 65 | `xai-grok-external-agent-migration` | `crates/codegen/xai-grok-external-agent-migration` | 写入目标为单机 `xai-grok-config` | **吸收进 `ea-extensions` + 网关导入 API**：复用其 `source_cla` 扫描器，支持一键将本地 Claude Code / Cursor 的 MCP、Skills、Rules、Hooks 迁移导入到个人 Boro 或经管理员导入到 Team Bot |
| 66 | `xai-grok-plugin-marketplace` | `crates/codegen/xai-grok-plugin-marketplace` | 依赖单机 `xai-grok-config` | **吸收进 `ea-extensions`**：复用其基于本地目录索引与企业内网 Git 仓库的插件包发现、版本解析与安装器（`catalog` / `git` / `installer`），构建企业私有技能与插件市场 |
| 67 | `xai-grok-foreign-sessions` | `crates/codegen/xai-grok-foreign-sessions` | 仅依赖 `xai-dirs` + `xai-sqlite-journal`（极干净） | **可选吸收进桌面端本机导入能力**：只读扫描本机已有的 Claude Code / Codex 历史会话元数据，支持员工一键将历史研发上下文迁入个人 Boro |
| 68 | `xai-grok-otel` | `crates/codegen/xai-grok-otel` | 引用 `xai-grok-env` 默认端点 | **解耦端点后引入**：结合 `xai-grok-secrets` 脱敏与 W3C `traceparent` 传播，支持企业管理员在后台配置自建 OpenTelemetry Collector 地址导出全链路指标与 Trace |
| 69 | `xai-grok-shell-terminal` | `crates/codegen/xai-grok-shell-terminal` | 含 ACP 终端适配分支 | **吸收本地执行器部分进 `ea-sandbox`**：复用其 `AsyncTerminalRunner`、`BackgroundTask`、`OutputRecorder` 与 `ExitWatcher`，统一前台命令、后台守护任务与 PTY 会话抽象 |
| 70 | `xai-grok-shell` | `crates/codegen/xai-grok-shell` | 60 依赖的单用户 CLI ACP 顶层宿主 | **不整包引入，精准移植三大核心会话编排机制到 `ea-core`**：① `recap.rs` + `side_call.rs` 的 **`/btw` 旁路只读秒回机制**（`SIDE_QUESTION_INSTRUCTION` + `pop_trailing_tool_run` + Prompt Cache 复用）；② `interjection.rs` + `parent_interject.rs` + `message_delivery.rs` 的**两级插话与完成竞态回退**；③ `turn_summary.rs` 的**回合实时进度摘要生成** |
| 71 | `xai-grok-shell-base` | `crates/codegen/xai-grok-shell-base` | 含 `grok_home` 单机辅助 | **吸收通用底座工具**：提取其 `dual_clock`（单调时钟+墙钟防系统校时跳变）、`secure_file`（`0600` 原子凭证文件写入）与有序 `event_id` 生成器 |
| 72 | `xai-grok-http` | `crates/codegen/xai-grok-http` | 引用 `xai-grok-telemetry` | **吸收进程级 `OnceLock` 客户端池模式**：基于 `xai-grok-extra-ca` 建立全局复用的 HTTP 连接池，消除每次新建 `reqwest::Client` 重复加载系统 TLS 根证书（约 95ms/次）的开销 |
| 73 | `xai-grok-voice` | `crates/codegen/xai-grok-voice` | 默认指向 xAI STT 端点 | **作为可选扩展模块保留**：依赖极轻（仅 `xai-dirs` / `xai-grok-extra-ca` / `xai-tty-utils`），将端点改为可配置的企业内网 Whisper/兼容流式 STT 服务后，即可为桌面端提供原生语音听写输入 |
| 74 | `xai-grok-test-support` | `crates/codegen/xai-grok-test-support` | 含部分 ACP 客户端桩 | **提取 Mock 推理服务进测试基建**：复用其中的真实 HTTP SSE Mock Inference Server 与流式故障注入生成器，增强 `ea-llm` 重试/熔断/Doom-Loop 集成测试 |

---

### 类别 IV：纯 TUI / 终端交互专属 Crates（12 个）—— 按架构边界显式排除

`EnterpriseAgent` 采用 **Electron + React 跨平台桌面客户端** 呈现多用户气泡、群聊协同、Office 在线预览与管理控制台，因此以下 12 个纯终端渲染 crate 明确排除，绝不引入后端依赖树：

| # | Crate 名称 | 上游路径 | 排除原因（及桌面端对应方案） |
| :- | :--- | :--- | :--- |
| 75 | `xai-grok-pager` | `crates/codegen/xai-grok-pager` | Ratatui 全屏终端 UI 主体（对应 `apps/desktop` React 渲染层） |
| 76 | `xai-grok-pager-bin` | `crates/codegen/xai-grok-pager-bin` | Grok CLI TUI 启动二进制入口 |
| 77 | `xai-grok-pager-render` | `crates/codegen/xai-grok-pager-render` | Ratatui 终端色彩、光标选择与终端字符绘制层 |
| 78 | `xai-grok-pager-minimal` | `crates/codegen/xai-grok-pager-minimal` | `grok --minimal` 终端原生 scrollback 渲染模式 |
| 79 | `xai-grok-pager-pty-harness` | `crates/codegen/xai-grok-pager-pty-harness` | TUI 界面终端屏幕像素/字符回归测试框架（桌面端使用 Vitest + Electron Smoke 测试） |
| 80 | `xai-grok-pager-diff` | `crates/codegen/xai-grok-pager-diff` | 面向 TUI 行渲染与 ACP `ToolCall` 的 Diff 视图组装（后端文件级 Hunk 追踪已采用纯无头的 `xai-hunk-tracker`） |
| 81 | `xai-grok-markdown` | `crates/codegen/xai-grok-markdown` | 基于 `ratatui` + `crossterm` 的终端流式 Markdown/LaTeX 渲染器（后端分析已采用无头 `xai-grok-markdown-core`，前端已由 `react-markdown` + `remark-gfm` 渲染） |
| 82 | `xai-ratatui-inline` | `crates/codegen/xai-ratatui-inline` | Ratatui 内联终端视口控制库 |
| 83 | `xai-ratatui-textarea` | `crates/codegen/xai-ratatui-textarea` | Ratatui 终端多行输入编辑器组件 |
| 84 | `xai-grok-gboom` | `crates/codegen/xai-grok-gboom` | Kitty 终端图形协议 `/gboom` 射击小游戏彩蛋 |
| 85 | `xai-grok-active-sessions` | `crates/codegen/xai-grok-active-sessions` | 本地打开的 TUI 窗口 PID 文件注册表（多用户会话生命周期由 `ea-gateway` SQLite + WebSocket 在线态统一管理） |
| 86 | `xai-grok-status-line` | `crates/codegen/xai-grok-status-line` | TUI 底部状态栏 `[ui.status_line]` 文本段契约 |

*(注：`crates/codegen/xai-grok-markdown/fuzz` 为终端 Markdown 渲染器的独立 cargo-fuzz 目录，随 `xai-grok-markdown` 一并排除。)*

---

### 类别 V：xAI 第一方 SaaS 云专有 / 单机 CLI 胶水 Crates（21 个）—— 明确不引入

以下 21 个 crate 服务于 xAI 官方公有云计费登录、Mixpanel 商业遥测、单机 CLI 自动更新或 TUI 父子进程 stdio 管道，与 `EnterpriseAgent` **企业私有化多租户局域网/内网架构**冲突，明确不引入：

| # | Crate 名称 | 上游路径 | 不引入的明确技术原因 |
| :- | :--- | :--- | :--- |
| 87 | `xai-proto-build` | `crates/build/xai-proto-build` | 编译期查找 `protoc` 编译内部 gRPC `.proto`；`EnterpriseAgent` 走纯 Rust HTTP/WS JSON-RPC，不引入 `protoc` 外部构建依赖 |
| 88 | `ptyctl-cli` | `crates/codegen/ptyctl-cli` | `ptyctl` 的独立命令行调试壳（我们已直接在 Rust 进程内库级集成 `ptyctl`） |
| 89 | `xai-acp-lib` | `crates/codegen/xai-acp-lib` | TUI 父进程与本地 CLI 子进程之间的 `stdin/stdout` ACP 管道传输层（我们采用支持多员工跨设备并发订阅的 Axum HTTP + WebSocket 网关） |
| 90 | `xai-file-utils` | `crates/codegen/xai-file-utils` | xAI 内部训练/遥测数据上传至 GCS/S3 的后台队列（企业私有部署严禁会话数据外传公有云桶） |
| 91 | `xai-grok-announcements` | `crates/codegen/xai-grok-announcements` | Grok 官方 CLI 启动横幅公告拉取器 |
| 92 | `xai-grok-cloud-config` | `crates/codegen/xai-grok-cloud-config` | 从 xAI 云端拉取签名托管配置与营销活动开关（企业策略由内部系统管理员控制台统一存储与下发） |
| 93 | `xai-grok-config` | `crates/codegen/xai-grok-config` | 强绑单机 `~/.grok/config.toml` 的全局配置加载器（多员工并发守护进程必须按租户/Bot 从数据库隔离读取，不能用单机全局 TOML） |
| 94 | `xai-grok-config-types` | `crates/codegen/xai-grok-config-types` | `xai-grok-config` 的 CLI 标志位附属值类型 |
| 95 | `xai-grok-dashboard-store` | `crates/codegen/xai-grok-dashboard-store` | TUI 多窗格分屏排列顺序的本地 SQLite 表 |
| 96 | `xai-grok-env` | `crates/codegen/xai-grok-env` | 硬编码 `api.x.ai` 预置环境与第一方凭证路径表 |
| 97 | `xai-grok-login` | `crates/codegen/xai-grok-login` | xAI 官方账号 Device-Code / OAuth 登录子系统（`EnterpriseAgent` 使用企业内部账号体系、批量员工导入与密码/角色认证） |
| 98 | `xai-grok-models` | `crates/codegen/xai-grok-models` | 硬编码 Grok 官方模型 ID 的 `default_models.json`（企业内网动态接入 DeepSeek / 本地 Qwen / 任意 OpenAI 兼容模型） |
| 99 | `xai-grok-shared` | `crates/codegen/xai-grok-shared` | TUI 剪贴板与 CLI `stderr` 杂项辅助包 |
| 100 | `xai-grok-shell-session-support` | `crates/codegen/xai-grok-shell-session-support` | xAI 云端托管 MCP 网关目录缓存 |
| 101 | `xai-grok-telemetry` | `crates/codegen/xai-grok-telemetry` | 向 Mixpanel 与官方 Sentry 上报产品行为事件（企业可观测性统一走内网可控的 `xai-grok-otel` + `xai-tracing`） |
| 102 | `xai-grok-tools-api` | `crates/codegen/xai-grok-tools-api` | 内部 gRPC Protobuf 生成代码（当前 `vendor/grok-build/xai-tool-runtime` 已干净剥离该依赖） |
| 103 | `xai-grok-update` | `crates/codegen/xai-grok-update` | Grok CLI 二进制自升级与 `winget` 更新检查器（企业端通过安装包与服务端部署脚本管控版本） |
| 104 | `xai-grok-version` | `crates/codegen/xai-grok-version` | Grok CLI 锁步版本号常量（直接使用自身 `env!("CARGO_PKG_VERSION")`） |
| 105 | `xai-grok-workspace` | `crates/codegen/xai-grok-workspace` | 聚合 37 个依赖的云端 VM Guest Workspace 宿主包（其核心组件 `xai-fast-worktree`、`xai-fsnotify`、`xai-codebase-graph`、`xai-fuzzy-file-search`、`xai-hunk-tracker`、`xai-grok-workspace-types` 均已在类别 II 中按模块化粒度直接引入） |
| 106 | `xai-mixpanel` | `crates/codegen/xai-mixpanel` | Mixpanel HTTP 埋点上报客户端 |
| 107 | `prod-mc-cli-chat-proxy-types` | `prod/mc/cli-chat-proxy-types` | xAI 云端沙盒控制面 API DTO（仅在吸收 `xai-grok-bundle` 时按需提取 `SubagentBundle` 结构体定义即可） |

---

## 三、八大核心子系统“去自研轮子”重构方向

本章节明确指明每个子系统**砍掉哪些手写代码、换上哪些 `grok-build` 组件、以及如何与企业多用户特性衔接**。

```mermaid
flowchart LR
    subgraph Desktop["Electron + React 桌面端"]
        UI["多员工会话 / 群聊 / 忙碌态胶囊 (Auto·Btw·Steer·Queue) / Office 预览"]
    end

    subgraph Gateway["ea-gateway (多租户 RBAC · 群聊主责 · Team Bot 协调层)"]
        MD["xai-message-delivery-core\n(OperationSet 权限门控 + TurnBinding)"]
        PQ["xai-prompt-queue\n(CombineGate 排队追问合并)"]
        SS["xai-grok-session-search\n(SQLite FTS5 + 多租户可见性过滤)"]
        FSN["xai-fsnotify + xai-fuzzy-file-search"]
    end

    subgraph Runtime["ea-core + ea-tools + ea-llm (Grok 原生内核驱动)"]
        CS["xai-chat-state + /btw Side-Call\n(无锁快照秒回 · 零工具 · 零排队)"]
        IJ["xai-interjection-core\n(安全点带图引导 + 竞态队首回退)"]
        HUB["xai-computer-hub-core + xai-tool-runtime\n+ xai-computer-hub-mcp-adapter"]
        SMP["xai-grok-sampler + xai-circuit-breaker\n(流式重试 · Doom-Loop 恢复 · Extra CA)"]
        WF["xai-workflow (Rhai 编排)\n+ xai-grok-mermaid (纯 Rust 图表)"]
    end

    subgraph Infra["ea-workspace + ea-policy + ea-sandbox + ea-daemon"]
        WT["xai-fast-worktree + xai-hunk-tracker\n+ xai-codebase-graph (Tree-sitter)"]
        POL["xai-grok-permission-rules + xai-grok-sandbox\n+ xai-tty-utils + xai-grok-secrets"]
        DMN["xai-crash-handler + xai-system-power\n+ xai-grok-lifecycle + xai-grok-diag-server"]
    end

    UI <--> Gateway
    Gateway <--> Runtime
    Runtime <--> Infra
```

### 方向 1：Team Bot 忙碌态交互与多用户消息投递重构（彻底解决群聊排队装死问题）
- **退役/重塑的自研代码**：重构 `crates/ea-gateway/src/team_bot_queue.rs`（不再把所有输入无脑塞入单一 FIFO 队列）与 `crates/ea-core/src/session.rs` 的简陋插话分支。
- **全面接管的 `grok-build` 组件**：
  1. **`xai-chat-state` + `xai-grok-shell` `/btw` Side-Call 模式**：
     - 将会话历史迁入 `ChatStateActor`，使正在执行长任务的 Team Bot 随时可无锁导出对话快照并调用 `pop_trailing_tool_run` 剥离末尾未闭合工具调用。
     - 当群聊 `@oss` 或其他员工私聊发来**进度询问、状态核对或只读知识问答**（如*“你现在正在处理什么任务？”*）时，**完全绕过排队队列**，走零工具调用的 `/btw` Side-Call 通道（注入 `SIDE_QUESTION_INSTRUCTION` + 当前运行任务实时快照 + 排队列表 + 最近 5 条刚完成任务环形缓存 `recent_completed`），复用主会话 Prompt Cache 前缀，在 **1~2 秒内立刻作答**，既不打断长任务也不触碰共享工作区。
  2. **`xai-message-delivery-core` + `xai-interjection-core`**：
     - 按企业身份动态签发 `OperationSet`：**当前运行任务发起人 / 该 Team Bot 管理员 / 系统管理员** 拥有 `OperationSet::QUEUE_STEER_AND_INTERJECT`（管理员额外允许 `InterruptAndSend`）；**其他普通员工**仅拥有 `OperationSet::QUEUE`。
     - 合法 `Steer` / `Interject`（使用 `PendingInterjection<AttachmentRef>` 支持附带截图）经 `MessageDeliveryLifecycle` 绑定到当前 `TurnBinding`：在下一个工具安全点由 `drain_formatted`（自动附带 `UNFINISHED_TASKS_REMINDER`，确保先回应用户再继续完成原长任务）注入；若恰好遇到主任务刚结束的竞态，`MessageDeliveryLifecycle::transition` 自动提取 `fallbacks` 插入队首立即执行，实现**零丢包**。
  3. **`xai-prompt-queue` (`CombineGate`)**：
     - 处于 `queued` 等待态的任务，若同一员工在同一会话内连续追发纯文本补充说明，按 `(session_id, caller_id)` 作用域调用 `combine_prefix_len` + `join_texts` 自动合并为单次完整任务（同时保留跨员工同任务判重拦截）。
  4. **群聊重任务非阻塞受理回执 + 完成后主动回推**：
     - 群聊 `@team_bot` 若确属需要读写共享工作区的新重任务且 Bot 正忙，Bot 在当前群聊回合立即输出简短入队回执（含队号）并结束群回合，绝不阻塞群内其他成员对话；待后台队列执行完毕后，主动往原群聊投递完成结果消息。
  5. **桌面端输入栏确定性胶囊**：
     - Team Bot 忙碌时，输入框上方提供 **`自动 (Auto)` / `仅询问 (/btw)` / `引导当前任务 (Steer)` / `排队新任务 (Queue)`** 模式胶囊（依当前登录人 `OperationSet` 控制 `Steer` 可用态，严格遵循三语国际化与无 emoji 规范）。

### 方向 2：统一工具运行时与新 `ea-tools` 模块化拆分（终结 2,621 行 `tools.rs` 巨石）
- **退役/拆解的自研代码**：废除 `crates/ea-core/src/tools.rs` 巨型 `match` 分发器及 `ea-llm` 自建 `ToolDefinition`。
- **全面接管的 `grok-build` 组件**：
  - `xai-tool-types` + `xai-tool-protocol` + `xai-tool-runtime` + `xai-computer-hub-core` + `xai-computer-hub-mcp-adapter`。
- **重构落点**：
  1. 新建或拆分独立工具模块（如 `crates/ea-tools`），将每一个工具（文件读写、补丁、Shell、PTY、Office `office_inspect`/`office_edit`/`office_python`、定时任务、记忆、通知、跨 Bot 协同）各自实现 `xai_tool_runtime::Tool` trait。
  2. 参数反序列化统一经过 `xai_tool_types::serde_lenient`（自动修复大模型把数字传成字符串、单元素传成数组等常见格式抖动）。
  3. 通过 `xai-computer-hub-mcp-adapter` 将 `ea-mcp` 连接的所有外部 MCP 工具直接注册进同一个 `xai_computer_hub_core::ToolRegistry`，并统一由 `xai_tool_runtime::ToolSearchIndex` 提供高相关度工具按需检索（替代当前手工拼接的 `search_tool` / `use_tool` 逻辑）。
  4. 从 `xai-grok-tools` 吸收 **`pdf_oxide`（原生 PDF 深度解析与页面渲染）**、**`encoding_rs`（GBK/Shift-JIS 企业报表文件免乱码读取）**、**`htmd`（干净网页 Markdown 提取）** 与 **`async-lsp`（LSP 语义诊断）**，配合 `xai-codebase-graph`（Tree-sitter 定义/引用导航）与纯 Rust `xai-grok-mermaid`（架构图转 SVG/PNG，并无缝接入 PPT 引擎插图），全面拉满企业研发与办公工具链上限。

### 方向 3：LLM 采样推理层升级（弹性重试、熔断、Doom-Loop 自愈与企业内网证书）
- **退役/瘦身的自研代码**：退役 `crates/ea-llm/src/openai_compat.rs` 的裸 `reqwest` SSE 循环与 `crates/ea-llm/src/types.rs` 重复定义。
- **全面接管的 `grok-build` 组件**：
  - `xai-grok-sampling-types` + `xai-grok-sampler` + `xai-grok-auth` + `xai-circuit-breaker` + `xai-grok-extra-ca` + `xai-grok-image`。
- **重构落点**：
  1. `ea-llm` 底层改由 `xai-grok-sampler` Actor 驱动 HTTP 流式采样，直接获得瞬时 5xx/网络抖动指数退避重试、`429 Retry-After` 限流遵守、**Doom-Loop 死循环实时检测与降温提示恢复**，以及 Prompt Cache 命中率统计。
  2. 每个模型端点挂载 `xai-circuit-breaker` 滑动窗口熔断器；HTTP 客户端统一由 `xai-grok-extra-ca` + `OnceLock` 连接池构建，支持企业自签 CA 根证书。
  3. 保留 `ea-llm/src/think_split.rs` 作为流式输出装饰器，继续兼容内网 Mac Studio Qwen / DeepSeek 模型的 `<think>...</think>` 推理块拆分；多模态图片入参前统一经 `xai-grok-image` 做字节级结构完整性校验。

### 方向 4：工作区隔离、CoW Worktree、行级 Hunk 归因与实时文件同步
- **退役/瘦身的自研代码**：替换 `crates/ea-workspace/src/checkpoint.rs` 中的手工 `WorktreeGuard` / `clone_workspace_fast` 与 `crates/ea-core/src/repo_ledger.rs` 粗粒度文件登记表。
- **全面接管的 `grok-build` 组件**：
  - `xai-fast-worktree` + `xai-gix-status` + `xai-hunk-tracker` + `xai-fsnotify` + `xai-fuzzy-file-search` + `xai-grok-paths` + `xai-grok-file-lock`。
- **重构落点**：
  1. 保留无侵入式的 `ShadowGitCheckpointManager` 用于单工作区秒级回滚点，但将所有多用户隔离会话、并发分支任务与评测沙盒全部切换至 `xai-fast-worktree`（利用 APFS `clonefile` CoW 秒级建树 + 孤儿进程自动 GC）。
  2. Team Bot 共通工作区挂载 `HunkTrackerActor`（`xai-hunk-tracker`），精确追踪每个文件 Hunk 是由哪个任务回合写入还是被外部修改。
  3. 数据目录（`SOUL.md` / `MEMORY.md` / `SKILL.md`）与活跃工作区统一接入 `xai-fsnotify`，文件落盘即刻经网关状态总线广播至所有在线客户端与运行中会话，并发文件写入一律加 `xai-grok-file-lock` 保护。

### 方向 5：企业安全策略引擎与跨平台 OS 沙盒加固
- **退役/瘦身的自研代码**：替换 `crates/ea-policy/src/lib.rs` 中简化的命令字符串匹配逻辑，升级 `crates/ea-sandbox/src/seatbelt.rs` 手写模板。
- **全面接管的 `grok-build` 组件**：
  - `xai-grok-permission-rules` + `xai-grok-sandbox` + `xai-grok-egress-proxy` + `xai-tty-utils` + `xai-grok-secrets`。
- **重构落点**：
  1. `ea-policy` 内核直接嵌入去除了单机 config 耦合的 `xai-grok-permission-rules`（获得完整的复合 Bash AST 拆分、环境变量提权检测、Git 恶意 filter 拦截、域名白名单规则与企业托管策略层），决策结果经 `xai-grok-secrets` 脱敏后写入现有的企业多用户 `AuditStore`。
  2. `ea-sandbox` 在 macOS/Linux 侧直接采用 `xai-grok-sandbox`（含 `.git/hooks` 篡改防御、读写拒绝自检与同源 `xai-grok-egress-proxy`，删除冗余的 `vendor/grok-build/xai-sandbox-net`），Windows 侧保留现有 `windows.rs` 进程隔离并统一套上 `xai-tty-utils`（脱离 TTY、禁交互 pager、`KillOnDrop` 进程组强杀）。

### 方向 6：跨会话记忆、压缩归档、会话全文检索与插件迁移生态
- **退役/瘦身的自研代码**：消除 `ea-extensions` 与 `ea-scheduler` 中所有裸 `Connection::open`；升级手写关键词记忆搜索与手工模板拷贝。
- **全面接管的 `grok-build` 组件**：
  - `xai-sqlite-journal` + `xai-grok-memory`（向量与 Dream 内核） + `xai-compaction-transcript` + `xai-grok-session-search` + `xai-grok-bundle` + `xai-grok-external-agent-migration` + `xai-grok-plugin-marketplace`。
- **重构落点**：
  1. 全仓 SQLite 打开入口 100% 收敛到 `xai-sqlite-journal`。
  2. `ea-extensions/src/memory.rs` 保留现有的**多租户权限铁律**（个人记忆自由读写、群聊 Boro 随群演进、Team Bot 记忆仅系统管理员/Bot 管理员对话可直写，普通成员走 `TeamReviewStore`），底层搜索引擎吸收 `xai-grok-memory` 的 `sqlite-vec` 语义分块检索与带锁 `batch_dream` 整理器。
  3. 每次触发 `xai-grok-compaction` 自动压缩时，同步调用 `xai-compaction-transcript` 将被折叠的原始对话写为会话目录下的分段 Markdown 归档，防止长任务细节遗失。
  4. `ea-gateway` 接入 `xai-grok-session-search`（SQLite FTS5 + BM25），为桌面端提供带多租户权限过滤的全局历史对话毫秒级全文搜索。
  5. 引入 `xai-grok-bundle` 校验和机制管理内置角色/技能模板升级，吸收 `xai-grok-external-agent-migration` 与 `xai-grok-plugin-marketplace` 支持一键导入 Claude/Cursor 生态配置及企业内网 Git 插件源。

### 方向 7：无 Python 依赖的多 Agent 动态工作流编排（`xai-workflow`）
- **新增能力落点**：在 `ea-core` 与 `ea-scheduler` 中直接集成零耦合的 `xai-workflow`（基于纯 Rust `Rhai` 脚本沙盒）。
- **业务价值**：针对复杂的企业多步例程（如“并发扫描 10 个微服务仓库 $\rightarrow$ 汇总风险表格 $\rightarrow$ 交给 PPT Bot 生成周报幻灯片 $\rightarrow$ 发邮件通知”），无需依赖宿主机 Python 环境即可通过带预算上限（`BudgetState`）和断点恢复日志（`journal`）的确定性工作流脚本安全执行。

### 方向 8：Mac mini 7×24 守护进程生产级可靠性与远程节点扩展
- **重构落点（`ea-daemon` + `ea-scheduler`）**：
  1. 启动阶段安装 `xai-crash-handler`（崩溃堆栈留痕）与 `xai-grok-workspace-daemon`（单实例 `pidfile` 防双开）。
  2. 运行阶段开启 `xai-grok-diag-server`（本地 `/ready`、`/statusz` 健康探针）与 `xai-system-power`（长任务期间 `hold_awake` 防休眠；系统唤醒时触发定时任务补调与连接器凭证刷新）。
  3. 停机阶段由 `xai-grok-lifecycle` 统一协调有界超时优雅退出（并发刷盘会话事件、记忆与队列快照）。
  4. 远期通过 `xai-computer-hub-sdk` + `xai-grok-workspace-types` + `xai-grok-workspace-client`，在不重造 RPC 协议的前提下支持“Mac mini 中心守护进程调度 + 员工本机桌面端沙盒执行个人工作区工具”的混合云边协同架构。

---

## 四、`EnterpriseAgent` 现有 11 个 Crates 重构前后职责映射表

| 现有 Crate | 当前代码量与痛点 | 重构后定位与直接绑定的 `grok-build` Crates | 必须保留的企业差异化资产 |
| :--- | :--- | :--- | :--- |
| `ea-protocol` | ~1,983 行，手写大量工具与消息 DTO | 瘦身为企业业务域协议（多员工身份、群聊房间、RBAC、通知、Office 预览 DTO）；底层工具与工作区流协议直接 re-export `xai-tool-types`、`xai-tool-protocol`、`xai-grok-workspace-types`、`xai-prompt-queue` | `MessageAuthor`、多租户 `PrincipalRecord`、群聊与审批事件协议 |
| `ea-llm` | ~1,669 行，手写 SSE 流与消息类型，无重试/熔断/死循环恢复 | 基于 `xai-grok-sampling-types` + `xai-grok-sampler` + `xai-grok-auth` + `xai-circuit-breaker` + `xai-grok-extra-ca` + `xai-grok-image` 重构为高可靠推理网关 | `think_split.rs`（本地 Qwen / DeepSeek `<think>` 标签兼容层）与多 Provider 动态路由 |
| `ea-policy` | ~387 行，表层字符串规则 | 内核替换为解耦后的 `xai-grok-permission-rules`（39 模块复合命令 AST 与风险引擎）+ `xai-grok-secrets` 审计脱敏 + `xai-sqlite-journal` | 企业多用户 `AuditStore` 审计账本与群聊禁永久授权策略 |
| `ea-sandbox` | ~2,001 行，手写简化 Seatbelt，子进程未脱离 TTY | 融合 `xai-grok-sandbox` + `xai-grok-egress-proxy` + `xai-tty-utils` + `xai-grok-shell-terminal` 本地执行器（删除临时包 `xai-sandbox-net`） | Windows 进程容器隔离（`windows.rs`）与 Team Bot `GitRelay` 凭证代填网关 |
| `ea-workspace` | ~1,393 行，手工拷贝 Worktree，无 Hunk 归因与代码图谱 | 全面切换至 `xai-fast-worktree` + `xai-gix-status` + `xai-hunk-tracker` + `xai-fsnotify` + `xai-fuzzy-file-search` + `xai-codebase-graph` + `xai-grok-paths` | 非 Git 目录也能回滚的 `ShadowGitCheckpointManager` 与 3-pass `apply_patch` 兼容层 |
| `ea-mcp` | ~3,861 行，已做 `rmcp` 隔离但缺 Hub 桥接与探活/Elicitation | 接入 `xai-computer-hub-mcp-adapter` 桥接至统一 `ToolRegistry`，吸收 `xai-grok-mcp` 的 `liveness`、`elicitation` 与 OAuth PKCE，统一走 `xai-grok-extra-ca` | 个人 Boro 专属 Outlook、Team Bot 独立员工 Outlook & Gitea 内置连接器与权限分级 |
| `ea-extensions` | ~2,205 行，存在裸 SQLite 打开，关键词记忆检索较弱 | 补齐 `xai-sqlite-journal` + `xai-grok-file-lock`；吸收 `xai-grok-memory` 向量/Dream 内核、`xai-grok-hooks`、`xai-grok-external-agent-migration`、`xai-grok-plugin-marketplace` | 三级记忆权限锁（个人/群聊 Boro/Team Bot 管理员只写）、`TeamReviewStore` 审核队列、出站 IM Webhook |
| `ea-scheduler` | ~682 行，裸 SQLite 打开，睡眠唤醒易漂移 | 补齐 `xai-sqlite-journal`，联动 `xai-system-power` 睡眠唤醒校准，支持触发 `xai-workflow` 多步编排脚本 | 例程结果归并主 Boro 会话与跨平台原生通知联动 |
| `ea-core`（含新拆分的 `ea-tools`） | ~12,130 行，`session.rs` 与 `tools.rs` 巨石耦合 | 会话内核改由 `xai-chat-state` + `xai-agent-lifecycle` + `xai-grok-session-events` + `xai-compaction-transcript` + `/btw` Side-Call + `xai-interjection-core` 驱动；工具层全面迁入 `xai-tool-runtime` + `xai-computer-hub-core` + `xai-workflow` + `xai-grok-mermaid` + `pdf_oxide` | 企业级 Office 原生引擎（`src/office/*` Excel/PPT 100% 样式保真与视觉自检）、`SOUL.md`/`MEMORY.md` 实时热同步 |
| `ea-gateway` | ~18,354 行，`team_bot_queue.rs` 单队列阻塞，缺全文搜索 | 消息投递改由 `xai-message-delivery-core` (`OperationSet`) + `xai-prompt-queue` (`CombineGate`) 驱动；接入 `xai-grok-session-search`、`xai-fsnotify`、`xai-grok-bundle`、`xai-grok-feedback`、`xai-tracing` | 多员工账号/密码/批量导入、系统管理员全局台、群聊人类+多 Bot 主责编排、共通工作区任务去重与透明队列看板 |
| `ea-daemon` | ~220 行，缺崩溃留痕、防休眠、探针与优雅停机 | 集成 `xai-crash-handler` + `xai-grok-workspace-daemon` + `xai-grok-diag-server` + `xai-system-power` + `xai-grok-lifecycle` + `xai-grok-otel` | MacBook 本地 sidecar 与 Mac mini 局域网服务端双模式一键启动参数 |

---

## 五、Vendoring 与解耦工程红线（实施准则）

在从 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build` 向 `EnterpriseAgent/vendor/grok-build/` 迁入和裁剪 crate 时，必须严格遵守以下五条工程纪律：

1. **零单机全局状态污染（Multi-Tenant First）**：
   - `vendor/grok-build/` 下的任何 crate **严禁隐式读写宿主机的 `~/.grok` 目录**。凡涉及路径解析（如 `xai-dirs`、解耦后的 `xai-grok-permission-rules`、`xai-grok-session-search`），必须通过显式参数传入 `EnterpriseAgent` 的 `data_dir`、租户作用域目录或 Team Bot 共享工作区路径。
2. **零外部商业遥测泄漏（Air-Gapped Safe）**：
   - 严禁引入 `xai-grok-telemetry` 与 `xai-mixpanel`。在吸收类别 III crate 时，将其内部的 `telemetry::track_*` 调用统一替换为标准 `tracing::{info, warn, debug}` 事件。
3. **HTTP 栈版本隔离纪律（保持 `reqwest 0.12` 主干纯净）**：
   - 整个 workspace 统一使用 `reqwest 0.12`（由 `xai-grok-extra-ca` 统一注入 TLS 根证书池）；唯独 `rmcp` 依赖的 `reqwest 0.13` 继续严格封闭在 `ea-mcp` 内部，不得扩散至其他 crate。
4. **消除私有 Git Patch 依赖**：
   - 上游 `OSS/grok-build/Cargo.toml` 对 `async-openai` 使用了内部私有 git fork patch。迁入 `xai-grok-sampling-types` 与 `xai-grok-sampler` 时，一律对齐 crates.io 官方 `async-openai` 版本（或对扩展响应字段使用 `#[serde(flatten)] extra: Map<String, Value>`），确保在无外网权限或标准 CI 环境下 `cargo build --workspace` 100% 独立可编译。
5. **保持上游目录结构与许可证头完整**：
   - 直接整包引入的 crate 统一放置在 `vendor/grok-build/<crate-name>`，保留原始 `Apache-2.0` 声明与自带单元测试，确保 `cargo test --workspace` 同时跑通 vendored 组件自身的回归测试套件。

---

## 六、分阶段渐进式重构路线图（5 Phases）

为避免“一次性推倒重来导致系统长时间不可编译”，重构按 **自底向上、每阶段可独立编译交付并全量跑通测试** 的 5 个阶段推进：

### Phase 1：基建底座拉齐与存储/进程/守护进程加固（零业务破坏）
- **目标**：先消灭所有底层安全隐患与守护进程短板。
- **动作**：
  1. 迁入 `xai-tty-utils`、`xai-grok-paths`、`xai-dirs`、`xai-grok-extra-ca`、`xai-grok-image`、`xai-grok-secrets`、`xai-grok-markdown-core`、`xai-crash-handler`、`xai-system-power`、`xai-grok-diag-server`、`xai-grok-lifecycle`、`xai-grok-workspace-daemon`、`xai-tracing-macros`、`xai-test-utils`。
  2. 全仓清零裸 `rusqlite::Connection::open`，100% 接入 `xai-sqlite-journal`；并发文件读写全部接入已有的 `xai-grok-file-lock`。
  3. 升级 `ea-daemon`（崩溃捕获、防双开锁、`/ready`/`/statusz` 诊断端点、优雅停机刷盘、`hold_awake` 防休眠与唤醒通知）以及全仓 HTTP 客户端（`xai-grok-extra-ca` 企业证书池）。

### Phase 2：Team Bot 忙碌态交互、会话 Actor 与消息投递重构（最高业务优先级）
- **目标**：彻底解决 Team Bot 忙碌时群聊/多用户排队卡死、无法秒回进度、无法按权限中途引导的核心痛点。
- **动作**：
  1. 迁入 `xai-chat-state`、`xai-compaction-transcript`、`xai-grok-session-events`、`xai-agent-lifecycle`。
  2. 全面激活已 vendored 的 `xai-message-delivery-core`、`xai-interjection-core`、`xai-prompt-queue`。
  3. 在 `ea-core` 落地 `ChatStateActor` 与 `/btw` Side-Call 零工具秒回通道；在 `ea-gateway` 重构 `TeamBotWorkCoordinator`（`OperationSet` RBAC 门控 `Steer`/`Interject`、完成竞态自动队首回退、`CombineGate` 排队追问合并、群聊重任务非阻塞回执 + 完成后主动回群汇报）。
  4. 桌面端上线忙碌态输入模式切换胶囊（`Auto` / `Btw` / `Steer` / `Queue`）及配套三语国际化与自动化测试。

### Phase 3：统一工具运行时（`ea-tools`）与大模型采样器（`ea-llm`）重构
- **目标**：拆解 2,621 行 `tools.rs` 巨石，彻底解决流式采样裸奔与工具扩展瓶颈。
- **动作**：
  1. 全面激活 `xai-tool-types`、`xai-tool-protocol`、`xai-tool-runtime`、`xai-computer-hub-core`，迁入 `xai-computer-hub-mcp-adapter`、`xai-computer-hub-sdk`、`xai-grok-sampling-types`、`xai-grok-sampler`、`xai-grok-auth`。
  2. 将所有内置工具（含 Office 套件）迁移为 `xai_tool_runtime::Tool` 实现，打通 `serde_lenient`、`ToolSearchIndex` 与 MCP 统一桥接。
  3. 用 `xai-grok-sampler` + `xai-circuit-breaker` 接管 `ea-llm`（落地指数重试、429 退避、Doom-Loop 死循环恢复，保留 `think_split` 适配）。

### Phase 4：工作区与代码智能、权限沙盒深度升级
- **目标**：让研发与办公工作区性能、安全性、代码语义理解能力对齐原生 Grok Build。
- **动作**：
  1. 迁入 `xai-fast-worktree`、`xai-gix-status`、`xai-hunk-tracker`、`xai-fsnotify`、`xai-fuzzy-file-search`、`xai-codebase-graph`、`xai-grok-workspace-types`。
  2. 替换手工 Worktree 逻辑，上线 `FsEventSource` 实时文件同步、输入框 `@文件` 模糊检索、行级 Diff Hunk 归因以及 Tree-sitter `code_graph_*` 代码导航工具。
  3. 将解耦后的 `xai-grok-permission-rules` 与 `xai-grok-sandbox` 合入 `ea-policy` 与 `ea-sandbox`（退役 `xai-sandbox-net`）。

### Phase 5：高阶企业生产力套件补完（Mermaid 图表、PDF、Rhai 工作流、全文搜索与插件市场）
- **目标**：应用尽用所有高附加值非 TUI 组件，形成完整企业 Agent 平台闭环。
- **动作**：
  1. 迁入 `xai-workflow`（无 Python 依赖的多 Agent 动态编排）、`xai-grok-mermaid` + `mermaid-to-svg` + `dagre_rust` + `graphlib_rust` + `ordered_hashmap`（纯 Rust 架构图渲染并打通 PPT 自动插图与外发通知附图）、以及 `xai-grok-tools` 中的 `pdf_oxide` / `encoding_rs` / `htmd` / `async-lsp`。
  2. 接入解耦后的 `xai-grok-session-search`（多租户会话全文检索）、`xai-grok-memory`（向量检索 + Dream 整理）、`xai-grok-bundle`（模板校验和升级）、`xai-grok-feedback`（脱敏诊断包导出）、`xai-grok-otel` + `xai-tracing`（企业自建 OTLP 全链路追踪）以及 `xai-grok-external-agent-migration` + `xai-grok-plugin-marketplace`（外部 Agent 配置迁移与企业私有插件市场）。

---

## 七、验收标准与开发规范约束

每一阶段的实施与合并必须严格遵守仓库根目录 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md) 与 [AGENTS.md](../../AGENTS.md)：

1. **后端零警告与全量测试通过**：
   - `cargo test --workspace` 100% 通过（包含所有迁入 `vendor/grok-build/*` crate 自带的单元测试与新增的多租户隔离/忙碌态分流集成测试）。
   - `vendor/grok-build/` 下不再存在“声明了依赖但业务 0 引用”的僵尸 crate。
2. **前端与 UI 交互红线**（凡涉及忙碌态胶囊、全文搜索面板、Hunk Diff 审查、插件市场或诊断导出等 UI 变更）：
   - 所有新增/修改文案必须同步补齐 `en-US.ts`、`zh-CN.ts`、`ja-JP.ts` 三套语言包，严禁硬编码任何中英文字符串，严禁使用 emoji 作为图标或状态符号。
   - 通知位置（主内容左下角 Toast、左侧栏底铃铛抽屉）及三语言 × 明暗双主题 × 常规/最小窗口尺寸视觉回归必须全部通过。
   - 提交前必须执行并通过：
     ```bash
     cd apps/desktop && npm test
     cd apps/desktop && npm run smoke
     cargo test --workspace
     ```

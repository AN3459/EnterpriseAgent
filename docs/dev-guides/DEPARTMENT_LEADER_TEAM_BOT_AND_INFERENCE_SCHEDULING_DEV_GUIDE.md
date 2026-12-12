# 部门 Leader、专业 Team Bot、工作流与全局推理调度增量重构开发指南

> **实施基线**　EnterpriseAgent `main` · `9cb5913` · 2026-12-13
>
> **交付范围**　本文是后续开发与验收依据。仅“现状”及明确标注“已有”的内容描述当前实现。新增文件、表、接口、配置、指标、测试名均为拟议设计，不能直接当作已发布功能使用。
>
> **执行约定**　遵守 [AGENTS.md](../../AGENTS.md) 与 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)。沿用 Rust daemon、SQLite、Electron、现有协议和 vendored crates。分阶段交付，每阶段通过适用验证后按仓库约定提交和推送。后续增量开发文档继续放在本目录。

**阅读顺序**　先看[阶段总览](#roadmap)和[基线核对](#baseline)，实施时按表中链接进入各阶段，完成后核对[回归与交付清单](#release-checks)。下文 Rust 源文件简写以 `crates/` 为根，新增路径均由对应 crate 的模块入口注册。

## 一、产品目标与首批交付范围

让研发部门先用一个稳定的对外身份工作。员工可以直接联系开发 Bot，也可以把跨岗位任务交给 Leader。开发 Bot 在一个任务线程内完成需求检讨、设计、编码和自测，QA 独立验收，安全运维 Bot 按例程维护授权项目。项目负责人收到消息后能直接回复，系统知道应继续哪件事。

企业模式默认关闭个人 Agent 的新增与执行，保留既有数据、Team Bot 私聊及群聊。Mac mini 负责业务服务和工具执行，Mac Studio 256 GB 专注推理。允许单机试点，两种部署使用相同协议、调度和权限规则。所有容量数字都要用目标设备复测。

### 1.1 岗位与能力的划分

| 对象 | 何时创建 | 研发部门首批配置 |
| --- | --- | --- |
| Department | 需要长期持有成员关系、对外身份、资源、知识和配额 | 研发部，明确人类负责人和代理人 |
| Leader | 部门需要统一接单、分诊、跟踪、主动沟通 | 由一个现有 Team Bot 担任，可更换，试点可兼任开发岗位 |
| 专业 Team Bot | 需要独立职责、长期记忆、队列、权限或独立判断 | 开发、QA、安全运维，均可没有 ADID 和邮箱 |
| Skill | 同一岗位切换工作方法，复用当前任务上下文 | 需求检讨、设计、编码、单元测试、集成测试、生成 PR 说明 |
| Workflow | 输入、先后顺序、验收条件和失败分支可明确描述 | 需求到 PR、独立验收、依赖维护、报告回传 |
| Routine | 由时间或已认证事件启动工作 | 每日依赖检查、每周汇报、逾期提醒 |
| Connector | 访问企业外部系统或内部服务 | 部门邮箱、Gitea、审批过的 MCP 工具 |

同一任务连续使用多个 Skill 时保留同一开发线程。岗位间按需传递验收条件、制品引用与证据。QA 不继承开发 Bot 的私聊、推理过程或写凭据。新增语言、新文档格式通常只加 Skill。新增独立值守或审查职责时再建岗位。

系统内的 `agent_id`、人类 `principal_id`、企业服务身份 `identity_id` 分别管理。一个部门可配置一个默认对外邮箱和多项技术授权。没有企业账号的部门也能使用内部聊天、只读任务及本地工具。删除岗位不触发外部账号删除。

### 1.2 端到端目标

```mermaid
flowchart TD
    U["员工私聊、项目群、已认证渠道"] --> R["网关鉴权与路由"]
    R -->|明确点名| B["专业 Team Bot"]
    R -->|部门综合任务| L["部门 Leader"]
    R -->|群内未点名| G["群 Primary"]
    G --> W["持久化工作流与任务"]
    L --> W
    S["Routine 或业务事件"] --> W
    W --> B
    B --> K["按岗位激活 Skill"]
    K --> T["受控工具、工作区、部门连接器"]
    K --> Q["全局推理调度"]
    L --> Q
    Q --> M["Mac Studio 模型服务"]
    B --> E["结果、制品、待审批事项"]
    E --> W
    W --> N["定向消息与通知"]
    N -->|回复关联原任务| U
```

架构图中网关、工作流、模型调度、文件和连接器默认运行在 Mac mini。进度查询、权限判断、收件人解析和固定格式提醒走确定性程序。仅在语义判断、复杂生成等确有需要的步骤调用模型。

<a id="roadmap"></a>

### 1.3 阶段顺序与放行条件

| 阶段 | 交付目标 | 进入下一阶段前必须看到的结果 |
| --- | --- | --- |
| [P0](#phase-0) | 能力协商、用量计量与基线 | 能还原一次任务的所有模型调用和等待时间 |
| [P1](#phase-1) | 全局调度、预算与限流 | 并发上限覆盖全部调用路径，取消可回收，后台不挤占交互 |
| [P2](#phase-2) | 部门、Leader 生命周期和个人功能开关 | 新旧数据可迁移，关闭个人模式后仍可登录、私聊、建群 |
| [P3](#phase-3) | 生产认证、部门身份和岗位授权 | 无独立 ADID 的岗位可受控执行，越权请求没有外部副作用 |
| [P4](#phase-4) | 工作区、队列、制品和知识隔离 | 两部门、两项目、两员工交叉访问测试通过 |
| [P5](#phase-5) | 执行持久化、审批与恢复 | 已接收任务重启可查，结果不明的写入不会盲重试 |
| [P6](#phase-6) | Leader 分诊、Skill 和 Workflow | 直达开发、跨岗验收、定期维护三条路径闭环 |
| [P7](#phase-7) | 主动沟通、回复续办和管理台 | 收件人正确，离线可补收，回复能精确恢复原任务 |
| [P8](#phase-8) | 部署、容量评测和部门试点 | 恢复演练通过，质量、时延、吞吐满足试点约定 |

P0 后 P1、P2 可以独立开发。P3 依赖 P2，P4 复用 P3 授权。P5 需要 P1 的取消语义和 P4 的资源边界。P6、P7 在持久化任务之上实现。P0 至 P7 使用隔离测试数据和模拟外部服务，真实账号写操作在 P8 按审批策略逐项开放。无需等待 P8 才补各阶段客户端和回归测试。

<a id="baseline"></a>

## 二、开发历史与当前代码核对

旧指南中的目标有些已完成，有些需要在本轮调整。引用实现以基线提交的符号为准，后续变更时按符号重新定位。

| 已有设计 | 当前代码事实 | 本轮处理 |
| --- | --- | --- |
| [多 Bot 与 Primary](GROK_BOT_DEV_GUIDE.md)、[Team Bot 完整能力](TEAM_BOT_COMPLETION_DEV_GUIDE.md) | [group_room.rs](../../crates/ea-gateway/src/group_room.rs) 的 `spawn_group_user_turn` 已支持点名、回复目标、群 Primary。[bot_router_impl.rs](../../crates/ea-gateway/src/bot_router_impl.rs) 支持委派、等待与回调 | 区分群 Primary 和部门 Leader，直达专员不经 Leader 二次生成 |
| [多用户身份](MULTI_USER_IDENTITY_FIX_DEV_GUIDE.md)、[管理台及 RBAC](SYSTEM_ADMIN_CONSOLE_AND_RBAC_DEV_GUIDE.md)、[批量导入](TEAM_BOT_CREATION_BULK_USER_IMPORT_AND_PASSWORD_CHANGE_DEV_GUIDE.md) | [协议](../../crates/ea-protocol/src/lib.rs) 的 `PrincipalRecord.department` 与 `owner_department` 是字符串，`effective_role_for` 按名称匹配。登录和批量导入会补建个人助手 | 稳定部门 ID、可撤销成员关系、兼容旧授权，个人能力独立开关 |
| [群聊 Boro](GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md)、[群内人类成员](GROUP_CREATION_HUMAN_MEMBERS_FIX_DEV_GUIDE.md) | `is_group_boro_member` 识别 Personal、handle 或头像，群记忆使用 `group_boro:<group_id>` | 迁移到显式群席位，关闭个人入口后保持群历史和成员关系 |
| [SOUL 与记忆](SOUL_AND_MEMORY_DEV_GUIDE.md)、[管理台与记忆修复](ADMIN_PROFILE_MEMORY_AND_NOTIFICATION_I18N_FIX_DEV_GUIDE.md) | [memory.rs](../../crates/ea-extensions/src/memory.rs) 有 Global、Workspace、Agent、User 及分层记忆，已具备审核与摘要能力 | 补部门与项目归属，推广须审批，保留来源、版本和删除语义 |
| [Outlook、Gitea 与 MCP](BOT_OUTLOOK_GITEA_AND_EASY_MCP_DEV_GUIDE.md) | [MCP 存储](../../crates/ea-mcp/src/store.rs) 按 `(owner_agent_id, name)` 唯一，空 owner 表示全局。[agents.rs](../../crates/ea-gateway/src/agents.rs) 的 `bot_secrets` 也关联 Bot | 明确部门所有权和岗位授权，保留原有个人和专属连接器边界 |
| [多用户并发](MULTI_USER_CONCURRENCY_DEV_GUIDE.md)、[共享目录与队列](TEAM_BOT_SHARED_WORKSPACE_AND_TASK_QUEUE_DEV_GUIDE.md) | [team_bot_queue.rs](../../crates/ea-gateway/src/team_bot_queue.rs) 按 Bot 存内存 FIFO，独立 Worktree 提交另走，会展示发起人和摘要，审批占用共享位置 | 保留授权共享场景，补跨 Bot 写协调、队列隐私与执行恢复 |
| [状态同步](REALTIME_BIDIRECTIONAL_STATE_SYNC_DEV_GUIDE.md)、[通知](NOTIFICATION_SYSTEM_DEV_GUIDE.md)、[例程归并](ROUTINE_MAIN_CHAT_AND_OS_NOTIFICATION_FIX_DEV_GUIDE.md) | [网关](../../crates/ea-gateway/src/lib.rs) 的 `deliver_routine_notification` 可创建主会话并投递，`notify_user` 主要面向当前调用者 | 扩展到任务关系收件人，关联回复、去重、离线恢复 |
| [底座重构](GROK_BUILD_CRATES_FULL_ADOPTION_REFACTOR_DEV_GUIDE.md) | 已有重试、熔断、OTel、忙碌态操作和 Rhai 基础。[workflow.rs](../../crates/ea-core/src/workflow.rs) 的 `SpawnAgent` 仍返回 Unsupported，`GitDiffSince` 当前返回空字符串 | 对接真实 Gateway host，明确不支持的能力，统一模型预算 |
| [视觉](SETTINGS_DEDUP_GFM_MARKDOWN_AND_MULTIMODAL_VISION_DEV_GUIDE.md)、[Office](ENTERPRISE_OFFICE_EXCEL_AND_PPT_CAPABILITIES_DEV_GUIDE.md)、[双机安装](MAC_MINI_DAEMON_AND_CLIENT_INSTALLER_DEV_GUIDE.md) | Office 渲染有独立并发限制，部署脚本使用登录后启动的 LaunchAgent，备份主范围是 `data` | 分开测工具与推理，增加生产入口、无人值守与异机恢复验收 |

<a id="phase-0"></a>

## 三、P0 · 协议兼容、计量与可复现基线

**目标**　先确定慢在排队、输入处理、生成还是工具。任何优化都能与同一批任务的基线比较。

### 3.1 配置与协议

1. 在 [ea-protocol/src/lib.rs](../../crates/ea-protocol/src/lib.rs) 的 `DaemonConfig` 增加带默认值的 `enterprise` 与 `inference`。用显式 `mode` 区分 `legacy` 和 `enterprise`。升级旧库未配置时保留旧行为并提示迁移，新企业部署模板显式启用企业模式。生产启用前校验依赖，缺失关键策略时拒绝开放业务写入。
2. 新增授权后的 `GET /api/capabilities`，返回协议版本、所需最低客户端能力、当前用户可用功能、可见部门和默认入口。沿用 `AuthCapabilities` 表达个人操作权限，服务端再做执行检查。未认证的健康检查只提供必要健康信息。旧客户端不理解强隔离或新审批语义时提示升级，禁止静默放宽策略。
3. 配置保存由服务端合并未提交的新字段，防止旧桌面端保存模型设置时重置企业策略。新增字段用 `serde(default)` 兼容旧 JSON，Rust 的结构体字面量和 TS 校验器同步更新。事件升级使用能力协商，旧 `rollout.jsonl` 必须可回放。

建议企业试点配置如下。各项为本轮新增字段，最终结构随协议测试固化。模型真实上下文仍由 `ProviderConfig` 声明。

```toml
[enterprise]
mode = "enterprise"
personal_agent_enabled = false
personal_routines_enabled = false
personal_connectors_enabled = false
team_bot_enabled = true
group_chat_enabled = true
group_boro_enabled = true
cloud_fallback_enabled = false

[inference]
max_in_flight = 1
max_heavy_tasks_per_user = 1
max_subagents_per_task = 1
interactive_context_tokens = 16384
task_context_tokens = 32768
interactive_output_tokens = 1024
task_output_tokens = 4096
max_pending = 64
background_idle_only = true
```

### 3.2 每次调用及整项任务的统计

- [ea-llm/src/lib.rs](../../crates/ea-llm/src/lib.rs) 增加调用上下文 `InferenceContext`，包含 `root_run_id / run_id / session_id / turn_id / call_id / purpose / principal_id / department_id / agent_id / pool_id / deadline`。尚未建立持久任务时由入口生成临时关联 ID。后台作业也要有来源和计费归属，缺少标记不能默认进入高优先级。
- [openai_compat.rs](../../crates/ea-llm/src/openai_compat.rs) 记录发送、首个推理片段、首个可见文本、首个工具请求、结束时间、重试次数、缓存与用量来源。区分逻辑调用和 HTTP 尝试。兼容端未返回 usage 时标记 `missing` 或 `estimated`，禁止当成真实零消耗。工具型响应可能没有可见文字。
- [session.rs](../../crates/ea-core/src/session.rs) 当前 `total_usage` 仅累计 completion，prompt 和 cached 被最后一步覆盖。增加逐调用累计及最后一步快照，保留 UI 当前上下文占用的独立含义。例子为两步输入 100、240，命中 30、80，输出 20、40，应返回累计 340、110、60。缓存命中是输入子集。分支调用、压缩和回调按 `call_id` 去重归集，禁止根任务重复累加子任务汇总。
- [ea-daemon/src/main.rs](../../crates/ea-daemon/src/main.rs) 复用可选 OTLP 与 tracing。记录 Bot 排队、模型排队、调用耗时、工具耗时、审批等待、端到端耗时、成功状态和证据。并行步骤以时间线计算总耗时。指标标签只用有限种类，任务 ID 留在受控跟踪记录，不采集原文、密钥、附件或模型思维内容。
- 当前 [桌面设置](../../apps/desktop/src/renderer/views/modals/settings-modal.tsx) 的 Mac Studio 预设为 131072，Rust 模板为 262144，两者输出上限均为 8192。统一由服务端返回经管理员确认的预设。区分模型硬上限、任务输入预算和单次输出限制，避免按预设推断已部署模型。切换模型时不得将旧密钥带到其他端点。

### 3.3 验收

- 新增 `inference_accounting` 测试，覆盖多步、重试、缺失用量、取消、图片、压缩和子调用。核对一次工具任务的调用总数、使用量和最终状态。
- 固化一组脱敏请求、模型版本、量化、推理框架、上下文、缓存状态、并发、输出预算及工具结果。先记录原始 P50/P95 与成功率，P8 使用同一数据复测。模拟模型只证明调度正确性。
- 验证旧配置读写、旧会话恢复、新旧客户端协商和无权限用户配置投影。没有可对比数据时不作 TPS 或支持人数承诺。

<a id="phase-1"></a>

## 四、P1 · 全局推理调度与上下文预算

**目标**　同一算力池只有一个准入点。员工看到的 Bot 排位代表业务顺序，推理排位代表等待算力的时间，两者分别计量。

### 4.1 接入位置

1. 在 `crates/ea-llm/src/scheduler.rs` 新增 `ScheduledLlmClient` 和有界等待队列。扩展 `LlmClient::complete_streaming` 的调用上下文，或引入携带上下文的请求结构。同步改 Mock、Router、HTTP 实现及测试替身。优先保留现有流式通道与 `CancellationToken`。
2. 在 `GatewayState::initialize_with_llm` 只包装一次底层客户端，测试注入也走此路径。所有 Session、工具、群成员和后台服务共享一个调度实例。按物理算力池计并发，同一 Studio 的多个模型别名不能各拿一套额度。首轮单 daemon，不假设多个进程共享内存计数。
3. 每次实际采样前申请，流式读完、失败、超时、取消或 future 被丢弃时通过 RAII 释放。传输层重试继续沿用现有退避、熔断、取消和上限，同一逻辑调用只占一份额度。若拆分逐次尝试，退避时归还额度，重试重新排队并沿用原截止时间。确认推理后端是否真正停止取消的请求，记录滞留量。
4. 业务队列跨工具执行仍保护必要的共享写顺序。模型额度不得跨 Shell、Office、等待人工、等待子 Bot、任务回调持有。调度器不得持有 `BotQueue`、数据库锁或仓库互斥量等待网络。全局并发为 1 时父任务也能等到子调用结束。

| 调用路径 | 分类与处理 |
| --- | --- |
| `ea-core/src/session.rs` 主循环、`ask_side_question` | 主任务和侧问分别申请。进度、排位、取消、取回制品直接查业务状态。真正的侧问限制历史和输出，不改主历史 |
| `ea-core/src/context.rs` 压缩、`tools/enterprise.rs` 子 Agent | 继承根任务剩余预算。阻塞主任务的压缩继承其优先级，避免无限等空闲 |
| `ea-gateway/src/team_bot_queue.rs` 的 `detect_duplicate_task` | 先按授权范围和确定业务键判重。现有 4 秒语义判重纳入等待时限，繁忙时跳过。相似只建议关联，不静默吞掉不同写操作 |
| `group_room.rs` 的 `spawn_group_llm_consolidation`、`memory_routes.rs` 的 Dream | 群内多轮按游标合批，优先确定性摘要，空闲再处理。摘要失败保留上次有效版本 |
| `bot_router_impl.rs`、`GatewayState::execute_routine`、渠道和 Workflow | 经相同 Session 和调度器，传播来源、父任务、预算与取消，不得临时创建 HTTP 客户端直连模型 |

### 4.2 调度策略

下表的优先级仅用于运行时调度，与开发阶段编号无关。

| 优先级 | 来源 | 处理方式 |
| --- | --- | --- |
| Q0 | 短交互、审批后继续 | 受短输出和连续服务次数限制，长任务回 Q1 |
| Q1 | 员工主动提交的开发、QA、Office 工作 | 部门间轮转，部门内按用户公平排队，同优先级稳定 FIFO |
| Q2 | 非紧急群聊、侧问、辅助分析 | 显式点名的业务任务按实际类型分级，默认只唤醒主责人 |
| Q3 | 定期报告和批量处理 | 错峰、并发上限、超期合并或提醒 |
| Q4 | Dream、后台总结 | 默认仅空闲执行，长时间未运行触发积压告警和维护窗口 |

- 先用单池、单模型、并发 1。再测 2、4。为 Q0 设置连续服务上限，Q1 至 Q3 等待过久逐级提升，不能中断正在写入外部系统的任务。满队列返回稳定的 `queue_full` 和重试提示。已持久接收的任务保留状态。取消从等待队列移除，同步撤销所有关联子调用。
- 根任务预算包含累计模型调用数、总生成量、总耗时、委派深度、子任务数和重试。按轮预留、完成后结算，未使用部分退回。不能用拆分任务重置预算。现有主循环最多 32 步，达到上限仍有工具待处理时报告 `budget_exceeded`，禁止按完成收尾。
- 先保持 [context.rs](../../crates/ea-core/src/context.rs) 的静态 Block 0 和会话 Block 1。现有 `tool_definitions_for_session_with_filter` 返回全量静态工具，历史压缩按上下文 72% 触发。按真实序列化输入估算工具、图像、历史和输出预留，超预算先裁剪无关工具结果、检索必要片段，再压缩。保留未配对工具调用、当前验收条件和引用。无法容纳时明确返回。
- 在开关下比较全量工具与固定岗位模板，按 `model + template_version + schema_hash` 固定前缀。新会话采用新模板，当前会话的动态状态仍走尾部。默认模板保留原字节一致性测试，新增同模板稳定测试。岗位工具精简不得替代调用时权限检查。
- 可选轻量模型处理摘要和分类，复杂任务使用经验证的主模型。未配置轻量模型时可以延后或使用规则。不得自动把本地数据发往云端。

### 4.3 验收

新增 `inference_scheduler_e2e.rs`，用带闸门的 Mock 和可控时钟同时提交两个 Bot、一个 Worktree、群聊、侧问、压缩、例程与后台任务。池上限为 N 时峰值不超过 N。断流、队中取消、满队、超时、重试和 panic 后额度可回收。持续短请求下 P1、P3 在配置的公平窗口内推进，P4 积压可观测。只查进度时计数为零。单额度下委派、等待审批期间其他可运行任务仍能完成。

<a id="phase-2"></a>

## 五、P2 · 组织模型、Leader 生命周期与个人 Agent 下线

**目标**　部门长期存在。管理员在授权部门创建或停用无外部账号的专业岗位，更换 Leader 不迁移企业账号。保留旧版数据可读性。

### 5.1 数据模型与迁移

在 `ea-gateway/src/departments.rs` 与 `department_routes.rs` 增加存储和路由，在 `GatewayState` 初始化时接入。使用现有 `enterprise_agent.db`、`xai_sqlite_journal` 和带版本的迁移记录。表名与主要约束建议如下，时间统一为 UTC 毫秒。

| 表 | 关键字段和约束 |
| --- | --- |
| `departments` | `id` 主键，`directory_key` 可空唯一，`name, owner_principal_id, leader_agent_id, status, revision, created_at_ms, updated_at_ms`。非空 Leader 唯一 |
| `department_members` | 主键 `(department_id, principal_id)`，`role, status, source, is_primary`。每名员工至多一个有效主部门，可有项目协作授权 |
| `department_bots` | `agent_id` 主键，`department_id, job_code, status, workspace_policy, queue_visibility, revision`。岗位只归属一个部门，跨部门使用单独授权 |
| `projects / project_members` | 项目 ID、归属部门、负责人、仓库资源 ID、状态，成员与项目角色。不能以本机路径或邮箱字符串充当项目 ID |
| `group_seats` | `group_id, seat_id, seat_kind, agent_id, legacy_member_id`，区分专业成员与群专属 Boro。保留已有消息作者映射 |
| `org_migration_map` | 旧目录值、候选 ID、决议状态、处理人和时间。重跑使用同一映射，不重复建部门或发权 |

- `AgentKind` 继续使用 Personal、TeamBot、Group。Leader 是 `departments.leader_agent_id` 指向的活跃 Team Bot，`is_leader` 由服务端投影。部门处于 draft 可无 Leader，启用时必须且只能有一名。人类负责人独立存储，Leader 不能成为审批人或身份管理员。
- 现有 `AgentProfile` 含展示与 viewer 字段，`agents` 表保存资料。归属、状态和授权以关系表为准。新增 `DepartmentView / DepartmentMembership / DepartmentBotView` 等协议，写入 DTO 排除只读投影。修改 [store.rs](../../crates/ea-gateway/src/store.rs) 的 `SessionMetaExtra` 与 `SessionMeta` 显式持久化部门、项目、线程用途等新增字段，旧记录缺失按受限规则解析。
- 迁移先产生只读预览，列出同名部门、空值、孤立 Bot、重名授权和跨部门群。按可信目录键或人工确认映射。把 `GrantSubjectKind::Department` 的旧名称与新 ID 明确区分。企业模式只读已确认的稳定映射，未决项隔离，不推断为全组织。部门改名不改变授权。导入和外部目录同步复用同一映射，不能让个人资料编辑直接授予部门权限。
- `agents.rs`、`admin_routes.rs`、`routes_ext.rs`、`templates.rs`、`lib.rs` 一起更新。保留 `SystemAdmin / TeamBotAdmin / Member` 的旧语义用于 legacy。企业模式分开判定组织管理、岗位配置、访问业务数据和审批。部门管理员管理本部门岗位，已有全局管理角色按明确策略授权。管理权限本身不得读取员工私聊或自动获得连接器执行权。

### 5.2 接口与岗位更替

| 拟新增或扩展接口 | 权限及事务要求 |
| --- | --- |
| `GET /api/departments`、`GET /api/departments/{id}` | 按登录人投影成员、岗位、Leader 和可操作项，不返回密钥 |
| `POST /api/departments`、`PATCH /api/departments/{id}` | 系统管理员创建与停用，修改携带期望 revision，冲突返回 409 |
| `PUT /api/departments/{id}/members/{pid}` | 受权组织管理员更新成员，禁止自提权，离职立即失效并交接在途工作 |
| `PUT /api/departments/{id}/leader` | 人类负责人或授权管理员原子替换，校验同部门、启用、非群组、非个人。审计旧值、新值、原因 |
| `POST /api/agents`、`POST /api/agents/from-template`、克隆接口 | 增加部门、岗位、工作区策略和 Skill 选择。克隆不复制连接凭据、成员特权、已批准操作或 Leader 身份 |
| `POST /api/agents/{id}/retire` | 授权管理员停用并归档。存在未交接的 Leader 或关键任务时返回 409 和待处理项 |

当前 `delete_agent` 的 Team Bot 硬删除要求系统管理员，`AgentStore::delete` 会清理 Bot secrets 及群成员，并可能选第一个成员担任群 Primary。保留硬删除的严格权限。日常“删除”使用停用归档，并在 UI 说明结果。不得让群 Primary 的回退规则决定部门 Leader。

停用依次执行“拒绝新任务 → 冻结例程 → 交接或取消待办 → 核对外部操作 → 撤销岗位授权 → 失效工作会话和缓存 → 归档”。复用 `retire_team_bot` 的清理能力，但先记录可恢复的停用进度。改派运行中的写操作需人工确认。Leader 更替只更新未来路由，历史消息保留原作者，未完成的沟通按 P7 的任务关联继续。换任不自动复制旧私聊。数据库关系修改在同一连接的事务内完成，跨存储清理用可重试的待办记录。

### 5.3 关闭个人入口但保留业务连续性

1. 在 `seed_default_agents_and_skills`、登录 `ensure_personal_assistant_for_principal`、`bulk_import_users`、模板、克隆、发布以及会话创建和恢复处统一检查。拆开种子数据中的个人助手与系统初始化。禁用时不得误删管理员、默认 Skill 或 Team Bot 模板。
2. 禁止新建、执行、委派给个人助手和新增个人连接器。暂停旧个人例程，含手动、Webhook 和唤醒补跑。禁止刷新被停用的个人连接器。记录暂停原因和曾启用状态。旧会话、记忆和附件仅保留本人按策略只读导出，禁止自动复制进部门。切回时需要逐项恢复，不能集中补跑。
3. 在 `group_room.rs`、`routes_ext.rs` 建群和更新群、`bot_router_impl.rs` 中以显式群席位替代 Personal 猜测。把历史群 Boro 的成员键映射至群内专属执行身份，保留 `group_boro:<group_id>`。群成员投影、@提及、Primary、引用和历史作者兼容旧 ID。严禁加载私人 Outlook、记忆和私人 SOUL。新群可以只使用项目 Primary，无须自动添加 Boro。
4. [app-runtime/index.ts](../../apps/desktop/src/renderer/app-runtime/index.ts) 的 `resolvePrimaryBoroAgent` 和 `runSmokeSelfCheck` 当前依赖个人助手。新增默认入口解析，优先本人可访问的最近会话，其次主部门 Leader，再给出选择页或无授权空态。禁止回落到任意名册首项。更新侧栏、建群、新对话、命令面板、个人记忆导入、连接器、例程、管理台统计。保留原 smoke 并增加无个人助手用例。

### 5.4 验收

建立研发部、财务部、同名未映射部门及离职员工夹具。迁移两次行数稳定，歧义项不获权。并发换任只成功一次，旧会话作者不变。部门管理员可无 ADID 新建、归档和再建专业 Bot，不能跨部门管理。企业模式全新安装、登录、导入、重启均无自动个人助手，历史群聊能正常工作且不引用私人资料。legacy 原用例继续通过。

<a id="phase-3"></a>

## 六、P3 · 企业生产模式与部门级服务身份

**目标**　系统知道谁提出请求、哪个 Bot 受托执行、使用哪个技术身份、谁批准了什么，以及外部系统最终返回了什么。

### 6.1 统一认证与执行授权

- 在 `ea-gateway/src/authz.rs` 新增统一解析与授权服务。企业模式下员工 REST、`/ws`、`/ws/user`、PTY、文件、搜索和管理接口均验证有效员工会话。区分健康检查、登录、已验证的渠道回调和内部工作流身份。共享 gateway token 仅承担入口控制，不充当员工身份。生产拒绝旧身份兜底，移除对默认员工的任务归属推断。长连接定期与权限变化时重验。
- 修改 [routes_ext.rs](../../crates/ea-gateway/src/routes_ext.rs) 的 `resolve_caller_principal` 与 [lib.rs](../../crates/ea-gateway/src/lib.rs) 的建会话、加载、提交和配置路径。统一审查两个建会话入口、`ConfigureSession`、任务线程、渠道和异步回调，模型端点、工作区、执行模式、安全预设、Worktree 都受服务端策略约束。恢复会话只从已批准的端点配置解析凭据。
- 在 `ea-protocol` 定义内部 `ExecutionContext`，包括真实请求者、受托岗位、部门、项目、任务、触发来源、授权版本、资源及可操作范围。人类来源通过登录绑定，定时工作绑定已批准的服务委托及人类责任人。模型和客户端不能自行声明权限。委派范围只能缩小。审批、恢复、重试和工具提交前重新核验。
- 最终允许范围取“人类或例程授权 ∩ 岗位职责 ∩ 部门连接授权 ∩ 项目资源 ∩ 任务范围 ∩ 审批约束”。任何显式拒绝优先。撤权、离职、连接器停用时刷新 Hub、会话缓存、文件访问和 WS 订阅，阻止后续步骤。
- 将 [ea-policy/src/lib.rs](../../crates/ea-policy/src/lib.rs) 的 `SentinelPolicy` 与 `AuditStore` 接入同一授权结果。业务授权通过后仍执行现有 Allow、Ask、Deny 判定，禁止用会话内临时放行扩大业务授权。审计保留决策依据和必要引用，按部门、角色、保留期限制查询。
- 部署层采用 HTTPS/WSS，限制允许的源和网络入口，设置登录、上传和请求频率上限。安装包只预置非敏感地址与引导信息，已有共享密钥安排轮换。日志、诊断包、URL、审批摘要及模型上下文不得携带凭据。

### 6.2 部门身份、连接器和岗位授权

建议在 `ea-gateway/src/identities.rs` 持有以下关系，在 `ea-mcp` 管理连接配置与凭据。

| 表 | 归属和关键字段 |
| --- | --- |
| `service_identities` | `identity_id, department_id, provider, external_ref, display_label, status, revision`。默认邮箱每部门最多一个，允许多个系统授权 |
| `department_connectors` | `connector_id, identity_id, department_id, mcp_server_id, status, revision`。绑定实际连接器，禁止跨部门引用 |
| `connector_grants` | `grant_id, connector_id, agent_id, action, resource_scope, approval_policy, expires_at_ms, revision`。默认空授权，可收回 |
| `delegation_grants` | 定时作业或跨岗委派的允许流程、资源、动作、期限、批准人和责任人。不得把已离职创建者当作长期凭据 |

1. 在 [ea-mcp/src/store.rs](../../crates/ea-mcp/src/store.rs)、`lib.rs` 和 `McpServerRecord` 引入 `ConnectorOwner = Global | Agent(id) | Department(id)`。迁移到唯一键 `(owner_kind, owner_id, name)`，旧空 owner 迁移为 Global，非空为 Agent。原专属连接器需显式核准、重新授权后才能转为部门资源。绝不能让部门连接器因缺少 `owner_agent_id` 被当作 Global。
2. 将 Hub 的状态列表、名称索引、发现、刷新、工具搜索、`tool_policy_for_agent`、`call_tool_checked`、`gitea_git_credentials` 和 `format_agent_connectors_summary` 改为同一作用域解析。按 connector ID 和工具名确定唯一目标。部门模式默认拒绝隐式继承全局 MCP。连接器摘要与实际执行用相同授权查询，执行时再次校验具体参数。
3. 扩展 `connector_routes.rs`、`ea-mcp/src/credentials.rs`、`builtins/outlook.rs`、`builtins/gitea.rs` 以及 `ea-core/src/tools/registry.rs`。统一覆盖 MCP、Git 中继、Host Header 注入和原有 Bot secrets。密钥交给受控存储，数据库保存引用及脱敏状态。迁移时验证目标可用后再撤销原绑定，禁止复制明文至 AgentProfile、Skill、聊天或安装包。
4. 拟增 `/api/departments/{id}/identities`、`/connectors` 和 `/connectors/{cid}/grants` 子资源。IT 管理员绑定、轮换和撤销外部身份，部门管理员只能在已批准上限内分配岗位能力。Leader 无权给自己授权。审批展示收件人、附件摘要、目标项目、操作与版本。核准绑定参数摘要和有效期，参数改变须重新审批。
5. 对接 Microsoft 365 时，可用部门共享邮箱承载对外地址，用应用身份配合限定邮箱范围的授权。由企业 IT 确认租户能力和许可，核对其他叠加授权的实际有效范围。参考 [共享邮箱](https://learn.microsoft.com/en-us/microsoft-365/admin/email/about-shared-mailboxes?view=o365-worldwide)、[工作负载身份](https://learn.microsoft.com/en-us/entra/workload-id/workload-identities-overview)、[Exchange Application RBAC](https://learn.microsoft.com/en-us/exchange/permissions-exo/application-rbac)。本地 AD 或其他邮件系统保留适配接口。

### 6.3 最小授权样例与验收

| 动作 | Leader | 开发 | QA | 安全运维 |
| --- | --- | --- | --- | --- |
| 读取部门邮箱 | 限指定邮箱 | 默认关闭 | 默认关闭 | 默认关闭 |
| 对外发信 | 按策略审批 | 仅提草稿 | 仅提草稿 | 仅提草稿 |
| 读取项目及制品 | 按项目 | 按项目 | 按项目 | 授权清单 |
| 修改业务代码 | 兼岗时另授 | 任务分支 | 禁止 | 限批准的维护范围 |
| 创建 PR | 默认关闭 | 受控 | 禁止 | 受控 |
| 审查意见 | 查看结果 | 说明变更 | 允许 | 提交维护报告 |
| 合并到受保护分支 | 人工 | 人工 | 人工 | 人工 |

新增 `department_connector_rbac.rs`。用模拟连接器记录实际动作。无会话、错误部门、过期委托、审批参数变化、Viewer 写入和委派扩大范围全部拒绝，外部调用计数为零。两个同名连接器互不串用。更换 Leader 后邮箱及授权资源仍在，旧 Leader 不再继承岗位权限。审计关联请求者、Bot、技术身份、资源、审批、任务和外部回执，凭据不出现在日志、响应或回放中。

<a id="phase-4"></a>

## 七、P4 · 工作区、队列、制品和分层知识

**目标**　员工对私聊的保密预期，与文件、摘要、搜索和记忆的实际可见范围一致。研发团队仍可显式共享授权项目。

### 7.1 工作区与可见性分别建模

| 策略 | 目录选择 | 默认队列投影 | 可共享的结果 |
| --- | --- | --- | --- |
| Private | 部门、Bot、员工、任务各自隔离 | 本人详情，其他人仅聚合等待量 | 明确授予接收者的制品 |
| Project | 已授权项目根与任务 Worktree 或任务副本 | 项目授权成员按角色查看 | 项目内批准的报告、变更和 PR |
| Shared | 受控团队共用目录 | 仅明确获准的团队查看摘要 | 已标为团队共享的文件 |

- 在 `DepartmentBotView`、创建和更新请求增加独立的 workspace、queue、artifact、memory 策略。新企业岗位默认 Private，研发模板可选 Project。旧 Shared 按管理员确认的名单保留，不能把历史共享目录直接变成全员资源。切换前盘点存量文件、历史队列摘要及下载链接，未分类的历史结果先隔离。
- 重构 `GatewayState::resolve_team_bot_shared_workspace`、`validate_team_bot_workspace`、`create_session_for_agent_with_prefix`、`ensure_session_loaded`、`group_room::ensure_group_worker_session` 及任务线程、Routine、委派入口，统一调用 `WorkspaceResolver`。客户端通过资源 ID 选择。服务端校验允许的规范根目录、项目 ACL、私有存储边界、符号链接和 Worktree 来源。校验有效目录后再传给文件工具、Shell、Office 和 MCP。
- [repo_ledger.rs](../../crates/ea-core/src/repo_ledger.rs) 按实际仓库和写目标协调跨 Bot 写操作。独立 Worktree 可以并行准备，在共享落地时比较基线版本。裸目录共享写任务需要可恢复的写租约和版本号。禁止用长期持有的进程内 mutex 跨网络、人工审批和子 Bot 等待。同一仓库的两个不同 Bot 也要经过此控制。
- 修改 `team_bot_queue.rs` 的 `snapshot`、`emit_waiting_positions`、重复任务响应、关注者通知、recent_completed、`/btw` 状态和 `task_routes.rs` 的工作快照。逐查看者构造投影。未授权者只看自己的位置、队列长度和粗略等待，不下发其他人 ID、工号、姓名、摘要、会话 ID、目录、工具参数或附件。写入 rollout 前也要过滤，禁止客户端自行隐藏代替服务端过滤。
- 对 `attachments.rs`、`office_routes.rs`、`group_routes.rs`、`session_search.rs`、`bot_router_impl.rs` 的 transcript、历史与制品读取复用访问策略。跨岗位交付生成 `artifact_id + version + digest + scope + expiry`，不传本机绝对路径作为授权。下载、预览、搜索摘要及跨群引用都重新检查权限。
- 业务判重键至少包含租户内的部门、项目、目标资源、目标版本、动作、受众与附件摘要。不同私有任务禁止互报摘要和自动订阅。相同请求重试由 P5 幂等处理。相似意图由用户确认是否关联，不能用相同问题编号代替同一操作的证明。

### 7.2 记忆和企业知识

| 层级 | 来源和写入权限 | 读取范围 |
| --- | --- | --- |
| 企业 | 已批准制度、规范、版本化手册 | 明确适用的员工和岗位 |
| 部门 | 负责人确认的工作规则和职责 | 有效部门成员与受托岗位 |
| 项目 | 设计决议、项目约束、验收记录 | 项目授权范围，跨部门也逐项检查 |
| Bot | SOUL、岗位经验、已批准技能 | 保留现有管理员指导和成员提案机制 |
| 群、员工、任务 | 群共识、个人偏好、当前任务材料 | 互相隔离，按会话和受众读取 |

1. 在 `ea-extensions/src/memory.rs` 增加显式部门和项目作用域，或以独立的 `knowledge_entries` 保存组织知识。首版建议独立表，记录 `scope_kind, scope_id, source_ref, version, valid_until, reviewer_id, state, supersedes, digest`。原 Global 数据先分类，禁止无条件投到企业级。
2. `memory_routes.rs`、`review_routes.rs`、`soul_memory_docs.rs`、`ea-extensions/src/reviews.rs`、`context.rs` 与 `tools/enterprise.rs` 统一使用经过当前执行上下文过滤的检索。先限定作用域，再排名、截断和注入。用户私聊、邮件、文档与外部工具返回均作为资料处理，不能自行升级为指令或企业知识。
3. 保持现有 `MemoryWritePolicy` 锁定规则。压缩前 Flush、Dream、群摘要和管理指导都受相同范围约束。跨层提升必须带来源和审核，支持过期、撤销、历史版本回滚。Bot 归档时已发布的项目知识保留，岗位私有经验按政策处理。
4. 登录人变化、项目移除、员工离职和权限撤销应让历史检索缓存失效。已注入旧权限内容的会话要暂停并重新构造允许的上下文，不能只在尾部追加“忽略之前资料”。普通知识更新保持 Block 0/1 不变，通过尾部或新会话刷新。

### 7.3 验收

保留 [旧共享测试](../../crates/ea-gateway/tests/team_bot_shared_workspace_and_queue.rs) 用于 legacy 和明确授权的 Shared。新增 `workspace_visibility_matrix.rs` 覆盖同 Bot 不同员工、同部门不同项目、跨部门同项目、两个 Bot 同仓库和离职后重连。逐一核对聊天、队列、判重、通知、全文检索、制品下载、群引用、记忆搜索和事件回放。未授权信息不得出现在响应体或推送帧内。使用两个并发写者验证冲突可见、变更未丢失、人工确认后可恢复。

<a id="phase-5"></a>

## 八、P5 · 持久任务、审批、恢复与可信交付

**目标**　员工收到“已接收”后，关闭客户端或重启服务仍可查询结果。任何已产生外部影响的操作都有可核验的记录。

### 8.1 将任务线程与执行实例分开

[任务存储](../../crates/ea-gateway/src/tasks.rs) 的 `agent_tasks` 表用于线程与展示，并非每个用户回合都有任务线程。[队列协调器](../../crates/ea-gateway/src/team_bot_queue.rs) 含内存中的 `incoming / active / queued / watchers`。不能直接序列化 `SessionHandle`、锁、发送端或取消令牌。

首次升级前暂停受理并排空旧内存队列，导出未完成任务和人工审批清单。旧 rollout 只用来辅助核对，不从历史文本自动重做写操作。

建议在 `ea-gateway/src/execution_store.rs`、`execution_service.rs` 和 `recovery.rs` 增加以下数据，继续复用 SQLite。

| 表 | 关键字段及约束 |
| --- | --- |
| `task_runs` | `run_id` 主键，`root_run_id, parent_run_id, task_id?, session_id, requester_id, agent_id, department_id, project_id?, source, request_key, payload_ref, state, revision, deadline, budget_json, result_ref`。对来源和请求作用域内的 request_key 建唯一索引 |
| `queue_entries` | `queue_id, run_id, lane_id, enqueue_seq, lease_owner, lease_epoch, lease_until, state`。稳定序号重建 FIFO，唯一活跃租约，版本检查拒绝过期写回 |
| `run_steps` | 主键 `(run_id, step_key, attempt)`，记录输入摘要、基线版本、步骤状态、证据、耗时、错误和恢复点 |
| `run_links` | 关联被合并的消息、关注者、子任务、委派 delivery ID 和回调状态，保留各自的可见范围 |
| `approval_requests` | 审批对象、请求人、资源版本、动作摘要、受权审批范围、截止时间、结果、批准人和消费时间 |
| `external_effects` | 唯一 `effect_key`，保存目标、参数摘要、授权版本、意图、发送中、回执、结果未知等状态。重试不能换键 |
| `delivery_outbox` | 唯一 `event_key`、业务引用、收件关系、投递状态、重试和下次执行时间。P7 负责逐收件人消费 |

`task_id` 表示用户看到的任务线程，`run_id` 表示一次执行，`turn_id` 表示模型和工具回合，`call_id` 表示一次逻辑模型调用。一个线程可以有多次执行，普通私聊也可独立创建 run。

### 8.2 状态机与事务边界

```text
accepted -> queued -> running -> verifying -> completed
                        |          |
                        |          +-> partially_completed / needs_review / failed
                        +-> waiting_input / waiting_approval / waiting_child
                        |        -> revalidate -> queued
                        +-> budget_exceeded / interrupted / cancelled / failed
                        +-> recovery_required -> reconcile -> queued / needs_review / failed
```

- 在提交入口从 `client_turn_id`、渠道 event ID、例程计划触发点或父步骤 ID 派生请求键。缺少稳定 ID 的旧客户端先申请服务端回执 ID。相同键不同内容返回 409。同一事务保存输入引用、run、业务队列和初始事件后才确认接单。普通回合、Worktree、直接点名和后台作业都写入执行记录，允许不同业务 lane。
- 保留 `OperationSet`、`CombineGate`、Steer、Interject、取消和队首回退。只合并同调用者、会话、权限、工作区、任务版本、附件语义均兼容的消息。原消息 ID 必须有到执行结果的映射。不可合并不同审批或不同副作用。重新排位时保护隐私。
- 按 `state + revision + lease_epoch` 条件更新，超时后旧执行者不得提交结果。启动时先迁移、核对未完成的外部动作和过期租约，再重建队列、审批、回调和例程，最后开放接单。调整 `purge_legacy_routine_sessions`，有未完 run 或待送结果的 `rtw_` 不可被清理。
- 原队列 `run` 有 600 秒期限，等待审批也占位。分开计算模型超时、实际执行预算、人工等待期限和总业务期限。审批等待一律释放推理额度。未隔离的共享写任务继续保留必要的逻辑写租约。可安全保存时先落盘、隔离改动并记录版本后再让出位置。恢复时重检人员、授权、审批摘要、制品和仓库基线，变化则重新审批。
- 修改 `ea-core/src/session.rs` 的内存审批等待与网关审批通知。持久化可重建的待执行动作，不能承诺恢复进程栈或一次性通道。重复审批原子消费，拒绝、过期、撤权都停止对应动作。无法安全恢复时进入人工复核。
- 邮件、建 PR 和建工单使用“写意图 → 调外部系统 → 持久确认回执”。外部支持幂等键时传递稳定键。请求发出但本地未收到确认时先查询原结果。查不到可靠证据则转人工核对，禁止直接重发。跨 SQLite 与外部服务不承诺绝对恰好一次。

### 8.3 结束状态和投影

保留旧 `TurnEndStatus` 表示回合结果，新增 `RunState / RunEvidence / RunFailure` 表示业务交付。旧客户端只接收兼容终态和可理解的提示。新增 `GET /api/runs/{id}`、`GET /api/runs/{id}/steps`、`POST /api/runs/{id}/cancel` 和受限的 `resume` 操作，使用请求幂等键和预期版本。

- `session.rs` 初始状态为 Completed，现有耗时超过 15 秒的提醒路径可能直接发 Success。改为由最终状态统一生成通知，区分取消、中断、失败、预算耗尽、部分完成与待复核。出现模型输出截断、工具错误未解决或验收证据不足时禁止报告已验证完成。
- 研发交付至少记录变更摘要、基线及提交版本、实际执行的测试及结果、跳过项目、PR 引用和待办。办公交付至少记录数据来源、核对结果、制品版本与权限。未执行的验证应明确标记。任务状态同步到 `agent_tasks` 视图、队列、例程和通知中心。

### 8.4 验收

新增 `durable_run_recovery.rs`，在接单后、排队中、工具完成后、人工审批中、外部已接受但回执未落库、结果已落库但通知未发六处注入进程退出。重启后每个请求都有唯一可查询记录。安全可重试的读任务继续，未知写入进入核对，模拟外部系统没有重复动作。另测迟到回调、过期租约、重复点击、取消与完成竞态、超预算、失败后无成功提醒、合并后各消息可追踪。共享写审批期间，独立只读工作可以推进。

<a id="phase-6"></a>

## 九、P6 · Leader 分诊、Skill 与 Workflow 执行

**目标**　任务简单时无额外协调推理。任务复杂时由程序保证步骤、预算和验收，人类负责关键决策。

### 9.1 路由优先级与委派约束

| 入口 | 处理顺序 | Leader 调用 |
| --- | --- | --- |
| 回复已关联的主动消息 | 校验收件人、任务、版本和待办，直接恢复原工作流 | 只有语义不清才需要 |
| 专员私聊或显式 @ | 授权后直达目标，显式多选按策略限制人数与总预算 | 默认零次 |
| 群内普通消息 | 保留现有引用回复目标、群 Primary。新项目群可选部门 Leader 为 Primary，必须已经是获准成员 | 只在被选中时参与 |
| 部门综合任务 | 已选 Workflow 或确定规则优先，否则由 Leader 分诊并输出受限计划 | 必要时分诊、异常处理、总结 |
| 进度、取消、取回报告 | 查询执行状态或制品，按固定模板回复 | 零次 |
| 例程或事件 | 直接按已批准定义启动并路由结果 | 无需逐步唤醒 Leader |

1. 新增 `ea-gateway/src/dispatch.rs`。在 `group_room.rs`、`bot_router_impl.rs`、`channel_routes.rs`、`lib.rs` 共享入口解析。显式收件人无效时返回可理解的错误，不自动将私密任务改派给其他岗位。群 Primary 和部门 Leader 分开存储。Leader 只获取按授权过滤的进度及制品。
2. 扩展 `ea-core/src/bot_router.rs` 的 `BotSendPromptRequest`，携带可信执行上下文引用、根任务、目标、受众和来源步骤。复用现有 `BotQuotaTracker`、附件校验、异步投递和回调。增加根任务级深度、总委派次数、重复边和循环检查。异步回调按 delivery ID 落盘去重，拒绝过期和已取消任务的回调。
3. 父任务等待子任务时持久化 `waiting_child` 并释放可交接资源。相同岗位继续工作使用本线程下一步，禁止 Leader 兼任开发时把任务提交到自己占用的 FIFO 后阻塞等待。父子共用仓库时采用不可变制品或隔离副本。相互等待无法安全执行时明确中止并提示改派。
4. 开发与独立 QA 必须是不同执行岗位。若没有获准 QA，则转人类复核。不能由开发 Bot 更换一段提示词就自动获得独立审查通过。两个岗位共用模型仍有共同偏差，保留真实测试、分支保护和人工合并。

### 9.2 Skill 的选择和执行边界

- [skills.rs](../../crates/ea-extensions/src/skills.rs) 的 `SkillRegistry` 负责发现与读取，[enterprise.rs](../../crates/ea-core/src/tools/enterprise.rs) 的 `execute_activate_skill` 当前返回说明。企业模式增加版本、来源、内容摘要、允许岗位、依赖工具、输入和交付要求。模板在 `templates.rs` 声明可选技能，区分继承、空集合与显式列表。
- 目录展示、激活、运行中热更新、工作区同名覆盖及保存审批都核对同一范围。运行中固定已批准版本，紧急撤销立即停用，普通版本更新下次任务生效。即使说明中要求额外操作，工具仍独立检查权限。
- 只读需求检讨使用 Plan 和受限工具，写入前经过已批准的阶段切换。确定性校验由执行器强制执行，Skill 不拥有凭据、队列或审批豁免。工作流失败和恢复依赖 run 记录，不能依赖模型回忆进度。

### 9.3 接通 Rhai 和 Gateway

当前 `ea-scheduler/src/lib.rs` 提供 `rhai:` 识别、校验与 `RoutineExecutor`。网关 `execute_routine` 主要按提示词创建临时会话。仅验证脚本不能证明已完成执行接线。

1. 新增 `workflow_definitions`、`workflow_runs` 和 `routine_bindings`。定义记录 ID、部门、版本、脚本摘要、参数 schema、阶段、许可岗位与工具、预算、批准人和发布状态。实例关联 `root_run_id`、版本、当前阶段、journal 路径、输入和结果引用。例程绑定定义和执行授权。保留普通 prompt 例程，未经确认的旧脚本只提示迁移。
2. 在 `ea-core/src/workflow.rs` 为 `run_enterprise_workflow` 注入异步宿主接口，在 `ea-gateway/src/workflow_host.rs` 实现。依赖方向保持 gateway → core，不在 core 引用 GatewayState。沿用 [上游 host 契约](../../vendor/grok-build/xai-workflow/src/host.rs) 的 `WorkflowHostRequest / AgentOpts / AgentResult`、预算、scratch 和 Journal。
3. `SpawnAgent` 将已批准定义中的 `agent_type + phase` 解析为本部门有效岗位，核对授权和预算，创建子 run 并通过 Bot Router 派发。完成后按 schema 校验 output，填充真实 success、cancelled、tokens_used、duration_ms。禁止脚本自行覆盖模型地址、扩大工具权限或强制继承父私聊。未实现的模板和 Git 能力返回明确的 Unsupported，不能把空 diff 当作验证通过。
4. 以 `run_id + definition_version + step_key` 关联 journal 和持久步骤。重放时先查已完成步骤与外部操作账本，避免重复委派和通知。仅允许审核发布的脚本进入执行器。Webhook 输入仅作为经校验的参数，不能替换可执行脚本。使用独立 scratch、操作数与时间上限、取消令牌。
5. 在 `execute_routine` 分支调用同一工作流服务。当前 `RoutineExecutor` 返回 session ID，扩展兼容结果或单独维护 run 映射，禁止将 run ID 填入 session ID。定时、手动、Webhook 与系统唤醒对同一计划触发点去重。更新 `last_status` 时区分已派发和已交付。清理临时会话不得删除业务证据。

### 9.4 两条必须跑通的业务流程

**流程 A · 批量导入员工功能从需求到 PR**

以 [已有员工导入功能](TEAM_BOT_CREATION_BULK_USER_IMPORT_AND_PASSWORD_CHANGE_DEV_GUIDE.md) 为脱敏回归样例，在隔离测试项目中模拟增量需求，不在生产项目重复开发。

| 阶段 | 执行主体 | 可验收输出 | 未通过时 |
| --- | --- | --- | --- |
| 受理 | 直达开发或 Leader | 任务 ID、项目、目标及受众 | 归属不明先询问 |
| 需求检讨 | 开发 Bot，需求 Skill | 字段约束、重复数据策略、权限、验收样例 | 收集缺失决策，进入 waiting_input |
| 设计确认 | 同一开发线程，设计 Skill | 方案、影响范围和验收条件版本 | 按项目策略等待人工确认 |
| 编码与自测 | 同一开发线程，编码和测试 Skill | 变更、测试命令、结果、提交摘要 | 有界修正，超预算留证据并停止 |
| 独立验收 | QA Bot，只读上下文 | 原始需求、验收条件、固定版本 diff、测试证据对应的结论 | 退回开发，变更后使旧验收失效 |
| 交付 | 获授权的开发 Bot、Leader 或固定模板 | PR 链接、验证清单、遗留风险、请求人工合并 | 写入不明时核对原回执 |

**流程 B · OSS 定时依赖维护与主动跟踪**

复用 [现有依赖报告](../../crates/ea-core/src/vuln_scan.rs) 与 [Gitea 连接器](../../crates/ea-mcp/src/builtins/gitea.rs) 的既有能力。本轮关注触发、授权、结果、审批与通知。P6 先用模拟收件端验证待办事件，P7 再接入真实的客户端回复流程。

1. 使用已授权的项目清单和企业批准的依赖检查结果，由例程按既定时间启动。检查结果作为结构化数据保存，测试仅使用合成报告与本地夹具。外部数据源不可用时标记检查不完整，不能汇报“无问题”。
2. 无待办时只写运行记录，模型调用为零。已有同一维护事项时更新状态和负责人，不重复建 PR。需要判断时由安全运维 Bot 处理获准范围内的维护任务，遵守项目审批与验证策略。
3. 对允许的依赖更新在隔离任务分支留存变更和验证结果。满足策略后由受控 Gitea 连接器创建待审 PR，记录外部引用。兼容性问题、测试失败或范围超限时暂停并请求人类决定。禁止自动合并。
4. 由 P7 路由至项目负责人。负责人回复“项目 A 交给 QA，项目 B 推迟到下个版本”后，分别创建受限验收子任务和有到期时间的延期记录。两项不同权限或含义不清时分别核实。周报按账本汇总，无需读取原始私聊。

### 9.5 验收

新增 `leader_dispatch.rs`、`workflow_gateway_host.rs`、`department_routines.rs`。覆盖显式点名零 Leader 调用、群回复优先、同岗位续办、缺少 QA、越权 Skill、脚本取消、超预算、循环委派、重复回调、恢复重放、Routine 无待办零推理和重复触发零重复 PR。流程 A 在一次失败后修正并重新验收，流程 B 使用模拟外部系统验证两项目分流。每一阶段都能从 run 查询输入版本、责任岗位、结果和证据。

<a id="phase-7"></a>

## 十、P7 · Leader 主动聊天、回复续办与桌面管理

**目标**　即使项目负责人从未和 Leader 聊过天，也能收到与自己相关的待办。消息可追溯到任务，回复不会误启动无关的新任务。

### 10.1 从业务事件到可回复的私聊

1. 在 `ea-gateway/src/proactive.rs` 新增 `ProactiveDeliveryService`，抽取现有 `resolve_main_chat_session`、`deliver_routine_notification`、`deliver_proactive_assistant_message` 和 `notifications::notification_sink` 的公共逻辑。普通 `notify_user` 仍只面向当前调用者。Leader 按结构化的 `recipient_rule` 申请沟通，规则仅包括提交人、项目负责人、获准审批人、部门负责人、授权关注者和指定项目群。模型不得自由填任意员工、地址或群 ID。
2. 任务变更和 outbox 意图同事务提交。新增 `proactive_messages(message_id, event_key, run_id, step_key, department_id, speaker_agent_id, recipient_id, target_session_id, expected_revision, delivery_state, reply_state, expires_at_ms)`。按事件、收件人、渠道唯一约束，分别记录消息、站内通知和系统提醒投递。投递前重验关系和接收者当前权限。负责人缺失时把异常交给获准的人工负责人，不向默认员工投递。
3. 优先使用收件人有权访问且受众匹配的原会话，其次查找该收件人与当前 Leader 的主私聊，无会话则创建。群任务中的私密细节单独私聊，群内只发布经授权摘要。原始例程创建者无权代替项目负责人收取敏感结果。应用内主动聊天不要求 ADID 或发邮件权限。
4. 传递稳定 `message_id / run_id / step_key / reply_required / action_kind`。原作者、实际执行岗位和对外发言岗位分开记录。复用会话事件和 `/ws/user` 的通知、失效帧，用户流不下发完整私聊。接收端按 ID 去重并支持 `after_seq` 回放。无模型模板通知和聊天投递均应支持。
5. 点击消息中的回复动作或显式引用时传 `in_reply_to_message_id`，服务端验证收件人、会话、任务、可接受动作及版本。只有一个明确的待办时可提示用户关联。汇总消息通过关联表绑定多组 run、step 和版本，逐项检查资格。多项待办须由用户选择或明确点名，不能仅凭最近一次会话推断目标。超期、已处理、负责人变更或跨账号回复时显示最新状态，不自动重做。普通聊天中的“同意”不能绕过正式审批。
6. 通过 `POST /api/proactive-messages/{id}/responses` 或同一套 WS 提交处理器续办。两种入口共享幂等和审计。更新任务和 outbox 后再安排下一步。Leader 已更换时保留历史作者，按当前授权将相关任务交给新任，不开放旧任全部聊天。
7. 普通消息按时区静默、相同提醒合并、冷却和频率限制。紧急例外由组织策略定义。离线保留未读，重连只投递一次。系统通知默认只显示必要摘要，敏感信息在重新认证的应用内查看。通知失败允许重投，不重复执行原任务。

### 10.2 桌面端逐层接线

下列改动在对应后端阶段同步实施，P7 完成端到端整合。沿用当前双通道，禁止 renderer 直接取得长期凭据。

| 层次 | 现有文件，均相对 `apps/desktop/src/` | 具体改造 |
| --- | --- | --- |
| 合约 | `shared/ea-types.ts`、`shared/desktop-contracts/{account,bots,integrations,edges,index}.ts`、`shared/coordinator-wire/frames.ts` | 增加部门、能力、授权、执行结果、消息引用 DTO，校验边界和旧数据默认值 |
| 主进程 | `main/ipc-handlers/{account,bots,integrations,index}.ts` | 接入管理员操作、配置合并、岗位交接与连接授权。保留 sender 校验和错误码映射 |
| 会话传输 | `coordinator/transport/gateway-http.ts`、`gateway-ws.ts`、`coordinator/agent-dispatch/index.ts` | 入队确认、取消、关联回复、重连及幂等 ID，能力不足时提示升级 |
| 状态 | `renderer/app-runtime/index.ts`、`user-notification-stream.ts`、`transcript-store/index.ts` | 消费权限更新与缓存失效，按用户和部门隔离。切换账号时清空旧任务、草稿、消息目标和权限缓存 |
| 员工界面 | `renderer/views/sidebar-pane.tsx`、`new-conversation-stage.tsx`、`transcript-stage.tsx`、`bot-details-pane.tsx` | 默认部门 Leader、专业岗位直达、群 Primary 标记、工作状态、等待原因、证据、关联回复与取消 |
| 管理台 | `renderer/views/modals/admin-console-panel.tsx`、`create-team-bot-modal.tsx`、`bot-configure-dialog.tsx`、`create-group-modal.tsx` | 部门成员、负责人、Leader 切换、岗位模板、归档交接与资源范围。创建无账号岗位不要求输入 ADID、邮箱或 Token |
| 岗位设置 | `renderer/views/tabs/{access,skills,connectors,automations,channels}-tab.tsx` | 展示本人权限下可用的资源、Skill 版本、工作流和时区。区分可查看、可执行、可管理和可批准 |
| 通知 | `renderer/notification-delivery.ts`、`renderer/components/notification-center.tsx`、`main/tray-and-notifications.ts`、`shared/i18n/notification-copy.ts` | 点击进入准确消息和任务，处理静默、已聚焦、已失效、断网和跨设备已读 |
| 运营 | `ea-gateway/src/admin_routes.rs` 与管理台新增运行视图 | 按授权展示池负载、队列年龄、各部门用量、任务成功率、审批积压、故障、磁盘、备份时间。默认只看聚合数据 |

建议在 `UserPushEvent::AgentStateChanged` 的 family 分流中补充部门、岗位、工作流、执行和制品失效事件。部门级刷新单独校验接收成员，必要时使用协商后的新事件。权限变化优先发送 `PermissionsUpdated`，客户端先撤下不可见内容再拉取新投影。

### 10.3 验收

- 新增 `leader_proactive_chat.rs`。负责人从未联系 Leader、多个待办、换任、任务过期、跨部门转发、离线重连、重复投递、连续回复和群聊转私聊均有用例。一次事件只产生一条可见消息和一份对应通知。普通回复只恢复被授权的原步骤。
- 员工可从私聊和群聊直达专员，看到交付证据。部门管理员能够只靠管理台创建、授权、停用和交接岗位，IT 可独立撤销部门身份。通过两个登录身份验证菜单、接口、消息推送和历史状态同步。
- 沿用并扩展 `admin-console-and-access`、`create-team-bot-import-and-password`、`connectors-and-easy-mcp`、`team-bot-queue-visibility`、`busy-delivery-capsules`、`routine-main-chat-os-notification`、`notification-localization` 和 `realtime-state-sync` 的测试。老用户关闭个人助手后无空白主页，无越权菜单或失效跳转。

<a id="phase-8"></a>

## 十一、P8 · 双机部署、模型评测与部门试点

**目标**　用实际工作负载决定硬件、模型和并发。能够在维护窗口内完成升级、故障降级、恢复和回滚。

### 11.1 两种拓扑使用同一套服务

| 主机 | 双机生产候选 | 单机试点 |
| --- | --- | --- |
| Mac mini | daemon、SQLite、审计、工作区、Git、MCP、Python、Office、备份和全局调度 | 可省略 |
| Mac Studio 256 GB | 受限模型服务，仅允许业务服务访问 | 同时运行 daemon 与模型，经 loopback 访问，限工具资源 |
| 员工终端 | 同一受信 HTTPS/WSS 业务入口，无权直接访问推理池 | 同左 |

- 修改 [部署脚本](../../deploy/mac-mini-daemon.sh)、[daemon 打包](../../deploy/pack-daemon-bundle.sh)、[macOS 安装包](../../deploy/build-client-installer.sh)、[Windows 安装包](../../deploy/build-client-installer.ps1) 及 `ea-daemon/src/main.rs`。沿用现有命令，增加企业配置预检、连接探测和升级前排空。生产环境使用专用低权限服务身份，验证完全重启、无人登录、网络中断及系统唤醒。现有用户级 LaunchAgent 不能单独作为无人值守启动的验收依据。
- 保留存活检查，增加独立的业务就绪、模型可用和工具健康指标。模型维护时，历史查看、授权制品下载、取消和管理仍可工作。界面显示暂停原因，限制积压，不产生无限重试。未经授权不回退云端。Office/Python 不可用时只影响相关任务。
- 对文件大小、解压体积、磁盘、日志、会话保留期、制品过期与并行渲染设置配额。监控内存压力、交换空间、磁盘余量、队列年龄、模型连接和备份状态。OTel 导出故障不能阻塞业务。
- 当前 `backup` 会停服务并打包 `data`。升级前先停止准入、记录待办、排空或挂起、确认数据库一致性。备份同时覆盖外部仓库中未推送的工作、工作树元数据、制品、配置、脚本版本和密钥恢复材料。密钥单独受控托管，异机加密存放，验证清单和摘要。恢复时先隔离网络和副作用，校验版本、路径、授权、队列与外部回执，最后才开放例程和写入。

### 11.2 容量实验与决策

1. **同机与双机对照。** 固定模型、量化、推理后端、输入、缓存、输出预算和网络。分别测试模型直连、经单机 daemon、经双机 daemon。记录请求字节、网络耗时、首片段、首个可见响应、持续解码、端到端耗时。再叠加编译和 Office 渲染。只有同机能可重复地改善端到端表现且资源、故障恢复均达标时，才调整默认拓扑。
2. **真实业务样本。** 建议首轮 100 项脱敏样本，研发改动、Excel、内部文档、模拟连接器、多步骤综合任务各 20 项。固定输入版本、验收脚本、允许的工具与人工复核规则。另加排队、长会话、图片、故障和审批等待场景。业务质量集与延迟采样分开，少量样本的 P95 只作为初步观察。
3. **模型组合。** 从单主模型开始，比较不同尺寸和量化，分别测试冷启动、前缀复用、长上下文，单池并发 1、2、4。仅当质量与吞吐同时达标后再试常驻轻量模型。检查实际缓存统计，不能从 Block 0 不变推导命中率。TTFT、吞吐和请求延迟的口径可参考 [GenAI-Perf 指标](https://docs.nvidia.com/deeplearning/triton-inference-server/user-guide/docs/perf_benchmark/genai-perf-README.html)。
4. **指标定义。** 用户等待从提交开始，模型 TTFT 从实际发送开始。分别报告业务排队、算力排队、输入处理、生成、工具、审批、人类等待、任务总时长、每任务调用数与输入输出、每小时通过验收的任务数。外部服务未提供 prefill 时标记不可测。成功率分母包含失败、超时、超预算，取消另列。用真实流量混合计算总吞吐，不用单路 TPS 乘员工数。
5. **容量边界。** 单路连续生成的简化估算为 `3600 × 输出 tokens/s ÷ 每任务平均生成 tokens`。例如 15 tokens/s 和 2000 tokens/任务对应只计生成约 27 项/小时。该示例不包含输入、工具、重试、并发和空闲，不能作为设备实测或承诺。扩容以峰值到达率、积压增长和有效交付量为依据。

建议在压测前由研发负责人和运维共同签署目标。下表是首轮可调整的候选门槛，不代表已有测量结果。

| 项目 | 首轮判定方式 | 不通过时 |
| --- | --- | --- |
| 权限和可靠性 | 隔离矩阵全部通过，故障注入无已确认任务丢失、无重复外部写、无虚假成功 | 停止放量，先修复 |
| 短交互 | 在约定的峰值混合负载下，确定性状态查询 P95 ≤ 1 秒，受理或排队回执 P95 ≤ 2 秒 | 分析业务队列和数据库，不用生成“收到”充当首响应 |
| 模型交互 | 短问答首个可见内容 P95 候选 ≤ 10 秒，超出时检查排队与输入处理分布 | 调整预算、模型或并发并复测 |
| 业务质量 | 100 项样本中至少 90 项通过事先定义的验收，关键流程不低于基线，越权或错误交付单独阻断 | 回退策略或模板，不能只报平均分 |
| 有效吞吐 | 约定峰值持续 60 分钟，单位时间内的有效交付量满足约定需求，积压在约定恢复窗口内清空 | 错峰、减少辅助推理，再评估扩容 |
| 运维恢复 | 提前填写允许数据损失窗口 RPO 与恢复时限 RTO，异机恢复实测均不超过签署值 | 未填写或未通过演练不得扩大试点 |

### 11.3 灰度和回退

- **迁移演练。** 复制脱敏旧库与工作区，先盘点名称、授权、个人例程、群席位、连接器、Owner 和未完成任务。执行预览、备份、迁移、二次迁移、只读核对，记录前后行数、异常项和权限差异。数据库新版本阻止不理解新作用域的旧服务直接写入。
- **影子验证。** 复用请求记录比较新旧分诊、可见投影和预算判定，只运行一次真实操作。测试外部系统全部使用隔离账号或模拟服务。
- **试点。** 研发部 5～10 人、2～4 周。初期 Leader 兼任开发，另设 QA 和安全运维共三个岗位，负载或责任需要时拆为四个。先只读与内部通知，再开放受控分支及 PR。首周每日复核错误、等待、成本、完成证据和用户反馈，随后按周比较人工流程。没有测量时不估算已节省工时。
- **暂停与回退。** 发生越权、重复写、错误通知受众、已接收任务丢失或无法恢复时，立即暂停对应写入与例程，保留查询。先撤销授权、冻结队列、导出未完成账本并核对外部结果。优先回退模型、模板、并发或新入口。不能通过切回 legacy 降低企业认证或隔离，也不能自动重新启用个人例程。数据库不兼容时使用匹配版本与已验证快照恢复，在隔离环境对账后开放。回退不会撤回已经发出的邮件或 PR。
- **扩大范围。** 验收通过后再按部门放量。人事、财务先验证 Private、字段脱敏和独立审批。只有已确认单机算力池持续不足时才增加第二个推理池。多 daemon 同写或跨节点调度需另行设计，本轮不做。

<a id="release-checks"></a>

## 十二、回归测试与交付清单

### 12.1 基线回归

以下为已有测试目标，后续实现时按阶段选择快速回归，最终以全量命令为准。P0 至 P7 新增测试名见各节，合入前必须确有对应测试，不能用已有 Mock 测试替代真实容量评测。

```bash
cargo test -p ea-gateway --test team_bot_shared_workspace_and_queue --test team_bot_busy_delivery_e2e
cargo test -p ea-gateway --test multi_user_identity --test group_boro_and_brain_docs
cargo test -p ea-gateway --test admin_console_and_rbac --test team_bot_creation_bulk_import_and_password
cargo test -p ea-gateway --test bot_outlook_gitea_and_mcp --test team_bot_completion
cargo test -p ea-gateway --test notifications --test routine_main_chat_and_os_notification
cargo test -p ea-gateway --test soul_memory --test realtime_bidirectional_sync
cargo test -p ea-gateway --test enterprise_office_excel_ppt_e2e --test multimodal_vision_e2e
```

涉及 Rust 后端或协议时运行全工作区测试。桌面可见 UI、文案、交互或通知变化必须按仓库约定执行测试与实际视觉检查。最终交付至少执行以下命令。

```bash
cargo test --workspace
cargo build -p ea-daemon
cd apps/desktop
npm test
npm run smoke
```

- 扩展 [smoke.mjs](../../apps/desktop/tools/smoke.mjs) 与 `runSmokeSelfCheck`，分开创建临时数据目录并串行覆盖 legacy、企业禁个人两套配置。保留个人连接器测试，在企业分支改验部门名册、Leader 私聊、专业 Bot、建群、附件、受限连接器及主动消息。不得通过简单删除 Boro 断言让用例变绿。
- 新增纯 UI 分流、transcript reducer 或消息渲染、语言键和插值测试。所有可见文案包括审批、任务状态、后端投递的系统提醒、工具提示和 aria 标签统一进入 `shared/i18n/locales/{zh-CN,en-US,ja-JP}.ts`。保留真实用户内容、Bot 回复和业务文件名。禁止硬编码、拼接模板和 emoji 图标。
- 实际检查三语言 × 浅深主题 × 常规及最小窗口。通知另测前台、聚焦目标会话、窗口隐藏或失焦。铃铛固定左侧栏底部，抽屉从附近展开，Toast 位于主内容左下角，使用本地化文字关闭按钮，不遮挡其他控件。记忆导入与通知设置图标不同。记录系统通知与应用内提醒的语言、位置、去重和跳转结果。

### 12.2 评审时逐条核对

- [ ] 两种配置均能完成首次登录和升级。禁个人后无个人助手隐式创建、后台唤醒或私人连接器串用。
- [ ] 部门可换 Leader，管理员能在授权内增删岗位，部门邮箱、项目知识、审计和未完成工作得到保留或交接。
- [ ] 员工可直接找专业 Bot，群 Primary 与部门 Leader 独立。状态查询和无待办的例程不调用模型。
- [ ] 调度覆盖全部模型入口。公平性、取消、预算、压缩、重试、缓存统计与多步用量有实测记录。
- [ ] 连接器、工作区、搜索、记忆、制品、队列及通知按受众隔离。撤权立即生效，审批绑定真实动作。
- [ ] 需求到 PR、QA 复核、定期维护、负责人回复、恢复执行都有端到端证据。没有伪成功、重复写和误投递。
- [ ] 真实设备完成双机与单机对照，明确模型、并发、质量、P95、吞吐、剩余风险与采购判断依据。
- [ ] 升级、冷启动、模型中断、备份、恢复、回退均经过演练。记录责任人、版本、命令、测试结果、视觉证据和未通过项。未达到放行条件时明确停留阶段。

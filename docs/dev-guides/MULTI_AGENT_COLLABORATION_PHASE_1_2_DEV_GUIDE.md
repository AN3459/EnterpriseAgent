# EnterpriseAgent 多智能体协作增量开发指南 · 第一、第二阶段

源码基线 `86bd180`（2026-12-24 编写），并与 `14676a5`（`rd_pipeline` 研发规格与 Gitea 门禁闭环）兼容对齐。本文是待实施方案；面向**企业内网私有化部署、优先使用本地开源模型算力**的第三阶段治理扩展与第一、二阶段符号映射见 [LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md](LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md)（英文同步版见 [en/LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md](en/LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md)）。表中的新增接口、表名、开关与回归编号均为设计约定。当前行为以[系统关键设计](SYSTEM_DESIGN.md)与基线代码为准。

**第一阶段先让一条消息可追溯。第二阶段再让一项工作可认领、可恢复、可限额。** 两期都复用现有网关、SQLite、Team Bot 队列和工作流主机。无需新增常驻智能体或独立任务服务。

## 1. 范围、顺序和交付标准

贯穿用例取自[现有四轮 Dev 与 QA 测试](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L535)。Dev 交付员工导入规范 v3，QA 反馈问题，Dev 更新 v4，SRE 在同一线程请 QA 检查回滚条件。QA 应答复 SRE，Dev 的收件箱不会多出一次执行。网络重试不重复创建会话。若 QA 只回复“收到”，用户仍能看见 v4 缺验证。此时用户补充“先别发布”，所有尚未发出的发布动作都应停下。

| 批次 | 交付与依赖 | 主要验收 |
|---|---|---|
| 1A | 精确回复，含人类来源与权限复核 | 三方正确路由，错误引用零写入 |
| 1B | 首发幂等与同键冲突。复用 1A 的目标解析 | 并发、响应丢失及重启后只有一个持久结果 |
| 1C | 关联实际运行，拆分投递、执行、验收。依赖 1A、1B | 在线和恢复后结论相同，失败重投不重做业务 |
| 2A | 可信根任务与工作项关联。依赖 1C 的稳定绑定 | 直接委派、收件箱、流程各自可追溯到同一业务来源 |
| 2B | 共享任务池、依赖、唯一执行人、动作对账。依赖 2A | 同一工作只有一个有效负责人，结果未知时不自动重做 |
| 2C | 根任务限额、用量结算、管理端及灰度。依赖 2A、2B | 多入口竞争下不超发，重试与恢复不重复扣费，旧端不覆盖新策略 |

**本次排除的变更。** 不调整五个岗位的内置权限，不开放项目内原本被禁止的直接委派，不把群聊广播变成多人自动写入，不修改长期记忆来源。保留通知与结果现有的唤醒规则。盲评、规则生命周期、零推理通知、并行化 Rhai 主机和调高推理并发另行实施。第二阶段可以让已有的并发入口竞争同一工作项，流程本身仍按现有顺序执行。

### 1.1 现状与必须先说明的差异

以下五项来自此前临时网关、模拟模型和 SQLite 的诊断。实施时先把相应案例写成正式测试并保存基线失败证据。不要把观察值当成线上事故率。

| 基线事实 | 与目标的冲突 | 改动边界 |
|---|---|---|
| [reply_bot_message](../../crates/ea-gateway/src/bot_conversations.rs#L1756) 传空目标，[send_bot_message](../../crates/ea-gateway/src/bot_conversations.rs#L1355) 按加入时间找其他成员。三方场景 QA 的答复曾发给 Dev | 引用的消息没有决定收件人 | 只用同一线程的原始发送者。保留无引用、显式指定目标的新消息 |
| [旧唯一键](../../crates/ea-gateway/src/bot_conversations.sql#L47) 包含会话 ID。相同 `_new` 请求生成两个线程 | 首次提交还没有会话 ID。[旧测试](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L1024) 又明确依赖同键换正文返回旧消息 | 首发在建会话前去重。已知线程分旧协议与严格协议，不能静默替换旧断言 |
| [watch_delivery_turn](../../crates/ea-gateway/src/bot_conversations.rs#L2050) 看到轮次完成即结算。实测投递已完成，实际运行因缺验证待复核 | [执行存储](../../crates/ea-gateway/src/execution_store.rs#L393) 独立检查工具证据且可能晚于广播 | 旧状态继续描述投递，新增最小执行与验收视图。禁止用模型文字提升状态 |
| 后台派发的子运行根 ID 与消息保存的根 ID 不同。诊断使用固定 UUID，未构造真实父运行 | [Run::child](../../crates/ea-llm/src/accounting.rs#L303) 无上下文即新建根。仅复制 UUID 也无法共享内存预算 | 新增可信归属，补真实父运行、无父来源和伪造来源测试。不得照抄未校验 ID |
| `max_fanout=1` 仍可向两个岗位入箱。[策略解析](../../crates/ea-gateway/src/bot_conversations.rs#L414) 读取两个限额，未见在消息入口执行分支及 Token 扣减 | [桌面表单](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx#L208) 保存时还会写回固定的 4 和 200000 | 先保护策略写入，再观测和强制限额。该诊断证明了入队行为，未实测 Token 超支 |

[旧协作指南 §7](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md#L224) 描述了部分目标。[Stage E 验收记录](STAGE_E_BOT_COLLAB_SHARED_ARTIFACTS_VALIDATION.md) 是历史结果。每批**实际改变行为时**，须在同一提交更新 [SYSTEM_DESIGN.md §2](SYSTEM_DESIGN.md#L11) 对应条目和被替代指南，补正反回归，遵循[开发规范](../../DEVELOPMENT_CONVENTIONS.md)。不要提前把待实施方案写成已生效规则。

### 1.2 数据来源与写入职责

| 事实 | 唯一写入点 | 别处允许保存的内容 |
|---|---|---|
| 原消息、接收目标、授权版本 | [消息事务](../../crates/ea-gateway/src/bot_conversations.rs#L1200) 写 `bot_messages`、`message_artifacts`、`shared_grants`、`bot_deliveries` | 其他表只引用 ID 和必要摘要 |
| 会话、目标、约束、任务计划 | [task_state](../../crates/ea-core/src/task_state.rs#L451)、[任务线程](../../crates/ea-gateway/src/task_routes.rs#L190) | 工作项引用已授权的输入版本，不复制私聊、用户记忆或路径 |
| 排队、执行、审批、结果 | [ExecutionStore](../../crates/ea-gateway/src/execution_store.rs#L260) 的 `task_runs`、`queue_entries`、`run_steps` 和 `approval_requests` | 汇总视图按关联读取，禁止新建第二个运行状态机 |
| 直接委派和回调 | [run_deliveries](../../crates/ea-gateway/src/run_deliveries.rs#L8) | 原父子约束、环检测、一次性消费保持生效 |
| 流程步骤和业务验证 | [工作流账本](../../crates/ea-gateway/src/workflow_host.rs#L1305)、[执行验证器](../../crates/ea-gateway/src/run_verifiers.rs#L202) | 协作层按所需条件汇总，保留每个步骤的失败和证据 |
| 新增的任务归属与资源占用 | 第二阶段的工作项、运行关联、操作与推理预留记录 | 客户端只读授权投影，禁止客户端自报执行者、消耗量、通过状态 |

各存储由[同一数据库路径](../../crates/ea-gateway/src/lib.rs#L217)打开，使用不同连接。需要原子性的改动传入同一个 `&Transaction`，禁止在持有写事务时再次获取另一存储的写锁、调用会重入锁的权限方法或等待网络、模型、会话创建。先准备外部信息，事务内用查询复核版本和权限，提交后再发失效信号。数据库忙或读取失败不能当成“未找到”。

## 2. 第一阶段 · 消息可靠性

### 2.1 1A 精确路由

1. 在 [bot_conversations.rs](../../crates/ea-gateway/src/bot_conversations.rs) 提取 `resolve_reply_destination_tx`。调用方包括 `send_bot_message`、`reply_bot_message` 和 [HTTP 发信](../../crates/ea-gateway/src/bot_conversations.rs#L2747)。入口先从真实会话、签名主体或受权内部事件派生发送者。拒绝路径与正文中冲突的会话 ID、相互矛盾的目标别名、空引用及新建线程携带跨线程引用。
2. 有引用时按 `conversation_id + message_id` 查询原消息及本次答复者对应的原投递，核对原始目标 Bot ID、原请求人或获准的服务委托链、部门、项目、成员有效期和 `visible_from_seq`。引用的深度从这条投递加一。禁止查不到时回退深度 1，禁止按最早加入成员或相同岗位的新 Bot 猜测。无引用时必须给出明确目标。
3. 原发件人为 Bot 时只认其稳定 ID。显式目标如存在也须解析为同一 ID。用真实的答复方向再次执行 `resolve_collab_policy`，复核活跃状态、可见性、可调用性、协作开关、服务触发许可、项目范围和每份附件的转交资格。归档目标保留原 ID 并进入现有 `needs_human_review` 分支，禁止同岗自动替补或给停用对象新授权。目标恢复时重新授权后才能投递。
4. 原发件人为员工时，答复保留在获准的原协作线程，关联原消息和真实员工，不发给某位 Team Bot，不转发到个人私聊，不自动写记忆。用原消息与答复的关系表示已答复，不建虚假 Bot 投递或 `bcw_` 会话。若涉及附件，先验证原受众可以接收，禁止顺带给整个部门扩权。无法证明受众则拒绝并提示人工处理。
5. 在 [BotMessageSendResult](../../crates/ea-core/src/bot_router.rs#L102) 增加可选 `destination_kind`。人类回信返回 `destination_kind=thread`、`status=persisted`，沿用无投递时的空字符串 `delivery_id` 和 `target_agent_id` 兼容旧返回类型，`target_job_code=human`。首发与重放返回相同目标类型。跳过空 Bot ID 的失效通知，按原受众刷新线程。调用端不得对空 ID 等待或重试。旧 Bot 回执字段及其含义不变。不要把 `reply` 建成反向阻塞委派。

[读取线程](../../crates/ea-gateway/src/bot_conversations.rs#L1782) 要与投递使用一致的可见范围。对 Bot 按成员可见起点与请求游标中较晚者读取。先确定可见消息 ID，再取对应附件、投递、计数和新投影。人类沿用已授权的部门和项目读取规则，私有运行明细另查运行所有权。线程访问权不能代替[共享版本读取权限](../../crates/ea-gateway/src/bot_conversations.rs#L889)。对无权知道是否存在的对象返回 404，已知范围内禁止的操作返回 403，引用与显式目标冲突返回 409，格式错误返回 400。错误路径不创建成员、授权、通知或计费记录。

### 2.2 1B 建会话前确定请求身份

**接口。** 保留 `POST /api/bot-conversations/{id}/messages` 和 `_new`。在 [HttpSendMessageReq](../../crates/ea-gateway/src/bot_conversations.rs#L2551) 增加可选 `request_version`，仅接受 1 或 2。缺省按旧协议，v2 必须传非空请求键，建议最多 256 字节。新客户端仅在服务端明确支持时发送新字段，旧端存在 `deny_unknown_fields`。收到超时、409 或已发送但结果未知时不能去掉新字段再试。旧工具的可见参数不变，由[工具适配器](../../crates/ea-core/src/tools/bot_collab.rs#L209)和服务端确定协议，模型无权选择降级。

[HTTP 入口](../../crates/ea-gateway/src/bot_conversations.rs#L2747) 目前允许 `_new` 携带已有 `conversation_id`。旧协议保留此别名，按已知线程处理。v2 明确拒绝这组组合。同步贯通 [BotMessageSendRequest](../../crates/ea-core/src/bot_router.rs#L79) 和 `BotMessageReplyRequest` 的内部协议标记与所有构造点。重放时以新请求和已存版本中较严格者校验，禁止用 v1 改写 v2 已登记请求的语义。

| 情况 | 处理 |
|---|---|
| 首发携带键，任一协议 | 首发名称空间查重。同键同请求在重启后也返回相同会话、消息、投递和序号，`deduplicated=true`。同键不同内容返回 409 |
| 已知线程，旧协议 | 保留原有同键返回旧回执语义，含首发后改用真实线程 ID 重试。仅在确认原主体与当前受众一致后返回。异内容记录兼容计数，不追加消息或附件 |
| 已知线程，v2 | 同键同摘要重放，异摘要返回 `request_key_conflict`。旧记录缺可信摘要且无法无歧义还原时返回冲突，禁止按当前最新文件猜测 |
| 旧端未给键 | 保留原发送能力，不宣称跨重试幂等。内部工具优先复用持久的逻辑调用 ID，不能用每次重生成的模型轮次 ID 或单独的正文摘要代替用户意图 |

在 [bot_conversations.sql](../../crates/ea-gateway/src/bot_conversations.sql) 增加下表。通过 [Departments::open](../../crates/ea-gateway/src/departments.rs#L27) 的现有迁移事务执行。保留原有线程内唯一索引，新增表同时服务于首发和线程内请求。

```sql
CREATE TABLE IF NOT EXISTS bot_message_requests (
    scope_key TEXT NOT NULL,
    request_key TEXT NOT NULL CHECK(length(request_key) > 0),
    request_digest TEXT NOT NULL,
    request_version INTEGER NOT NULL CHECK(request_version IN (1, 2)),
    message_id TEXT NOT NULL REFERENCES bot_messages(message_id) ON DELETE CASCADE,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY(scope_key, request_key)
);
CREATE INDEX IF NOT EXISTS bot_message_requests_by_message
    ON bot_message_requests(message_id);
```

- `scope_key` 用有版本的结构化元组生成，包含经验证的部门、可空项目、主体类型与 ID、真实发件人 ID、稳定来源范围及首发标识或确切线程 ID。稳定来源对工具取原始委托或会话，对无会话 HTTP 取固定的该主体 API 范围。目标、正文及协议版本不进入作用域，防止换目标或降级绕过冲突。首发成功在同一事务写入首发和新线程两个键，均指向同一消息。碰到旧索引命中不同主体，拒绝返回对方回执。
- `request_digest` 对带版本的规范 JSON 求摘要。纳入规范化的收件选择器、消息类型、正文、回复引用、业务引用、附件选择与顺序。保留正文语义和原始“取最新”选择，不把生成的 ID、时间或后来解析到的新版本加入摘要。首次解析后从服务端锁定版本及摘要。重试只读取原记录，撤权后拒绝披露，不能改发新版。
- 请求键统一首尾去空白后查写，旧数据包含空白时采用原值兼容查找。多条历史记录折叠到同一键则转冲突，不重写旧行。旧会话首条消息未记录是否来自首发 API，不能跨历史线程按键猜配。升级前的未知首发先由调用方核对，幂等承诺自新记录提交起生效。

**写入顺序。** `BEGIN IMMEDIATE` → 核对作用域及历史记录访问权 → 查键，命中直接结束 → 校验新发送的状态、权限、预算、引用和版本 → 原子写会话、消息、键、成员、锁定产物、授权、投递与计数 → 提交 → 发审计和失效信号。关闭或预算已满时仍允许有权主体查询既有回执，不允许新发。唯一冲突先整笔回滚再按原作用域读取。不得留下空线程、未对应消息的授权或多扣一次预算。

在 [BotRouterError](../../crates/ea-core/src/bot_router.rs#L230) 新增结构化冲突原因并同步 `to_tool_error_json`、`map_bot_err` 和所有匹配分支。保留旧错误字段，新增稳定原因码，不靠解析英文提示识别 409。工具错误须能被执行证据识别为失败。

### 2.3 1C 把投递绑定到唯一运行

**改动顺序。** 先修受理事务和恢复，再改读取与展示。保留 `bot_deliveries.status` 的投递语义。任何需要执行结果的调用方都必须看完成后的运行证据。

1. [drain_bot_deliveries_once](../../crates/ea-gateway/src/bot_conversations.rs#L2133) 在清理超限、续租、重新领件之前先对账。先查 `run_id`，旧数据再按原 `worker_session_id + caller_principal_id + delegation + bc_deliv_{delivery_id}` 查找，核对岗位、部门、项目、消息引用及原始输入。用 `Result<Option<_>>` 区分未找到与数据库失败。有唯一匹配则只补绑定，冲突或缺来源转人工。禁止先换工作会话再查重。
2. 在 [submit_inner_with_ids](../../crates/ea-gateway/src/team_bot_queue.rs#L717) 加内部受理上下文 `InboxAdmission`，传入投递 ID、工作会话 ID、租约代次、目标、消息 ID。与已有直接委派的 `Delegation` 区分，禁止从模型参数或 HTTP 反序列化。调整 [ExecutionStore::accept](../../crates/ea-gateway/src/execution_store.rs#L260) 的返回值为新建或命中及实际运行 ID。查重分支也要核对摘要、执行归属并尝试补绑定，重复时不得再放入内存队列。
3. 在受理的同一写事务中插入 `task_runs`、`queue_entries` 并更新投递。更新条件包括 `status='processing'`、租约未过期、代次一致、工作会话一致、目标仍有效、会话未关闭、`run_id` 为空或等于本次运行。影响行数必须为 1，否则全部回滚。删除[提交后尽力补写](../../crates/ea-gateway/src/bot_conversations.rs#L2485)。若已提交但内存入队失败，由原队列恢复程序处理，禁止收件箱重新提交。对非 Team Bot、`source_repo_cwd` 等绕开持久队列的路径显式分流，禁止受管委派静默降级直送。旧非持久记录仅展示可证实的投递事实。
4. [监听器](../../crates/ea-gateway/src/bot_conversations.rs#L2050) 收到完成、错误、丢事件、断开或超时均调用同一 `reconcile_delivery`。后台定期按游标批量扫描已绑定且未收敛的记录，覆盖错过广播、晚写终态、关闭后仍在途的运行。已绑定记录移出普通领件和超次数清扫，等待不增加 `attempts`。写投递时按投递 ID、运行 ID、当前投递状态、代次和运行修订号做条件更新。旧监听不得覆盖新事实。300 秒仅结束监听，[岗位的执行超时与澄清暂停](../../crates/ea-gateway/src/team_bot_queue.rs#L971)仍由原队列管理。
5. [启动入口](../../crates/ea-gateway/src/lib.rs#L304) 先完成执行存储恢复和旧关联核对，再允许首次领件。[ExecutionStore::open](../../crates/ea-gateway/src/execution_store.rs#L137) 已将部分中断运行转为待复核。尊重恢复后的状态，只有[原恢复流程](../../crates/ea-gateway/src/recovery.rs#L154)可按其条件恢复未启动队列。记录变化后发 `bot_conversations` 失效信号。不能依赖[运行结果通知](../../crates/ea-gateway/src/lib.rs#L1216)必然送给原用户，禁止为刷新视图再发一条聊天消息。

**统一对账函数。** 在网关新增 `bot_delivery_projection.rs`，输入可见消息、投递、[RunState](../../crates/ea-protocol/src/run.rs#L7)、修订号、按类型解析的执行证据及可选工作流结论。详情、重试、任务进度和后续的工作项依赖判断从同一函数取值。读取本身不写执行表。

| 持久事实 | 投递处理 | 验收展示与后续动作 |
|---|---|---|
| 尚未受理且能证明未启动 | 仍按原队列和有效期投递 | 要求交付时为 `pending`。仅可恢复的传输故障允许重投 |
| `accepted / queued / running / waiting_approval / waiting_input / waiting_child / verifying` | 保持在途。已有绑定只观察，不重新领取 | 显示真实阶段，禁止放行或重投 |
| `turn_finished=true`，执行为 `needs_review`，缺验证、工具报错或输出截断 | 可以是 `completed` | 显示“已处理，待复核”及原因。如 `missing_verification`。不得重跑 |
| `completed` 且当前所需证据齐全 | `completed` | 仅当版本、受众、独立验证及关联流程的必要条件全部满足才为 `passed` |
| `needs_review / partially_completed / recovery_required` 且轮次完成不明，关联冲突，旧证据损坏或状态未知 | 未结算投递转 `needs_human_review`，已确认投递保留 | `needs_review` 或 `unknown`，保留已有回执，禁止自动重做 |
| `failed / interrupted / cancelled / budget_exceeded` | 已受理失败或取消，显示原原因，禁止进入自动重投队列 | 明确失败显示 `failed`，外部结果未知优先提示核对，不能放行 |

纯通知无需业务验收，显示 `not_required`。问答用实际引用答复表示“已答复”。旧 `notice` 有行动型用法，缺少明确分类时显示“未确认”，不能凭种类推断工作已验收。工作流以[最终复核](../../crates/ea-gateway/src/workflow_host.rs#L1093)为额外条件。历史证据不够时保留旧状态并显示未知，禁止补造验证通过。

在 [BotDeliveryReceiptView](../../crates/ea-protocol/src/lib.rs#L2966) 追加可选的 `run_state`、`run_revision`、`verification_status`、`reason_code`、`can_retry`。旧结构反序列化有默认值，空值省略。1C 同步更新第 4 节的详情与 IPC 类型。管理员设置和任务汇总随第二阶段交付。例中允许看状态的员工收到以下字段，界面显示“QA 已处理，尚缺 v4 测试回执”。

```json
{"status":"completed","run_state":"needs_review","run_revision":4,
 "verification_status":"needs_review","reason_code":"missing_verification","can_retry":false}
```

只投影允许披露的字段，敏感原因映射到白名单，禁传原始 `result_json`、工作会话路径、令牌或私聊。无运行详情权时保留可见投递，省略受限字段，禁止通过错误详情泄露。列表先按允许访问的投递批量联查，避免每条消息查一次数据库。

**重试与关闭。** [retry_delivery_handler](../../crates/ea-gateway/src/bot_conversations.rs#L2852) 在事务内重新查询并复核实际操作权、目标、项目、有效期、上限和上述判定。只重排确未受理且可重试的原投递，递增代次，禁止无条件清零次数。失效、已超上限、已有业务运行或结果未知返回 409 与原因。归档情形须原目标恢复并核准。新需求另走显式新请求。[关闭线程](../../crates/ea-gateway/src/bot_conversations.rs#L2786) 禁止新派发，未启动项按原规则取消，已进行的外部动作继续核对。关闭不能作为撤回已执行操作的证明。

## 3. 第二阶段 · 可信任务归属、认领与预算

### 3.1 2A 把各入口绑定到同一业务请求

新增 `crates/ea-gateway/src/collaboration/`。由 `mod.rs` 定义网关内部的 `TrustedOrigin`、`CollabBinding` 和 `Admission`，`origin.rs` 解析来源，`work.rs` 负责依赖和认领，`effects.rs` 负责动作回执，`budget.rs` 负责预留与结算，`projection.rs` 组合只读进度。由 [GatewayState](../../crates/ea-gateway/src/lib.rs#L217) 注入，复用现有数据库。先让新请求写关联，校验还原结果，再把认领和限额接入。禁止增加一个轮询所有岗位并代替它们决策的模型。

**区分四类标识。**

| ID | 来源与生命周期 |
|---|---|
| `business_task_id / task_id` | 跨轮任务与执行侧原有引用，各自保留原语义。名称、提示词、工单号相同不自动合并 |
| `run_id / root_run_id` | 实际执行批次与推理追踪树。保留执行层 UUID 和已有的父子校验，恢复新建的批次仍可有新的 UUID |
| `collab_root_id` | 服务端为一次有明确受权来源的业务请求创建。包含原始请求人、部门、项目、有效期与修订号。不因转交、换 Bot、换会话、重启或获准恢复而重置 |
| `work_id` | 根内一项有明确验收条件的工作。可关联多个历史尝试、消息、产物和动作。一次只有一个有效执行人，追问或回复引用原工作 |

`TrustedOrigin` 由实际登录主体、工作会话、真实运行或已授权的触发记录生成。先查父运行的持久绑定，再核对请求人、工作区、部门、可空项目、目标资格、租约和修订。无父且合法的新来源可创建有限独立根。声称有父但找不到、过期或越权时拒绝，禁止借“新根”绕过旧预算。根的来源键用服务端规范元组生成，包含主体、作用域、来源种类及稳定事件 ID，禁止按会话标题合并。普通用户新输入只有经现有任务续接逻辑确认才复用归属。

| 入口与修改点 | 如何写入和恢复 |
|---|---|
| [直接委派](../../crates/ea-gateway/src/bot_router_impl.rs#L342) → [Delegation::bind](../../crates/ea-gateway/src/run_deliveries.rs#L59) | 从活跃的 `Run::current().context.run_id` 获取真实父。复用 `check_edge` 预检及事务内二次校验、一次性回调。保留同部门、非项目、非群聊、非自己、禁止抢占与独立 QA 校验。子项在 `accept` 同事务绑定，回调引用既有工作，不再开一个分支 |
| [协作工具](../../crates/ea-core/src/tools/bot_collab.rs#L254) → 消息事务 → [后台收件](../../crates/ea-gateway/src/bot_conversations.rs#L2460) | 工具上下文提供实际发送运行，模型的任务 ID 仅为提示。发送时逐条消息固化可信来源、工作项和输入修订。后台从消息恢复，核对原请求仍有效。异步发布人可已正常结束，取消、撤权或失效须拦截。禁止整条线程自动共用第一位员工的归属。HTTP 首发用 1B 去重后的受理事实，无键则用本次持久消息 ID |
| [发布流程与恢复](../../crates/ea-gateway/src/workflow_host.rs#L1138) → [步骤](../../crates/ea-gateway/src/workflow_host.rs#L743) | 用首次流程执行记录或受信父请求建根，保存定义及版本、稳定原流程 ID、步骤键和输入摘要。现有串行步骤顺序保持，恢复按原父链复用归属与已验证回执。恢复人和原请求人分开记，重新核权，不能以管理员身份接管旧私有输入。定义、输入或验收版本改变不能复用旧成功 |
| [部门例程](../../crates/ea-gateway/src/lib.rs#L2314)、[群组点名](../../crates/ea-gateway/src/group_room.rs#L1101)、[本地子智能体](../../crates/ea-core/src/tools/enterprise.rs#L917) | 例程按受权绑定及 `routine_id + schedule_key` 去重。群聊仅对已有受权派发记账并保持点名上限。本地子智能体只继承受信计量上下文，沿用隔离和工具限制。这三个入口都不能凭根 ID 获得新写权限 |

[Run::child](../../crates/ea-llm/src/accounting.rs#L303) 与[流程构造步骤 Run](../../crates/ea-gateway/src/workflow_host.rs#L837) 增加显式恢复计量上下文的构造路径。真实执行父存在时继承经核验的执行根。独立 HTTP 和流程使用自身合法的追踪根。跨执行树合计用持久业务根，不伪造 `task_runs` 父行，不往 [run_links](../../crates/ea-gateway/src/execution.sql#L68) 塞新关系。尤其不得放宽[桌面单跳来源校验](../../crates/ea-gateway/src/desktop_origin.rs#L85)。关联过的普通消息、群聊、二次转委派和流程标签都不能据此操作桌面。

在 [task_state.rs](../../crates/ea-core/src/task_state.rs#L451) 为协作发送和回复补充有界、可缺省的根、工作、投递与版本引用。仅处理网关已确认的成功结果。续跑、摘要压缩或模型切换后按权限重查。保留[显式交接](../../crates/ea-core/src/task_state.rs#L562)范围，工具返回和协作正文仍为不可信输入，禁止写入长期教学记忆。

### 3.2 2B 工作项与唯一负责人

以下是新增 `collaboration/schema.sql` 的核心约束，供 2A 起使用。工作状态仅表示分配与依赖，运行状态从 1C 读取。根上保留一个代表原始请求的顶层工作项，统一处理首层分支。所有时间用 UTC 毫秒，计数非负，写入时检查整数溢出。

```sql
CREATE TABLE IF NOT EXISTS collab_roots (
    root_id TEXT PRIMARY KEY,
    origin_key TEXT NOT NULL UNIQUE,
    requester_id TEXT NOT NULL,
    department_id TEXT NOT NULL,
    project_id TEXT,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    deadline_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('active','held','closed')),
    policy_json TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS collab_work_items (
    work_id TEXT PRIMARY KEY,
    root_id TEXT NOT NULL REFERENCES collab_roots(root_id),
    parent_id TEXT,
    intent_key TEXT NOT NULL,
    input_digest TEXT NOT NULL,
    acceptance_json TEXT NOT NULL,
    eligibility_json TEXT NOT NULL,
    root_revision INTEGER NOT NULL,
    version INTEGER NOT NULL DEFAULT 1 CHECK(version > 0),
    state TEXT NOT NULL CHECK(state IN
        ('blocked','ready','assigned','review','satisfied','cancelled')),
    owner_agent_id TEXT,
    owner_epoch INTEGER NOT NULL DEFAULT 0 CHECK(owner_epoch >= 0),
    active_run_id TEXT UNIQUE REFERENCES task_runs(run_id),
    UNIQUE(root_id, work_id),
    UNIQUE(root_id, intent_key),
    FOREIGN KEY(root_id, parent_id) REFERENCES collab_work_items(root_id, work_id),
    CHECK(parent_id IS NULL OR parent_id <> work_id),
    CHECK((state='assigned' AND owner_agent_id IS NOT NULL AND active_run_id IS NOT NULL)
       OR (state<>'assigned' AND owner_agent_id IS NULL AND active_run_id IS NULL))
);
CREATE UNIQUE INDEX IF NOT EXISTS collab_one_top
    ON collab_work_items(root_id) WHERE parent_id IS NULL;
CREATE INDEX IF NOT EXISTS collab_ready
    ON collab_work_items(root_id, state, parent_id);
CREATE TABLE IF NOT EXISTS collab_dependencies (
    root_id TEXT NOT NULL, work_id TEXT NOT NULL, requires_id TEXT NOT NULL,
    PRIMARY KEY(root_id, work_id, requires_id),
    FOREIGN KEY(root_id, work_id) REFERENCES collab_work_items(root_id, work_id),
    FOREIGN KEY(root_id, requires_id) REFERENCES collab_work_items(root_id, work_id),
    CHECK(work_id <> requires_id)
);
CREATE INDEX IF NOT EXISTS collab_unblock
    ON collab_dependencies(root_id, requires_id);
CREATE TABLE IF NOT EXISTS collab_work_runs (
    run_id TEXT PRIMARY KEY REFERENCES task_runs(run_id),
    work_id TEXT NOT NULL REFERENCES collab_work_items(work_id),
    root_revision INTEGER NOT NULL, owner_epoch INTEGER NOT NULL,
    role TEXT NOT NULL CHECK(role IN ('origin','executor','discussion','callback')),
    bound_at_ms INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS collab_one_executor_per_epoch
    ON collab_work_runs(work_id, owner_epoch) WHERE role='executor';
```

与核心表同时交付的关系如下。跨表的一致性由相应事务检查，历史关联追加保存，禁止依靠覆盖当前负责人丢掉旧运行。

| 新增表与键 | 内容与唯一写入点 |
|---|---|
| `collab_work_sources(source_kind, source_key)` 联合主键，按 `work_id` 建反向索引 | 绑定工作 ID、根修订、输入摘要与原始授权记录引用。来源分消息、直接委派、流程运行、步骤、例程。首次来源写入与原记录创建同事务，冲突须核对原归属。恢复批次有新来源键但可引用同一工作 |
| `collab_operations(operation_key)` | 工作、根修订、输入及范围摘要、资源键、负责人代次、审批 ID、外部幂等键、状态、外部回执引用、更新时间。按资源键为 `reserved / in_flight / unknown` 建部分唯一索引，限制同一资源的排他写 |
| `collab_operation_events(operation_key, event_key)` | 追加历史尝试、回执摘要、实际操作者、代次和时间。相同事件只收一次，同键异内容报警并待核对 |
| `collab_budget_events` 与 `collab_model_attempts` | 见 2C。以持久事实恢复占用。禁止仅依赖进程内计数器 |

**如何认领。**

1. 只有受信的原始任务分解、定向委派或已批准的流程步骤能建工作项。显式传递同一受权意图引用才跨入口复用。没有此引用的两条相似消息不得合并。意图键不随 Bot、运行或尝试改变。输入改版先冻结旧版，再按新修订创建替代项。重复来源先返回原记录，禁止再派发。纯讨论可以引用原工作但没有动作资格。
2. 定向任务的候选只有原指定 Bot。共享任务仅对原委托显式允许的岗位集合开放，未指定集合则保持定向。新增内部 `list_ready_for`、`try_assign_tx`、`settle_work_tx` 和 `hold_root_tx`。在现有调度循环空闲时按有效候选、顺序及分页读取，事务外预备会话。**针对本地开源中量级模型（防超时并发重抢），单次 `owner_epoch` 仅由网关确定性推送给 1 名有效候选，严禁同时唤醒多名候选竞争同一待办。** 没有受权候选则显示待人工分配。禁止模型任意扫描全司待办，禁止抢占其他岗位的私有收件箱。
3. 添加依赖时同事务用递归查询拒绝自环、跨根和间接环，包含父等待子、子反等父的情况。前置项未全部达到同版本 `satisfied` 则保持 `blocked`，不占岗位槽。出现失败、撤权或需复核时显示阻塞原因。仅由服务端按验收条件解锁，禁止“轮次完成”解锁。
4. 持有 `BEGIN IMMEDIATE`，复核根、版本、资格、依赖、产物授权、预算、已有动作及截止时间。在 `accept` 事务写入运行和队列，用 `WHERE work_id=? AND version=? AND state='ready' AND root_revision=?` 条件更新为 `assigned`，同时设负责人和运行、递增版本与代次，再插入历史关联。影响行数不为 1 则整笔回滚，负方返回已认领的授权摘要或 409，禁止第二次调用模型。定向消息已在入箱时占用分支，此处复用。
5. [执行队列 claim](../../crates/ea-gateway/src/execution_store.rs#L309) 再核对工作归属，执行租约继续使用 `queue_entries`。排队时不能因尚无执行租约被第二人抢走。讨论和回调的运行只记关联。工作完成时按工作版本、执行人、运行与代次条件清空当前绑定，按 1C 的业务结论转 `satisfied / review / cancelled`。工作项汇总不覆盖原始运行。定时对账重复执行也只能结算一次。
6. 换岗先停止旧运行、撤销旧审批，核对外部回执。确认未执行且作用域仍有效才允许重新分配，保留意图、动作键和历史，更新候选和代次。确认成功只引用旧回执，未知留在 `review`。租约超时或岗位离线本身不构成换人重做的依据。

#### 3.2.1 动作、审批和用户叫停

[task_action_receipts](../../crates/ea-gateway/src/execution.sql#L135) 仍负责会话内防重。在 [session.rs 的工具派发](../../crates/ea-core/src/session.rs#L2534) 保留 `progress.begin` 与 `persist("dispatch")`，通过 [SessionInputFeed](../../crates/ea-core/src/session.rs#L104) 的网关实现扩展受管动作预留。复用 [record_segment](../../crates/ea-gateway/src/continuous_chat.rs#L161) 的代次检查，将内部 `EffectPermit` 传至实际工具适配器。可写的协作入口必须逐一登记适配器，不能靠工具名黑名单推断安全。未接入回执且可能修改外部系统的工具，先限制受管工作仅能只读或转人工。既有普通会话沿用原边界。

- **动作键**由原始受权意图、稳定逻辑步骤、操作类型、目标业务对象、已锁定输入版本与影响范围摘要生成。禁止加入当前执行人、会话、尝试次数、审批 ID 或恢复批次。只修改分工不改变键。真正的新意图分配新键，不能因文本相似复用外部结果。**资源键**按实际租户、服务账户、仓库与目标引用或外部对象生成。同一物理对象跨请求人、根和 Bot 仍互斥。
- **发出前**检查有效认领、工作修订、最新直接输入、审批范围与调用权限，原子记为 `reserved`。从[运行审批](../../crates/ea-gateway/src/run_approvals.rs#L104)复用一次性消费，核对动作、范围、基线、过期时间和代次。与最后一次条件检查共同提交 `in_flight`，成功者才可调用。若适配器与审批使用不同事务，先持久登记待发动作，再在同一数据库事务消费审批和确认发送资格。等待审批期间不持有 SQLite 锁、桌面席位或项目写锁。
- **发出后**传递下游支持的稳定幂等键。确认成功变为 `confirmed`，以回执引用关联[连接器](../../crates/ea-gateway/src/identities.rs#L618)、原动作记录与流程步骤。确认无效果记为 `no_effect`，重试仍须重新授权。超时、断流、进程崩溃或结果冲突记为 `unknown`，保留对该资源的写入限制，允许只读核对。晚到回执可追加历史并核对同一动作，旧代次不能完成当前工作或使新版验收通过。不能保证下游恰好执行一次，无法查询且无幂等能力时由人工确认。
- **资源调度**复用[桌面租约](../../crates/ea-gateway/src/desktop_scheduler.rs#L182)、[项目发布锁与基线检查](../../crates/ea-gateway/src/project_workspace.rs#L679)、[GitRelay](../../crates/ea-sandbox/src/git_relay.rs) 的保护分支与删除限制。按固定资源顺序获取多重锁，出错逆序释放。数据库中的未决动作保留。桌面接管、审批撤回和 Git 基线变化均不能靠新工作 ID 绕过。
- **用户修订**在 [record_session_input](../../crates/ea-gateway/src/execution_store.rs#L552) 完成输入判重后，与新输入同事务更新受影响根的修订号并冻结受影响工作。重复输入、被拒输入和其他任务的消息不得重复冻结或推进版本。自然语言范围未判清时先暂停该请求的外部写入，按现有澄清路径确认。重新校验待办、未消费审批及子项，唤醒在等输入的原用户入口。Bot 转述无权解除冻结。输入提交若早于最终发送许可，旧许可必须失败。许可先提交时视作可能已发出，优先尝试取消并核对，禁止向用户承诺外部已撤销。

**演练例。** QA 对 v3 的通过回执仅对应 v3。Dev 提交 v4，旧记录留档，发布依赖改指 v4。SRE 收到用户暂停指令后，即使旧审批回调和 QA 报告晚到，也只能显示历史结果。若发布请求已发送而进程退出，新负责人先按原操作键查询发布系统，确认发布过就只补回执。恢复发布需要员工明确授权及当前版本验证。

### 3.3 2C 分支、交互次数与推理预算

先上线策略防覆盖和观测，再按根启用强制执行。设计选择是以**生成 Token** 为第一版 `max_tokens_per_task` 的执行口径，包含压缩、子项和已发生的重试输出。输入、缓存、图片和不明用量分别记录，不把它们混入生成额度或用作财务账单。管理页须标明单位和适用范围，强制前用部署模型的真实用量字段核对。

| 约束 | 计数和动作 |
|---|---|
| 路由策略 | 保留[现有解析顺序](../../crates/ea-gateway/src/bot_conversations.rs#L438)，精确岗位对 → 来源与通配 → 通配与目标 → 双通配 → 默认。缺省轮次 16、深度 6、分支 4、生成额度 200000。角色码去空白并按当前规则忽略大小写，迁移遇到大小写冲突先报出，禁止任取一条 |
| 根任务总量 | 根创建时固化部门双通配或默认上限，保留已命中的更严约束和策略版本。新增可选部署项 `max_active_work_items_per_root`：**本地单槽推理池（`inference.max_in_flight = 1`）下纯推理分支初值设为 `1`（仅允许 `3C` 含重工具 I/O 的门禁步骤重叠至 `2`），多槽本地池按 `min(4, max_in_flight)` 取值**，作用于全树未结束的分支。父级、根级、工作流及部署限制必须分别满足。策略收紧对后续受理和实际调用立即生效，放宽只对新根生效。拒绝的请求不能反向改写已有根 |
| `max_fanout` | 对同一父工作项按不同子工作计数，定向委派在入箱或直接受理前占用。共享候选在变为可派发时占用，未满足依赖的计划不占。包括排队、执行、等待审批和未决外部效果。跨目标、跨线程与跨入口合计。释放以明确结算为准，重试或转交不多占。无容量时新委派整笔拒绝，已有计划保持阻塞并标明原因 |
| `max_turns_per_task / max_depth` | 保留现有会话轮次和引用深度，另按根合计真实互动与工作树深度。原始请求为第 0 层，委派加一。每条新消息计一次，同源转为运行不再计。直接委派或流程新步骤算一次。回复、问题和结果不占新工作分支，仍计消息次数，超限保留待处理结果并转人工。取消、只读查账、已有回执结算不消耗新额度 |
| 各路径已有上限 | 保留直接委派[环、深度、累计子项数](../../crates/ea-gateway/src/run_deliveries.rs#L8)、流程 [max_agent_calls](../../crates/ea-gateway/src/workflow_host.rs#L1242)、[Run 内存预算](../../crates/ea-llm/src/accounting.rs#L344) 和[物理推理池](../../deploy/enterprise.example.toml#L21)。示例的 `max_in_flight=1` 限制实际并发，`max_subagents_per_task=1` 仍在原路径生效，不能拿它限制所有串行流程的总步骤数 |

**分支和计量事务。** 给 `collab_budget_events` 设置 `(root_id, metric, event_key)` 主键，记录父工作、工作、增量、策略版本和时间。预留、释放使用对应工作和占用批次的不同稳定事件键。以唯一占用记录的未释放集合算分支，禁止靠无条件减一释放。新消息的去重先于计数。分支不足的直接阻塞委派立即返回原因，禁止占着父岗位等待自己释放容量。工作流主机保持串行。

给 `collab_model_attempts` 设置 `(call_id, attempt_no)` 主键，含根、运行、用途、申请上限、实际生成量、**思考推理量（`reasoning_tokens`，适配本地开源推理模型的 `reasoning_content`）、本地推理池排队耗时（`pool_wait_ms`）**、输入量、缓存量、状态、供应商回执摘要和更新时间。按 `(root_id, state)` 建索引。状态为 `reserved / sent / settled / released / unknown`。重启后能从该表重算，不重复累加工作流的 `tokens_used` 或现有统计。每次授权在同一写事务检查下式，按整型安全加法计算。

```text
已结算生成量 + reserved、sent、unknown 的预留上限之和 + 本次申请上限 ≤ 当前有效上限
```

1. 在 `ea-llm` 定义可注入的 `CollabMeter` 接口，网关提供 SQLite 实现，通过运行上下文向子调用、压缩和恢复传递。保持依赖方向。未加入试点的普通运行使用原路径。已受管但上下文缺失或计量库不可用时，强制模式拒绝调用，禁止退化成无预算请求。
2. 从 [metered](../../crates/ea-llm/src/lib.rs#L31) 和 [measure](../../crates/ea-llm/src/accounting.rs#L571) 沿用每次逻辑调用的 UUID。在[调度器](../../crates/ea-llm/src/scheduler.rs#L320) 完成窗口裁剪、物理许可和原单次预算裁剪后预留首次尝试。额度不足返回 `budget_exceeded` 并释放未使用的许可，不能先请求再检查。保持原单次、分段、压缩限制。
3. [供应商发送点](../../crates/ea-llm/src/openai_compat.rs#L471) 在网络调用前将首次预留转为 `sent`。重试、图片降级重发等每次真实发送必须有新的尝试号并先预留，不能对同一尝试在调度器和 HTTP 层各扣一次。所有供应商以及测试替身都通过同一接口，未支持的供应商不能进入强制名单。
4. 成功按权威累计用量结算一次并释放差额，重复流式累计帧不得逐帧相加。明确未发送释放。发送后缺最终用量、崩溃或取消保留全部预留转 `unknown`，只读查询或有审计的人工核对后再结算。实际值超出申请须如实记录、暂停新调用并告警。异步取消不依赖 `Drop` 内等待，启动及周期任务扫描遗留，无法证明未发送时保守保留。模型返回处理与预算结算失败分别记录，不能因此重调模型。

例如上限 1000、已结算 600，QA 和 SRE 同时各申请 300，最多一个可发出。QA 实用 80 时新余量 320，重放它的结算仍为 320。若只有断流且最终用量未知，余量为 100，SRE 申请 300 继续被拒。用同一组数据覆盖多连接竞争和进程恢复。

## 4. 升级、桌面兼容与回退

### 4.1 协议和界面

在 [GET /api/capabilities](../../crates/ea-gateway/src/lib.rs#L3126) 的 `protocol_features` 按批次增报 `bot_message_requests_v2`、`bot_delivery_projection_v1`、`collab_work_v1`、`collab_policy_revision_v1`。不提高全局最低版本，不重用既有协议版本号表示功能开关。功能可用性和资源权限分别判断。[full-v1、full-v2、full-v3](../../crates/ea-core/src/session.rs#L1157) 的旧版静态工具定义、静态提示词与快照保持字节一致。新状态通过动态查询或受信上下文传递。

| 层次 | 文件与实现要求 |
|---|---|
| 类型与 IPC | [ea-types.ts](../../apps/desktop/src/shared/ea-types.ts#L2044)、[桌面契约](../../apps/desktop/src/shared/desktop-contracts/bots.ts#L716)、[主进程](../../apps/desktop/src/main/ipc-handlers/bots.ts#L694) 同步可选回执和策略版本。现有桌面契约有详情和重试，未提供通用发信入口。1B 先以 HTTP 和工具测试，不为验证协议新建发送界面 |
| 应用状态 | [app-runtime](../../apps/desktop/src/renderer/app-runtime/index.ts#L2644) 复用现有失效刷新。用账号、部门、项目、会话、线程和请求序号隔离缓存。迟到响应不得覆盖新修订。退出、切账号、撤权和 403/404 清除对应缓存，重连从权威接口重读 |
| 协作详情与任务进度 | [bot-details-pane](../../apps/desktop/src/renderer/views/bot-details-pane.tsx#L1753) 按消息展示收件人、投递、执行与验收，判定 `can_retry===true` 才提供“重新投递”。[任务视图](../../crates/ea-gateway/src/task_routes.rs#L86) 显式传入查看主体，在 [AgentTaskView](../../crates/ea-protocol/src/lib.rs#L1914) 和[桌面类型](../../apps/desktop/src/shared/ea-types.ts#L642) 追加可选 `collaboration`，只给授权用户返回工作 ID、负责人显示名、阻塞原因、输入版本和验收摘要。必要时显示“有受限步骤”，禁止泄露隐私操作、不可见成员数或内部路径 |
| 策略管理 | [admin-console-panel](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx#L208) 去掉两个固定值。选择已有来源与目标时回填所有字段。新建才用默认值。[保存](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx#L2415) 前验证整数、最小值、有效范围和加载状态。标明命中规则、单位、观测或强制，区分保存成功与策略冲突 |
| 文案 | [zh-CN](../../apps/desktop/src/shared/i18n/locales/zh-CN.ts)、[en-US](../../apps/desktop/src/shared/i18n/locales/en-US.ts)、[ja-JP](../../apps/desktop/src/shared/i18n/locales/ja-JP.ts) 同步状态、原因、无权、冲突、预算插值及辅助文本。未知原因用本地化通用文案，禁止直接展示内部错误 |

**策略版本。** 保留 [GET / PUT /api/departments/{dept}/collab-policies](../../crates/ea-gateway/src/bot_conversations.rs#L2912) 的数组响应和局部更新语义。新增部门级 `collab_policy_revisions(department_id PRIMARY KEY, revision)`。GET 同一读事务取列表与版本，返回强 ETag，包括空列表。新端经主进程传递版本，PUT 带 `If-Match`。同一写事务检查部门管理权、版本、全部条目和大小写归一后的重复键，整批成功递增一次并回传版本。版本过期返回 412，保留草稿并刷新。沿用最小值 1 轮、0 深度、1 分支、1000 生成 Token，服务端还须拒绝溢出和非法类型。禁止把墙钟毫秒当并发版本。

| 组合 | 兼容约定 |
|---|---|
| 旧端 → 新网关 | 保留旧响应字段和已知线程旧幂等。无版本策略请求可新增规则、原值保存或更新其他字段。已有规则的分支或生成额度若会被无版本请求改变，整批 409 `policy_revision_required`，禁止猜测管理员意图。需要调整这两项的旧 API 脚本先 GET 再带版本更新 |
| 新端 → 旧网关 | 能力缺失时不发送新字段，不承诺首发去重。仅展示旧状态并标注验收未知，隐藏无可靠判定的重投。策略页只读，避免旧网关默默忽略并发条件 |
| 新端 → 新网关 | v2 首发，详情按能力显示。409 不自动改键、降级或重新派发，412 不自动覆盖。未知新增状态保守处理 |
| 历史线程与旧工作流 | 原 ID 保持可读，已有回执继续核对。可确定的唯一运行做有限补关联。没有原始授权、锁定输入或确定执行结果的记录不自动认领、不倒扣新预算 |

### 4.2 迁移与灰度

1. **升级前**备份一致性数据库及相关工作流、共享产物引用，保留旧二进制和恢复演练记录。盘点未结算投递、重复键、大小写冲突、失效成员和不确定动作。所有写入者必须完成升级才开放新模式，禁止新旧网关对同一库并行写入。
2. **启动迁移**在 [Departments::open](../../crates/ea-gateway/src/departments.rs#L27) 追加 1B 表和策略版本表，保留旧版 `shared_entries` 拆表迁移使用的建表片段。待 [WorkflowStore](../../crates/ea-gateway/src/workflow_host.rs#L89) 与 [ExecutionStore](../../crates/ea-gateway/src/execution_store.rs#L137) 初始化后，网关启动后台任务前单独执行协作迁移事务。记录独立迁移版本，启用外键，检查 `foreign_key_check` 和索引。失败回滚并阻止新写入，重启可重入。大库对账按主键分页、持久进度和条件更新，禁止在一次事务扫描和重写全表。
3. **第一阶段**先发布服务端事务、只读投影和能力位，再发布桌面。路由纠错、拒绝越权和禁止重做始终生效。对比新旧投递结果，只允许展示口径变化。旧客户端仍可读 `completed`，任何有放行权的服务端消费者都必须改查 1C。
4. **第二阶段**在 [DaemonConfig](../../crates/ea-protocol/src/lib.rs#L230) 和部署示例新增带默认值的 `[collaboration]` 配置，按部门启用 `work_enabled` 和 `budget_mode=off|observe|enforce`。初始关闭新工作分配。先做来源影子关联，再在测试部门启用受管认领。预算观测只记本应拒绝的请求，不能放宽已有权限、队列与审批。首次接入强制的根从创建开始计量，已有根不得中途清空额度重建。进入试点前完成旧端策略防覆盖和供应商计量核对。
5. **回退**先停新认领与新外部写，等待已受理项收敛，核对未知结果和占用。可独立关闭新增展示、暂停新根或把新根切回观测。旧受管根继续原约束或冻结，禁止切换入口绕过。保留请求键、动作、租约代次、审批和预留表。旧二进制无法识别未决动作时只允许只读或隔离恢复。禁止删除新表、清空租约或直接恢复旧快照后重新派单。
6. **监控**按部门和入口记录路由拒绝、幂等重放与冲突、已受理未绑定、状态收敛延迟、重复认领拦截、待核对动作及最长等待、预算拒绝或模拟拒绝、用量差额。指标标签使用有限枚举，不放正文、请求键、文件内容或用户标识。审计事件按受限 ID 关联。错误路由、越权、重复外部写、误放行、强制模式超发任一出现即停止扩围，保留原始证据。

## 5. 回归矩阵和验收

### 5.1 夹具与验证方法

复用 [Stage E 夹具](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L291) 的临时部门、真实签名 HTTP 请求、SQLite、模拟流式模型。在 Dev、QA 之外增加一个 SRE、另一名员工、不同项目和独立部门。加入可记录幂等键的模拟外部写服务。每个用例断言接口结果、持久行、授权与预算增量、模型和外部调用次数。并发使用屏障和两个独立连接，故障点显式阻塞或注入错误，测试时间由可控时钟推进。Tokio 暂停时间不改变 `now_ms()`，要同步注入墙钟或设置测试数据库租约。重启用同一数据目录重建网关，至少重复恢复一次。

下表现有测试均位于 [crates/ea-gateway/tests](../../crates/ea-gateway/tests/)。建议新增 `bot_delivery_reconciliation.rs`、`collab_work_admission.rs`、`collab_effect_recovery.rs`、`collab_budget.rs` 和 `collab_migration.rs`。首次提交对应批次时同步加入。可在网关内部单测用私有函数注入故障，不要为测试开放生产管理路由。

### 5.2 第一阶段

| 编号 | 输入或故障点 | 必须得到的结果 |
|---|---|---|
| 1A-01 | Dev 先联系 QA、SRE，随后 SRE 问 QA，QA 引用 SRE。改变加入顺序再跑，分别经工具和 HTTP | 只有 SRE 一条对应投递，深度等于被引用边加一。Dev 无额外唤醒，回复不走阻塞回调 |
| 1A-02 | 引用其他线程、非收件人抢答、成员加入前消息、目标别名冲突、撤权、跨项目、伪造服务身份 | 分别断言 400/403/404/409 或对应工具原因。新消息、成员、授权、预算、模型调用均为零，详情不泄露旧附件 |
| 1A-03 | 员工发信、QA 回复，另测原发件 Bot 归档后由同岗新人替补 | 人类只见原线程答复，无虚假投递。归档原 Bot 转人工，新人零授权。原 Bot 恢复后按资格重投一次 |
| 1B-01 | 两个同时的 `_new`，提交后丢响应，重启再重试，改用已返回的线程 ID 重试 | 一个线程、一条消息、一个目标投递、两条键映射、一个序号和一份预算。原版本未漂移，失败事务无孤儿行 |
| 1B-02 | 同键更换正文、目标、种类、引用、附件或业务字段。覆盖 v1 已知线程、v2、无键、空白和历史冲突 | 保留[旧同键断言](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L1024)，带键新首发和严格协议异内容 409。不同主体、项目互不读回执，撤权后无法重放 |
| 1B-03 | 首次选“最新”命中 v3，发布 v4 后重试，再撤销 v3。关闭线程或耗尽预算后重读 | 有权时仍指 v3，不产生新转交。撤销后不泄露旧内容、不变更为 v4，禁止凭旧键再次发信 |
| 1B-04 | 旧端用 `_new` 加已有线程 ID，v2 尝试同一组合，再用旧客户端重放已登记 v2 键并更换正文 | 旧别名命中原线程，v2 非法组合返回 400。降级重放异内容返回 409。没有新线程、投递、授权或额度消耗 |
| 1C-01 | 模型仅回复收到，先广播后提交、先提交后广播、广播丢失，分别在线和重启读 | 收敛为已处理、`needs_review`、`missing_verification`，禁止重投。另测真实证据通过、工具报错、截断、损坏历史 JSON 和仅声明 QA 成功 |
| 1C-02 | 队列和审批跨过 300 秒，等待子项、等待输入、验证、广播滞后、监听断开 | 存活运行 ID 和尝试次数不变，不进失败箱。重启服从执行存储恢复结论，晚到旧代次不能覆盖新状态 |
| 1C-03 | 受理事务提交前退出、提交后内存入队前退出、旧版缺绑定、数据库忙、多个可疑匹配、清理与认领并发 | 回滚后可正常首次受理。已受理至多一个运行和队列行。唯一旧记录可补链，未知或失败不能按无运行重送 |
| 1C-04 | 关闭、过期、人工重试并发，对已失败运行、原目标恢复、纯传输失败分别操作 | 仅可重投者进入一次队列，超上限不清零。关闭后无新派单，已执行外部动作仍可查账 |

保留 `bot_conversations_shared_artifacts` 的原四轮、忙碌、重启、无默认员工回退、项目隔离、版本路径与撤销场景。继续跑 `durable_run_recovery`、`team_bot_busy_delivery_e2e`、`leader_dispatch` 和 `workflow_gateway_host`，尤其保留[流程声明成功但证据不足](../../crates/ea-gateway/tests/workflow_gateway_host.rs#L754)的负例。

### 5.3 第二阶段

| 编号 | 输入或故障点 | 必须得到的结果 |
|---|---|---|
| 2A-01 | 有真实父行及有效租约的 Dev 分别发直接委派、异步消息和受权流程步骤。后台无当前 Run，随后恢复流程 | 同一授权意图只有一个业务根，实际运行可反查。直接委派一次回调，工作流恢复不重置额度。空父合法首发有独立有限根 |
| 2A-02 | 伪造 UUID、其他员工同标题、跨部门或项目、旧群聊消息、管理员恢复他人流程、例程重入、二跳桌面来源 | 无越权关联或新操作能力。未授权恢复被拒，授权恢复保留实际操作者。例程同周期只建一根，私聊及记忆无污染 |
| 2B-01 | 两个候选同时认领，或同意图经两条路径竞争。分别模拟队列繁忙、抢占、租约过期和旧回调晚到 | 一个有效执行人、一个执行尝试、一个分支、一次受理。不同意图操作同一资源仍互斥，未获授权候选看不到工作 |
| 2B-02 | 自环、跨根依赖、间接环、前置失败，v3 已验证后换 v4。旧版报告和旧审批迟到 | 不形成环，不占等待岗位。v4 无证据时下游零执行。修订后的全部前置满足才放行一次 |
| 2B-03 | 在预留前、审批后、发送前、发送后回执落库前、确认后分别崩溃。换人重试、重复回执、同键异结果 | 已知未发送重新授权，结果未知先核对。确认后不重复外部写。唯一事件只结算一次，冲突留审计。新需求新键 |
| 2B-04 | 用户暂停与最终发送许可并发，撤销审批、岗位停用、桌面人工接管、Git 基线改变或受保护引用 | 指令先提交则旧动作零发送，许可先提交则进入核对。原权限边界全部有效，不因领导、审批或根 ID 绕过 |
| 2C-01 | 分支上限 1，QA 与 SRE 同时入箱，跨线程、跨父、直接委派和流程交叉。随后答复、重试、取消和释放 | 同父至多一项获准，全树不超根上限。未获准无孤儿投递。回复不占新分支，重复释放不增加容量，串行既有流程可完成 |
| 2C-02 | 精确、两方向通配、双通配，边界轮次与深度，策略收紧、放宽、服务触发关闭 | 命中现有优先级，明确拒绝原因，拒绝不扣费。原深度、群聊和工作流限制仍生效，原始已获准工作写前复查 |
| 2C-03 | 重放 1000/600/300 数例，再测压缩、HTTP 重试、图片降级、重复流式用量、无用量、取消、重启、计量库不可用 | 预留不超发，实际发送次数等于已发送尝试数。每次尝试最多一次结算。旧预留能重算，确认未发才释放，观测与强制分别断言 |
| 2C-04 | 旧端保存自定义 1/5000、新端同时编辑、重复岗位键、失败批次、无权管理、功能位缺失 | 旧端写固定值被拒且原值不变。新端一个更新成功，另一端 412。非法批次全部回滚，普通员工无写权 |
| U-01 | 空库、升级前数据库、旧共享表迁移、中途出错、重复启动、冻结后回退再升级 | 旧记录可读，外键检查为零行，无猜配、无回执丢失、无重复计费。未决工作不能经旧路径重新执行 |
| U-02 | 新旧端组合、详情乱序刷新、切账号、断线重连和撤权 | 未知验收不显示成功、受限字段不落缓存、同一结果只显示一次、旧响应不覆盖新版、旧版工具及提示词快照不变 |

还须保留 `stage_f_workflow_pilot_e2e`、`department_routines`、`department_connector_rbac`、`workspace_visibility_matrix`、`team_bot_shared_workspace_and_queue`、`managed_git_workspace`、`desktop_recovery`、`continuous_chat`、`builtin_five_team_bots_and_ask_question`、`inference_accounting` 和 `inference_scheduler_e2e`。每条路径核对业务结论及副作用次数，不能只检查 HTTP 200。

### 5.4 验证命令和批次退出条件

后端在仓库根目录执行。以下为基线已有目标的快速定位命令，新增目标随对应批次补入。仅本机测试服务需要绕开开发环境代理时设置 `NO_PROXY`。涉及后端或协议的实施提交必须跑完整工作区。

```bash
export NO_PROXY="localhost,127.0.0.1,::1${NO_PROXY:+,$NO_PROXY}"
cargo test -p ea-gateway --test bot_conversations_shared_artifacts --test durable_run_recovery \
  --test team_bot_busy_delivery_e2e --test leader_dispatch --test workflow_gateway_host
cargo test -p ea-gateway --test stage_f_workflow_pilot_e2e --test department_routines \
  --test inference_accounting --test inference_scheduler_e2e --test desktop_recovery
cargo test --workspace
```

桌面更新 [Stage E](../../apps/desktop/src/renderer/__tests__/stage-e-bot-collab-shared-artifacts.test.tsx)、[Stage F](../../apps/desktop/src/renderer/__tests__/stage-f-workflows-knowledge-ops.test.tsx)、[实时同步](../../apps/desktop/src/renderer/__tests__/realtime-state-sync.test.tsx) 和[管理权限](../../apps/desktop/src/renderer/__tests__/admin-console-and-access.test.tsx)。原重试正例显式带 `can_retry=true`，另补缺字段与 false。覆盖纯状态分流、消息渲染或 reducer、多语言键与插值、冲突后草稿保留。按[开发规范](../../DEVELOPMENT_CONVENTIONS.md)执行以下命令并记录结果。

```bash
(cd apps/desktop && npm test && npm run smoke)
```

实际检查中文、英文、日文，浅色与深色，常规与最小窗口的 12 种组合。检查长原因换行、禁用重试、键盘操作、额度与版本冲突提示。如涉及通知，还要检查前台、聚焦目标会话、窗口隐藏或失焦。模拟模型测试不能替代真实供应商用量核对，触及桌面或真实外部系统时在获准的隔离环境补验。

**交接清单**

- [ ] 1A → 1B → 1C。逐批提交基线复现、修复、负例和兼容断言。第一阶段退出时，三方无错投、并发首发无重复、缺证据无放行、已受理运行无重投。
- [ ] 2A → 2B → 2C。先证明可信归属，再开放认领。预算先观测。核对执行历史、外部服务调用数、尝试账和真实用量后才启用强制。发现未知效果须有可执行的人工核对路径。
- [ ] 每批交付附测试命令、结果、未覆盖项、升级与回退记录，按适用范围附界面检查和试点数据。同步更新关键设计与被替代条款，检查差异，只提交本批变更并推送当前工作分支对应远端。未完成的验收明确保留为未通过，不启动后续依赖批次。

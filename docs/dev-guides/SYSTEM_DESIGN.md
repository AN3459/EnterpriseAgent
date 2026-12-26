# EnterpriseAgent 关键设计与变更约定

这份文档记录当前系统必须保持的行为，供每次增量设计、实现和评审时查阅。历史指南保留当时的背景和取舍。用户明确调整需求时，应在同一变更中更新本文件、实现和验证依据。

## 1. 改代码之前

1. 确定改动涉及的身份、会话、数据和外部操作。沿真实调用链核对桌面端、网关、会话执行、存储和恢复路径。
2. 对照下表确认哪一处保存原始事实、谁能写、谁能读、哪些内容允许进入模型上下文。优先复用已经承担该职责的组件。
3. 若新需求与已有约定冲突，先说明原约定、冲突点、要保留的行为、替代方案以及旧数据处理方式，再开发。涉及授权变化时逐一核对 HTTP、工具、后台任务、审批、缓存和已打开的会话。不得用前端隐藏按钮代替服务端授权。
4. 每项关键行为变更都要有能重现旧问题的回归用例，并验证负例。按 [开发规范](../../DEVELOPMENT_CONVENTIONS.md) 执行适用验证。在本文件对应小节就地更新结论、理由和入口，并注明被替代的旧设计。纯实现调整无需重复编写设计稿。

## 2. 系统边界

| 对象 | 负责的状态和入口 | 需要保持的边界 |
| --- | --- | --- |
| 身份与权限 | [AgentProfile](../../crates/ea-protocol/src/lib.rs)、[网关](../../crates/ea-gateway/src/lib.rs) | 网关解析实际主体并校验资源权限。可见、可调用、可管理、可审批、可更新记忆分别判断。模型生成的身份声明没有授权效力。 |
| 连续输入与恢复 | [continuous_chat](../../crates/ea-gateway/src/continuous_chat.rs)、[会话执行](../../crates/ea-core/src/session.rs)、[主动询问](../../crates/ea-core/src/user_question.rs)、[执行检查点](../../crates/ea-core/src/task_checkpoint.rs) | 用户使用同一输入框补充或纠正任务。最新直接指令优先：当会话处于 `ask_user_question` 待确认状态时，用户既可提交结构化选项/自定义补充/按推荐继续，也可直接在输入框发消息自动抢占（`SupersededByChat`）并在本轮无缝消费；重启或超时后的历史待答卡通过 `rollout.jsonl` 自动转为续跑轮次。持久化输入和工具回执用于恢复，有副作用且结果未知的操作须先核对。 |
| 任务与交付 | [task_state](../../crates/ea-core/src/task_state.rs)、[跨轮任务指南](STRUCTURED_TASK_STATE_DEV_GUIDE.md)、[研发规格与门禁流水线](../../crates/ea-gateway/src/rd_pipeline.rs) | 目标、约束、任务计划、产物版本、已锁定的 `shared/specs/*` 规格版本（`entry_id + version + digest`）与验证证据归属具体任务。换模板等局部调整保留原主题。压缩、重启、切换模型、发布后续草案版本和分支演进不得篡改既有任务已锁定的规格版本关联。 |
| 模型与上下文 | [上下文规划](../../crates/ea-core/src/context_planner.rs)、[调度器](../../crates/ea-llm/src/scheduler.rs) | 根据可用窗口按需召回，保留输出空间。区分单次输出、整个任务预算和摘要开销。旧版工具和静态提示词有字节兼容约定，实时事实与策略放入动态上下文。 |
| 人设、长期记忆与技能 | [文档接口](../../crates/ea-gateway/src/soul_memory_docs.rs)、[MemoryStore](../../crates/ea-extensions/src/memory.rs) | SOUL.md 表达人设与职责，MEMORY.md 表达长期偏好和受控事实，Skill 提供可复用流程。学到偏好不代表获准执行动作、修改权限或创建例程。 |
| Bot 协作和共享文件 | [协作与沙盒指南](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md)、[GitRelay](../../crates/ea-sandbox/src/git_relay.rs)、[研发门禁指南](RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md) | 显式交接任务和经授权的产物。文件路径、群聊和委派消息不授予其他 Bot 访问私人记录或宿主机任意路径的权限。受管 Git 代理无条件拦截向受保护引用（`main`、`master`、`release/*`、`hotfix/*`、`refs/tags/*`）的推送及远端引用删除，不受单次推送审批绕过。外部 Gitea Webhook 入口（`POST /api/webhooks/gitea/{department_id}`）强制校验常量时间 HMAC-SHA256 签名与投递 ID 幂等去重，受保护分支推送不触发可变研发门禁；合并放行（`ready_for_merge`）须同时具备独立 `@qa-verifier` 与 `@secops` 的账本工具执行实证，模型纯文本自证降级为 `needs_review`。 |
| 协作消息与投递 | [消息事务](../../crates/ea-gateway/src/bot_conversations.rs)、[投递对账](../../crates/ea-gateway/src/bot_delivery_projection.rs)、[回归](../../crates/ea-gateway/tests/bot_delivery_reconciliation.rs) | 回复按同线程原投递核对调用人、收件人和成员可见起点，深度加一。只回原发送者，停用岗位转人工，员工来源仅在原线程持久化。Bot 读取消息、附件和回执均受 `visible_from_seq` 限制。带键首发原子登记 `_new` 与线程两种作用域，首发及 v2 异内容返回 409，已知线程 v1 保留原回执语义。受理时原子绑定投递、运行与队列。投递完成、运行状态与独立验证分别展示，监听超时不重派，只有确认未受理且仍有权重试的传输故障或已恢复的原目标可重投。旧记录仅按唯一可信来源补链，禁止猜配。纯 `notice` 与终态 `result` 在领取事务内完成并投影 `not_required`，不创建工作会话或调用模型。仅已有线程的 v1 显式 `action_required=true` 可保留旧唤醒行为，需执行或答复的消息使用 `delegation` 或 `question`。 |
| 独立验收 | [工作流主机](../../crates/ea-gateway/src/workflow_host.rs)、[证据](../../crates/ea-gateway/src/evidence.rs) | 每次 QA、安全和显式验收都新建 `wfs_` 会话。动态尾部只接收已授权的锁定规格与验收项、隔离工作区、目标提交与离线预检，不注入开发者自评或同级结论。`EvidenceEnvelope` 分离机器信号与最多 1024 字节的点评，按工具、输入摘要、输出摘要和提交去重，同一凭据不能重复签核。 |
| 协作工作归属与预算 | [来源、认领与动作](../../crates/ea-gateway/src/collaboration/mod.rs)、[推理计量](../../crates/ea-llm/src/accounting.rs)、[回归](../../crates/ea-gateway/tests/collaboration_governance.rs) | 业务根由网关验证并与入箱、工作流或运行同事务绑定，不能扩展执行父链或桌面授权。`work_enabled` 默认关闭。启用后，同一工作每代只派给一名合格执行人，依赖只认同修订的独立验收。用户新约束同事务冻结旧许可。写入发出后回执不明时保留资源并转人工复核。`budget_mode` 默认 `off`，`enforce` 在实际发送前原子预留每次尝试的生成上限，未决额度跨重启保留。部门策略按强 ETag 条件保存，旧客户端不能无版本覆盖已有分支和生成额度。 |
| 群聊执行权与轮值 | [群聊路由](../../crates/ea-gateway/src/dispatch.rs)、[轮值](../../crates/ea-gateway/src/proactive.rs) | 多人点名以被点名的回复对象或首位目标为唯一执行人。其他目标使用独立只读会话和工具白名单，客户端显示各自职责。部门例程按同岗位有序名单轮换，排程去重与指针推进同事务，存在未确认操作则禁止转派。 |
| 协作中止与缺陷 | [中止判定](../../crates/ea-gateway/src/collaboration/progress.rs)、[共享缺陷](../../crates/ea-gateway/src/bot_conversations/findings.rs) | 证据不符须携带工具回执回复执行者。规格歧义首轮暂停并向原员工提问，策略阻断交部门管理员。提交、共享版本和人工输入均无进展的连续三次交接或同一工作十分钟内第六次审批请求将冻结根任务并转人工。部门缺陷按仓库、文件和症状摘要去重，不创建投递。 |
| 子任务工作树 | [子任务工具](../../crates/ea-core/src/tools/enterprise.rs)、[工作树](../../crates/ea-workspace/src/checkpoint.rs) | 执行模式要求 `worktree` 时，缺少 Git 检出或隔离失败立即报告失败，禁止推理和父目录写入。销毁隔离工作树前将非空候选差异（含新文件）存入 `subagent_patches/<sub_id>.patch`。 |
| 客户端 | [桌面运行时](../../apps/desktop/src/renderer/app-runtime/index.ts)、[文档组件](../../apps/desktop/src/renderer/components/bot-brain-docs.tsx) | 缓存按账号、Bot 和会话隔离。状态变更广播只传失效信息，正文由客户端按权限重新获取。回执与重连回放都指向同一条事实。 |

## 3. Bot 类型与记忆权限

个人 Boro、Team Bot 和群聊 Boro 各自独立。创建时确定类型。个人 Bot 不可发布、转交所有者、转为或复制成 Team Bot。需要团队协作时单独创建 Team Bot。现有 Team Bot 可正常发布、下架。单条事实分享须校验来源访问权限、私密标签和目标审批。

部门岗位在创建时被暂存为未发布且私有的 Team Bot。系统管理员或 Team Bot 管理员通过发布接口启用该岗位时，解除暂存的私有标记。会话调用仍须校验有效部门成员资格或受权服务身份。保留手工指定的部门和受限可见性，不能依赖个人助手的任何操作。回归见 [跨 Bot 协作验收](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs)。

| 会话 | MEMORY.md 来源 | 允许改变长期事实的人 |
| --- | --- | --- |
| 个人 Boro 私聊 | 本 Bot 的 Agent 记录，以及精确匹配本人和该 Bot 的 User 记录 | 仅本人。个人偏好可自动学习，也可显式保存、编辑、忘记和导入。其他员工和系统管理员都不能打开他人的私人档案。 |
| Team Bot 私聊 | 仅该 Bot 的已批准 Agent 记录 | 系统角色 SystemAdmin 或 TeamBotAdmin 可在日常私聊中建立或修订长期工作规则，无需口令。普通成员、仅持有单 Bot 管理权的成员、审批人都没有直接教学权。提案获有权管理员批准后才生效。 |
| 群聊里的 Team Bot | 该 Team Bot 的已批准记录，只读 | 群聊发言不能修改 Team Bot 的长期记忆，包括管理员在群里的发言。 |
| 群聊 Boro | 以 `group_boro:<group_id>` 隔离的群内记录 | 群聊原有的共识更新与群管理权限独立生效。群内记录不能覆盖任何人的个人档案。 |

权限以 [can_edit_memory_by](../../crates/ea-protocol/src/lib.rs)、[会话教学复核](../../crates/ea-gateway/src/continuous_chat.rs) 和服务端 MemoryWritePolicy 为准。会话打开后授予或撤销管理员角色时，下一条直接消息按最新权限处理。文档编辑、增删、推广、审批、Dream 和隔离恢复也要检查权限。

### 3.1 Team Bot 如何从对话学习

早期版本在模型调用工具后检查“记住：”等前缀，并在轮次结束后按另一组前缀补写。两处都漏掉了“记住，在处理 OSS 任务时……”和自然表达的规则，还可能把模型扩写的要求当成管理员原话。现已移除这两条团队写入路径。

1. **先验证来源**。只有执行模式下、开启对话记忆写入并允许使用 `memory_save` 的管理员本人私聊才参与。仅取经认证的最新直接文本，跳过附件、代理消息、群聊、例程与重放。个人 Boro 的自动学习开关只控制私人偏好。敏感信息、明确拒绝保存等条件可以否决候选，任何关键词都不能授予写权限。
2. **由模型判断长期价值**。[团队记忆判断](../../crates/ea-core/src/team_memory.rs) 对符合条件的输入至多发起一次无工具、独立计量的模型请求。请求仅含当前消息和本 Bot 至多 12 条有效对话教学记录的原文摘录，每条最多 180 个字符。新规则须独立成义，适用于整个团队，修订须能明确对应原规则。个人作息、一次性例外、单次任务、混合或含糊内容均跳过。长期标准的 `ttl_days` 为空，只有原文明示临时冻结等期限标记时才允许选择 7 或 14 天。原文上限为 4096 字节，分类超时为 6 秒，异常时保留原有记忆并继续对话。
3. **限制写入内容**。模型只可返回新增、按编号修订或跳过。服务端从本轮原文生成正文，只整理首尾空白和换行。模型不能自拟正文、键、目标 Bot 或权限。修订仅能指向已展示的 `admin_coaching` 记录，沿用原 ID。自动判断不能删除，删除仍需明确请求。手工维护和预置的其他记录不参加自动修订。每个 Bot 的有效教学规则最多 12 条、合计 3200 个 UTF-8 字节，满额新增返回 `CapReached` 并请管理员选择替换或归档项，原位修订仍校验总字节数。
4. **按回执答复**。[会话控制器](../../crates/ea-core/src/session.rs) 在生成正式回复前经常规工具、权限、钩子和检查点执行一次写入。补充输入到来时放弃尚未执行的旧判断。写入前复核角色、会话归属及开关。[存储事务](../../crates/ea-extensions/src/memory/document.rs) 核对文档版本，原子更新事实和摘要。版本不符时跳过，不能覆盖并发编辑。只有成功回执才能确认保存，禁止主模型另行写入或重试。
5. **验收**。系统管理员说“记住，在处理 OSS 任务时，先查文档再改代码”与“发布说明统一附上回滚步骤”均可入档。Team Bot 管理员改为“发布说明必须包含回滚负责人和恢复时限”时更新对应记录。临时例外或个人习惯不得入档。应验证普通成员、同一会话的授权与撤权、全局关闭、畸形分类结果、越权工具调用、旧版本冲突和新会话召回。

### 3.2 内置五大研发岗位与结构化主动询问（`ask_user_question`）

1. **内置岗位与一次性迁移**。系统默认内置覆盖软件研发全链路的 5 个标准 Team Bot：`agt_team_req_analyst`（`@req-analyst`，`ba`）、`agt_team_dev_engineer`（`@dev-engineer`，`dev`）、`agt_team_qa_verifier`（`@qa-verifier`，`qa`）、`agt_team_secops`（`@secops`，`secops`）、`agt_team_sre_ops`（`@sre-ops`，`sre`）。旧数据库升级时通过 `agent_seed_migrations`（`five_builtin_team_bots_v1`）一次性清理退役的 `agt_team_sec_fixer` 与 `agt_team_release_steward` 并补齐新岗位；管理员后续手动删除任意内置 Bot 后重启不得复活。`@req-analyst` 首次初始化绑定 `builtin_ba`（`seed_builtin_ba_req_analyst_v1`），默认具备代码/Office 只读检索与 `ask_user_question`，不暴露 `edit_file`、`apply_patch`、`run_shell`。
2. **代码优先的主动澄清与权限边界**。收到模糊需求时，Agent 须先检索工作区代码或附件确认上下文，再按需调用 `ask_user_question` 发起 1～4 道单选/多选问题（推荐项置顶，允许自定义补充文本或按推荐方案跳过）。1:1 私聊与任务线程仅允许会话所属员工提交 `Op::AnswerUserQuestion`（跨员工或只读 `Viewer` 返回 HTTP 403）；群聊向可见且非只读的群成员开放并将答复路由回对应工作会话。非交互执行（定时例程、后台无头委派）立即返回无交互提示而不阻塞；交互等待期间暂停 Team Bot 队列执行超时计时。
3. **结构化规格版本交接与研发门禁闭环**。[桌面看板](../../apps/desktop/src/renderer/components/rd-pipeline-board.tsx) 仅在成功读取流水线状态且未初始化时向有权限的管理员提供启用入口。状态接口缺失、认证失败或服务不可用时只提示原因并允许重新检查。指定已有部门时仅注册标准工作流，不改动岗位绑定；工作流已注册但岗位不全时提示补齐岗位。`@req-analyst` 多轮澄清定版后的需求规格（影响面清单、异常系矩阵、`Given/When/Then` 验收标准）通过 `shared_publish` 或会话一键沉淀接口发布为不可变 `shared/specs/*` 版本并双向绑定 `task_state`，供 `@dev-engineer` 与 `@qa-verifier` 按固定版本号读取。标准部门工作流 `rd_branch_delivery_gate` 在隔离分支提交或经 HMAC-SHA256 验签的 Gitea PR/Push Webhook 触发后，v2 按工作流日志预留的序号并发调度独立 `@qa-verifier`（排除开发 Bot 自审）与 `@secops` 执行验收测试与依赖/密钥/鉴权审计，仅在双岗账本工具实证通过且 `verification.engineering.head_commit` 匹配目标提交时判定 `ready_for_merge`，提交漂移为 `needs_review`（`commit_sha_mismatch`）。[服务端预检](../../crates/ea-gateway/src/rd_pipeline/snapshot.rs) 从已鉴权的同部门受管会话或按部门与仓库隔离的运维镜像取固定提交。取不到目标提交时转人工（`missing_target_commit`）。默认在推理前对增量密钥和离线漏洞执行确定性检查，命中泄密或确定的严重运行依赖时写入零令牌账本并回传 `changes_requested`。双岗使用独立的分离头检出，只开放本地检查、共享规格读取和受控缺陷上报。v1 已发布定义保留供历史回放。v2 的两项检查可在单推理槽串行解码的同时交叠工具 I/O，构建和测试命令共用启动时配置的主机信号量（`inference.max_heavy_test_runners` 默认 1，范围 1–4）。部门流水线状态按运行提供准备、排队、工具及推理耗时与缓存、推理令牌、验收令牌占比。Webhook 使用非交互优先级。同部门同仓库同分支或同一 PR 收到新提交时，事务内标记旧流水线 `superseded` 并取消运行，提交后通知工作流和队列。Gitea 状态与 PR 审核回写独享按部门和主机隔离的并发槽，429 和 5xx 最多尝试三次，旧流水线禁止新回写。
4. **协议兼容与回归入口**。`legacy_full`（`full-v1`）与 `full-v2` 静态工具集字节摘要保持冻结，新未锁定会话使用包含 `ask_user_question` 的 `full-v3`。回归见 [五大岗位与主动询问验收](../../crates/ea-gateway/tests/builtin_five_team_bots_and_ask_question.rs)、[研发规格与 Gitea 门禁闭环验收](../../crates/ea-gateway/tests/rd_pipeline_shared_specs_and_gitea_gates.rs)、[GitRelay 分支保护测试](../../crates/ea-sandbox/src/git_relay.rs)、[桌面提问卡片测试](../../apps/desktop/src/renderer/__tests__/user-question-card.test.tsx) 与 [桌面研发门禁看板测试](../../apps/desktop/src/renderer/__tests__/rd-pipeline-board.test.tsx)。

## 4. MEMORY.md 的读写约定

**SQLite 的 memories 表是长期事实的唯一来源。** 桌面端的 MEMORY.md 是可以直接编辑的 Markdown 文档，读取和保存都操作同一批记录。禁止在共享项目中写第二份私人明文或通过定时复制来同步。工作区的 `.agent/MEMORY.md` 是单独的项目资料，不能充当私人档案。显式 workspace 记录仍绑定源仓库，便于隔离 worktree 共享项目规则。

- **个人学习**。在已认证的本人私聊执行模式中，成功完成后从本轮直接输入提取可长期使用的偏好。附件、历史摘要、工具输出、其他 Bot 和重放内容都不能成为自动学习的来源。优先用稳定主题识别常见偏好，其他符合条件的候选最多请求一次无工具分类，超时或不确定时跳过。分类器仅可选择原文片段和主题。管理员可在设置中关闭自动学习或全部对话记忆写入。
- **更新与忘记**。同一用户、Bot、主题沿用同一记录 ID。依据来源消息与接收时间防止重复、乱序和已删除事实复活。临时例外不覆盖日常偏好。聊天回执可核对当前值，按已读版本忘记，原聊天记录保留。
- **同步与查询**。[文档存储](../../crates/ea-extensions/src/memory/document.rs) 按作用域取得完整快照。个人文档在 Personal Preferences 段展示 User 记录。旧版导入的 Agent 记录保留原 ID、层级与私密标签。两个导入入口对新私人事实使用相同的用户范围和键。通配用户、工作区和全局记录不能混入此文档。
- **并发编辑**。新建 Team Bot 的预置指令和初始摘要合计为文档 v1。桌面保存时附上读取到的 memory_version。存储事务校验版本，按作用域和键更新差异，无变化则保留原时间和 ID。删除、修改和新增均影响版本。陈旧草稿返回 HTTP 409，客户端保留草稿。旧客户端省略个人段时只编辑 Bot 部分，无版本请求不能修改个人段的事实。文档版本和摘要版本用途不同，不能互换。
- **规则有效期与群聊隔离**。[生命周期](../../crates/ea-extensions/src/memory/lifecycle.rs) 为共享规则记录可空的 `expires_at_ms`。到期即从查询中过滤，首次读取时同事务保留到期历史并重建摘要，修订和撤回同步更新。升级时按更新时间和 ID 保留限额内规则，超出部分保留在 `memory_rule_archive`。群聊 `Profile` 同样受 12 条和 3200 字节限制，只接受原有授权的人类决定。`background_idle_only` 启用时忙碌的推理池只合并待处理批次，模型生成的推测仅可进入群内 `[bot_hypothesis]` 日志，滚动保留 10 条、7 天到期。
- **摘要与召回**。共享摘要只能基于已批准的 Agent 事实生成。压缩摘要、任务进度和模型推断不得自动写入长期记忆。上下文允许按预算择取部分事实，整篇编辑不能沿用召回条数上限。
- **回归入口**。[文档与群聊](../../crates/ea-gateway/tests/group_boro_and_brain_docs.rs) 覆盖角色、自动更新、版本冲突、忘记和禁止个人发布。[导入与审核](../../crates/ea-gateway/tests/soul_memory.rs) 覆盖导入、隔离和摘要。[桌面文档](../../apps/desktop/src/renderer/__tests__/settings-and-permission-layout.test.tsx) 覆盖刷新、保存和冲突时的草稿保护。

## 5. 已替代的历史约定

[早期协作指南 §7.2](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md#72-可靠投递) 中对同键异内容一律冲突的描述由第 2 节的首发与线程分级规则替代。原先按最早加入者推断回复目标、按轮次广播判定投递成功及重启时重新排队全部在途投递的实现已废止。回归编号为 `1A-01..03`、`1B-01..04`、`1C-01..04`。

[早期记忆指南](SOUL_AND_MEMORY_DEV_GUIDE.md) 中的个人 Bot 转团队 Bot、记忆迁移、压缩前自动沉淀和 [群聊指南](GROUP_BORO_AND_SOUL_MEMORY_CARDS_DEV_GUIDE.md) 中按单 Bot Owner 或 Manager 身份授予团队记忆写权限的约定已经废止。历史报告里要求特定口令的团队教学规则已由第 3.1 节替代；早期默认预置的两个示例 Team Bot（`@sec-fixer`、`@release-steward`）已由第 3.2 节五大标准研发岗位替代。开发和验收以本文的权限矩阵与当前测试为准。

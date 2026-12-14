# 跨岗位 Bot 协作、沙盒 Git、工具管理与实时对话增量开发指南

> **审查基线**　2026-12-14，`main` · `5e53931`。承接[部门 Leader、专业 Team Bot 与全局推理调度指南](DEPARTMENT_LEADER_TEAM_BOT_AND_INFERENCE_SCHEDULING_DEV_GUIDE.md)。遵守 [AGENTS.md](../../AGENTS.md) 和 [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)。
>
> **结论**　P0～P8 均有代码交付，尚不能按上一份指南全部验收。现有同部门委派可作为基础。缺少按任务持续收发消息的 Bot 会话、不同角色可直接引用的版本化文件路径、开箱可用的受管 Git 仓库，以及从工作流到真实交付回执的完整验证。内置工具模板缺少管理员配置入口，忙碌态补充指令仍会静默变为排队任务。
>
> **范围**　第 1～4 节记录目标、基线发现和复测，表格中标明建议改造。第 5 节起是后续实现方案，包含建议的符号、数据表、接口、示例与验收条件。本次只写文档，不改变默认权限、工作区、账号或生产配置。仓库路径简写以根目录为准。

## 1. 员工应该看到的效果

员工把需求交给开发 Bot 后可以离线。开发 Bot 根据已授权任务主动找 QA，QA 即使忙碌、服务正在重启或没有员工打开它的聊天窗口，也能在恢复后收到任务、读取文件、发起追问。文件路径由系统生成并解析。下面是目标体验。

> **开发 Bot → QA Bot**　我把验收条件放到了 `shared/EA-142/spec/acceptance.md`，请核对第 3 版和提交 `b51a…`，重点看重复工号处理。
>
> **QA Bot → 开发 Bot**　第 3 版没有说明大小写规则。请确认按工号原文还是统一大写判断。
>
> **开发 Bot → QA Bot**　负责人确认统一大写。第 4 版已经发布，请按新版本复测。
>
> **QA Bot → Leader**　复测报告在 `shared/EA-142/qa/report.md`。我验收的是第 4 版，原第 3 版的结论已保留。

上述协作场景包含三个独立需求。第一，任何获准岗位能主动发消息或被动接收，回复关联原线程。第二，参与者能通过同一逻辑路径访问本次工作需要的资料。第三，开发岗位可以在私有仓库内读写、构建、测试、提交，经策略许可再对外发布。聊天文本中的路径本身不授予文件权限。单凭其他产品的界面表现无法确定它的底层存储或权限模型。

管理员应能在同一向导里为研发和 QA 选择不同工具，看到每次请求将携带多少工具说明。员工在开发 Bot 工作时直接发送“先别提交”，原会话应立即显示接收状态，最迟在下一个安全处理点重新评估未执行的动作。无论 Bot 是否忙碌，员工都用同一个发送动作。即使消息恰好赶上当前回合结束，也会自动接着对话。

## 2. 上一轮 P0～P8 逐阶段复核

以下把代码能力、测试替身和现场验收分开。历史验证文档记录的是各次增量，后续提交可能覆盖早期限制。本节按当前调用路径判断，未取得足够证据的条件保持待验。

| 阶段与原验收记录 | 已有证据 | 未闭环事项与复验要求 |
| --- | --- | --- |
| [P0 计量](INFERENCE_P0_BASELINE.md) | [accounting.rs](../../crates/ea-llm/src/accounting.rs) 记录逻辑调用、用量来源与阶段耗时，已有能力协商和模型预设 | 用真实模型重放，校准工具、图片和缺失用量，关联一次跨岗位任务的所有根、子调用。缺少上一指南要求的实机对照数据 |
| [P1 调度](INFERENCE_P1_P2_VALIDATION.md) | [scheduler.rs](../../crates/ea-llm/src/scheduler.rs) 已有共享池、队列上限、优先级、等待提升、取消和预算 | 进程内许可回收不证明推理服务停止计算。补服务端取消滞留、常驻双模型竞争、跨角色峰值负载和缓存实测 |
| [P2 组织](INFERENCE_P1_P2_VALIDATION.md) | [departments.rs](../../crates/ea-gateway/src/departments.rs) 已有部门、岗位、换任及归档，个人关闭和旧群席位有测试 | [桌面 smoke](../../apps/desktop/tools/smoke.mjs) 的禁个人分支把企业示例改为 legacy。它验证了个人开关，未验证 enterprise 启动。补真实企业配置下的首次登录、旧库升级、在途任务交接和恢复 |
| [P3 身份](INFERENCE_P3_VALIDATION.md) | [identities.rs](../../crates/ea-gateway/src/identities.rs) 有独立部门身份、授权、审批和受控 HTTP 服务适配 | **上线阻断**。[validate_policy](../../crates/ea-gateway/src/lib.rs#L2234) 要求模式为 Legacy。部门会话不注入旧 MCP Hub，当前未见部门 HTTP 执行入口完整接到一般工具调用及 Git 中继。补生产身份提供方、重启后重新授权、端到端轮换/撤权、TLS 和真实受控系统验收，不能仅移除模式检查 |
| [P4 隔离](INFERENCE_P4_VALIDATION.md) | [工作区解析](../../crates/ea-gateway/src/workspace_resolver.rs)、[项目副本](../../crates/ea-gateway/src/project_workspace.rs)、[版本制品](../../crates/ea-gateway/src/artifacts.rs)、知识审批与单文件冲突检测已存在 | 项目副本排除点开头组件，包含 `.git`。发布路径针对已有单文件。制品的收件人关联员工。跨岗位版本引用、多文件变更、纯 Bot 收件、完整 Git 交接仍待建 |
| [P5 恢复](INFERENCE_P5_VALIDATION.md) | [执行表](../../crates/ea-gateway/src/execution.sql) 有 run、步骤、租约、审批、投递和终态发件箱，已有六处故障测试 | [recovery.rs](../../crates/ea-gateway/src/recovery.rs) 的自动恢复针对满足条件、尚未启动的 human 输入。委派等待依赖进程内对象。未见 `delivery_outbox` 到逐收件人推送的通用消费闭环。须验证重启后消息续办及外部动作对账 |
| [P6 编排](INFERENCE_P6_VALIDATION.md) | [dispatch.rs](../../crates/ea-gateway/src/dispatch.rs) 可返回分诊结果。[workflow_host.rs](../../crates/ea-gateway/src/workflow_host.rs) 已能派发岗位步骤 | 分诊响应与实际执行要分别验收。流程 A 测试脚本直接写入 PR URL，流程 B 由 Mock 返回 `pr_ref`。宿主以 `TurnEndStatus::Completed` 判定步骤成功，不能替代 `RunEvidence`、独立 QA 和外部真实 PR 回执。补同一开发线程多 Skill、版本化交接和真实测试仓端到端验收 |
| [P7 主动聊天](INFERENCE_P7_VALIDATION.md) | [proactive.rs](../../crates/ea-gateway/src/proactive.rs) 有向员工发消息的管理入口、回复关联和通知 | 单项回复只在内存命中会话时尝试入队，忽略入队错误后仍可返回 `executed=true`。多项 QA 分支创建线程记录后标为已派发，未看到实际 QA 子 run 提交。修复后用冷启动、换任、拒绝入队及重复回复验收 |
| [P8 运维](INFERENCE_P8_VALIDATION.md) | 有 preflight、readiness、drain、备份与恢复脚本 | 还需打通例程和所有后台入口的排空，验证企业模式、无人登录重启、异机恢复、RPO/RTO、双机容量、完整视觉矩阵及研发试点。脚本与测试报告不能代替现场签收 |

将 [企业示例](../../deploy/enterprise.example.toml) 原样复制为临时数据目录下的 `config.toml`，执行本机 `target/debug/ea-daemon preflight --data-dir <临时数据目录>`，退出码为 1，提示 `Enterprise policies require department isolation and production authorization. Upgrade daemon before enabling.`。这与源码限制一致。正式验收应使用原样企业配置加必要的真实依赖，不得用 legacy 的测试结果代签。

### 2.1 需要优先修正的交付判据

1. 在 [workflow_host.rs](../../crates/ea-gateway/src/workflow_host.rs#L835) 分开记录模型回合、步骤执行、业务验证和外部回执。允许纯分析步骤按 schema 结束。要求交付代码、测试或 PR 的步骤必须绑定实际版本、受控测试执行结果和外部确认。缺证据为 `needs_review`，不可用模型自报或历史 HEAD 推断已完成。对照 [run_verifiers.rs](../../crates/ea-gateway/src/run_verifiers.rs#L64)、[流程 A 用例](../../crates/ea-gateway/tests/workflow_gateway_host.rs#L687)、[流程 B 用例](../../crates/ea-gateway/tests/department_routines.rs#L55)。
2. 在 [proactive.rs](../../crates/ea-gateway/src/proactive.rs#L1005) 将答复处理改为“校验原待办及版本 → 持久化续办意图 → 取得真实 run 回执 → 更新已处理”。冷会话按当前权限加载或重建，换任只交接获准资料。QA 必须拥有自己的受限会话和 run。持久化失败或入队失败时返回可恢复状态。首个回复与重试共用稳定请求键。
3. 将 `execution.sql` 的 run 终态发件箱与 [proactive.sql](../../crates/ea-gateway/src/proactive.sql) 的渠道投递接通。当前渠道表默认 delivered，新增记录应先 pending，成功取得目标记录 ID 后再置 delivered。先由明确路由规则决定是否发给人、发给 Bot 或只归档。禁止每个子回合都唤醒 Leader。失败按渠道重试，不重做业务动作。
4. 在 `GatewayState::execute_routine`、渠道、工作流、Bot 委派及下文新增收件 worker 复用统一准入。维护排空时暂停新根任务和新租约，保留结果记录、必要的审批/取消与可查询状态。验收时同时触发时间例程、Webhook、员工输入和 Bot 消息，确认没有事件丢失或排空后新建不可追踪任务。

## 3. 现有 Bot 通信与 Git 的实际边界

### 3.1 同部门已经可以委派，尚缺长期双向会话

| 现有入口 | 当前行为 | 与目标差距 |
| --- | --- | --- |
| [bot_collab.rs](../../crates/ea-core/src/tools/bot_collab.rs) 的 `bot_list_agents / bot_search_agents / bot_send_prompt / bot_await_turn` | 受托执行中的 Bot 能主动联系另一 Bot。支持 fire_and_forget、blocking 和 async，目标可排队，async 可回调 | 本质为有执行来源的一次委派。尚无独立消息线程、离线收件箱、追问和已读状态。等待结果依赖 `deliveries` 内存表 |
| [GatewayBotRouter::send_prompt](../../crates/ea-gateway/src/bot_router_impl.rs#L328) | 部门发起方要求真实在途 run、同一请求人、相同部门和可用工作区。项目会话、指定群转发、跨部门和 supersede 会被拒绝 | 员工在群里直接 @ 两名 Bot 成功，不能证明部门 Bot 可以在群中相互转委派。无法以删除条件的方式补齐授权 |
| [run_deliveries.rs](../../crates/ea-gateway/src/run_deliveries.rs) | 父子执行绑定、活跃环检测、深度和回调校验已实现 | A 等 B 时，B 的追问应是原会话的消息，不再建立 B 等 A 的阻塞边。回调成功不代表 QA 已通过 |
| [附件复制](../../crates/ea-core/src/bot_router.rs#L249) | 传入 `paths` 时，源文件复制到目标会话的 `attachments/<delivery_id>/`，最多 8 个、合计 25 MiB。普通文本中的路径不会触发复制 | 文件副本没有跨岗位统一路径、版本历史和接收岗位授权。向人发布的 `department_artifacts.recipient_id` 外键为 principal，不能填 Bot ID |
| [群 worker](../../crates/ea-gateway/src/group_room.rs) 与 [目标会话缓存](../../crates/ea-gateway/src/bot_router_impl.rs#L139) | 群内已有共享上下文和群工作目录。私聊 worker 缓存以请求人和目标 Bot 为核心 | 不能将同一员工的不同项目、不同受众或不同任务复用为同一个授权上下文。要按协作线程和范围分开 |

旧版模型工具说明来自 [vendored bot_tools.rs](../../vendor/grok-build/xai-computer-hub-core/src/bot_tools.rs#L168)。它写的是单文件 25 MiB、默认 supersede，实际消费端按合计 25 MiB、默认 queue 执行。执行端读取的 `step_key` 和 `expected_job_code` 未在严格的发送 schema 中声明。应由服务端从工作流绑定推导，或显式声明后核对绑定。等待接口也应统一 handle、delivery_id 和超时行为。后续在 [context.rs](../../crates/ea-core/src/context.rs#L436) 做本地协议适配并加契约测试，避免错误提示引导模型重试。保留上游源码和许可。

### 3.2 在 macOS 上实际复现 Git 问题

使用本机项目编译出的 `ea_sandbox::run_sandboxed_shell`，沙盒返回 `macos-seatbelt`。在独立临时数据目录按 `data/workspaces/team_bots/<id>` 布局创建两个目录，使用临时 HOME，不提供网络、令牌和真实项目。第二个目录由测试宿主先初始化空仓库。仅对测试文件执行本地操作。

| 条件 | 探测 | 退出码和现象 |
| --- | --- | --- |
| 默认形状的空目录 | `git --version` | 0，Apple Git 2.50.1 |
| 同一空目录 | `git status` | 128，查找父级仓库时读取父目录元数据被拒绝 |
| 同一空目录 | `git init` | 128，报告数据目录路径不可访问 |
| 预先准备的独立仓库 | `git status` | 0，仓库可识别 |
| 同一仓库 | 暂存测试文件，查看短状态 | 0，出现新增文件 |
| 同一仓库 | 仅为本次命令提供测试作者，创建本地提交、读取日志 | 0，读到该次提交 |

Apple Git 启动期间还出现了 xcrun 缓存写入告警，成功命令同样出现。诊断应同时记录退出码、关键错误与工具版本。以上探测覆盖本机 Shell 沙盒层，没有经过 UI、Plan/Execute、人工审批和真实远端，不足以认定用户每一次失败都来自同一原因。

- [创建向导](../../apps/desktop/src/renderer/views/modals/create-team-bot-modal.tsx) 默认不选仓库。[resolve_team_bot_shared_workspace](../../crates/ea-gateway/src/lib.rs#L157) 创建目录，[部门解析器](../../crates/ea-gateway/src/workspace_resolver.rs) 支持 shared 和 isolated。项目模式另经 [prepare_project](../../crates/ea-gateway/src/project_workspace.rs#L181) 复制允许文件。三者都不能保证目录是包含真实基线的 Git 检出。
- [Shadow Git](../../crates/ea-workspace/src/checkpoint.rs#L16) 在独立目录保存检查点，不给业务目录创建可用的 Git 历史。[Seatbelt](../../crates/ea-sandbox/src/seatbelt.rs) 对 daemon 数据、Git 配置和 hooks 有保护。不能为支持初始化就放开整个数据目录。
- [工具执行](../../crates/ea-core/src/tools/mod.rs#L144) 将 `run_shell` 视为可变更工具，Plan 或 Viewer 下可能在启动 Git 前就拒绝。[shell_pty.rs](../../crates/ea-core/src/tools/shell_pty.rs) 中旧 Git 中继从按 Bot 绑定的 Hub 取凭据。[部门会话](../../crates/ea-gateway/src/lib.rs#L547) 刻意不注入该 Hub。成功本地提交与允许访问企业远端是两项独立验收。


## 4. 桌面端缺口清单

对照上一指南 §10.2，从网关路由、主进程处理器、RPC 参数、运行时调用一直追到 React 控件和测试。主要依据为 [account.ts](../../apps/desktop/src/main/ipc-handlers/account.ts)、[bots.ts](../../apps/desktop/src/main/ipc-handlers/bots.ts)、[桌面合约](../../apps/desktop/src/shared/desktop-contracts)、[运行时](../../apps/desktop/src/renderer/app-runtime/index.ts)、[管理台](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx)、[Bot 详情各页](../../apps/desktop/src/renderer/views/tabs) 和 [P7 桌面用例](../../apps/desktop/src/renderer/__tests__/p7-departments-ops-proactive.test.tsx)。下表的“缺入口”指没有追到可完成对应操作的桌面链路。表内文件名相对 `renderer/views`，后端模块相对 `crates/ea-gateway/src`。现场可用性和视觉仍须单独签收。

| 使用者与操作 | 当前代码到哪一步 | 应补的入口、服务及完成判据 |
| --- | --- | --- |
| IT 迁移与部署 | 设置页能用服务端 Mac Studio 预设。未见 `migration-preview` 的桌面调用 | 设置 → 企业部署只读展示实际模式、个人入口策略、能力和拒绝原因。接 [department_routes.rs](../../crates/ea-gateway/src/department_routes.rs) 预览，列出未归属 Bot、旧例程和待处理冲突。变更前显示影响和重启要求，需运维部署的项目给出可复制的诊断，避免无效开关 |
| 部门负责人管理组织 | 有建部门、激活、添加成员、绑定岗位、换 Leader。添加写死 `member/active=true`，绑定默认 `general` | 管理台 → 部门详情支持改名、停用、修改角色、主部门、移除及换任影响预览。用已有 revision 处理多人编辑。负责人转移若服务不支持需补专用事务，保留最后一名有效负责人 |
| 管理员创建、归档岗位 | [普通创建](../../crates/ea-gateway/src/routes_ext.rs)和[从模板创建](../../crates/ea-gateway/src/templates.rs)支持 `placement`，向导只送普通配置。另有手工绑定。未见 `/api/agents/{id}/retire` 接线 | 两条创建路径共用部门、岗位、工具、工作区步骤，一次提交并回读。预告 `Placement::restrict` 会重置的旧共享设置。详情提供归档、接班人、未结任务、共享资料移交和原因。硬删除仅保留给原有授权人员，归档后旧授权不继续生效 |
| 管理员配置工具 | [Skills](../../apps/desktop/src/renderer/views/tabs/skills-tab.tsx) 勾选 `skill_names`，[Connectors](../../apps/desktop/src/renderer/views/tabs/connectors-tab.tsx) 可选 MCP 继承并查看工具说明。两处均不改变内置 schema。没有内置工具模板读写接口 | 创建向导、部门岗位默认值、Bot 详情共用一个工具编辑器。按 §5 验收保存、重开、撤销、模型实际请求和拒绝执行 |
| 能力维护人发布 Skill | 已有导入、编辑、启用和版本、岗位标记。未形成结构化的岗位约束与依赖维护流程 | `tabs/skills-tab.tsx` 补来源、摘要、允许岗位、版本、依赖工具、输入及交付要求、受影响岗位、撤销与回滚。对齐注册表、保存接口和运行时校验。区分继承和显式空，缺依赖时可一键定位编辑器，禁止自动提权 |
| IT 管身份，部门分权 | 旧 Bot 连接器、Secret 和 MCP 页面存在。[identities.rs](../../crates/ea-gateway/src/identities.rs) 的部门身份、连接器、授权和撤权路由未接进桌面 | 管理台 → 服务身份供 IT 登记、停用、轮换与连接测试。部门详情 → 资源授权按岗位、动作、项目、有效期和审批人授予或撤销。缺少轮换/测试接口则补。Bot 详情只列有效授权和来源，个人及旧专属资源分区。禁止回显密钥 |
| 项目管理员分配工作区 | 已有工作目录和访问页。未见 `project-roots`、项目创建、成员移除、会话 `project-file` 预览与发布完整链路 | 部门 → 项目管理维护项目根、成员和写策略，补项目列表、增员与策略更新 API。新对话选择授权项目并传 `project_id`，聊天页固定显示工作区类型、基线、变更预览、冲突和 Git 健康检查。旧目录迁移见 §8 |
| 员工交接制品和知识 | 有会话附件及制品列表、内容读取。未接 [版本发布与读取](../../crates/ea-gateway/src/artifacts.rs) 及 [knowledge.rs](../../crates/ea-gateway/src/knowledge.rs) 提议、搜索、审核路由 | 会话 → 交付物可选择受众、发布、复制引用、比对版本、请求权限、撤销。知识页单列“提议、待审、已发布”，显示来源和可见范围，补撤回与失效。个人记忆、Bot 记忆审核不能代替部门知识审批 |
| Leader 和例程管理员 | 侧栏有 Leader 标记，群有 Primary。例程页可管理一般定时任务。未见 [分诊](../../crates/ea-gateway/src/dispatch.rs)、[工作流与绑定](../../crates/ea-gateway/src/workflow_host.rs) 路由接线 | 新会话显示将由谁处理，支持直达专业岗位。例程页选已批准流程、版本、时区、下一次触发、预算、维护项范围与通知对象，支持试运行、暂停、取消并跳到真实步骤。区分群主责、部门 Leader 和实际执行人 |
| 员工跟踪任务 | 有忙碌队列、审批卡和停止操作。未见 [execution_service.rs](../../crates/ea-gateway/src/execution_service.rs) 的历史 run、步骤、审批、取消和恢复接口接入 | 聊天 → 任务详情显示根任务、子任务、等待原因、实际回执、重连后的审批及可执行操作。查询按请求人及会话权限过滤。重启后仍可找到原任务，不将“继续”实现为重发原话 |
| 员工处理主动通知 | [会话回复按钮](../../apps/desktop/src/renderer/views/transcript-stage.tsx#L1033) 已传 `inReplyToMessageId`。列表 IPC 只转发 limit，运行时其余筛选未透传。未见消费 `respondToProactiveMessage` 的多项处理页 | 通知中心增加待办筛选、逐项决定、被替代/已过期状态和续办回执。对齐 [proactive.rs](../../crates/ea-gateway/src/proactive.rs) 的偏好路由与支持的查询参数，缺项补服务端。审批必须走审批动作，普通回复不等于批准 |
| 员工连续发消息 | 忙碌时有自动、旁问、插队、排队。当前可能静默转为新任务，详见 §6 | 移除所有聊天投递模式和手动转入操作。发送后立即可继续输入，网关按本人会话自动续接，确有等待时说明原因，失败时保留原消息 |
| 员工与 Bot 协作 | 群成员、@ 和附件已存在，未见长期岗位收件箱或交接授权设置 | 任务 → 协作记录按线程查看收发双方、送达、追问、阻塞和可读版本。部门配置可发起/可接收矩阵、消息预算和默认共享范围。仅展示当前用户有权看到的摘要 |
| 运维排障 | 有池负载、排队、存储和部门成功率。[部门卡片](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx#L1241) 复用了总览排队与待审批数，把 `active_runs` 传给等待子任务字段 | [admin_routes.rs](../../crates/ea-gateway/src/admin_routes.rs) 按同一时间窗和权限返回部门各状态，缺数据标未知。展示最老等待、推理预算/消耗、失败类型、磁盘余量、最后备份及恢复演练时间。两个部门用不同数量验收，普通管理者不见全局私聊或凭据 |

所有新入口必须贯通 `shared/ea-types.ts`、`shared/desktop-contracts`、`main/ipc-handlers` 和 `renderer/app-runtime`。聊天操作另经 `renderer/source-transport`、`coordinator/agent-dispatch`、HTTP/WS 和事件回放。不能用可选 RPC 返回空值表示保存成功。缺能力显示升级要求，加载失败保留旧投影并标过期，明确区分无数据、无权与离线。保存用服务端新 revision 回填，冲突显示差异。换用户、撤权和换部门清理旧缓存、草稿、附件预览、回复目标与待办。

## 5. 按岗位配置工具和上下文

### 5.1 先统一实际语义

[session.rs](../../crates/ea-core/src/session.rs#L964) 启动会话时只读一次 `EA_REVIEW_TOOL_AGENTS`，按逗号分隔的 Agent ID 选取审阅模板。[context.rs](../../crates/ea-core/src/context.rs#L480) 的 `tool_definitions_for_session_with_filter` 返回固定全集，`fixed_schema` 仅为审阅模板留下 `read_file / list_dir / search_files`。现有机制满足两档实验。它既无法按部门岗位维护多个精简集合，也不保证未列出的工具在执行端一定被拒绝。

在创建向导显示“使用岗位默认工具”，展开高级选项后可自定义。在 Bot 详情新增“工具与权限”，同一组件用于部门 → 岗位模板。普通员工只读本人实际可用能力与申请入口。Bot 管理员在被授予的范围内收窄，部门管理员维护岗位上限，IT 管理平台能力上限。选择岗位不会自动授予外部账户权限。

| 初始模板建议 | 默认能力 | 明确不随模板授予的能力 |
| --- | --- | --- |
| Leader | 岗位查找、会话、查任务、引用制品、通知 | 任意 Shell、项目写入、代他人审批 |
| 研发 | 读写项目、结构化补丁、受限 Shell、本地 Git、Skill 激活、交接 | 任意远端推送、合并、发布生产 |
| 审阅 | 保留历史三项只读工具。协作审阅可另开消息、只读差异和制品引用 | Shell 和文件写入。将“可发消息”独立说明 |
| QA | 读取固定版本、隔离测试执行器、发布报告、回复 | 改写待验基线、批准自己的交付 |
| 维护 | 已批准例程、依赖报告、受控修复分支和请求评审 | 直接合并、扩大扫描或项目范围 |

工具表支持按用途、名称、风险、是否已选过滤。每行分开展示“提供给模型”“本次能否调用”“需谁批准”，标明继承来源、作用对象及不可用原因。工具组可展开到单项，例如 `search_tool/use_tool`、PTY 生命周期。缺配对项、Skill 依赖或唯一交接工具时列出受影响流程与可选修复，未经确认不自动勾选。禁用编辑但保留通用 Shell 时不能承诺只读，需联动工作区写策略。恢复继承、清空可选项、撤销未保存修改三个动作分开。

### 5.2 数据、协议和执行顺序

1. 在 [ea-protocol](../../crates/ea-protocol/src/lib.rs) 新增 `ToolCatalogEntry / ToolProfileRevision / ToolBinding / EffectiveTools`。工具 ID 来自注册表，标签走三语词条。网关新增 `tool_profiles.rs/.sql`，存模板不可变版本、岗位及 Bot 绑定、父版本、选择模式、允许集合、禁用集合、策略 revision、变更人与理由。绑定模式用 `inherit / explicit` 表达，空数组保持空。旧记录没有绑定时保留原模板，提供环境变量导入预览、冲突名单、确认迁移与审计。已迁移记录优先，解析失败不得退回全集。
2. 增加 `GET /api/tool-catalog`、`GET/POST /api/departments/{id}/tool-profiles`、`POST /api/tool-profiles/preview`、`GET/PUT /api/agents/{id}/tool-binding`、`GET /api/sessions/{id}/effective-tools`。预览支持尚未创建的 Bot。保存携带 `expected_revision`、模板版本及变更理由。服务端重算影响，拒绝未知或超范围 ID。旧版本回滚也发布新 revision。创建时将绑定与 placement 同步验证，任一步失败不得留下可用的半配置 Bot。
3. 在 `context.rs` 建唯一注册表，以既有稳定次序选出定义，由 `session.rs` 在新建和恢复时固定 `model + template_version + schema_hash`，存入会话及 run。保留旧全量模板的字节测试。新模板使用匹配能力的固定提示词，避免现有 `STATIC_SYSTEM_PROMPT` 指示已移除的工具。Block 0 不插入用户名、当前时间、临时授权或按用户变化的说明。外部工具详情继续按需查找，避免把全量 MCP 描述塞回前缀。
4. 预览走与实际请求相同的模型适配和序列化。显示当前与拟用工具数、工具定义字节、估算输入 token、差值、依赖冲突、影响会话和生效时机。工具定义、固定提示、Skill 引导和对话历史分开统计。无匹配分词器明确标估算或未知。用 [计量](../../crates/ea-llm/src/accounting.rs) 的真实输入、命中和首 token 延迟做上线前后比较，不能从少选几个工具推断 TPS 提升。
5. 在 [tools/mod.rs](../../crates/ea-core/src/tools/mod.rs#L202) 批次与单工具分发共用执行检查。取会话允许集合、当前组织与岗位上限、Bot 绑定、调用人权限、项目资源、模式及运行环境的交集。发现、调用、审批通过后执行、子任务、恢复与后台例程均重新校验。MCP 还要校验目标动作，禁止借通用工具绕过限制。服务端默认拒绝，参照 [OWASP 授权指南](https://cheatsheetseries.owasp.org/cheatsheets/Authorization_Cheat_Sheet.html)。
6. 保存后返回新旧版本和影响。新增能力仅在新会话或显式迁移到新上下文时可用。收紧即时阻止下一次调用，撤销未用许可，安全终止可取消进程，已发出的操作进入对账。推送权限失效，旧会话显示“仍使用第 3 版，2 项权限已撤销”。详情可打开新版本会话并带入获准摘要。禁用复用已失效的 schema 缓存。

**验收**　不用编辑配置文件创建开发和审阅两个岗位，保存、重启、再次打开核对继承和自定义差异。捕获测试 Provider 收到的实际工具列表，审阅精简版严格只有三项，同版本同模型 hash 稳定。验证显式空、模板更新时覆盖保留、两位管理员并发保存、跨部门拒绝、直接请求未展示工具、运行中撤权、MCP 失效和旧桌面端保存其他字段。记录全量及精简模板的提示开销、缓存与业务通过率。

## 6. 随时继续发消息，前后端自动续接会话

### 6.1 现状和复现

以下为审查基线。新版交互以 §6.2～6.5 为准，旧版模式名称只用于定位代码和兼容历史客户端。

1. [transcript-stage.tsx](../../apps/desktop/src/renderer/views/transcript-stage.tsx#L214) 根据会话运行或整个 Bot 忙显示选项，初值为 auto。[shouldSendAsSteer](../../apps/desktop/src/renderer/chat-stage-identity/index.ts#L63) 排除了 Team Bot、群聊和新附件。[app-runtime](../../apps/desktop/src/renderer/app-runtime/index.ts#L1470) 对 Team Bot 的默认发送不附带明确的 steer，网关走普通提交。
2. 手选插队时发出的是 `UserTurn + delivery_mode=steer`。[网关](../../crates/ea-gateway/src/lib.rs#L1382) 先按 Agent ID 判断忙碌，只有 `submit_steer` 返回 `Ok(true)` 才直接成功，否则落入普通提交。这与显式 `Op::Steer` 的拒绝语义不同。部门 Plan 的 [lane_id_for](../../crates/ea-gateway/src/execution_store.rs#L83) 按会话分道，[is_busy 和 snapshot](../../crates/ea-gateway/src/team_bot_queue.rs#L514) 却按 Agent ID 查，存在查错队列的可能。
3. 已接收也可能来不及消费。[模型循环](../../crates/ea-core/src/session.rs#L1394) 在下一次模型步骤前排空插入缓冲。若当前请求直接给出最终答案，[回合完成分支](../../crates/ea-gateway/src/team_bot_queue.rs#L1006) 会把未消费消息转为后续任务。[现有测试](../../crates/ea-gateway/tests/team_bot_busy_delivery_e2e.rs#L300) 明确验证这种回退。没有用户当次会话日志，不能判断具体命中了哪条分支。

### 6.2 一次发送的产品约定

员工在同一个输入框继续说话。**空闲、生成中、调用工具中、等待审批时，始终只有一个发送动作。** Enter 发送，Shift+Enter 换行，输入法确认文字不会误发。有内容时按钮始终叫“发送”。保留独立的停止操作，停止不能成为继续聊天的前置条件。聊天界面不出现自动、插队、引导、旁问、排队、转入当前任务等选择，也不要求使用斜杠命令或设置偏好。任务中心可以展示真实的资源等待和取消能力。

例如，员工在开发 Bot 工作期间连续发送以下三条消息。

> 先别提交，给我看看差异。
>
> 测试数据用这份表格。（附文件）
>
> 刚才那两个失败用例是什么原因？

每条都立即成为同一会话中的独立消息，发送后保持输入焦点。Bot 结合上下文回答问题、使用新附件并遵守暂停提交的约束。员工无需标注文句用途。传输层不按问号、关键词或额外分类模型猜测意图。问题可以在现有任务中回答，不自动取消任务。明确更换目标时，停止尚未执行的旧计划。仅当业务对象、授权或不可逆动作确实有歧义时，在聊天中问清事实。

| 发送时的实际状态 | 系统自动处理 | 员工看到的结果 |
| --- | --- | --- |
| 首条消息或会话空闲 | 在当前会话发起正常回合。首条消息仍在创建会话时复用同一个创建请求 | 所有连续消息按发送顺序出现，只有一个会话 |
| 本人的同一会话已有尚未启动的工作 | 将新输入追加到该会话待处理的输入序列，保留各自 ID、附件、引用和原调度位置 | 第一轮请求就能包含补充，没有第二张任务卡 |
| 正在生成或使用工具 | 记录到当前回合。能安全中止的过时生成及时停止，否则在最早安全点继续 | 气泡实时出现，输入框持续可用。必要时显示“正在等待测试结束” |
| 消息和最终回复几乎同时到达 | 按 §6.4 确定先后，自动续接 | 无需重新发送、点击转入或确认是否开始新任务 |
| 正在等批准、子任务或外部操作 | 接收消息并暂停尚未提交的相关动作，复核审批与范围。可直接回答的进度问题读取已授权状态 | 可以继续交流。普通聊天绝不替代审批，已完成的操作如实告知 |
| Bot 正在服务别人或共享资源被占用 | 消息进入本人会话。隔离允许时先进行只读处理，独占资源按既有公平规则调度 | 可继续发消息，确有等待时简短说明原因，不暴露其他人的身份、任务或文本 |
| 群聊、明确引用或主动待办回复 | 保留真实作者、房间、@、引用和待办 ID。精确路由原目标，失效时说明原因 | 仍用同一个发送动作，不把群消息注入私聊，也不误投其他任务 |

**边界**　“随时能发”保证接收新消息无需等待上一项工作结束。算力池、工作区写锁、审批和不可中断的工具仍可能延迟处理。系统不能修改已经发出的推理请求，也不能承诺撤回已经发生的外部操作。

### 6.3 桌面改造与统一消息协议

1. [chat-composer.tsx](../../apps/desktop/src/renderer/components/chat-composer.tsx#L103) 去掉忙碌模式单选组、对应属性、样式、快捷键和无用文案。保留附件、引用、@、输入法与键盘可达性。[transcript-stage.tsx](../../apps/desktop/src/renderer/views/transcript-stage.tsx#L453) 删除 `deliveryMode` 状态和重置逻辑。将覆盖整次异步提交的 `busy` 拆为每条消息的发送状态。仅在本地同步捕获当前草稿时防重复触发，不因生成、上传、创建会话或等 ACK 禁用输入框。
2. 在 `renderer/app-runtime` 增加按账号和会话隔离的待发送记录。按下发送时一次性固化正文、附件引用、目标、引用消息与 `client_message_id`，写入本地记录后立即显示气泡并清空本次草稿。每次不同发送有独立 ID，包括完全相同的两句话。失败在原气泡重试，不覆盖正在写的新草稿。多条消息共享一次会话创建，切换账号或会话不改变旧消息的目标。附件上传不锁输入框。按发送顺序预留位置，附件尚未就绪时标为上传中，允许后续文本先送达，尤其不能让“先别提交”被大文件挡住。模型可见的输入按序标记缺失附件，禁止凭空推断内容。
3. [app-runtime](../../apps/desktop/src/renderer/app-runtime/index.ts#L1441) 不再按 `turnActive`、Bot 类型、有无附件或 `shouldSendAsSteer` 选择普通聊天的投递方式。统一走 `renderer/source-transport → coordinator/agent-dispatch → gateway`。新协议示例能力名为 `continuous_chat_v1`。在 `ea-protocol`、`shared/ea-types.ts`、`shared/coordinator-wire` 同步定义消息、附件就绪事件和回执。沿用 `UserTurn.client_turn_id` 承载上述稳定 ID。前端无需传递模式、目标运行 ID 或租约。服务端从已认证上下文解析作者与授权。
4. 每个请求只传业务内容和排序、幂等所需元数据。以下示例省略可选的引用、待办和群成员字段。单设备序号只用于该设备内的排序，跨设备以网关分配的会话序号为准。

```json
{
  "id": "msg_83",
  "session_id": "s_142",
  "op": {
    "type": "user_turn",
    "client_turn_id": "msg_83",
    "client_stream_id": "stream_a",
    "client_seq": 83,
    "prompt": "先别提交，给我看看差异。",
    "attachments": []
  }
}
```

5. [agent-dispatch](../../apps/desktop/src/coordinator/agent-dispatch/index.ts#L140) 当前临时生成 ID，[gateway-ws.ts](../../apps/desktop/src/coordinator/transport/gateway-ws.ts#L80) 写入 socket 即返回，[网关 WS](../../crates/ea-gateway/src/lib.rs#L2676) 忽略提交结果。改成 WS 与 [HTTP](../../crates/ea-gateway/src/routes_ext.rs#L3306) 共用一套受理函数。先持久化，再回传 `client_turn_id, session_id, server_seq, state, reason_code`。WS 拒绝也必须定向返回。ACK 超时先查询或以相同 ID 经 HTTP 重试，不能生成第二条任务。对旧客户端保留原协议解析。新端遇到旧服务端时不恢复模式选择器，不伪报实时送达。无法保证连续接收时保留本地输入并提示升级。
6. [transcript-store](../../apps/desktop/src/renderer/transcript-store/index.ts#L513) 按稳定 ID 合并本地气泡、受理回执、历史回放与模型处理事件。保留正在生成的回复块及其归属，让后续消息按真实顺序插入。迟到的旧流片段不得覆盖新气泡。正常成功后淡出状态，只在上传、等待、失败时显示必要说明。详情可查看“已收到、已纳入本次请求”。进入历史或模型请求不能证明已执行成功。三语文案、屏幕阅读器和失败重试同步验证。

### 6.4 网关和执行引擎如何自动续接

**先接收消息，再调度工作。** 会话消息与运行任务分别记账。一个 run 可以读取多条消息。严禁每按一次 Enter 就创建一条可独立认领的排队任务，也不能仅在前端隐藏队列或把所有请求强制设为 `steer`。

1. **持久接收。** 在 `ea-gateway/src/execution.sql`、`execution_store.rs` 增加会话输入表，记录主体、会话、消息 ID、客户端序号、服务端序号、载荷摘要、附件状态、关联 run、消费步骤与状态版本。唯一键为主体、会话和消息 ID，同键同内容返回原回执，同键异内容报冲突。预留附件使用不可变清单和独立幂等就绪事件，校验同一会话、文件摘要和授权。失败可重试或移除。不得用最高序号掩盖尚未处理的早期附件。受理前校验权限、容量、维护状态，拒绝时明确返回，不能假装已收到。
2. **唯一归属。** 在 `lib.rs::submit_with_rbac` 和 `team_bot_queue.rs` 按主体、会话、岗位、部门、项目、任务线程与受众查找有效上下文，重新核对授权。业务写锁继续按受保护资源共享。合并同一会话的消息与调度某个 Bot 的写任务使用不同的键。统一 Plan 分道的快照、接收、认领、发送和结束查找规则。先处理确切的待办回复、审批和房间路由，普通消息自动关联本人当前可续接的回合。没有回合则至多创建一个可调度回合。禁止按 Bot 全局忙碌状态或管理员身份注入他人的工作。
3. **接收与结束竞争。** 在同一事务边界用会话版本、活动回合和输入序号裁决。新消息先落库时，结束提交必须复查未处理输入，保留同一根任务并再次决策。结束先提交时，正常消息自动在原会话开下一回合，继承获准历史和刚完成的结果，不重新执行刚结束的任务。无需用户再次确认。明确停止、撤权、过期审批或换任不得被自动复活，恢复时也不得重新执行已完成的外部动作。多实例按版本条件更新，失败重读同一消息归属，不重复创建 run。
4. **运行中唤醒。** 在 `ea-core/src/session.rs` 以持久输入为准，用通知唤醒执行循环。发起模型请求、取到推理许可、提交工具批次、每次实际写入或外部调用、审批放行及最终回复前复查输入版本。发现新输入就暂停尚未分派的旧动作，保持工具调用和结果配对，重新评估最新要求。已在执行的只读生成可在 Provider 确认取消后尽早续接。不可中断工具等到安全点，避免串行长任务挡住接收。已越过不可逆提交点的动作先对账，再告知员工结果。
5. **等待中的任务。** 等审批或子任务时也要唤醒父会话处理新消息。只读进度可直接查询，普通追问沿用该会话上下文。若新要求影响待批准动作，原审批先冻结，目标或内容改变时旧审批作废。相关子任务只接收授权范围内的修正，禁止整段私聊转发。补充沿用当前预算与截止时间，释放闲置推理许可，连续发言不得产生多个写者或绕过全局公平调度。
6. **崩溃恢复及兼容。** `recovery.rs` 根据消息 ID、消费记录、租约和回执恢复。仅收到但还未纳入的消息继续关联原会话，已消费消息不重复注入。未知外部结果进入对账。旧端显式独立任务和已认领任务保持原语义，不根据文本猜测或批量改写历史队列。新协议产生的未消费输入自动续接，绕开旧版按文本尾部匹配并提升为新任务的回退逻辑。旧数据明确标识的未消费补充仅在核实同主体、同线程、未认领、无副作用后原子迁移，无法确认的保留可查记录。

### 6.5 上线前必须证明的行为

| 场景 | 验收断言 |
| --- | --- |
| 真实桌面连续输入 | 新建会话、空闲及运行中均无模式控件、二次确认或强制命令。按 §6.2 连续发三条，不等上一次 ACK，焦点和下一条草稿保留。消息各显示一次，输入法确认、Shift+Enter 和停止互不干扰 |
| 收到时尚未开始推理 | 暂停许可发放，连续输入三条再释放，只认领一次，第一份实际请求中按序出现所有已就绪输入。没有三个独立执行项 |
| 边生成边修正 | 用可暂停的测试模型卡在首 token、工具调用及最后一个 token。持久接收“先别提交”后才放行旧动作，核验未开始的提交未执行，下一次请求包含修正，普通问题不会抹掉修正 |
| 最后一刻发送 | 用同步点分别让发送和结束先提交。前者仍属原根任务，后者自动进入同一会话下一回合。两者均只处理一次，无需点击转入，无末条消息丢失 |
| 附件慢、断网与重启 | 延迟上传时后发的暂停指令及时到达。附件就绪后内容只使用一次。测试 WS 写出后无 ACK、HTTP 重试、重复事件、同文不同附件、服务重启和切换账号，无重复任务、错误已读或串话 |
| 审批与隔离 | 修改目标后旧审批无法放行。覆盖部门 Plan、Execute、独立工作区、他人占用、群聊、主动待办和例程。其他会话的内容、身份、权限及调度位置不受影响 |
| 升级与回退 | 新端配新网关、旧端配新网关、新端配旧网关分别验证。保留历史兼容用例，新的普通消息不经过旧版静默转排队路径 |

将 [busy-delivery-capsules.test.tsx](../../apps/desktop/src/renderer/__tests__/busy-delivery-capsules.test.tsx) 改为统一输入框和连续发送用例，补 `app-runtime`、传输回执、transcript reducer 和三语测试。网关在 [现有集成测试](../../crates/ea-gateway/tests/team_bot_busy_delivery_e2e.rs) 旁增加 `continuous_chat.rs`。至少一条测试要贯通桌面发送、真实网关、暂停模型、工具执行记录和 UI 回放。分别报告发送至本地显示、网关持久确认、纳入模型请求的 P50/P95 和等待原因。测量忙碌下的接收延迟时，不把完整模型输出时间计入受理耗时。

## 7. 岗位收件箱与共享交付目录

### 7.1 身份、范围和触发来源

保留“一个部门服务身份、多个内部岗位、研发任务按 Skill 分工”。日常需求检讨、设计、实现可在开发 Bot 同一线程切换 Skill。需要独立验收、不同写权限、单独例程或不同收件对象时再拆 QA、维护等岗位。Leader 负责分诊和对人沟通，已授权的开发和 QA 可以直接来回协作，避免每句话经 Leader 多消耗一次推理。Bot ID 是内部审计身份，岗位编码用于路由，外部 ADID 和邮箱由授权的部门连接器提供。

- **主动发送**允许当前 run、批准的例程、工作流或授权事件启动首条消息，无需员工在线。无在途 run 时由事件入口先验证订阅与发起依据，创建有期限和预算的根任务。服务触发记录批准人、服务主体、可用项目、授权版本和到期时间。修改 `task_runs.requester_id` 相关查询，另存主体类型与可见人映射，禁止假冒管理员或沿用 [bot_collab.rs](../../crates/ea-core/src/tools/bot_collab.rs#L21) 中的缺省用户。无合法主体则拒绝并记录原因。
- **被动接收**由网关常驻消费，每个岗位无需单独守护进程或常驻模型。离线、忙碌、审批等待、重启都不丢已持久化消息。每个阶段重查发送权、接收权、岗位版本和原委托范围。已归档目标暂停并转负责人，禁止悄悄交给同名新 Bot。
- **默认范围**为同部门、同项目或显式无项目、同任务和批准受众。线程参与权与读文件权分别判断。项目会话仅在双侧均有项目授权且通过 `run_deliveries` 范围检查时开通。群聊沿用原房间参与人和发言人，禁止自动转发员工私聊。跨项目或跨部门默认拒绝，后续仅用审批后的脱敏副本另开线程。收件人的权限不能扩大原委托人的权限。

### 7.2 可靠投递

| 修改位置 | 具体方案 |
| --- | --- |
| `ea-core/src/bot_router.rs`、`tools/bot_collab.rs`、`context.rs` | 新增窄接口 `bot_message_send / bot_message_reply / bot_thread_read`，按需提供目录查询与制品引用。原 `bot_send_prompt` 保留委派语义并适配到同一投递服务。消息类型为通知、提问、答复、委派、结果。模型仅选获准目标、类型、正文、回复和文件引用。发送方、项目、预算、真实任务 ID 从可信环境注入 |
| `ea-gateway/src/bot_conversations.rs/.sql`（新增） | 线程存部门、项目、根任务、受众摘要、状态和下一序号。成员表存稳定 Bot ID、岗位版本、加入/离开时间和可回看起点。消息存 `message_id, conversation_id, seq, sender, reply_to, kind, payload_ref, request_key, expires_at`。线程内序号唯一，发送主体及请求键幂等，内容不同报冲突 |
| `bot_router_impl.rs`、`execution_store.rs`、`run_deliveries.rs` | 新增逐收件记录，唯一键为消息和目标岗位实例，含状态、租约 epoch、截止、重试、关联 run 和回执。消息、文件授权引用和收件记录在同一事务写入。同库优先，跨库时用发件箱、幂等入箱与后台对账。不把内存 watch 当作唯一凭据。会话缓存键加入线程、范围、受众和主体 |
| `recovery.rs`、`team_bot_queue.rs`、`workflow_host.rs` | 收件 worker 以租约认领，先验证权限和目标版本，再按投递 ID 幂等创建或找到子 run。消费时区分已入箱、已受理、执行中、待答、已答、已完成、失败、过期和待人工核对。进程中断可重投通知，业务动作需核对回执。超限转失败箱，重试需保留原业务键 |
| `lib.rs`、`proactive.rs`、桌面任务详情 | 增加按任务列线程、按序号增量读取、失败重投、关闭及升级给人的受控 API。用户流只送失效信号与脱敏状态。员工可看自己有权查看的交接，管理员默认看计数和失败原因。通知点击按线程、消息、版本定位 |

**防止互等与耗尽算力**　委派建立父子执行边，追问按 `reply_to` 续办，不建立反向阻塞委派。等待时落盘检查点并释放推理许可。若同一写队列将阻塞答复，先持久化暂停写者、释放相应租约，再用只读答复或恢复原步骤，恢复写入前复验基线。消息不占用整条任务的写锁。通知、回执和已读默认不触发推理。仅提问、委派或需要判断的结果触发受限回合。每个根任务共享 token、时间、往返、深度、扇出和重试上限，保留既有环检测。重复通知合并，预算耗尽时汇总一次请人裁决。

### 7.3 可复制、可验证的同一路径

1. 在 [制品表](../../crates/ea-gateway/src/department_artifacts.sql) 旁增设 `shared_entries / shared_versions / shared_grants / message_artifacts`。保留旧员工外键。条目按范围和规范化相对路径唯一，版本绑定不可变内容、长度、摘要、提交 SHA、来源 run、发布者和保留期。授权显式指向员工、岗位实例或批准的项目参与者，记录权限、失效条件与授予依据。旧附件需要显式发布，不自动共享历史私聊和记忆。
2. 新增 `shared_publish / shared_list / shared_read`，支持单文件、目录清单和差异包。发布者从获准工作目录选取文件，校验大小、类型、数量、敏感信息和路径，先写临时内容，校验摘要后原子发布。过期未引用内容按保留策略清理。大文件只在模型上下文携带清单和引用，按需分段读取。
3. 示例消息的正文仍是自然语言，真正交接如下。接收者可直接把显示路径交给读取工具。只粘贴路径时仅在本线程已授权清单中解析，存在多个版本时要求明确选择。模型不得通过猜路径获得访问权。

```json
{
  "kind": "question",
  "target_job": "qa",
  "body": "请检查工号大小写规则。",
  "artifacts": [{
    "entry_id": "file_142",
    "path": "shared/EA-142/spec/acceptance.md",
    "version": 3,
    "digest": "sha256:<由发布服务计算>"
  }]
}
```

4. 在 `workspace_resolver.rs`、`project_workspace.rs` 和 `ea-core` 文件工具增加同一解析器。把 `shared/` 作为逻辑保留区，工具直接映射到版本。Shell 使用已授权内容的隔离只读快照或只读挂载，保证与工具看到的路径和摘要一致。现有同名目录冲突时暂停迁移。实现不了只读隔离的平台只提供读取工具，显式提示。禁止挂载其他 Bot 的整个 cwd、共享数据库、凭据、会话缓存或宿主绝对路径。
5. 修改需复制到私有工作区，发布时带 `expected_version`。并发写返回冲突及可比较的版本，禁止覆盖。旧消息始终指向原版本。目录清单绑定每个条目摘要和删除语义，不能因部分文件不可读而默默发布残缺版本。QA 从固定提交或经验证的差异包创建独立副本，报告关联输入版本和实际测试结果。
6. ACL 在列举、读取、下载、恢复、挂载和再次转发时复核。处理路径穿越、链接、大小写与 Unicode 别名、检查后替换和跨范围缓存。接收的文件、工具输出和其他 Bot 的文本按不可信业务内容处理。撤权后禁止新读取、卸载快照并及时终止相关访问，已读到的内容无法保证收回。审计保留主体、版本、用途和结果，不记录密钥及完整内容。

**验收**　由真实模型工具入口发起 §1 的完整四条消息，关闭员工客户端、使 QA 忙碌并重启网关。收件人恢复后只启动一次业务执行，按相同路径读到第 3 版，追问不死锁，第 4 版不污染原报告。另测无人在线例程主动发起、同项目不同员工、重复投递、禁用岗位、授权过期、路径冲突、受限群、预算耗尽、并发发布、撤权和备份恢复。无权主体不得通过列表、摘要或错误信息得知文件内容。

## 8. 沙盒内可用的 Git 与开发环境

### 8.1 向导给出能理解的选择

| 工作区类型 | 初始化和隔离 | 适用岗位 |
| --- | --- | --- |
| 文档目录 | 新建私有目录，明确显示“未关联 Git”，可以发布交付物 | Leader、文档和一般办公 |
| 受管本地仓库 | 受信服务先在空的私有目录初始化，配置受控作者与默认分支。支持本地历史，无远端 | 研发默认。未绑定企业项目时也可写代码、构建、测试和本地提交 |
| 授权项目副本 | 选择已授权项目及基线，按任务准备独立仓库和临时分支。QA 使用相同 SHA 的独立测试副本 | 研发、独立 QA、维护岗位 |
| 旧共享工作区 | 展示现存目录、使用者、改动及迁移预览。管理员显式选择保留或复制迁移 | 老项目过渡。不得把整棵共享目录自动初始化或提交 |

在创建页及详情页提供“检查环境”。由服务端在**相同岗位、身份、模式、目录类型和沙盒策略**下检测 Git 可执行文件、仓库识别、基线、作者、临时目录、编译器、依赖缓存和远端授权。区分未选择仓库、未安装、路径不可访问、工具未启用、模式只读、待批准、远端未授权。默认无写测试，写入自检仅在一次性同策略样本执行，不能向真实仓库提交测试文件。生成可复制的脱敏诊断。

### 8.2 实现位置与权限边界

1. 扩展 `department_routes::Placement`、岗位存储及会话元数据，分开表达共享策略、仓库类型、项目 ID、固定基线、写策略与环境模板。旧数据默认保持旧行为。在 `workspace_resolver.rs` 和 `lib.rs` 的首次创建、恢复及派生会话中调用新增 `workspace_provisioner.rs`，在沙盒启动前准备目录。按工作区加锁，临时目录创建、校验、原子就绪，失败保留可重试结果。恢复须验证仓库归属、基线和未提交变更，禁止自动重置。
2. 通过受控 Git 程序及固定参数准备新目录，禁用继承的个人配置、模板和 hooks，作者使用获准的内部岗位标识，外部操作另记真实服务身份与请求人。[Git init](https://git-scm.com/docs/git-init) 可创建本地仓库。项目副本优先独立对象库，避免直接把指向宿主公共管理目录的 [Git worktree](https://git-scm.com/docs/git-worktree) 暴露到隔离会话。不得把项目文件过滤器改成递归复制宿主 `.git`。
3. 只有有权读取仓库内容和相应历史的主体才可获得独立检出。仅部分路径可读时，导出获准版本快照、建立独立本地历史并保存来源映射，发布经审核的补丁，不能声称拥有源仓库完整历史。按项目策略处理必需的构建配置和点文件，排除凭据及本地私有状态。Shadow Git 继续仅作检查点，避免备份嵌套对象库。
4. 在 [seatbelt.rs](../../crates/ea-sandbox/src/seatbelt.rs#L101) 和 [沙盒能力探测](../../crates/ea-sandbox/src/lib.rs#L15) 统一强制隔离。当前非 Windows 分支在无 Seatbelt 时可直接启动 zsh，[规则](../../crates/ea-sandbox/src/seatbelt.rs#L304) 也允许较广的文件读取。企业执行必须在隔离缺失或自检失败时拒绝启动命令。统一 Shell、PTY、Git、构建、测试、Office 辅助进程和子 Agent 的边界。未达标的平台保留可独立验证的只读工具。
5. 运行者只写自己的工作树、获准 Git 对象及索引、临时目录、私有缓存和测试输出。工具链与共享依赖缓存只读，依赖下载经获准镜像。限制宿主读取、进程控制、套接字、资源、运行时长和网络。禁止继承宿主 HOME、代理密钥、SSH Agent、系统凭据或其他任务目录。Git 配置和 hooks 仍受控。对不可信构建使用独立低权限执行环境或隔离虚拟机，不能仅靠命令字符串分类承诺宿主安全。
6. `tools/mod.rs`、`shell_pty.rs` 区分只读 Git 查询、可写本地开发和外部动作。Plan/Viewer 使用受限状态、差异和历史读取工具，禁用可写 Shell。Execute 下在批准的隔离边界内允许本地编辑、测试和提交，尊重已有审批策略。保留变更预览及本地回退。不同任务不得同时写同一工作树。
7. [git_relay.rs](../../crates/ea-sandbox/src/git_relay.rs) 对接部门授权服务。按项目、远端、动作、分支和期限发放单次受限访问，凭据仅留在中继。远端推送和创建 PR 各自验证授权与回执。审批绑定仓库、目标 ref、基线、提交 SHA、差异摘要、发起者、岗位和过期时间，变更后重新审批。默认不得直推受保护分支或自动合并。超时先查询远端提交和 PR，再决定是否重试。无远端授权时仍能交付本地变更包。
8. `project_workspace.rs` 增加按清单预览、校验基线、发布多个新增/修改/删除/重命名文件的事务。冲突不覆盖原根。迁移旧目录先做清单、备份、排空和可恢复复制，用户确认后切换绑定。回退保留双方未合并改动。

**验收**　从桌面创建默认研发 Bot，无员工邮箱、无远端授权。在真实受限环境运行 `git status`、编辑、`git diff`、构建、测试、暂存、提交、查日志，重启历史仍在。QA 可复验同一提交，项目根保持原状。对受控测试远端分别验证拒绝、批准、过期、SHA 改变、撤权和重复请求。用临时哨兵验证宿主私有数据、其他任务、受保护 Git 配置、未授权网络不可访问，取消后没有遗留进程。无沙盒时不得运行命令。覆盖同机资源竞争和磁盘不足。

## 9. 实施顺序与发布验收

每个阶段同时交付后端、桌面、自动化测试和回退演练。每一项记录责任人、基线提交、模式、平台、数据范围、日志或截图和实际结果。B/C 可在 A 的隔离测试环境中独立推进，生产启用仍需完成 A。新协议按能力协商并按部门灰度。

| 阶段 | 目标与主要交付 | 放行条件 |
| --- | --- | --- |
| A 企业基础和历史欠项 | 补 §2 的身份、模式校验、迁移与排空，修复回复续办、交付证据和终态投递。补 §4 组织、服务授权、部署诊断和运营数据 | 原样企业策略配齐必要依赖可启动，缺依赖拒绝。管理台完成无账号岗位创建和换任，撤权后旧端也不能继续执行。故障期间无虚假成功 |
| B 实时对话 | 按 §6 移除投递模式，打通连续发送、逐条回执、自动续接、停止与恢复。任务详情接持久步骤和审批 | 忙碌、慢上传、等待确认和回合结束时均可连续发言。无需选模式、手动转入或重发。本人、他人、群、例程同场回归 |
| C 工具与 Skill | 按 §5 实施目录、稳定模板、运行时授权和一套编辑器。先只读预览，再允许发布 | 两种岗位在 UI 完成配置，验证请求字节差异、费用估算来源和收紧立即生效。普通员工可查看可用能力，无法通过 RPC 改策略 |
| D 工作区与项目 | 按 §8 准备开发环境，接项目选择、成员变更、Git 诊断、差异与受控发布 | 新建仓库可本地提交，旧共享目录无隐式变更。实际沙盒允许表和拒绝表均通过，撤权和基线变化使旧审批失效 |
| E 跨岗位交接 | 按 §7 先完成同部门消息和离线恢复，再开放授权项目、版本化交接、知识审批和主动待办 | 开发、QA、Leader 完成 §1 全流程，重复交付不重复写，无权限不泄漏。重启后继续追问、读取指定版本并通知正确的人 |
| F 工作流和试点 | 接通分诊、批准的工作流和例程绑定。复跑上一指南两条业务流程，覆盖维护建议、修复、测试仓 PR、人工决定和完整证据 | 真实受控测试仓可核验 PR、提交和测试。交付缺证据不可标为通过。完成视觉、双机、恢复和 5～10 人试点后再扩大范围 |

### 9.1 测试入口和回退

- 网关新增 `tool_profile_enforcement.rs`、`continuous_chat.rs`、`bot_conversation_recovery.rs`、`shared_artifact_versions.rs`、`managed_git_workspace.rs`。沿用现有 busy delivery、故障恢复、工作区矩阵和审批用例，增加从真实桌面协议经工具调用到回执的路径。用可控时钟和同步点制造竞争，不靠固定睡眠。测试替身结果和受控远端结果分列。
- 桌面补全角色 × 入口 × 结果表。至少覆盖 IT、部门管理员、Bot 管理员、普通员工、只读者与已撤权用户。对 §4 每行检查可发现性、键盘操作、加载、空态、无权、保存失败重试、多人冲突、刷新、重启和切换账号。后端支持但客户端缺 handler 时测试必须失败。对照真实请求和服务端回读，不能仅断言控件存在。
- 按仓库规范执行 `cargo test --workspace`、在 `apps/desktop` 执行 `npm test` 和 `npm run smoke`。新增企业模式 smoke，保留 legacy 兼容组。补纯分流、消息 reducer、三语文案与插值测试。实际检查中英日、浅深主题、常规及最小窗口共 12 种组合，含侧栏折叠、前台、聚焦目标会话、窗口隐藏或失焦时的系统通知、左下 Toast、审批、长路径和权限刷新，保留截图及失败记录。
- 继续使用上一指南 §11 的 100 项脱敏业务样本、峰值混合负载 60 分钟、质量与 P95 候选门槛。新增多人连续补充、角色协作和编译负载。将模型直连、Studio 同机 daemon、Mini 独立 daemon 的网络、排队、工具耗时、缓存、内存压力和每小时验收通过数分列。收件箱与状态查询不需要常驻小模型。依据实测选择部署方式。
- 验证无人登录冷启动、断网、数据库及制品一致备份、异机恢复和已签署 RPO/RTO。故障时按部门暂停新发、发布或写入，保留原收件、查询、撤权和审计。回滚工具版本和 UI 前先排空或冻结对应新协议输入。无法映射的状态保持待核对，禁止隐式转排队、切回宽权限、关闭沙盒或重放外部写操作。

## 10. 基线审查实际执行的验证

以下结果对应 `5e53931`，不包含 §6 新设计的实现与验收。

| 范围 | 结果 | 解释 |
| --- | --- | --- |
| `ea-gateway` 15 个定向集成测试目标 | 63 项通过 | 覆盖计量与调度、部门生命周期和授权、工作区可见性、恢复、分诊、流程、例程、主动消息、运维、Team Bot、忙碌投递、队列和多模态委派 |
| `cargo test --locked -p ea-core --lib context::tests` | 3 项通过 | 证明现有前缀与审阅模板稳定，未验证本指南拟新增的管理能力 |
| `apps/desktop` 的 `npm test` | 类型检查、65 项 Node 测试、113 项 Vitest 测试及构建通过 | 含现有忙碌模式控件和 P7 管理台、主动回复测试 |
| `npm run smoke` | 两个临时配置流程通过，日志出现 WebGL 告警 | 均未以 enterprise 模式运行，未做完整人工视觉验收 |
| 临时目录企业 preflight 与 macOS Git 探测 | 企业预检拒绝，Git 结果见 §3.2 | 两项是现状复现。未修改真实配置或用户项目 |

可按以下命令复核本轮网关范围。

```bash
cargo test --locked -p ea-gateway --no-fail-fast \
  --test department_connector_rbac --test department_lifecycle \
  --test department_routines --test durable_run_recovery \
  --test inference_accounting --test inference_scheduler_e2e \
  --test leader_dispatch --test leader_proactive_chat \
  --test operational_readiness --test team_bot_completion \
  --test workflow_gateway_host --test workspace_visibility_matrix \
  --test team_bot_busy_delivery_e2e --test team_bot_shared_workspace_and_queue \
  --test multimodal_vision_e2e
```

本次仅审查与编写指南，没有改动业务代码，未跑全工作区回归、真实企业账号和远端写入、完整人工视觉矩阵或双机现场压测。上表中的通过项仅覆盖当前已实现行为。第 9 节是后续开发的验收要求。

## 11. 可直接粘贴到新会话的阶段 B 开发提示词

```text
请在 EnterpriseAgent 仓库直接实现 docs/dev-guides/BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md 第 6 节及第 9 节阶段 B 的连续对话功能，遵守 AGENTS.md 和 DEVELOPMENT_CONVENTIONS.md。先核对当前代码和已有改动，再完成前端、协议、网关、执行引擎和持久化的联调，本次聚焦连续对话。

用户无论 Bot 是否忙碌，都只需在同一输入框继续发消息。移除自动、插队、引导、排队、旁问等模式选择及手动转入操作。发送后立即可继续输入，附件上传和等待回执不锁输入框。服务端按本人会话自动续接，处理回合结束竞争、断线重试、撤权和审批，避免消息丢失、重复执行或串入他人任务。不能只隐藏按钮或强制发送 steer。

用可控模型和实际桌面链路验证连续三条消息、慢附件后发送“先别提交”、最后一个 token 时发消息、断线重启和多人隔离。按仓库规范完成 Rust、桌面、三语和视觉验证，如实说明未验证项。只提交本次改动并推送当前分支，汇报提交号、测试结果和剩余风险。
```

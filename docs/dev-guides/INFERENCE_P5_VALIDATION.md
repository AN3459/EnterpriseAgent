# P5 增量验证

## 部门 Team Bot 接单与重启

2026-12-13 用 Cargo 锁定依赖构建并运行 durable_run_recovery（1）、workspace_visibility_matrix（3）、team_bot_busy_delivery_e2e（4），8 项通过。按本轮约定，全工作区验证留到所有阶段结束。

- 子进程在首个模型调用阻塞、第二条排队、第三条取消后直接退出。沿用同一数据目录重启，仅派发第二条。检查步骤、唯一待投递事件、同键去重、内容冲突、跨员工查询和取消版本冲突。
- 默认单网关。仅重建尚未启动、无附件且可重新验证权限和工作区的部门队列输入。运行中的请求和缺乏验收证据的模型回合进入人工核对。旧内存队列升级前仍需排空。
- 本增量未覆盖全部六处故障注入、审批恢复、其他任务入口、业务交付证据和逐人投递。未开启生产企业模式。

## 审批、租约和受限恢复

- 审批通知发出前，记录动作摘要、岗位配置与工作区范围摘要、租约版本和截止时间。部门执行只接受单次决定。审批人和发起人的权限在消费时重新检查。并发点击只能消费一次，已失效的审批无法在重启后继续使用。
- 本轮将审批等待上限设为 5 分钟，执行时间为 10 分钟，业务总期限为 1 小时。审批期间暂停执行计时，保留共享写位置。过期租约转人工核对，旧回合无法覆盖状态。
- `POST /api/runs/{id}/resume` 要求 `request_key` 和 `expected_revision`，仅允许本人对从未开始的待核对请求重新排队。返回 202 代表已受理，派发前重新检查输入和授权。取消支持相同的请求键，旧版只传版本仍可使用。
- 故障注入使用临时目录、模拟模型和连接器。接单和排队在同一次退出中检查。另在审批中、工具写完后、模拟外部服务接受后尚未保存回执、结果保存后尚未投递时退出。外部回执转为 unknown，重新授权使用原请求键也不会再次调用模拟服务。
- 未实现跨进程续跑工具栈。审批待执行内容仍须人工重新核对。连接器按 request_id 防重，尚未覆盖跨请求换键、所有渠道与例程，也未验证真实外部服务。

## 交付记录

部门执行使用 RunState、RunEvidence、RunFailure，兼容原 TurnEndStatus。记录回合 ID、调用消耗、可用的前后检查点、工具名与输入输出摘要。工具错误沿用核心现有的输出前缀判断，摘要不能证明测试通过。结果无独立验收证据时保持 verified=false，近期队列展示数据库实际状态。尚未接入研发与办公专用验收器。

本增量分批运行 durable_run_recovery（4）、team_bot_busy_delivery_e2e（4）、team_bot_shared_workspace_and_queue（8）、notifications（3）和 department_connector_rbac（3），共 22 项通过。租约测试初版模拟模型把历史提示识别为当前请求，改为匹配完整输入行后复跑通过，保留了实际派发顺序、版本和事件数断言。

## 来源隔离

员工提交时由网关清除客户端指定的内部发起类型。部门队列区分 human、group、routine、delegation、callback，并按来源隔离请求键。回调沿用 delivery ID 派生的提交键，忙碌时也经过队列。恢复只接受带有员工身份的普通用户输入。后台请求缺乏可恢复的父任务或调度上下文时进入人工核对。

重启测试增加两项断言。伪造委派类型的同键员工请求命中原记录。把排队记录模拟为 callback 后，重启与手动恢复均不能按员工任务执行。这项注入不覆盖完整的委派回调链路。

来源隔离回归通过 durable_run_recovery（4）、group_boro_and_brain_docs（6）、team_bot_shared_workspace_and_queue（8），共 18 项。

## 插入消息与执行结果

部门会话的 Steer 使用客户端回合 ID 或提交 ID 去重。两种提交方式均在进入内存缓冲前保存自己的 run、队列记录和父执行关系。查询结果增加 parent_run_id 和 link。

- interjected 表示输入被当前回合取走，沿用该回合的状态和证据。取走并不意味着已完成业务验收。
- fallback 表示未取走的输入按原顺序回到队首，沿用原请求键和执行 ID，独立记录结果。核对时同时比较文本与附件。
- uncertain 表示进程退出或无法确认缓冲内容。禁止用 resume 重做该输入。当前仍只支持单网关。

本轮 durable_run_recovery（5）、team_bot_busy_delivery_e2e（4）、team_bot_shared_workspace_and_queue（8）共 17 项通过，覆盖重复请求、内容冲突、跨员工访问、审批后同回合读取、独立队首回退和重启后拒绝重放。

## 任务线程与执行历史

`GET /api/sessions/{id}/runs` 限本人已授权的部门会话。按接单顺序倒序返回至多 50 条执行摘要，使用末条 run_id 作为 before 查询下一页。列表不返回输入正文、结果正文、全局排队序号。执行详情和步骤仍逐次鉴权。

任务线程的人工 open/done 选择保留。未关闭的线程优先反映审批等待、运行、排队和最近一次执行的复核状态。复核和失败沿用旧客户端的 blocked 表示，具体原因通过执行记录查询。

本轮 durable_run_recovery（6）、team_bot_completion（5）、workspace_visibility_matrix（3）共 14 项通过。新增验证同线程两次执行、按本人分页、跨员工隔离、撤权后拒绝查询和待核对状态。

## 独立接单故障注入和终态竞争

接单与排队现已拆成不同退出点。单线程子进程在同步提交返回后立即检查队列租约版本为零，然后退出。父进程验证首次启动没有模型调用，重启后相同请求只执行一次。该场景与排队、工具完成、审批等待、外部接受但未保存回执、结果落库尚未通知合计六处故障注入。

取消与完成并发时允许任一方先提交，重试相同取消命令必须给出相同结果，最终只有一个终态事件。单独检查预算耗尽和含有 budget 字样的普通协议错误。运行期清理临时例程会话前复用启动期的未完任务及待投递事件检查。

本轮 durable_run_recovery（8）与 routine_main_chat_and_os_notification（2）共 10 项通过。

## 部门委派与迟到回调

委派与子执行在同一事务写入 run_deliveries。保存 delivery ID、父执行、子执行、模式、截止时间和一次性回调引用。回调等待子执行结果提交后再核对发起岗位、员工、会话和双方权限。父任务取消、结果不明、超时或失去授权时不再由该回调发起新回合。

当前支持同部门私聊中的不同岗位。项目、群内转委派、跨部门、覆盖忙碌目标等场景尚未具备相应的授权交接和工作区隔离，部门发起端暂时拒绝这些委派。旧版非部门通信沿用原路径。委派回执代表模型回合返回，不能当作业务验收证明。

分批运行 durable_run_recovery（9）、multimodal_vision_e2e（3）和 team_bot_completion（5），共 17 项通过。测试向路由器注入已接单的可信父执行上下文，验证正常回调一次、取消与超时零回调、错误员工和岗位不可取回。未使用真实供应商或生产账号。

## P5 到 P6 的委派保护

部门私聊委派在准备目标会话前检查一次，子执行入库事务内再检查一次。拒绝同一根任务下尚未结束的同向重复委派，检查活跃岗位间的循环，沿用最大深度 4 和 max_subagents_per_task 配置。总量统计基于已持久化的委派，模型调用仍由推理调度器独立计量。

durable_run_recovery（9）及 multimodal_vision_e2e（3）共 12 项通过。新增断言验证 A 到 B 重复请求和 B 到 A 反向请求被拒绝，执行与投递记录数量不变。另用临时 SQLite 数据核对了重复关系、间接循环及深度 4 和 5 的查询结果。尚未做并发压力测试。

## P5 收尾（可重建审批、领域验收器、只读并行与例程同步）

2026-12-13 在仓库根目录使用锁定依赖完成 P5 收尾改造与回归验证：

- **可重建审批与工作区基线校验**：`approval_requests` 新增 `category`、`action_summary`、`baseline_digest`、`reconstructible_json` 并提供兼容升级迁移；`register_approval` 计算工作区快照基线摘要；`consume_approval` 在消费 `ApproveOnce` 时重检工作区基线变化，发现漂移后将审批置为 `invalidated` 并拒绝执行；新增 `GET /api/runs/{id}/approvals` 返回不含原始路径与参数的脱敏摘要。
- **研发/办公交付验收器与截断保护**：`ea-protocol` 与 `ea-core` 增加输出截断标记（`OutputTruncated`）与不暴露原路径/命令参数的 `ToolEvidence.category_hint` 分类；新增 `crates/ea-gateway/src/run_verifiers.rs` 对研发交付与办公交付执行独立证据判定，满足独立测试与检查点/提交条件后经 `verifying -> completed` 收敛并生成结构化 `VerificationReport`，缺少独立证据、存在工具错误或输出截断时均保持 `verified=false` 并转入 `needs_review`。
- **共享写审批期间推进独立只读工作**：`ExecutionStore::lane_id_for` 为部门 `AgentMode::Plan` 只读会话分配独立 `:ro:<session_id>` 通道，`create_session_for_agent_with_prefix` 仅允许向只读 `Plan` 模式降级而不放开其他服务端受管配置，`TeamBotWorkCoordinator` 在共享写通道等待审批时允许同岗位只读查询并发执行完成。
- **其他入口幂等与例程/通知终态一致**：`ChannelInboundEvent` 支持可选 `event_id` 派生稳定请求键，内容冲突返回 `409 Conflict`；修复部门 Bot 渠道 DM 与例程创建会话时未遵循服务端工作区托管策略导致的 400 错误；`execute_routine` 与 `deliver_routine_notification`、`notify_watchers` 统一等待并对齐持久 `task_runs` 终态，未通过独立验收或失败时发出 `Warning` 提醒而不报 `Success`。
- **已知边界**：跨项目与群内转委派交接、基于 `delivery_outbox` 的逐收件人主动推送与回复续办、以及生产/双机压测分别留待 P6、P7、P8 完成。

验证命令与实测结果（全部 0 失败、0 编译警告）：

- `cargo test --workspace --locked --test durable_run_recovery --test multimodal_vision_e2e --test team_bot_busy_delivery_e2e --test team_bot_shared_workspace_and_queue --test routine_main_chat_and_os_notification --test notifications --test team_bot_completion --test workspace_visibility_matrix --jobs 4`：8 组 41 项全通过（其中 `durable_run_recovery` 13 项，覆盖新增的基线漂移失效、研发/办公验收器与截断保护、共享写审批期只读 `Plan` 并行、Slack `event_id` 幂等与冲突及部门例程终态同步；其余 7 组共 28 项全部通过）。
- `cargo test -p ea-protocol -p ea-llm -p ea-core --lib --locked --jobs 4`：`ea_core` 24 项、`ea_llm` 12 项、`ea_protocol` 0 项，全部通过。

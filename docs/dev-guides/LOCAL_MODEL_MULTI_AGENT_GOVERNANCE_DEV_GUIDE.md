# EnterpriseAgent 面向本地开源模型算力的多智能体治理与受控扩展开发指南（第三阶段 + 第一、二阶段符号对齐规范）

基线提交：`14676a5`（`main`，2026-12-25）。  
英文同步版：[en/LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md](en/LOCAL_MODEL_MULTI_AGENT_GOVERNANCE_DEV_GUIDE.md)。  
状态：**待实施开发规范**。当前线上生效行为仍以 [系统关键设计](SYSTEM_DESIGN.md) 与基线代码为准；每个批次实际改变运行行为时，须在同一提交同步更新 `SYSTEM_DESIGN.md`、实现代码与回归测试。

**第一批实施说明**（`1A-01..03`、`1B-01..04`、`1C-01..04`）。第 2.1 节替代早期协作指南 §7.2 中同键异内容一律冲突的描述。服务端通过 `bot_message_requests_v2` 与 `bot_delivery_projection_v1` 声明能力。历史员工来源 `human` 与 `principal` 均只回复原线程。已有线程的 v1 请求保留旧回执语义，首发及任一端为 v2 的请求严格比对摘要。未记录来源的历史首发不跨线程猜配。只有尚未启动且通过复核的队列行可恢复，不能重新创建已受理的收件任务。回归见 [bot_delivery_reconciliation](../../crates/ea-gateway/tests/bot_delivery_reconciliation.rs)。

**第二批实施说明**（`3A-01..04`）。仅已有 v1 线程支持显式 `action_required=true`，需要执行的消息使用 `question` 或 `delegation`。Git 隔离失败在推理前拒绝子任务，含新文件的非空差异归档到 `subagent_patches/<sub_id>.patch`。手动门禁可指定有权读取且未绑定项目的部门受管会话。其他情况由运维在 `<data_dir>/rd_mirrors/<BLAKE3(department_id)>/<BLAKE3(repo)>` 准备部门镜像，对原始 UTF-8 标识计算小写十六进制摘要。仅此运维受控仓库可在本地缺失时从配置的 `origin` 抓取。目标缺失转人工。各审核岗位获得独立分离头检出与离线回执。Webhook 配置通过 `pregate_short_circuit`（默认 true）控制新增行泄密拦截。离线公告确认严重漏洞且版本精确的直接 npm 运行依赖自动阻断，版本不确定项与开发依赖保留给审核。新提交在 Webhook 去重受理事务内取代同分支或同一 PR 的旧运行，取消令牌按流水线唯一工作流 ID 索引。普通读取每主机共享三个并发槽，门禁回写每部门每主机保留两个并发槽，429 与 5xx 最多尝试三次。见[网关测试](../../crates/ea-gateway/tests/rd_pipeline_shared_specs_and_gitea_gates.rs)。

**第三批实施说明**（`2A-01..02`、`2B-01..04`、`2C-01..04`、`U-01..02`）。[网关工作归属](../../crates/ea-gateway/src/collaboration/mod.rs) 将业务根与执行链分开记录。通过 `[collaboration]` 选择 `department_ids`，空列表表示全部部门。`work_enabled` 默认关闭，`budget_mode` 默认为 `off`，可先启用 `observe`。`max_active_work_items_per_root` 为零时从本地推理池推导上限。开启后每代只允许一名指定执行人操作。已登记的文件、补丁、Office、Shell 和共享发布适配器在写入前复核归属，未登记的写入需人工复核。结果不明时保留资源锁。每次实际发送分别预留生成额度。思考量属于生成总量，缺少明细时按每个 Token 四个 UTF-8 字节估算。桌面策略编辑要求 `collab_policy_revision_v1` 和强 ETag。参见[认证入口和推理测试](../../crates/ea-gateway/tests/collaboration_governance.rs)及[事务测试](../../crates/ea-gateway/src/collaboration/tests.rs)。

**第四批实施说明**（`3B-01`、`3B-02`）。每次验收均新建会话，由主机构造包含已授权锁定需求、本地检出和离线预检回执的提示。[EvidenceEnvelope](../../crates/ea-gateway/src/evidence.rs) 将原始工具信号与最多 1024 字节的点评分开，同一工具、输入、输出和提交元组只计一次。[规则生命周期](../../crates/ea-extensions/src/memory/lifecycle.rs) 限制教学和群聊档案各最多 12 条有效规则、3200 个 UTF-8 字节。升级时优先保留最新规则，超出部分归档至 `memory_rule_archive`。临时教学必须有人类原文期限标记，仅可选择 7 或 14 天。过期行立即退出召回，访问时转入 `memory_expired` 并确定性重建摘要。空闲整理仅可追加 `[bot_hypothesis]` 日志（10 条，7 天）。参见[工作流测试](../../crates/ea-gateway/tests/workflow_gateway_host.rs)及[规则测试](../../crates/ea-gateway/tests/rule_lifecycle.rs)。

**第五批实施说明**（`3C-01`、`3C-02`）。[工作流调度](../../crates/ea-core/src/workflow.rs) 使用引擎日志序号，保留已存 v1 脚本供回放。标准 v2 并发检查两份分离头工作树，推理由调度器限流，全部验收命令共享 `inference.max_heavy_test_runners`（启动前设置为 1–4，默认 1）。[群聊路由](../../crates/ea-gateway/src/dispatch.rs) 隔离只读顾问与主执行人。例程绑定可配置同岗位有序名单 `rotation_agent_ids`。[共享缺陷](../../crates/ea-gateway/src/bot_conversations/findings.rs) 通过 `POST /api/departments/{id}/shared-findings` 或门禁 `bot_message_send.payload_ref`（`kind=finding`）提交 `repo`、`file_path`、`symptom_digest`、`target_commit_sha` 和 `tool_digest`。门禁也可通过 JSON `body` 提交 `kind=finding`、`file_path` 和 `symptom`，由宿主计算症状摘要并绑定当前仓库、SHA 和最近的本地证据回执。[升级处理](../../crates/ea-gateway/src/collaboration/progress.rs) 在规格歧义时暂停，等待员工裁决并锁定新版本。策略阻断交部门负责人。连续三次无进展交接或十分钟内六次审批请求会停止自动执行。`GET /api/departments/{id}/rd-pipeline/status` 返回每次运行的指标。准备时间从流水线创建开始，解码时间包括排队后的服务开销，无分母时占比为空。通过 `python3 scripts/rust-test.py --scope case -p ea-gateway --test workflow_gateway_host --test collaboration_governance` 执行[交叠与回放测试](../../crates/ea-gateway/tests/workflow_gateway_host.rs)和[治理测试](../../crates/ea-gateway/tests/collaboration_governance.rs)。

---

## 0. 核心部署前提与架构约束

### 0.1 首要算力前提：企业内网私有化部署 + 本地开源模型算力优先

`EnterpriseAgent` 面向**企业内部私有化落地**，算力底座优先采用**本地部署的开源权重模型**（通过 `OpenAiCompat` 对接 Mac Studio 256 GB `mlx-lm` / `llama.cpp`，或企业内网 GPU 服务器上的 `vLLM` / `SGLang`，主力模型通常为 14B–70B 稠密模型或 30B–235B MoE 模型，且 [deploy/enterprise.example.toml](../../deploy/enterprise.example.toml) 中 `enterprise.cloud_fallback_enabled = false`）。

将 Anthropic 两篇多智能体报告（*Evidence from scaling agents at Anthropic*，2026-12-15；*The political economy of multi-agent governance*，2026-12-09 含附录 A–D）的实证结论映射到**本地开源算力物理边界**，必须遵守以下五条硬法则：

1. **物理并发槽位稀缺（`max_in_flight = 1..4`）与延迟幂律（$T(N) = t_0 + W / N^\lambda$）**：
   - 本地 GPU / 统一内存推理池等同于报告中的“单台共享显微镜”硬件瓶颈：在 `max_in_flight = 1` 的单槽池上并发拉起多个纯推理智能体，**LLM 墙钟加速为零**，反而要白付 **2.5 倍前期建上下文（$t_0$）Token 开销**、反复驱逐 KV Prefix Cache，并饿死员工前台短问答（违反 `TTFT P95 <= 10s` 指标）。
   - **设计法则**：显存预算优先保障**单个更强的本地主力模型低并发运行（`1..2` 槽）**，绝不用海量小模型盲目组群。并行度仅用于**重叠 CPU/磁盘工具 I/O 与本地 GPU 推理**（例如 `@qa-verifier` 在后台跑 `run_shell` 编译测试期间不占 GPU，`@secops` 同时利用空闲本地 GPU 完成安全审计推理），纯推理分支严格受 `inference.max_in_flight` 限制。
2. **强制保护本地 KV Prefix Cache 命中率**：
   - 本地推理的首字延迟（Prefill TTFT）高度依赖前缀缓存。静态工具定义（[crates/ea-core/src/session.rs](../../crates/ea-core/src/session.rs#L1157) 中的 `full-v1`、`full-v2`、`full-v3`）与 `STATIC_SYSTEM_PROMPT` **必须保持字节级冻结一致**。所有动态协作状态、锁定规格 `shared/specs/*@vN`、盲评范围与证据信封一律置于用户/工具消息尾部注入。
3. **零提示词礼仪依赖（防范附录 B“Haiku Table B3”并发重做故障）**：
   - 中量级本地开源模型的多方心智理论（Theory of Mind）较弱。在无硬约束的群聊或简单超时锁下，小模型重复执行不可逆外部动作的比例高达 **97%–100%**，且极易违背 *“Do not reply to this notice”* 等软提示词引发无限礼貌回复循环。
   - **设计法则**：一切协调必须由 **Rust + SQLite 事务状态机**强制执行。纯通知（`notice`）与终态结果（`result`）必须 **0 次 LLM 调用**直接落库；租约超时的工作项必须在核对外部动作回执后，按 `owner_epoch` **确定性单推给 1 名候选岗位**；群聊同时 `@mention` 多个岗位时，必须指定 **1 名主责执行人（`primary_actor`）**，其余同轮成员强制降为只读会诊态（`Advisory`）。
4. **紧凑上下文窗口（`16K–32K`）放大规则膨胀与信息级联危害**：
   - `interactive_context_tokens = 16384` 与 `task_context_tokens = 32768` 无法承受无上限的规则堆积（报告实测 `20:1` 只增不删）或冗长的前序智能体辩解点评（共享讨论板曾导致 **69%–92%** 的从众错误率，即便原文引用加点评仍高达 **68%–91%** 错误）。
   - **设计法则**：强制实施规则条数/字节硬上限与日落有效期（Sunset TTL，`expires_at_ms`）；首轮独立验收采用**盲评采证隔离（Blind Evidence-First Review）**剥离开发者自述与同伴点评；并在唤醒本地 LLM 评审前先跑 **0-Token Rust 确定性预检门禁**。
5. **思考推理 Token（`<think>`）独立计量与反官僚进展熔断**：
   - 本地开源推理模型（如 DeepSeek-R1 / Qwen3 Thinking 等）输出的 `reasoning_content` 会消耗大量解码时间与生成配额。账本必须显式记录 `reasoning_tokens` 与本地池排队耗时 `pool_wait_ms`，并通过**进展锚定熔断器（Progress-Anchored Circuit Breaker）**拦截无实质进展（`head_commit`、`shared_versions`、人类澄清均未推进）的多岗空转循环与审批风暴。

---

### 0.2 不可突破的仓库级红线（[SYSTEM_DESIGN.md](SYSTEM_DESIGN.md) & [DEVELOPMENT_CONVENTIONS.md](../../DEVELOPMENT_CONVENTIONS.md)）

1. **冻结协议字节摘要**：`full-v1`（`legacy_full`）与 `full-v2` 静态工具摘要及提示词快照严格冻结（`cargo test --locked -p ea-core --test desktop_legacy` 必须通过），`full-v3` 保持向后兼容。
2. **服务端鉴权与三级记忆分舱**：网关解析认证主体（`PrincipalRecord`），可见、可调用、可管理、可审批、可写记忆分别校验；模型文本无任何授权效力。个人 Boro、Team Bot、群聊 Boro（`group_boro:<group_id>`）严格隔离。
3. **受保护 Git 引用与桌面单跳来源**：`GitRelay`（[crates/ea-sandbox/src/git_relay.rs](../../crates/ea-sandbox/src/git_relay.rs)）无条件拦截向 `main`、`master`、`release/*`、`hotfix/*`、`refs/tags/*` 的推送与远端删除；桌面单跳授权（[crates/ea-gateway/src/desktop_origin.rs](../../crates/ea-gateway/src/desktop_origin.rs#L85)）绝不因 `collab_root_id`、群聊或工作流标签而放宽。
4. **SQLite 单写事务锁序**：各存储通过不同连接打开同一 SQLite 文件（[crates/ea-gateway/src/lib.rs](../../crates/ea-gateway/src/lib.rs#L217)）。持有写事务（`BEGIN IMMEDIATE`）期间严禁再拿第二把存储写锁或等待网络、LLM、会话加载 I/O；先在事务外准备外部信息，事务内复核版本与权限，提交后再发失效广播。
5. **桌面端 UI 与三语国际化规范**（凡触及 `apps/desktop`）：
   - 严禁硬编码任何可见文本；所有新增/修改词条必须同步覆盖 `en-US.ts`、`zh-CN.ts`、`ja-JP.ts` 且占位符严格一致；
   - 界面组件、状态胶囊、图标与三语词条**严禁使用任何 Emoji**（使用 SVG、CSS 图形或本地化文字）；
   - 前台通知 Toast 固定在主内容左下角，不使用 `"X"` 关闭符号；
   - 提交前必须通过 `cd apps/desktop && npm test && npm run smoke`。

---

## 1. 统一演进批次与依赖顺序

鉴于当前 `14676a5` 基线上 [MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md](MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md)（`1A–2C`）尚未合入代码，而研发门禁流水线 [crates/ea-gateway/src/rd_pipeline.rs](../../crates/ea-gateway/src/rd_pipeline.rs)（[RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md](RD_PIPELINE_SHARED_SPECS_AND_GITEA_PR_GATES_DEV_GUIDE.md)）已经上线，按以下无环依赖顺序分 5 批交付：

| 批次 | 实施范围 | 前置依赖 | 核心交付价值 |
| --- | --- | --- | --- |
| **批次 1（`1A + 1B + 1C`）** | 三方精确回复、`_new` 首发幂等、投递/运行/验收三态分离对账 | 基线 `14676a5` | 精确路由（含人类来源回信）、`bot_message_requests` 去重与 409 冲突、`bot_delivery_projection.rs` |
| **批次 2（`3A` 本地算力护盾）** | 纯 `notice`/`result` 零推理落库、子智能体 `worktree` 失败关闭、`rd_pipeline` 0-Token 预检、精确 `target_commit_sha` 校验、同 PR 旧 SHA 抢占取消、Gitea 高优回写保留通道 | 批次 1（`1C`） | 立即保护已上线的协作收件箱与研发门禁，消除本地单槽 GPU 空耗与远端配额挤占 |
| **批次 3（`2A + 2B + 2C` 本地校准版）** | `TrustedOrigin`（`collab_roots`）、单候选原子认领 `collab_work_items` + `collab_operations` 回执对账、含 `reasoning_tokens` 与 `pool_wait_ms` 的持久 `CollabMeter` | 批次 1 & 2 | 跨入口可信溯源、零重复外部写、适配本地思考模型与紧槽位池的持久预算控制 |
| **批次 4（`3B` 防级联与规则治理）** | 盲评采证隔离会话与原始证据信封；`team_memory` + `group_boro` 规则硬上限（`12` 条 / `3200` 字节）、Sunset TTL（`expires_at_ms`）、空闲执行且防 Bot 升格的群记忆整理 | 批次 2 | 消除共享讨论板 69%–92% 从众级联，防止规则只增不减撑爆本地 `16K–32K` 窗口 |
| **批次 5（`3C` I/O-推理重叠与组织协同）** | `workflow.rs` 有界并发 `SpawnAgent` + 本地重测试信号量、`parallel([qa_gate, secops_gate])`、群聊 `Primary Actor + Advisory`、部门轮值表、`report_shared_finding`、争议三分类直通、进展熔断与 $\lambda/t_0$ 遥测 | 批次 3 & 4 | 在 1–4 槽本地 GPU 上通过 CPU 测试与 GPU 推理重叠获得真实提速，杜绝官僚死循环 |

---

## 2. 第一、第二阶段（`1A–2C`）符号与事务对齐摘要（本地算力校准）

本节将 [MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md](MULTI_AGENT_COLLABORATION_PHASE_1_2_DEV_GUIDE.md) 的设计精确锚定到 `14676a5` 代码符号与本地开源算力约束：

### 2.1 第一阶段（`1A`、`1B`、`1C`）—— 精确路由、建会话前幂等与投递对账

1. **`1A` 精确回复目标解析（[crates/ea-gateway/src/bot_conversations.rs](../../crates/ea-gateway/src/bot_conversations.rs) `resolve_reply_destination_tx`）**：
   - 修复当前 `reply_bot_message`（`#L1756`）传空目标、`send_bot_message`（`#L1373-L1383`）按 `ORDER BY joined_at_ms ASC LIMIT 1` 猜测收件人导致的三方错投问题。
   - 携带 `reply_to_message_id` 时，严格按同线程被引用消息的 `sender_id` 路由，核验答复者确为原消息受众且在 `visible_from_seq` 可见范围内，`depth = parent_delivery.depth + 1`。
   - 显式 `target` 与被引用发送者不一致返回 `409 Conflict`；原发件 Bot 已归档/停用时保留原 ID 并转 `needs_human_review`（严禁自动替补同岗其他 Bot）；原发件人为人类员工（`sender_type == "principal"`）时仅在原协作线程落库答复（`destination_kind = Some("thread")`、`target_job_code = "human"`、`delivery_id = ""`、`target_agent_id = ""`、`status = "persisted"`，不建 `bot_deliveries` 或 `bcw_` 会话，不扩大附件授权）。
   - 线程读取（`#L1782`）严格按成员 `visible_from_seq` 过滤消息与附件。

2. **`1B` 建会话前请求身份表（`bot_message_requests`，[crates/ea-gateway/src/bot_conversations.sql](../../crates/ea-gateway/src/bot_conversations.sql)）**：
   - 新增 `bot_message_requests(scope_key, request_key, request_digest, request_version, message_id, created_at_ms, PRIMARY KEY(scope_key, request_key))`，`HttpSendMessageReq`（`#L2551`）支持可选 `request_version`（`1` 或 `2`）。
   - `_new` 首发成功在同一 `BEGIN IMMEDIATE` 事务内同时写入 `"_new"` 作用域与新 `conversation_id` 作用域两条键映射，跨重启与换线程 ID 重试均返回 `deduplicated = true`。
   - 兼容策略：已知线程在旧协议 `v1` 下保留既有测试（[crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L1024)）同键换正文返回旧消息的行为；**所有带键 `_new` 首发**及 **`v2` 请求**在 `request_digest` 不一致时均返回 `409 Conflict`（`request_key_conflict`）；`v2` 拒绝 `_new` 混传已有 `conversation_id`（`400 Bad Request`）。

3. **`1C` 投递与运行原子绑定及三态投影（`crates/ea-gateway/src/bot_delivery_projection.rs`）**：
   - 严格区分**投递状态**（`bot_deliveries.status`）、**执行状态**（`task_runs.state` + `revision`）与**业务验收状态**（`pending | passed | needs_review | failed | not_required | unknown`）。
   - 通过内部 `InboxAdmission` 在 `TeamBotQueues::submit_inner_with_ids`（[crates/ea-gateway/src/team_bot_queue.rs](../../crates/ea-gateway/src/team_bot_queue.rs#L717)）同一写事务中插入 `task_runs`、`queue_entries` 并条件绑定 `bot_deliveries.run_id`。
   - 300 秒监听结束不代表运行失败；`waiting_approval / waiting_input / waiting_child / verifying` 保持在途跟踪。若模型仅口头回复“收到”而无工具验证证据，`BotDeliveryReceiptView` 返回 `status: "completed"`, `run_state: "needs_review"`, `verification_status: "needs_review"`, `reason_code: "missing_verification"`, `can_retry: false`。

---

### 2.2 第二阶段（`2A`、`2B`、`2C`）—— 可信根任务、单候选认领与本地推理计量

新增 `crates/ea-gateway/src/collaboration/{mod.rs, schema.sql, origin.rs, work.rs, effects.rs, budget.rs, projection.rs}`：

1. **`2A` `TrustedOrigin` 与 `collab_roots`**：
   - 仅从服务端核验的在途父运行（`Run::current()`）、已认证员工会话、已发布工作流运行或按 `routine_id + schedule_key` 去重的部门例程派生 `collab_root_id`，拒绝伪造或过期父 UUID。后台收件从持久消息绑定恢复计量归属，绝不伪造 `task_runs` 父行或放宽 `desktop_origin.rs`。
2. **`2B` 单候选原子认领与副作用对账（本地小模型防冲锋约束）**：
   - 建立 `collab_work_items`、`collab_dependencies`（递归 CTE 拒环）、`collab_work_runs`（每代次唯一 `executor`）、`collab_operations` 与 `collab_operation_events`。
   - **本地算力硬约束**：`try_assign_tx` 每次 `owner_epoch` **仅向 1 名确定性有效候选推送**，严禁广播唤醒多个本地 Bot 争抢。租约过期或岗位离线时先查 `collab_operations`：凡存在 `in_flight` 或 `unknown` 外部写操作，一律留在 `review` 待人工或只读对账，禁止直接换人重做。员工新输入（`record_session_input`）推进 `collab_roots.revision` 并即时冻结旧代次 `EffectPermit`。
3. **`2C` 适配本地推理池的持久预算账本（`CollabMeter`）**：
   - 为部门协作策略增加 `collab_policy_revisions` 与 `ETag` / `If-Match` 并发保护（修复桌面管理台 [admin-console-panel.tsx](../../apps/desktop/src/renderer/views/modals/admin-console-panel.tsx#L208) 硬编码写回 `4` 和 `200000` 的覆盖问题）。
   - `DaemonConfig` 新增 `[collaboration]`：`inference.max_in_flight == 1` 时纯推理活跃分支默认上限为 `1`（仅允许 `3C` 含重工具 I/O 的门禁步骤重叠至 `2`），多槽本地池默认 `min(4, inference.max_in_flight)`。
   - `collab_model_attempts` 除预留/结算生成量外，独立持久化 `reasoning_tokens`（从本地推理模型 `reasoning_content` 提取或统计）与 `pool_wait_ms`（本地 `ScheduledLlmClient` 排队耗时）。

---

## 3. 第三阶段详细设计：面向本地开源模型的多智能体治理与受控扩展（`3A`、`3B`、`3C`）

### 3.1 批次 `3A` —— 本地算力零浪费护盾、Worktree 失败关闭与研发门禁公地防耗尽

#### 3.1.1 纯通知（`notice`）与终态结果（`result`）零推理落库
- **现状痛点**：[crates/ea-gateway/src/bot_conversations.rs](../../crates/ea-gateway/src/bot_conversations.rs#L2432-L2493) 将 `notice` 和 `result` 送入 `TeamBotQueues` 发起完整模型轮次，仅用提示词要求“不要回复”。在单槽本地 GPU 上既阻塞前台用户，又常因中量级开源模型违背禁令礼貌回信而引发死循环。
- **改造要求**：
  1. 清理生产者与测试夹具（含 [crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs](../../crates/ea-gateway/tests/bot_conversations_shared_artifacts.rs#L146)）：凡需对方执行或答复的消息统一改发 `delegation` 或 `question`。
  2. `BotMessageSendRequest` 增加内部 `action_required: Option<bool>`（新线程 / `v2` 下 `notice` 与 `result` 默认 `false`）。
  3. `drain_bot_deliveries_once` 对 `!action_required` 的 `notice` / `result` 仅在事务内将 `bot_deliveries.status` 置为 `completed`、同步关联的 `task_state` 摘要引用并发出 `bot_conversations` 失效广播，**0 次调用 `ScheduledLlmClient` 或 `TeamBotQueues`**。

#### 3.1.2 本地子智能体 Worktree 隔离失败关闭（Fail-Closed）
- **现状缺陷**：[crates/ea-core/src/tools/enterprise.rs](../../crates/ea-core/src/tools/enterprise.rs#L931-L940) 在请求 `isolation == "worktree"` 且 `WorktreeGuard::create` 失败时，静默回退至父工作区 `env.workspace_cwd`，但 `use_worktree` 仍为 `true`（`#L986` 仍开放写文件），破坏隔离边界。
- **改造要求**：
  - 当请求 `use_worktree` 而 `WorktreeGuard::create` 失败时，立即发送 `EventMsg::SubagentUpdate { status: "failed", .. }` 并返回工具错误（`is_error = true`），**0 次模型调用、0 次文件写入**。
  - `WorktreeGuard` 清理前将非空候选差异（`git diff HEAD`）归档至 `<data_dir>/subagent_patches/<sub_id>.patch` 备查，并在回归测试中断言父目录 `git status --porcelain` 零变化。

#### 3.1.3 `rd_pipeline` 0-Token 确定性预检、精确 SHA 核验、同 PR 旧提交抢占取消与连接器保留通道
修改 [crates/ea-gateway/src/rd_pipeline.rs](../../crates/ea-gateway/src/rd_pipeline.rs)、[crates/ea-gateway/src/rd_pipeline.sql](../../crates/ea-gateway/src/rd_pipeline.sql) 与 [crates/ea-gateway/src/run_verifiers.rs](../../crates/ea-gateway/src/run_verifiers.rs)：

1. **同分支/同 PR 新提交自动抢占取消（`Supersede-and-Cancel`）**：
   - 在 `GatewayState` 维护活跃流水线的 `CancellationToken` 映射（`rd_pipeline_cancels`）。
   - 当同一 `(department_id, repo, branch)`（或同一 `pr_number`）收到更新 `target_commit_sha` 的触发请求时，自动查找仍处于 `queued` 或 `running` 的旧 SHA 流水线，将其标记为 `verdict = 'superseded'` 并触发取消令牌，立即从本地推理池与岗位队列回收算力。
2. **精确 `target_commit_sha` 检出与账本 SHA 一致性校验**：
   - 为门禁准备精确检出到 `target_commit_sha` 的隔离只读/临时 Worktree（无法解析该提交时直接返回 `needs_review`，原因码 `missing_target_commit`）。
   - 在 `hydrate_pipeline_run_view`（`rd_pipeline.rs#L902-L990`）与 `verify_engineering_delivery`（`run_verifiers.rs#L64-L147`）中，当 `row.target_commit_sha != "HEAD"` 时强制核对步骤账本实测 `head_commit` 与 `target_commit_sha` 一致；若测试在漂移提交上运行，降级为 `needs_review`（`commit_sha_mismatch`），绝不放行 `ready_for_merge`。
3. **唤醒本地 LLM 前的 0-Token Rust 确定性预检（`run_deterministic_rd_pregate`）**：
   - 在启动 `qa_gate` 与 `secops_gate` 模型会话前，宿主直接对 `target_commit_sha` 增量变更执行纯 Rust 确定性检查：增量硬编码凭证扫描（`scan_artifact_for_secrets`）、内置依赖漏洞可达性扫描（`ea_core::vuln_scan`）及可选部门快速编译预检。
   - 若确定性发现私钥/Token 泄露（默认开启短路 `pregate_short_circuit = true`），直接将机器证据写入 `workflow_step_ledger`、裁决 `changes_requested` 并回写 Gitea，**0 次本地 LLM 唤醒**；通过时将紧凑 JSON 预检回执注入 `@secops`，避免模型重复浪费工具轮次。
4. **强制本地 Git 快照读与 Gitea 高优回写保留通道**：
   - 门禁评审会话挂载本地 `target_commit_sha` Worktree 与锁定规格后，默认屏蔽远端 Gitea PR Diff 读取类 MCP 工具（消除模型重复请求远端 API）。
   - 为出站 Gitea 调用（`sync_verdict_to_gitea` vs 普通 `BuiltinGitea` 读取）建立按 `(department_id, gitea_host)` 隔离的双通道限流器：为 `statuses/{sha}` 与 `pulls/{pr}/reviews` 回写预留至少 `40%` 配额（配专用高优信号量与 HTTP `429/502/503` 三次指数退避重试）；同时将无头 Webhook 门禁推理归入非交互调度优先级，保障员工前台聊天优先抢占。

---

### 3.2 批次 `3B` —— 防信息级联盲评协议与本地紧凑上下文规则生命周期治理

> **与 [SYSTEM_DESIGN.md](SYSTEM_DESIGN.md)（§2、§3.1、§4）的冲突核对与保留边界**：
> - **原约定**：(1) `workflow_host.rs#L658` 在同一工作流运行内按 `{agent_id}:{ro|rw}` 复用 `wfs_` 会话；(2) `team_memory.rs#L115` 仅读取前 24 条 `admin_coaching` 且无总量上限与自动到期；(3) `group_room.rs#L418` 每轮非 Mock 群聊后启动单 LLM 整理 `bot_replies` 并允许写入 `MemoryTier::Profile`。
> - **严格保留的边界**：仅认证 `SystemAdmin` / `TeamBotAdmin` 本人私聊可触发 Team Bot 教学；模型仍无权自拟规则正文或删除手工记录；`group_boro:<group_id>` 与个人 Boro 档案严格隔离；`full-v1/v2/v3` 静态工具字节摘要不变。
> - **替代与扩展约定（随批次 `3B` 代码同提交更新 `SYSTEM_DESIGN.md` §2、§3.1、§4）**：独立核验岗位采用首轮盲评最小上下文；`admin_coaching` 与群 `Profile` 规则实施硬条数/字节上限及可选 `expires_at_ms` 日落过期，过期或撤回时立即确定性重建摘要；群记忆后台整理改为空闲触发且严禁将未确认的 `bot_replies` 升格为 `Profile` 规则。

#### 3.2.1 盲评采证隔离与原始证据信封（`EvidenceEnvelope`）
1. **核验门禁独立盲评会话（[crates/ea-gateway/src/workflow_host.rs](../../crates/ea-gateway/src/workflow_host.rs#L652-L686)）**：
   - 执行 `qa` 或 `secops` 门禁步骤时，不再跨评审轮次复用含旧结论的 `wfs_` 会话，且**严禁在首轮提示词中注入 `@dev-engineer` 的自评陈述（`summary`）或另一评审岗的主观点评**。
   - 首轮动态尾部仅注入：(a) 锁定规格 `shared/specs/<slug>.md@v<N>` 及结构化验收条目；(b) `target_commit_sha` 隔离工作区路径与确定性 `git diff --stat` 变更清单；(c) `3A` 机器预检回执。
2. **原始信号与点评物理分栏（Quotes-Only Evidence Envelope）**：
   - 在 `workflow_step_ledger` 与 `result` 类协作消息中拆分 `raw_signals`（`head_commit`、工具输入输出摘要、退出码、失败检查项 ID、漏洞/密钥计数）与 `commentary`（转发给下游智能体时硬截断至 `1,024` UTF-8 字节以内，防止撑爆本地 `16K–32K` 上下文）。
   - 多智能体联合验收时按 `(tool, input_digest, output_digest, head_commit)` 去重，重复引用同一条测试回执只计 **1** 份证据源。

#### 3.2.2 规则膨胀治理：硬容量上限、日落 TTL 与群共识防污染
1. **规则簿硬上限（`12` 条 / `3,200` 字节，[crates/ea-core/src/team_memory.rs](../../crates/ea-core/src/team_memory.rs) & [crates/ea-extensions/src/memory/](../../crates/ea-extensions/src/memory/)）**：
   - 将 `team_memory::classify`（`#L115`）的 `.take(24)` 改为读取当前全部未过期活跃 `admin_coaching` 记录（上限 `MAX_ACTIVE_COACHING_RULES = 12`，`MAX_ACTIVE_COACHING_BYTES = 3200`）。
   - 达到上限时：允许 `Selection::Revise { index }` 原地合并替换旧规则；对新增 `Selection::Add {}` 返回确定性 `Status::CapReached`，由系统提醒引导智能体如实告知管理员“当前岗位活跃规则已满（12/12），请指定要替换或归档的旧规则”。
2. **临时规则日落有效期（`expires_at_ms`）与撤回级联重算**：
   - `memories` 表幂等迁移新增可空列 `expires_at_ms INTEGER`。
   - `team_memory::Selection` 在 `Add` / `Revise` 上仅支持可选枚举 `ttl_days: Option<u16>`（长期规范为 `null`；仅当管理员原文经服务端确定性正则确认包含*“本周 / 节前 / 暂时 / 先别 / temporarily / this sprint / until Friday”*等时效词时允许取 `7` 或 `14`，模型依然无法自拟任何存储文本或键）。
   - 召回与摘要生成自动过滤 `expires_at_ms <= now_ms()` 的过期规则；任何规则发生过期、修订或删除时，立即调用 `render_deterministic_summary` 刷新 `team_context_summary`，阻止撤回规则残留在缓存摘要中。
3. **群聊 Boro 记忆整理护栏（[crates/ea-gateway/src/group_room.rs](../../crates/ea-gateway/src/group_room.rs#L405-L598)）**：
   - `spawn_group_llm_consolidation` 严格遵守 `background_idle_only`：本地推理池有在途任务时仅合并入 `group_batches`，待空闲时再整理。
   - **仅经认证人类群主/管理员发言确认的决定**可写入 `MemoryTier::Profile`（上限 `12` 条）；`bot_replies` 仅允许写入带 `[bot_hypothesis]` 标记、最多滚动保留 `10` 条且默认 `7` 天过期的 `MemoryTier::Log`，彻底阻断智能体猜测在群内自我强化为永久群规。

---

### 3.3 批次 `3C` —— 本地槽位感知的 I/O–推理重叠并行、群聊单主责/轮值表与反官僚熔断

#### 3.3.1 打通 `xai-workflow` 确定性 `parallel([...])` 实现 CPU 测试与本地 GPU 推理重叠
- **现状瓶颈**：底层 [vendor/grok-build/xai-workflow/src/engine.rs](../../vendor/grok-build/xai-workflow/src/engine.rs#L50-L101) 已原生实现序号预留（`reserve_seqs`）的 `parallel([...])`，但 [crates/ea-core/src/workflow.rs](../../crates/ea-core/src/workflow.rs#L163-L180) 在单个 `host_rx.recv()` 循环内同步 `.await` 了 `h.spawn_agent(opts)`，且 [crates/ea-gateway/src/workflow_host.rs](../../crates/ea-gateway/src/workflow_host.rs#L744) 用运行期到达序 `step_counter.fetch_add(1)` 生成 `step_key`。
- **改造要求**：
  1. 将 `xai-workflow` 的确定性调用序号传入 `WorkflowHost::spawn_agent` 生成确定性 `step_key`，消除异步完成顺序对重放账本的影响。
  2. `crates/ea-core/src/workflow.rs` 使用有界信号量 `workflow_parallel_semaphore` 并发 `tokio::spawn` 处理 `SpawnAgent`：对含工具 I/O 的门禁步骤（`qa_gate` + `secops_gate`）在 `max_in_flight == 1` 时也允许并发度 `2`（使 CPU 测试与 GPU 推理重叠），纯推理无 I/O 分支则严格不超过 `inference.max_in_flight`。
  3. 增加宿主机 `heavy_test_runner_semaphore`（单机默认 `1`，可配 `1..4`）包裹门禁后台重型编译测试 `run_shell`，防止并发 `cargo test` / `npm test` 打爆本地内存与磁盘，同时允许 `@secops` 在 `@qa-verifier` 跑测试期间顺畅使用空闲本地 GPU。
  4. `rd_pipeline.rs` 注册 `standard_rd_gate_script` `v2`（保留 `v1` 历史重放兼容），让 `qa_gate` 与 `secops_gate` 在各自独立的精确 `target_commit_sha` Worktree 上通过 `parallel([...])` 执行。

#### 3.3.2 群聊多 `@mention` 单主责制、部门值班轮值表与公共缺陷旁路上报
1. **群聊 `Primary Actor + Advisory Peers`（[crates/ea-gateway/src/dispatch.rs](../../crates/ea-gateway/src/dispatch.rs#L29-L81) & [crates/ea-gateway/src/group_room.rs](../../crates/ea-gateway/src/group_room.rs#L988-L1152)）**：
   - 当单轮显式点名 `targets.len() > 1` 时，网关确定性指定 `targets[0]`（或被引用回复目标）为本轮 `PrimaryActor`，其余 `targets[1..]` 本轮强制覆写为只读会诊态（`AgentMode::Plan`、不签发外部写 `EffectPermit`），动态注入 `<group_turn_assignment primary_actor="@{handle}" your_role="primary_actor|advisory_readonly" />`，并在 `GroupMemberActivity` 与桌面端三语无 Emoji 状态胶囊中区分“主责执行 / 会诊建议”。
2. **部门例程确定性轮值表（`duty_roster`）**：
   - 支持在 `department_routines`（[crates/ea-gateway/src/proactive.rs](../../crates/ea-gateway/src/proactive.rs)）配置有序轮值岗位列表 `rotation_agent_ids`，按触发序号确定性轮转；当值岗位停用/离线时，在确认该周期无未决外部写操作后自动顺延至下一活跃岗位。
3. **零副作用公共缺陷旁路上报（`POST /api/departments/{id}/shared-findings`）**：
   - 在不触碰 `full-v1/v2/v3` 冻结静态工具摘要的前提下，新增鉴权接口 `POST /api/departments/{id}/shared-findings`（并支持通过协作消息结构化 `payload_ref` `kind = "finding"` 或可选 `full-v4` 暴露），按 `(department_id, repo, file_path, symptom_digest)` 幂等归并专职岗位在锁定规格任务中顺带发现的基线缺陷或脆弱测试，既不污染当前交付分支，也不遗漏隐患。

#### 3.3.3 争议三分类一轮直通、反官僚进展熔断与本地扩展因子（$\lambda / t_0$）遥测
1. **争议三分类直通（禁止本地 GPU 跑 6 轮空口辩论）**：
   - 协作退回与评审拒绝支持可选 `dispute_kind`：`evidence_mismatch`（附机器 `raw_signals` 退回执行岗修复）、`spec_ambiguity`（**第 1 轮立即暂停 Bot 间自动转发**，在原人类会话弹出 `ask_user_question` 交由员工拍板并升版 `shared/specs/*@v(N+1)`）、`policy_block`（直转审批或管理员）。
2. **进展锚定反官僚熔断器（Progress-Anchored Circuit Breaker）**：
   - 在 `collab_roots` 跟踪 `(handoff_hops_since_progress, last_progress_fingerprint)`（对最新 `head_commit`、`shared_versions` 摘要与人类输入序号求指纹）。连续 `>= 3` 跳无指纹推进，或单工作项 `10` 分钟内触发 `> 5` 次细粒度审批请求时，立即熔断为 `needs_human_review`（`no_progress_ceremony_loop` / `approval_storm_throttled`）。
3. **本地算力效能分解指标**：
   - 在部门研发门禁状态与管理台运维视图输出 `setup_ms`（$t_0$）、`pool_wait_ms`（本地推理池排队）、`tool_io_ms`（预检与测试耗时）、`llm_decode_ms`、`verification_token_share_pct`（健康区间 `15%–35%`）、`kv_cache_hit_pct` 与 `reasoning_token_share_pct`。

---

## 4. 回归测试矩阵与准出条件

在 `crates/ea-gateway/tests/` 补充覆盖以下确定性断言的集成测试套件：

| 用例编号 | 场景与故障注入 | 必须满足的确定性断言 |
| --- | --- | --- |
| `1A-01..03` | Dev/QA/SRE 三方引用回复、跨线程伪造引用、人类发信回复、原发件 Bot 归档 | 仅被引用发送者收到投递且 `depth = parent + 1`；Dev 零额外唤醒；人类回信零 `bot_deliveries`；归档目标转 `needs_human_review` |
| `1B-01..04` | 并发 `_new` 同键重试、重启后换线程 ID 重试、同键异正文（`v1` vs `v2`） | 仅 1 个线程、1 条消息、1 条投递；`_new` 与 `v2` 异正文返回 `409 request_key_conflict`；既有 `v1` 已知线程测试（`#L1024`）继续通过 |
| `1C-01..04` | 模型仅口头回复“收到”无工具实证；排队/审批跨过 300 秒；受理后内存入队前退出 | 投递可 `completed` 但验收为 `needs_review`（`missing_verification`, `can_retry = false`）；跨 300 秒在途运行绝不误判死信 |
| `3A-01` | `max_in_flight = 1` 本地模拟池下发送纯 `notice` 与终态 `result` | 投递直接收敛 `completed`，**LLM 调用次数为 0**；`delegation`/`question` 正常唤醒 |
| `3A-02` | `spawn_subagent` 请求 `isolation = "worktree"` 时注入创建失败 | 立即返回工具失败（`is_error = true`），**0 次 LLM 调用**，父工作区零修改 |
| `3A-03` | 同 PR 连续推送 `SHA_1` 与 `SHA_2` + 工作区 SHA 漂移 + 增量硬编码密钥泄露 | `SHA_1` 自动取消为 `superseded`；密钥泄露短路判定 `changes_requested` 且 **QA/SecOps 零 LLM 调用**；`head_commit != target_commit_sha` 降级 `needs_review`（`commit_sha_mismatch`） |
| `3A-04` | 普通读取打满 Gitea `429` 期间执行 `sync_verdict_to_gitea` | 高优保留写通道 + 退避重试成功回写提交状态与 PR 评审，不被只读流量饿死 |
| `2A..2C` | 伪造父 UUID；租约过期且存在 `unknown` 外部动作；含 `reasoning_content` 的 `1000/600/300` 并发额度预留竞争 | 伪造父被拒；`unknown` 动作进 `review`（零重复外部写、零多 Bot 冲锋）；持久额度预留跨重启零超发 |
| `3B-01` | `@dev-engineer` 输出误导性“全部通过”自评但边界失败，`@qa-verifier` 盲评 | `@qa-verifier` 输入中 Dev 自评字节数为 **0** 且使用全新盲评会话；重复引用同一工具摘要仅计 1 次 |
| `3B-02` | 管理员写入第 13 条教学规则；7 天临时封版规则到期；繁忙池下群聊产生猜测性 `bot_replies` | 第 13 条新增返回 `CapReached`（`Revise` 正常）；推进时钟过期后自动移出召回与 `team_context_summary`；`bot_replies` 永不生成 `Profile` 规则且繁忙时延后整理 |
| `3C-01` | `max_in_flight = 1` 下运行 `rd_branch_delivery_gate` `v2` `parallel([qa_gate, secops_gate])`（含 500ms shell 测试） | `secops` 推理与 `qa` Shell I/O 实现墙钟重叠；逆序完成下 `step_key` 完全确定；重测试信号量阻止双份并发编译抖动 |
| `3C-02` | 群聊同时 `@dev-engineer @secops @sre-ops`；4 跳无进展乒乓委派；`spec_ambiguity` 分歧 | 首位为 `PrimaryActor`、其余强制只读 `Advisory`；`spec_ambiguity` 第 1 轮即停辩论转人类澄清；第 4 跳无进展触发 `no_progress_ceremony_loop` 熔断 |

### 提交与推送前必跑验证命令

```bash
export NO_PROXY="localhost,127.0.0.1,::1${NO_PROXY:+,$NO_PROXY}"

# 1. 冻结静态工具与提示词字节摘要兼容校验
cargo test --locked -p ea-core --test desktop_legacy
cargo test --locked -p ea-core --lib

# 2. 协作、研发门禁、工作流、调度器与记忆治理定向集成套件
cargo test --locked -p ea-gateway \
  --test bot_conversations_shared_artifacts \
  --test rd_pipeline_shared_specs_and_gitea_gates \
  --test workflow_gateway_host \
  --test durable_run_recovery \
  --test team_bot_busy_delivery_e2e \
  --test leader_dispatch \
  --test group_boro_and_brain_docs \
  --test inference_accounting \
  --test inference_scheduler_e2e

# 3. Rust 全工作区测试（macOS 并发测试若遇系统 FSEvents 注册上限可加 --features notify/macos_kqueue 并记录输出）
cargo test --workspace --locked -j 4

# 4. 桌面端类型检查、三语与零 Emoji 单测/DOM 测试、打包构建与 Electron 冒烟测试
cd apps/desktop && npm test && npm run smoke
```

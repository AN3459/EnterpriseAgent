# Stage B 验收记录：随时继续发消息与前后端自动续接（Continuous Chat）

> **对应指南**：[BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md](BOT_CONVERSATIONS_SHARED_ARTIFACTS_AND_SANDBOXED_GIT_DEV_GUIDE.md) 第 6 节 & 第 9 节阶段 B
> **验证分支**：`main`
> **前置基线**：`5e53931`

---

## 1. 本阶段实际交付内容

### 1.1 协议与能力协商
- **`crates/ea-protocol/src/lib.rs`**：新增 `PendingAttachmentSpec`、`SessionInputState`、`InputAttachmentState`；为 `Op::UserTurn` 增加 `client_stream_id`、`client_seq`、`pending_attachments`；新增 `Op::AttachmentReady` 与 `EventMsg::{InputAccepted, InputRejected, InputConsumed, InputAttachmentUpdated}`。
- **`crates/ea-gateway/src/lib.rs`**：`capabilities_handler` 下发 `"continuous_chat_v1": true` 与 `"protocol_features": ["continuous_chat_v1"]`。
- **`apps/desktop/src/shared/ea-types.ts`**：完整镜像连续对话协议字段、慢附件就绪状态、`ContinuousSubmitReceipt` 及持久运行视图（`PersistedRunSummary`、`PersistedRunStep`、`PersistedRunApproval`）。

### 1.2 Gateway 持久化、并发控制与兼容性保护
- **`crates/ea-gateway/src/execution.sql` & `crates/ea-gateway/src/execution_store.rs`**：
  - 新增 `session_inputs` 与 `session_input_attachments` 表及索引。
  - 实现 `record_session_input`（基于 `blake3` 摘要实现 `(principal_id, session_id, client_message_id)` 幂等及 `409` 冲突检测）、`claim_unconsumed_inputs`（按 `server_seq` 认领未消费消息及已消费消息上后就绪的 `ready` 附件）、`invalidate_pending_approvals_for_session`（标记待审为 `invalidated`）、`complete_session_inputs_for_run`、`cancel_unconsumed_inputs_for_session`、`list_pending_session_inputs_for_recovery`。
- **`crates/ea-gateway/src/continuous_chat.rs`**：新增 `ContinuousSessionHub`、`GatewaySessionInputFeed`、`submit_continuous_user_turn`、`handle_attachment_ready`（支持慢附件就绪后自动触发后续模型通知）。
- **`crates/ea-gateway/src/team_bot_queue.rs`**：通过 `matching_lane_keys` 统一标准 lane 与部门只读 `:ro:<session_id>` lane 的 `is_busy` / `active_in_session` / `snapshot` / `cancel` 查找；新增 `lane_busy_for_meta` 与 `submit_with_run`。
- **`crates/ea-gateway/src/lib.rs` & `routes_ext.rs` & `recovery.rs` & `execution_service.rs`**：
  - WS 与 HTTP 统一走 `submit_with_rbac_receipt`，修复 `handle_ws_connection` 中 `handle.meta.lock()` 重复加锁自死锁，并保留部门 TeamBot 对旧版无连续对话元数据请求的 P5 持久队列兼容性（以及 `approval_unavailable` 的 `403` 状态码、`Op::Steer` `request_key_conflict` 的 `409` 状态码）。
  - 新增 `GET /api/sessions/{id}/inputs/{message_id}` 与 `POST /api/sessions/{id}/inputs/{message_id}/attachments/{attachment_id}/ready`。
  - `recovery.rs` 启动恢复未消费且合法的 `session_inputs`，不重放已消费/已取消输入。

### 1.3 执行引擎（`ea-core` / `ea-llm`）
- **`crates/ea-core/src/session.rs` & `crates/ea-core/src/tools/mod.rs`**：
  - 在步间（step 0 及后续 step）通过 `SessionInputFeed::claim_pending` 合并认领追加消息与就绪附件，严格区分 `<pending_attachments>` 与 `<failed_attachments>`。
  - 运行中流式生成监听输入代数变化（`step_cancel`），在不破坏根 Turn 的前提下及时中止过时流并保留已产出文本前缀；修复 `crates/ea-llm/src/scheduler.rs:337` 子令牌取消误调用 `run.cancel()` 的问题。
  - 变更工具在写门锁前检查 `pending_input_check`，发现新输入时安全暂停并保持 `ToolCall` / `ToolResult` 配对；审批等待期收到新输入时自动作废旧审批（普通文本永不批准）。
  - 回合结束前通过 `try_finish_or_claim` 在锁边界内原子复查未处理输入，解决 Ordering A/B 竞争问题。

### 1.4 桌面端（`apps/desktop`）
- 移除聊天界面中的自动/插队/引导/旁问/排队投递模式选择控件及 `shouldSendAsSteer` 分流，保留独立停止按钮与统一发送动作（Enter 发送 / Shift+Enter 换行 / IME 安全 / 发送后立即清空草稿并保持输入焦点）。
- 实现非阻塞 Outbox 队列（按账号和会话隔离、`client_stream_id` / `client_seq`、失败气泡原位重试、WS `input_accepted`/`input_rejected` 定向回执与 HTTP 幂等降级、慢附件后台上传就绪上报）。
- 接入 `BotDetailsPane` 持久任务列表、步骤、审批记录及取消/恢复操作。
- 同步更新 `en-US`、`zh-CN`、`ja-JP` 三语词条（零 emoji）。

---

## 2. 本阶段实际执行的验证与结果（均为最终修改后重跑）

### 2.1 Rust 专项与回归测试
| 命令 | 结果 | 覆盖范围与说明 |
| --- | --- | --- |
| `cargo test -p ea-core --lib --locked --jobs 4` | **24 passed; 0 failed**（15.04s） | `context` Prefix/Review 模板、工具执行隔离、Office 表格与视觉渲染等库单测 |
| `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test durable_run_recovery --locked --jobs 4` | **13 passed; 0 failed**（51.64s） | P5 持久运行恢复、租约栅栏、审批重放与漂移失效、steer 收敛与旧客户端队列兼容 |
| `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test continuous_chat --locked --jobs 4` | **10 passed; 0 failed**（45.81s） | 能力协商与流前排队合并、流中“先别提交”重规划、变更工具写前暂停、Ordering A/B 回合结束竞争、慢附件不阻塞与只交付一次、WS 回执/HTTP 幂等重试/409 冲突、审批等待收到新消息作废、跨员工严格隔离、重启恢复未消费输入、部门 Plan mode lane 查找 |
| `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test inference_scheduler_e2e --locked --jobs 4` | **6 passed; 0 failed**（15.65s） | 推理调度公平性、Q0–Q4 优先级、预算与取消回收 |
| `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test team_bot_busy_delivery_e2e --locked --jobs 4` | **4 passed; 0 failed**（21.52s） | 旧版忙碌态 `/btw` 旁问、排队、语义判重兼容回归 |
| `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-llm --locked --jobs 4` | **12 passed; 0 failed**（17.80s） | 计量去重、DeepSeek 推理与多模态负载、流式 `<think>` 切分及熔断重试 |

### 2.2 桌面端与视觉检查
| 检查项 | 结果 | 说明 |
| --- | --- | --- |
| `cd apps/desktop && npm test` | **PASS**（`tsc --noEmit` 0 errors、65 项 Node 单测 + 16 个 Vitest 文件共 116 项通过、Vite 构建成功） | 含 `busy-delivery-capsules.test.tsx` 与新增 `continuous-chat.test.tsx` 连续发送/Outbox/Reducer/三语覆盖 |
| `cd apps/desktop && npm run smoke` | **PASS**（`ELECTRON_SMOKE_OK`） | Legacy 默认开关与个人助手关闭两套临时配置均启动通过 |
| 实际 Electron 视觉截图检查（3 语言 × 2 主题 × `1280x800` & `1080x700`） | **已检查 6 张实机截图** | 通过独立隔离测试页加载编译产物并打开 `Release Steward` 进行中会话：确认无任何投递模式单选框（`radiogroups: 0`）、无水平溢出（`overflowX: false`）、生成态保留独立停止与发送控件（`stopBtnCount: 1`, `sendBtnCount: 1`）、失败气泡原地展示错误原因与本地化“重试/Retry/再試行”按钮、右侧详情正常展示、左下角通知铃铛正常且全界面零 emoji |

---

## 3. 已知边界与待后续阶段推进事项
1. 全工作区完整 `--workspace --features notify/macos_kqueue` 回归按阶段约定将在后续阶段齐备后统一执行；当前已通过受影响的核心 crate（`ea-llm`、`ea-core`）及网关专项回归测试（共 69 项后端测试 + 桌面全套单测/Smoke）。
2. 视觉检查在隔离模拟 preload 环境下验证，后续在阶段 F 需结合真实双机硬件与实时通知流复测前台/后台 Toast 行为。
3. 接下来立即按 [BOT_COLLAB_GUIDE_PROGRESS.md](BOT_COLLAB_GUIDE_PROGRESS.md) 推进阶段 A、C、D、E、F。

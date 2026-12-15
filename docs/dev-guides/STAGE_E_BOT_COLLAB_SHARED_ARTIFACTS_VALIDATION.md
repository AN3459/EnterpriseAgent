# Stage E 验收记录：跨岗位 Bot 会话与共享交付目录（§7 + §4）

## 一、实现概览

1. **窄接口协作工具与虚拟 `shared/` 逻辑命名空间（`ea-protocol`, `ea-core`）**
   - `crates/ea-protocol/src/lib.rs` 新增 `BotMessageKind`（`notice`/`question`/`reply`/`delegation`/`result`）、`SharedArtifactRef`、`BotConversationMemberView`、`BotConversationMessageView`、`BotDeliveryReceiptView`、`BotConversationView`、`BotConversationDetailView`、`BotCollabPolicyView`、`SharedEntryView`、`SharedVersionView`、`SharedReadResponse`。
   - `crates/ea-core/src/bot_router.rs` 新增 6 项窄接口方法（`send_bot_message`、`reply_bot_message`、`read_bot_thread`、`shared_publish`、`shared_list`、`shared_read`）及请求/响应模型；`crates/ea-core/src/tools/bot_collab.rs` 实现 `bot_message_send`、`bot_message_reply`、`bot_thread_read`、`shared_publish`、`shared_list`、`shared_read`，彻底移除 `usr_alice` 隐式回退（缺失授权主体严格返回 `Unauthorized`）。
   - `crates/ea-core/src/tools/fs.rs` 在 `read_file` 中透明拦截 `shared/...` 逻辑路径并委托 `router.shared_read` 校验权限、读取并切片，严禁通过挂载其他 Bot 私有工作区目录实现文件互通；`crates/ea-core/src/context.rs`、`mod.rs`、`registry.rs` 同步注册工具定义、默认岗位模板与只读/变更安全分类。

2. **持久化 Bot 会话、收件箱异步调度与防死锁防刷预算（`ea-gateway`）**
   - `crates/ea-gateway/src/bot_conversations.sql` 幂等加载 `bot_conversations`、`bot_conversation_members`、`bot_messages`、`bot_deliveries`、`bot_collab_policies`、`shared_entries`、`shared_versions`、`shared_grants`、`message_artifacts` 及幂等索引，完全兼容已有数据库升级。
   - `crates/ea-gateway/src/bot_conversations.rs`、`bot_router_impl.rs` 与 `lib.rs`：
     - 同一 SQLite `Immediate` 事务原子写入消息、版本引用、`shared_grants` 与 `bot_deliveries`；支持 `(conversation_id, sender_id, request_key)` 幂等去重，不重复写库、不重复计费。
     - `resolve_collab_policy` 按精确岗位对/通配符矩阵执行 `allowed`、`allow_service_trigger`、`max_turns_per_task`、`max_depth` 检查；预算或深度耗尽自动将对话置为 `escalated` 并拒绝继续委派。
     - 针对已归档/停用目标 Bot 持久化消息并写入 `needs_human_review` 回执及部门负责人通知；后台 1s 循环 `drain_bot_deliveries_once` + 启动恢复 `recover_bot_deliveries_on_startup` 先释放持锁再投递至隔离 `bcw_` worker 会话，目标忙时安全释放退回 `queued` 且不消耗重试次数。
   - `departments.rs`、`workspace_resolver.rs`、`routes_ext.rs` 与 `lib.rs` 严格限定仅内部 `bcw_` worker 会话可验证 `service:<dept>:<bot>` 服务触发主体，`x-ea-principal: service:...` HTTP 伪造直接返回 `401`，且 `bcw_` 私有工作区会话不出现在公开 `/api/sessions` 列表中。

3. **受控不可变 `shared/` 存储、乐观锁、密钥扫描与撤权（`ea-gateway`）**
   - `normalize_shared_logical_path` 强制以 `shared/` 开头并拦截 `..`、`.`、`\`、前导 `/` 与控制字符；`scan_artifact_for_secrets` 在落盘前阻断私钥、GitHub Token、`AKIA`、`sk-`、Slack Token 与 Bearer 凭据。
   - 原子写入临时文件 `sync_all` + `rename` 至 `<data_dir>/shared_blobs/<entry_id>/v<version>.blob`，每次读取校验 SHA-256 摘要；支持 `expected_version` 乐观锁（冲突返回 `409 Conflict`）、按消息/投递上下文读取锁定版本或最新版本，以及一键 `revoke` 即时生效拦截后续读取。

4. **桌面端三语 UI、契约、单测与视觉验证（`apps/desktop`）**
   - `ea-types.ts`、`desktop-contracts/bots.ts`、`main/ipc-handlers/bots.ts`、`renderer/app-runtime/index.ts` 全链路打通 10 个 Stage E IPC/RPC 方法。
   - `AdminConsolePanel`（组织与权限 → 部门治理）：新增「跨岗位 Bot 协作权限与预算矩阵」（查看规则与维护发起/目标岗位、`allowed`、`allow_service_trigger`、最大回合数与深度上限）。
   - `BotDetailsPane`：新增「跨 Bot 协作会话」（会话列表、预算与状态徽章、消息时间线与锁定版本角标、投递回执状态与失败/待人工重试、升级/关闭）与「共享交付目录 (`shared/`)」（列表、SHA-256 与版本内容预览、撤权操作）。
   - 同步 `en-US`、`zh-CN`、`ja-JP` 三语 `botCollab.*` 与 6 项新增 `toolsCatalog.tools.*`（零 Emoji，占位符 100% 一致）。

---

## 二、自动化与视觉验证结果

| 验证项 | 命令 | 结果 |
| --- | --- | --- |
| `ea-core` 库测试 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-core --lib --locked --jobs 4` | **27 passed, 0 failed** |
| `ea-gateway` Stage E 专项测试 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test bot_conversations_shared_artifacts --locked --jobs 4` | **4 passed, 0 failed**（覆盖 Dev↔QA 4 轮真实工具链 + v3/v4 锁定 + QA 忙让步与重启恢复、免在线 `service:` 触发与无 `usr_alice` 回退、409 冲突/跨部门隔离/路径穿越/密钥拦截/撤权、矩阵禁用/预算升级/归档待审/幂等与重试） |
| `ea-gateway` 回归与 `ea-daemon` 编译 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test workspace_visibility_matrix --test managed_git_workspace --test tool_profile_enforcement --locked --jobs 4 && NO_PROXY=localhost,127.0.0.1,::1 cargo build -p ea-daemon --bin ea-daemon --locked --jobs 4` | `managed_git_workspace` **6 passed**；`tool_profile_enforcement` **2 passed**；`workspace_visibility_matrix` **3 passed**；`ea-daemon` 编译成功 |
| 桌面端类型检查、单测、Vitest 与构建 | `cd apps/desktop && npm test` | TypeScript `0` 错误；Node 单测全部通过；Vitest **20/20 套件（129/129 用例）** 通过；`build.mjs` 退出 `0` |
| Electron 真实客户端 Smoke | `cd apps/desktop && npm run smoke` | `default`、`personal_off`、`enterprise` 三套 profile 全部 `ELECTRON_SMOKE_OK` |
| Electron 6 场景视觉检查 | `stage_e_visual_verify.mjs` 实机截图并逐张读取 | 覆盖 `zh-CN`/`en-US`/`ja-JP` × 深色/浅色 × `1280x800` 与 `960x640`（`BotDetailsPane` 协作会话时间线与 `shared/` 交付预览、`AdminConsolePanel` 协作策略矩阵），全部 `overflowX: false` 且修复行内按钮换行挤压后复核通过 |

---

## 三、需真实企业环境现场验收项目

以下项目依赖真实生产环境多客户端并发或外部调度器：
1. Mac Studio 生产环境开启实际本地推理服务后，高并发多部门跨岗位长链路协作（含实际模型推理解码速度与排队预算）现场压测。
2. 真实企业身份下长时间无人值守定时例程触发 `bot_message_send` 跨班次异步唤醒并人工介入恢复验收。

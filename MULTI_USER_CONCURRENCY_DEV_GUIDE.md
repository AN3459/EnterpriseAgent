# EnterpriseAgent 增量开发指南：多员工并发任务协调、Worktree 安全合入与状态一致性修复

> **致下一会话开发模型的执行指令（Read First）**
> 本文档是在 [GROK_BOT_DEV_GUIDE.md](./GROK_BOT_DEV_GUIDE.md) 已落地基础上的**增量架构交接规范**，专门解决企业真实场景下 **“同一个 Team Bot 同时与多名员工交流、或多人同时对同一仓库提出相同修改需求（如【修复当前仓库 oss 的漏洞】）”** 时的任务感知、重复算力消耗、并发文件踩踏、记忆归口偏移与下游 Git 合入冲突问题。
>
> **核心铁律（编码前必读）**：
> 1. **向后兼容与全绿基线**：所有改动必须确保 `make test`（`cargo test --workspace` + `apps/desktop` 单测）与 `make smoke` 100% 通过，尤其不得破坏现有的端到端测试（如 `crates/ea-gateway/src/lib.rs` 中的 `team_bot_isolated_worktree_concurrency_and_oss_vuln_patching_e2e` 与 `team_bot_approval_escalation_blocks_collaborator_until_approver_signs_off`）。
> 2. **严守 KV Cache 前缀不可变性（Block 0 & Block 1 Stability）**：`STATIC_SYSTEM_PROMPT`、`static_tool_definitions()`（Block 0）以及会话启动时生成的 `bootstrap`（Block 1）**严禁在会话运行中途发生任何字节变动**。所有跨会话的“同事在途任务提示”必须且只能追加在 `assemble_messages_for_call*` 最末尾消息的 `<system-reminder>` 中，以保障内网 Mac Studio（`Qwen 3.8 Next`）的多会话显存前缀复用率。
> 3. **严防跨 Bot 委派死锁**：为共享裸目录（`isolate_worktree = false`）加写互斥锁时，锁的作用域**仅限本地文件系统写操作与 Shadow Git 快照瞬间**，严禁跨越人工审批挂起（`request_approval`）或跨 Bot 阻塞调用（`bot_send_prompt` / `bot_await_turn`）。

---

## 1. 现状诊断与本次增量迭代范围

当前工作区已具备 `AgentKind::TeamBot`、`AgentKind::Group`、基于 `git worktree add --detach` 的会话级工作树隔离、SQLite WAL 存储与 `ShadowGitCheckpointManager`。但在多员工高并发实测推演中，仍存在以下 **6 个工程缺口**：

| 编号 | 问题域 | 现状代码定位与缺陷表现 | 本次增量目标 |
| :--- | :--- | :--- | :--- |
| **G1** | **Worktree 下的 Workspace 记忆路径偏移** | `crates/ea-core/src/session.rs:407` 与 `tools.rs:430,446` 直接向 `MemoryStore` 传入了 `meta.cwd`。开启 `isolate_worktree = true` 后，`cwd` 是临时目录 `<data_dir>/agent_worktrees/<session_id>`，导致 `scope="workspace"` 记忆绑死在单次 worktree 上，同仓库其他员工会话无法命中。 | 引入 `memory_workspace_cwd = source_repo_cwd.unwrap_or(cwd)`，让同仓库的所有 worktree 会话共享准确的 `workspace` 级记忆主键。 |
| **G2** | **并发会话无法实时检索 `agent` 级新记忆** | `crates/ea-extensions/src/memory.rs:213` 的 `MemoryStore::search` 调用了 `self.list(workspace_cwd, 300)`（未传 `agent_id`），导致运行中的并发会话调用 `memory_search` 时搜不到同伴刚刚通过 `memory_save(scope="agent")` 沉淀的 Team Bot 运维记忆。 | 新增 `MemoryStore::search_for_context(..., agent_id)` 并在 `memory_search` 工具中接入当前会话 `agent_id`。 |
| **G3** | **群聊多人并发发言流式分片重复转发** | `crates/ea-gateway/src/group_room.rs:459-479` 中，若员工 B 在员工 A 的群聊 Turn 尚未结束时发言，B 的监听协程在 `active_turn_id.is_none()` 等待排队期间，会把 A 后半段的 `TextDelta` / `ToolCallStarted` 再次调 `bridge_worker_event_into_room`，导致群消息面板出现双份流式输出。 | 为群聊成员 Turn 增加精准 `turn_tag` / `active_turn_id` 门控：未进入属于本次提交的 `TurnStarted` 前一律忽略前序残余事件。 |
| **G4** | **多人提相同需求时零感知、双倍算力盲跑** | 两人各自在 1v1 窗口对同一仓库提【修复当前仓库 oss 的漏洞】时，网关没有任何活跃任务账本；Mac Studio 盲跑两份完全相同的扫描与推理，员工彼此不知情。 | 新增进程内 **`RepoTaskLedger`（仓库级活跃任务账本）** + `EventMsg::RepoPeerActivity` + 尾部 `<system-reminder>` 同伴任务感知。 |
| **G5** | **裸目录模式（`isolate_worktree = false`）并发写踩踏** | `tools.rs:118` 的 `RwLock` 仅作用于单会话单批次内；若两个会话以 `use_worktree = false` 指向同一物理目录，会并发覆写文件、争抢构建锁、并在 `ShadowGit` `git add -A` 时把对方的半成品打进自己的回滚快照。 | 实现 **细粒度物理目录写互斥锁（`RawDirWriteLock`）** + **基于文件摘要的 `CONCURRENT_MODIFICATION`（Stale-Read 乐观锁校验）**。 |
| **G6** | **Worktree 缺少安全合入与三方冲突检测闭环** | 目前仅有只读的 `GET /api/sessions/{id}/worktree-diff`，缺少将隔离 worktree 修改安全落回 `source_repo_cwd` 的 API；两人改了同一份 `Cargo.lock` / `package.json` 时极易在下游手工合入时炸冲突。 | 新增 **`POST /api/sessions/{id}/worktree-apply`**（基于 `git apply --check --3way` 预检冲突）与桌面端同伴任务横幅 + 一键安全合入 UI。 |
| **G7** | **上传附件双写 `.ea_attachments/` 污染代码库** | `crates/ea-gateway/src/attachments.rs:235-243` 为了绕过沙箱限制，将上传文件额外写了一份到 `<meta.cwd>/.ea_attachments/`，导致开发态/共享仓库工作树直接被用户上传的附件污染。 | 对齐 `grok-build`：移除 `.ea_attachments/` 双写，附件仅保存在守护进程 `<data_dir>/sessions/<id>/attachments/`，并在 `read_file` 与 Seatbelt 沙箱精准放行该会话附件子目录只读权限（严密保护 `enterprise_agent.db`）。 |
| **G8** | **跨机部署 Mac Mini 时客户端 `cwd` 路径错位报错** | `apps/desktop` 默认把员工客户端本机的 `host.repoRoot`（打包后为员工 MacBook 上的路径）传给服务端当 `cwd`；当 `ea-daemon` 独立部署在远程 Mac Mini 上时，因服务器不存在员工本机路径，创建会话直接报 `workspace cwd is not a directory`。 | 支持服务端托管默认隔离沙箱（`cwd` 可选/空串自动分配 `<data_dir>/workspaces/...`）+ 新增 `GET /api/workspaces` 枚举服务器托管仓库列表 + 桌面端按本机/远程连接自适应选择工作区。 |

---

## 2. Phase 1：状态一致性与群聊流式桥接修复（G1 / G2 / G3）

### 2.1 修复 Worktree 模式下的记忆归口路径（G1）
1. **修改 `crates/ea-core/src/tools.rs`**：
   - 在 `pub struct ToolExecEnv` 中新增字段：
     ```rust
     /// Canonical repository path used for `MemoryScope::Workspace` indexing
     /// (`source_repo_cwd` when running inside an isolated worktree, otherwise `workspace_cwd`).
     pub memory_workspace_cwd: PathBuf,
     ```
   - 在 `"memory_save"`（约 428 行）和 `"memory_search"`（约 446 行）分支中，将原本传入 `&env.workspace_cwd` 的参数替换为 `&env.memory_workspace_cwd`。
   - 在 `"schedule_routine"`（约 528 行）分支中，创建持久定时任务的工作目录同样使用 `env.memory_workspace_cwd.clone()`（避免会话删除清理临时 worktree 后，定时任务指向已不存在的 `<data_dir>/agent_worktrees/sess_xxx` 目录！）。
2. **修改 `crates/ea-core/src/context.rs` 与 `crates/ea-core/src/session.rs`**：
   - 在 `context.rs` 中新增 `capture_workspace_bootstrap_with_repo_root`（或在 `capture_workspace_bootstrap_full` 内部支持传入 `memory_workspace_cwd: Option<&Path>`，旧签名默认传 `None` 即回退为 `workspace_cwd`，保持现有单元测试零改动编译通过）：
     - `AGENTS.md` / `CLAUDE.md`、`<workspace_tree>`、`SkillRegistry::format_catalog_block` 继续读取会话当前工作目录 `workspace_cwd`；
     - `mem.format_bootstrap_block_for_agent(effective_mem_cwd, agent_id_opt)` 使用 `memory_workspace_cwd.unwrap_or(workspace_cwd)`！
   - 在 `session.rs` 的 `run_session_actor`（约 402 行）中读取：
     ```rust
     let (cwd, memory_workspace_cwd, session_id) = {
         let m = meta.lock();
         let mem_cwd = m.source_repo_cwd.clone().unwrap_or_else(|| m.cwd.clone());
         (m.cwd.clone(), mem_cwd, m.session_id.clone())
     };
     ```
     并将其传入 bootstrap 构造函数以及每步工具执行的 `ToolExecEnv { memory_workspace_cwd: memory_workspace_cwd.clone(), .. }`。

### 2.2 修复 `MemoryStore::search` 对 `MemoryScope::Agent` 的实时可见性（G2）
1. **修改 `crates/ea-extensions/src/memory.rs`**：
   - 将原 `pub fn search(...)` 拆分为：
     ```rust
     pub fn search(
         &self,
         query: &str,
         workspace_cwd: Option<&Path>,
         limit: usize,
     ) -> anyhow::Result<Vec<MemoryRecord>> {
         self.search_for_context(query, workspace_cwd, None, limit)
     }

     pub fn search_for_context(
         &self,
         query: &str,
         workspace_cwd: Option<&Path>,
         agent_id: Option<&str>,
         limit: usize,
     ) -> anyhow::Result<Vec<MemoryRecord>>
     ```
   - 在 `search_for_context` 内部调用 `self.list_for_context(workspace_cwd, agent_id, 300)?` 替代原来的 `self.list(workspace_cwd, 300)?`，其余关键词与标签加权打分逻辑保持不变。
2. **修改 `crates/ea-core/src/tools.rs`**：
   - 在 `"memory_search"` 分支调用：
     ```rust
     mem.search_for_context(query, Some(&env.memory_workspace_cwd), env.agent_id.as_deref(), 15)
     ```

### 2.3 修复 `group_room.rs` 并发排队时的重复流式桥接（G3）
1. **原因复盘**：
   `crates/ea-gateway/src/group_room.rs` 的 `run_single_group_member_turn`（约 429–486 行）对复用的 `worker_h` 先 `subscribe()` 再 `submit(Op::UserTurn { prompt, ... })`。如果前一个群成员 Turn 仍在运行，新协程里的 `active_turn_id` 为 `None`，却把前一个 Turn 剩余的 `TextDelta` / `ToolOutputDelta` 全盘桥接进了 `room_handle`。
2. **精准修复方案**：
   - 为每次 `run_single_group_member_turn` 生成唯一请求关联标记（或直接匹配 `EventMsg::TurnStarted { turn_id, user_prompt, .. }`）：
     - 推荐在 `Op::UserTurn` 和 `EventMsg::TurnStarted` 中无需破坏线协议兼容性即可精准匹配：在 `run_single_group_member_turn` 内记录提交的 `expected_prompt = prompt.clone()`（由于 `contextual_prompt` 带有发送者标签与内容，或可在 `Op::UserTurn` 增加可选字段 `#[serde(default, skip_serializing_if = "Option::is_none")] pub client_turn_id: Option<String>` 并在 `TurnStarted` 原样透传；若加 `client_turn_id` 字段，同步在 `ea-types.ts` 标为可选 `client_turn_id?: string | null`）。
     - 在 `rx.recv()` 循环中强制门控：
       ```rust
       EventMsg::TurnStarted { turn_id, client_turn_id: started_tag, .. } => {
           if active_turn_id.is_none() && started_tag.as_deref() == Some(my_client_turn_id.as_str()) {
               active_turn_id = Some(turn_id);
           }
       }
       EventMsg::TurnCompleted { turn_id, usage, .. } => {
           if active_turn_id.as_deref() == Some(turn_id.as_str()) {
               final_usage = usage;
               break;
           }
       }
       other => {
           // CRITICAL: 只有确认已进入本次提交专属的 Turn 后，才向群房间桥接流式事件！
           if active_turn_id.is_some() {
               bridge_worker_event_into_room(&state, &room_handle, &worker_sid, other, &speaker);
           }
       }
       ```

---

## 3. Phase 2：仓库级活跃任务账本（`RepoTaskLedger`）与跨员工意图重叠感知（G4）

### 3.1 协议结构扩展（`crates/ea-protocol/src/lib.rs` & `apps/desktop/src/shared/ea-types.ts`）
1. 在 `crates/ea-protocol/src/lib.rs` 新增：
   ```rust
   /// Summary of a concurrent or recently completed (unmerged) session operating on the same repository.
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct PeerTaskSummary {
       pub session_id: String,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub agent_id: Option<String>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub agent_handle: Option<String>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub caller_id: Option<String>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       pub caller_display_name: Option<String>,
       /// `"running"` | `"awaiting_approval"` | `"completed_unmerged"`
       pub status: String,
       pub prompt_summary: String,
       #[serde(default)]
       pub touched_files: Vec<String>,
       pub isolated_worktree: bool,
       pub started_at_ms: i64,
       pub updated_at_ms: i64,
   }
   ```
2. 在 `EventMsg` 枚举中新增变体（保持 `#[serde(tag = "type", rename_all = "snake_case")]` 一致）：
   ```rust
   RepoPeerActivity {
       repo_cwd: String,
       #[serde(default)]
       peers: Vec<PeerTaskSummary>,
       #[serde(default, skip_serializing_if = "Option::is_none")]
       overlap_hint: Option<String>,
   },
   ```
3. 同步更新 `apps/desktop/src/shared/ea-types.ts` 中的 `PeerTaskSummary` 与 `EventMsg` 联合类型（确保前端未知/新增事件处理器安全消费，不抛类型错误）。

### 3.2 新建 `crates/ea-core/src/repo_ledger.rs`
在 `crates/ea-core/src/lib.rs` 导出 `pub mod repo_ledger;`，实现进程内高并发协调器 `RepoTaskLedger`：

1. **核心数据结构**：
   ```rust
   pub struct RepoTaskLedger {
       /// Key: canonicalized `source_repo_cwd` (or `cwd` if non-worktree).
       /// Value: `session_id -> PeerTaskSummary`
       claims: DashMap<PathBuf, DashMap<String, PeerTaskSummary>>,
       /// Per-physical-directory mutex protecting non-isolated (`isolate_worktree = false`) mutations & ShadowGit snapshots.
       raw_dir_locks: DashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>,
   }
   ```
2. **核心方法设计**：
   - `pub fn canonical_repo_key(cwd: &Path, source_repo_cwd: Option<&Path>) -> PathBuf`：优先对 `source_repo_cwd.unwrap_or(cwd)` 做 `dunce::canonicalize`。
   - `pub fn begin_turn(&self, repo_key: &Path, claim: PeerTaskSummary) -> (Vec<PeerTaskSummary>, Option<String>)`：
     - 清理超过 `2 小时` 未更新的陈旧 `"completed_unmerged"` 记录；
     - 插入/更新当前 `session_id` 的状态为 `"running"`（保留该会话此前轮次已积累的 `touched_files`）；
     - 收集同 `repo_key` 下所有 `other.session_id != claim.session_id` 的条目（按 `updated_at_ms` 降序）；
     - **计算意图与文件重叠提示 `compute_overlap_hint(&claim, &peers)`**：
       - 对中文按字符二元语法（2-gram，如 `"修复"`、`"漏洞"`、`"仓库"`）+ ASCII 单词小写词元（如 `"oss"`, `"vuln"`, `"cve"`, `"cargo"`, `"package.json"`）提取词集；
       - 若与任一 `running` / `awaiting_approval` 同伴任务的 Jaccard 重叠率 `>= 0.30`（或核心词交集 `>= 2` 个），生成清晰提示，例如：
         `"Colleague Bob Wu (session sess_xxx via @sec-fixer) is concurrently running a similar task on this repository: \"修复当前仓库oss的漏洞\"."`
   - `pub fn record_touched_files(&self, repo_key: &Path, session_id: &str, rel_paths: &[String]) -> Option<String>`：
     - 将修改过的相对路径去重并入当前会话的 `touched_files`；
     - 检查同仓库其他 `running` / `completed_unmerged` 会话的 `touched_files` 是否存在交集（尤其是 `Cargo.lock`、`Cargo.toml`、`package.json`、`package-lock.json`、`pnpm-lock.yaml` 等高频冲突文件），若有交集返回路径冲突告警字符串。
   - `pub fn set_approval_waiting(&self, repo_key: &Path, session_id: &str, waiting: bool)`：切换状态 `"awaiting_approval"` / `"running"`。
   - `pub fn finish_turn(&self, repo_key: &Path, session_id: &str, isolated_worktree: bool)`：
     - 若 `isolated_worktree == true` 且该会话 `touched_files` 非空：将 `status` 设为 `"completed_unmerged"`（提示后续同事该会话有尚未合入主仓库的独立 worktree 改动）；
     - 否则从 `claims` 中移除该 `session_id`。
   - `pub fn remove_session(&self, session_id: &str)`：在会话删除（`delete_session`）或成功执行 `worktree-apply` 合入原仓库后清除记录。
   - `pub fn list_for_repo(&self, repo_key: &Path, exclude_session_id: Option<&str>) -> Vec<PeerTaskSummary>`：供 REST API 与会话内部随时查询。

### 3.3 接入 `SessionActor` 与尾部 `<system-reminder>`（零污染 KV Cache）
1. 在 `GatewayState`（`crates/ea-gateway/src/lib.rs`）中持有 `pub repo_ledger: Arc<RepoTaskLedger>`，并通过 `SessionRuntimeConfig` 传入 `SessionHandle::spawn`（单测直接构造 `SessionRuntimeConfig` 处可设为 `Option<Arc<RepoTaskLedger>>` 默认 `None`，最大化兼容既有代码）。
2. 在 `run_session_actor`（`crates/ea-core/src/session.rs`）处理 `Op::UserTurn` 时：
   - Turn 开始时调用 `ledger.begin_turn(&repo_key, ...)`；
   - 若返回的 `peers` 非空，立即发射一次 `EventMsg::RepoPeerActivity { repo_cwd, peers, overlap_hint }` 到前端 UI；
   - 在每步调用 LLM 前，动态构造简短的 `peer_reminder: Option<String>`（仅当同仓库存在其他会话时生成）：
     ```xml
     <active_repo_peers>
     - [running] sess_a1b2 by Alice Chen via @sec-fixer: "修复当前仓库oss的漏洞" (touched: Cargo.toml, Cargo.lock)
     Coordination note: Another teammate is concurrently working on this repository. If your task duplicates theirs inside an isolated worktree, mention their active session concisely in your summary and keep your patch minimal so lockfile merges stay clean.
     </active_repo_peers>
     ```
   - **关键约束**：通过新增 `assemble_messages_for_call_with_peers(bootstrap, &history, current_mode, peer_reminder.as_deref())`，将该片段合并进**最后一条消息末尾的 `<system-reminder>...` 标签内部**，严禁改动 `out[0]`（System）和 `out[1]`（Bootstrap），且**不要在工具层硬阻塞执行**，确保非交互式自动化脚本与现有 E2E 测试顺畅运行完成。
3. 在 `edit_file`、`apply_patch` 成功修改文件（以及 `CheckpointCreated` 生成 `cp.files_changed`）时，调用 `ledger.record_touched_files(...)`；若首次检测到与另一会话修改了完全相同的文件，再发射一次带文件冲突 `overlap_hint` 的 `EventMsg::RepoPeerActivity`。

---

## 4. Phase 3：共享裸目录（`isolate_worktree = false`）并发写互斥与 Stale-Read 乐观锁（G5）

当用户显式传 `use_worktree: false` 或使用默认不开启 worktree 的普通会话，且两个会话指向**同一个物理目录 `cwd`** 时，必须防止磁盘互相踩踏与快照污染：

### 4.1 细粒度物理目录写锁（`RawDirWriteLock`）
1. 在 `RepoTaskLedger` 提供：
   ```rust
   pub fn raw_dir_mutex(&self, physical_cwd: &Path) -> Arc<tokio::sync::Mutex<()>>
   ```
2. **加锁条件与精确范围**（仅当会话 `is_isolated_worktree == false` 时需要竞争；隔离 worktree 各自目录独立，锁无竞争零开销）：
   - **严禁加锁的位置**：等待用户审批（`request_approval` `rx.await`）期间、`web_fetch`、`scan_oss_vulnerabilities`、`search_tool` / `use_tool`、`bot_send_prompt` / `bot_await_turn` 期间**绝对不能持锁**（否则群聊主控 Bot 阻塞等待同目录专员 Bot 时必死锁！）。
   - **必须加锁的临界区**：
     1. `crates/ea-core/src/tools.rs` 中审批已通过后真正执行本地磁盘变更的瞬间：`edit_file` 读写替换段、`apply_patch` 应用补丁段、`run_shell` 执行本地命令段；
     2. `crates/ea-core/src/session.rs` 中调用 `checkpoint_mgr.create_checkpoint(...)` 与 `checkpoint_mgr.restore_checkpoint(...)` 期间（防止会话 A 正在改一半文件时被会话 B 的 `git add -A` 卷入快照）。

### 4.2 会话内 `read_file` 摘要追踪与 `CONCURRENT_MODIFICATION` 乐观锁
1. 在 `run_session_actor` 中维护 `read_file_hashes: Arc<DashMap<PathBuf, u64>>`（可使用工作区已有的 `blake3` 计算文件字节的 `u64` 前缀哈希，并传入 `ToolExecEnv`）：
   - 每次本会话调用 `read_file` 成功读取某文件时，记录该文件当前的完整字节哈希 `read_file_hashes.insert(canonical_file_path, hash)`；
   - 每次本会话自己通过 `edit_file` 或 `apply_patch` 成功写入某文件后，同步更新 `read_file_hashes.insert(canonical_file_path, new_hash)`。
2. 在 `edit_file` 与 `apply_patch`（更新/删除已有文件时）真正落盘前（已在 `raw_dir_mutex` 保护下）：
   - 若 `read_file_hashes.get(&canonical_file_path)` 存在历史记录 `prev_hash`，但当前磁盘上文件的实际哈希 `actual_hash != *prev_hash`：
     - **拒绝直接覆写**，返回工具文本（不抛 panic，让模型优雅重读重试）：
       `"CONCURRENT_MODIFICATION: '<rel_path>' was modified on disk after you last read it (likely by a concurrent session or external editor). Call read_file('<rel_path>') to inspect the latest contents before editing again."`
   - **兼容性保障**：如果 `read_file_hashes` 中尚无该文件的读取记录（例如离线 `Mock` 模型在单测中未调 `read_file` 直接调 `edit_file`），则不触发 `CONCURRENT_MODIFICATION`，继续走原有的 `old_str` 精确匹配逻辑，确保现有全部 Mock 测试 100% 兼容！

---

## 5. Phase 4：Worktree 安全合入闭环（`worktree-apply`）与桌面端协同 UI（G6）

### 5.1 新增后端 REST 接口（`crates/ea-gateway/src/lib.rs` & `routes_ext.rs`）

1. **`GET /api/repos/active-claims?cwd=<path>&exclude_session_id=<optional>`**
   - 鉴权后对 `cwd` 做 `dunce::canonicalize`，调用 `state.repo_ledger.list_for_repo(&canon_cwd, exclude_session_id)` 返回 `Json<Vec<PeerTaskSummary>>`。
2. **`POST /api/sessions/{id}/worktree-apply`**
   - 请求体 `WorktreeApplyRequest`：
     ```rust
     #[derive(Debug, Deserialize)]
     pub struct WorktreeApplyRequest {
         #[serde(default)]
         pub dry_run: bool,
     }
     ```
   - 响应体 `WorktreeApplyResponse`（同步添加到 `ea-types.ts`）：
     ```rust
     #[derive(Debug, Serialize)]
     pub struct WorktreeApplyResponse {
         pub session_id: String,
         pub dry_run: bool,
         pub applied: bool,
         pub conflict: bool,
         pub changed_files: Vec<String>,
         pub conflicting_files: Vec<String>,
         pub message: String,
     }
     ```
   - **三方安全合入实现步骤**（封装在 `crates/ea-workspace/src/checkpoint.rs` 的 `pub fn apply_worktree_to_source_repo(worktree_cwd: &Path, source_repo_cwd: &Path, dry_run: bool) -> anyhow::Result<WorktreeApplyOutcome>`）：
     1. 校验 `meta.source_repo_cwd` 存在且 `worktree_cwd != source_repo_cwd`；若该会话仍有活跃 Turn（`handle.is_turn_active()`），拒绝并返回 `409 Conflict`（提示等待当前轮次结束再合入）。
     2. **生成包含新增未跟踪文件的完整 Git Patch**：
        - 在隔离 worktree（`worktree_cwd`）中，为了把 Agent 新创建的文件一并纳入 `git diff` 而不污染原仓库分支，可执行 `git add -N .`（intent-to-add，仅标记路径不暂存内容）后运行 `git diff HEAD --binary --full-index` 提取完整补丁字节流！
        - 若补丁为空，返回 `applied: false, conflict: false, message: "No changes to apply."`。
     3. **在 `source_repo_cwd` 执行非破坏性冲突预检**：
        - 将补丁写入临时文件 `<tmp>/patch.diff`，在 `source_repo_cwd` 运行 `git apply --check --3way <tmp>/patch.diff`：
          - 若返回非 0 退出码（例如同事 Alice 刚才已经合入了一份修改同一处 `package.json` / `Cargo.lock` 的补丁，且两份补丁内容不同无法自动合并）：**绝不修改 `source_repo_cwd` 中任何文件**，解析 `stderr` 提取冲突文件名填入 `conflicting_files`，返回 `applied: false, conflict: true, message: stderr_summary`（HTTP 状态码保持 `200 OK`，通过 JSON `conflict: true` 表达业务冲突以便前端优雅展示冲突卡片）。
          - 若 `--check --3way` 成功且 `req.dry_run == true`：返回 `applied: false, conflict: false, changed_files, message: "Clean 3-way apply check passed."`。
          - 若 `--check --3way` 成功且 `req.dry_run == false`：执行 `git apply --3way <tmp>/patch.diff` 将变更安全写入 `source_repo_cwd` 工作区，随后调用 `state.repo_ledger.remove_session(&id)` 清除该会话的 `"completed_unmerged"` 挂起状态，并返回 `applied: true, conflict: false`！
3. **清理联动**：在 `routes_ext.rs` 的 `delete_session`（约 1721 行）中补充调用 `state.repo_ledger.remove_session(&id)`。

### 5.2 桌面工作台（`apps/desktop`）协同感知与合入交互
1. **类型与 Coordinator 接线**：
   - `apps/desktop/src/shared/ea-types.ts`：新增 `PeerTaskSummary`、`WorktreeApplyPayload` 以及 `EventMsg` 中的 `{ type: 'repo_peer_activity'; repo_cwd: string; peers: PeerTaskSummary[]; overlap_hint?: string | null }`。
   - `apps/desktop/src/coordinator/agent-dispatch/index.ts`（及对应 preload / desktop-contracts 桥接，若采用统一 `dispatch` 通道则只需在 `agent-dispatch/index.ts` 注册方法）：
     - `getRepoActiveClaims`: `GET /api/repos/active-claims?cwd=...`
     - `applySessionWorktree`: `POST /api/sessions/${sessionId}/worktree-apply`
2. **会话舞台与新建会话提示（`transcript-stage.tsx` & `new-conversation-stage.tsx`）**：
   - **同伴并发任务提示条（Peer Activity Banner）**：
     - 在 `transcript-store` 或会话状态中保存最新收到的 `repo_peer_activity`（同时在进入/切换带有 `source_repo_cwd` 或 `cwd` 的会话时拉取一次 `getRepoActiveClaims`）；
     - 当存在 `running` / `awaiting_approval` / 重叠文件的 `completed_unmerged` 同伴会话时，在聊天区顶部展示一条简洁的非模态协同横幅：显示同事姓名、Bot Handle、任务摘要、已修改文件数，并提供 **「切换围观会话」** 按钮（点击直接跳转到对应 `peer.session_id`）。
   - **Worktree Diff 面板升级**：
     - 在现有查看隔离工作树 Diff 的区域增加 **「预检并合入原仓库 (Apply to Source Repo)」** 按钮；
     - 合入成功时展示已同步文件列表；若返回 `conflict: true`，高亮冲突文件列表并提供一键追问按钮 **「让 Bot 基于原仓库最新状态重新生成补丁」**。

---

## 6. Phase 6：对齐 `grok-build` 的零污染附件隔离与跨机部署工作区解耦（G7 / G8）

> **背景说明**：若前序 Phase 1–5 已在当前工作区落地，本节（Phase 6）可作为独立增量阶段直接执行，且同样必须保持前序所有测试 100% 绿灯。

### 6.1 移除 `.ea_attachments/` 工作区双写，改为会话目录单点存储 + 沙箱精准只读放行（G7）

对标 `/Users/zhangchenhao/Documents/Gemini/OSS/grok-build`（`persist_user_images` 与 `attach_file.rs` 将附件收拢在 `<session_dir>/assets` 及 `attachments/` 下，永不污染业务 Git 仓库）：

1. **改造 `crates/ea-gateway/src/attachments.rs`（移除工作区双写）**：
   - 在 `upload_session_attachment`（约 228–255 行）中：
     - 保留写入守护进程数据目录 `<data_dir>/sessions/<session_id>/attachments/<short_id>_<safe_name>`（在 Unix 下将该目录权限设为 `0o700` owner-only）；
     - **彻底删除** `meta.cwd.join(".ea_attachments")` 的目录创建与二次写文件逻辑；
     - 将返回的 `AttachmentRef.workspace_rel_path` 固定设为 `None`（结构体字段定义保留 `Option<String>`，确保历史 `rollout.jsonl` 反序列化 100% 兼容）。
   - 在 `delete_session_attachment`（若有清理 `.ea_attachments` 的逻辑）同步移除对工作区目录的操作。

2. **改造 `crates/ea-core/src/session.rs`（Prompt 附件路径指引）**：
   - 在 `format_user_turn_with_attachments`（约 930–985 行）中，将 `<file ... />` 元信息中的路径统一指向守护进程上的真实落盘路径 `path="<att.storage_path>"`（旧记录若非空可兼容），明确告知模型可通过 `read_file` 或 `run_shell` 直接读取该宿主机路径。

3. **改造 `crates/ea-workspace/src/lib.rs` & `fs_tools.rs`（`read_file` 只读根目录白名单）**：
   - 在 `crates/ea-workspace/src/lib.rs` 新增只读路径解析函数：
     ```rust
     pub fn resolve_readable_path(
         workspace_root: &Path,
         extra_read_roots: &[PathBuf],
         raw_path: &str,
     ) -> Result<PathBuf, WorkspaceError>
     ```
     - 优先调用现有的 `resolve_workspace_path(workspace_root, raw_path, false)`；
     - 若返回 `WorkspaceError::PathEscape` 且 `Path::new(raw_path.trim()).is_absolute()`：将目标路径做 `lexical_normalize` + `canonicalize_with_nonexistent_tail` 后，检查其是否严格位于任一已存在且 `dunce::canonicalize` 后的 `extra_read_roots` 目录内部（`resolved.starts_with(&canon_extra)`）。若是则放行返回 `Ok(resolved)`，否则仍返回 `PathEscape`！
     - **红线**：`edit_file` 与 `apply_patch` 严禁使用 `extra_read_roots`，写操作依旧严格限制在 `workspace_root` 内。
   - 在 `fs_tools.rs` 新增 `read_file_lines_with_roots(workspace_root, extra_read_roots, path, start_line, end_line)` 并在 `crates/ea-core/src/tools.rs` 的 `"read_file"` 分支接入 `env.extra_read_roots`。

4. **改造 `crates/ea-sandbox/src/lib.rs` & `seatbelt.rs`（macOS Seatbelt 子路径精准豁免，严防 `enterprise_agent.db` 泄露！）**：
   - **关键安全细节**：当前 `crates/ea-sandbox/src/seatbelt.rs:170` 含有：
     `(deny file-read* (subpath "{ssh}") (subpath "{aws}") (subpath "{gnupg}") (subpath "{data}"))`
     该规则用于阻止 Shell 子进程读取 `<data_dir>/enterprise_agent.db` 中的 `bot_secrets` 与登录 Token。移除 `.ea_attachments` 后，若不在 `{data}` 下对当前会话的附件目录做精准豁免，`run_shell`（如 `python3` 解析表格/PDF）读取 `<data_dir>/sessions/<session_id>/attachments/...` 会被 `sandbox-exec` 拒绝！
   - **实现方案**：
     - 在 `ShellExecRequest`（`crates/ea-sandbox/src/lib.rs`）中新增 `#[serde(default)] pub extra_read_dirs: Vec<PathBuf>`；
     - 在 `build_seatbelt_sbpl`（`seatbelt.rs`）中，紧跟在 `(deny file-read* ... (subpath "{data}"))` **下一行**（利用 macOS SBPL“后出现的更具体子路径规则覆盖前序规则”的语义），对 `extra_read_dirs` 中每个路径（经 `canon_or_self` + `sbpl_escape` 处理后）生成：
       `(allow file-read* (subpath "{escaped_extra_dir}"))`；
     - 在 `ToolExecEnv`（`crates/ea-core/src/tools.rs`）中增加 `pub extra_read_roots: Vec<PathBuf>`，并在 `session.rs` 组装时填入：
       1. `data_dir.join("sessions").join(&session_id).join("attachments")`（覆盖用户上传附件以及 `bot_send_prompt` 投递过来的 `<delivery_id>/` 跨 Bot 附件！）；
       2. `data_dir.join("sessions").join(&session_id).join("mcp")`（覆盖超 20KB 落盘的 MCP 大输出 JSON！）；
       3. **群聊房间共享附件兼容**：在 `crates/ea-gateway/src/group_room.rs` 创建群成员 Worker 会话（`gw_xxx`）时，通过 `SessionRuntimeConfig` 额外把所属群房间会话的附件目录 `data_dir.join("sessions").join(&room_session_id).join("attachments")` 一并塞入该 Worker 的 `extra_read_roots`，确保员工在群聊里上传的文件能被群内任意专员 Bot 直接读取！
     - **安全校验**：`<data_dir>/enterprise_agent.db` 以及其他无关 `session_id` 的目录**绝对不能**出现在 `extra_read_dirs` 中，继续保持 `deny file-read*`。

5. **同步更新既有附件集成测试断言**：
   - 在 `crates/ea-gateway/src/lib.rs`（原约 2507–2508 行的附件上传 E2E 测试）中，将旧断言 `let ws_rel = txt_att.workspace_rel_path.clone().unwrap(); assert!(ws.path().join(&ws_rel).is_file());` 更新为：
     ```rust
     assert!(txt_att.workspace_rel_path.is_none());
     assert!(!ws.path().join(".ea_attachments").exists(), "must never pollute user workspace");
     assert!(std::path::Path::new(&txt_att.storage_path).is_file(), "must persist in daemon session storage");
     ```

---

### 6.2 跨机部署就绪：服务端默认隔离沙箱 + 服务端托管仓库列表（G8）

当 `ea-daemon` 部署在独立的 **Mac Mini 服务器**（例如 `http://mac-mini.local:9800`），而员工在各自 **MacBook** 上打开 Electron 桌面工作台连接时，必须彻底消除“拿员工客户端本机路径去服务器建会话”的错位设计：

1. **`DaemonConfig` 新增服务端仓库扫描根目录（`crates/ea-protocol/src/lib.rs` & `ea-types.ts`）**：
   - 在 `DaemonConfig` 中增加向后兼容字段：
     ```rust
     /// Host directories on the daemon server scanned for selectable Git repositories / project workspaces.
     #[serde(default)]
     pub workspace_roots: Vec<PathBuf>,
     ```
     同步在 `apps/desktop/src/shared/ea-types.ts` 的 `DaemonConfig` 中补充 `workspace_roots?: string[];`（管理员可在设置页或 `config.toml` / 环境变量 `EA_WORKSPACE_ROOTS` 配置 Mac Mini 上的代码托管目录，如 `/Users/bot/repos`）。

2. **会话创建接口 `cwd` 可选化与服务端默认隔离沙箱分配（`crates/ea-gateway`）**：
   - 修改 `CreateSessionRequest`（`lib.rs`）、`CreateAgentSessionRequest`（`routes_ext.rs`）与建群会话请求：将 `pub cwd: PathBuf` 升级为向后兼容的可选路径 `#[serde(default)] pub cwd: Option<PathBuf>`。
   - 在 `GatewayState::create_session_for_agent`（或统一入口辅助函数 `resolve_or_provision_session_cwd`）中：
     - **当 `cwd` 为 `None` 或空字符串 `""` 时**：由运行 `ea-daemon` 的服务器自动创建并分配**服务端托管隔离沙箱目录**：
       `<data_dir>/workspaces/<sanitized_caller_id>/<session_id>`（自动执行 `std::fs::create_dir_all`，且该会话无需再套一层 Git worktree）；
     - **当 `cwd` 为显式非空路径时**：完全保留现有的 `dunce::canonicalize(&cwd)` + `is_dir()` 严格校验与 `isolate_worktree` 逻辑（100% 兼容所有显式传 `cwd` 的 API 调用与单元测试）。

3. **新增服务端工作区枚举接口 `GET /api/workspaces`（`crates/ea-gateway/src/routes_ext.rs`）**：
   - 返回结构 `ServerWorkspaceEntry`（同步至 `ea-types.ts`）：
     ```rust
     #[derive(Debug, Clone, Serialize, Deserialize)]
     pub struct ServerWorkspaceEntry {
         /// Empty string `""` denotes the daemon-managed per-session isolated sandbox.
         pub path: String,
         pub name: String,
         /// `"managed_sandbox"` | `"git_repo"` | `"directory"`
         pub kind: String,
         pub is_git_repo: bool,
     }
     ```
   - 列表生成逻辑：
     1. 第 0 项固定返回服务端托管隔离沙箱：`{ path: "", name: "Managed Sandbox (服务端隔离沙箱 · 日常对话/文档分析)", kind: "managed_sandbox", is_git_repo: false }`；
     2. 合并 `config.workspace_roots` 与环境变量 `EA_WORKSPACE_ROOTS`（按系统路径分隔符拆分），扫描每个根目录自身及其下一级子目录（去重、跳过隐藏目录），标记是否包含 `.git` 并按名称排序返回；
     3. 若上述列表为空且守护进程进程当前目录包含 `.git`（方便本机单机开发调试），将其作为一条可选的 `"git_repo"` 条目附在列表末尾（但**不再强制作为个人聊天的默认目录**）。

4. **桌面工作台远程/本机自适应改造（`apps/desktop`）**：
   - **Coordinator 接线**（`apps/desktop/src/coordinator/agent-dispatch/index.ts`）：
     - 新增 `listServerWorkspaces`: `GET /api/workspaces`；
     - 修改 `createAgentSession` / `createSession` 允许传空字符串 `cwd: ""`（或省略 `cwd`）。
   - **日常聊天与群聊默认使用服务端隔离沙箱（消除项目目录污染与跨机报错！）**：
     - 在 `apps/desktop/src/renderer/app-runtime/index.ts` 的 `sendOrCreateAndSend`（约 880 行）等自动创建会话逻辑中：当目标为 `Personal` 个人助手（如 `@boro`）或未显式绑定代码库的 `Group` 群聊时，默认传 `cwd: ""`（交由守护进程分配 `<data_dir>/workspaces/<caller_id>/<session_id>`），不再默认塞入客户端本机的 `state.defaultWorkspace`！
   - **新建会话页 / 弹窗工作区选择器升级（`new-conversation-stage.tsx` 等）**：
     - 进入新建会话页时调用 `listServerWorkspaces()`，提供下拉/卡片列表让员工直接选择 **服务端隔离沙箱** 或 **Mac Mini 服务器上已托管的 Git 仓库**；
     - 判断当前 `endpointSettings.daemonUrl` 是否为本机回环地址（`127.0.0.1` / `localhost` / `::1`）：
       - **本机模式**：保留「浏览本机目录…」按钮；
       - **远程服务器模式（如连接 `http://mac-mini.local:9800`）**：隐藏客户端本机文件夹选择器（避免员工误选自己 MacBook 本地路径发往服务器），展示「已连接远程守护进程：请选择服务器托管仓库或输入服务器路径」。

---

## 7. 必过验收测试清单（Acceptance Criteria）

完成全部增量阶段后，请确保包含以下自动化测试且全仓构建通过：

1. **`crates/ea-extensions` & `crates/ea-core` 记忆归口单测**：
   - `worktree_sessions_share_workspace_memories_via_source_repo_cwd`：验证两个拥有不同 `agent_worktrees/sess_*` 但相同 `source_repo_cwd` 的会话，其中一个调用 `memory_save(scope="workspace", ...)` 后，另一个新会话的 `bootstrap` 和运行中会话的 `memory_search` 均能准确读到；
   - `memory_search_finds_concurrently_saved_agent_scoped_memories`：验证会话 A 与会话 B 同时绑定 `@sec-fixer` 运行时，会话 A 写入 `memory_save(scope="agent", key="cve_policy", ...)` 后，已处于运行态的会话 B 调用 `memory_search(query="cve_policy")` 能立即命中该记录。
2. **`crates/ea-gateway` 群聊并发排队不重发流式事件单测**：
   - `group_room_queued_second_turn_does_not_duplicate_first_turn_deltas`：模拟在群聊房间内连续快速投递两条消息，断言房间 `rollout.jsonl` 中第一轮的 `TextDelta` 序列只被桥接一次，且两轮按序完整收尾。
3. **`crates/ea-core` 裸目录并发写锁与 Stale-Read 乐观锁单测**：
   - `shared_raw_cwd_detects_concurrent_modification_after_read`：验证同一物理目录（`source_repo_cwd = None`）下，会话 B 调用 `read_file("lib.rs")` 后，会话 A 修改了 `lib.rs`，随后会话 B 尝试对旧内容调用 `edit_file("lib.rs", ...)` 时收到 `CONCURRENT_MODIFICATION` 提示而不会静默损坏文件，且 `ShadowGit` 快照树完整无损。
4. **`crates/ea-gateway` 双员工同时修 OSS 漏洞与 Worktree 三方合入 E2E 测试**：
   - `concurrent_teammates_same_repo_emit_peer_activity_and_safe_worktree_apply_e2e`：验证双人同仓库并发触发 `EventMsg::RepoPeerActivity`，先合入者 `worktree-apply` 成功，后合入者若产生冲突行则返回 `applied == false, conflict == true` 且零污染原仓库。
5. **`crates/ea-gateway` & `crates/ea-sandbox` 零污染附件只读挂载与跨机托管沙箱测试（Phase 6 新增）**：
   - `attachments_stay_out_of_workspace_and_remain_readable_in_tools_and_seatbelt`：
     1. 上传附件后，断言业务仓库目录内**不存在** `.ea_attachments` 目录，附件仅存在于 `<data_dir>/sessions/<session_id>/attachments/`；
     2. 验证该会话内 `read_file` 与 `run_shell`（macOS Seatbelt 下执行 `cat <storage_path>`）均能正常读取该会话附件；
     3. **安全负向断言**：验证同一会话内调用 `read_file` 或 `run_shell` 尝试读取 `<data_dir>/enterprise_agent.db` 或另一会话 `<data_dir>/sessions/other_sess/attachments/secret.txt` 时被严格拒绝！
   - `remote_client_empty_cwd_provisions_managed_sandbox_and_lists_server_workspaces`：
     1. 配置 `DaemonConfig.workspace_roots` 指向含模拟 Git 仓库的目录，调用 `GET /api/workspaces`，断言返回 `managed_sandbox` 与该 `git_repo`；
     2. 客户端不传 `cwd`（或传 `cwd: ""`）调用 `POST /api/sessions` / `POST /api/agents/{id}/sessions`，断言成功在 `<data_dir>/workspaces/<caller_id>/<session_id>` 下创建隔离工作区并完成对话与附件上传。
6. **全仓回归校验命令**：
   ```bash
   cargo test --workspace
   cd apps/desktop && npm test && npm run build
   ```

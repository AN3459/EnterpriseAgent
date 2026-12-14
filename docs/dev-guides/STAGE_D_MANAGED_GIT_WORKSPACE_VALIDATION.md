# Stage D 验收记录：受管工作区、Git 与沙盒开发环境（§8 + §4）

## 一、实现概览

1. **四类工作区协议与持久配置（`ea-protocol`, `ea-gateway`）**
   - 在 `crates/ea-protocol/src/lib.rs` 新增 `WorkspaceKind`（`document_dir`、`managed_git_repo`、`authorized_project_copy`、`legacy_shared`）、`SessionMeta` 可选工作区元数据字段（`workspace_kind`、`baseline_sha`、`task_branch`、`git_initialized`），以及 `BotWorkspaceConfig`、`WorkspaceDiagnosticReport`、`DepartmentProjectView`、`ProjectChangeSetPreview`、`ProjectPublishSelection` / `ProjectPublishResult`、`LegacyWorkspaceMigrationPreview` / `LegacyWorkspaceMigrationResult`、`GitRemoteApprovalView`。
   - 新增 `crates/ea-gateway/src/workspace_provisioner.sql`（由 `Departments::open` 幂等加载，向后兼容历史库）与 `crates/ea-gateway/src/workspace_provisioner.rs`：
     - 服务端按岗位自动推导默认工作区类型（`dev` / `qa` / `backend` / `frontend` / `fullstack` / `secops` / `release` / `sre` / `engineer` 默认 `managed_git_repo`），创建 TeamBot 时通过 `Placement` 同步持久化。
     - 可信宿主侧 `run_host_git` 使用清空环境变量（`GIT_CONFIG_NOSYSTEM=1`、`GIT_CONFIG_GLOBAL=/dev/null`、`GIT_TEMPLATE_DIR=""`、`GIT_TERMINAL_PROMPT=0`）初始化受管仓库并写入内部岗位署名，绝不继承宿主机用户 `~/.gitconfig`、Hooks 或凭据。
     - 同一工作区操作通过 `GatewayState::workspace_locks` 互斥串行化；会话恢复时校验仓库完整性并保留全部未提交修改。
     - 旧共享工作区（`legacy_shared`）绝不自动 `git init` 或自动提交，并提供显式 `migration-preview` / `migrate`（支持活跃会话排空拦截、备份拷贝、可选切换与双向回退，完整保留原目录）。

2. **沙盒安全收紧、PTY 统一边界与 Plan/Viewer 只读模式（`ea-sandbox`, `ea-core`）**
   - `crates/ea-sandbox/src/lib.rs` 与 `seatbelt.rs`：新增 `require_sandbox`、`read_only`、`sandbox_exec_override` 与 `SandboxError::Unavailable`，当企业/强制隔离要求开启且 OS 沙盒不可用时严格 Fail-Closed，不再静默回退到无沙盒 shell。
   - 收紧 macOS Seatbelt SBPL 规则：阻断宿主机 `~/.ssh`、`~/.aws`、`~/.gnupg`、`~/.gitconfig`、`~/.config/git`、`~/.netrc`、`~/Library/Keychains` 与 `<data_dir>`（仅显式放行当前工作区与当前会话 `attachments/` / `mcp/`），`read_only == true` 时内核层面剥夺工作区写入权限；统一子进程 `$HOME` 至沙盒临时隔离目录并剥离敏感环境变量；`prepare_pty_sandbox_launch` 为 PTY 与 `run_shell` 共用同款沙盒与 scrubbed env。
   - `crates/ea-core/src/tools/shell_pty.rs` 与 `mod.rs`：Plan / Viewer 模式放行白名单只读 `git` 查询（`status` / `diff` / `log` / `show` / `rev-parse` / `ls-files` / `merge-base` / `shortlog` / `describe` / 只读 `branch`，且拦截 `-c`/`-C`/元字符/写参数并在 Seatbelt `read_only=true` 下执行），继续拦截写文件、`git commit` 与 `pty_exec_or_open`。

3. **受控项目副本、安全 dotfile、多文件事务发布与远端 Push 门控（`ea-gateway`, `ea-sandbox`）**
   - `crates/ea-gateway/src/project_workspace.rs` 新增部门项目列表 `GET /api/departments/{dept}/projects`、更新策略/协作 Bot `PATCH /api/projects/{project}`、成员增改 `PUT /api/projects/{project}/members`、多文件基线对比 `GET /api/sessions/{id}/project-changes` 与 `POST /api/sessions/{id}/project-changes/publish`（在 `publication_lease` 锁下先全量校验期望 digest，任一冲突返回 `409 Conflict` 且不破坏项目根目录；写入失败自动回滚并更新 `project_baselines` 与审计日志）。
   - 项目副本创建独立 `.git` 仓库（分支 `ea/task-<short>`，独立对象库，不链接宿主 `.git/worktrees`），允许安全构建 dotfile（`.gitignore`、`.editorconfig`、`.cargo`、`.env.example` 等），严格剔除 `.git`、`.env`、`.pem`、`.key`、`id_rsa*`、`.npmrc` 等敏感文件。
   - `crates/ea-sandbox/src/git_relay.rs` 解析 Smart HTTP `git-receive-pack` pkt-line 校验仓库白名单、过期时间、受保护分支（`main`/`master` 默认禁止）、单次消费上限；与 `verify_and_consume_git_push_approval` 联调实现 SHA 绑定、过期失效、撤销失效与防重放。

4. **集中环境诊断与桌面端三语 UI 闭环（`apps/desktop`）**
   - `CreateTeamBotModal`：4 类工作区选择器（按 `job_code` 自动联动默认推荐类型）、`authorized_project_copy` 默认项目选择、内联「检查环境」诊断检查结果。
   - `AdminConsolePanel`（组织与权限 → 部门管理）：部门项目列表/新建/写策略切换/成员权限维护、旧共享工作区迁移预览/确认备份切换/回退操作。
   - `BotDetailsPane`：当前会话工作区卡片（类型、Git 就绪、分支、基线短 SHA）、一键「检查环境」与「复制脱敏报告」、授权项目新会话入口，以及多文件变更预览与「发布全部变更至项目根」卡片。
   - 完整同步 `en-US`、`zh-CN`、`ja-JP` 词条与 `{placeholder}` 契约（零 Emoji），并适配 Sand Dark / Light 主题令牌。

---

## 二、自动化与视觉验证结果

| 验证项 | 命令 | 结果 |
| --- | --- | --- |
| `ea-sandbox` 单元测试 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-sandbox --locked --jobs 4` | **6 passed, 0 failed**（含 Fail-Closed、Read-Only Seatbelt、隔离 `$HOME`、Git Relay pkt-line / 受保护分支 / 过期 / 单次消费） |
| `ea-core` 库测试 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-core --lib --locked --jobs 4` | **27 passed, 0 failed**（含 `plan_mode_allows_readonly_git_query_and_blocks_mutating_shell_and_pty`） |
| `ea-gateway` Stage D 与可见性测试 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test managed_git_workspace --test workspace_visibility_matrix --locked --jobs 4` | `managed_git_workspace` **6 passed, 0 failed**；`workspace_visibility_matrix` **3 passed, 0 failed** |
| `ea-gateway` 阶段 A/C 回归 + Daemon 编译 | `NO_PROXY=localhost,127.0.0.1,::1 cargo test -p ea-gateway --test stage_a_enterprise_foundation --test tool_profile_enforcement --locked --jobs 4 && cargo build -p ea-daemon --bin ea-daemon --locked --jobs 4` | `stage_a_enterprise_foundation` **5 passed**；`tool_profile_enforcement` **2 passed**；`ea-daemon` 编译成功 |
| 桌面端类型检查、单测、Vitest 与构建 | `cd apps/desktop && npm test` | TypeScript `0` 错误；Node 单测 `65/65` 通过；Vitest **19/19 套件（126/126 用例）** 通过；`build.mjs` 退出 `0` |
| Electron 真实客户端 Smoke | `cd apps/desktop && npm run smoke` | `default`、`personal_off`、`enterprise` 三套 profile 全部 `ELECTRON_SMOKE_OK` |
| Electron 6 场景视觉检查 | `stage_d_visual_verify.mjs` 实机截图并逐张读取 | 覆盖 `zh-CN`/`en-US`/`ja-JP` × 深色/浅色 × `1280x800` 与 `1080x700`（BotDetailsPane 工作区与多文件发布、AdminConsolePanel 项目管理与旧目录迁移、CreateTeamBotModal 工作区向导与诊断），全部 `overflowX: false`、无错位重叠或文字截断 |

---

## 三、需真实企业环境现场验收项目

以下测试依赖外部企业服务、物理多机部署或外部真实远程仓库，本地已用本地 WireMock / HTTP Git Relay 完成等效闭环并在本文档单列为现场待验收项：
1. 真实企业 Gitea / GitLab / GitHub Enterprise Server 联调下的分支推送与 Pull Request 创建及 webhook 回执验收。
2. Mac Studio 本地推理机多用户高并发场景下，多团队同时编译/单测（如多份独立 Cargo `target/`）的磁盘与 CPU 配额验证。
3. 真实企业 OIDC/AD 身份登录态与真实企业项目根目录（SMB/APFS）在多客户端跨机接入时的权限继承复核。

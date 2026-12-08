# EnterpriseAgent

EnterpriseAgent is a headless Rust Agent Daemon (`crates/*`) paired with a formal TypeScript + React 19 + esbuild Electron desktop client (`apps/desktop`) modeled on **Muse** (Personal Assistants) and **Grok Bot** (Shared Team Bots / Digital Employees), selectively vendoring Apache-2.0 infrastructure from `xai-org/grok-build`.

## Workspace Architecture

### Rust Daemon (`crates/*` + `vendor/grok-build/*`)

- `vendor/grok-build/`: Selectively vendored Apache-2.0 crates from `xai-org/grok-build`:
  - `xai-token-estimation`, `xai-interjection-core`, `xai-grok-compaction`, `xai-tool-types`, `xai-sandbox-net`, `xai-grok-egress-proxy` (extended with `allow_private_ips` and host-brokered `HeaderInjector`)
- `crates/ea-protocol`: `Submission`/`Op` (SQ) and `Event`/`EventMsg` (EQ) wire contracts, `ProviderConfig`, `DaemonConfig`, `SecurityPreset`
- `crates/ea-llm`: DeepSeek (`deepseek-reasoner` / `deepseek-chat` with multi-turn `reasoning_content` + prompt cache metrics), Mac Studio OpenAI-compatible inference (`Qwen 3.8 Next`), and `Mock` provider
- `crates/ea-policy`: Enterprise Sentinel policy engine (`Allow`/`Ask`/`Deny`) + SQLite WAL `audit_events`
- `crates/ea-workspace`: Path-confined FS tools, 3-pass fuzzy `apply_patch`, Shadow Git checkpoints, and per-session `WorktreeGuard` isolation
- `crates/ea-sandbox`: macOS Seatbelt and native Windows MXC ProcessContainer shell isolation, bounded streaming output, and process-tree cleanup
- `crates/ea-mcp`: Native JSON-RPC 2.0 MCP Client Hub (`stdio` subprocesses & Streamable `http`)
- `crates/ea-extensions`: Active Memory (`global` / `workspace` / `agent`), `SKILL.md` discovery & persistence, Lifecycle Hooks, and Outbound IM Notifications
- `crates/ea-scheduler`: Persistent Cron, Interval, One-Shot, and authenticated Webhook routine scheduler
- `crates/ea-core`: `SessionHandle` & `SessionActor`, atomic per-session history persistence (`sessions/<id>/history.json`), concurrent-read / exclusive-write tool scheduler, Plan/Execute gating, Compaction, Subagents, `web_fetch`
- `crates/ea-gateway`: Axum REST + WebSocket server with Principal directory (`principals` SQLite table), Agent/Team Bot governance & RBAC, session rename/delete with detached worktree cleanup, and `.jsonl` rollout `after_seq` replay
- `crates/ea-daemon`: Standalone CLI daemon (`ea-daemon serve`)

### Desktop Client (`apps/desktop`)

Structured as a strict TypeScript + React 19 + esbuild multi-plane Electron application:

```text
apps/desktop/
├── tools/                        # esbuild builder, watch dev runner, E2E --smoke-test harness
├── tests/                        # Node --import tsx --test unit & integration specs
└── src/
    ├── shared/                   # Wire contracts: StandardSchema RPC edges, Coordinator WireFrame v3, deep-links
    ├── preload/                  # Context-isolated window.grokDesktop bridge & Coordinator PortLease
    ├── coordinator/              # Out-of-band DataEndpoint + REST/WebSocket daemon gateway client
    ├── main/                     # Main process, LocalDaemonSupervisor, atomic settings, sender-trust guards, RPC handlers
    └── renderer/                 # React 19 UI: AppRuntime, TranscriptStoreRegistry, Sidebar, Stage, 7-tab Inspector, Modals
```

Two first-class Agent archetypes are built in:

1. **Personal Assistant (`personal`)**: Private 1:1 copilot (`@muse`) with multi-scope Active Memory (`global` / `workspace` / `agent`), personal routines, and `SKILL.md` playbooks, plus 1-click promotion/cloning into a Team Bot.
2. **Team Bot / Digital Employee (`team_bot`)**: Shared collaborator bots (`@sec-fixer`, `@release-steward`) with Owner/Manager/Approver RBAC governance, isolated per-thread Git worktrees, host-brokered Service Account HTTP secrets, and Shadow Git rollback / cumulative branch diff inspection.

### Internationalization

The desktop UI ships in **Simplified Chinese (`zh-CN`)**, **Japanese (`ja-JP`)**, and **US English (`en-US`)**. Every role can switch the display language under **Settings → Language**; the preference is validated and persisted per device in host settings, then applied immediately to the React renderer, `document.lang`, window/document title, native dialogs, and the application menu. Dates, times, numbers, list separators, and plural forms use `Intl` with the active locale.

Message catalogs live in [`apps/desktop/src/shared/i18n/locales`](apps/desktop/src/shared/i18n/locales). English is the typed source of truth, and the other catalogs are compile-time checked against its shape. `npm run test:unit` enforces key parity, non-empty copy, placeholder parity, plural interpolation, locale detection, and persistence.

## Developer Commands (`Makefile`)

```bash
make build       # Release Rust daemon + desktop typecheck & esbuild bundle
make dev         # Build ea-daemon and start Electron with watch mode
make dev-win     # Windows PowerShell launcher (see Windows Development below)
make test        # cargo test --workspace + desktop typecheck, unit tests & bundle
make smoke       # Headless E2E Electron smoke test against live ea-daemon (--smoke-test)
make format      # Prettier write + rustfmt
```

Or invoke directly:

```bash
cargo test --workspace
cargo build --release -p ea-daemon
cd apps/desktop && npm install && npm test && npm run smoke
```

### Windows Development

Requirements: Windows 10/11, Node.js >=22.12, PowerShell 5.1+, and the Rust toolchain (unless you use a remote daemon).

```powershell
# Recommended: works from Explorer or cmd.exe even when PowerShell script execution is restricted
.\scripts\dev.cmd

# Or run the PowerShell script explicitly
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\dev.ps1

# Use an already-running remote daemon (skips the local cargo build)
.\scripts\dev.ps1 -DaemonUrl http://192.168.1.50:9800

# Desktop-only workflow with a separately managed daemon
.\scripts\dev.ps1 -SkipDaemon
```

Both `scripts/dev.ps1` and `scripts/dev.sh` default `ELECTRON_MIRROR` to `https://npmmirror.com/mirrors/electron/`, detect a partially installed Electron binary (`node_modules/electron/dist/electron[.exe]`), run `node node_modules/electron/install.js` and `npm rebuild electron` to repair it, and retry a failed `npm install` through the `https://registry.npmmirror.com` mirror. Override the defaults with `-ElectronMirror` / `-NpmRegistry` (Windows) or `EA_ELECTRON_MIRROR` / `EA_NPM_REGISTRY` (both platforms).

If a previous install left Electron broken, repair it directly:

```powershell
cd apps\desktop
$env:ELECTRON_MIRROR = "https://npmmirror.com/mirrors/electron/"
node node_modules\electron\install.js
```

### Remote Workspaces & Managed Sandboxes

Personal and group chats no longer send the employee machine's local `cwd` to the daemon. When no workspace is chosen, the daemon provisions an isolated per-session sandbox under `<data_dir>/workspaces/<caller_id>/<session_id>`. The new-conversation page calls `GET /api/workspaces` and lets users pick that sandbox or a server-hosted repository; local folder browsing remains available only when the daemon endpoint is loopback. Configure discoverable server roots in **Settings → Daemon → Server workspace roots** (one path per line), in `config.toml` (`workspace_roots = ["/Users/bot/repos"]`), or via the daemon-side `EA_WORKSPACE_ROOTS` environment variable (path-separator separated).

Attachments are stored under `<data_dir>/sessions/<session_id>/attachments/`. The daemon grants `read_file` and sandboxed shell commands read-only access to that directory and the session's `mcp/` spill directory.

The Mac mini deployment script creates and registers `$HOME/.enterprise-agent/repositories` on `install` and `update`. With `EA_DAEMON_HOME` set, it uses `repositories` under that directory. Select it as the Team Bot's shared code workspace and clone each repository into its own subdirectory. Use `--workspace-root` to register additional server directories.

### Windows daemon shell

`run_shell` launches Windows PowerShell through [Microsoft MXC ProcessContainer](https://learn.microsoft.com/en-us/windows/apps/develop/mxc/platform-support). Use a current Windows 11 installation with native ProcessContainer and filesystem deny support. Build the daemon from a Visual Studio Developer PowerShell using `cargo build --release -p ea-daemon`. The daemon checks those capabilities before executing any shell command.

Shell commands start in the session workspace and retain the normal Sentinel approval policy, output streaming, timeout, and interruption. The workspace and per-run temporary directory are writable. Shell networking, including localhost, is blocked. Use `web_fetch` or a configured connector for network operations. Interactive PTY sessions require a separate backend.

If a remote Windows daemon reports `failed to spawn shell` or `failed to spawn PTY` alongside a Windows path error, rebuild on the server, replace the executable used by its launcher or service, and restart the daemon with its existing configuration and data directory. From the Windows host, use the newly built executable to check the running daemon on its configured port.

```powershell
.\target\release\ea-daemon.exe status --port 9800
```

`windows-mxc-processcontainer` indicates host support for the sandbox. `windows-mxc-unavailable` indicates that the required MXC features are unavailable. `windows-powershell-unavailable` indicates that the host cannot locate Windows PowerShell. `not reported by the running daemon` indicates an older daemon without this diagnostic. After an update, verify with a new chat turn asking the agent to run `Get-Location` via `run_shell`.

The version check reports host capabilities. An actual launch can still fail while Windows applies the sandbox policy or starts the process. If `run_shell` fails to start, use the reported stage and Windows error code to diagnose the launch. On affected Windows builds, a deny rule beneath a missing directory can cause `CreateProcessSecurityEnvironment` to return `0x80070003`. The daemon handles ordinary directories, Git repositories, and Git worktrees when building those rules. [Microsoft MXC issue #1576](https://github.com/microsoft/mxc/issues/1576)

On a supported Windows host, run the isolation and cancellation tests with:

```powershell
$env:EA_REQUIRE_WINDOWS_SHELL_SANDBOX = '1'
cargo test -p ea-sandbox windows::tests
```

## Team Bot Completion

Team Bot completion follows [`docs/dev-guides/TEAM_BOT_COMPLETION_DEV_GUIDE.md`](docs/dev-guides/TEAM_BOT_COMPLETION_DEV_GUIDE.md): per-viewer roster projection (`viewer_role` / `viewer_session_id`), private 1:1 transcript isolation, restricted visibility with Viewer/Department/Organization grants, credential-free Bot cloning, Task Threads from any message, the background-work capsule, shared-memory/skill review queues, group-room reply routing with incremental `<room_shared_context>`, `[PASS]` settlement, single-member cancellation, shared room workspaces/artifacts, routine completion sync/cooldown, and per-Bot Slack/Microsoft Teams channel installations with an inbound event bridge.

The five Phase 7 acceptance tests live in [`crates/ea-gateway/tests/team_bot_completion.rs`](crates/ea-gateway/tests/team_bot_completion.rs).

### Multi-Employee Identity Isolation
### UI 与国际化开发规范

所有 UI 变更必须经过自动化测试与视觉检查，所有用户可见文本必须同时提供 `en-US`、`zh-CN`、`ja-JP` 三种翻译，禁止使用 emoji 图标。详细强制规则见 [DEVELOPMENT_CONVENTIONS.md](DEVELOPMENT_CONVENTIONS.md)。

### Cross-Platform Notifications & Tray

The desktop client keeps running in the Windows system tray / macOS menu bar after the window is closed, sends native notifications on both platforms, and mirrors every proactive reminder/report into the originating chat session so users can reply naturally. A per-employee `/ws/user` stream carries durable notification events and cache-invalidation frames only; the renderer shows foreground toasts, a notification-center drawer, unread badges, and a retry-backed inbox sync after sleep/reconnect.

### SOUL & MEMORY Generation

Bots can be provisioned from literal-safe role templates (title, role, creator context, trusted skills, routines, and seeded journal memory). Personal owners and Team Bot Owner/Managers can update SOUL identity in chat through the static `update_bot_soul` tool; collaborator proposals enter the shared review queue. Memory now supports `User` scope isolation, `Profile`/`Log`/`Journal` tiers, versioned team summaries, cross-assistant import with UTF-16/credential validation, deterministic pre-compaction flush, Dream consolidation, batch promotion counters, and Personal → Team memory migration receipts. `AgentStateChanged` broadcasts carry only agent IDs and family names for renderer cache invalidation.


Authenticated `Op::UserTurn` submissions are stamped server-side from the session token; client-supplied `author` values are ignored. Team Bot 1:1 sessions and task threads are strictly owner-scoped (legacy ownerless Agent sessions are repaired at startup), while group workers keep an anonymous Block 1 and receive a per-turn `<current_speaker>` identity header. The desktop flushes transcripts and closes old WebSocket streams on logout/account switch, and renders self messages on the right and colleague messages on the left with employee ID/role badges.


## Connecting Mac Studio (`Qwen 3.8 Next`) + Migrating Daemon to Mac mini

1. **On Mac Studio (Mother-ship Inference)**: Start your OpenAI-compatible server (MLX / vLLM / SGLang) listening on LAN, e.g. `http://mac-studio.local:8000/v1`.
2. **On Mac mini**: Run `./deploy/mac-mini-daemon.sh install` and set the E1001 password. The user-level LaunchAgent starts at login and runs the daemon under `caffeinate`. Use `status`, `logs`, `backup`, and `update` to manage it. To deploy without Rust on the server, run `./deploy/pack-daemon-bundle.sh` on a Mac with the target architecture, extract the resulting archive on Mac mini, and run `./mac-mini-daemon.sh install`.
3. **On employee desktops**: Enter the Mac mini address and gateway token in **Server connection** on the login page. To distribute a preconfigured installer, run `./deploy/build-client-installer.sh --server http://mac-mini.local:9800 --token-file /path/to/daemon.env --platform all` on a build Mac. On Windows, use `deploy/build-client-installer.ps1` with the same options and `--platform win`. The installers are written to `apps/desktop/release/`. The gateway token is embedded in the installers, so distribute them through an internal channel.
4. **In Desktop Settings (system administrators)**: Select the **Mac Studio Qwen** model preset and set its server URL.

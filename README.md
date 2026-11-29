# EnterpriseAgent

EnterpriseAgent is a headless Rust Agent Daemon + minimalist Electron verification desktop client modeled on **Muse / Grok Bot** enterprise architecture, selectively vendoring Apache-2.0 infrastructure from `xai-org/grok-build`.

## Workspace Architecture

- `vendor/grok-build/`: Selectively vendored Apache-2.0 crates from `xai-org/grok-build`:
  - `xai-token-estimation`: context-window & threshold arithmetic
  - `xai-interjection-core`: mid-turn `Steer` interjection buffer
  - `xai-grok-compaction`: tool-pair-safe compaction split selector
  - `xai-tool-types`: canonical tool schema definitions
  - `xai-sandbox-net`: extracted exact-origin network policy & call-attribution types
  - `xai-grok-egress-proxy`: host-side HTTP/CONNECT proxy enhanced with `allow_private_ips` (LAN inference) and `HeaderInjector` (Zero-Trust Credential Broker)
- `crates/ea-protocol`: `Submission`/`Op` (SQ) and `Event`/`EventMsg` (EQ) wire contracts, `ProviderConfig`, `DaemonConfig`, `SecurityPreset`
- `crates/ea-llm`: DeepSeek (`deepseek-reasoner` / `deepseek-chat` with mandatory `reasoning_content` multi-turn round-trip & prompt cache metrics), Mac Studio OpenAI-compatible local inference (`Qwen 3.8 Next` with `<think>` stream splitting), and `Mock` provider
- `crates/ea-policy`: Enterprise Sentinel policy engine (`Allow`/`Ask`/`Deny`) + SQLite WAL `audit_events`
- `crates/ea-workspace`: Path-confined FS tools, 3-pass fuzzy `apply_patch`, Shadow Git non-invasive checkpoints, CoW `WorktreeGuard`
- `crates/ea-sandbox`: macOS `/usr/bin/sandbox-exec` (Seatbelt) per-call confinement, `killpg` process-group reaper, dual-ring stdout/stderr truncation, and Egress Proxy bridge
- `crates/ea-mcp`: Native JSON-RPC 2.0 MCP Client Hub (`stdio` subprocesses & Streamable `http`), dynamically exposing `mcp__<server>__<tool>`
- `crates/ea-extensions`: Active Memory (`global` & `workspace` SQLite + `.agent/MEMORY.md`), `SKILL.md` discovery & `/skillify`, Lifecycle Hooks (`PreToolUse`/`PostToolUse`/`Stop`), and Outbound IM Notifications (Feishu / Slack / WeCom)
- `crates/ea-scheduler`: Persistent 5-field POSIX Cron, Interval, One-Shot, and authenticated Inbound Webhook (`POST /api/webhooks/{id}`) routine scheduler
- `crates/ea-core`: `SessionHandle` & `SessionActor`, `RwLock` concurrent-read / exclusive-write tool scheduler, Plan/Execute gating, Compaction, Subagents, `web_fetch`
- `crates/ea-gateway`: Axum REST + WebSocket server with `.jsonl` rollout `after_seq` disconnect/reconnect replay plus Routines/Webhooks/MCP/Memory/Skills/Hooks APIs
- `crates/ea-daemon`: Standalone CLI daemon (`ea-daemon serve`)
- `apps/desktop`: Minimalist Electron GUI client (`apps/desktop`)

## Quickstart (MacBook Pro Local Dev)

```bash
# Optional: supply DeepSeek key via env (or enter it in GUI Settings)
export DEEPSEEK_API_KEY="sk-..."

./scripts/dev.sh
```

Or run the daemon and Electron client separately:

```bash
cargo build --release -p ea-daemon
./target/release/ea-daemon serve --host 127.0.0.1 --port 9800

cd apps/desktop
npm install
npm start
```

## Connecting Mac Studio (`Qwen 3.8 Next`) + Migrating Daemon to Mac mini

1. **On Mac Studio (Mother-ship Inference)**:
   Start your OpenAI-compatible server (MLX / vLLM / SGLang) listening on LAN, e.g. `http://mac-studio.local:8000/v1`.
2. **On Mac mini (24/7 Agent Daemon Host)**:
   Run `./deploy/install-mac-mini.sh` (or run `ea-daemon serve --host 0.0.0.0 --port 9800 --auth-token "<secret>"`).
3. **In Electron GUI (`Provider & Sentinel`)**:
   - Set **Daemon Endpoint** to `http://<mac-mini-ip>:9800` and paste your Bearer token.
   - Click **Mac Studio Qwen 3.8 Next**, verify `http://mac-studio.local:8000/v1` and model `qwen3.8-next`, enable **Allow Private LAN IPs in Egress Proxy**, and click **Save & Apply**.

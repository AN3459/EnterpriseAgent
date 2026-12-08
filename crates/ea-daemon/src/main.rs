use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use ea_gateway::{GatewayState, agents::AgentStore, build_router};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "ea-daemon", version, about = "EnterpriseAgent Headless Daemon")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the HTTP + WebSocket Agent Daemon
    Serve {
        /// Host address to bind (use 127.0.0.1 for local sidecar, 0.0.0.0 for Mac mini LAN)
        #[arg(long, env = "EA_HOST", default_value = "127.0.0.1")]
        host: String,
        /// TCP port to listen on
        #[arg(long, env = "EA_PORT", default_value_t = 9800)]
        port: u16,
        /// Persistent data directory (SQLite DB, rollout.jsonl, Shadow Git checkpoints, config.toml)
        #[arg(long, env = "EA_DATA_DIR")]
        data_dir: Option<PathBuf>,
        /// Optional Bearer auth token (recommended when binding 0.0.0.0 on Mac mini)
        #[arg(long, env = "EA_AUTH_TOKEN", hide_env_values = true)]
        auth_token: Option<String>,
        /// Additional server workspace directory. Repeat this option or set EA_WORKSPACE_ROOTS
        /// to an OS-separated path list (colon on macOS).
        #[arg(long = "workspace-root")]
        workspace_roots: Vec<PathBuf>,
        /// Allow private addresses in daemon egress policy.
        #[arg(long, env = "EA_ALLOW_PRIVATE_EGRESS")]
        allow_private_egress: bool,
    },
    /// Reset the password of an existing employee in the local data directory.
    SetPassword {
        #[arg(long, env = "EA_DATA_DIR")]
        data_dir: Option<PathBuf>,
        /// Principal id or employee id.
        #[arg(long, default_value = "usr_alice")]
        principal: String,
        #[arg(
            long,
            required_unless_present = "password_stdin",
            conflicts_with = "password_stdin"
        )]
        password: Option<String>,
        /// Read the password from standard input instead of putting it in the command line.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Report the health of the local daemon.
    Status {
        #[arg(long, env = "EA_PORT", default_value_t = 9800)]
        port: u16,
        #[arg(long, env = "EA_AUTH_TOKEN", hide_env_values = true)]
        auth_token: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,tower_http=warn")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Serve {
            host,
            port,
            data_dir,
            auth_token,
            workspace_roots,
            allow_private_egress,
        } => {
            let resolved_data = data_dir.unwrap_or_else(default_data_dir);
            let addr = SocketAddr::new(host.trim_matches(['[', ']']).parse()?, port);
            let state = GatewayState::initialize(resolved_data.clone(), auth_token)?;
            {
                let mut config = state.config.write();
                let roots_from_env = std::env::var_os("EA_WORKSPACE_ROOTS").unwrap_or_default();
                for root in std::env::split_paths(&roots_from_env).chain(workspace_roots) {
                    if !root.as_os_str().is_empty() && !config.workspace_roots.contains(&root) {
                        config.workspace_roots.push(root);
                    }
                }
                config.allow_private_egress_ips |= allow_private_egress;
            }
            state.start_background_services();
            let router = build_router(state);

            let listener = tokio::net::TcpListener::bind(addr).await?;
            tracing::info!(
                "EnterpriseAgent Daemon listening on http://{addr} (data_dir={})",
                resolved_data.display()
            );
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown_signal())
                .await?;
        }
        Commands::SetPassword {
            data_dir,
            principal,
            password,
            password_stdin,
        } => {
            let password = if password_stdin {
                let mut input = String::new();
                std::io::stdin().read_to_string(&mut input)?;
                input
            } else {
                password.unwrap_or_default()
            };
            let password = password.trim();
            anyhow::ensure!(
                password.chars().count() >= 6,
                "password must contain at least 6 characters"
            );
            let store = AgentStore::open(
                &data_dir
                    .unwrap_or_else(default_data_dir)
                    .join("enterprise_agent.db"),
            )?;
            let record = store
                .list_principals()?
                .into_iter()
                .find(|p| p.id == principal || p.employee_id.eq_ignore_ascii_case(&principal))
                .with_context(|| format!("unknown principal: {principal}"))?;
            store.upsert_principal_with_password(&record, Some(password))?;
            println!(
                "Password updated for {} ({})",
                record.employee_id, record.id
            );
        }
        Commands::Status { port, auth_token } => print_status(port, auth_token).await?,
    }

    Ok(())
}

#[derive(serde::Deserialize)]
struct DaemonHealth {
    status: String,
    version: String,
    active_sessions: usize,
    shell_sandbox: Option<String>,
}

async fn print_status(port: u16, auth_token: Option<String>) -> anyhow::Result<()> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(3))
        .build()?;
    let address = format!("http://127.0.0.1:{port}");
    let mut request = client.get(format!("{address}/api/health"));
    if let Some(token) = auth_token.filter(|token| !token.trim().is_empty()) {
        request = request.bearer_auth(token.trim());
    }
    let health: DaemonHealth = request
        .send()
        .await
        .with_context(|| format!("daemon is unreachable at {address}"))?
        .error_for_status()?
        .json()
        .await?;
    anyhow::ensure!(health.status == "ok", "daemon reported an unhealthy status");
    println!(
        "Daemon is running at {address} (version {}, active sessions: {})",
        health.version, health.active_sessions
    );
    println!(
        "Shell sandbox: {}",
        health
            .shell_sandbox
            .as_deref()
            .unwrap_or("not reported by the running daemon")
    );
    Ok(())
}

fn default_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".enterprise-agent")
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("Shutting down ea-daemon cleanly");
}

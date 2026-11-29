use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use ea_gateway::{GatewayState, build_router};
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
        #[arg(long, env = "EA_AUTH_TOKEN")]
        auth_token: Option<String>,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,tower_http=warn")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Serve {
            host,
            port,
            data_dir,
            auth_token,
        } => {
            let resolved_data = data_dir.unwrap_or_else(default_data_dir);
            let state = GatewayState::initialize(resolved_data.clone(), auth_token)?;
            state.start_background_services();
            let router = build_router(state);

            let addr: SocketAddr = format!("{host}:{port}").parse()?;
            tracing::info!(
                "EnterpriseAgent Daemon listening on http://{addr} (data_dir={})",
                resolved_data.display()
            );
            let listener = tokio::net::TcpListener::bind(addr).await?;
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown_signal())
                .await?;
        }
    }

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

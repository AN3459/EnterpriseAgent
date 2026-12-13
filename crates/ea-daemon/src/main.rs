use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use ea_gateway::{GatewayState, agents::AgentStore, build_router};
use tracing_subscriber::EnvFilter;
use xai_crash_handler::CrashHandlerConfig;
use xai_grok_diag_server::{DiagHandle, DiagListener, DiagServeOptions};
use xai_grok_lifecycle::{
    HandlerName, HandlerOutcome, LifecycleBroker, LifecycleConfig, PreStopEvent, PreStopHandler,
};
use xai_grok_workspace_daemon::daemonize::PidFile;
use xai_tracing_macros::timed;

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
        /// Optional loopback TCP port for the diagnostics/lifecycle HTTP server (/ready, /statusz).
        #[arg(long, env = "EA_DIAG_PORT")]
        diag_port: Option<u16>,
        /// Optional Unix socket path for the diagnostics/lifecycle HTTP server.
        #[arg(long, env = "EA_DIAG_SOCKET")]
        diag_socket: Option<PathBuf>,
        /// Disable OS sleep assertion while the daemon is serving.
        #[arg(long, env = "EA_ALLOW_SLEEP")]
        allow_sleep: bool,
        /// Optional enterprise OTLP traces endpoint (disabled by default for air-gapped safety).
        #[arg(long, env = "EA_OTEL_ENDPOINT")]
        otel_endpoint: Option<String>,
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

struct DaemonShutdownHandler {
    shutdown_tx: tokio::sync::watch::Sender<bool>,
}

impl PreStopHandler for DaemonShutdownHandler {
    fn pre_stop<'a>(
        &'a self,
        _event: &'a PreStopEvent,
    ) -> xai_grok_lifecycle::HandlerFuture<'a> {
        Box::pin(async move {
            let _ = self.shutdown_tx.send(true);
            HandlerOutcome::Ok
        })
    }
}

fn build_lifecycle_broker(
    data_dir: &std::path::Path,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
) -> anyhow::Result<LifecycleBroker> {
    let broker = LifecycleBroker::new(LifecycleConfig {
        image_dir: data_dir.join("lifecycle/handlers.d"),
        state_dir: Some(data_dir.join("lifecycle/state")),
        exec_log: data_dir.join("lifecycle/exec.log"),
    });
    broker.register_builtin(
        HandlerName::try_from("daemon-shutdown")?,
        Arc::new(DaemonShutdownHandler { shutdown_tx }),
    )?;
    Ok(broker)
}

struct OtelNoopHttpAuth;

impl xai_grok_auth::HttpAuth for OtelNoopHttpAuth {
    fn apply(&self, builder: reqwest::RequestBuilder, _base_url: &str) -> reqwest::RequestBuilder {
        builder
    }
}

fn init_tracing(otel_endpoint: Option<&str>) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,tower_http=warn"));
    let fmt_layer = tracing_subscriber::fmt::layer();

    if let Some(endpoint) = otel_endpoint.map(str::trim).filter(|s| !s.is_empty()) {
        let creds = Arc::new(xai_grok_auth::StaticAuthCredentialProvider::new(
            Box::new(OtelNoopHttpAuth),
            None,
        ));
        let otel_layer = xai_grok_otel::provider::build_otel_layer(
            xai_grok_otel::config::OtelClientInfo {
                client_name: "enterprise-agent-daemon",
                client_version: env!("CARGO_PKG_VERSION"),
                service_version: env!("CARGO_PKG_VERSION"),
                app_entrypoint: "ea-daemon",
            },
            xai_grok_otel::config::OtelLayerConfig {
                credentials: creds,
                token_header_value: String::new(),
                alpha_test_key: None,
                exporter: xai_grok_otel::config::OtelExporterConfig {
                    traces_url: endpoint.to_string(),
                    extra_headers: Vec::new(),
                    export_interval: Some(Duration::from_secs(10)),
                    timeout: Some(Duration::from_secs(5)),
                    enabled: true,
                },
            },
            xai_grok_otel::provider::OtelProviderMode::Server,
            Arc::new(|| true),
            Arc::new(|spans| {
                for span in spans.iter_mut() {
                    for attr in span.attributes.iter_mut() {
                        let raw = attr.value.as_str().into_owned();
                        let redacted = xai_grok_secrets::redact_secrets(&raw);
                        if redacted != raw {
                            attr.value = redacted.into_owned().into();
                        }
                    }
                }
            }),
        );
        let _ = tracing_subscriber::registry()
            .with(env_filter)
            .with(fmt_layer)
            .with(otel_layer)
            .try_init();
    } else {
        let _ = tracing_subscriber::registry()
            .with(env_filter)
            .with(fmt_layer)
            .try_init();
    }
}

fn main() -> anyhow::Result<()> {
    xai_grok_extra_ca::ensure_default_crypto_provider();
    let cli = Cli::parse();
    let otel_ep = match &cli.command {
        Commands::Serve { otel_endpoint, .. } => otel_endpoint.as_deref(),
        _ => None,
    };
    init_tracing(otel_ep);

    match cli.command {
        Commands::Serve {
            host,
            port,
            data_dir,
            auth_token,
            workspace_roots,
            allow_private_egress,
            diag_port,
            diag_socket,
            allow_sleep,
            otel_endpoint: _,
        } => {
            let resolved_data = data_dir.unwrap_or_else(default_data_dir);
            let crash_dir = resolved_data.join("crashes");
            if let Some(report) = xai_crash_handler::check_previous_crash(&crash_dir) {
                tracing::warn!(
                    signal = report.signal_name,
                    timestamp = report.timestamp,
                    report_path = %report.report_path.display(),
                    "Detected crash report from previous ea-daemon run"
                );
            }
            let _ = xai_crash_handler::install(CrashHandlerConfig {
                app_version: env!("CARGO_PKG_VERSION").to_string(),
                crash_dir,
            });

            let pid_path = resolved_data.join("ea-daemon.pid");
            let _pid_lock = PidFile::acquire(&pid_path)?.ok_or_else(|| {
                anyhow::anyhow!(
                    "another ea-daemon instance is already running for data_dir {} (pidfile {})",
                    resolved_data.display(),
                    pid_path.display()
                )
            })?;
            let _sleep_guard = (!allow_sleep).then(|| {
                xai_system_power::hold_awake("EnterpriseAgent daemon active")
            });

            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(async move {
                let addr = SocketAddr::new(host.trim_matches(['[', ']']).parse()?, port);
                let state = timed!(try: info, "gateway_initialize", {
                    GatewayState::initialize(resolved_data.clone(), auth_token)
                })?;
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

                let scheduler_for_wake = state.scheduler.clone();
                let _power_listener = xai_system_power::SystemPowerListener::start(move |ev| {
                    if matches!(ev, xai_system_power::PowerEvent::DidWake) {
                        tracing::info!("System wake event detected; waking routine scheduler");
                        scheduler_for_wake.notify_wake();
                    }
                });

                let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
                let lifecycle = build_lifecycle_broker(&resolved_data, shutdown_tx)?;
                let diag = DiagHandle::new(Some(uuid::Uuid::new_v4().to_string()));
                let mut _diag_servers = Vec::new();
                if let Some(d_port) = diag_port {
                    let bound = xai_grok_diag_server::serve_with(
                        DiagListener::Tcp(d_port),
                        diag.clone(),
                        DiagServeOptions {
                            log_file: None,
                            extra_routes: lifecycle.router(),
                        },
                    )
                    .await?;
                    tracing::info!(addr = %bound.addr, "Diagnostics/Lifecycle server listening");
                    _diag_servers.push(bound);
                }
                #[cfg(unix)]
                if let Some(d_socket) = diag_socket {
                    let bound = xai_grok_diag_server::serve_with(
                        DiagListener::Unix(d_socket),
                        diag.clone(),
                        DiagServeOptions {
                            log_file: None,
                            extra_routes: lifecycle.router(),
                        },
                    )
                    .await?;
                    tracing::info!(addr = %bound.addr, "Diagnostics/Lifecycle Unix socket listening");
                    _diag_servers.push(bound);
                }
                #[cfg(not(unix))]
                let _ = diag_socket;

                let router = build_router(state);
                let listener = tokio::net::TcpListener::bind(addr).await?;
                diag.set_connected();
                tracing::info!(
                    "EnterpriseAgent Daemon listening on http://{addr} (data_dir={})",
                    resolved_data.display()
                );
                axum::serve(listener, router)
                    .with_graceful_shutdown(async move {
                        tokio::select! {
                            _ = shutdown_signal() => {}
                            _ = shutdown_rx.wait_for(|v| *v) => {
                                tracing::info!("Lifecycle pre-stop requested ea-daemon shutdown");
                            }
                        }
                    })
                    .await?;
                diag.set_shutting_down();
                Ok::<(), anyhow::Error>(())
            })?;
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
        Commands::Status { port, auth_token } => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            rt.block_on(print_status(port, auth_token))?;
        }
    }

    Ok(())
}

#[derive(serde::Deserialize)]
struct DaemonHealth {
    status: String,
    version: String,
    active_sessions: Option<usize>,
    shell_sandbox: Option<String>,
}

async fn print_status(port: u16, auth_token: Option<String>) -> anyhow::Result<()> {
    let client = xai_grok_extra_ca::build_reqwest_client(|b| {
        b.no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
    })?;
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
        health.version, health.active_sessions.map_or_else(|| "unavailable".to_owned(), |n| n.to_string())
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
    xai_dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".enterprise-agent")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pidfile_excludes_duplicate_instance() {
        let dir = tempfile::tempdir().unwrap();
        let pid_path = dir.path().join("ea-daemon.pid");
        let first = PidFile::acquire(&pid_path).unwrap();
        assert!(first.is_some());
        let second = PidFile::acquire(&pid_path).unwrap();
        assert!(second.is_none());
        drop(first);
        let reacquired = PidFile::acquire(&pid_path).unwrap();
        assert!(reacquired.is_some());
    }

    #[tokio::test]
    async fn diag_and_lifecycle_server_reports_ready_statusz_and_pre_stop() {
        let dir = tempfile::tempdir().unwrap();
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
        let broker = build_lifecycle_broker(dir.path(), shutdown_tx).unwrap();
        let diag = DiagHandle::new(Some("test-launch".to_string()));
        let bound = xai_grok_diag_server::serve_with(
            DiagListener::Tcp(0),
            diag.clone(),
            DiagServeOptions {
                log_file: None,
                extra_routes: broker.router(),
            },
        )
        .await
        .unwrap();
        let port = bound.port.unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let pre = client
            .get(format!("http://127.0.0.1:{port}/ready"))
            .send()
            .await
            .unwrap();
        assert_eq!(pre.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);

        diag.set_connected();
        let ready = client
            .get(format!("http://127.0.0.1:{port}/ready"))
            .send()
            .await
            .unwrap();
        assert_eq!(ready.status(), reqwest::StatusCode::OK);

        let statusz: serde_json::Value = client
            .get(format!("http://127.0.0.1:{port}/statusz"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(statusz["launch_id"], "test-launch");
        assert!(statusz["version"].as_str().is_some());

        let pre_stop_resp = client
            .post(format!("http://127.0.0.1:{port}/lifecycle/pre-stop"))
            .json(&serde_json::json!({
                "v": 1,
                "reason": "upgrade",
                "disk": "kept",
                "deadline_ms": 2000
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(pre_stop_resp.status(), reqwest::StatusCode::OK);
        tokio::time::timeout(Duration::from_secs(2), shutdown_rx.wait_for(|v| *v))
            .await
            .expect("pre-stop should trigger daemon shutdown watch")
            .unwrap();
    }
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

//! Host-side smart Git HTTP relay. The child receives an expiring loopback URL only.
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use reqwest::Url;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub type GitPushApproval = Arc<dyn Fn() -> oneshot::Receiver<bool> + Send + Sync>;

pub struct GitRelayConfig {
    pub base_url: String,
    pub username: String,
    pub token: String,
    pub approve_push: Option<GitPushApproval>,
}

pub(crate) struct GitRelay {
    pub port: u16,
    pub remote: String,
    pub local: String,
    task: tokio::task::JoinHandle<()>,
}

struct GitRemote {
    client: reqwest::Client,
    origin: Url,
    prefix: String,
    config: GitRelayConfig,
}

impl GitRelay {
    pub(crate) async fn open(config: GitRelayConfig) -> anyhow::Result<Self> {
        let mut origin = Url::parse(&config.base_url)?;
        anyhow::ensure!(
            matches!(origin.scheme(), "http" | "https")
                && origin.host_str().is_some()
                && origin.username().is_empty()
                && origin.password().is_none()
                && origin.query().is_none()
                && origin.fragment().is_none(),
            "Invalid Git origin"
        );
        origin.set_path(&format!("{}/", origin.path().trim_end_matches('/')));
        let remote = origin.to_string();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let prefix = format!("/{}/", uuid::Uuid::new_v4().simple());
        let local = format!("http://127.0.0.1:{port}{prefix}");
        let client = xai_grok_extra_ca::build_reqwest_client(|b| {
            b.no_proxy()
                // Git negotiates HTTP content coding and decodes the response itself.
                .no_gzip()
                .no_brotli()
                .no_deflate()
                .no_zstd()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(120))
        })?;
        let router = Router::new()
            .fallback(forward)
            .with_state(Arc::new(GitRemote {
                client,
                origin,
                prefix,
                config,
            }));
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            port,
            remote,
            local,
            task,
        })
    }
}

impl Drop for GitRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn forward(State(remote): State<Arc<GitRemote>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let Some(path) = parts.uri.path().strip_prefix(&remote.prefix) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (repo, operation, is_write) = match parts.method {
        Method::GET => match (path.strip_suffix("/info/refs"), parts.uri.query()) {
            (Some(repo), Some("service=git-upload-pack")) => (repo, "info/refs", false),
            (Some(repo), Some("service=git-receive-pack")) => (repo, "info/refs", true),
            _ => return StatusCode::NOT_FOUND.into_response(),
        },
        Method::POST if parts.uri.query().is_none() => match path.rsplit_once('/') {
            Some((repo, operation @ ("git-upload-pack" | "git-receive-pack"))) => {
                (repo, operation, operation == "git-receive-pack")
            }
            _ => return StatusCode::NOT_FOUND.into_response(),
        },
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let mut segments = repo.split('/');
    let repository = [segments.next(), segments.next()];
    if segments.next().is_some()
        || repository.iter().any(|part| {
            part.is_none_or(|s| {
                s.is_empty()
                    || matches!(s, "." | "..")
                    || !s
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            })
        })
    {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let mut target = remote.origin.clone();
    let origin_path = target.path().to_owned();
    target.set_path(&format!("{origin_path}{repo}.git/{operation}"));
    target.set_query(parts.uri.query());

    if is_write
        && parts.method == Method::POST
        && let Some(approve) = &remote.config.approve_push
        && !approve().await.unwrap_or(false)
    {
        return StatusCode::FORBIDDEN.into_response();
    }

    let mut upstream = remote
        .client
        .request(parts.method.clone(), target)
        .basic_auth(&remote.config.username, Some(&remote.config.token));
    for key in [
        "Content-Type",
        "Content-Length",
        "Content-Encoding",
        "Accept",
        "Accept-Encoding",
        "Git-Protocol",
    ] {
        if let Some(value) = parts.headers.get(key) {
            upstream = upstream.header(key, value);
        }
    }
    if parts.method == Method::POST {
        upstream = upstream.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let Ok(response) = upstream.send().await else {
        return StatusCode::BAD_GATEWAY.into_response();
    };
    if !response.status().is_success() {
        return response.status().into_response();
    }
    let mut downstream = Response::builder().status(response.status());
    for key in [
        "Content-Type",
        "Content-Length",
        "Content-Encoding",
        "Cache-Control",
    ] {
        if let Some(value) = response.headers().get(key) {
            downstream = downstream.header(key, value);
        }
    }
    downstream
        .body(Body::from_stream(response.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{HeaderMap, Uri};
    use tokio::sync::Mutex;

    #[tokio::test]
    async fn git_relay_uses_bot_identity_and_gates_pushes_at_the_host_boundary() {
        // A gzip-encoded Git flush packet.
        const GZIP_PACKET: &[u8] = &[
            31, 139, 8, 0, 0, 0, 0, 0, 2, 19, 51, 48, 48, 48, 0, 0, 114, 196, 155, 12, 4, 0, 0, 0,
        ];
        type Hits = Arc<Mutex<Vec<(Method, Uri, HeaderMap, Bytes)>>>;
        async fn mock(
            State(hits): State<Hits>,
            method: Method,
            uri: Uri,
            headers: HeaderMap,
            body: Bytes,
        ) -> Response {
            let is_fetch = uri.path().ends_with("/git-upload-pack");
            hits.lock().await.push((method, uri, headers, body));
            if is_fetch {
                (
                    [("Content-Encoding", "gzip")],
                    Bytes::from_static(GZIP_PACKET),
                )
                    .into_response()
            } else {
                "git response".into_response()
            }
        }
        let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = format!("http://{}/gitea", mock_listener.local_addr().unwrap());
        let hits = Hits::default();
        let app = Router::new().fallback(mock).with_state(hits.clone());
        let server = tokio::spawn(async move { axum::serve(mock_listener, app).await });
        let approve = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let approve_toggle = approve.clone();
        let relay = GitRelay::open(GitRelayConfig {
            base_url: upstream,
            username: "team-bot".into(),
            token: "test-credential".into(),
            approve_push: Some(Arc::new(move || {
                let (tx, rx) = oneshot::channel();
                tx.send(approve_toggle.load(std::sync::atomic::Ordering::SeqCst))
                    .unwrap();
                rx
            })),
        })
        .await
        .unwrap();
        let client = reqwest::Client::builder().no_gzip().build().unwrap();
        let url = |suffix: &str| format!("{}team/demo.git/{suffix}", relay.local);
        assert_eq!(
            client
                .get(url("info/refs?service=git-upload-pack"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let fetched = client
            .post(url("git-upload-pack"))
            .header("Content-Encoding", "gzip")
            .header("Accept-Encoding", "gzip")
            .body(GZIP_PACKET)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(fetched.headers()["content-encoding"], "gzip");
        assert_eq!(fetched.bytes().await.unwrap(), GZIP_PACKET);
        assert_eq!(
            client.get(url("config")).send().await.unwrap().status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            client
                .post(url("git-receive-pack"))
                .body("pack")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        approve.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            client
                .post(url("git-receive-pack"))
                .body("pack")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let hits = hits.lock().await;
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].1.path(), "/gitea/team/demo.git/info/refs");
        assert_eq!(hits[1].1.path(), "/gitea/team/demo.git/git-upload-pack");
        assert_eq!(hits[1].2["content-encoding"], "gzip");
        assert_eq!(hits[1].2["accept-encoding"], "gzip");
        assert_eq!(hits[1].3, GZIP_PACKET);
        assert_eq!(hits[2].3, b"pack".as_slice());
        assert!(
            hits.iter()
                .all(|(_, _, headers, _)| headers["authorization"]
                    == "Basic dGVhbS1ib3Q6dGVzdC1jcmVkZW50aWFs")
        );
        server.abort();
    }
}

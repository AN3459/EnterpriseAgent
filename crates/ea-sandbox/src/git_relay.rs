//! Host-side smart Git HTTP relay. The child receives an expiring loopback URL only.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use reqwest::Url;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitPushRequest {
    pub repo: String,
    pub target_ref: Option<String>,
    pub old_sha: Option<String>,
    pub new_sha: Option<String>,
}

pub type GitPushApproval = Arc<dyn Fn(GitPushRequest) -> oneshot::Receiver<bool> + Send + Sync>;

pub struct GitRelayConfig {
    pub base_url: String,
    pub username: String,
    pub token: String,
    pub approve_push: Option<GitPushApproval>,
    pub allowed_repos: Vec<String>,
    pub protected_refs: Vec<String>,
    pub expires_at_ms: Option<i64>,
    pub max_pushes: Option<usize>,
}

impl GitRelayConfig {
    pub fn effective_protected_refs(&self) -> Vec<&str> {
        if self.protected_refs.is_empty() {
            vec![
                "refs/heads/main",
                "refs/heads/master",
                "refs/heads/release/*",
                "refs/heads/hotfix/*",
                "refs/tags/*",
            ]
        } else {
            self.protected_refs.iter().map(String::as_str).collect()
        }
    }

    pub fn is_ref_protected(&self, target_ref: &str) -> bool {
        self.effective_protected_refs().into_iter().any(|pattern| {
            if let Some(prefix) = pattern.strip_suffix('*') {
                target_ref.starts_with(prefix)
            } else {
                pattern == target_ref
            }
        })
    }
}

pub struct GitRelay {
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
    pushes_used: AtomicUsize,
}

impl GitRelay {
    pub async fn open(config: GitRelayConfig) -> anyhow::Result<Self> {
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
                pushes_used: AtomicUsize::new(0),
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
    if let Some(exp) = remote.config.expires_at_ms
        && ea_protocol::now_ms() > exp
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !remote.config.allowed_repos.is_empty()
        && !remote
            .config
            .allowed_repos
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(repo))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut target = remote.origin.clone();
    let origin_path = target.path().to_owned();
    target.set_path(&format!("{origin_path}{repo}.git/{operation}"));
    target.set_query(parts.uri.query());

    let (buffered_body, stream_body) = if is_write && parts.method == Method::POST {
        let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024 * 1024).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        let (target_ref, old_sha, new_sha) = parse_receive_pack_pktline(&bytes);
        let is_ref_delete = new_sha
            .as_deref()
            .is_some_and(|sha| !sha.is_empty() && sha.bytes().all(|b| b == b'0'));
        let is_protected = target_ref
            .as_deref()
            .is_some_and(|r| remote.config.is_ref_protected(r));
        if is_ref_delete || is_protected {
            return StatusCode::FORBIDDEN.into_response();
        }
        let req_meta = GitPushRequest {
            repo: repo.to_string(),
            target_ref,
            old_sha,
            new_sha,
        };
        if let Some(approve) = &remote.config.approve_push {
            if !approve(req_meta).await.unwrap_or(false) {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
        if let Some(limit) = remote.config.max_pushes {
            let prev = remote.pushes_used.fetch_add(1, Ordering::SeqCst);
            if prev >= limit {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
        (Some(bytes), None)
    } else {
        (None, Some(body))
    };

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
    if let Some(bytes) = buffered_body {
        upstream = upstream.body(bytes);
    } else if parts.method == Method::POST
        && let Some(body) = stream_body
    {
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

fn parse_receive_pack_pktline(bytes: &[u8]) -> (Option<String>, Option<String>, Option<String>) {
    if bytes.len() < 4 {
        return (None, None, None);
    }
    let Ok(len_hex) = std::str::from_utf8(&bytes[..4]) else {
        return (None, None, None);
    };
    let Ok(pkt_len) = usize::from_str_radix(len_hex, 16) else {
        return (None, None, None);
    };
    if pkt_len <= 4 || pkt_len > bytes.len() {
        return (None, None, None);
    }
    let payload = &bytes[4..pkt_len];
    let cmd_part = payload.split(|b| *b == 0 || *b == b'\n').next().unwrap_or(payload);
    let Ok(line) = std::str::from_utf8(cmd_part) else {
        return (None, None, None);
    };
    let mut parts = line.split_whitespace();
    let (Some(old_sha), Some(new_sha), Some(target_ref)) =
        (parts.next(), parts.next(), parts.next())
    else {
        return (None, None, None);
    };
    (
        Some(target_ref.to_string()),
        Some(old_sha.to_string()),
        Some(new_sha.to_string()),
    )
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
            approve_push: Some(Arc::new(move |_req| {
                let (tx, rx) = oneshot::channel();
                tx.send(approve_toggle.load(std::sync::atomic::Ordering::SeqCst))
                    .unwrap();
                rx
            })),
            allowed_repos: vec!["team/demo".into()],
            protected_refs: Vec::new(),
            expires_at_ms: None,
            max_pushes: None,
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

    #[tokio::test]
    async fn git_relay_parses_pktline_blocks_protected_refs_expiry_and_single_use() {
        async fn mock_ok() -> Response {
            "ok".into_response()
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = format!("http://{}/gitea", listener.local_addr().unwrap());
        let app = Router::new().fallback(mock_ok);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });

        let cmd = format!(
            "{} {} refs/heads/main\0report-status\n",
            "0".repeat(40),
            "a".repeat(40)
        );
        let pkt = format!("{:04x}{cmd}0000PACK", cmd.len() + 4);
        let feat_cmd = format!(
            "{} {} refs/heads/ea/task-1\0report-status\n",
            "0".repeat(40),
            "b".repeat(40)
        );
        let feat_pkt = format!("{:04x}{feat_cmd}0000PACK", feat_cmd.len() + 4);

        let relay = GitRelay::open(GitRelayConfig {
            base_url: upstream.clone(),
            username: "bot".into(),
            token: "tok".into(),
            approve_push: None,
            allowed_repos: vec!["team/demo".into()],
            protected_refs: Vec::new(),
            expires_at_ms: Some(ea_protocol::now_ms() + 60_000),
            max_pushes: Some(1),
        })
        .await
        .unwrap();

        let client = reqwest::Client::new();
        // Protected ref `refs/heads/main` denied when no approval callback exists
        assert_eq!(
            client
                .post(format!("{}team/demo.git/git-receive-pack", relay.local))
                .body(pkt.clone())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        // Unlisted repo denied
        assert_eq!(
            client
                .post(format!("{}team/other.git/git-receive-pack", relay.local))
                .body(feat_pkt.clone())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        // Non-protected feature ref allowed once, then second push blocked by max_pushes=1
        assert_eq!(
            client
                .post(format!("{}team/demo.git/git-receive-pack", relay.local))
                .body(feat_pkt.clone())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            client
                .post(format!("{}team/demo.git/git-receive-pack", relay.local))
                .body(feat_pkt)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );

        let expired_relay = GitRelay::open(GitRelayConfig {
            base_url: upstream,
            username: "bot".into(),
            token: "tok".into(),
            approve_push: None,
            allowed_repos: vec![],
            protected_refs: vec![],
            expires_at_ms: Some(1),
            max_pushes: None,
        })
        .await
        .unwrap();
        assert_eq!(
            client
                .get(format!(
                    "{}team/demo.git/info/refs?service=git-upload-pack",
                    expired_relay.local
                ))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        server.abort();
    }

    #[tokio::test]
    async fn git_relay_unconditionally_blocks_protected_refs_and_deletions_even_with_approval_hook() {
        async fn mock_ok() -> Response {
            "ok".into_response()
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream = format!("http://{}/gitea", listener.local_addr().unwrap());
        let app = Router::new().fallback(mock_ok);
        let server = tokio::spawn(async move { axum::serve(listener, app).await });

        let relay = GitRelay::open(GitRelayConfig {
            base_url: upstream,
            username: "dev-bot".into(),
            token: "tok".into(),
            approve_push: Some(Arc::new(|_req| {
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(true);
                rx
            })),
            allowed_repos: vec!["team/demo".into()],
            protected_refs: Vec::new(),
            expires_at_ms: None,
            max_pushes: None,
        })
        .await
        .unwrap();

        let make_pkt = |old_sha: &str, new_sha: &str, target_ref: &str| -> String {
            let cmd = format!("{old_sha} {new_sha} {target_ref}\0report-status\n");
            format!("{:04x}{cmd}0000PACK", cmd.len() + 4)
        };
        let zero = "0".repeat(40);
        let commit_a = "a".repeat(40);
        let commit_b = "b".repeat(40);
        let client = reqwest::Client::new();
        let endpoint = format!("{}team/demo.git/git-receive-pack", relay.local);

        for forbidden_ref in [
            "refs/heads/main",
            "refs/heads/master",
            "refs/heads/release/v2.4",
            "refs/heads/hotfix/cve-2026-01",
            "refs/tags/v2.4.0",
        ] {
            let pkt = make_pkt(&zero, &commit_a, forbidden_ref);
            assert_eq!(
                client.post(&endpoint).body(pkt).send().await.unwrap().status(),
                StatusCode::FORBIDDEN,
                "protected ref {forbidden_ref} must be rejected unconditionally"
            );
        }

        // Branch deletion (`new_sha == 0000...`) must also be rejected even on bot/* branch
        let del_pkt = make_pkt(&commit_a, &zero, "refs/heads/bot/dev-engineer/feat-1");
        assert_eq!(
            client.post(&endpoint).body(del_pkt).send().await.unwrap().status(),
            StatusCode::FORBIDDEN,
            "remote ref deletion must be rejected unconditionally"
        );

        // Normal push to `bot/<handle>/<task>` succeeds when approved
        let ok_pkt = make_pkt(&commit_a, &commit_b, "refs/heads/bot/dev-engineer/feat-1");
        assert_eq!(
            client.post(&endpoint).body(ok_pkt).send().await.unwrap().status(),
            StatusCode::OK
        );

        server.abort();
    }
}

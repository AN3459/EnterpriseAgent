use anyhow::{Context, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Method, RequestBuilder, StatusCode, Url};
use serde_json::{Value, json};

use super::{
    base_url, checked, client, extend_url, json_response, limit, optional, positive_index,
    required, tool,
};

pub(crate) fn instance_url(value: &str) -> anyhow::Result<Url> {
    let mut url = base_url(value.trim())?;
    // Users often paste the API endpoint they used to verify reachability.
    let path = url.path().trim_end_matches('/');
    if let Some(prefix) = ["/api/v1/version", "/api/v1/user", "/api/v1"]
        .into_iter()
        .find_map(|suffix| path.strip_suffix(suffix))
        .map(str::to_owned)
    {
        url.set_path(&prefix);
    }
    Ok(url)
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AccountVerificationError {
    #[error("Gitea account endpoint returned HTTP {0}")]
    Http(StatusCode),
    #[error("Gitea account endpoint could not be reached")]
    Unreachable,
    #[error("Gitea account verification timed out")]
    Timeout,
    #[error("Gitea account endpoint returned no account identity")]
    InvalidProfile,
}

impl AccountVerificationError {
    pub(crate) fn code(&self) -> String {
        match self {
            Self::Http(status) => format!("gitea_account_http_{}", status.as_u16()),
            Self::Unreachable => "gitea_account_unreachable".into(),
            Self::Timeout => "gitea_account_timeout".into(),
            Self::InvalidProfile => "gitea_account_invalid_profile".into(),
        }
    }

    fn request_error(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else {
            Self::Unreachable
        }
    }
}

pub struct GiteaConnectorClient {
    http: Client,
    api: Url,
    token: String,
    default_owner: String,
}

/// A saturated connector cannot borrow permits from the gate writer. Legacy
/// connectors without a department all share one bounded read lane per host.
pub fn outbound_lane(
    url: &Url,
    verdict_department: Option<&str>,
) -> std::sync::Arc<tokio::sync::Semaphore> {
    type Lanes = dashmap::DashMap<(String, Option<String>), std::sync::Arc<tokio::sync::Semaphore>>;
    static LANES: std::sync::LazyLock<Lanes> = std::sync::LazyLock::new(Lanes::new);
    LANES
        .entry((
            url.origin().ascii_serialization(),
            verdict_department.map(str::to_owned),
        ))
        .or_insert_with(|| {
            std::sync::Arc::new(tokio::sync::Semaphore::new(
                if verdict_department.is_some() { 2 } else { 3 },
            ))
        })
        .clone()
}

impl GiteaConnectorClient {
    pub fn new(base: &str, token: &str, default_owner: &str) -> anyhow::Result<Self> {
        ensure!(!token.trim().is_empty(), "Gitea access token is required");
        Ok(Self {
            http: client()?,
            api: extend_url(instance_url(base)?, &["api", "v1"])?,
            token: token.to_owned(),
            default_owner: default_owner.to_owned(),
        })
    }

    pub fn authorization(token: &str) -> String {
        format!("token {token}")
    }

    fn request(&self, method: Method, path: &[&str]) -> anyhow::Result<RequestBuilder> {
        Ok(self
            .http
            .request(method, extend_url(self.api.clone(), path)?)
            .header("Authorization", Self::authorization(&self.token))
            .header("Accept", "application/json"))
    }

    pub async fn profile(&self) -> anyhow::Result<Value> {
        let _slot = outbound_lane(&self.api, None).acquire_owned().await?;
        let response = self
            .request(Method::GET, &["user"])?
            .send()
            .await
            .map_err(AccountVerificationError::request_error)?;
        let status = response.status();
        if !status.is_success() {
            return Err(AccountVerificationError::Http(status).into());
        }
        let user: Value = response.json().await.map_err(|error| {
            if error.is_decode() {
                AccountVerificationError::InvalidProfile
            } else {
                AccountVerificationError::request_error(error)
            }
        })?;
        ensure!(
            !optional(&user, "login").trim().is_empty(),
            AccountVerificationError::InvalidProfile
        );
        Ok(json!({"login": user["login"], "full_name": user["full_name"], "email": user["email"]}))
    }

    pub async fn call(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        if name == "whoami" {
            return self.profile().await;
        }
        let _slot = outbound_lane(&self.api, None).acquire_owned().await?;
        match name {
            "list_repos" => {
                let owner = optional(&args, "owner");
                let query = optional(&args, "query");
                let limit = limit(&args, "limit", 20, 50);
                let mut uid = None;
                if !owner.is_empty() {
                    let account =
                        json_response(self.request(Method::GET, &["users", owner])?.send().await?)
                            .await?;
                    uid = Some(
                        account["id"]
                            .as_i64()
                            .context("Gitea owner has no ID")?
                            .to_string(),
                    );
                }
                let mut request = if owner.is_empty() && query.is_empty() {
                    self.request(Method::GET, &["user", "repos"])?
                } else {
                    self.request(Method::GET, &["repos", "search"])?
                        .query(&[("q", query), ("private", "true")])
                }
                .query(&[("limit", limit)]);
                if let Some(uid) = uid {
                    request = request.query(&[("uid", uid), ("exclusive", "true".to_owned())]);
                }
                return json_response(request.send().await?).await;
            }
            _ => {}
        }

        let owner = args["owner"].as_str().unwrap_or(&self.default_owner);
        ensure!(
            !owner.is_empty(),
            "Specify a repository owner or configure a default owner"
        );
        let repo = required(&args, "repo")?;
        let root = ["repos", owner, repo];
        let at = |method, tail: &[&str]| self.request(method, &[root.as_slice(), tail].concat());
        let state = args["state"].as_str().unwrap_or("open");
        ensure!(
            matches!(state, "open" | "closed" | "all"),
            "Invalid issue or pull request state"
        );

        let request = match name {
            "get_file" | "create_or_update_file" => {
                let path = required(&args, "filepath")?;
                let parts = ["contents"]
                    .into_iter()
                    .chain(path.trim_matches('/').split('/').filter(|p| !p.is_empty()))
                    .collect::<Vec<_>>();
                if name == "get_file" {
                    let mut req = at(Method::GET, &parts)?;
                    if let Some(reference) = args["ref"].as_str() {
                        req = req.query(&[("ref", reference)]);
                    }
                    let mut file = json_response(req.send().await?).await?;
                    if file["encoding"] == "base64"
                        && let Some(content) = file["content"].as_str()
                        && let Ok(bytes) = STANDARD.decode(content.replace(['\r', '\n'], ""))
                        && let Ok(text) = String::from_utf8(bytes)
                    {
                        file["content"] = json!(text);
                        file["encoding"] = json!("utf-8");
                    }
                    return Ok(file);
                }
                ensure!(parts.len() > 1, "A file path is required");
                let mut probe = at(Method::GET, &parts)?;
                if let Some(branch) = args["branch"].as_str() {
                    probe = probe.query(&[("ref", branch)]);
                }
                let old = probe.send().await?;
                let mut body = json!({
                    "content": STANDARD.encode(required(&args, "content")?),
                    "message": required(&args, "message")?
                });
                for key in ["branch", "new_branch"] {
                    if let Some(value) = args[key].as_str() {
                        body[key] = json!(value);
                    }
                }
                let method = if old.status() == StatusCode::NOT_FOUND {
                    Method::POST
                } else {
                    let existing = json_response(old).await?;
                    body["sha"] = json!(existing["sha"].as_str().context("Gitea file has no SHA")?);
                    Method::PUT
                };
                at(method, &parts)?.json(&body)
            }
            "list_branches" => at(Method::GET, &["branches"])?,
            "list_issues" => at(Method::GET, &["issues"])?.query(&[
                ("state", state),
                ("type", "issues"),
                ("q", optional(&args, "query")),
            ]),
            "get_issue" => {
                let index = positive_index(&args)?;
                let issue =
                    json_response(at(Method::GET, &["issues", &index])?.send().await?).await?;
                let mut comments = Vec::new();
                for page in 1.. {
                    let batch = json_response(
                        at(Method::GET, &["issues", &index, "comments"])?
                            .query(&[("page", page), ("limit", 50)])
                            .send()
                            .await?,
                    )
                    .await?;
                    let items = batch
                        .as_array()
                        .context("Invalid Gitea comments response")?;
                    comments.extend(items.iter().cloned());
                    if items.len() < 50 {
                        break;
                    }
                }
                return Ok(json!({"issue": issue, "comments": comments}));
            }
            "list_pull_requests" => at(Method::GET, &["pulls"])?.query(&[("state", state)]),
            "get_pull_request" => {
                let index = positive_index(&args)?;
                let (pull, files, diff) = tokio::try_join!(
                    at(Method::GET, &["pulls", &index])?.send(),
                    at(Method::GET, &["pulls", &index, "files"])?.send(),
                    at(Method::GET, &["pulls", &format!("{index}.diff")])?.send()
                )?;
                return Ok(json!({"pull_request": json_response(pull).await?,
                    "files": json_response(files).await?, "diff": checked(diff).await?.text().await?}));
            }
            "create_issue" => at(Method::POST, &["issues"])?.json(&json!({
                "title": required(&args, "title")?, "body": required(&args, "body")?,
                "assignees": args["assignees"].as_array().cloned().unwrap_or_default()
            })),
            "comment_issue" => at(
                Method::POST,
                &["issues", &positive_index(&args)?, "comments"],
            )?
            .json(&json!({"body": required(&args, "body")?})),
            "create_pull_request" => at(Method::POST, &["pulls"])?.json(&json!({
                "head": required(&args, "head")?, "base": required(&args, "base")?,
                "title": required(&args, "title")?, "body": optional(&args, "body")
            })),
            "review_pull_request" => {
                let event = match required(&args, "event")? {
                    "APPROVE" => "APPROVED",
                    event @ ("REQUEST_CHANGES" | "COMMENT") => event,
                    _ => bail!("Invalid Gitea review event"),
                };
                at(Method::POST, &["pulls", &positive_index(&args)?, "reviews"])?
                    .json(&json!({"event": event, "body": required(&args, "body")?}))
            }
            _ => bail!("Unknown Gitea tool"),
        };
        json_response(request.send().await?).await
    }
}

pub(crate) fn tools() -> Vec<Value> {
    let repo_tool = |name, description, fields: &[(&str, &str)], required: &[&str]| {
        tool(
            name,
            description,
            &[&[("owner", "string"), ("repo", "string")], fields].concat(),
            &[&["repo"], required].concat(),
        )
    };
    vec![
        tool(
            "whoami",
            "Get the connected Gitea employee account.",
            &[],
            &[],
        ),
        tool(
            "list_repos",
            "List or search repositories accessible to this Gitea account.",
            &[
                ("query", "string"),
                ("owner", "string"),
                ("limit", "integer"),
            ],
            &[],
        ),
        repo_tool(
            "get_file",
            "Read file contents or list a directory at a Git ref.",
            &[("filepath", "string"), ("ref", "string")],
            &["filepath"],
        ),
        repo_tool(
            "list_branches",
            "List repository branches and commit SHAs.",
            &[],
            &[],
        ),
        repo_tool(
            "list_issues",
            "List or search repository issues.",
            &[("state", "open|closed|all"), ("query", "string")],
            &[],
        ),
        repo_tool(
            "get_issue",
            "Read the issue and its discussion.",
            &[("index", "integer")],
            &["index"],
        ),
        repo_tool(
            "list_pull_requests",
            "List repository pull requests.",
            &[("state", "open|closed|all")],
            &[],
        ),
        repo_tool(
            "get_pull_request",
            "Read a pull request, changed files and unified diff.",
            &[("index", "integer")],
            &["index"],
        ),
        repo_tool(
            "create_or_update_file",
            "Commit one file to a repository branch.",
            &[
                ("filepath", "string"),
                ("branch", "string"),
                ("new_branch", "string"),
                ("content", "string"),
                ("message", "string"),
            ],
            &["filepath", "content", "message"],
        ),
        repo_tool(
            "create_issue",
            "Open a repository issue.",
            &[
                ("title", "string"),
                ("body", "string"),
                ("assignees", "strings"),
            ],
            &["title", "body"],
        ),
        repo_tool(
            "comment_issue",
            "Comment on a repository issue or pull request.",
            &[("index", "integer"), ("body", "string")],
            &["index", "body"],
        ),
        repo_tool(
            "create_pull_request",
            "Open a pull request from head into base.",
            &[
                ("head", "string"),
                ("base", "string"),
                ("title", "string"),
                ("body", "string"),
            ],
            &["head", "base", "title"],
        ),
        repo_tool(
            "review_pull_request",
            "Submit a pull request review.",
            &[
                ("index", "integer"),
                ("event", "APPROVE|REQUEST_CHANGES|COMMENT"),
                ("body", "string"),
            ],
            &["index", "event", "body"],
        ),
    ]
}

use std::sync::Arc;

use anyhow::{Context, bail, ensure};
use ea_protocol::{McpTransportSpec, OutlookAuthConfig, now_ms};
use reqwest::{Client, Method, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::{base_url, client, extend_url, json_response, limit, optional, required, tool};
use crate::store::McpStore;

const SCOPES: &str =
    "offline_access User.Read Mail.ReadWrite Mail.Send Calendars.ReadWrite Contacts.Read";
const EXPIRY_MARGIN_MS: i64 = 60_000;

#[derive(Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    #[serde(default = "poll_interval")]
    pub interval: u64,
}

fn poll_interval() -> u64 {
    5
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: i64,
}

impl TokenResponse {
    fn expires_at_ms(&self) -> i64 {
        now_ms().saturating_add(self.expires_in.saturating_mul(1000))
    }
}

pub enum DevicePoll {
    Pending,
    SlowDown,
    Expired,
    Denied,
    Authorized(OutlookAuthConfig),
}

fn auth_url(authority: &str, tenant: &str, endpoint: &str) -> anyhow::Result<Url> {
    ensure!(
        !tenant.is_empty()
            && tenant
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'.'),
        "Invalid Microsoft tenant"
    );
    extend_url(base_url(authority)?, &[tenant, "oauth2", "v2.0", endpoint])
}

pub async fn start_device_code_flow(
    authority: &str,
    tenant: &str,
    client_id: &str,
) -> anyhow::Result<DeviceCodeResponse> {
    ensure!(
        !client_id.trim().is_empty(),
        "Microsoft client ID is required"
    );
    let res = client()?
        .post(auth_url(authority, tenant, "devicecode")?)
        .form(&[("client_id", client_id), ("scope", SCOPES)])
        .send()
        .await?;
    Ok(super::checked(res).await?.json().await?)
}

pub async fn poll_device_code_token(
    authority: &str,
    tenant: &str,
    client_id: &str,
    device_code: &str,
) -> anyhow::Result<DevicePoll> {
    let res = client()?
        .post(auth_url(authority, tenant, "token")?)
        .form(&[
            ("client_id", client_id),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", device_code),
        ])
        .send()
        .await?;
    if !res.status().is_success() {
        return Ok(match res.json::<Value>().await?["error"].as_str() {
            Some("authorization_pending") => DevicePoll::Pending,
            Some("slow_down") => DevicePoll::SlowDown,
            Some("expired_token" | "code_expired") => DevicePoll::Expired,
            Some("authorization_declined" | "access_denied") => DevicePoll::Denied,
            _ => bail!("Microsoft authorization failed"),
        });
    }
    let token: TokenResponse = res.json().await?;
    Ok(DevicePoll::Authorized(OutlookAuthConfig::DelegatedOAuth {
        tenant_id: tenant.to_owned(),
        client_id: client_id.to_owned(),
        expires_at_ms: Some(token.expires_at_ms()),
        access_token: Some(token.access_token),
        refresh_token: token.refresh_token,
    }))
}

pub struct OutlookConnectorClient {
    http: Client,
    graph: Url,
    spec: Mutex<McpTransportSpec>,
    app_token: Mutex<Option<TokenResponseCache>>,
    server_id: String,
    store: Arc<McpStore>,
}

struct TokenResponseCache {
    token: String,
    expires_at_ms: i64,
}

impl OutlookConnectorClient {
    pub(crate) fn new(
        server_id: String,
        spec: McpTransportSpec,
        store: Arc<McpStore>,
    ) -> anyhow::Result<Self> {
        let McpTransportSpec::BuiltinOutlook {
            graph_base_url,
            authority_base_url,
            ..
        } = &spec
        else {
            bail!("Expected Outlook configuration")
        };
        base_url(authority_base_url)?;
        Ok(Self {
            http: client()?,
            graph: base_url(graph_base_url)?,
            spec: Mutex::new(spec),
            app_token: Mutex::new(None),
            server_id,
            store,
        })
    }

    pub async fn profile(&self) -> anyhow::Result<(String, String)> {
        let response = json_response(
            self.request(Method::GET, &[])
                .await?
                .query(&[("$select", "mail,userPrincipalName,displayName")])
                .send()
                .await?,
        )
        .await?;
        let app_mailbox = match &*self.spec.lock().await {
            McpTransportSpec::BuiltinOutlook {
                pub_auth: OutlookAuthConfig::ClientCredentials { mailbox_email, .. },
                ..
            } => Some(mailbox_email.clone()),
            _ => None,
        };
        let email = ["mail", "userPrincipalName"]
            .iter()
            .find_map(|key| response[*key].as_str().filter(|s| !s.trim().is_empty()))
            .map(str::to_owned)
            .or(app_mailbox)
            .context("Outlook account has no email address")?;
        Ok((email, optional(&response, "displayName").to_owned()))
    }

    pub(crate) async fn redact(&self, text: String) -> String {
        let secrets = self.spec.lock().await.secret_values();
        let app = self.app_token.lock().await;
        let mut text = crate::scrub(text, &secrets);
        if let Some(token) = app.as_ref().filter(|token| !token.token.is_empty()) {
            text = text.replace(&token.token, ea_protocol::MCP_SECRET_MASK);
        }
        text
    }

    async fn request(&self, method: Method, path: &[&str]) -> anyhow::Result<RequestBuilder> {
        let mut draft = self.spec.lock().await;
        let previous = draft.clone();
        let McpTransportSpec::BuiltinOutlook {
            authority_base_url,
            pub_auth,
            ..
        } = &mut *draft
        else {
            unreachable!()
        };
        let mut segments = Vec::new();
        let token = match pub_auth {
            OutlookAuthConfig::DelegatedOAuth {
                tenant_id,
                client_id,
                access_token,
                refresh_token,
                expires_at_ms,
            } => {
                segments.push("me");
                if (access_token.is_none()
                    || expires_at_ms.is_some_and(|expires| expires <= now_ms() + EXPIRY_MARGIN_MS))
                    && let Some(refresh) = refresh_token.as_deref()
                {
                    let result = self
                        .exchange(
                            authority_base_url,
                            tenant_id,
                            &[
                                ("client_id", client_id),
                                ("grant_type", "refresh_token"),
                                ("refresh_token", refresh),
                                ("scope", SCOPES),
                            ],
                        )
                        .await?;
                    *expires_at_ms = Some(result.expires_at_ms());
                    *access_token = Some(result.access_token);
                    if let Some(refresh) = result.refresh_token {
                        *refresh_token = Some(refresh);
                    }
                }
                access_token
                    .clone()
                    .context("Outlook requires Microsoft authorization")?
            }
            OutlookAuthConfig::ClientCredentials {
                tenant_id,
                client_id,
                client_secret,
                mailbox_email,
            } => {
                ensure!(
                    !mailbox_email.trim().is_empty(),
                    "Outlook mailbox is required"
                );
                segments.extend(["users", mailbox_email.as_str()]);
                let mut cached = self.app_token.lock().await;
                if let Some(token) = cached
                    .as_ref()
                    .filter(|token| token.expires_at_ms > now_ms() + EXPIRY_MARGIN_MS)
                {
                    token.token.clone()
                } else {
                    let resource = match self.graph.host_str() {
                        Some(
                            host @ ("graph.microsoft.us"
                            | "dod-graph.microsoft.us"
                            | "microsoftgraph.chinacloudapi.cn"),
                        ) => host,
                        _ => "graph.microsoft.com",
                    };
                    let scope = format!("https://{resource}/.default");
                    let result = self
                        .exchange(
                            authority_base_url,
                            tenant_id,
                            &[
                                ("client_id", client_id),
                                ("grant_type", "client_credentials"),
                                ("client_secret", client_secret),
                                ("scope", &scope),
                            ],
                        )
                        .await?;
                    let expires_at_ms = result.expires_at_ms();
                    let token = result.access_token;
                    *cached = Some(TokenResponseCache {
                        token: token.clone(),
                        expires_at_ms,
                    });
                    token
                }
            }
        };
        segments.extend_from_slice(path);
        let url = extend_url(self.graph.clone(), &segments)?;
        if *draft != previous {
            ensure!(
                self.store.update_spec(&self.server_id, &previous, &draft)?,
                "Outlook credentials changed during refresh"
            );
        }
        Ok(self.http.request(method, url).bearer_auth(token))
    }

    async fn exchange(
        &self,
        authority: &str,
        tenant: &str,
        params: &[(&str, &str)],
    ) -> anyhow::Result<TokenResponse> {
        let response = self
            .http
            .post(auth_url(authority, tenant, "token")?)
            .form(params)
            .send()
            .await?;
        Ok(super::checked(response).await?.json().await?)
    }

    pub async fn call(&self, name: &str, args: Value) -> anyhow::Result<Value> {
        let request = match name {
            "get_profile" => {
                let (email, display_name) = self.profile().await?;
                return Ok(json!({"email": email, "displayName": display_name, "connected": true}));
            }
            "list_messages" => {
                let folder = args["folder"].as_str().unwrap_or("inbox");
                let search = optional(&args, "search");
                let top = limit(&args, "top", 15, 50);
                let unread = args["unread_only"].as_bool().unwrap_or_default();
                let mut req = self.request(Method::GET, &["mailFolders", folder, "messages"]).await?.query(&[
                    ("$top", top.as_str()),
                    ("$select", "id,subject,from,receivedDateTime,isRead,bodyPreview,hasAttachments"),
                ]);
                if !search.is_empty() {
                    let term = format!("\"{}\"", search.replace(['"', '\\'], " "));
                    req = req.query(&[("$search", term)]);
                    let mut result = json_response(req.send().await?).await?;
                    if unread && let Some(messages) = result["value"].as_array_mut() {
                        messages.retain(|message| message["isRead"] == false);
                    }
                    return Ok(result);
                }
                if unread {
                    req = req.query(&[("$filter", "isRead eq false")]);
                }
                req
            }
            "read_message" => self.request(Method::GET, &["messages", required(&args, "message_id")?]).await?
                .header("Prefer", "outlook.body-content-type=\"text\"")
                .query(&[("$select", "id,subject,from,toRecipients,ccRecipients,receivedDateTime,bodyPreview,body,hasAttachments"),
                    ("$expand", "attachments($select=id,name,size,contentType,isInline)")]),
            "send_email" => self.request(Method::POST, &["sendMail"]).await?.json(&json!({
                "message": {
                    "subject": required(&args, "subject")?,
                    "body": {"contentType": if args["is_html"] == true { "HTML" } else { "Text" },
                             "content": required(&args, "body")?},
                    "toRecipients": email_list(&args, "to", true, false)?,
                    "ccRecipients": email_list(&args, "cc", false, false)?
                }
            })),
            "reply_email" => self.request(Method::POST, &["messages", required(&args, "message_id")?,
                if args["reply_all"] == true { "replyAll" } else { "reply" }]).await?
                .json(&json!({"comment": required(&args, "comment")?})),
            "list_events" => self.request(Method::GET, &["calendarView"]).await?.query(&[
                ("startDateTime", required(&args, "start_iso")?), ("endDateTime", required(&args, "end_iso")?),
                ("$top", &limit(&args, "top", 15, 50)),
            ]),
            "create_event" => {
                let mut body = json!({
                    "subject": required(&args, "subject")?,
                    "start": {"dateTime": utc_datetime(required(&args, "start_iso")?)?, "timeZone": "UTC"},
                    "end": {"dateTime": utc_datetime(required(&args, "end_iso")?)?, "timeZone": "UTC"},
                    "attendees": email_list(&args, "attendees", false, true)?,
                    "location": {"displayName": optional(&args, "location")},
                    "body": {"contentType": "Text", "content": optional(&args, "body")},
                });
                if args["is_online_meeting"] == true {
                    body["isOnlineMeeting"] = json!(true);
                    body["onlineMeetingProvider"] = json!("teamsForBusiness");
                }
                self.request(Method::POST, &["events"]).await?.json(&body)
            }
            _ => bail!("Unknown Outlook tool"),
        };
        json_response(request.send().await?).await
    }
}

fn utc_datetime(iso: &str) -> anyhow::Result<String> {
    let date = chrono::DateTime::parse_from_rfc3339(iso)
        .context("Expected an ISO timestamp with a UTC offset")?;
    Ok(date
        .with_timezone(&chrono::Utc)
        .naive_utc()
        .format("%Y-%m-%dT%H:%M:%S%.f")
        .to_string())
}

fn email_list(
    args: &Value,
    key: &str,
    required: bool,
    attendees: bool,
) -> anyhow::Result<Vec<Value>> {
    if args[key].is_null() && !required {
        return Ok(Vec::new());
    }
    let values = args[key]
        .as_array()
        .with_context(|| format!("{key} must be an array of addresses"))?;
    ensure!(
        !required || !values.is_empty(),
        "{key} must contain at least one address"
    );
    values
        .iter()
        .map(|value| {
            let email = value
                .as_str()
                .filter(|s| s.contains('@'))
                .context("Invalid email address")?;
            Ok(if attendees {
                json!({"emailAddress": {"address": email}, "type": "required"})
            } else {
                json!({"emailAddress": {"address": email}})
            })
        })
        .collect()
}

pub(crate) fn tools() -> Vec<Value> {
    vec![
        tool(
            "get_profile",
            "Get the connected Outlook mailbox identity.",
            &[],
            &[],
        ),
        tool(
            "list_messages",
            "List or search email in an Outlook folder (inbox by default).",
            &[
                ("folder", "string"),
                ("unread_only", "boolean"),
                ("search", "string"),
                ("top", "integer"),
            ],
            &[],
        ),
        tool(
            "read_message",
            "Read an Outlook message with text body and attachment metadata.",
            &[("message_id", "string")],
            &["message_id"],
        ),
        tool(
            "send_email",
            "Send email from the connected Outlook mailbox.",
            &[
                ("to", "strings"),
                ("cc", "strings"),
                ("subject", "string"),
                ("body", "string"),
                ("is_html", "boolean"),
            ],
            &["to", "subject", "body"],
        ),
        tool(
            "reply_email",
            "Reply from the connected Outlook mailbox.",
            &[
                ("message_id", "string"),
                ("comment", "string"),
                ("reply_all", "boolean"),
            ],
            &["message_id", "comment"],
        ),
        tool(
            "list_events",
            "List calendar events in an ISO 8601 date range.",
            &[
                ("start_iso", "string"),
                ("end_iso", "string"),
                ("top", "integer"),
            ],
            &["start_iso", "end_iso"],
        ),
        tool(
            "create_event",
            "Create an Outlook calendar event with optional invitees.",
            &[
                ("subject", "string"),
                ("start_iso", "string"),
                ("end_iso", "string"),
                ("attendees", "strings"),
                ("location", "string"),
                ("body", "string"),
                ("is_online_meeting", "boolean"),
            ],
            &["subject", "start_iso", "end_iso"],
        ),
    ]
}

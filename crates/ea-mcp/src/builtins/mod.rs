pub mod gitea;
pub mod outlook;

use std::time::Duration;

use anyhow::{Context, ensure};
use reqwest::{Client, Response, Url};
use serde_json::{Value, json};

pub(super) fn client() -> anyhow::Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}

pub(crate) fn base_url(value: &str) -> anyhow::Result<Url> {
    let url = Url::parse(value).context("Invalid connector URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Expected an HTTP(S) base URL without credentials, query, or fragment"
    );
    Ok(url)
}

fn extend_url(mut base: Url, segments: &[&str]) -> anyhow::Result<Url> {
    ensure!(
        !segments.iter().any(|s| matches!(*s, "." | ".." | "")),
        "Invalid URL path"
    );
    base.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("Invalid connector URL path"))?
        .pop_if_empty()
        .extend(segments);
    Ok(base)
}

async fn checked(response: Response) -> anyhow::Result<Response> {
    ensure!(
        response.status().is_success(),
        "Connector HTTP {}",
        response.status().as_u16()
    );
    Ok(response)
}

async fn json_response(response: Response) -> anyhow::Result<Value> {
    let response = checked(response).await?;
    if response.status() == reqwest::StatusCode::NO_CONTENT
        || response.status() == reqwest::StatusCode::ACCEPTED
    {
        return Ok(json!({"ok": true}));
    }
    Ok(response
        .json()
        .await
        .context("Invalid connector response")?)
}

fn required<'a>(args: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .with_context(|| format!("{key} is required"))
}

fn optional<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn positive_index(args: &Value) -> anyhow::Result<String> {
    Ok(args
        .get("index")
        .and_then(Value::as_u64)
        .filter(|i| *i > 0)
        .context("A positive index is required")?
        .to_string())
}

fn limit(args: &Value, key: &str, default: u64, max: u64) -> String {
    args[key]
        .as_u64()
        .unwrap_or(default)
        .clamp(1, max)
        .to_string()
}

// Field types are expanded into the JSON Schema shown by search_tool.
fn tool(name: &str, description: &str, fields: &[(&str, &str)], required: &[&str]) -> Value {
    let properties: serde_json::Map<String, Value> = fields
        .iter()
        .map(|(name, kind)| {
            let schema = match *kind {
                "strings" => json!({"type": "array", "items": {"type": "string"}}),
                "open|closed|all" => json!({"type":"string","enum":["open","closed","all"]}),
                "APPROVE|REQUEST_CHANGES|COMMENT" => {
                    json!({"type":"string","enum":["APPROVE","REQUEST_CHANGES","COMMENT"]})
                }
                _ => json!({"type": kind}),
            };
            (name.to_string(), schema)
        })
        .collect();
    json!({
        "name": name, "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required}
    })
}

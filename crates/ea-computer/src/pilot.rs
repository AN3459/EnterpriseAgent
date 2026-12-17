//! The local channel is only compiled in when IT pins a signing team.
//! No user-specified binary, URL, token, command line or executable path.
use crate::Grant;
use anyhow::{Result, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub fn compiled() -> bool {
    cfg!(target_os = "macos") && option_env!("EA_PILOT_SIGNING_TEAM").is_some_and(valid_team)
}
fn valid_team(id: &str) -> bool {
    id.len() == 10
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

#[derive(Serialize)]
pub struct Request<'a> {
    pub kind: &'a str,
    pub host: &'a str,
    pub department: &'a str,
    pub grant: Option<&'a Grant>,
    pub run: Option<&'a str>,
    pub operation: Option<&'a str>,
    pub effect: Option<&'a str>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub status: String,
    pub host: String,
    pub department: String,
    pub instance: String,
    pub generation: i64,
    pub request: Option<String>,
    pub digest: Option<String>,
    pdf: Option<String>,
}
impl Reply {
    pub fn artifact(&self) -> Result<Option<Vec<u8>>> {
        let Some(data) = &self.pdf else {
            return Ok(None);
        };
        let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
        ensure!(
            bytes.len() <= 65536
                && bytes.starts_with(b"%PDF-")
                && Some(format!("{:x}", Sha256::digest(&bytes))) == self.digest
        );
        Ok(Some(bytes))
    }
}
impl Request<'_> {
    fn decode(&self, bytes: &[u8]) -> Result<Reply> {
        ensure!(bytes.len() < 100000);
        let reply: Reply = serde_json::from_slice(bytes)?;
        ensure!(
            reply.host == self.host
                && reply.department == self.department
                && !reply.instance.is_empty()
                && reply.generation > 0
        );
        if let Some(g) = self.grant {
            ensure!(
                g.host == self.host
                    && reply.request.as_ref() == Some(&g.request)
                    && reply.instance == g.instance
                    && reply.generation == g.generation
            );
        }
        match self.kind {
            "probe" => ensure!(reply.status == "ready" && self.grant.is_none()),
            "reserve" => ensure!(reply.status == "reserved" && self.grant.is_some()),
            "execute" => {
                ensure!(reply.status == "verified" && self.grant.is_some());
                ensure!(
                    reply
                        .digest
                        .as_ref()
                        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                );
                ensure!(reply.artifact()?.is_some() == (self.operation == Some("export")));
            }
            _ => anyhow::bail!("invalid_request"),
        }
        Ok(reply)
    }

    pub async fn send(&self) -> Result<Reply> {
        ensure!(compiled(), "unsupported_platform_or_unsigned_build");
        let input = serde_json::to_vec(self)?;
        ensure!(input.len() <= 4096);
        let response =
            tokio::time::timeout(std::time::Duration::from_secs(3), exchange(&input)).await??;
        self.decode(&response)
    }
}
#[cfg(not(target_os = "macos"))]
async fn exchange(_: &[u8]) -> Result<Vec<u8>> {
    anyhow::bail!("unsupported_platform")
}
#[cfg(target_os = "macos")]
fn inline_requirement(rule: &str) -> String {
    // Without the leading = codesign interprets the requirement as a file path.
    format!("-R={rule}")
}
#[cfg(target_os = "macos")]
async fn exchange(input: &[u8]) -> Result<Vec<u8>> {
    use std::process::Stdio;
    use tokio::{io::AsyncWriteExt, process::Command};
    const APP: &str = "/Applications/EA Controller.app";
    let team = option_env!("EA_PILOT_SIGNING_TEAM")
        .filter(|t| valid_team(t))
        .ok_or_else(|| anyhow::anyhow!("unsigned"))?;
    let requirement = format!(
        "anchor apple generic and identifier \"com.enterpriseagent.controller\" and certificate leaf[subject.OU] = \"{team}\""
    );
    let status = Command::new("/usr/bin/codesign")
        .env_clear()
        .args([
            "--verify",
            "--strict",
            &inline_requirement(&requirement),
            APP,
        ])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .await?;
    ensure!(status.success(), "controller_untrusted");
    let mut child = Command::new(format!("{APP}/Contents/MacOS/EAController"))
        .env_clear()
        .arg("--pilot")
        .current_dir("/")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    child.stdin.take().unwrap().write_all(input).await?;
    let result = child.wait_with_output().await?;
    ensure!(result.status.success(), "controller_unavailable");
    Ok(result.stdout)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn codesign_parses_inline_rules_and_rejects_other_identifiers() {
        for (identifier, permitted) in [
            ("com.apple.ls", true),
            ("com.enterpriseagent.controller", false),
        ] {
            let rule = format!("anchor apple generic and identifier \"{identifier}\"");
            let output = std::process::Command::new("/usr/bin/codesign")
                .args([
                    "--verify",
                    "--strict",
                    &inline_requirement(&rule),
                    "/bin/ls",
                ])
                .output()
                .unwrap();
            assert_eq!(output.status.success(), permitted, "{:?}", output.stderr);
        }
    }

    #[test]
    fn responses_are_bound_to_the_reserved_device_and_effect() {
        assert!(!valid_team("123456789!"));
        let grant = Grant {
            host: "mini".into(),
            instance: "current".into(),
            generation: 3,
            epoch: 2,
            input: 1,
            nonce: "n".into(),
            request: "req".into(),
            expires: 200,
        };
        let mut cmd = Request {
            kind: "execute",
            host: "mini",
            department: "d",
            run: Some("r"),
            grant: Some(&grant),
            operation: Some("inspect"),
            effect: Some("e"),
        };
        let mut reply = serde_json::json!({"host":"mini","department":"d","status":"verified","generation":3,"instance":"current","request":"req","digest":"a".repeat(64)});
        assert!(cmd.decode(&serde_json::to_vec(&reply).unwrap()).is_ok());
        for key in ["host", "instance", "request", "department", "status"] {
            let mut wrong = reply.clone();
            wrong[key] = serde_json::json!("other");
            assert!(cmd.decode(&serde_json::to_vec(&wrong).unwrap()).is_err());
        }
        cmd.operation = Some("export");
        assert!(cmd.decode(&serde_json::to_vec(&reply).unwrap()).is_err());
        reply["pdf"] =
            serde_json::json!(base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.4"));
        assert!(cmd.decode(&serde_json::to_vec(&reply).unwrap()).is_err());
    }
}

//! File-backed MCP credential & OAuth token ledger (`<data_dir>/mcp_credentials.json`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ea_protocol::now_ms;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpCredentialRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_url: Option<String>,
}

impl McpCredentialRecord {
    pub fn active_token(&self) -> Option<&str> {
        self.access_token
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.bearer_token.as_deref().filter(|s| !s.trim().is_empty()))
    }

    pub fn is_expired(&self) -> bool {
        if let Some(exp) = self.expires_at_ms {
            exp <= now_ms()
        } else {
            false
        }
    }
}

pub struct McpCredentialStore {
    path: PathBuf,
    entries: Mutex<BTreeMap<String, McpCredentialRecord>>,
}

impl McpCredentialStore {
    pub fn load(path: PathBuf) -> Self {
        let entries = if path.is_file() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<BTreeMap<String, McpCredentialRecord>>(&s).ok())
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        Self {
            path,
            entries: Mutex::new(entries),
        }
    }

    pub fn in_memory() -> Self {
        Self {
            path: PathBuf::new(),
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn get(&self, server_name: &str) -> Option<McpCredentialRecord> {
        self.entries.lock().get(server_name).cloned()
    }

    pub fn set(&self, server_name: &str, record: McpCredentialRecord) -> anyhow::Result<()> {
        let mut guard = self.entries.lock();
        guard.insert(server_name.to_string(), record);
        self.persist_locked(&guard)
    }

    pub fn remove(&self, server_name: &str) -> anyhow::Result<bool> {
        let mut guard = self.entries.lock();
        let existed = guard.remove(server_name).is_some();
        if existed {
            self.persist_locked(&guard)?;
        }
        Ok(existed)
    }

    pub fn oauth_status(&self, server_name: &str, oauth_enabled: bool) -> String {
        match self.entries.lock().get(server_name) {
            Some(rec) if rec.active_token().is_some() => {
                if rec.is_expired() {
                    "expired".to_string()
                } else {
                    "connected".to_string()
                }
            }
            Some(_) => "configured".to_string(),
            None => {
                if oauth_enabled {
                    "configured".to_string()
                } else {
                    "none".to_string()
                }
            }
        }
    }

    fn persist_locked(&self, map: &BTreeMap<String, McpCredentialRecord>) -> anyhow::Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(map)?;
        write_private_file(&self.path, body.as_bytes())
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

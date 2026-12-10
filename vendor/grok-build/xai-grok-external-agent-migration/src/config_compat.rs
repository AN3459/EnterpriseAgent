//! Decoupled config/MCP shim for external agent migration (zero `~/.grok` implicit IO).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const USER_CONFIG_FILENAME: &str = "config.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

pub fn user_config_file(target_dir: &Path) -> PathBuf {
    target_dir.join(USER_CONFIG_FILENAME)
}

pub fn is_claude_import_marked(target_dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(user_config_file(target_dir)) else {
        return false;
    };
    let Ok(val) = text.parse::<toml::Value>() else {
        return false;
    };
    val.get("claude_compat")
        .and_then(|c| c.get("imported"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub mod fs_atomic {
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    #[derive(Debug, Clone)]
    pub struct BoundDestination {
        path: PathBuf,
    }

    impl BoundDestination {
        pub fn as_path(&self) -> &Path {
            &self.path
        }
    }

    pub fn bind_follow_destination(path: &Path) -> io::Result<BoundDestination> {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        Ok(BoundDestination { path: resolved })
    }

    pub fn require_same_bound_destination(
        path: &Path,
        first: &BoundDestination,
    ) -> io::Result<BoundDestination> {
        let second = bind_follow_destination(path)?;
        if second.path != first.path {
            return Err(io::Error::other("destination changed during atomic bind"));
        }
        Ok(second)
    }

    pub fn bind_slot_destination(path: &Path) -> io::Result<BoundDestination> {
        Ok(BoundDestination {
            path: path.to_path_buf(),
        })
    }

    pub fn write_atomically_bound(
        dest: &BoundDestination,
        contents: impl AsRef<[u8]>,
        mode: Option<u32>,
    ) -> io::Result<()> {
        write_atomically_verified(dest.as_path(), contents, mode)
    }

    pub fn write_atomically_verified(
        path: &Path,
        contents: impl AsRef<[u8]>,
        mode: Option<u32>,
    ) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("tmp.ea");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(contents.as_ref())?;
        f.sync_all()?;
        drop(f);
        #[cfg(unix)]
        if let Some(m) = mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(m));
        }
        #[cfg(not(unix))]
        let _ = mode;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

/// Parses `.mcp.json` files containing `{ "mcpServers": { "<name>": { ... } } }`.
pub fn load_mcp_json_servers_as_configs_unfiltered(
    files: &[PathBuf],
) -> BTreeMap<String, McpServerConfig> {
    let mut out = BTreeMap::new();
    for path in files {
        let Ok(raw) = std::fs::read_to_string(path) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(servers) = val.get("mcpServers").and_then(|v| v.as_object()) else {
            continue;
        };
        for (name, cfg_val) in servers {
            if let Ok(cfg) = serde_json::from_value::<McpServerConfig>(cfg_val.clone()) {
                out.insert(name.clone(), cfg);
            }
        }
    }
    out
}

//! Lightweight plugin manifest loader decoupled from `xai-grok-agent`.

use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
pub struct PluginAuthor {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PluginManifest {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<PluginAuthor>,
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    #[serde(default)]
    pub agents: Option<Vec<String>>,
    #[serde(default)]
    pub hooks: Option<String>,
    #[serde(default)]
    pub mcp_servers: Option<String>,
}

impl PluginManifest {
    pub fn skill_dirs(&self, plugin_dir: &Path) -> Vec<PathBuf> {
        match &self.skills {
            Some(list) if !list.is_empty() => list.iter().map(|p| plugin_dir.join(p)).collect(),
            _ => vec![plugin_dir.join("skills")],
        }
    }

    pub fn agent_dirs(&self, plugin_dir: &Path) -> Vec<PathBuf> {
        match &self.agents {
            Some(list) if !list.is_empty() => list.iter().map(|p| plugin_dir.join(p)).collect(),
            _ => vec![plugin_dir.join("agents")],
        }
    }

    pub fn hooks_path(&self, plugin_dir: &Path) -> Option<PathBuf> {
        let rel = self.hooks.as_deref().unwrap_or("hooks/hooks.json");
        Some(plugin_dir.join(rel))
    }

    pub fn mcp_config_path(&self, plugin_dir: &Path) -> Option<PathBuf> {
        let rel = self.mcp_servers.as_deref().unwrap_or(".mcp.json");
        Some(plugin_dir.join(rel))
    }
}

pub enum ManifestLoadResult {
    Found(Box<PluginManifest>),
    NotFound,
}

pub fn load_manifest(plugin_dir: &Path) -> Result<ManifestLoadResult, std::io::Error> {
    let candidates = [
        plugin_dir.join(".grok-plugin").join("plugin.json"),
        plugin_dir.join(".claude-plugin").join("plugin.json"),
        plugin_dir.join("plugin.json"),
    ];
    for path in candidates {
        if path.is_file() {
            let text = std::fs::read_to_string(&path)?;
            let parsed: PluginManifest = serde_json::from_str(&text)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
            return Ok(ManifestLoadResult::Found(Box::new(parsed)));
        }
    }
    Ok(ManifestLoadResult::NotFound)
}

//! Enterprise Ecosystem Integrations powered by decoupled Phase 5 Grok crates:
//! - `xai-grok-bundle`: SHA-256 checksum-tracked agent/skill/workflow bundle cache under explicit `<data_dir>/bundled`
//! - `xai-grok-external-agent-migration`: Claude/Cursor settings scanner & TOML importer (explicit target dir, zero `~/.grok`)
//! - `xai-grok-plugin-marketplace`: Enterprise Git/local plugin marketplace scanner & catalog

use std::path::{Path, PathBuf};

pub use xai_grok_bundle::{
    BundleManifest, SubagentBundle, bundled_root_in, read_cached_manifest, write_bundle_to_cache,
};
pub use xai_grok_external_agent_migration::{
    ClaudeSettingsSnapshot, ImportPlan, ImportResult, apply_import_to, scan_importable_settings,
    write_import_marker,
};
pub use xai_grok_plugin_marketplace::{
    MarketplaceEntry, MarketplaceError, scan_marketplace,
};

/// Checksum-verified bundle cache rooted explicitly inside an EnterpriseAgent `data_dir`.
pub struct EnterpriseBundleCache {
    root: PathBuf,
}

impl EnterpriseBundleCache {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            root: bundled_root_in(data_dir),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn read_manifest(&self) -> anyhow::Result<Option<BundleManifest>> {
        read_cached_manifest(&self.root)
    }

    pub fn install_bundle(&self, bundle: &SubagentBundle) -> anyhow::Result<BundleManifest> {
        write_bundle_to_cache(&self.root, bundle)
    }
}

/// Scans a local or mirrored enterprise plugin marketplace directory using `xai-grok-plugin-marketplace`.
pub fn scan_enterprise_plugin_marketplace(repo_dir: &Path) -> Vec<MarketplaceEntry> {
    scan_marketplace(repo_dir).entries
}

/// Scans Claude/Cursor settings files and applies the migration into an explicit EnterpriseAgent `data_dir`.
pub fn migrate_external_agent_settings(
    cwd: &Path,
    target_data_dir: &Path,
    settings_paths: &[PathBuf],
    mcp_json_files: &[PathBuf],
) -> anyhow::Result<ImportResult> {
    let plan = scan_importable_settings(
        cwd,
        settings_paths,
        |_path| Some(ClaudeSettingsSnapshot::default()),
        mcp_json_files,
    );
    let result = apply_import_to(&plan, target_data_dir, cwd)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn bundle_cache_writes_checksum_manifest_under_explicit_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let cache = EnterpriseBundleCache::new(dir.path());
        let bundle = SubagentBundle {
            version: "ea-bundle-v1".to_string(),
            personas: HashMap::new(),
            roles: HashMap::new(),
            agents: HashMap::new(),
            skills: HashMap::from([(
                "deploy-audit".to_string(),
                "---\nname: deploy-audit\n---\n# Audit".to_string(),
            )]),
        };
        let manifest = cache.install_bundle(&bundle).unwrap();
        assert_eq!(manifest.version, "ea-bundle-v1");
        assert!(!manifest.checksums.is_empty());
        let reread = cache.read_manifest().unwrap().unwrap();
        assert_eq!(reread.version, "ea-bundle-v1");
    }

    #[test]
    fn scans_enterprise_plugin_marketplace_directory() {
        let dir = tempfile::tempdir().unwrap();
        let plugin_dir = dir.path().join("plugins").join("audit-helper");
        std::fs::create_dir_all(plugin_dir.join("skills/sec-check")).unwrap();
        std::fs::write(
            plugin_dir.join("skills/sec-check/SKILL.md"),
            "---\nname: sec-check\n---\n",
        )
        .unwrap();
        let entries = scan_enterprise_plugin_marketplace(dir.path());
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "audit-helper");
        assert_eq!(entries[0].skill_count, 1);
    }

    #[test]
    fn migrates_external_mcp_json_into_explicit_data_dir() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let mcp_json = ws.path().join(".mcp.json");
        std::fs::write(
            &mcp_json,
            r#"{"mcpServers":{"docs":{"command":"npx","args":["-y","docs-mcp"]}}}"#,
        )
        .unwrap();
        let res = migrate_external_agent_settings(ws.path(), data.path(), &[], &[mcp_json]).unwrap();
        assert!(res.total() >= 1);
    }
}

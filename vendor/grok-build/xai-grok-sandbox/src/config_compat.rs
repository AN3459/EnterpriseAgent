//! Self-contained, explicit-data_dir compatibility shim replacing `xai-grok-config`.
//! Never implicitly reads or creates `~/.grok`.

use std::io;
use std::path::{Path, PathBuf};

pub use crate::sandbox_mode;

pub const SANDBOX_CONFIG_FILENAME: &str = "sandbox.toml";

pub const TRUST_BOUNDARY_FILENAMES: &[&str] = &[
    "config.toml",
    "trusted_folders.toml",
    "managed_config.toml",
    "requirements.toml",
    "sandbox.toml",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlobalHookSourceKind {
    HookDirectory,
    RegistryFile,
    ConfiguredSource,
    TrustBoundaryFile,
}

#[derive(Debug, Default)]
pub struct ResolvedGlobalHookSources {
    pub sources: Vec<GlobalHookSource>,
    pub configured_error: Option<GlobalHookSourceError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct GlobalHookSource {
    pub path: PathBuf,
    pub kind: GlobalHookSourceKind,
}

#[derive(Debug, thiserror::Error)]
pub enum GlobalHookSourceError {
    #[error("IO error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("hard-linked hook file {path} (nlink={nlink})")]
    HardLinkedHookFile { path: PathBuf, nlink: u64 },
    #[error("{0}")]
    Invalid(String),
}

/// Returns an explicit data directory when `EA_SANDBOX_DATA_DIR` is set, or an isolated temp dir.
/// Never falls back to `~/.grok`.
pub fn grok_home() -> PathBuf {
    if let Ok(explicit) = std::env::var("EA_SANDBOX_DATA_DIR")
        && !explicit.trim().is_empty()
    {
        return PathBuf::from(explicit);
    }
    std::env::temp_dir().join("ea-sandbox-state")
}

pub fn create_dir_all_owner_only(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub mod fs_atomic {
    use std::io::{self, Write};
    use std::path::Path;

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

pub fn sessions_cwd_dir_in(base: &Path, cwd: &str) -> PathBuf {
    let encoded: String = cwd
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    base.join("sessions").join(encoded)
}

pub fn ensure_sessions_cwd_dir_in(base: &Path, cwd: &str) -> io::Result<PathBuf> {
    let dir = sessions_cwd_dir_in(base, cwd);
    create_dir_all_owner_only(&dir)?;
    Ok(dir)
}

pub fn decode_cwd_from_dirname(dir: &Path) -> Option<PathBuf> {
    let name = dir.file_name()?.to_str()?;
    let bytes = name.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes.get(i) == Some(&b'%')
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
        {
            let hex = [hi, lo];
            if let Ok(s) = std::str::from_utf8(&hex)
                && let Ok(val) = u8::from_str_radix(s, 16)
            {
                out.push(val);
                i += 3;
                continue;
            }
        }
        if let Some(&b) = bytes.get(i) {
            out.push(b);
        }
        i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

pub fn existing_ancestor_chain(path: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut cur = path.parent();
    while let Some(p) = cur {
        if p.exists() {
            out.push(p.to_path_buf());
        }
        cur = p.parent();
    }
    out
}

pub fn unique_ancestors_rootward(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in paths {
        for anc in existing_ancestor_chain(p) {
            if !out.contains(&anc) {
                out.push(anc);
            }
        }
    }
    out.sort_by_key(|p| p.components().count());
    out
}

pub fn ensure_grok_hook_slots(_base: &Path) -> Result<(), GlobalHookSourceError> {
    Ok(())
}

pub fn resolve_global_hook_sources(
    _base: Option<&Path>,
    _reject_symlinks: bool,
) -> Result<ResolvedGlobalHookSources, GlobalHookSourceError> {
    Ok(ResolvedGlobalHookSources::default())
}

pub fn resolve_trust_boundary_sources(
    _base: &Path,
) -> Result<Vec<GlobalHookSource>, GlobalHookSourceError> {
    Ok(Vec::new())
}

pub fn missing_configured_sources(sources: &[GlobalHookSource]) -> Vec<PathBuf> {
    sources
        .iter()
        .filter(|s| s.kind == GlobalHookSourceKind::ConfiguredSource && !s.path.exists())
        .map(|s| s.path.clone())
        .collect()
}

fn check_not_hardlinked(path: &Path) -> Result<(), GlobalHookSourceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).map_err(|source| GlobalHookSourceError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if meta.nlink() > 1 {
            return Err(GlobalHookSourceError::HardLinkedHookFile {
                path: path.to_path_buf(),
                nlink: meta.nlink(),
            });
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub fn validated_hook_json_files_for_sources(
    sources: &[GlobalHookSource],
) -> Result<Vec<PathBuf>, GlobalHookSourceError> {
    let mut files = Vec::new();
    for src in sources {
        if src.path.is_file() {
            check_not_hardlinked(&src.path)?;
            files.push(src.path.clone());
        } else if src.path.is_dir()
            && let Ok(entries) = std::fs::read_dir(&src.path)
        {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("json") && p.is_file() {
                    check_not_hardlinked(&p)?;
                    files.push(p);
                }
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
pub fn list_direct_hook_json_files(dir: &Path) -> Result<Vec<PathBuf>, GlobalHookSourceError> {
    validated_hook_json_files_for_sources(&[GlobalHookSource {
        path: dir.to_path_buf(),
        kind: GlobalHookSourceKind::HookDirectory,
    }])
}

#[cfg(test)]
pub fn validate_direct_hook_json_file(path: &Path) -> Result<(), GlobalHookSourceError> {
    if !path.is_file() {
        return Err(GlobalHookSourceError::Invalid(format!(
            "not a file: {}",
            path.display()
        )));
    }
    Ok(())
}

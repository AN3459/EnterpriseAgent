use std::path::PathBuf;

use tokio::sync::broadcast;
pub use xai_fsnotify::{FsConfig, FsEvent, FsEventKind, FsEventSource, FsNotifyError, GitMetaKind};

/// Lightweight wrapper around `xai_fsnotify::FsEventSource` for watching data dirs and workspaces.
pub struct WorkspaceWatcher {
    source: FsEventSource,
}

impl WorkspaceWatcher {
    pub fn start(root: PathBuf, debounce_ms: u64) -> Result<Self, FsNotifyError> {
        let mut config = FsConfig::default();
        config.debounce_ms = debounce_ms;
        let source = FsEventSource::start(root, config)?;
        Ok(Self { source })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<FsEvent> {
        self.source.subscribe()
    }

    pub fn os_watch_count(&self) -> usize {
        self.source.os_watch_count()
    }

    pub fn shutdown(&self) {
        self.source.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn watcher_detects_soul_markdown_update() {
        let dir = tempfile::tempdir().unwrap();
        let watcher = WorkspaceWatcher::start(dir.path().to_path_buf(), 50).unwrap();
        let mut rx = watcher.subscribe();

        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let soul = dir.path().join("SOUL.md");
        std::fs::write(&soul, "# Updated Persona\n").unwrap();

        let received = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                match rx.recv().await {
                    Ok(ev) => {
                        if let FsEvent::FilesChanged { paths, .. } = &ev {
                            if paths.iter().any(|p| p.ends_with("SOUL.md")) {
                                return true;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return false,
                }
            }
        })
        .await
        .unwrap_or(false);

        assert!(received, "expected FsEventSource to report SOUL.md change");
        watcher.shutdown();
    }
}

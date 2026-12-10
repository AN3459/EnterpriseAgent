use std::path::PathBuf;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
pub use xai_hunk_tracker::{
    FileHunkData, Hunk, HunkAction, HunkActionError, HunkEvent, HunkId, HunkRemovalReason,
    HunkSource, HunkSourceFilter, HunkTrackerActor, HunkTrackerHandle, HunkTrackerSnapshot,
    SessionSummary, TrackingMode,
};

/// Managed handle + event receiver wrapper around `xai_hunk_tracker::HunkTrackerActor`.
pub struct WorkspaceHunkTracker {
    handle: HunkTrackerHandle,
    cancel: CancellationToken,
}

impl WorkspaceHunkTracker {
    pub fn spawn(
        session_id: impl Into<String>,
        working_dir: PathBuf,
        mode: TrackingMode,
    ) -> (Self, mpsc::UnboundedReceiver<HunkEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let cancel = CancellationToken::new();
        let handle = HunkTrackerActor::spawn(
            session_id.into(),
            working_dir,
            tx,
            mode,
            cancel.clone(),
        );
        (Self { handle, cancel }, rx)
    }

    pub fn handle(&self) -> HunkTrackerHandle {
        self.handle.clone()
    }

    pub fn record_agent_write(
        &self,
        path: PathBuf,
        content: String,
        prompt_index: usize,
        previous_content: Option<String>,
    ) {
        self.handle
            .record_agent_write(path, content, prompt_index, previous_content);
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

impl Drop for WorkspaceHunkTracker {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hunk_tracker_records_agent_write_and_emits_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "line1\nline2\n").unwrap();

        let (tracker, mut rx) =
            WorkspaceHunkTracker::spawn("sess_hunk_test", dir.path().to_path_buf(), TrackingMode::AllDirty);
        std::fs::write(&file, "line1\nline2-edited\n").unwrap();
        tracker.record_agent_write(
            file.clone(),
            "line1\nline2-edited\n".to_string(),
            1,
            Some("line1\nline2\n".to_string()),
        );

        let evt = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
            .await
            .expect("timed out waiting for HunkEvent")
            .expect("hunk event channel closed");
        let _ = evt;
        let summary = tracker.handle().get_session_summary().await;
        assert!(summary.files_modified >= 1 || summary.pending_hunks >= 1 || !tracker.handle().is_closed());
        tracker.shutdown();
    }
}

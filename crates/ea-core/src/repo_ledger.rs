use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dashmap::DashMap;
use ea_protocol::{PeerTaskSummary, now_ms};
use tokio::sync::Mutex as AsyncMutex;

/// Maximum retention (2 hours) for `"completed_unmerged"` isolated worktree claims
/// after their turn completes without yet calling `worktree-apply`.
const UNMERGED_TTL_MS: i64 = 2 * 60 * 60 * 1_000;

/// Registry tracking active and unmerged teammate sessions per canonical Git repository root,
/// alongside per-repository async write mutexes (`RawDirWriteLock`) and line-level `HunkTrackerActor`s.
#[derive(Default)]
pub struct RepoTaskLedger {
    claims: DashMap<PathBuf, DashMap<String, PeerTaskSummary>>,
    raw_dir_locks: DashMap<PathBuf, Arc<AsyncMutex<()>>>,
    hunk_trackers: DashMap<PathBuf, Arc<ea_workspace::hunks::WorkspaceHunkTracker>>,
}

impl RepoTaskLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches or returns a line-level `WorkspaceHunkTracker` (`xai-hunk-tracker`) for `repo_cwd`.
    pub fn ensure_hunk_tracker(
        &self,
        repo_cwd: &Path,
        session_id: &str,
    ) -> Option<ea_workspace::hunks::HunkTrackerHandle> {
        let key = Self::canonical_repo_key(repo_cwd);
        if let Some(existing) = self.hunk_trackers.get(&key) {
            return Some(existing.handle());
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return None;
        }
        let (tracker, mut rx) = ea_workspace::hunks::WorkspaceHunkTracker::spawn(
            session_id.to_string(),
            key.clone(),
            ea_workspace::hunks::TrackingMode::AllDirty,
        );
        tokio::spawn(async move {
            while rx.recv().await.is_some() {}
        });
        let handle = tracker.handle();
        self.hunk_trackers.insert(key, Arc::new(tracker));
        Some(handle)
    }

    /// Records an agent file modification into the repository's `HunkTrackerActor` (if active).
    pub fn record_hunk_write(
        &self,
        repo_cwd: &Path,
        session_id: &str,
        file_path: PathBuf,
        new_content: String,
        prompt_index: usize,
        previous_content: Option<String>,
    ) {
        if let Some(handle) = self.ensure_hunk_tracker(repo_cwd, session_id) {
            handle.record_agent_write(file_path, new_content, prompt_index, previous_content);
        }
    }

    /// Resolves symlinks (such as `/var` vs `/private/var` on macOS) so all sessions targeting
    /// the same physical repository share a single canonical ledger and lock key.
    pub fn canonical_repo_key(repo_cwd: &Path) -> PathBuf {
        dunce::canonicalize(repo_cwd).unwrap_or_else(|_| repo_cwd.to_path_buf())
    }

    /// Returns the per-repository async mutex serializing instantaneous local filesystem writes
    /// and ShadowGit checkpoints for unisolated (`isolate_worktree == false`) sessions.
    pub fn raw_dir_mutex(&self, repo_cwd: &Path) -> Arc<AsyncMutex<()>> {
        let key = Self::canonical_repo_key(repo_cwd);
        self.raw_dir_locks
            .entry(key)
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Registers/refreshes a session's active turn claim on `repo_cwd`, purges stale unmerged entries,
    /// and returns `(active_peers, optional_overlap_hint)` excluding the caller session.
    pub fn begin_turn(
        &self,
        repo_cwd: &Path,
        mut claim: PeerTaskSummary,
    ) -> (Vec<PeerTaskSummary>, Option<String>) {
        let key = Self::canonical_repo_key(repo_cwd);
        let now = now_ms();
        claim.prompt_summary = clip_prompt(&claim.prompt_summary, 120);
        claim.started_at_ms = if claim.started_at_ms > 0 {
            claim.started_at_ms
        } else {
            now
        };
        claim.updated_at_ms = now;

        let repo_map = self.claims.entry(key).or_default();
        purge_stale_unmerged(&repo_map, now);

        if let Some(prev) = repo_map.get(&claim.session_id) {
            for f in &prev.touched_files {
                if !claim.touched_files.contains(f) {
                    claim.touched_files.push(f.clone());
                }
            }
            claim.started_at_ms = prev.started_at_ms;
        }

        let my_sid = claim.session_id.clone();
        repo_map.insert(my_sid.clone(), claim.clone());

        let mut peers: Vec<PeerTaskSummary> = repo_map
            .iter()
            .filter(|entry| entry.key() != &my_sid)
            .map(|entry| entry.value().clone())
            .collect();
        peers.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));

        let overlap_hint = compute_prompt_or_file_overlap(&claim, &peers);
        (peers, overlap_hint)
    }

    /// Toggles `"waiting_approval"` vs `"running"` status while a session is paused on human sign-off.
    pub fn set_approval_waiting(&self, repo_cwd: &Path, session_id: &str, waiting: bool) {
        let key = Self::canonical_repo_key(repo_cwd);
        let Some(repo_map) = self.claims.get(&key) else {
            return;
        };
        if let Some(mut entry) = repo_map.get_mut(session_id) {
            entry.status = if waiting {
                "waiting_approval".to_string()
            } else {
                "running".to_string()
            };
            entry.updated_at_ms = now_ms();
        }
    }

    /// Records modified relative file paths for `session_id` and returns a warning hint
    /// if any peer on the same repository has also modified overlapping files (or shared lockfiles).
    pub fn record_touched_files(
        &self,
        repo_cwd: &Path,
        session_id: &str,
        files: &[String],
    ) -> Option<String> {
        if files.is_empty() {
            return None;
        }
        let key = Self::canonical_repo_key(repo_cwd);
        let repo_map = self.claims.get(&key)?;
        let mut normalized = Vec::new();
        for f in files {
            let norm = f.trim().trim_start_matches("./").to_string();
            if !norm.is_empty() && !normalized.contains(&norm) {
                normalized.push(norm);
            }
        }
        if normalized.is_empty() {
            return None;
        }

        if let Some(mut entry) = repo_map.get_mut(session_id) {
            for f in &normalized {
                if !entry.touched_files.contains(f) {
                    entry.touched_files.push(f.clone());
                }
            }
            entry.updated_at_ms = now_ms();
        }

        let mut conflict_details = Vec::new();
        for entry in repo_map.iter() {
            if entry.key() == session_id {
                continue;
            }
            let peer = entry.value();
            let shared: Vec<String> = normalized
                .iter()
                .filter(|f| peer.touched_files.iter().any(|pf| pf == *f))
                .cloned()
                .collect();
            if !shared.is_empty() {
                let who = format_peer_actor(peer);
                conflict_details.push(format!("{who} also touched {}", shared.join(", ")));
            }
        }

        if conflict_details.is_empty() {
            None
        } else {
            Some(format!(
                "File overlap detected with peer session(s): {}",
                conflict_details.join("; ")
            ))
        }
    }

    /// Marks an isolated worktree turn as `"completed_unmerged"` if it modified files,
    /// or removes the claim from the active ledger otherwise.
    pub fn finish_turn(&self, repo_cwd: &Path, session_id: &str, isolated_worktree: bool) {
        let key = Self::canonical_repo_key(repo_cwd);
        let Some(repo_map) = self.claims.get(&key) else {
            return;
        };
        let keep_unmerged = repo_map
            .get(session_id)
            .is_some_and(|c| isolated_worktree && !c.touched_files.is_empty());

        if keep_unmerged {
            if let Some(mut entry) = repo_map.get_mut(session_id) {
                entry.status = "completed_unmerged".to_string();
                entry.updated_at_ms = now_ms();
            }
        } else {
            repo_map.remove(session_id);
        }
    }

    /// Removes `session_id` across all repositories (e.g., on `delete_session` or after `worktree-apply`).
    pub fn remove_session(&self, session_id: &str) {
        for repo_entry in self.claims.iter() {
            repo_entry.value().remove(session_id);
        }
    }

    /// Lists all active or recently unmerged claims for `repo_cwd`, optionally excluding `exclude_session_id`.
    pub fn list_for_repo(
        &self,
        repo_cwd: &Path,
        exclude_session_id: Option<&str>,
    ) -> Vec<PeerTaskSummary> {
        let key = Self::canonical_repo_key(repo_cwd);
        let Some(repo_map) = self.claims.get(&key) else {
            return Vec::new();
        };
        let now = now_ms();
        purge_stale_unmerged(&repo_map, now);

        let mut list: Vec<PeerTaskSummary> = repo_map
            .iter()
            .filter(|e| exclude_session_id != Some(e.key().as_str()))
            .map(|e| e.value().clone())
            .collect();
        list.sort_by(|a, b| b.updated_at_ms.cmp(&a.updated_at_ms));
        list
    }

    /// Formats peer claims into a compact XML block for tail `<system-reminder>` injection.
    /// Returns `None` when `peers` is empty so single-user prompts suffer zero token overhead.
    pub fn format_peer_reminder(
        peers: &[PeerTaskSummary],
        overlap_hint: Option<&str>,
    ) -> Option<String> {
        if peers.is_empty() {
            return None;
        }
        let mut lines = vec![format!("<active_repo_peers count=\"{}\">", peers.len())];
        for peer in peers.iter().take(8) {
            let caller = peer
                .caller_display_name
                .as_deref()
                .or(peer.caller_id.as_deref())
                .unwrap_or("teammate");
            let bot = peer.agent_handle.as_deref().unwrap_or("assistant");
            let mode = if peer.isolated_worktree {
                "worktree"
            } else {
                "raw_dir"
            };
            let touched = if peer.touched_files.is_empty() {
                "none yet".to_string()
            } else {
                peer.touched_files
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            lines.push(format!(
                "  <peer session=\"{}\" user=\"{}\" bot=\"@{}\" isolation=\"{mode}\" status=\"{}\" touched=\"{touched}\">{}</peer>",
                peer.session_id,
                escape_xml_attr(caller),
                escape_xml_attr(bot),
                peer.status,
                escape_xml_attr(&peer.prompt_summary),
            ));
        }
        if let Some(hint) = overlap_hint.map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("  <overlap_hint>{}</overlap_hint>", escape_xml_attr(hint)));
        }
        lines.push(
            "  Coordinate gently: avoid duplicating edits or creating conflicting lockfile/PR changes unless explicitly requested."
                .to_string(),
        );
        lines.push("</active_repo_peers>".to_string());
        Some(lines.join("\n"))
    }
}

fn purge_stale_unmerged(repo_map: &DashMap<String, PeerTaskSummary>, now: i64) {
    let stale_keys: Vec<String> = repo_map
        .iter()
        .filter(|e| {
            e.value().status == "completed_unmerged"
                && now.saturating_sub(e.value().updated_at_ms) > UNMERGED_TTL_MS
        })
        .map(|e| e.key().clone())
        .collect();
    for k in stale_keys {
        repo_map.remove(&k);
    }
}

fn clip_prompt(raw: &str, max_chars: usize) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut clipped: String = single_line.chars().take(max_chars).collect();
    if single_line.chars().count() > max_chars {
        clipped.push('…');
    }
    clipped
}

fn format_peer_actor(peer: &PeerTaskSummary) -> String {
    let caller = peer
        .caller_display_name
        .as_deref()
        .or(peer.caller_id.as_deref())
        .unwrap_or("Teammate");
    match &peer.agent_handle {
        Some(h) if !h.is_empty() => format!("{caller} (@{h})"),
        _ => caller.to_string(),
    }
}

fn escape_xml_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn tokenize_for_overlap(text: &str) -> HashSet<String> {
    const STOPWORDS: &[&str] = &[
        "the", "and", "for", "with", "this", "that", "from", "into", "please", "check", "update",
        "repo", "repository", "code", "file", "files", "help", "need", "make", "work",
    ];
    let mut tokens = HashSet::new();

    // 1. ASCII / identifier tokens (e.g., `fast-xml-parser`, `cargo.toml`, `lodash`, `cve`)
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            cur.push(ch.to_ascii_lowercase());
        } else {
            if cur.len() >= 3 && !STOPWORDS.contains(&cur.as_str()) {
                tokens.insert(cur.clone());
            }
            cur.clear();
        }
    }
    if cur.len() >= 3 && !STOPWORDS.contains(&cur.as_str()) {
        tokens.insert(cur);
    }

    // 2. CJK 2-grams for Chinese/Japanese task prompts
    let cjk_chars: Vec<char> = text
        .chars()
        .filter(|c| ('\u{4E00}'..='\u{9FFF}').contains(c))
        .collect();
    for win in cjk_chars.windows(2) {
        tokens.insert(format!("{}{}", win[0], win[1]));
    }

    tokens
}

fn compute_prompt_or_file_overlap(
    mine: &PeerTaskSummary,
    peers: &[PeerTaskSummary],
) -> Option<String> {
    let my_tokens = tokenize_for_overlap(&mine.prompt_summary);
    let mut hints = Vec::new();

    for peer in peers {
        let who = format_peer_actor(peer);
        let shared_files: Vec<String> = mine
            .touched_files
            .iter()
            .filter(|f| peer.touched_files.contains(f))
            .cloned()
            .collect();
        if !shared_files.is_empty() {
            hints.push(format!("{who} touched {}", shared_files.join(", ")));
            continue;
        }

        let peer_tokens = tokenize_for_overlap(&peer.prompt_summary);
        if my_tokens.is_empty() || peer_tokens.is_empty() {
            continue;
        }
        let shared: Vec<String> = my_tokens.intersection(&peer_tokens).cloned().collect();
        if shared.is_empty() {
            continue;
        }
        let union_count = my_tokens.union(&peer_tokens).count().max(1);
        let jaccard = (shared.len() as f64) / (union_count as f64);
        if jaccard >= 0.30 || shared.len() >= 2 {
            let mut sample = shared;
            sample.sort();
            sample.truncate(4);
            hints.push(format!(
                "{who} may have an overlapping task ({})",
                sample.join(", ")
            ));
        }
    }

    if hints.is_empty() {
        None
    } else {
        Some(hints.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jaccard_and_lockfile_overlap_detection_works() {
        let ledger = RepoTaskLedger::new();
        let dir = tempfile::tempdir().unwrap();
        let now = now_ms();

        let (peers_a, hint_a) = ledger.begin_turn(
            dir.path(),
            PeerTaskSummary {
                session_id: "sess_a".into(),
                agent_id: Some("agt_sec".into()),
                agent_handle: Some("sec-fixer".into()),
                caller_id: Some("usr_alice".into()),
                caller_display_name: Some("Alice Chen".into()),
                isolated_worktree: true,
                status: "running".into(),
                prompt_summary: "Upgrade fast-xml-parser vulnerability in Cargo.lock".into(),
                touched_files: vec![],
                started_at_ms: now,
                updated_at_ms: now,
            },
        );
        assert!(peers_a.is_empty());
        assert!(hint_a.is_none());

        let (peers_b, hint_b) = ledger.begin_turn(
            dir.path(),
            PeerTaskSummary {
                session_id: "sess_b".into(),
                agent_id: Some("agt_sec".into()),
                agent_handle: Some("sec-fixer".into()),
                caller_id: Some("usr_bob".into()),
                caller_display_name: Some("Bob Li".into()),
                isolated_worktree: true,
                status: "running".into(),
                prompt_summary: "Fix fast-xml-parser CVE and update Cargo.lock".into(),
                touched_files: vec![],
                started_at_ms: now,
                updated_at_ms: now,
            },
        );
        assert_eq!(peers_b.len(), 1);
        assert!(hint_b.as_deref().unwrap_or("").contains("Alice Chen"));
        assert!(hint_b.as_deref().unwrap_or("").contains("fast-xml-parser"));

        let file_hint =
            ledger.record_touched_files(dir.path(), "sess_a", &["Cargo.lock".into()]);
        assert!(file_hint.is_none());

        let overlap = ledger.record_touched_files(dir.path(), "sess_b", &["Cargo.lock".into()]);
        assert!(overlap.as_deref().unwrap_or("").contains("Cargo.lock"));

        ledger.finish_turn(dir.path(), "sess_a", true);
        let remaining = ledger.list_for_repo(dir.path(), Some("sess_b"));
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].status, "completed_unmerged");
    }
}

/// OS-backed lease for a short local publication. The kernel releases the
/// lock on process exit. No lock is held while awaiting model or human input.
pub struct PublicationLease(std::fs::File);

impl RepoTaskLedger {
    pub fn publication_lease(&self, data: &Path, root: &Path) -> std::io::Result<PublicationLease> {
        let root = dunce::canonicalize(root)?;
        let dir = dunce::canonicalize(data)?.join("publication_leases");
        std::fs::create_dir_all(&dir)?;
        if dunce::canonicalize(&dir)? != dir {
            return Err(std::io::Error::other("Invalid lease directory"));
        }
        let key = blake3::hash(root.as_os_str().as_encoded_bytes()).to_hex();
        let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true)
            .write(true).open(dir.join(key.as_str()))?;
        file.try_lock().map_err(std::io::Error::from)?;
        Ok(PublicationLease(file))
    }
}

impl Drop for PublicationLease {
    fn drop(&mut self) { let _ = self.0.unlock(); }
}

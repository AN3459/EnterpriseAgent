//! One session actor owns a task. A durable intent is a fence even if the
//! process dies between external dispatch and persistence of its receipt.
use crate::tools::FailureReceipt;
use ea_llm::{Run, ToolCallSpec};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

// Scheduler admissions are authoritative. Leave slack for preempted planning
// rounds, which need not issue an inference request.
pub(crate) const ROUND_GUARD: usize = ea_llm::accounting::CALLS_PER_SEGMENT as usize + 16;

fn digest(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex().to_string()
}
fn key(call: &ToolCallSpec) -> String {
    let args = serde_json::from_str::<serde_json::Value>(&call.arguments)
        .map(|mut v| {
            v.sort_all_objects();
            v.to_string()
        })
        .unwrap_or_else(|_| call.arguments.clone());
    digest(&format!("{}\0{}", call.name, args))
}
fn effect(name: &str) -> bool {
    crate::tools::is_mutating_tool(name)
        || !matches!(
            name,
            "task_state"
                | "read_file"
                | "search_files"
                | "list_dir"
                | "code_graph_search"
                | "list_files"
                | "memory_search"
                | "web_fetch"
                | "search_tool"
                | "list_directory"
                | "shared_list"
                | "shared_read"
                | "office_inspect"
                | "office_render_preview"
                | "office_preview"
                | "pty_snapshot"
        )
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Progress {
    #[serde(default)]
    pub history_digest: String,
    pub revision: u64,
    #[serde(default)]
    pub segment_start: usize,
    pub step: usize,
    pub goal: String,
    pub state: String,
    pub budget: ea_protocol::BudgetSnapshot,
    pub(crate) intents: BTreeMap<String, Option<String>>,
    #[serde(skip)]
    pub(crate) skipped: BTreeSet<String>,
    // Only used within a live turn, never a basis for replay after a restart.
    #[serde(skip)]
    failed_display: Option<String>,
    #[serde(skip)]
    missing_read: Option<String>,
    errors: BTreeSet<String>,
    seen: BTreeSet<String>,
    last: String,
    repeats: u32,
    pub segment_progress: bool,
    #[serde(default)]
    pub stale_batches: u32,
}
pub(crate) fn atomic(path: &Path, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid path"))?;
    std::fs::create_dir_all(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    f.write_all(data)?;
    f.as_file().sync_all()?;
    f.persist(path)?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}
pub(crate) fn path(dir: &Path, caller: &str, id: &str) -> std::path::PathBuf {
    dir.join("task-progress")
        .join(digest(&format!("{caller}\0{id}")))
}
impl Progress {
    pub fn recover(
        path: &Path,
        prompt: &str,
        run: &Run,
        history: &[ea_llm::LlmMessage],
    ) -> anyhow::Result<Self> {
        let saved: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        let checksum = blake3::hash(&serde_json::to_vec(history)?).to_hex();
        anyhow::ensure!(
            saved.goal == digest(prompt)
                && saved.state == "returned"
                && saved.intents.is_empty()
                && !saved.blocked()
                && saved.segment_start <= saved.step
                && saved.step < ROUND_GUARD * saved.budget.segment.clamp(1, 4) as usize - 1
                && saved.step - saved.segment_start < ROUND_GUARD - 1
                && saved.stale_batches < 8
                && ((saved.segment_start == 0) == (saved.budget.segment == 1))
                && saved.repeats < 3
                && Some(saved.revision) == run.recovery_revision()
                && checksum.as_str() == saved.history_digest
                && run.restore_usage(&saved.budget),
            "task_needs_review"
        );
        Ok(saved)
    }
    pub fn open(path: &Path, prompt: &str) -> anyhow::Result<Self> {
        let goal = digest(prompt);
        match std::fs::read(path) {
            Ok(raw) => {
                let old: Self = serde_json::from_slice(&raw)?;
                anyhow::ensure!(
                    old.goal == goal && old.intents.is_empty() && old.state == "accepted",
                    "task_needs_review"
                );
                Ok(old)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                goal,
                ..Default::default()
            }),
            Err(e) => Err(e.into()),
        }
    }
    pub fn save(&mut self, path: &Path, run: &Run, state: &str) -> anyhow::Result<()> {
        self.revision += 1;
        self.budget = run.snapshot();
        self.state = state.into();
        atomic(path, &serde_json::to_vec(self)?)
    }
    /// Reserve the entire batch atomically. A duplicate with a known outcome
    /// needs a tool reply for its own call ID, never a second dispatch.
    pub fn begin(
        &mut self,
        calls: &[ToolCallSpec],
    ) -> anyhow::Result<BTreeMap<usize, &'static str>> {
        let mut pending = BTreeSet::new();
        let mut suppressed = BTreeMap::new();
        for (index, call) in calls.iter().enumerate().filter(|(_, c)| effect(&c.name)) {
            let k = key(call);
            let reply = match self.intents.get(&k) {
                Some(None) => anyhow::bail!("unresolved_effect"),
                Some(Some(receipt)) if self.seen.contains(&digest(&format!("{k}{receipt}"))) => {
                    "Duplicate not executed. The earlier identical call returned successfully. This is not fresh evidence. Verify current state with a read-only tool if needed, then continue. Do not repeat the action."
                }
                Some(Some(_)) => {
                    "Duplicate not executed. The earlier identical call returned a failure and may have had side effects. Inspect the current state and correct the cause. Do not replay it."
                }
                None if !pending.insert(k) => {
                    "Duplicate not executed. Refer to the first identical call in this batch for its actual outcome."
                }
                None => continue,
            };
            suppressed.insert(index, reply);
        }
        // Never turn a forbidden mixed computer batch into a single executable call.
        anyhow::ensure!(
            suppressed.is_empty()
                || calls.len() == 1
                || !calls
                    .iter()
                    .any(|c| crate::context::requires_explicit_capability(&c.name)),
            "mixed_computer_batch"
        );
        self.intents.extend(pending.into_iter().map(|k| (k, None)));
        Ok(suppressed)
    }

    // Only for actions proven to have stopped before their first possible write.
    // A real failure with unknown effects must retain its replay fence.
    pub fn deferred(&mut self, c: &ToolCallSpec) {
        let k = key(c);
        if self.intents.get(&k) == Some(&None) {
            self.intents.remove(&k);
            self.skipped.insert(k);
        }
    }
    pub fn observe(
        &mut self,
        c: &ToolCallSpec,
        out: &str,
        failed: bool,
        confirmed_failure: Option<FailureReceipt>,
    ) {
        // Metadata is not execution evidence and cannot extend a run.
        if c.name == "task_state" { return; }
        // A memory policy denial is a definitive no-op. It can be explained
        // conversationally and must not clear an earlier unresolved failure.
        if failed && confirmed_failure == Some(FailureReceipt::MemoryDenied)
            && matches!(c.name.as_str(), "memory_save" | "memory_delete") {
            self.deferred(c);
            return;
        }
        if failed && confirmed_failure == Some(FailureReceipt::BeforeWrite) {
            // Remove the pending reservation in both ledgers. Still record the
            // error below so a rejected patch cannot count as completion.
            self.deferred(c);
        }
        let k = key(c);
        let receipt = digest(out);
        if let Some(item) = self.intents.get_mut(&k)
            && (!failed || confirmed_failure.is_some())
        {
            // Keep failed actions fenced too. This receipt proves a return,
            // never success. The verification ledger retains the failure.
            *item = Some(if failed {
                digest(&format!("failed:{receipt}"))
            } else {
                receipt.clone()
            });
        }
        self.match_file_read(c, failed, confirmed_failure);
        if failed {
            self.errors.insert(c.name.clone());
        } else {
            self.errors.remove(&c.name);
        }
        let evidence = digest(&(k + receipt.as_str()));
        if !failed && self.seen.insert(evidence.clone()) {
            self.segment_progress = true;
        }
        if self.last == evidence {
            self.repeats += 1;
        } else {
            self.last = evidence;
            self.repeats = 1;
        }
    }
    fn match_file_read(
        &mut self,
        call: &ToolCallSpec,
        failed: bool,
        failure: Option<FailureReceipt>,
    ) {
        if call.name == "read_file" {
            self.missing_read = None;
            if failure == Some(FailureReceipt::MissingFile)
                && !self.errors.contains("read_file")
                && let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments)
                && let Some(path) = args["path"].as_str()
            {
                self.missing_read = Some(digest(path));
            }
        } else if !failed
            && matches!(
                call.name.as_str(),
                "office_inspect" | "office_render_preview"
            )
            && let Some(expected) = &self.missing_read
            && let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments)
            && let Some(path) = args["path"].as_str()
            && digest(path) == *expected
        {
            // A successful independent inspection proves the same missing
            // document can now be opened. A write alone is not verification.
            self.errors.remove("read_file");
            self.missing_read = None;
        }
        if call.name == "run_shell" {
            // A later read must never mask an earlier write failure or an
            // ambiguous chain of failed commands. Keep every shell receipt.
            self.failed_display = None;
            if failed
                && failure == Some(FailureReceipt::Returned)
                && !self.errors.contains("run_shell")
                && let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments)
                && let Some(cmd) = args["command"].as_str()
                && let Some(path) = crate::tools::shell_pty::displayed_file(cmd)
            {
                self.failed_display = Some(digest(&path));
            }
        } else if !failed
            && call.name == "read_file"
            && let Some(expected) = &self.failed_display
            && let Ok(args) = serde_json::from_str::<serde_json::Value>(&call.arguments)
            && args["start_line"].is_null()
            && args["end_line"].is_null()
            && let Some(path) = args["path"].as_str()
            && !path.trim_start_matches("./").starts_with("shared/")
            && !path.starts_with("context://")
            && digest(path) == *expected
        {
            self.errors.remove("run_shell");
            self.failed_display = None;
        }
    }

    pub fn correction_hint(&self) -> Option<&'static str> {
        if self.intents.values().any(Option::is_none) {
            return None;
        }
        if self.errors.contains("run_shell") {
            return Some(
                "A shell command failed. Inspect its actual effects. Use a corrected command or a relevant read-only shell check to verify the result before finishing. Do not repeat side effects.",
            );
        }
        if self.missing_read.is_some() {
            return Some(
                "A requested file was missing. Verify its path and re-read it after recovery. For an Office document use office_inspect on that same path.",
            );
        }
        if self.errors.contains("office_edit") {
            return Some(
                "The Office edit was rejected before the output was saved. Fix the invalid parameters using the error details and verify the corrected file before delivery.",
            );
        }
        if self.errors.contains("apply_patch") || self.errors.contains("edit_file") {
            return Some(
                "A file edit was rejected before writing. Inspect the target, resolve the conflict without discarding user changes, and correct the rejected edit before finishing.",
            );
        }
        None
    }

    pub fn new_input(&mut self) {
        // A correction can legitimately require revisiting earlier observations.
        // Preserve all action fences, errors and cumulative budget.
        self.stale_batches = 0;
        self.repeats = 0;
        self.last.clear();
    }

    pub fn evidence_count(&self) -> usize {
        self.seen.len()
    }

    pub fn finish_batch(&mut self, before: usize) {
        self.stale_batches = if self.seen.len() == before {
            self.stale_batches.saturating_add(1)
        } else {
            0
        };
    }

    pub fn blocked(&self) -> bool {
        !self.errors.is_empty() || self.intents.values().any(Option::is_none)
    }
    pub fn repeats(&self) -> u32 {
        self.repeats
    }
}
#[test]
fn durable_intent_is_not_replayed() {
    let d = tempfile::tempdir().unwrap();
    let p = path(d.path(), "user", "msg");
    let mut progress = Progress::open(&p, "goal").unwrap();
    let c = ToolCallSpec {
        id: "1".into(),
        name: "notify_user".into(),
        arguments: r#"{"to":"a","body":"hi"}"#.into(),
    };
    progress.begin(std::slice::from_ref(&c)).unwrap();
    let run = Run::new(ea_llm::Purpose::Main);
    progress.save(&p, &run, "dispatch").unwrap();
    assert!(Progress::open(&p, "goal").is_err());
    assert!(progress.blocked());
    progress.observe(&c, "receipt", false, None);
    assert!(!progress.blocked());
    assert!(
        progress
            .begin(&[ToolCallSpec {
                id: "2".into(),
                arguments: r#"{ "body":"hi","to":"a" }"#.into(),
                ..c
            }])
            .unwrap()
            .contains_key(&0)
    );
    progress.save(&p, &run, "returned").unwrap();
    assert!(Progress::open(&p, "goal").is_err());
    assert!(!std::fs::read_to_string(p).unwrap().contains("body"));
}

#[test]
fn read_only_restart_matches_goal_history_and_revision() {
    let d = tempfile::tempdir().unwrap();
    let p = path(d.path(), "user", "msg");
    let mut progress = Progress::open(&p, "goal").unwrap();
    let history = [ea_llm::LlmMessage::user("goal")];
    progress.history_digest = blake3::hash(&serde_json::to_vec(&history).unwrap())
        .to_hex()
        .to_string();
    let first = Run::new(ea_llm::Purpose::Main);
    first.configure_segments(3);
    progress.step = 41;
    progress.save(&p, &first, "returned").unwrap();
    let run = Run::recovering(
        first.context.run_id,
        progress.revision,
        std::time::Duration::from_secs(10),
    );
    run.configure_segments(2);
    assert!(Progress::recover(&p, "other", &run, &history).is_err());
    assert!(Progress::recover(&p, "goal", &run, &[]).is_err());
    assert!(Progress::recover(&p, "goal", &run, &history).is_ok());
    assert_eq!(run.snapshot().segment_limit, 2);
    assert!(first.advance_segment(3));
    progress.segment_start = 52;
    progress.step = 95;
    progress.save(&p, &first, "returned").unwrap();
    let resume = Run::recovering(
        first.context.run_id,
        progress.revision,
        std::time::Duration::from_secs(10),
    );
    resume.configure_segments(2);
    let recovered = Progress::recover(&p, "goal", &resume, &history).unwrap();
    assert_eq!(recovered.step, 95);
    assert_eq!(resume.snapshot().segment, 2);
    assert!(!resume.advance_segment(3));
    progress.save(&p, &first, "stopped").unwrap();
    assert!(Progress::recover(&p, "goal", &run, &history).is_err());
}

#[test]
fn repeated_inspection_and_deferred_actions_do_not_block_the_task() {
    let mut progress = Progress::default();
    let mut call = ToolCallSpec {
        id: "1".into(),
        name: "office_inspect".into(),
        arguments: "{}".into(),
    };
    for _ in 0..2 {
        progress.begin(std::slice::from_ref(&call)).unwrap();
        progress.observe(&call, "report", false, None);
    }
    call.name = "office_edit".into();
    progress.begin(std::slice::from_ref(&call)).unwrap();
    progress.deferred(&call);
    assert!(!progress.blocked());
    progress.begin(std::slice::from_ref(&call)).unwrap();
    progress.observe(&call, "unknown", true, None);
    assert!(progress.blocked());
    assert!(progress.begin(&[call]).is_err());
}

#[test]
fn confirmed_failure_can_be_corrected_but_never_replayed() {
    let mut p = Progress::default();
    let mut call = ToolCallSpec {
        id: "a".into(),
        name: "run_shell".into(),
        arguments: "{}".into(),
    };
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "nonzero", true, Some(FailureReceipt::Returned));
    assert!(p.blocked());
    assert!(p.begin(std::slice::from_ref(&call)).unwrap()[&0].contains("failure"));
    call.arguments = r#"{"command":"different"}"#.into();
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "ok", false, None);
    assert!(!p.blocked());
    call.arguments = r#"{"command":"uncertain"}"#.into();
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "uncertain", true, None);
    call.arguments = r#"{"command":"unrelated"}"#.into();
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "ok", false, None);
    assert!(p.blocked());
}

#[test]
fn unknown_effect_refuses_whole_batch_without_reserving_siblings() {
    let mut p = Progress::default();
    let call = ToolCallSpec {
        id: "a".into(),
        name: "apply_patch".into(),
        arguments: "{}".into(),
    };
    let other = ToolCallSpec {
        id: "b".into(),
        name: "deliver_file".into(),
        ..call.clone()
    };
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "possibly partial IO", true, None);
    assert!(p.begin(&[other.clone(), call]).is_err());
    assert!(p.blocked());
    assert_eq!(p.intents.len(), 1);
    assert!(!p.intents.contains_key(&key(&other)));
}

#[test]
fn pre_write_rejection_releases_only_the_rejected_intent() {
    let mut p = Progress::default();
    let call = ToolCallSpec {
        id: "a".into(),
        name: "apply_patch".into(),
        arguments: "{}".into(),
    };
    let other = ToolCallSpec {
        id: "b".into(),
        name: "notify_user".into(),
        ..call.clone()
    };
    p.begin(&[call.clone(), other.clone()]).unwrap();
    p.observe(&other, "sent", false, None);
    p.observe(&call, "rejected", true, Some(FailureReceipt::BeforeWrite));
    assert!(p.blocked());
    assert_eq!(p.skipped, BTreeSet::from([key(&call)]));
    p.skipped.clear();
    let suppressed = p.begin(&[other, call.clone(), call.clone()]).unwrap();
    assert!(suppressed[&0].contains("successfully"));
    assert!(!suppressed.contains_key(&1));
    assert!(suppressed[&2].contains("first identical"));
    p.observe(&call, "applied", false, None);
    assert!(!p.blocked());
    assert!(p.begin(&[call]).unwrap().contains_key(&0));
}

#[test]
fn only_equivalent_reads_can_resolve_a_failed_file_display() {
    let shell = |command: &str| ToolCallSpec {
        id: "a".into(),
        name: "run_shell".into(),
        arguments: serde_json::json!({"command": command}).to_string(),
    };
    let verify = ToolCallSpec {
        id: "b".into(),
        name: "read_file".into(),
        arguments: r#"{"path":"note.txt"}"#.into(),
    };
    for cmd in [
        "cat -A other.txt",
        "cat -A a note.txt",
        "cat -A note.txt > out",
        "echo a; cat -A note.txt",
        "cat $(touch x) note.txt",
        "cat -A note.txt\ntrue",
        "python3 note.txt",
        "cat -A shared/note.txt",
    ] {
        let mut p = Progress::default();
        let call = shell(cmd);
        p.begin(std::slice::from_ref(&call)).unwrap();
        p.observe(&call, "exit 1", true, Some(FailureReceipt::Returned));
        p.observe(&verify, "text", false, None);
        assert!(p.blocked(), "{cmd}");
    }
    let mut p = Progress::default();
    let cat = shell("cat -A 'note.txt'");
    p.begin(std::slice::from_ref(&cat)).unwrap();
    p.observe(&cat, "exit 1", true, Some(FailureReceipt::Returned));
    assert!(p.correction_hint().is_some());
    let range = ToolCallSpec {
        arguments: r#"{"path":"note.txt","end_line":1}"#.into(),
        ..verify.clone()
    };
    p.observe(&range, "one line", false, None);
    assert!(p.blocked());
    p.observe(&verify, "text", false, None);
    assert!(!p.blocked());
    assert!(p.correction_hint().is_none());
    assert!(p.begin(&[cat]).unwrap()[&0].contains("failure"));
}

#[test]
fn memory_denial_is_not_an_unknown_effect() {
    let mut p = Progress::default();
    let call = ToolCallSpec { id:"m".into(), name:"memory_save".into(), arguments:"{}".into() };
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call,"locked",true,Some(FailureReceipt::MemoryDenied));
    assert!(!p.blocked());
    assert!(p.intents.is_empty());
    assert_eq!(p.evidence_count(),0);
    let other = ToolCallSpec { id:"n".into(), name:"notify_user".into(), ..call.clone() };
    p.begin(&[call.clone(),other.clone()]).unwrap();
    p.observe(&other,"MEMORY_LOCKED",true,None);
    p.observe(&call,"locked",true,Some(FailureReceipt::MemoryDenied));
    assert!(p.blocked());
    assert!(p.begin(&[other]).is_err());
}

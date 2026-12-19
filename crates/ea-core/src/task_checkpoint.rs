//! One session actor owns a task. A durable intent is a fence even if the
//! process dies between external dispatch and persistence of its receipt.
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
            "read_file"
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
    pub fn begin(&mut self, calls: &[ToolCallSpec]) -> anyhow::Result<()> {
        for c in calls.iter().filter(|c| effect(&c.name)) {
            let k = key(c);
            anyhow::ensure!(!self.intents.contains_key(&k), "duplicate_effect");
            self.intents.insert(k, None);
        }
        Ok(())
    }
    // Only called for actions the executor explicitly skipped before dispatch.
    // A real failure with unknown effects must retain its replay fence.
    pub fn deferred(&mut self, c: &ToolCallSpec) {
        let k = key(c);
        if self.intents.get(&k) == Some(&None) {
            self.intents.remove(&k);
            self.skipped.insert(k);
        }
    }
    pub fn observe(&mut self, c: &ToolCallSpec, out: &str, failed: bool, confirmed_failure: bool) {
        let k = key(c);
        let receipt = digest(out);
        if let Some(item) = self.intents.get_mut(&k)
            && (!failed || confirmed_failure)
        {
            // Keep failed actions fenced too. This receipt proves a return,
            // never success. The verification ledger retains the failure.
            *item = Some(if failed {
                digest(&format!("failed:{receipt}"))
            } else {
                receipt.clone()
            });
        }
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
    progress.observe(&c, "receipt", false, false);
    assert!(!progress.blocked());
    assert!(
        progress
            .begin(&[ToolCallSpec {
                id: "2".into(),
                arguments: r#"{ "body":"hi","to":"a" }"#.into(),
                ..c
            }])
            .is_err()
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
        progress.observe(&call, "report", false, false);
    }
    call.name = "office_edit".into();
    progress.begin(std::slice::from_ref(&call)).unwrap();
    progress.deferred(&call);
    assert!(!progress.blocked());
    progress.begin(std::slice::from_ref(&call)).unwrap();
    progress.observe(&call, "unknown", true, false);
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
    p.observe(&call, "nonzero", true, true);
    assert!(p.blocked());
    assert!(p.begin(std::slice::from_ref(&call)).is_err());
    call.arguments = r#"{"command":"different"}"#.into();
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "ok", false, false);
    assert!(!p.blocked());
    call.arguments = r#"{"command":"uncertain"}"#.into();
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "uncertain", true, false);
    call.arguments = r#"{"command":"unrelated"}"#.into();
    p.begin(std::slice::from_ref(&call)).unwrap();
    p.observe(&call, "ok", false, false);
    assert!(p.blocked());
}

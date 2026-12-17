//! One session actor owns a task. A durable intent is a fence even if the
//! process dies between external dispatch and persistence of its receipt.
use ea_llm::{Run, ToolCallSpec};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

fn digest(s: &str) -> String {
    blake3::hash(s.as_bytes()).to_hex().to_string()
}
fn key(call: &ToolCallSpec) -> String {
    let args = serde_json::from_str::<serde_json::Value>(&call.arguments)
        .map(|mut v| {v.sort_all_objects();v.to_string()})
        .unwrap_or_else(|_| call.arguments.clone());
    digest(&format!("{}\0{}", call.name, args))
}
fn effect(name: &str) -> bool {
    crate::tools::is_mutating_tool(name)
        || !matches!(
            name,
            "read_file"
                | "search_files"
                | "list_files"
                | "memory_search"
                | "web_fetch"
                | "search_tool"
                | "list_directory"
                | "shared_list"
                | "shared_read"
                | "office_preview"
                | "pty_snapshot"
        )
}
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Progress {
    pub revision: u64,
    pub step: usize,
    pub goal: String,
    pub state: String,
    pub budget: ea_protocol::BudgetSnapshot,
    pub(crate) intents: BTreeMap<String, Option<String>>,
    errors: BTreeSet<String>,
    seen: BTreeSet<String>,
    last: String,
    repeats: u32,
    pub segment_progress: bool,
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
    pub fn observe(&mut self, c: &ToolCallSpec, out: &str, failed: bool) {
        let k = key(c);
        let receipt = digest(out);
        if let Some(item) = self.intents.get_mut(&k)
            && !failed
        {
            *item = Some(receipt.clone());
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
    progress.observe(&c, "receipt", false);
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

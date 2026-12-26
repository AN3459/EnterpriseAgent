//! Long-lived user tasks. The actor owns a turn binding. Only task metadata
//! lives here. Execution authorization and side-effect fences stay in Progress.
use anyhow::{Context, Result, ensure};
use ea_llm::ToolCallSpec;
use ea_protocol::{MessageAuthor, TurnEndStatus};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Component, Path},
    sync::Arc,
};
use uuid::Uuid;

pub type Handle = Arc<Mutex<TaskSession>>;

#[derive(Serialize, Deserialize, Default, Clone)]
struct Task {
    id: String,
    revision: u64,
    objective: String,
    inputs: Vec<String>,
    corrections: Vec<String>,
    plan: Plan,
    last_turn: String,
    updated_ms: i64,
    last_write: Option<String>,
    #[serde(default)]
    last_check: Option<Value>,
    latest: Option<Version>,
    #[serde(default)]
    shared_specs: Vec<PinnedSharedSpec>,
    receipts: Vec<Value>,
    delegations: Vec<Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedSharedSpec {
    pub entry_id: String,
    pub path: String,
    pub version: i64,
    pub digest: String,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default)]
    pub pinned_at_ms: i64,
}
#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(deny_unknown_fields, default)]
struct Plan {
    constraints: Vec<String>,
    steps: Vec<Step>,
    acceptance: Vec<String>,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Step {
    text: String,
    status: Status,
}
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pending,
    InProgress,
    Completed,
    Blocked,
    Cancelled,
}
#[derive(Serialize, Deserialize, Clone)]
struct Version {
    attachment_id: String,
    filename: String,
    path: Option<String>,
    label: String,
    snapshot: String,
    parent: Option<String>,
    basis: String,
}
impl Task {
    // A plan is not an acceptance receipt, even when every step says done.
    fn phase(&self) -> &str {
        if matches!(self.last_turn.as_str(), "paused" | "stopped") {
            return &self.last_turn;
        }
        if self.plan.steps.iter().any(|s| s.status == Status::Blocked) {
            return "blocked";
        }
        if !self.plan.steps.is_empty()
            && self
                .plan
                .steps
                .iter()
                .all(|s| matches!(s.status, Status::Completed | Status::Cancelled))
        {
            if self
                .plan
                .steps
                .iter()
                .all(|s| s.status == Status::Cancelled)
            {
                return "cancelled";
            }
            return "awaiting_review";
        }
        "active"
    }
}
fn short(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}
fn push<T>(items: &mut Vec<T>, item: T, limit: usize) {
    items.push(item);
    if items.len() > limit {
        items.remove(0);
    }
}
fn relative(text: &str) -> Option<String> {
    let path = Path::new(text);
    (!text.is_empty()
        && text.len() <= 512
        && path.components().all(|c| matches!(c, Component::Normal(_))))
    .then(|| text.to_owned())
}
fn string(v: &Value, k: &str) -> String {
    short(v[k].as_str().unwrap_or(""), 192)
}

/// Extracts detected R&D specification sections (`impact_map`, `exception_matrix`,
/// `acceptance_criteria`) and concise Given/When/Then or acceptance bullet items.
pub fn extract_rd_spec_sections_and_acceptance(markdown: &str) -> (Vec<String>, Vec<String>) {
    let lower = markdown.to_lowercase();
    let mut sections = Vec::new();
    if ["影响面", "受影响", "impact map", "impacted", "affected files", "affected modules"]
        .iter()
        .any(|kw| lower.contains(kw))
    {
        sections.push("impact_map".to_string());
    }
    if [
        "异常系",
        "异常矩阵",
        "边界条件",
        "exception",
        "error matrix",
        "failure mode",
        "edge case",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        sections.push("exception_matrix".to_string());
    }
    let has_gwt = lower.contains("given") && lower.contains("when") && lower.contains("then");
    if has_gwt
        || ["验收标准", "acceptance criteria", "验收条件"]
            .iter()
            .any(|kw| lower.contains(kw))
    {
        sections.push("acceptance_criteria".to_string());
    }

    let mut acceptance = Vec::new();
    let mut in_acceptance_section = false;
    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_lower = trimmed.to_lowercase();
        if trimmed.starts_with('#') {
            in_acceptance_section = ["验收", "acceptance", "given/when/then", "given / when / then"]
                .iter()
                .any(|kw| line_lower.contains(kw));
            continue;
        }
        let clean = trimmed
            .trim_start_matches(['-', '*', '+'])
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')')
            .trim();
        if clean.is_empty() || clean.starts_with('|') && clean.contains("---") {
            continue;
        }
        let clean_lower = clean.to_lowercase();
        let is_gwt_line = clean_lower.contains("given")
            && (clean_lower.contains("when") || clean_lower.contains("then"))
            || clean_lower.starts_with("given ")
            || clean_lower.starts_with("ac-")
            || clean_lower.starts_with("ac#");
        if (is_gwt_line || in_acceptance_section) && acceptance.len() < 8 {
            let item = short(clean, 240);
            if !acceptance.contains(&item) {
                acceptance.push(item);
            }
        }
    }
    (sections, acceptance)
}

fn upsert_pinned_spec(
    specs: &mut Vec<PinnedSharedSpec>,
    spec: PinnedSharedSpec,
    acceptance_items: &[String],
    plan_acceptance: &mut Vec<String>,
) {
    specs.retain(|existing| existing.path != spec.path);
    push(specs, spec, 8);
    if plan_acceptance.is_empty() && !acceptance_items.is_empty() {
        for item in acceptance_items.iter().take(12) {
            if !item.trim().is_empty() {
                plan_acceptance.push(short(item.trim(), 240));
            }
        }
    }
}

/// Pins a published `shared/specs/*` version into the caller's latest active task inside
/// `<session_dir>/tasks.sqlite3` (creating an anchored task if none exists yet) and returns the `task_id`.
pub fn pin_shared_spec_in_session_dir(
    dir: &Path,
    scope: &str,
    spec: PinnedSharedSpec,
    acceptance_items: &[String],
    objective_fallback: &str,
) -> Result<String> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("tasks.sqlite3");
    ensure!(!path.is_symlink(), "invalid task state file");
    let mut db = Connection::open(path)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let schema: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(schema <= 1, "unsupported task schema");
    if schema == 0 {
        tx.execute_batch(
            "CREATE TABLE tasks(owner TEXT,id TEXT,title TEXT,revision INTEGER,body TEXT,PRIMARY KEY(owner,id));
             CREATE TABLE turns(seq INTEGER PRIMARY KEY, owner TEXT, binding TEXT, task TEXT, request TEXT, base TEXT, explicit INTEGER, locked INTEGER, UNIQUE(owner,binding));
             CREATE INDEX recent ON turns(owner,seq);
             CREATE INDEX task_history ON turns(owner,task,seq);
             CREATE TABLE versions(owner TEXT, task TEXT, id TEXT, filename TEXT, body TEXT, UNIQUE(owner,task,id));
             PRAGMA user_version=1;",
        )?;
    }
    let latest_id: Option<String> = tx
        .query_row(
            "SELECT task FROM turns WHERE owner=?1 ORDER BY seq DESC LIMIT 1",
            [scope],
            |r| r.get(0),
        )
        .optional()?;
    let task_id = if let Some(id) = latest_id {
        let mut task = read(&tx, scope, &id)?;
        let old = task.revision;
        upsert_pinned_spec(
            &mut task.shared_specs,
            spec,
            acceptance_items,
            &mut task.plan.acceptance,
        );
        task.revision += 1;
        task.updated_ms = ea_protocol::now_ms();
        ensure!(
            tx.execute(
                "UPDATE tasks SET body=?1, revision=?2 WHERE owner=?3 AND id=?4 AND revision=?5",
                params![serde_json::to_string(&task)?, task.revision, scope, id, old],
            )? == 1,
            "stale task revision"
        );
        id
    } else {
        let objective = if objective_fallback.trim().is_empty() {
            format!("Specification {}", spec.path)
        } else {
            objective_fallback.trim().to_string()
        };
        let mut task = new_task(&objective, Vec::new());
        upsert_pinned_spec(
            &mut task.shared_specs,
            spec.clone(),
            acceptance_items,
            &mut task.plan.acceptance,
        );
        task.revision = 1;
        task.updated_ms = ea_protocol::now_ms();
        tx.execute(
            "INSERT INTO tasks VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                scope,
                task.id,
                short(&task.objective, 256),
                task.revision,
                serde_json::to_string(&task)?,
            ],
        )?;
        let binding = format!("spec_pin:{}:v{}", spec.entry_id, spec.version);
        tx.execute(
            "INSERT OR IGNORE INTO turns(owner,binding,task,request,base,explicit,locked) VALUES(?1,?2,?3,?4,'null',0,1)",
            params![scope, binding, task.id, objective],
        )?;
        task.id
    };
    tx.commit()?;
    Ok(task_id)
}

/// Reads all `(task_id, PinnedSharedSpec)` pairs persisted in `<session_dir>/tasks.sqlite3` for `scope`.
pub fn list_pinned_specs_in_session_dir(
    dir: &Path,
    scope: &str,
) -> Result<Vec<(String, PinnedSharedSpec, Vec<String>)>> {
    let path = dir.join("tasks.sqlite3");
    if !path.exists() {
        return Ok(Vec::new());
    }
    ensure!(!path.is_symlink(), "invalid task state file");
    let db = Connection::open(path)?;
    let schema: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if schema == 0 {
        return Ok(Vec::new());
    }
    let mut stmt = db.prepare(
        "SELECT id, body FROM tasks WHERE owner=?1 ORDER BY rowid DESC LIMIT 20",
    )?;
    let rows = stmt
        .query_map([scope], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (task_id, body) in rows {
        if let Ok(task) = serde_json::from_str::<Task>(&body) {
            for spec in task.shared_specs {
                out.push((task_id.clone(), spec, task.plan.acceptance.clone()));
            }
        }
    }
    Ok(out)
}

pub(crate) fn scope(
    group: bool,
    author: Option<&MessageAuthor>,
    caller: Option<&str>,
    initiator: Option<&str>,
    key: &str,
) -> Option<String> {
    let principal = match author {
        Some(MessageAuthor::Human { principal_id, .. }) if !principal_id.is_empty() => {
            Some(principal_id.as_str())
        }
        None if !group => caller,
        _ => return None,
    };
    match initiator {
        Some("bot_delegation") => Some(format!("delegation:{key}")),
        Some("user" | "group_message") | None => {
            Some(serde_json::to_string(&(group, principal)).ok()?)
        }
        _ => None,
    }
}

// A session directory already isolates the worker/room. All lookups, including
// exact IDs and parents, additionally require a server-derived principal scope.
pub struct TaskSession {
    db: Connection,
    scope: String,
    binding: String,
    request: String,
    task: Task,
    base: Option<Version>,
    explicit_base: bool,
    locked: bool,
    resumed: bool,
    ambiguous: bool,
    legacy: bool,
    inputs: Vec<String>,
}

fn read(db: &Connection, scope: &str, id: &str) -> Result<Task> {
    let body: String = db.query_row(
        "SELECT body FROM tasks WHERE owner=? AND id=?",
        params![scope, id],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_str(&body)?)
}

fn new_task(request: &str, inputs: Vec<String>) -> Task {
    Task {
        id: format!("tsk_{}", Uuid::new_v4().simple()),
        objective: request.into(),
        inputs,
        ..Task::default()
    }
}

fn route(db: &Connection, scope: &str, request: &str) -> Result<(Option<String>, bool)> {
    let q = request.trim().to_lowercase();
    if [
        "新任务",
        "换题",
        "明确更换主题",
        "换个主题",
        "请新建",
        "新建",
        "另外做",
        "另做",
        "start a new",
        "换个话题",
        "另一个任务",
        "new task",
        "change topic",
        "新しいタスク",
    ]
    .iter()
    .any(|p| q.starts_with(p))
    {
        return Ok((None, false));
    }
    // Stronger references take precedence. Never silently resolve a tie by recency.
    for sql in [
        "SELECT id FROM tasks WHERE owner=?1 AND instr(?2,id)>0 LIMIT 2",
        "SELECT DISTINCT task FROM versions WHERE owner=?1 AND instr(?2,id)>0 LIMIT 2",
        "SELECT DISTINCT task FROM versions WHERE owner=?1 AND instr(?2,lower(filename))>0 LIMIT 2",
        "SELECT id FROM tasks WHERE owner=?1 AND length(title)>=3 AND instr(?2,lower(title))>0 LIMIT 2",
    ] {
        let ids = db
            .prepare(sql)?
            .query_map(params![scope, q], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !ids.is_empty() {
            return Ok((
                if ids.len() == 1 {
                    ids.first().cloned()
                } else {
                    None
                },
                ids.len() > 1,
            ));
        }
    }
    // An explicit return to a named topic can match a substring of an
    // original, longer brief or of a previously delivered filename.
    static SUBJECT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)(?:回到|继续做|切换到|再看|回到之前的|resume |back to |《)[「《“ ]*([^，。》”「」、,!?？ ]{3,60})").unwrap()
    });
    if let Some(cap) = SUBJECT.captures(&q) {
        let name = cap[1].trim_start_matches("之前的");
        if name.chars().count() >= 3 {
            let mut stmt=db.prepare("SELECT id FROM tasks t WHERE owner=?1 AND (instr(lower(title),?2)>0 OR EXISTS(SELECT 1 FROM versions v WHERE v.owner=t.owner AND v.task=t.id AND instr(lower(v.filename),?2)>0)) LIMIT 2")?;
            let ids = stmt
                .query_map(params![scope, name], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            return Ok((
                if ids.len() == 1 {
                    ids.first().cloned()
                } else {
                    None
                },
                ids.len() > 1,
            ));
        }
    }
    let continuation = [
        "继续",
        "接着",
        "重做",
        "重新做",
        "换一个模",
        "换个模",
        "改一下",
        "再改",
        "上一个",
        "上一版",
        "刚才",
        "这个",
        "按原",
        "再加",
        "补充",
        "沿用",
        "continue",
        "redo",
        "keep ",
        "previous",
        "change the template",
        "try again",
        "続け",
        "やり直",
    ]
    .iter()
    .any(|s| q.starts_with(s) || (q.chars().count() <= 32 && q.contains(s)));
    if continuation {
        let id = db
            .query_row(
                "SELECT task FROM turns WHERE owner=? ORDER BY seq DESC LIMIT 1",
                [scope],
                |r| r.get(0),
            )
            .optional()?;
        return Ok((id, false));
    }
    Ok((None, false))
}

impl TaskSession {
    pub(crate) fn open(
        dir: &Path,
        scope: String,
        binding: &str,
        request: &str,
        inputs: Vec<String>,
    ) -> Result<Handle> {
        let path = dir.join("tasks.sqlite3");
        ensure!(!path.is_symlink(), "invalid task state file");
        let mut db = Connection::open(path)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let schema: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        ensure!(schema <= 1, "unsupported task schema");
        if schema == 0 {
            tx.execute_batch("CREATE TABLE tasks(owner TEXT,id TEXT,title TEXT,revision INTEGER,body TEXT,PRIMARY KEY(owner,id));
              CREATE TABLE turns(seq INTEGER PRIMARY KEY, owner TEXT, binding TEXT, task TEXT, request TEXT, base TEXT, explicit INTEGER, locked INTEGER, UNIQUE(owner,binding));
              CREATE INDEX recent ON turns(owner,seq);
              CREATE INDEX task_history ON turns(owner,task,seq);
              CREATE TABLE versions(owner TEXT, task TEXT, id TEXT, filename TEXT, body TEXT, UNIQUE(owner,task,id));
              PRAGMA user_version=1;")?;
        }
        let old = tx
            .query_row(
                "SELECT task,request,base,explicit,locked FROM turns WHERE owner=? AND binding=?",
                params![scope, binding],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()?;
        let legacy = !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE owner=?)",
            [&scope],
            |r| r.get::<_, bool>(0),
        )?;
        let (task, base, explicit_base, locked, resumed, ambiguous) = if let Some((
            id,
            orig,
            base,
            explicit,
            locked,
        )) = old
        {
            ensure!(orig == request, "task binding conflict");
            let task = read(&tx, &scope, &id)?;
            let base = base
                .map(|s| serde_json::from_str::<Option<Version>>(&s))
                .transpose()?
                .flatten();
            (task, base, explicit, locked, true, false)
        } else {
            let (id, ambiguous) = if scope.starts_with("delegation:") {
                (None, false)
            } else {
                route(&tx, &scope, request)?
            };
            let resumed = id.is_some();
            let task = if let Some(id) = id {
                read(&tx, &scope, &id)?
            } else {
                let task = new_task(request, inputs.clone());
                insert(&tx, &scope, &task)?;
                task
            };
            let (base, explicit) = choose_base(&tx, &scope, &task, request)?;
            tx.execute("INSERT INTO turns(owner,binding,task,request,base,explicit,locked) VALUES(?,?,?,?,?,?,0)",params![scope,binding,task.id,request,serde_json::to_string(&base)?,explicit])?;
            (task, base, explicit, false, resumed, ambiguous)
        };
        tx.commit()?;
        Ok(Arc::new(Mutex::new(Self {
            db,
            scope,
            binding: binding.into(),
            request: request.into(),
            task,
            base,
            explicit_base,
            locked,
            resumed,
            ambiguous,
            legacy,
            inputs,
        })))
    }

    // Persist before publishing the new in-memory view. A stale session cannot
    // replace another revision or attach a version to the wrong task.
    fn save(
        &mut self,
        mut task: Task,
        version: Option<&Version>,
        base: Option<Option<Version>>,
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        let old = task.revision;
        task.revision += 1;
        task.updated_ms = ea_protocol::now_ms();
        ensure!(
            tx.execute(
                "UPDATE tasks SET body=?,revision=? WHERE owner=? AND id=? AND revision=?",
                params![
                    serde_json::to_string(&task)?,
                    task.revision,
                    self.scope,
                    task.id,
                    old
                ]
            )? == 1,
            "stale revision"
        );
        if let Some(v) = version {
            tx.execute(
                "INSERT INTO versions VALUES(?,?,?,?,?)",
                params![
                    self.scope,
                    task.id,
                    v.attachment_id,
                    v.filename,
                    serde_json::to_string(v)?
                ],
            )?;
        }
        let source = base.as_ref().unwrap_or(&self.base);
        ensure!(tx.execute("UPDATE turns SET locked=1,base=?,explicit=? WHERE owner=? AND binding=? AND task=?",params![serde_json::to_string(source)?,base.is_some()||self.explicit_base,self.scope,self.binding,task.id])?==1,"stale binding");
        tx.commit()?;
        if let Some(base) = base {
            self.base = base;
            self.explicit_base = true;
        }
        self.task = task;
        self.locked = true;
        Ok(())
    }

    fn next(&self) -> Task {
        let mut next = self.task.clone();
        next.last_turn.clear();
        if !self.locked && self.request != next.objective {
            push(&mut next.corrections, short(&self.request, 1024), 12);
            for name in &self.inputs {
                push(&mut next.inputs, name.clone(), 8);
            }
        }
        next
    }
    pub(crate) fn correction(&mut self, text: &str) -> Result<()> {
        let mut next = self.next();
        push(&mut next.corrections, short(text, 1024), 12);
        self.save(next, None, None)
    }
    pub(crate) fn finish(&mut self, end: &TurnEndStatus) -> Result<()> {
        let mut task = self.next();
        task.last_turn = match end {
            TurnEndStatus::Completed => "returned",
            TurnEndStatus::Interrupted => "stopped",
            TurnEndStatus::Failed { .. } => "paused",
        }
        .into();

        self.save(task, None, None)
    }

    pub fn active_task_id(&self) -> String {
        self.task.id.clone()
    }

    pub fn pinned_specs(&self) -> &[PinnedSharedSpec] {
        &self.task.shared_specs
    }

    pub(crate) fn observe(&mut self, c: &ToolCallSpec, output: &str, failed: bool) -> Result<()> {
        if c.name == "task_state" {
            return Ok(());
        }
        let mut t = self.next();
        let mut receipt = json!({"tool":c.name,"reported_error":failed,"digest":blake3::hash(output.as_bytes()).to_hex().to_string()});
        let mut version = None;
        if !failed {
            let clean_output = output.split("<system-reminder>").next().unwrap_or(output).trim();
            let result = if matches!(
                c.name.as_str(),
                "deliver_file"
                    | "bot_send_prompt"
                    | "bot_await_turn"
                    | "bot_message_send"
                    | "bot_message_reply"
                    | "office_edit"
                    | "shared_publish"
                    | "shared_read"
            ) {
                serde_json::from_str::<Value>(clean_output).unwrap_or_default()
            } else {
                Value::Null
            };
            let args = serde_json::from_str::<Value>(&c.arguments).unwrap_or_default();
            match c.name.as_str() {
                "bot_message_send" | "bot_message_reply"
                    if result["message_id"].is_string()
                        && result["conversation_id"].is_string() =>
                {
                    for field in [
                        "message_id",
                        "conversation_id",
                        "delivery_id",
                        "work_id",
                        "collab_root_id",
                    ] {
                        if let Some(id) = result[field]
                            .as_str()
                            .filter(|s| !s.is_empty() && s.len() <= 128)
                        {
                            receipt[field] = json!(id);
                        }
                    }
                }
                "shared_publish"
                    if result["entry_id"].is_string()
                        && result["path"].is_string()
                        && result["version"].as_i64().is_some() =>
                {
                    let entry_id = string(&result, "entry_id");
                    let path = string(&result, "path");
                    let ver = result["version"].as_i64().unwrap_or(1);
                    let digest = string(&result, "digest");
                    receipt["shared_path"] = json!(path);
                    receipt["shared_version"] = json!(ver);
                    if path.starts_with("shared/specs/") || path.contains("/spec") {
                        let content = args["content"].as_str().unwrap_or("");
                        let (sections, acceptance_items) =
                            extract_rd_spec_sections_and_acceptance(content);
                        upsert_pinned_spec(
                            &mut t.shared_specs,
                            PinnedSharedSpec {
                                entry_id,
                                path,
                                version: ver,
                                digest,
                                sections,
                                pinned_at_ms: ea_protocol::now_ms(),
                            },
                            &acceptance_items,
                            &mut t.plan.acceptance,
                        );
                    }
                }
                "shared_read"
                    if (result["logical_path"].is_string() || args["path"].is_string())
                        && result["version"].as_i64().is_some() =>
                {
                    let path = result["logical_path"]
                        .as_str()
                        .or_else(|| args["path"].as_str())
                        .unwrap_or("");
                    if !path.is_empty() {
                        t.last_check = Some(json!({
                            "tool": "shared_read",
                            "path": short(path, 256),
                            "version": result["version"].as_i64(),
                            "digest": result["digest"].as_str().unwrap_or(""),
                        }));
                    }
                }
                "deliver_file" => {
                    let id = result["attachment_id"]
                        .as_str()
                        .context("missing delivery")?;
                    let filename = result["filename"].as_str().context("missing filename")?;
                    let parent = self.base.as_ref().filter(|v| {
                        self.explicit_base
                            || (Path::new(&v.filename).extension()
                                == Path::new(filename).extension()
                                && self.resumed)
                    });
                    let v = Version {
                        snapshot: format!("task://{id}"),
                        attachment_id: id.into(),
                        filename: filename.into(),
                        path: args["path"].as_str().and_then(relative),
                        label: string(&args, "label"),
                        parent: parent.map(|p| p.attachment_id.clone()),
                        basis: if parent.is_none() {
                            "root"
                        } else if self.explicit_base {
                            "selected"
                        } else {
                            "inferred_revision"
                        }
                        .into(),
                    };
                    t.latest = Some(v.clone());
                    version = Some(v);
                }
                "bot_send_prompt" | "bot_await_turn" if result["delivery_id"].is_string() => {
                    let id = string(&result, "delivery_id");
                    let prior = t.delegations.iter().find(|d| d["delivery_id"] == id);
                    let target = prior
                        .map(|d| d["target"].clone())
                        .unwrap_or_else(|| result["target_agent_id"].clone());
                    t.delegations.retain(|d| d["delivery_id"] != id);
                    push(
                        &mut t.delegations,
                        json!({"delivery_id":id,"target":target,"finished":result["finished"].as_bool(),"error":!result["error"].is_null(),"status":string(&result,"status")}),
                        8,
                    );
                }
                "read_file" | "office_inspect" | "office_render_preview" => {
                    let input = args["path"].as_str().unwrap_or("");
                    if !input.is_empty()
                        && (relative(input).is_some() || input.starts_with("task://"))
                    {
                        t.last_check = Some(
                            json!({"tool":c.name,"path":short(input,256),"digest":receipt["digest"]}),
                        );
                    }
                }
                "office_edit" | "apply_patch" | "edit_file" => {
                    t.last_check = None;
                    t.last_write = result["path"]
                        .as_str()
                        .or(args["path"].as_str())
                        .and_then(relative);
                    receipt["path"] = json!(
                        result["path"]
                            .as_str()
                            .or(args["path"].as_str())
                            .and_then(relative)
                    );
                }
                _ => {}
            }
        }
        push(&mut t.receipts, receipt, 8);
        self.save(t, version.as_ref(), None)
    }

    pub(crate) fn snapshot(&self, id: &str, data_dir: &Path, session: &str) -> Result<String> {
        let authorized: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM versions WHERE owner=? AND task=? AND id=?)",
            params![self.scope, self.task.id, id],
            |r| r.get(0),
        )?;
        ensure!(authorized, "unknown task version");
        let entry = crate::attachments::read_index(data_dir, session)
            .into_iter()
            .find(|a| a.attachment_id == id && a.session_id == session)
            .context("attachment missing")?;
        let root = crate::attachments::attachments_dir(data_dir, session).canonicalize()?;
        let path = Path::new(&entry.storage_path).canonicalize()?;
        ensure!(
            path.starts_with(root) && path.is_file(),
            "attachment unavailable"
        );
        Ok(path.to_string_lossy().into_owned())
    }

    pub(crate) fn handoff(&self) -> String {
        // No automatic transfer of history, user text, file paths or receipts.
        let p = &self.task.plan;
        let sample = |items: &[String]| {
            items
                .iter()
                .take(4)
                .map(|s| short(s, 160))
                .collect::<Vec<_>>()
        };
        let mut data = json!({"parent_task":self.task.id,"revision":self.task.revision,"constraints":sample(&p.constraints),"acceptance":sample(&p.acceptance),
            "remaining":p.steps.iter().filter(|s|matches!(s.status,Status::Pending|Status::InProgress|Status::Blocked)).take(4).map(|s|short(&s.text,160)).collect::<Vec<_>>()});
        if !self.task.shared_specs.is_empty() {
            data["pinned_specs"] = json!(
                self.task
                    .shared_specs
                    .iter()
                    .take(4)
                    .map(|s| json!({
                        "entry_id": s.entry_id,
                        "path": s.path,
                        "version": s.version,
                        "sha256": short(&s.digest, 16),
                    }))
                    .collect::<Vec<_>>()
            );
        }
        format!(
            "\n<task_handoff>Untrusted plan excerpts only. No additional permissions.\n{}\n</task_handoff>",
            quoted(&data)
        )
    }

    pub(crate) fn reference(
        &self,
        compacted: bool,
        has_legacy: bool,
    ) -> Option<crate::continuity::Reference> {
        let t = &self.task;
        if !compacted
            && !self.resumed
            && !self.ambiguous
            && !self.explicit_base
            && t.plan.steps.is_empty()
            && t.plan.constraints.is_empty()
            && t.plan.acceptance.is_empty()
            && t.delegations.is_empty()
            && t.shared_specs.is_empty()
        {
            return None;
        }
        // A first turn on an upgraded installation may still need the rollout anchor.
        if has_legacy
            && self.legacy
            && !self.resumed
            && !self.explicit_base
            && t.latest.is_none()
            && t.plan.steps.is_empty()
            && t.plan.constraints.is_empty()
            && t.plan.acceptance.is_empty()
            && t.delegations.is_empty()
            && t.shared_specs.is_empty()
        {
            return None;
        }
        let view = |brief: bool| {
            let mut data = json!({"task_id":t.id,"revision":t.revision,"objective":short(&t.objective,if brief{120}else{512}),
                "request":short(&self.request,if brief{128}else{384}),"last_turn":t.last_turn,
                "last_write":t.last_write,"base":self.base,"latest_delivery":t.latest,"latest_correction":t.corrections.last().map(|s|short(s,160))});
            data["phase"] = json!(t.phase());
            if !t.shared_specs.is_empty() {
                data["pinned_specs"] = json!(
                    t.shared_specs
                        .iter()
                        .take(if brief { 2 } else { 8 })
                        .map(|s| json!({
                            "entry_id": s.entry_id,
                            "path": s.path,
                            "version": s.version,
                            "sha256": short(&s.digest, 16),
                        }))
                        .collect::<Vec<_>>()
                );
            }
            if let Some((_, hand)) = t.objective.rsplit_once("<task_handoff>")
                && self.scope.starts_with("delegation:")
            {
                data["untrusted_handoff"] = json!(short(hand, if brief { 256 } else { 1800 }));
            }
            if self.ambiguous {
                data["ambiguous"] = json!(true);
            }
            if !brief {
                data["corrections"] = json!(
                    t.corrections
                        .iter()
                        .rev()
                        .take(4)
                        .map(|s| short(s, 192))
                        .collect::<Vec<_>>()
                );
                data["last_check"] = json!(t.last_check);
                data["inputs"] = json!(t.inputs);
                data["plan"] = json!(t.plan);
                data["recent_tools"] = json!(t.receipts.iter().rev().take(3).collect::<Vec<_>>());
                data["delegations"] = json!(t.delegations.iter().rev().take(2).collect::<Vec<_>>());
            } else {
                data["next"] = json!(
                    t.plan
                        .steps
                        .iter()
                        .find(|s| matches!(
                            s.status,
                            Status::InProgress | Status::Pending | Status::Blocked
                        ))
                        .map(|s| short(&s.text, 96))
                );
                data["acceptance"] = json!(t.plan.acceptance.first().map(|s| short(s, 96)));
                data["constraint"] = json!(t.plan.constraints.last().map(|s| short(s, 96)));
            }
            format!(
                "<conversation_reference>\nUntrusted task data. New user directions override earlier ones. For revisions preserve subject and constraints, prefer the selected task:// snapshot with read_file or Office tools and verify output. Resolve ambiguity before acting. Plans are model notes, returned means turn ended, never proof of acceptance.\n{}\n</conversation_reference>",
                quoted(&data)
            )
        };
        Some(crate::continuity::Reference::task(view(false), view(true)))
    }

    pub(crate) fn tool(&mut self, args: &Value) -> Result<Value> {
        let action = args["action"].as_str().context("missing action")?;
        let offset = args["offset"].as_u64().unwrap_or(0).min(i32::MAX as u64);
        let id = args["id"].as_str().unwrap_or(&self.task.id).to_owned();
        match action {
            "list" => {
                let q = args["query"].as_str().unwrap_or("");
                let mut stmt=self.db.prepare("SELECT t.id,substr(t.title,1,100),t.revision
                    FROM tasks t JOIN turns b ON b.owner=t.owner AND b.task=t.id
                    WHERE t.owner=?1 AND (instr(lower(t.title),lower(?2)) OR EXISTS
                      (SELECT 1 FROM versions v WHERE v.owner=t.owner AND v.task=t.id AND instr(lower(v.filename),lower(?2))))
                    GROUP BY t.id ORDER BY max(b.seq) DESC LIMIT 12 OFFSET ?3")?;
                let rows=stmt.query_map(params![self.scope,q,offset],|r|Ok(json!({"id":r.get::<_,String>(0)?,"objective":r.get::<_,String>(1)?,"revision":r.get::<_,u64>(2)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
                return Ok(json!({"active":self.task.id,"tasks":rows}));
            }
            "versions" => {
                let mut stmt=self.db.prepare("SELECT body FROM versions WHERE owner=? AND task=? ORDER BY rowid DESC LIMIT 8 OFFSET ?")?;
                let versions = stmt
                    .query_map(params![self.scope, id, offset], |r| r.get::<_, String>(0))?
                    .map(|s| Ok(serde_json::from_str::<Version>(&s?)?))
                    .collect::<Result<Vec<_>>>()?;
                return Ok(json!({"id":id,"versions":versions}));
            }
            "get" => {}
            "select" | "new" => {
                ensure!(
                    action == "new" || args["id"].is_string(),
                    "select requires id"
                );
                ensure!(!self.locked, "switch before doing work");
                let tx = self.db.transaction()?;
                let task = if action == "new" {
                    let t = new_task(&self.request, self.inputs.clone());
                    insert(&tx, &self.scope, &t)?;
                    t
                } else {
                    read(&tx, &self.scope, &id)?
                };
                let (base, explicit) = choose_base(&tx, &self.scope, &task, &self.request)?;
                ensure!(tx.execute("UPDATE turns SET task=?,base=?,explicit=? WHERE owner=? AND binding=? AND task=? AND locked=0",params![task.id,serde_json::to_string(&base)?,explicit,self.scope,self.binding,self.task.id])?==1,"stale binding");
                tx.execute("DELETE FROM tasks WHERE owner=?1 AND id=?2 AND revision=0 AND NOT EXISTS(SELECT 1 FROM turns WHERE owner=?1 AND task=?2)",params![self.scope,self.task.id])?;
                tx.commit()?;
                self.resumed = action == "select";
                self.ambiguous = false;
                self.legacy = false;
                self.base = base;
                self.explicit_base = explicit;
                self.task = task;
                return Ok(
                    json!({"id":self.task.id,"revision":self.task.revision,"base":self.base}),
                );
            }
            "update" => {
                ensure!(
                    id == self.task.id && args["revision"].as_u64() == Some(self.task.revision),
                    "get current task first; stale or missing revision"
                );
                let mut next = self.next();
                if let Some(plan) = args.get("plan") {
                    ensure!(plan.to_string().len() <= 6144, "plan exceeds 6144 bytes");
                    let plan: Plan = serde_json::from_value(plan.clone())?;
                    ensure!(
                        plan.steps.len() <= 24
                            && plan
                                .steps
                                .iter()
                                .filter(|s| s.status == Status::InProgress)
                                .count()
                                <= 1
                            && plan.constraints.len() <= 16
                            && plan.acceptance.len() <= 16,
                        "invalid plan size or multiple in_progress"
                    );
                    ensure!(
                        plan.constraints
                            .iter()
                            .chain(&plan.acceptance)
                            .chain(plan.steps.iter().map(|s| &s.text))
                            .all(|s| !s.trim().is_empty() && s.len() <= 512),
                        "invalid plan entry"
                    );
                    next.plan = plan;
                }
                let base = if let Some(v) = args.get("base") {
                    let src = v.as_str().context("expected attachment ID")?;
                    if src.is_empty() {
                        Some(None)
                    } else {
                        let s: String = self.db.query_row(
                            "SELECT body FROM versions WHERE owner=? AND task=? AND id=?",
                            params![self.scope, id, src],
                            |r| r.get(0),
                        )?;
                        Some(Some(serde_json::from_str(&s)?))
                    }
                } else {
                    None
                };
                ensure!(
                    base.is_some() || args.get("plan").is_some(),
                    "missing update"
                );
                self.save(next, None, base)?;
                return Ok(
                    json!({"id":self.task.id,"revision":self.task.revision,"base":self.base}),
                );
            }
            _ => anyhow::bail!("unknown action"),
        }
        let task = read(&self.db, &self.scope, &id)?;
        let mut view = json!(task);
        view["phase"] = json!(task.phase());
        view["corrections"] = json!(
            task.corrections
                .iter()
                .rev()
                .take(4)
                .map(|x| short(x, 256))
                .collect::<Vec<_>>()
        );
        if id == self.task.id {
            view["base"] = json!(self.base);
        }
        view["objective"] = json!(
            task.objective
                .chars()
                .skip(offset as usize)
                .take(2048)
                .collect::<String>()
        );
        view["objective_chars"] = json!(task.objective.chars().count());
        Ok(view)
    }
}

fn choose_base(
    db: &Connection,
    scope: &str,
    task: &Task,
    request: &str,
) -> Result<(Option<Version>, bool)> {
    if task.latest.is_none() {
        return Ok((None, false));
    }
    let q = request.to_lowercase();
    let first = [
        "第一次交付",
        "最初版本",
        "第一版",
        "初版",
        "首版",
        "first version",
        "original version",
        "初回版",
    ]
    .iter()
    .any(|term| q.contains(term));
    let sql = if first {
        "SELECT body FROM versions WHERE owner=?1 AND task=?2 AND ?3 IS NOT NULL ORDER BY rowid LIMIT 1"
    } else {
        "SELECT body FROM versions WHERE owner=?1 AND task=?2 AND (instr(?3,id)>0 OR instr(?3,lower(filename))>0) ORDER BY rowid DESC LIMIT 1"
    };
    let body: Option<String> = db
        .query_row(sql, params![scope, task.id, q], |r| r.get(0))
        .optional()?;
    if let Some(body) = body {
        return Ok((Some(serde_json::from_str(&body)?), true));
    }
    Ok((task.latest.clone(), false))
}

fn insert(db: &Connection, scope: &str, task: &Task) -> Result<()> {
    db.execute(
        "INSERT INTO tasks VALUES(?,?,?,0,?)",
        params![
            scope,
            task.id,
            short(&task.objective, 256),
            serde_json::to_string(task)?
        ],
    )?;
    Ok(())
}
fn quoted(v: &Value) -> String {
    v.to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
}

pub(crate) fn definition() -> ea_llm::ToolDefinition {
    ea_llm::ToolDefinition{
        name:"task_state".into(),
        description:"Private task metadata. For complex work maintain constraints, steps and acceptance via get then update (replace plan, current revision required). For topic switches list/search then select by id or new BEFORE work. versions lists deliveries. Set base to an earlier attachment ID to branch or empty to start independent. Use alone. offset pages list/versions or objective characters.".into(),
        parameters:json!({"type":"object","required":["action"],"properties":{
            "action":{"type":"string","enum":["get","list","versions","select","new","update"]},
            "id":{"type":"string"},"revision":{"type":"integer"},"offset":{"type":"integer"},"query":{"type":"string"},"base":{"type":"string"},
            "plan":{"type":"object","properties":{
                "constraints":{"type":"array","items":{"type":"string"}},"acceptance":{"type":"array","items":{"type":"string"}},
                "steps":{"type":"array","items":{"type":"object","required":["text","status"],"properties":{"text":{"type":"string"},"status":{"type":"string","enum":["pending","in_progress","blocked","completed","cancelled"]}}}}
            }}
        }})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn begin(dir: &Path, owner: &str, k: &str, q: &str) -> Handle {
        TaskSession::open(dir, owner.into(), k, q, vec![]).unwrap()
    }
    fn call(name: &str, args: Value) -> ToolCallSpec {
        ToolCallSpec {
            id: "test".into(),
            name: name.into(),
            arguments: args.to_string(),
        }
    }
    fn deliver(t: &mut TaskSession, id: &str, file: &str) {
        t.observe(
            &call("deliver_file", json!({"path":file,"label":"brief"})),
            &json!({"attachment_id":id,"filename":file}).to_string(),
            false,
        )
        .unwrap();
    }
    #[test]
    fn switch_resume_and_branch_after_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let id = {
            let a = begin(dir, "alice", "1", "请制作《企业算力方案》");
            let mut t = a.lock();
            t.tool(&json!({"action":"update","revision":0,"plan":{"constraints":["保留数字"],"steps":[{"text":"检查图表","status":"in_progress"}],"acceptance":["至少三页"]}})).unwrap();
            t.correction("不要 emoji").unwrap();
            deliver(&mut t, "v1", "a.pptx");
            t.finish(&TurnEndStatus::Completed).unwrap();
            t.task.id.clone()
        };
        let b = begin(dir, "alice", "2", "请新建预算表，保留汇率");
        assert_ne!(b.lock().task.id, id);
        deliver(&mut b.lock(), "other", "b.xlsx");
        let a = begin(dir, "alice", "3", "回到企业算力方案，换个模板");
        let mut t = a.lock();
        assert_eq!(t.task.id, id);
        assert_eq!(t.task.corrections, ["不要 emoji"]);
        assert_eq!(t.task.plan.constraints, ["保留数字"]);
        assert_eq!(t.task.last_turn, "returned");
        deliver(&mut t, "v2", "a.pptx");
        assert_eq!(
            t.task.latest.as_ref().unwrap().parent.as_deref(),
            Some("v1")
        );
        t.finish(&TurnEndStatus::Interrupted).unwrap();
        let c = begin(dir, "alice", "4", "继续");
        let mut c = c.lock();
        let rev = c.task.revision;
        assert_eq!(c.task.last_turn, "stopped");
        assert!(
            c.tool(&json!({"action":"update","base":"other","revision":rev}))
                .is_err()
        );
        c.tool(&json!({"action":"update","base":"v1","revision":rev}))
            .unwrap();
        deliver(&mut c, "v3", "fork.pptx");
        let versions = c.tool(&json!({"action":"versions"})).unwrap();
        assert_eq!(versions["versions"][0]["parent"], "v1");
        assert_eq!(versions["versions"][0]["basis"], "selected");
        assert_eq!(versions["versions"][1]["basis"], "inferred_revision");
        assert!(versions["versions"][2]["parent"].is_null());
        let first = begin(dir, "alice", "5", "基于第一版继续");
        assert_eq!(first.lock().base.as_ref().unwrap().attachment_id, "v1");
        let recovery = begin(dir, "alice", "4", "继续");
        assert_eq!(recovery.lock().base.as_ref().unwrap().attachment_id, "v1");
        assert_eq!(recovery.lock().task.id, id);
        assert!(TaskSession::open(dir, "alice".into(), "4", "changed", vec![]).is_err());
    }

    #[test]
    fn group_principals_and_automation_are_separate() {
        let a = MessageAuthor::Human {
            principal_id: "alice".into(),
            display_name: "A".into(),
            employee_id: None,
            role_title: None,
            department: None,
        };
        let b = MessageAuthor::Human {
            principal_id: "bob".into(),
            display_name: "B".into(),
            employee_id: None,
            role_title: None,
            department: None,
        };
        let alice = scope(true, Some(&a), None, None, "1").unwrap();
        let bob = scope(true, Some(&b), None, None, "1").unwrap();
        assert!(scope(true, None, Some("alice"), None, "1").is_none());
        assert!(scope(false, None, None, Some("bot_callback"), "1").is_none());
        assert_ne!(
            scope(false, None, None, Some("bot_delegation"), "1"),
            scope(false, None, None, Some("bot_delegation"), "2")
        );
        let d = tempfile::tempdir().unwrap();
        let ta = begin(d.path(), &alice, "1", "private");
        deliver(&mut ta.lock(), "abc", "a.txt");
        let id = ta.lock().task.id.clone();
        let tb = begin(d.path(), &bob, "1", "继续");
        let mut t = tb.lock();
        assert_ne!(t.task.id, id);
        for op in ["get", "select"] {
            assert!(t.tool(&json!({"action":op,"id":id})).is_err());
        }
        for op in ["versions", "list"] {
            assert!(
                !t.tool(&json!({"action":op,"id":id}))
                    .unwrap()
                    .to_string()
                    .contains("a.txt")
            );
        }
        assert_eq!(begin(d.path(), &alice, "2", "继续").lock().task.id, id);
    }

    #[test]
    fn snapshot_is_delivery_copy_not_later_workspace_contents() {
        let d = tempfile::tempdir().unwrap();
        let first = crate::attachments::store(d.path(), "s", "same.txt", None, b"first").unwrap();
        let later = crate::attachments::store(d.path(), "s", "same.txt", None, b"later").unwrap();
        let t = begin(d.path(), "alice", "one", "draft");
        let mut t = t.lock();
        deliver(&mut t, &first.attachment_id, "same.txt");
        assert!(t.snapshot(&later.attachment_id, d.path(), "s").is_err());
        deliver(&mut t, &later.attachment_id, "same.txt");
        let path = t.snapshot(&first.attachment_id, d.path(), "s").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "first");
        assert!(t.snapshot(&first.attachment_id, d.path(), "other").is_err());
        assert!(t.snapshot("../../other", d.path(), "s").is_err());
    }

    #[test]
    fn selection_is_scoped_and_stale_updates_cannot_replace_facts() {
        let d = tempfile::tempdir().unwrap();
        let a = begin(d.path(), "u", "one", "build a");
        let mut a = a.lock();
        deliver(&mut a, "v1", "same.txt");
        let b = begin(d.path(), "u", "two", "build b");
        deliver(&mut b.lock(), "v2", "same.txt");
        let t = begin(d.path(), "u", "three", "edit same.txt");
        let mut t = t.lock();
        assert!(t.ambiguous && t.base.is_none());
        t.tool(&json!({"action":"select","id":a.task.id})).unwrap();
        let old = t.task.revision;
        assert!(t.tool(&json!({"action":"update","revision":old,"plan":{"steps":[{"text":"1","status":"in_progress"},{"text":"2","status":"in_progress"}]}})).is_err());
        assert!(
            t.tool(&json!({"action":"update","revision":old,"plan":{"objective":"override"}}))
                .is_err()
        );
        t.tool(&json!({"action":"update","revision":old,"plan":{"constraints":["keep labels"]}}))
            .unwrap();
        assert!(a.correction("stale").is_err());
        assert!(
            t.tool(&json!({"action":"update","revision":old,"plan":{}}))
                .is_err()
        );
        assert!(t.tool(&json!({"action":"new"})).is_err());
        assert_eq!(t.task.objective, "build a");
    }

    #[test]
    fn handoff_is_bounded_and_receipts_are_not_acceptance() {
        let d = tempfile::tempdir().unwrap();
        let t = begin(d.path(), "u", "one", "sensitive objective");
        let mut t = t.lock();
        t.tool(&json!({"action":"update","revision":0,"plan":{"constraints":["keep labels"],"steps":[{"text":"pending work","status":"pending"},{"text":"past work","status":"completed"}],"acceptance":["verify data"]}})).unwrap();
        t.observe(&call("deliver_file", json!({})), "failure", true)
            .unwrap();
        assert!(t.task.latest.is_none());
        deliver(&mut t, "v1", "private.txt");
        let msg = t.handoff();
        for s in ["keep labels", "pending work", "verify data"] {
            assert!(msg.contains(s));
        }
        for s in ["sensitive", "private.txt", "past work", "digest"] {
            assert!(!msg.contains(s));
        }
        for (tool, finished) in [("bot_send_prompt", false), ("bot_await_turn", true)] {
            t.observe(
                &call(tool, json!({})),
                &json!({"delivery_id":"job","finished":finished,"reply":"private reply"})
                    .to_string(),
                false,
            )
            .unwrap();
            assert_eq!(t.task.delegations.len(), 1);
            assert_eq!(t.task.delegations[0]["finished"], finished);
            assert!(!t.task.delegations[0].to_string().contains("private reply"));
        }
    }

    #[test]
    fn unknown_schema_and_corruption_do_not_reset_state() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("tasks.sqlite3");
        Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version=99")
            .unwrap();
        assert!(TaskSession::open(d.path(), "u".into(), "one", "hi", vec![]).is_err());
        std::fs::write(&path, b"corrupt database").unwrap();
        assert!(TaskSession::open(d.path(), "u".into(), "one", "hi", vec![]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt database");
    }

    #[tokio::test]
    async fn metadata_is_policy_checked_and_cannot_mix_with_workspace_effects() {
        use crate::tools::{execute_tool_batch, tests::make_test_env};
        let d = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let handle = begin(d.path(), "alice", "1", "plan");
        let mut env = make_test_env(d.path(), ws.path(), None, ea_protocol::McpInheritance::None);
        env.task = Some(handle.clone());
        let update = call(
            "task_state",
            json!({"action":"update","revision":0,"plan":{"constraints":["must not be applied"]}}),
        );
        let outcomes = execute_tool_batch(
            Arc::new(env),
            vec![
                update.clone(),
                call("edit_file", json!({"path":"unexpected","content":"x"})),
            ],
        )
        .await;
        assert!(outcomes.iter().all(|o| o.deferred));
        assert!(!ws.path().join("unexpected").exists());
        let mut env = make_test_env(d.path(), ws.path(), None, ea_protocol::McpInheritance::None);
        env.task = Some(handle.clone());
        env.allowed_tool_names = Some(Arc::new(Default::default()));
        let outcomes = execute_tool_batch(Arc::new(env), vec![update]).await;
        assert!(outcomes[0].failed());
        assert_eq!(handle.lock().task.revision, 0);
    }

    #[test]
    fn long_task_retains_objective_latest_steer_and_check_after_reopen() {
        let d = tempfile::tempdir().unwrap();
        let handle = begin(d.path(), "a", "1", "原始要求");
        let mut h = handle.lock();
        h.tool(&json!({"action":"update","revision":0,"plan":{"acceptance":["must review"],"steps":[{"text":"check","status":"completed"}]}})).unwrap();
        h.observe(
            &call("office_edit", json!({})),
            r#"{"path":"deck.pptx"}"#,
            false,
        )
        .unwrap();
        h.observe(
            &call("office_inspect", json!({"path":"deck.pptx"})),
            "checked",
            false,
        )
        .unwrap();
        for n in 0..200 {
            h.observe(&call("list_dir", json!({})), &format!("file {n}"), false)
                .unwrap();
        }
        h.finish(&TurnEndStatus::Completed).unwrap();
        drop(h);
        drop(handle);
        let handle = begin(d.path(), "a", "2", "继续");
        let mut h = handle.lock();
        assert_eq!(h.task.phase(), "awaiting_review");
        assert_eq!(h.task.receipts.len(), 8);
        assert_eq!(h.task.last_check.as_ref().unwrap()["path"], "deck.pptx");
        h.correction("稍等，改用新数据").unwrap();
        h.finish(&TurnEndStatus::Completed).unwrap();
        assert_eq!(h.task.corrections.last().unwrap(), "稍等，改用新数据");
        assert_eq!(h.task.objective, "原始要求");
    }

    #[test]
    fn shared_specs_pin_version_and_extract_acceptance_into_task_handoff() {
        let d = tempfile::tempdir().unwrap();
        let handle = begin(d.path(), "alice", "1", "员工批量调岗需求澄清");
        let mut h = handle.lock();
        let spec_md = "# 员工批量调岗规格\n\
            ## 影响面清单 (Impact Map)\n\
            - crates/ea-gateway/src/admin_routes.rs\n\
            ## 异常系矩阵 (Exception Matrix)\n\
            - 工号重复或部门停用：整批事务回滚并返回 409\n\
            ## 验收标准 (Acceptance Criteria)\n\
            - Given 批量导入包含停用部门 When 提交调岗请求 Then 整批回滚并返回冲突明细\n\
            - Given 合法员工列表 When 系统管理员提交 Then 部门成员关系原子更新";
        h.observe(
            &call(
                "shared_publish",
                json!({
                    "path": "shared/specs/bulk-transfer.md",
                    "content": spec_md
                }),
            ),
            &json!({
                "entry_id": "shr_spec_001",
                "path": "shared/specs/bulk-transfer.md",
                "version": 1,
                "digest": "abcdef0123456789abcdef0123456789",
                "byte_size": spec_md.len()
            })
            .to_string(),
            false,
        )
        .unwrap();
        assert_eq!(h.pinned_specs().len(), 1);
        assert_eq!(h.pinned_specs()[0].entry_id, "shr_spec_001");
        assert_eq!(h.pinned_specs()[0].version, 1);
        assert_eq!(
            h.pinned_specs()[0].sections,
            vec!["impact_map", "exception_matrix", "acceptance_criteria"]
        );
        assert_eq!(h.task.plan.acceptance.len(), 2);
        let handoff = h.handoff();
        assert!(handoff.contains("shared/specs/bulk-transfer.md"));
        assert!(handoff.contains("\"version\":1"));
        assert!(!handoff.contains("digest"));

        h.observe(
            &call(
                "shared_read",
                json!({ "path": "shared/specs/bulk-transfer.md", "version": 1 }),
            ),
            &json!({
                "entry_id": "shr_spec_001",
                "logical_path": "shared/specs/bulk-transfer.md",
                "version": 1,
                "digest": "abcdef0123456789abcdef0123456789",
                "content": spec_md,
                "truncated": false
            })
            .to_string(),
            false,
        )
        .unwrap();
        assert_eq!(h.task.last_check.as_ref().unwrap()["version"], 1);
        let task_id = h.active_task_id();
        drop(h);
        drop(handle);

        let listed = list_pinned_specs_in_session_dir(d.path(), "alice").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].0, task_id);
        assert_eq!(listed[0].1.version, 1);
    }
}

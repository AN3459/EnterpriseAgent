//! Only the host chooses a repository. Webhook strings are never filesystem paths,
//! remote URLs, shell commands, or Git revision expressions.
use super::*;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

pub(crate) struct Snapshot {
    dir: tempfile::TempDir,
    sha: String,
    pub receipt: Value,
    pub workflow_id: String,
    pub webhook: bool,
}

pub fn mirror_path(data: &Path, dept: &str, repo: &str) -> PathBuf {
    let key = |s: &str| blake3::hash(s.as_bytes()).to_hex().to_string();
    data.join("rd_mirrors").join(key(dept)).join(key(repo))
}

fn git(path: &Path, args: &[&str]) -> anyhow::Result<String> {
    let mut opts = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "fetch.recurseSubmodules=false",
    ];
    opts.extend_from_slice(args);
    run_host_git(path, &opts, None)
}

fn checkout(source: &Path, sha: &str, destination: &Path) -> anyhow::Result<()> {
    // Fetch objects into an independent repo so reviews cannot update a shared
    // index, remove another worktree, inherit remotes or read credentials.
    let src = source
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("repository path"))?;
    git(destination, &["init", "-q"])?;
    git(
        destination,
        &[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            src,
            sha,
        ],
    )?;
    git(destination, &["checkout", "--quiet", "--detach", sha])?;
    anyhow::ensure!(
        git(destination, &["rev-parse", "HEAD"])? == sha,
        "commit_sha_mismatch"
    );
    Ok(())
}

impl Snapshot {
    pub async fn mount(
        &self,
        state: &GatewayState,
        meta: &mut ea_protocol::SessionMeta,
        job: &str,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            meta.project_id.is_none()
                && meta.source_repo_cwd.is_none()
                && meta.workspace_kind == Some(WorkspaceKind::ManagedGitRepo)
                && meta.session_id.starts_with("wfs_rd_"),
            "isolated managed gate workspace required"
        );
        let (src, dst, sha) = (
            self.dir.path().to_owned(),
            meta.cwd.clone(),
            self.sha.clone(),
        );
        tokio::task::spawn_blocking(move || checkout(&src, &sha, &dst)).await??;
        meta.baseline_sha = Some(self.sha.clone());
        meta.task_branch = None;
        let mut conn = state.workflows.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n=tx.execute("INSERT INTO rd_gate_sessions(session_id,workflow_run_id,target_sha,job_code)
            SELECT ?1,p.workflow_run_id,?2,?3 FROM rd_pipeline_runs p JOIN workflow_runs w USING(workflow_run_id)
            JOIN department_bots b ON b.department_id=p.department_id AND b.agent_id=?5 AND b.status='active'
            JOIN department_members m ON m.department_id=p.department_id AND m.principal_id=p.requester_id AND m.status='active'
            WHERE p.workflow_run_id=?4 AND p.verdict='running' AND w.state='running' AND p.requester_id=?6
              AND p.department_id=?7 AND b.workspace_policy='isolated'",
            params![meta.session_id,self.sha,job,self.workflow_id,meta.agent_id,meta.caller_id,meta.department_id])?;
        anyhow::ensure!(n == 1, "stale or unauthorized review");
        tx.execute(
            "UPDATE session_workspace_meta SET baseline_sha=?,task_branch=NULL WHERE session_id=?",
            params![self.sha, meta.session_id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn prepare(
    source: PathBuf,
    mirror: bool,
    target: String,
    base: Option<String>,
) -> anyhow::Result<(tempfile::TempDir, String, String, usize)> {
    let valid = |s: &str| (7..=40).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit());
    anyhow::ensure!(target == "HEAD" || valid(&target), "invalid target");
    anyhow::ensure!(
        source.is_dir() && dunce::canonicalize(&source)? == source,
        "untrusted source"
    );
    if !mirror {
        anyhow::ensure!(
            source.join(".git").symlink_metadata()?.is_dir(),
            "untrusted git metadata"
        );
    }
    let resolve = || {
        git(
            &source,
            &["rev-parse", "--verify", &format!("{target}^{{commit}}")],
        )
    };
    let sha = match resolve() {
        Ok(sha) => sha,
        Err(_) if mirror => {
            // Only operator-provisioned mirrors may fetch from their configured origin.
            git(
                &source,
                &[
                    "-c",
                    "http.lowSpeedLimit=1",
                    "-c",
                    "http.lowSpeedTime=10",
                    "fetch",
                    "--no-tags",
                    "origin",
                ],
            )?;
            resolve()?
        }
        Err(e) => return Err(e),
    };
    anyhow::ensure!(sha.len() == 40 && valid(&sha), "invalid commit");
    let dir = tempfile::tempdir()?;
    checkout(&source, &sha, dir.path())?;
    let range = if let Some(base) = base.filter(|s| !s.is_empty() && !s.bytes().all(|b| b == b'0'))
    {
        anyhow::ensure!(valid(&base), "invalid base");
        let merge_base = git(&source, &["merge-base", &base, &sha])?;
        vec![merge_base, sha.clone()]
    } else {
        vec![sha.clone()]
    };
    let diff = |opts: &[&str]| {
        let mut cmd = vec![
            "diff-tree",
            "-r",
            "-m",
            "--root",
            "--no-commit-id",
            "--no-ext-diff",
            "--no-textconv",
        ];
        cmd.extend_from_slice(opts);
        cmd.extend(range.iter().map(String::as_str));
        cmd.push("--");
        git(dir.path(), &cmd)
    };
    let patch = diff(&["--no-color", "-U0", "-p"])?;
    let leaks = patch
        .lines()
        .filter_map(|s| s.strip_prefix('+'))
        .filter(|s| {
            !s.starts_with("++ b/")
                && crate::bot_conversations::scan_artifact_for_secrets(s.as_bytes()).is_some()
        })
        .count();
    let stat = diff(&["--stat=100,70,32"])?;
    Ok((dir, sha, stat, leaks))
}

// An advisory alone does not prove reachability. Count exact direct runtime
// dependencies, leaving speculative or dev-only findings for the reviewer.
fn runtime_dependency(root: &Path, f: &ea_core::vuln_scan::VulnerabilityFinding) -> bool {
    if f.ecosystem != "npm" || !f.severity.eq_ignore_ascii_case("critical") {
        return false;
    }
    let path = root.join(&f.manifest).with_file_name("package.json");
    if path.is_symlink() {
        return false;
    }
    let Some(v) = std::fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok())
    else {
        return false;
    };
    v["dependencies"][&f.package].as_str() == Some(f.installed_version.as_str())
}

async fn run_deterministic_rd_pregate(
    state: &GatewayState,
    workflow_id: &str,
    dept: &str,
    requester: &str,
    args: &Value,
    webhook: bool,
) -> anyhow::Result<Snapshot> {
    let repo = args["repo"].as_str().unwrap_or("");
    let target = args["target_commit_sha"].as_str().unwrap_or("").to_owned();
    let base = args["base_sha"].as_str().map(str::to_owned);
    let sid = args["source_session"].as_str();
    let source = if let Some(sid) = sid {
        let meta = state
            .session_store
            .get(sid)?
            .ok_or_else(|| anyhow::anyhow!("missing source"))?;
        let actor = state.agent_store.resolve_principal(requester);
        anyhow::ensure!(
            !webhook
                && meta.department_id.as_deref() == Some(dept)
                && meta.project_id.is_none()
                && meta.workspace_kind == Some(WorkspaceKind::ManagedGitRepo)
                && state.can_read_session(&actor, &meta)
                && crate::workspace_resolver::WorkspaceResolver(state).check(&meta),
            "invalid source session"
        );
        meta.cwd
    } else {
        mirror_path(&dunce::canonicalize(&state.data_dir)?, dept, repo)
    };
    let mirror = sid.is_none();
    let (dir, sha, stat, leaks) =
        tokio::task::spawn_blocking(move || prepare(source, mirror, target, base)).await??;
    let root = dir.path().to_owned();
    let runtime = tokio::runtime::Handle::current();
    let scan = tokio::task::spawn_blocking(move || {
        runtime.block_on(ea_core::vuln_scan::scan_workspace_oss_vulnerabilities(
            &root, None, true,
        ))
    })
    .await??;
    let critical = scan
        .findings
        .iter()
        .filter(|f| runtime_dependency(dir.path(), f))
        .count();
    let receipt = json!({"head_commit":sha,"secret_findings":leaks,"reachable_vulns":critical,
        "dependencies_checked":scan.dependencies_checked,"advisory_count":scan.findings.len(),
        "offline":true,"diff_stat":stat.chars().take(1800).collect::<String>()});
    Ok(Snapshot {
        dir,
        sha,
        receipt,
        workflow_id: workflow_id.into(),
        webhook,
    })
}

pub(crate) async fn preflight(
    state: &GatewayState,
    wf: &str,
    dept: &str,
    requester: &str,
    args: &Value,
    cancel: &CancellationToken,
) -> anyhow::Result<Option<Snapshot>> {
    let (webhook,short): (bool,bool)=state.workflows.conn.lock().query_row(
        "SELECT EXISTS(SELECT 1 FROM rd_webhook_deliveries d WHERE d.pipeline_id=p.pipeline_id),
            COALESCE(c.pregate_short_circuit,1)
         FROM rd_pipeline_runs p LEFT JOIN rd_webhook_configs c USING(department_id)
         WHERE p.workflow_run_id=? AND p.department_id=? AND p.requester_id=? AND p.verdict='running'
         AND p.repo=? AND p.target_commit_sha=?",
        params![wf,dept,requester,args["repo"].as_str(),args["target_commit_sha"].as_str()],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let started = std::time::Instant::now();
    let result = tokio::select! {
        _=cancel.cancelled()=>return Ok(None),
        res=run_deterministic_rd_pregate(state,wf,dept,requester,args,webhook)=>res
    };
    let (receipt, reason, verdict) = match &result {
        Ok(s) if short && s.receipt["secret_findings"] != 0 => {
            (s.receipt.clone(), "secret_detected", "changes_requested")
        }
        Ok(s) if s.receipt["reachable_vulns"] != 0 => (
            s.receipt.clone(),
            "critical_dependency",
            "changes_requested",
        ),
        Ok(s) => (s.receipt.clone(), "", "running"),
        Err(_) => (json!({}), "missing_target_commit", "needs_review"),
    };
    let mut conn = state.workflows.conn.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if tx.execute("UPDATE rd_pipeline_runs SET verdict=?,updated_at_ms=? WHERE workflow_run_id=? AND verdict='running'",
        params![verdict,now_ms(),wf])?!=1 {return Ok(None)}
    let ok = reason.is_empty();
    let evidence = json!({"verified":ok,"reason":reason,"raw_signals":receipt});
    tx.execute("INSERT INTO workflow_step_ledger(workflow_run_id,step_key,job_code,agent_id,input_digest,output_json,status,verified,evidence_json,tokens_used,duration_ms,recorded_at_ms)
        VALUES (?,'pregate:host:offline:0','pregate','host',?,?,?,?,?,0,?,?)",
        params![wf,blake3::hash(args.to_string().as_bytes()).to_hex().to_string(),receipt.to_string(),
            if ok{"completed"}else{"needs_review"},ok,evidence.to_string(),started.elapsed().as_millis() as i64,now_ms()])?;
    if !ok {
        tx.execute("UPDATE workflow_runs SET state='needs_review',current_phase='pregate',result_json=?,updated_at_ms=? WHERE workflow_run_id=? AND state='running'",
            params![json!({"verdict":verdict,"reason":reason}).to_string(),now_ms(),wf])?;
    }
    tx.commit()?;
    Ok(result.ok().filter(|_| ok))
}

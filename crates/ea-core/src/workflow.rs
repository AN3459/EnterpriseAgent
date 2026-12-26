//! Rhai-scripted dynamic workflow runner powered by `xai-workflow`.
//! Provides deterministic, budgeted multi-step automation with explicit scratch storage and JSONL journals.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use xai_workflow::{Journal, WorkflowHostRequest, WorkflowRunParams, run_workflow};
pub use xai_workflow::{
    AgentOpts, AgentResult, BudgetState, HostError, ValidationReport, WorkflowOutcome,
    validate_script,
};

/// Asynchronous gateway host bridge injected into `run_enterprise_workflow_with_host`.
#[async_trait::async_trait]
pub trait WorkflowHost: Send + Sync {
    fn parallelism(&self) -> usize { 1 }
    async fn spawn_agent(&self, seq:u64, opts: AgentOpts) -> Result<AgentResult, HostError>;
    async fn render_template(&self, name: &str, _vars: serde_json::Value) -> Result<String, HostError> {
        Err(HostError::Unsupported(format!("template `{name}` not registered")))
    }
    async fn git_diff_since(&self, commit: &str) -> Result<String, HostError> {
        Err(HostError::Unsupported(format!("git_diff_since `{commit}` unsupported on this host")))
    }
    async fn on_phase(&self, _title: &str, _replayed: bool) {}
    async fn on_log(&self, _message: &str, _replayed: bool) {}
}

/// Result of running a Rhai workflow script in EnterpriseAgent.
#[derive(Debug)]
pub struct EnterpriseWorkflowExecution {
    pub outcome: WorkflowOutcome,
    pub phases: Vec<String>,
    pub logs: Vec<String>,
}

/// Executes a Rhai workflow script with an explicit scratch directory, optional JSONL journal path,
/// and agent-call budget cap.
pub async fn run_enterprise_workflow(
    script: &str,
    args: serde_json::Value,
    scratch_dir: PathBuf,
    journal_path: Option<PathBuf>,
    max_agent_calls: u64,
    cancel: CancellationToken,
) -> anyhow::Result<EnterpriseWorkflowExecution> {
    run_enterprise_workflow_with_host(
        script,
        args,
        scratch_dir,
        journal_path,
        max_agent_calls,
        cancel,
        None,
    )
    .await
}

/// Executes a Rhai workflow script with an optional Gateway-supplied `WorkflowHost`.
pub async fn run_enterprise_workflow_with_host(
    script: &str,
    args: serde_json::Value,
    scratch_dir: PathBuf,
    journal_path: Option<PathBuf>,
    max_agent_calls: u64,
    cancel: CancellationToken,
    host: Option<Arc<dyn WorkflowHost>>,
) -> anyhow::Result<EnterpriseWorkflowExecution> {
    let script_owned = script.to_string();
    let args_for_validate = args.clone();
    let (val_tx, val_rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("ea-rhai-validate".to_string())
        .spawn(move || {
            let res = validate_script(&script_owned, Some(args_for_validate));
            let _ = val_tx.send(res);
        })?;
    val_rx
        .await
        .map_err(|_| anyhow::anyhow!("workflow validation thread exited unexpectedly"))?
        .map_err(|e| anyhow::anyhow!("workflow validation failed: {e}"))?;
    std::fs::create_dir_all(&scratch_dir)?;

    let journal = match journal_path {
        Some(path) if path.exists() => Journal::load(path)?,
        other => Journal::new(other),
    };

    let (host_tx, mut host_rx) = mpsc::unbounded_channel::<WorkflowHostRequest>();
    let scratch_for_host = scratch_dir.clone();
    let stop = cancel.clone();
    let host_handle = tokio::spawn(async move {
        let limit = host.as_ref().map_or(1, |h| h.parallelism().clamp(1, 4));
        let workflow_parallel_semaphore = Arc::new(tokio::sync::Semaphore::new(limit));
        let mut workers = tokio::task::JoinSet::new();
        let mut reserved: u64 = 0;
        let mut spent: u64 = 0;
        let mut phases = Vec::new();
        let mut logs = Vec::new();
        while let Some(req) = host_rx.recv().await {
            match req {
                WorkflowHostRequest::ReserveAgentCalls { count, reply } => {
                    if spent.saturating_add(reserved).saturating_add(count) > max_agent_calls {
                        let _ = reply.send(Err(HostError::AgentCallQuotaExceeded {
                            requested: count,
                            maximum: max_agent_calls,
                        }));
                    } else {
                        reserved = reserved.saturating_add(count);
                        let _ = reply.send(Ok(()));
                    }
                }
                WorkflowHostRequest::ReleaseAgentCalls { count, reply } => {
                    reserved = reserved.saturating_sub(count);
                    let _ = reply.send(Ok(()));
                }
                WorkflowHostRequest::BudgetQuery { reply } => {
                    let remaining = Some(max_agent_calls.saturating_sub(spent + reserved));
                    let _ = reply.send(Ok(BudgetState {
                        total: Some(max_agent_calls),
                        spent,
                        reserved,
                        remaining,
                    }));
                }
                WorkflowHostRequest::Phase { title, replayed } => {
                    if let Some(h) = &host {
                        h.on_phase(&title, replayed).await;
                    }
                    phases.push(title);
                }
                WorkflowHostRequest::Log { message, replayed } => {
                    if let Some(h) = &host {
                        h.on_log(&message, replayed).await;
                    }
                    logs.push(message);
                }
                WorkflowHostRequest::Telemetry { .. } => {}
                WorkflowHostRequest::WriteScratchFile {
                    name,
                    content,
                    reply,
                } => {
                    let safe_name = name.replace(['/', '\\', '\0'], "_");
                    let path = scratch_for_host.join(&safe_name);
                    match std::fs::write(&path, &content) {
                        Ok(()) => {
                            let _ = reply.send(Ok(path.to_string_lossy().to_string()));
                        }
                        Err(e) => {
                            let _ = reply.send(Err(HostError::Failed(e.to_string())));
                        }
                    }
                }
                WorkflowHostRequest::ReadScratchFile { name, reply } => {
                    let safe_name = name.replace(['/', '\\', '\0'], "_");
                    let path = scratch_for_host.join(&safe_name);
                    match std::fs::read_to_string(&path) {
                        Ok(text) => {
                            let _ = reply.send(Ok(text));
                        }
                        Err(e) => {
                            let _ = reply.send(Err(HostError::Failed(e.to_string())));
                        }
                    }
                }
                WorkflowHostRequest::SpawnAgent { seq, opts, reply } => {
                    if spent >= max_agent_calls {
                        reserved = reserved.saturating_sub(1);
                        let _ = reply.send(Err(HostError::BudgetExceeded));
                        continue;
                    }
                    spent = spent.saturating_add(1);
                    reserved = reserved.saturating_sub(1);
                    if let Some(h) = &host {
                        let host = h.clone();
                        // Reserve in submission order. Only independent journal slots can overlap.
                        let permit = tokio::select! {
                            biased;
                            _=stop.cancelled()=>{let _=reply.send(Err(HostError::Cancelled));continue},
                            permit=workflow_parallel_semaphore.clone().acquire_owned()=>permit.expect("workflow semaphore stays open"),
                        };
                        while workers.try_join_next().is_some() {}
                        workers.spawn(async move {
                            let _permit = permit;
                            let _ = reply.send(host.spawn_agent(seq, opts).await);
                        });
                    } else {
                        let _ = reply.send(Err(HostError::Unsupported(format!(
                            "inline subagent spawn `{}` requires gateway session host",
                            opts.label.unwrap_or_else(|| "unnamed".to_string())
                        ))));
                    }
                }
                WorkflowHostRequest::RenderTemplate { name, vars, reply } => {
                    if let Some(h) = &host {
                        let res = h.render_template(&name, vars).await;
                        let _ = reply.send(res);
                    } else {
                        let _ = reply.send(Err(HostError::Unsupported(format!(
                            "template `{name}` not registered"
                        ))));
                    }
                }
                WorkflowHostRequest::GitDiffSince { commit, reply } => {
                    if let Some(h) = &host {
                        let res = h.git_diff_since(&commit).await;
                        let _ = reply.send(res);
                    } else {
                        let _ = reply.send(Err(HostError::Unsupported(format!(
                            "git_diff_since `{commit}` requires gateway host"
                        ))));
                    }
                }
            }
        }
        while workers.join_next().await.is_some() {}
        (phases, logs)
    });

    let params = WorkflowRunParams {
        script: script.to_string(),
        args,
        journal,
        host_tx,
        cancel,
        max_ops: WorkflowRunParams::DEFAULT_MAX_OPS,
    };
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("ea-rhai-workflow".to_string())
        .spawn(move || {
            let outcome = run_workflow(params);
            let _ = done_tx.send(outcome);
        })?;
    let outcome = done_rx
        .await
        .map_err(|_| anyhow::anyhow!("workflow thread exited without returning outcome"))?;
    let (phases, logs) = host_handle.await.unwrap_or_default();

    Ok(EnterpriseWorkflowExecution {
        outcome,
        phases,
        logs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn executes_rhai_workflow_with_scratch_files_and_journal() {
        let dir = tempfile::tempdir().unwrap();
        let script = r#"
            let meta = #{ name: "enterprise-demo", description: "Enterprise workflow smoke" };
            phase("prepare");
            log("starting enterprise workflow");
            let p = write_scratch_file("report.txt", "quarterly ok");
            let body = read_scratch_file("report.txt");
            complete(#{ path: p, body: body, sum: args.a + args.b });
        "#;
        let exec = run_enterprise_workflow(
            script,
            serde_json::json!({ "a": 19, "b": 23 }),
            dir.path().join("scratch"),
            Some(dir.path().join("journal.jsonl")),
            8,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(exec.phases, vec!["prepare"]);
        assert_eq!(exec.logs, vec!["starting enterprise workflow"]);
        match exec.outcome {
            WorkflowOutcome::Completed { result: val } => {
                assert_eq!(val["body"], "quarterly ok");
                assert_eq!(val["sum"], 42);
            }
            other => panic!("expected Completed, got {other:?}"),
        }
    }

    #[test]
    fn renders_mermaid_diagram_to_valid_png_pure_rust() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("arch.png");
        let (w, h) = crate::office::render::render_mermaid_to_png(
            "flowchart LR\n  Client --> Gateway --> Daemon",
            &out,
            false,
        )
        .unwrap();
        assert!(w > 0 && h > 0);
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}

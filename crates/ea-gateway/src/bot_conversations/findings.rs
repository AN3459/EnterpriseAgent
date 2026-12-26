//! Shared defect receipts have no thread, delivery, or model wake.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Finding {
    repo: String,
    file_path: String,
    symptom_digest: String,
    target_commit_sha: String,
    tool_digest: String,
}

fn insert(
    tx: &Connection,
    dept: &str,
    caller: &str,
    f: &Finding,
) -> Result<(String, bool), BotRouterError> {
    let path = |s: &str| {
        s.len() <= 512
            && s.split('/').all(|part| {
                !matches!(part, "" | "." | "..")
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_ .".contains(&c))
            })
    };
    let digest = |s: &str| s.bytes().all(|c| c.is_ascii_hexdigit());
    if !path(&f.repo)
        || !path(&f.file_path)
        || f.repo.split('/').count() != 2
        || !matches!(f.target_commit_sha.len(), 40 | 64)
        || !digest(&f.target_commit_sha)
        || ![&f.symptom_digest, &f.tool_digest]
            .iter()
            .all(|s| s.len() == 64 && digest(s))
    {
        return Err(BotRouterError::AttachmentError("invalid_finding".into()));
    }
    let id = format!("finding_{}", Uuid::new_v4().simple());
    let inserted = tx
        .execute(
            "INSERT INTO shared_findings VALUES(?,?,?,?,lower(?),lower(?),lower(?),?,?)
       ON CONFLICT(department_id,repo,file_path,symptom_digest) DO NOTHING",
            params![
                id,
                dept,
                f.repo,
                f.file_path,
                f.symptom_digest,
                f.target_commit_sha,
                f.tool_digest,
                caller,
                now_ms()
            ],
        )
        .map_err(storage)?;
    let key=tx.query_row("SELECT finding_id FROM shared_findings WHERE department_id=? AND repo=? AND file_path=? AND symptom_digest=lower(?)",
        params![dept,f.repo,f.file_path,f.symptom_digest],|r|r.get(0)).map_err(storage)?;
    Ok((key, inserted == 0))
}

pub(super) async fn report(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(dept): AxumPath<String>,
    Json(f): Json<Finding>,
) -> Result<Json<Value>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let mut db = state.departments.database();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| hidden())?;
    // A caller can reference only their own department-scoped machine receipts.
    let ok:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM departments d JOIN department_members m ON d.id=m.department_id
        JOIN task_runs t ON t.requester_id=m.principal_id AND t.department_id=d.id, json_each(t.result_json,'$.tools') tool
        WHERE d.id=? AND m.principal_id=? AND d.status='active' AND m.status='active' AND t.project_id IS NULL
        AND json_extract(t.result_json,'$.verification.engineering.head_commit')=?
        AND json_extract(tool.value,'$.output_digest')=?)",params![dept,actor.id,f.target_commit_sha,f.tool_digest],|r|r.get(0)).map_err(|_|hidden())?;
    if !ok {
        return Err(hidden());
    }
    let (id, deduplicated) = insert(&tx, &dept, &actor.id, &f).map_err(map_bot_err)?;
    tx.commit().map_err(|_| hidden())?;
    Ok(Json(json!({"finding_id":id,"deduplicated":deduplicated})))
}

pub(super) fn from_tool(
    tx: &Connection,
    req: &BotMessageSendRequest,
    dept: &str,
    actor: &str,
    mut payload: Value,
    owner: &str,
) -> Result<BotMessageSendResult, BotRouterError> {
    let denied = || BotRouterError::Unauthorized("invalid_finding_receipt".into());
    let run = ea_llm::Run::current().ok_or_else(denied)?;
    if payload.as_object_mut().and_then(|map| map.remove("kind")) != Some(json!("finding")) {
        return Err(denied());
    }
    let id = run.context.run_id.to_string();
    let (repo,sha): (String,String)=tx.query_row("SELECT p.repo,s.target_sha FROM task_runs t JOIN queue_entries q USING(run_id)
        JOIN collab_work_runs c USING(run_id) JOIN collab_work_items w USING(work_id) JOIN collab_roots r USING(root_id)
        JOIN rd_gate_sessions s ON s.session_id=t.session_id JOIN rd_pipeline_runs p ON p.workflow_run_id=s.workflow_run_id
        WHERE t.run_id=?1 AND t.session_id=?2 AND t.agent_id=?3 AND t.department_id=?4 AND t.requester_id=?5
        AND q.lease_owner=?6 AND q.lease_until>?7 AND t.deadline>?7 AND t.state='running' AND r.state='active'
        AND t.project_id IS NULL AND r.revision=c.root_revision AND r.deadline_ms>?7
        AND c.role='executor' AND w.active_run_id=t.run_id AND w.owner_epoch=c.owner_epoch
        AND p.department_id=t.department_id AND p.target_commit_sha=s.target_sha AND p.verdict='running'",
        params![id,req.sender_session_id,req.sender_agent_id,dept,actor,owner,now_ms()],|r|Ok((r.get(0)?,r.get(1)?)))
        .optional().map_err(storage)?.ok_or_else(denied)?;
    // The model sees tool output, not the host's BLAKE3 receipt. Bind omitted
    // fields to the current gate and the most recent local evidence.
    let evidence = run.evidence();
    let map = payload.as_object_mut().ok_or_else(denied)?;
    let receipt = evidence
        .tools
        .iter()
        .rev()
        .find(|t| {
            matches!(
                t.tool.as_str(),
                "read_file" | "search_files" | "run_shell" | "scan_oss_vulnerabilities"
            ) && map
                .get("tool_digest")
                .is_none_or(|digest| digest == &t.output_digest)
        })
        .ok_or_else(denied)?;
    map.entry("tool_digest")
        .or_insert(json!(receipt.output_digest));
    map.entry("repo").or_insert(json!(repo));
    map.entry("target_commit_sha").or_insert(json!(sha));
    if let Some(symptom) = map.remove("symptom") {
        let text = symptom
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 1024)
            .ok_or_else(denied)?;
        if map
            .insert(
                "symptom_digest".into(),
                json!(blake3::hash(text.as_bytes()).to_hex().to_string()),
            )
            .is_some()
        {
            return Err(denied());
        }
    }
    let f: Finding = serde_json::from_value(payload).map_err(|_| denied())?;
    if f.repo != repo || f.target_commit_sha != sha {
        return Err(denied());
    }
    let (key, deduplicated) = insert(tx, dept, actor, &f)?;
    Ok(BotMessageSendResult {
        collab_root_id: None,
        work_id: None,
        destination_kind: Some("finding".into()),
        conversation_id: String::new(),
        message_id: key,
        seq: 0,
        delivery_id: String::new(),
        target_agent_id: String::new(),
        target_job_code: String::new(),
        status: "persisted".into(),
        deduplicated,
    })
}

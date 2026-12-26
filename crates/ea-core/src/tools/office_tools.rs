use std::path::PathBuf;

use ea_llm::LlmImageRef;
use serde_json::{Value, json};

use super::{FailureReceipt, ToolExecEnv};
use super::fs::{
    acquire_raw_dir_guard, check_optimistic_hash, content_blake3_u64, ensure_write_permitted,
    record_touched_and_emit_overlap, refresh_hash_for_rel,
};

pub(crate) fn office_read_path(env: &ToolExecEnv, args: &Value) -> anyhow::Result<PathBuf> {
    let path = args["path"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("Provide an Office path"))?;
    let path = ea_workspace::resolve_readable_path(&env.workspace_cwd, &env.extra_read_roots, path)?;
    anyhow::ensure!(path.is_file(), "Office file does not exist");
    anyhow::ensure!(
        path.metadata()?.len() <= crate::attachments::MAX_FILE_BYTES as u64,
        "Office file exceeds 50 MB"
    );
    Ok(path)
}

pub(crate) async fn execute_office_inspect(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let result = async {
        let path = office_read_path(env, args)?;
        let args = args.clone();
        let full = path.clone();
        let (report, hash) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let report = crate::office::inspect(&full, &args)?;
            let hash = std::fs::read(&full)
                .ok()
                .map(|bytes| content_blake3_u64(&bytes));
            Ok((report, hash))
        })
        .await??;
        if let Some(hash) = hash {
            env.read_file_hashes.insert(path, Some(hash));
        }
        Ok::<_, anyhow::Error>(report)
    }
    .await;
    (
        result
            .map(|json| json.to_string())
            .unwrap_or_else(|e| format!("Office inspection failed: {e}")),
        false,
    )
}

pub(crate) async fn edit_office(
    env: &ToolExecEnv,
    id: &str,
    args: &Value,
    failure: &mut Option<FailureReceipt>,
) -> anyhow::Result<String> {
    use crate::office::{self, templates};
    // Template, source and layout validation can reject a request without
    // replacing the destination. Do not strand a corrected Office edit.
    *failure = Some(FailureReceipt::BeforeWrite);
    let operation = args["operation"].as_str().unwrap_or_default();
    let compose = operation == "ppt_compose_from_template";
    let template = if compose {
        args["template_id"].as_str()
    } else {
        None
    };
    let source = if let Some(template) = template {
        templates::source(&env.data_dir, template, env.agent_id.as_deref())
            .ok_or_else(|| anyhow::anyhow!("Template is unavailable in this conversation"))?
    } else {
        office_read_path(env, args)?
    };
    let target = args["output_path"]
        .as_str()
        .or_else(|| (!compose).then(|| args["path"].as_str()).flatten())
        .ok_or_else(|| anyhow::anyhow!("Provide output_path"))?;
    let dest = ea_workspace::resolve_workspace_path(&env.workspace_cwd, target, true)?;
    let ext = office::extension(&source);
    anyhow::ensure!(
        office::extension(&dest) == ext,
        "Source and output must share the same Office extension"
    );
    anyhow::ensure!(
        matches!(
            (operation, ext.as_str()),
            ("excel_patch_cells" | "excel_clone_sheet", "xlsx" | "xlsm")
                | ("ppt_patch_shapes" | "ppt_compose_from_template", "pptx")
        ),
        "Invalid office_edit operation for this file type"
    );
    let rel = ea_workspace::relative_display(&env.workspace_cwd, &dest);
    *failure = None;
    if let Some(denial) = ensure_write_permitted(env, id, &rel).await {
        anyhow::bail!("{denial}");
    }
    let _guard = acquire_raw_dir_guard(env).await;
    if let Some(conflict) = check_optimistic_hash(env, &dest) {
        *failure = Some(FailureReceipt::BeforeWrite);
        anyhow::bail!("{conflict}");
    }
    anyhow::ensure!(!env.cancel.is_cancelled(), "Office edit cancelled");
    let operation = operation.to_owned();
    let builtin = template
        .filter(|id| templates::is_builtin(id))
        .map(str::to_owned);
    let args = args.clone();
    super::begin_effect().map_err(anyhow::Error::msg)?;
    let result = tokio::task::spawn_blocking(move || {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match operation.as_str() {
            "excel_patch_cells" => office::excel::patch(&source, &dest, &args),
            "excel_clone_sheet" => office::excel::clone_sheet(&source, &dest, &args),
            "ppt_patch_shapes" => office::ppt::patch(&source, &dest, &args),
            _ => office::compose::compose(&source, &dest, &args, builtin.as_deref()),
        }
    })
    .await?;
    // All four operations end with Package::save's atomic persist. A worker
    // panic above still has an unknown outcome and must retain its fence.
    if let Err(error) = result {
        *failure = Some(FailureReceipt::BeforeWrite);
        return Err(error);
    }
    refresh_hash_for_rel(env, &rel);
    record_touched_and_emit_overlap(env, std::slice::from_ref(&rel));
    Ok(rel)
}

pub(crate) async fn render_office_preview(
    env: &ToolExecEnv,
    args: &Value,
) -> anyhow::Result<(Value, Vec<LlmImageRef>)> {
    use crate::office::{self, render::RenderRuntime};
    let source = office_read_path(env, args)?;
    let ext = office::extension(&source);
    anyhow::ensure!(
        matches!(ext.as_str(), "xlsx" | "xlsm" | "pptx" | "pdf"),
        "Unsupported visual preview format"
    );
    let pages = args["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| n > 0)
                .ok_or_else(|| anyhow::anyhow!("Pages must be positive integers"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let dpi = args["dpi"].as_u64().unwrap_or(144);
    anyhow::ensure!(
        (96..=200).contains(&dpi) && pages.len() <= office::render::MAX_PAGES,
        "Provide up to six pages and a DPI between 96 and 200"
    );
    let static_path = source.clone();
    let static_report = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        match ext.as_str() {
            "pptx" => Ok(serde_json::to_value(office::ppt::summarize_presentation(
                &static_path,
            )?)?),
            "xlsx" | "xlsm" => Ok(serde_json::to_value(office::excel::summarize_workbook(
                &static_path,
            )?)?),
            _ => Ok(Value::Null),
        }
    })
    .await??;
    let out = crate::attachments::attachments_dir(&env.data_dir, &env.session_id).join(".rendered");
    let mut runtime = RenderRuntime::discover();
    runtime.protected_dirs = vec![env.data_dir.clone(), env.workspace_cwd.clone()];
    let rendered = tokio::select! {
        _ = env.cancel.cancelled() => anyhow::bail!("Office render cancelled"),
        result = runtime.render(&source, &out, &pages, dpi as u32) => result,
    };
    match rendered {
        Ok(frames) => {
            let images = frames
                .iter()
                .map(|frame| {
                    let filename = frame
                        .path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    LlmImageRef {
                        attachment_id: filename.clone(),
                        filename,
                        mime_type: "image/png".into(),
                        storage_path: frame.path.to_string_lossy().into_owned(),
                    }
                })
                .collect();
            let warnings = static_report["slides"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|slide| {
                    frames
                        .iter()
                        .any(|frame| u64::from(frame.page) == slide["page"].as_u64().unwrap_or_default())
                })
                .map(|slide| {
                    json!({
                        "page": slide["page"],
                        "layout_warnings": slide["layout_warnings"]
                    })
                })
                .collect::<Vec<_>>();
            Ok((
                json!({
                    "visual_renderer_available": true,
                    "frames": frames,
                    "warnings": warnings
                }),
                images,
            ))
        }
        Err(error) => Ok((
            json!({
                "visual_renderer_available": false,
                "reason": error.to_string(),
                "static_report": static_report
            }),
            Vec::new(),
        )),
    }
}

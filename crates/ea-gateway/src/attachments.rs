//! Session file attachment storage, workspace materialization, and HTTP upload/preview/download handlers.
//! Modeled on `grok-bot-client-source/src/main/attachment-service/`.

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ea_protocol::AttachmentRef;
use serde::{Deserialize, Serialize};

use crate::GatewayState;
use crate::routes_ext::resolve_caller_principal;

use ea_core::attachments::{INDEX_LOCK, read_index, write_index};
pub use ea_core::attachments::{
    MAX_FILE_BYTES, MAX_IMAGE_BYTES, classify_mime_and_kind, sanitize_filename,
};

fn internal_error(error: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}
pub const MAX_TEXT_PREVIEW_BYTES: usize = 128 * 1024;
pub const MAX_INLINE_IMAGE_PREVIEW_BYTES: usize = 10 * 1024 * 1024;

#[derive(Deserialize)]
pub struct UploadAttachmentRequest {
    pub filename: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    pub data_base64: String,
}

#[derive(Serialize)]
pub struct AttachmentPreviewResponse {
    pub attachment: AttachmentRef,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_preview: Option<String>,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data_url: Option<String>,
}

pub(crate) fn resolve_turn_attachments(
    data_dir: &Path,
    session_id: &str,
    requested: &[AttachmentRef],
) -> Result<Vec<AttachmentRef>, String> {
    if requested.is_empty() {
        return Ok(Vec::new());
    }
    let uploaded = read_index(data_dir, session_id);
    requested
        .iter()
        .map(|item| {
            uploaded
                .iter()
                .find(|record| record.attachment_id == item.attachment_id)
                .cloned()
                .ok_or_else(|| "An attachment was not uploaded to this session.".to_string())
        })
        .collect()
}

async fn resolve_authorized_session(
    state: &Arc<GatewayState>,
    headers: &HeaderMap,
    session_id: &str,
) -> Result<ea_protocol::SessionMeta, (StatusCode, String)> {
    if !state.is_authorized(headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "Invalid gateway token".into()));
    }
    let caller = resolve_caller_principal(state, headers)?;
    let meta = state
        .session_store
        .get(session_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                format!("Session not found: {session_id}"),
            )
        })?;

    if !crate::routes_ext::session_read_allowed(state, headers, &caller, &meta) {
        return Err((
            StatusCode::FORBIDDEN,
            "Access denied to session attachments".to_string(),
        ));
    }
    Ok(meta)
}

/// `POST /api/sessions/{id}/attachments`: uploads a base64 file into owner-only session storage.
pub async fn upload_session_attachment(
    State(state): State<Arc<GatewayState>>,
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
    Json(req): Json<UploadAttachmentRequest>,
) -> Result<(StatusCode, Json<AttachmentRef>), (StatusCode, String)> {
    let _meta = resolve_authorized_session(&state, &headers, &session_id).await?;
    let safe_name = sanitize_filename(&req.filename);
    let (_, kind) = classify_mime_and_kind(&safe_name, req.mime_type.as_deref());

    let raw_b64 = req
        .data_base64
        .split_once(";base64,")
        .map(|(_, b)| b)
        .unwrap_or(&req.data_base64)
        .trim();
    let bytes = STANDARD.decode(raw_b64).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("Invalid base64 payload: {e}"),
        )
    })?;

    let limit = if kind == "image" {
        MAX_IMAGE_BYTES
    } else {
        MAX_FILE_BYTES
    };
    if bytes.len() > limit {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "Attachment `{safe_name}` exceeds {} MB limit",
                limit / (1024 * 1024)
            ),
        ));
    }

    let data_dir = state.data_dir.clone();
    let record = tokio::task::spawn_blocking(move || {
        ea_core::attachments::store(
            &data_dir,
            &session_id,
            &safe_name,
            req.mime_type.as_deref(),
            &bytes,
        )
    })
    .await
    .map_err(internal_error)?
    .map_err(internal_error)?;

    Ok((StatusCode::CREATED, Json(record)))
}

/// `GET /api/sessions/{id}/attachments`: lists all uploaded attachments for the session.
pub async fn list_session_attachments(
    State(state): State<Arc<GatewayState>>,
    AxumPath(session_id): AxumPath<String>,
    headers: HeaderMap,
) -> Result<Json<Vec<AttachmentRef>>, (StatusCode, String)> {
    resolve_authorized_session(&state, &headers, &session_id).await?;
    Ok(Json(read_index(&state.data_dir, &session_id)))
}

/// `GET /api/sessions/{id}/attachments/{attachment_id}`: streams raw file bytes with Content-Type.
pub async fn download_session_attachment(
    State(state): State<Arc<GatewayState>>,
    AxumPath((session_id, attachment_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    resolve_authorized_session(&state, &headers, &session_id).await?;
    let record = read_index(&state.data_dir, &session_id)
        .into_iter()
        .find(|a| a.attachment_id == attachment_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Attachment not found".to_string()))?;

    let bytes = std::fs::read(&record.storage_path).map_err(|e| {
        (
            StatusCode::NOT_FOUND,
            format!("Attachment missing on disk: {e}"),
        )
    })?;

    let mut resp = Response::new(Body::from(bytes));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(ct) = HeaderValue::from_str(&record.mime_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    let disp = format!("inline; filename=\"{}\"", record.filename.replace('"', "_"));
    if let Ok(hv) = HeaderValue::from_str(&disp) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, hv);
    }
    Ok(resp)
}

/// `GET /api/sessions/{id}/attachments/{attachment_id}/preview`: returns inline text or image data URL preview.
pub async fn preview_session_attachment(
    State(state): State<Arc<GatewayState>>,
    AxumPath((session_id, attachment_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<AttachmentPreviewResponse>, (StatusCode, String)> {
    resolve_authorized_session(&state, &headers, &session_id).await?;
    let record = read_index(&state.data_dir, &session_id)
        .into_iter()
        .find(|a| a.attachment_id == attachment_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Attachment not found".to_string()))?;

    let bytes = std::fs::read(&record.storage_path).map_err(|e| {
        (
            StatusCode::NOT_FOUND,
            format!("Attachment missing on disk: {e}"),
        )
    })?;

    let mut text_preview = None;
    let mut truncated = false;
    let mut data_url = None;

    if record.kind == "image" && bytes.len() <= MAX_INLINE_IMAGE_PREVIEW_BYTES {
        data_url = Some(format!(
            "data:{};base64,{}",
            record.mime_type,
            STANDARD.encode(&bytes)
        ));
    } else if record.kind == "text"
        || bytes
            .iter()
            .take(1024)
            .all(|&b| b == b'\n' || b == b'\r' || b == b'\t' || b >= 0x20)
    {
        let take = bytes.len().min(MAX_TEXT_PREVIEW_BYTES);
        truncated = bytes.len() > take;
        if let Ok(utf8) = std::str::from_utf8(&bytes[..take]) {
            text_preview = Some(utf8.to_string());
        } else {
            text_preview = Some(String::from_utf8_lossy(&bytes[..take]).into_owned());
        }
    }

    Ok(Json(AttachmentPreviewResponse {
        kind: record.kind.clone(),
        attachment: record,
        text_preview,
        truncated,
        data_url,
    }))
}

/// `DELETE /api/sessions/{id}/attachments/{attachment_id}`: deletes attachment bytes & index entry.
pub async fn delete_session_attachment(
    State(state): State<Arc<GatewayState>>,
    AxumPath((session_id, attachment_id)): AxumPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, (StatusCode, String)> {
    resolve_authorized_session(&state, &headers, &session_id).await?;
    let _index_lock = INDEX_LOCK.lock();
    let mut items = read_index(&state.data_dir, &session_id);
    let idx = items
        .iter()
        .position(|a| a.attachment_id == attachment_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Attachment not found".to_string()))?;
    let removed = items.remove(idx);
    write_index(&state.data_dir, &session_id, &items)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = std::fs::remove_file(&removed.storage_path);
    let _ = std::fs::remove_dir_all(preview_dir(
        &state.data_dir,
        &session_id,
        &removed.attachment_id,
    ));

    Ok(Json(serde_json::json!({ "deleted": true })).into_response())
}

fn preview_dir(data: &Path, session_id: &str, attachment_id: &str) -> std::path::PathBuf {
    ea_core::attachments::attachments_dir(data, session_id)
        .join(".previews")
        .join(attachment_id)
}

#[derive(Deserialize)]
pub struct OfficePreviewQuery {
    page: Option<u32>,
}

pub async fn office_preview(
    State(state): State<Arc<GatewayState>>,
    AxumPath((session_id, attachment_id)): AxumPath<(String, String)>,
    axum::extract::Query(query): axum::extract::Query<OfficePreviewQuery>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    use ea_core::office::{extension, render::RenderRuntime, structured_preview};
    resolve_authorized_session(&state, &headers, &session_id).await?;
    let attachment = read_index(&state.data_dir, &session_id)
        .into_iter()
        .find(|a| a.attachment_id == attachment_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Attachment not found".to_owned()))?;
    let source = std::path::PathBuf::from(&attachment.storage_path);
    if let Some(page) = query.page {
        if extension(&source) != "pptx" {
            return Err((
                StatusCode::BAD_REQUEST,
                "Slide preview requires a .pptx file".into(),
            ));
        }
        let num = attachment
            .office_count
            .or_else(|| ea_core::office::attachment_count(&source))
            .unwrap_or_default();
        if page == 0 || page as usize > num {
            return Err((StatusCode::NOT_FOUND, "Slide not found".into()));
        }
        let modified = tokio::fs::metadata(&source)
            .await
            .map_err(internal_error)?
            .modified()
            .map_err(internal_error)?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(internal_error)?
            .as_nanos();
        let cache = preview_dir(&state.data_dir, &session_id, &attachment_id);
        let root = cache.join(modified.to_string());
        // Only expose the verified PNG, never the cached PDF or a caller-controlled disk path.
        let mut runtime = RenderRuntime::discover();
        runtime.protected_dirs.push(state.data_dir.clone());
        let image = match runtime.cached_slide(&source, &root, page).await {
            Ok(path) => tokio::fs::read(path)
                .await
                .ok()
                .map(|png| format!("data:image/png;base64,{}", STANDARD.encode(png))),
            Err(error) => {
                tracing::debug!(%error,%attachment_id,page,"Using slide wireframe preview");
                None
            }
        };
        if !read_index(&state.data_dir, &session_id)
            .iter()
            .any(|file| file.attachment_id == attachment_id)
        {
            let _ = tokio::fs::remove_dir_all(cache).await;
            return Err((StatusCode::NOT_FOUND, "Attachment no longer exists".into()));
        }
        return Ok(Json(
            serde_json::json!({"kind":"slide_image","page":page,"image_data_url":image}),
        ));
    }
    let delimited_name = matches!(extension(&source).as_str(), "csv" | "tsv").then(|| {
        Path::new(&attachment.filename)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });
    let mut preview = tokio::task::spawn_blocking(move || structured_preview(&source))
        .await
        .map_err(internal_error)?
        .map_err(|error| (StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    if let Some(name) = delimited_name {
        preview["sheets"][0]["name"] = name.into();
    }
    if preview["kind"] == "presentation" {
        let runtime = RenderRuntime::discover();
        preview["images_available"] = (runtime.soffice.is_some()
            && (runtime.python.is_some() || runtime.pdftoppm.is_some()))
        .into();
    }
    Ok(Json(preview))
}

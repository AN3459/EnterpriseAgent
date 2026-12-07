//! Session file attachment storage, workspace materialization, and HTTP upload/preview/download handlers.
//! Modeled on `grok-bot-client-source/src/main/attachment-service/`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ea_protocol::{AttachmentRef, now_ms};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::GatewayState;
use crate::routes_ext::resolve_caller_principal;

pub const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;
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

/// Sanitizes an untrusted filename into a single path-safe segment preserving UTF-8 and extension.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment.bin")
        .trim()
        .trim_matches('.');
    let mut cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\' && *c != '\0')
        .collect();
    cleaned = cleaned.replace("..", "_").trim().to_string();
    if cleaned.is_empty() {
        return "attachment.bin".to_string();
    }
    if cleaned.len() > 160 {
        cleaned.chars().take(160).collect()
    } else {
        cleaned
    }
}

/// Classifies attachment MIME & UI kind (`"image"` | `"text"` | `"pdf"` | `"file"`) from extension and optional MIME hint.
pub fn classify_mime_and_kind(filename: &str, mime_hint: Option<&str>) -> (String, String) {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let hinted = mime_hint
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "application/octet-stream")
        .map(ToString::to_string);

    let (inferred_mime, kind) = match ext.as_str() {
        "png" => ("image/png".to_string(), "image"),
        "jpg" | "jpeg" => ("image/jpeg".to_string(), "image"),
        "gif" => ("image/gif".to_string(), "image"),
        "webp" => ("image/webp".to_string(), "image"),
        "svg" => ("image/svg+xml".to_string(), "image"),
        "bmp" => ("image/bmp".to_string(), "image"),
        "ico" => ("image/x-icon".to_string(), "image"),
        "pdf" => ("application/pdf".to_string(), "pdf"),
        "md" | "markdown" => ("text/markdown".to_string(), "text"),
        "json" => ("application/json".to_string(), "text"),
        "yaml" | "yml" => ("text/yaml".to_string(), "text"),
        "toml" => ("text/toml".to_string(), "text"),
        "csv" => ("text/csv".to_string(), "text"),
        "tsv" => ("text/tab-separated-values".to_string(), "text"),
        "html" | "htm" => ("text/html".to_string(), "text"),
        "xml" => ("application/xml".to_string(), "text"),
        "txt" | "log" | "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go"
        | "java" | "c" | "cc" | "cpp" | "h" | "hpp" | "css" | "scss" | "sh" | "zsh"
        | "bash" | "sql" | "ini" | "conf" | "env" | "gitignore" | "dockerfile" => {
            ("text/plain; charset=utf-8".to_string(), "text")
        }
        _ => {
            if let Some(ref m) = hinted {
                if m.starts_with("image/") {
                    (m.clone(), "image")
                } else if m == "application/pdf" {
                    ("application/pdf".to_string(), "pdf")
                } else if m.starts_with("text/")
                    || m == "application/json"
                    || m == "application/xml"
                    || m.ends_with("+json")
                    || m.ends_with("+xml")
                {
                    (m.clone(), "text")
                } else {
                    ("application/octet-stream".to_string(), "file")
                }
            } else {
                ("application/octet-stream".to_string(), "file")
            }
        }
    };

    let final_mime = hinted.unwrap_or(inferred_mime);
    let final_kind = if final_mime.starts_with("image/") && kind == "file" {
        "image"
    } else {
        kind
    };
    (final_mime, final_kind.to_string())
}

fn attachments_dir(data_dir: &Path, session_id: &str) -> PathBuf {
    data_dir
        .join("sessions")
        .join(session_id)
        .join("attachments")
}

fn index_path(data_dir: &Path, session_id: &str) -> PathBuf {
    attachments_dir(data_dir, session_id).join("index.json")
}

fn read_index(data_dir: &Path, session_id: &str) -> Vec<AttachmentRef> {
    let path = index_path(data_dir, session_id);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<AttachmentRef>>(&raw).ok())
        .unwrap_or_default()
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

fn write_index(data_dir: &Path, session_id: &str, items: &[AttachmentRef]) -> std::io::Result<()> {
    let dir = attachments_dir(data_dir, session_id);
    std::fs::create_dir_all(&dir)?;
    let path = index_path(data_dir, session_id);
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(items)?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

async fn resolve_authorized_session(
    state: &Arc<GatewayState>,
    headers: &HeaderMap,
    session_id: &str,
) -> Result<ea_protocol::SessionMeta, (StatusCode, String)> {
    let caller = resolve_caller_principal(state, headers)?;
    let meta = state
        .session_store
        .get(session_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| (StatusCode::NOT_FOUND, format!("Session not found: {session_id}")))?;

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
    let (mime_type, kind) = classify_mime_and_kind(&safe_name, req.mime_type.as_deref());

    let raw_b64 = req
        .data_base64
        .split_once(";base64,")
        .map(|(_, b)| b)
        .unwrap_or(&req.data_base64)
        .trim();
    let bytes = STANDARD
        .decode(raw_b64)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("Invalid base64 payload: {e}")))?;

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

    let attachment_id = format!("att_{}", &Uuid::new_v4().to_string().replace('-', "")[..12]);
    let short_id = &attachment_id[4..12];
    let stored_filename = format!("{short_id}_{safe_name}");

    let store_dir = attachments_dir(&state.data_dir, &session_id);
    std::fs::create_dir_all(&store_dir)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&store_dir, std::fs::Permissions::from_mode(0o700));
    }
    let raw_storage_path = store_dir.join(&stored_filename);
    std::fs::write(&raw_storage_path, &bytes)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let storage_path = dunce::canonicalize(&raw_storage_path).unwrap_or(raw_storage_path);

    // Zero workspace pollution: keep attachments strictly under `<data_dir>/sessions/<id>/attachments/`
    // (never materialize `.ea_attachments/` inside the user Git repository or workspace).
    let record = AttachmentRef {
        attachment_id,
        session_id: session_id.clone(),
        filename: safe_name,
        mime_type,
        byte_size: bytes.len() as u64,
        storage_path: storage_path.to_string_lossy().to_string(),
        workspace_rel_path: None,
        kind,
        created_at_ms: now_ms(),
    };

    // Concurrent uploads from the composer must all remain in the authoritative index.
    let _index_lock = state.attachment_index_lock.lock();
    let mut existing = read_index(&state.data_dir, &session_id);
    existing.push(record.clone());
    write_index(&state.data_dir, &session_id, &existing).map_err(|e| {
        let _ = std::fs::remove_file(&record.storage_path);
        (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    })?;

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

    let bytes = std::fs::read(&record.storage_path)
        .map_err(|e| (StatusCode::NOT_FOUND, format!("Attachment missing on disk: {e}")))?;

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

    let bytes = std::fs::read(&record.storage_path)
        .map_err(|e| (StatusCode::NOT_FOUND, format!("Attachment missing on disk: {e}")))?;

    let mut text_preview = None;
    let mut truncated = false;
    let mut data_url = None;

    if record.kind == "image" && bytes.len() <= MAX_INLINE_IMAGE_PREVIEW_BYTES {
        data_url = Some(format!(
            "data:{};base64,{}",
            record.mime_type,
            STANDARD.encode(&bytes)
        ));
    } else if record.kind == "text" || bytes.iter().take(1024).all(|&b| b == b'\n' || b == b'\r' || b == b'\t' || b >= 0x20) {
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
    let _index_lock = state.attachment_index_lock.lock();
    let mut items = read_index(&state.data_dir, &session_id);
    let idx = items
        .iter()
        .position(|a| a.attachment_id == attachment_id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Attachment not found".to_string()))?;
    let removed = items.remove(idx);
    write_index(&state.data_dir, &session_id, &items)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = std::fs::remove_file(&removed.storage_path);

    Ok(Json(serde_json::json!({ "deleted": true })).into_response())
}

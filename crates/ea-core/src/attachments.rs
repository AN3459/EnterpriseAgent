//! Authoritative storage shared by the Agent tool and HTTP attachment endpoints.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use ea_protocol::{AttachmentRef, now_ms};
use uuid::Uuid;

pub const MAX_IMAGE_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_FILE_BYTES: usize = 50 * 1024 * 1024;
pub static INDEX_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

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
        .filter(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        .collect();
    cleaned = cleaned.replace("..", "_").trim().to_string();
    if cleaned.is_empty() {
        return "attachment.bin".to_string();
    }
    if cleaned.len() > 160 {
        if let Some((stem, extension)) = cleaned.rsplit_once('.')
            && extension.len() <= 16
        {
            format!(
                "{}.{}",
                &stem[..stem.floor_char_boundary(stem.len().min(159 - extension.len()))],
                extension
            )
        } else {
            cleaned[..cleaned.floor_char_boundary(160)].to_owned()
        }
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
        "xlsx" => (
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_owned(),
            "spreadsheet",
        ),
        "xlsm" => (
            "application/vnd.ms-excel.sheet.macroenabled.12".to_owned(),
            "spreadsheet",
        ),
        "xls" => ("application/vnd.ms-excel".to_owned(), "spreadsheet"),
        "pptx" => (
            "application/vnd.openxmlformats-officedocument.presentationml.presentation".to_owned(),
            "presentation",
        ),
        "ppt" => ("application/vnd.ms-powerpoint".to_owned(), "presentation"),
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
        | "java" | "c" | "cc" | "cpp" | "h" | "hpp" | "css" | "scss" | "sh" | "zsh" | "bash"
        | "sql" | "ini" | "conf" | "env" | "gitignore" | "dockerfile" => {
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

    let final_mime = if matches!(kind, "spreadsheet" | "presentation") {
        inferred_mime
    } else {
        hinted.unwrap_or(inferred_mime)
    };
    let final_kind = if final_mime.starts_with("image/") && kind == "file" {
        "image"
    } else {
        kind
    };
    (final_mime, final_kind.to_string())
}

pub fn attachments_dir(data_dir: &Path, session_id: &str) -> PathBuf {
    data_dir
        .join("sessions")
        .join(session_id)
        .join("attachments")
}

fn index_path(data_dir: &Path, session_id: &str) -> PathBuf {
    attachments_dir(data_dir, session_id).join("index.json")
}

pub fn read_index(data_dir: &Path, session_id: &str) -> Vec<AttachmentRef> {
    let path = index_path(data_dir, session_id);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<AttachmentRef>>(&raw).ok())
        .unwrap_or_default()
}

pub fn write_index(
    data_dir: &Path,
    session_id: &str,
    items: &[AttachmentRef],
) -> std::io::Result<()> {
    let dir = attachments_dir(data_dir, session_id);
    std::fs::create_dir_all(&dir)?;
    let path = index_path(data_dir, session_id);
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(temp.as_file_mut(), items)?;
    temp.persist(path)?;
    Ok(())
}

/// Store a new session attachment and atomically publish it in the index.
pub fn store(
    data_dir: &Path,
    session_id: &str,
    name: &str,
    mime: Option<&str>,
    bytes: &[u8],
) -> Result<AttachmentRef> {
    let name = sanitize_filename(name);
    let (mime_type, kind) = classify_mime_and_kind(&name, mime);
    ensure!(bytes.len() <= MAX_FILE_BYTES, "Attachment exceeds 50 MB");
    let id = Uuid::new_v4().simple().to_string();
    let dir = attachments_dir(data_dir, session_id);
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let storage_path = dunce::canonicalize(&dir)?.join(format!("{id}_{name}"));
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    std::io::Write::write_all(temp.as_file_mut(), bytes)?;
    temp.persist_noclobber(&storage_path)?;
    let record = AttachmentRef {
        attachment_id: format!("att_{id}"),
        session_id: session_id.to_owned(),
        filename: name,
        mime_type,
        byte_size: bytes.len() as u64,
        storage_path: storage_path.to_string_lossy().into_owned(),
        workspace_rel_path: None,
        kind,
        created_at_ms: now_ms(),
        office_count: crate::office::attachment_count(&storage_path),
    };

    let _guard = INDEX_LOCK.lock();
    let mut index = read_index(data_dir, session_id);
    index.push(record.clone());
    if let Err(error) = write_index(data_dir, session_id, &index) {
        let _ = std::fs::remove_file(&storage_path);
        return Err(error.into());
    }
    Ok(record)
}

pub fn store_file(
    data_dir: &Path,
    session_id: &str,
    path: &Path,
    name: &str,
    mime: Option<&str>,
) -> Result<AttachmentRef> {
    let file = std::fs::File::open(path)?;
    ensure!(file.metadata()?.is_file(), "Attachment path must be a file");
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    store(data_dir, session_id, name, mime, &bytes)
}

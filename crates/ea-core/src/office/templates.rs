use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{compose, package::Package, ppt};

pub const MAX_TEMPLATE_BYTES: usize = 30 * 1024 * 1024;
pub const BUILTINS: [(&str, &str); 3] = [
    ("corporate_cobalt", "Corporate Cobalt"),
    ("sand_editorial", "Sand Editorial"),
    ("slate_executive", "Slate Executive"),
];

static TEMPLATE_WRITE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[derive(Debug, Serialize, Deserialize)]
pub struct Template {
    pub id: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    pub scope: String,
    pub agent_id: Option<String>,
    pub layouts: Vec<ppt::Layout>,
}

fn dir(data: &Path) -> PathBuf {
    data.join("office_templates")
}

pub fn is_builtin(id: &str) -> bool {
    BUILTINS.iter().any(|(builtin, _)| id == *builtin)
}

pub fn valid_id(id: &str) -> bool {
    is_builtin(id)
        || id
            .strip_prefix("tpl_")
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn template_path(data: &Path, id: &str) -> PathBuf {
    dir(data).join(format!("{id}.pptx"))
}

pub fn metadata(data: &Path, id: &str) -> Option<Template> {
    if !valid_id(id) {
        return None;
    }
    let item: Template =
        serde_json::from_slice(&std::fs::read(dir(data).join(format!("{id}.json"))).ok()?).ok()?;
    (item.id == id && template_path(data, id).is_file()).then_some(item)
}

pub fn list(data: &Path) -> Vec<Template> {
    let mut templates: Vec<_> = std::fs::read_dir(dir(data))
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.ok()?.path();
            (path.extension()?.to_str()? == "json").then_some(())?;
            metadata(data, path.file_stem()?.to_str()?)
        })
        .collect();
    templates.sort_by(|a, b| {
        b.builtin
            .cmp(&a.builtin)
            .then(a.name.cmp(&b.name))
            .then(a.id.cmp(&b.id))
    });
    templates
}

pub fn source(data: &Path, id: &str, agent_id: Option<&str>) -> Option<PathBuf> {
    let item = metadata(data, id)?;
    (item.agent_id.is_none() || item.agent_id.as_deref() == agent_id)
        .then(|| template_path(data, id))
}

pub fn seed(data: &Path) -> Result<()> {
    let _guard = TEMPLATE_WRITE.lock();
    let dir = dir(data);
    std::fs::create_dir_all(&dir)?;
    for (id, name) in BUILTINS {
        if metadata(data, id).is_some() {
            continue;
        }
        let path = dir.join(format!("{id}.pptx"));
        if !path.is_file() {
            compose::make_builtin(id, &path)?;
        }
        let layouts = validate(&path)?;
        let template = Template {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            builtin: true,
            scope: "global".into(),
            agent_id: None,
            layouts,
        };
        write_metadata(&dir, &template)?;
    }
    Ok(())
}

pub fn upload(
    data: &Path,
    bytes: &[u8],
    name: String,
    description: String,
    agent_id: Option<String>,
) -> Result<Template> {
    ensure!(
        !name.trim().is_empty() && name.chars().count() <= 120,
        "Provide a template name of up to 120 characters"
    );
    ensure!(
        description.chars().count() <= 1000,
        "Description exceeds 1000 characters"
    );
    ensure!(bytes.len() <= MAX_TEMPLATE_BYTES, "Template exceeds 30 MB");
    let _guard = TEMPLATE_WRITE.lock();
    let dir = dir(data);
    std::fs::create_dir_all(&dir)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir)?;
    file.write_all(bytes)?;
    let layouts = validate(file.path())?;
    let id = format!("tpl_{}", Uuid::new_v4().simple());
    let template = Template {
        id: id.clone(),
        name: name.trim().into(),
        description: description.trim().into(),
        builtin: false,
        scope: if agent_id.is_some() {
            "agent_id".into()
        } else {
            "global".into()
        },
        agent_id,
        layouts,
    };
    let path = template_path(data, &id);
    file.persist_noclobber(&path)?;
    if let Err(error) = write_metadata(&dir, &template) {
        let _ = std::fs::remove_file(&path);
        return Err(error);
    }
    Ok(template)
}

fn validate(path: &Path) -> Result<Vec<ppt::Layout>> {
    let mut p = Package::open(path)?;
    ensure!(p.xml("[Content_Types].xml")?.elements().any(|e|e.attr("ContentType").as_deref()==Some("application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml")),"Expected a standard .pptx package");
    ppt::Deck::open(&mut p)?;
    let layouts = ppt::layouts(&mut p)?;
    ensure!(
        !layouts.is_empty(),
        "PowerPoint template contains no slide layouts"
    );
    Ok(layouts)
}

fn write_metadata(dir: &Path, template: &Template) -> Result<()> {
    let mut metadata = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut metadata, template)?;
    metadata.persist(dir.join(format!("{}.json", template.id)))?;
    Ok(())
}

pub fn delete(data: &Path, id: &str) -> Result<bool> {
    ensure!(!is_builtin(id), "Built-in templates are immutable");
    if !valid_id(id) {
        return Ok(false);
    }
    let _guard = TEMPLATE_WRITE.lock();
    if metadata(data, id).is_none() {
        return Ok(false);
    }
    std::fs::remove_file(dir(data).join(format!("{id}.json")))?;
    if let Err(error) = std::fs::remove_file(template_path(data, id)) {
        tracing::warn!(%error,%id,"Could not remove unlisted Office template file");
    }
    Ok(true)
}

pub fn context_summary(data: &Path, agent_id: Option<&str>) -> Option<String> {
    let templates = list(data)
        .into_iter()
        .filter(|t| t.agent_id.is_none() || t.agent_id.as_deref() == agent_id)
        .take(24)
        .map(|t| {
            let layouts = t
                .layouts
                .iter()
                .map(|l| l.name.as_str())
                .take(20)
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "{} ({}) [{}]",
                crate::office::escape(&t.id),
                crate::office::escape(&t.name),
                crate::office::escape(&layouts)
            )
        })
        .collect::<Vec<_>>();
    (!templates.is_empty()).then(|| {
        format!(
            "<office_ppt_templates>\n{}\n</office_ppt_templates>",
            templates.join("\n")
        )
    })
}

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use ea_protocol::{SkillDocument, SkillRecord};
use serde::Deserialize;

pub const MAX_SKILL_DOCUMENT_BYTES: usize = 256 * 1024;
const SKILL_FILE: &str = "SKILL.md";
const DELETED_MARKER: &str = ".deleted-skill";
const REVOKED_MARKER: &str = ".revoked-skill";

pub const ENTERPRISE_EXCEL_SKILL: &str = "enterprise-excel-analyst";
pub const ENTERPRISE_PPT_SKILL: &str = "enterprise-ppt-architect";

pub fn seed_office_skills(data_dir: &Path) -> anyhow::Result<()> {
    for (name, title, description, instructions) in [
        (
            ENTERPRISE_EXCEL_SKILL, "Enterprise Excel Analyst",
            "Inspect formulas and workbook structure, compute exact results, and deliver workbooks that preserve the source template.",
            r#"1. Start with the attached <office_workbook_map>. Inspect relevant headers, merged regions, and cell formulas with office_inspect. Ground each calculation in the actual column and units.
2. For sums, groups, comparisons, or anomaly checks spanning more than ten rows, run pandas with "$EA_OFFICE_PYTHON" in the session workspace. Verify totals against source data. If the Python environment is missing, report the limitation and use an available deterministic calculation method.
3. Use office_edit with excel_patch_cells or excel_clone_sheet for existing templates. For new workbooks write live formulas in summary rows and derived columns, freeze the first row, size columns for their contents (allow extra width for CJK), and format numbers (#,##0.00) and percentages (0.0%) using the appropriate units.
4. Verify output values and formulas with office_inspect. Use deliver_file to attach the final workbook to the conversation."#,
        ),
        (
            ENTERPRISE_PPT_SKILL, "Enterprise PowerPoint Architect",
            "Build editable presentations from enterprise templates and inspect layout before delivery.",
            r#"1. Organize findings around the decision the audience needs to make. Each slide title states a conclusion. Use 3–5 concise points per body slide, typically no more than 25 CJK characters per point.
2. Use office_edit ppt_patch_shapes for an existing deck. For a new deck, use ppt_compose_from_template with the appropriate company template from <office_ppt_templates>, or corporate_cobalt, sand_editorial, or slate_executive. Vary the layout across at least three slide types, such as cover, KPI/data or contrast, and next steps.
3. Call office_render_preview after generation or a major edit. Review alignment, contrast, cropped text, and label collisions visually when possible. Review static layout warnings when rendering is unavailable. Correct crowded pages, verify the result, and use deliver_file to attach the final deck."#,
        ),
    ] {
        if SkillRegistry::should_seed_skill(data_dir, name) {
            SkillRegistry::write_skill(data_dir, name, Some(title), description, instructions, false)?;
        }
    }
    Ok(())
}

pub fn office_skill_names(data_dir: &Path, excel: bool, ppt: bool) -> impl Iterator<Item = String> + '_ {
    [(ENTERPRISE_EXCEL_SKILL, excel), (ENTERPRISE_PPT_SKILL, ppt)].into_iter()
        .filter_map(move |(name, enabled)| (enabled && SkillRegistry::get_skill(data_dir, None, name).is_some()).then(|| name.to_owned()))
}

pub struct SkillRegistry;

impl SkillRegistry {
    /// Discovers `SKILL.md` skills from global `<data_dir>/skills`,
    /// `<workspace>/.agents/skills`, and `<workspace>/.claude/skills`.
    pub fn list_skills(data_dir: &Path, workspace_cwd: Option<&Path>) -> Vec<SkillRecord> {
        let mut by_name: BTreeMap<String, SkillRecord> = BTreeMap::new();

        scan_dir(&data_dir.join("skills"), "global", &mut by_name);
        if let Some(ws) = workspace_cwd {
            scan_dir(
                &ws.join(".claude").join("skills"),
                "workspace",
                &mut by_name,
            );
            scan_dir(
                &ws.join(".agents").join("skills"),
                "workspace",
                &mut by_name,
            );
        }

        by_name.into_values().collect()
    }

    pub fn get_skill(
        data_dir: &Path,
        workspace_cwd: Option<&Path>,
        name: &str,
    ) -> Option<SkillRecord> {
        Self::list_skills(data_dir, workspace_cwd)
            .into_iter()
            .find(|s| s.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Saves a reusable workflow as a `SKILL.md` file under `<data_dir>/skills/<slug>/SKILL.md` (`/skillify`).
    pub fn save_skill(
        data_dir: &Path,
        name: &str,
        description: &str,
        instructions: &str,
    ) -> anyhow::Result<SkillRecord> {
        Self::write_skill(data_dir, name, None, description, instructions, false)
    }

    pub fn write_skill(
        data_dir: &Path,
        name: &str,
        title: Option<&str>,
        description: &str,
        instructions: &str,
        create_only: bool,
    ) -> anyhow::Result<SkillRecord> {
        Self::write_skill_with_metadata(
            data_dir,
            name,
            title,
            description,
            instructions,
            None,
            &[],
            &[],
            create_only,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_skill_with_metadata(
        data_dir: &Path,
        name: &str,
        title: Option<&str>,
        description: &str,
        instructions: &str,
        version: Option<&str>,
        allowed_job_codes: &[String],
        required_tools: &[String],
        create_only: bool,
    ) -> anyhow::Result<SkillRecord> {
        let slug = sanitize_skill_slug(name);
        let dir = managed_skill_dir(data_dir, Path::new(&slug), true)?;
        let skill_file = dir.join(SKILL_FILE);
        let title = title.map(str::trim).filter(|title| !title.is_empty());
        let clean_desc = description.replace(['\r', '\n'], " ").trim().to_owned();
        let clean_version = version
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("1.0.0")
            .to_string();
        let clean_jobs: Vec<String> = allowed_job_codes
            .iter()
            .map(|j| j.trim().to_string())
            .filter(|j| !j.is_empty())
            .collect();
        let clean_tools: Vec<String> = required_tools
            .iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        writeln!(file, "---")?;
        writeln!(file, "name: {}", serde_json::to_string(&slug)?)?;
        if let Some(title) = title {
            writeln!(file, "title: {}", serde_json::to_string(title)?)?;
        }
        writeln!(file, "description: {}", serde_json::to_string(&clean_desc)?)?;
        writeln!(file, "version: {}", serde_json::to_string(&clean_version)?)?;
        if !clean_jobs.is_empty() {
            writeln!(
                file,
                "allowed_job_codes: {}",
                serde_json::to_string(&clean_jobs)?
            )?;
        }
        if !clean_tools.is_empty() {
            writeln!(
                file,
                "required_tools: {}",
                serde_json::to_string(&clean_tools)?
            )?;
        }
        writeln!(file, "---\n\n{}", instructions.trim())?;
        if create_only {
            file.persist_noclobber(&skill_file)
                .map_err(|err| err.error)?;
        } else {
            file.persist(&skill_file).map_err(|err| err.error)?;
        }

        let body = instructions.trim().to_string();
        let digest = blake3::hash(body.as_bytes()).to_hex().to_string();
        let revoked = Self::is_revoked(data_dir, &slug);
        Ok(SkillRecord {
            name: slug,
            title: title.map(str::to_owned),
            description: clean_desc,
            scope: "global".to_string(),
            path: skill_file.to_string_lossy().to_string(),
            instructions: body,
            version: Some(clean_version),
            content_digest: Some(digest),
            allowed_job_codes: clean_jobs,
            required_tools: clean_tools,
            revoked,
        })
    }

    pub fn preview_upload(filename: &str, raw: &str) -> anyhow::Result<SkillDocument> {
        anyhow::ensure!(
            raw.len() <= MAX_SKILL_DOCUMENT_BYTES,
            "Skill document is too large"
        );
        let path = Path::new(filename);
        let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
        anyhow::ensure!(
            extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown"),
            "Expected a Markdown document"
        );
        let fallback = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("skill");
        let (metadata, body) = split_skill_md(raw);
        anyhow::ensure!(!body.is_empty(), "Skill instructions cannot be empty");
        let (heading, summary) = markdown_title_and_summary(body);
        let title = nonempty(metadata.title)
            .or_else(|| heading.map(str::to_owned))
            .or_else(|| nonempty(metadata.name.clone()))
            .unwrap_or_else(|| fallback.to_owned());
        let name = sanitize_skill_slug(nonempty(metadata.name).as_deref().unwrap_or(&title));
        Ok(SkillDocument {
            name,
            title,
            description: nonempty(metadata.description).unwrap_or(summary),
            instructions: body.to_owned(),
        })
    }

    /// Delete the daemon-managed file only. Leave any sibling resources and workspace skills intact.
    pub fn delete_skill(
        data_dir: &Path,
        name: &str,
        on_delete: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<bool> {
        let Some(skill) = Self::list_skills(data_dir, None)
            .into_iter()
            .find(|skill| skill.name == name)
        else {
            return Ok(false);
        };
        let dir_name = Path::new(&skill.path)
            .parent()
            .and_then(Path::file_name)
            .ok_or_else(|| anyhow::anyhow!("Invalid skill directory"))?;
        let dir = managed_skill_dir(data_dir, Path::new(dir_name), false)?;
        let file = dir.join(SKILL_FILE);
        anyhow::ensure!(fs::symlink_metadata(&file)?.is_file(), "Invalid skill file");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(DELETED_MARKER))
        {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err.into()),
        }
        let staging = tempfile::tempdir_in(&dir)?;
        let staged_file = staging.path().join(SKILL_FILE);
        fs::rename(&file, &staged_file)?;
        if let Err(err) = on_delete() {
            if let Err(restore) = fs::rename(&staged_file, &file) {
                let retained = staging.keep();
                return Err(err.context(format!(
                    "Could not restore skill from {}: {restore}",
                    retained.display()
                )));
            }
            return Err(err);
        }
        Ok(true)
    }

    pub fn should_seed_skill(data_dir: &Path, slug: &str) -> bool {
        let dir = data_dir.join("skills").join(slug);
        !dir.join(SKILL_FILE).exists() && !dir.join(DELETED_MARKER).exists()
    }

    pub fn revoke_skill(data_dir: &Path, name: &str) -> anyhow::Result<()> {
        let slug = sanitize_skill_slug(name);
        let dir = managed_skill_dir(data_dir, Path::new(&slug), true)?;
        let marker = dir.join(REVOKED_MARKER);
        if !marker.exists() {
            fs::write(&marker, b"revoked\n")?;
        }
        Ok(())
    }

    pub fn restore_skill(data_dir: &Path, name: &str) -> anyhow::Result<bool> {
        let slug = sanitize_skill_slug(name);
        let dir = managed_skill_dir(data_dir, Path::new(&slug), false)?;
        let marker = dir.join(REVOKED_MARKER);
        if marker.exists() {
            fs::remove_file(&marker)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn is_revoked(data_dir: &Path, name: &str) -> bool {
        let slug = sanitize_skill_slug(name);
        data_dir.join("skills").join(slug).join(REVOKED_MARKER).exists()
    }

    /// Resolves a skill for active execution under enterprise governance boundaries.
    /// Global enterprise skills take precedence over workspace copies; revoked skills and
    /// unauthorized skill names or job roles are rejected synchronously.
    pub fn resolve_for_execution(
        data_dir: &Path,
        workspace_cwd: Option<&Path>,
        name: &str,
        allowed_skill_names: Option<&[String]>,
        job_code: Option<&str>,
        pinned_version: Option<&str>,
    ) -> Result<SkillRecord, String> {
        let requested = name.trim();
        if requested.is_empty() {
            return Err("skill_not_found: empty skill name".to_string());
        }
        if Self::is_revoked(data_dir, requested) {
            return Err(format!("skill_revoked: `{requested}` has been revoked"));
        }

        // Enterprise precedence: global `<data_dir>/skills` cannot be shadowed by workspace overrides.
        let mut by_name: BTreeMap<String, SkillRecord> = BTreeMap::new();
        if let Some(ws) = workspace_cwd {
            scan_dir(
                &ws.join(".claude").join("skills"),
                "workspace",
                &mut by_name,
            );
            scan_dir(
                &ws.join(".agents").join("skills"),
                "workspace",
                &mut by_name,
            );
        }
        scan_dir(&data_dir.join("skills"), "global", &mut by_name);

        let skill = by_name
            .into_values()
            .find(|s| s.name.eq_ignore_ascii_case(requested))
            .ok_or_else(|| format!("skill_not_found: `{requested}`"))?;

        if skill.revoked || Self::is_revoked(data_dir, &skill.name) {
            return Err(format!("skill_revoked: `{}` has been revoked", skill.name));
        }

        if let Some(allowlist) = allowed_skill_names
            && !allowlist
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(&skill.name))
        {
            return Err(format!(
                "skill_unauthorized: `{}` is not approved for this bot",
                skill.name
            ));
        }

        if !skill.allowed_job_codes.is_empty() {
            let permitted = job_code.is_some_and(|code| {
                skill
                    .allowed_job_codes
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(code))
            });
            if !permitted {
                return Err(format!(
                    "skill_unauthorized: job role cannot activate `{}`",
                    skill.name
                ));
            }
        }

        if let Some(expected_ver) = pinned_version
            && skill.version.as_deref() != Some(expected_ver)
        {
            return Err(format!(
                "skill_version_mismatch: expected `{expected_ver}` for `{}`",
                skill.name
            ));
        }

        Ok(skill)
    }

    pub fn format_catalog_block(data_dir: &Path, workspace_cwd: &Path) -> Option<String> {
        Self::format_catalog_block_scoped(data_dir, workspace_cwd, None, None)
    }

    pub fn format_catalog_block_scoped(
        data_dir: &Path,
        workspace_cwd: &Path,
        allowed_skill_names: Option<&[String]>,
        job_code: Option<&str>,
    ) -> Option<String> {
        let mut by_name: BTreeMap<String, SkillRecord> = BTreeMap::new();
        scan_dir(
            &workspace_cwd.join(".claude").join("skills"),
            "workspace",
            &mut by_name,
        );
        scan_dir(
            &workspace_cwd.join(".agents").join("skills"),
            "workspace",
            &mut by_name,
        );
        scan_dir(&data_dir.join("skills"), "global", &mut by_name);

        let skills: Vec<SkillRecord> = by_name
            .into_values()
            .filter(|s| {
                !s.revoked
                    && !Self::is_revoked(data_dir, &s.name)
                    && allowed_skill_names.is_none_or(|list| {
                        list.iter().any(|a| a.eq_ignore_ascii_case(&s.name))
                    })
                    && (s.allowed_job_codes.is_empty()
                        || job_code.is_some_and(|code| {
                            s.allowed_job_codes
                                .iter()
                                .any(|allowed| allowed.eq_ignore_ascii_case(code))
                        }))
            })
            .collect();
        if skills.is_empty() {
            return None;
        }
        let lines: Vec<String> = skills
            .into_iter()
            .map(|s| {
                format!(
                    "- `{}` ({}@{}): {}",
                    s.name,
                    s.scope,
                    s.version.as_deref().unwrap_or("1.0.0"),
                    s.description
                )
            })
            .collect();
        Some(format!(
            "<available_skills>\nUse `activate_skill` to load full instructions for any matching skill:\n{}\n</available_skills>",
            lines.join("\n")
        ))
    }
}

fn scan_dir(root: &Path, scope: &str, out: &mut BTreeMap<String, SkillRecord>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let skill_md = p.join(SKILL_FILE);
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&skill_md) else {
            continue;
        };
        let fallback_name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "skill".to_string());
        let (metadata, instructions) = split_skill_md(&raw);
        let name = nonempty(metadata.name).unwrap_or(fallback_name);
        let revoked = metadata.revoked.unwrap_or(false) || p.join(REVOKED_MARKER).exists();
        let digest = blake3::hash(instructions.as_bytes()).to_hex().to_string();
        out.insert(
            name.clone(),
            SkillRecord {
                name,
                title: nonempty(metadata.title),
                description: metadata
                    .description
                    .unwrap_or_else(|| "Custom workspace skill".into()),
                scope: scope.to_string(),
                path: skill_md.to_string_lossy().to_string(),
                instructions: instructions.to_owned(),
                version: nonempty(metadata.version).or_else(|| Some("1.0.0".to_string())),
                content_digest: Some(digest),
                allowed_job_codes: metadata.allowed_job_codes,
                required_tools: metadata.required_tools,
                revoked,
            },
        );
    }
}

#[derive(Default, Deserialize)]
struct SkillMetadata {
    name: Option<String>,
    title: Option<String>,
    description: Option<String>,
    version: Option<String>,
    #[serde(default)]
    allowed_job_codes: Vec<String>,
    #[serde(default)]
    required_tools: Vec<String>,
    revoked: Option<bool>,
}

fn split_skill_md(raw: &str) -> (SkillMetadata, &str) {
    let raw = raw.trim_start_matches('\u{feff}').trim();
    if let Some((first, remainder)) = raw.split_once('\n')
        && first.trim_end() == "---"
    {
        let mut offset = 0;
        for line in remainder.split_inclusive('\n') {
            if matches!(line.trim_end(), "---" | "...") {
                let header = &remainder[..offset];
                let mut metadata = serde_yaml_ng::from_str(header).unwrap_or_else(|_| {
                    // Older saves could produce unquoted values containing YAML punctuation.
                    let mut legacy = SkillMetadata::default();
                    for (key, value) in header.lines().filter_map(|line| line.split_once(':')) {
                        let value = Some(value.trim().trim_matches(['\'', '"']).to_owned());
                        match key.trim().to_ascii_lowercase().as_str() {
                            "name" => legacy.name = value,
                            "title" => legacy.title = value,
                            "description" => legacy.description = value,
                            _ => {}
                        }
                    }
                    legacy
                });
                metadata.description.get_or_insert_with(String::new);
                return (metadata, remainder[offset + line.len()..].trim());
            }
            offset += line.len();
        }
    }
    (SkillMetadata::default(), raw)
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn markdown_title_and_summary(body: &str) -> (Option<&str>, String) {
    let mut lines = body.lines().map(str::trim).peekable();
    let mut heading = None;
    let mut summary = Vec::new();
    let mut fence: Option<&str> = None;
    while let Some(line) = lines.next() {
        if line.starts_with("```") || line.starts_with("~~~") {
            if fence == Some(&line[..3]) {
                fence = None;
            } else if fence.is_none() {
                fence = Some(&line[..3]);
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let atx = line
            .strip_prefix('#')
            .and_then(|rest| {
                rest.trim_start_matches('#')
                    .strip_prefix(char::is_whitespace)
            })
            .map(|text| text.trim().trim_end_matches('#').trim_end())
            .filter(|text| !text.is_empty());
        let setext = !line.is_empty()
            && lines.peek().is_some_and(|underline| {
                !underline.is_empty()
                    && (underline.bytes().all(|b| b == b'=')
                        || underline.bytes().all(|b| b == b'-'))
            });
        if let Some(text) = atx.or_else(|| setext.then_some(line)) {
            if setext {
                lines.next();
            }
            heading.get_or_insert(text);
        } else if line.is_empty() {
            if !summary.is_empty() {
                break;
            }
        } else if !line.starts_with(['<', '!']) {
            summary.push(line);
        }
    }
    (heading, summary.join(" ").chars().take(240).collect())
}

fn managed_skill_dir(data_dir: &Path, name: &Path, create: bool) -> anyhow::Result<PathBuf> {
    if create {
        fs::create_dir_all(data_dir)?;
    }
    let mut root = dunce::canonicalize(data_dir)?;
    root.push("skills");
    for dir in [root.clone(), root.join(name)] {
        if create {
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
        }
        anyhow::ensure!(
            fs::symlink_metadata(&dir)?.is_dir(),
            "Invalid skill directory"
        );
    }
    Ok(root.join(name))
}

fn sanitize_skill_slug(name: &str) -> String {
    let s: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let mut end = s.len().min(120);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let trimmed = s[..end].trim_matches('-').to_string();
    if trimmed.is_empty() {
        "custom-skill".to_string()
    } else {
        trimmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_yaml_and_plain_markdown_and_round_trips_metadata() {
        let doc = SkillRegistry::preview_upload(
            "SKILL.md",
            "\u{feff}---\r\nname: release-review\r\ntitle: 'Release: Review'\r\ndescription: >-\r\n  Verify versions\r\n  and changelogs.\r\n---\r\n# Steps\r\n\r\nRead the release notes.\r\n",
        ).unwrap();
        assert_eq!(doc.name, "release-review");
        assert_eq!(doc.title, "Release: Review");
        assert_eq!(doc.description, "Verify versions and changelogs.");
        assert!(doc.instructions.starts_with("# Steps"));

        let plain = SkillRegistry::preview_upload(
            "note.MARKDOWN",
            "# 发布检查\n\n核对版本号。\n确认变更日志。\n\n## 步骤\n运行测试。",
        )
        .unwrap();
        assert_eq!(plain.name, "发布检查");
        assert_eq!(plain.title, "发布检查");
        assert_eq!(plain.description, "核对版本号。 确认变更日志。");
        assert!(SkillRegistry::preview_upload("note.txt", "# Title").is_err());
        assert!(SkillRegistry::preview_upload("note.md", "---\nname: empty\n---\n").is_err());
        assert!(
            SkillRegistry::preview_upload("note.md", &"x".repeat(MAX_SKILL_DOCUMENT_BYTES + 1))
                .is_err()
        );

        let data = tempfile::tempdir().unwrap();
        let saved = SkillRegistry::write_skill(
            data.path(),
            &doc.name,
            Some(&doc.title),
            "Has a colon: and #hash",
            &doc.instructions,
            true,
        )
        .unwrap();
        let loaded = SkillRegistry::get_skill(data.path(), None, &doc.name).unwrap();
        assert_eq!(saved.title, loaded.title);
        assert_eq!(saved.description, loaded.description);
        assert_eq!(
            saved.instructions.replace("\r\n", "\n"),
            loaded.instructions.replace("\r\n", "\n")
        );
        assert!(
            SkillRegistry::write_skill(data.path(), &doc.name, None, "", "Replacement", true)
                .is_err()
        );
    }

    #[test]
    fn deletion_preserves_workspace_and_resources_and_restores_a_failed_change() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let saved = SkillRegistry::save_skill(data.path(), "test", "", "Original").unwrap();
        let resource = Path::new(&saved.path).with_file_name("helper.txt");
        fs::write(&resource, "Keep this").unwrap();
        let local = workspace.path().join(".agents/skills/test");
        fs::create_dir_all(&local).unwrap();
        let local_file = local.join(SKILL_FILE);
        fs::write(&local_file, "# Local instructions").unwrap();

        assert!(
            SkillRegistry::delete_skill(data.path(), "test", || anyhow::bail!("write failed"))
                .is_err()
        );
        assert!(Path::new(&saved.path).is_file());
        assert!(SkillRegistry::delete_skill(data.path(), "test", || Ok(())).unwrap());
        assert!(!SkillRegistry::should_seed_skill(data.path(), "test"));
        assert!(!SkillRegistry::delete_skill(data.path(), "test", || Ok(())).unwrap());
        assert!(resource.is_file());
        assert_eq!(
            fs::read_to_string(local_file).unwrap(),
            "# Local instructions"
        );
        assert!(SkillRegistry::get_skill(data.path(), Some(workspace.path()), "test").is_some());
    }

    #[test]
    fn skill_save_and_discovery_parses_frontmatter() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();

        let saved = SkillRegistry::save_skill(
            data.path(),
            "Weekly Health Check",
            "Run cargo test and summarize git log",
            "1. Run `cargo test`\n2. Summarize findings.",
        )
        .unwrap();
        assert_eq!(saved.name, "weekly-health-check");

        let ws_skill_dir = ws.path().join(".agents/skills/release-audit");
        std::fs::create_dir_all(&ws_skill_dir).unwrap();
        std::fs::write(
            ws_skill_dir.join("SKILL.md"),
            "---\nname: release-audit\ndescription: Verify release checklist\n---\nCheck Cargo.lock and tags.",
        )
        .unwrap();

        let catalog = SkillRegistry::format_catalog_block(data.path(), ws.path()).unwrap();
        assert!(catalog.contains("weekly-health-check"));
        assert!(catalog.contains("release-audit"));

        let loaded =
            SkillRegistry::get_skill(data.path(), Some(ws.path()), "release-audit").unwrap();
        assert!(loaded.instructions.contains("Check Cargo.lock"));
    }
}

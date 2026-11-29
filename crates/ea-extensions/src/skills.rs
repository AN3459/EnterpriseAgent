use std::collections::BTreeMap;
use std::path::Path;

use ea_protocol::SkillRecord;

pub struct SkillRegistry;

impl SkillRegistry {
    /// Discovers `SKILL.md` skills from global `<data_dir>/skills`,
    /// `<workspace>/.agents/skills`, and `<workspace>/.claude/skills`.
    pub fn list_skills(data_dir: &Path, workspace_cwd: Option<&Path>) -> Vec<SkillRecord> {
        let mut by_name: BTreeMap<String, SkillRecord> = BTreeMap::new();

        scan_dir(&data_dir.join("skills"), "global", &mut by_name);
        if let Some(ws) = workspace_cwd {
            scan_dir(&ws.join(".claude").join("skills"), "workspace", &mut by_name);
            scan_dir(&ws.join(".agents").join("skills"), "workspace", &mut by_name);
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
        let slug = sanitize_skill_slug(name);
        let dir = data_dir.join("skills").join(&slug);
        std::fs::create_dir_all(&dir)?;
        let skill_file = dir.join("SKILL.md");

        let clean_desc = description.replace('\n', " ").trim().to_string();
        let body = format!(
            "---\nname: {slug}\ndescription: {clean_desc}\n---\n\n{}\n",
            instructions.trim()
        );
        std::fs::write(&skill_file, &body)?;

        Ok(SkillRecord {
            name: slug,
            description: clean_desc,
            scope: "global".to_string(),
            path: skill_file.to_string_lossy().to_string(),
            instructions: instructions.trim().to_string(),
        })
    }

    pub fn format_catalog_block(data_dir: &Path, workspace_cwd: &Path) -> Option<String> {
        let skills = Self::list_skills(data_dir, Some(workspace_cwd));
        if skills.is_empty() {
            return None;
        }
        let lines: Vec<String> = skills
            .into_iter()
            .map(|s| format!("- `{}` ({}): {}", s.name, s.scope, s.description))
            .collect();
        Some(format!(
            "<available_skills>\nUse `activate_skill` to load full instructions for any matching skill:\n{}\n</available_skills>",
            lines.join("\n")
        ))
    }
}

fn scan_dir(root: &Path, scope: &str, out: &mut BTreeMap<String, SkillRecord>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let skill_md = p.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let fallback_name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "skill".to_string());
        let (name, description, instructions) = parse_skill_md(&raw, &fallback_name);
        out.insert(
            name.clone(),
            SkillRecord {
                name,
                description,
                scope: scope.to_string(),
                path: skill_md.to_string_lossy().to_string(),
                instructions,
            },
        );
    }
}

fn parse_skill_md(raw: &str, fallback_name: &str) -> (String, String, String) {
    let trimmed = raw.trim_start();
    if let Some(after_open) = trimmed.strip_prefix("---")
        && let Some(end_idx) = after_open.find("\n---")
    {
        let fm = &after_open[..end_idx];
        let body = after_open[end_idx + 4..].trim().to_string();
        let mut name = fallback_name.to_string();
        let mut desc = String::new();
        for line in fm.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                if key == "name" && !val.is_empty() {
                    name = val;
                } else if key == "description" {
                    desc = val;
                }
            }
        }
        return (name, desc, body);
    }

    (
        fallback_name.to_string(),
        "Custom workspace skill".to_string(),
        raw.trim().to_string(),
    )
}

fn sanitize_skill_slug(name: &str) -> String {
    let s: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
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

        let loaded = SkillRegistry::get_skill(data.path(), Some(ws.path()), "release-audit").unwrap();
        assert!(loaded.instructions.contains("Check Cargo.lock"));
    }
}

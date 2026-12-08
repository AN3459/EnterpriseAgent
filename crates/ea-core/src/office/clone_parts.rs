use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};

use super::package::{Package, rels_path, resolve_target};

/// Copies per-sheet or per-slide mutable parts while leaving shared masters, assets,
/// themes, styles and media intact. Relationship IDs stay local to each part.
pub fn clone_relationships(
    p: &mut Package,
    source: &str,
    dest: &str,
    kinds: &[&str],
) -> Result<()> {
    let mut copied = BTreeMap::from([(source.to_string(), dest.to_string())]);
    clone_relationships_inner(p, source, dest, kinds, &mut copied)
}

fn clone_relationships_inner(
    p: &mut Package,
    source: &str,
    dest: &str,
    kinds: &[&str],
    copied: &mut BTreeMap<String, String>,
) -> Result<()> {
    let Some(mut rels) = p.optional_xml(&rels_path(source))? else {
        return Ok(());
    };
    for rel in rels.elements_mut() {
        if rel.attr("TargetMode").as_deref() == Some("External") {
            continue;
        }
        let target = rel.attr("Target").context("Missing relationship target")?;
        let source_part = resolve_target(source, &target)?;
        let kind = rel.attr("Type").unwrap_or_default();
        let short_kind = kind.rsplit('/').next().unwrap_or_default();
        let mapped = if let Some(mapped) = copied.get(&source_part) {
            Some(mapped.clone())
        } else if kinds.contains(&short_kind) {
            ensure!(
                copied.len() < 256,
                "Office part has too many mutable relationships to clone"
            );
            let (stem, extension) = source_part
                .rsplit_once('.')
                .map_or((source_part.as_str(), ""), |(a, b)| (a, b));
            let prefix = format!("{}-copy", stem);
            let suffix = if extension.is_empty() {
                String::new()
            } else {
                format!(".{extension}")
            };
            let new_part = p.next_part(&prefix, &suffix);
            copied.insert(source_part.clone(), new_part.clone());
            let bytes = p.get(&source_part)?;
            p.put(&new_part, bytes);
            p.copy_type(&source_part, &new_part)?;
            if short_kind == "table" {
                let parts: Vec<String> = p
                    .names()
                    .filter(|n| n.starts_with("xl/tables/") && n.ends_with(".xml"))
                    .map(str::to_owned)
                    .collect();
                let mut max_table_id = 0u32;
                for part in parts {
                    let table = p.xml(&part)?;
                    max_table_id = max_table_id
                        .max(table.attr("id").and_then(|n| n.parse().ok()).unwrap_or(0));
                }
                let id = max_table_id
                    .checked_add(1)
                    .context("Too many workbook tables")?;
                let mut table = p.xml(&new_part)?;
                let name = format!("Table_{id}_copy");
                table.set("id", Some(&id.to_string()));
                table.set("name", Some(&name));
                table.set("displayName", Some(&name));
                p.put_xml(&new_part, &table)?;
            }
            clone_relationships_inner(p, &source_part, &new_part, kinds, copied)?;
            Some(new_part)
        } else {
            None
        };
        if let Some(mapped) = mapped {
            rel.set("Target", Some(&format!("/{mapped}")));
        } else if source.rsplit_once('/').map(|(d, _)| d) != dest.rsplit_once('/').map(|(d, _)| d) {
            rel.set("Target", Some(&format!("/{source_part}")));
        }
    }
    p.put_xml(&rels_path(dest), &rels)
}

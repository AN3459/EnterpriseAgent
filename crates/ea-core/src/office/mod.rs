mod clone_parts;
pub mod compose;
pub mod excel;
mod package;
pub mod ppt;
pub mod render;
pub mod templates;

use std::path::Path;

pub fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub fn attachment_count(path: &Path) -> Option<usize> {
    let (part, list, item) = match extension(path).as_str() {
        "xlsx" | "xlsm" => ("xl/workbook.xml", "sheets", "sheet"),
        "pptx" => (ppt::PRESENTATION, "sldIdLst", "sldId"),
        _ => return None,
    };
    let root = package::Package::open(path).ok()?.xml(part).ok()?;
    Some(root.child(list).map_or(0, |list| {
        list.elements().filter(|e| e.local() == item).count()
    }))
}

pub fn structured_preview(path: &Path) -> anyhow::Result<serde_json::Value> {
    match extension(path).as_str() {
        "xlsx" | "xlsm" => excel::preview(path),
        "csv" => excel::preview_delimited(path, false),
        "tsv" => excel::preview_delimited(path, true),
        "pptx" => Ok(serde_json::json!({
            "kind": "presentation",
            "deck": ppt::summarize_presentation(path)?,
        })),
        _ => anyhow::bail!("Structured preview is unavailable for this file type"),
    }
}

pub fn attachment_map(path: &Path, filename: &str) -> Option<String> {
    use std::fmt::Write;

    let mut details = String::new();
    let tag = match extension(Path::new(filename)).as_str() {
        "xlsx" | "xlsm" => {
            let digest = excel::summarize_workbook(path).ok()?;
            for sheet in &digest.sheets {
                writeln!(
                    details,
                    "{}: {} ({} nonempty rows × {} nonempty columns)",
                    sheet.name,
                    sheet.used_range.as_deref().unwrap_or("empty"),
                    sheet.nonempty_rows,
                    sheet.nonempty_cols
                )
                .ok()?;
            }
            for sheet in digest.sheets {
                writeln!(
                    details,
                    "{}: types {:?}; formulas {:?}; last formula {:?}; merges {:?}",
                    sheet.name,
                    sheet.columns,
                    sheet.formula_examples,
                    sheet.last_formula,
                    sheet.merges
                )
                .ok()?;
                for cell in sheet.samples {
                    write!(
                        details,
                        "{}={} | ",
                        cell.cell,
                        &cell.value[..cell.value.floor_char_boundary(70)]
                    )
                    .ok()?;
                }
                details.push('\n');
            }
            writeln!(details, "Defined names: {:?}", digest.defined_names).ok()?;
            "office_workbook_map"
        }
        "pptx" => {
            let digest = ppt::summarize_presentation(path).ok()?;
            writeln!(
                details,
                "{} slides, {} × {} EMU",
                digest.slides.len(),
                digest.width,
                digest.height
            )
            .ok()?;
            for slide in &digest.slides {
                writeln!(
                    details,
                    "{}. {} [{}], {} shapes",
                    slide.page,
                    slide.title,
                    slide.layout,
                    slide.shapes.len()
                )
                .ok()?;
            }
            for slide in digest.slides {
                writeln!(
                    details,
                    "Page {}: {:?}; notes: {}",
                    slide.page, slide.layout_warnings, slide.notes
                )
                .ok()?;
                for shape in slide.shapes {
                    writeln!(
                        details,
                        "{} {} ({:.1}%, {:.1}%, {:.1}%, {:.1}%): {}",
                        shape.shape_id,
                        shape.placeholder_type,
                        shape.x_pct,
                        shape.y_pct,
                        shape.w_pct,
                        shape.h_pct,
                        shape.text
                    )
                    .ok()?;
                }
            }
            "office_presentation_map"
        }
        _ => return None,
    };
    let name = package::escape(filename);
    let mut text = format!(
        "<{tag} name=\"{name}\">\n{}",
        package::escape(details.trim_end())
    );
    if text.len() > 2410 {
        // Cut at a full line if it is near the limit, so XML entities are never split.
        let cutoff = text[..text.floor_char_boundary(2410)]
            .rfind('\n')
            .filter(|&n| n > 2000)
            .unwrap_or_else(|| text.floor_char_boundary(2410));
        let cutoff = text[..cutoff]
            .rfind('&')
            .filter(|&i| !text[i..cutoff].contains(';'))
            .unwrap_or(cutoff);
        text.truncate(cutoff);
        text.push_str("\n… Use office_inspect for additional details.");
    }
    write!(text, "\n</{tag}>").ok()?;
    Some(text)
}

pub fn inspect(path: &Path, args: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
    match extension(path).as_str() {
        "xlsx" | "xlsm" => excel::inspect(path, args),
        "pptx" => {
            let mut deck = ppt::summarize_presentation(path)?;
            if let Some(page) = args["slide_number"].as_u64() {
                let index = page
                    .checked_sub(1)
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&i| i < deck.slides.len())
                    .ok_or_else(|| anyhow::anyhow!("Slide not found"))?;
                deck.slides = vec![deck.slides.remove(index)];
            }
            Ok(serde_json::to_value(deck)?)
        }
        "csv" | "tsv" => excel::preview_delimited(path, extension(path) == "tsv"),
        _ => anyhow::bail!("Inspect supports .xlsx, .xlsm, .pptx, .csv and .tsv"),
    }
}

pub(crate) use package::escape;

#[cfg(test)]
mod test_fixture;
#[cfg(test)]
mod tests;

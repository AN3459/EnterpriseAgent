use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{Duration, NaiveDate};
use serde::Serialize;
use serde_json::{Value, json};

use super::package::{Element, Node, Package, REL_NS, add_rel, leaf, rels_path};

const WORKBOOK: &str = "xl/workbook.xml";
const MAX_ROW: usize = 1_048_576;
const MAX_COL: usize = 16_384;

#[derive(Clone)]
struct Sheet {
    name: String,
    part: String,
}

struct Workbook {
    root: Element,
    sheets: Vec<Sheet>,
    strings: Vec<String>,
    formats: Vec<String>,
    date_1904: bool,
}

impl Workbook {
    fn open(p: &mut Package) -> Result<Self> {
        let root = p.xml(WORKBOOK)?;
        ensure!(root.local() == "workbook", "Invalid workbook root");
        let rels = p.relationships(WORKBOOK)?;
        let sheets = root
            .child("sheets")
            .context("Workbook has no sheets")?
            .elements()
            .filter(|e| e.local() == "sheet")
            .map(|sheet| {
                let rel = rels
                    .get(&sheet.rel_id().context("Sheet has no relationship")?)
                    .filter(|rel| !rel.external && rel.kind.ends_with("/worksheet"))
                    .context("Sheet has no worksheet part")?;
                Ok(Sheet {
                    name: sheet.attr("name").context("Missing sheet name")?,
                    part: rel.target.clone(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let related = |kind: &str, fallback: &str| {
            rels.values()
                .find(|rel| !rel.external && rel.kind.rsplit('/').next() == Some(kind))
                .map_or_else(|| fallback.to_owned(), |rel| rel.target.clone())
        };
        let strings = p
            .optional_xml(&related("sharedStrings", "xl/sharedStrings.xml"))?
            .map(|root| {
                root.elements()
                    .filter(|e| e.local() == "si")
                    .map(|e| inline_text(e))
                    .collect()
            })
            .unwrap_or_default();
        let formats = p
            .optional_xml(&related("styles", "xl/styles.xml"))?
            .map(|root| {
                let custom: BTreeMap<String, String> = root
                    .descendants("numFmt")
                    .into_iter()
                    .filter_map(|e| Some((e.attr("numFmtId")?, e.attr("formatCode")?)))
                    .collect();
                root.child("cellXfs")
                    .into_iter()
                    .flat_map(Element::elements)
                    .filter(|e| e.local() == "xf")
                    .map(|e| {
                        let id = e.attr("numFmtId").unwrap_or_default();
                        custom
                            .get(&id)
                            .cloned()
                            .unwrap_or_else(|| builtin_format(&id).to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let date_1904 = root
            .child("workbookPr")
            .and_then(|e| e.attr("date1904"))
            .is_some_and(|value| value == "1" || value == "true");
        Ok(Self {
            root,
            sheets,
            strings,
            formats,
            date_1904,
        })
    }

    fn sheet(&self, selector: &Value) -> Result<&Sheet> {
        if let Some(name) = selector.as_str()
            && let Some(sheet) = self.sheets.iter().find(|s| s.name == name)
        {
            return Ok(sheet);
        }
        let index = if selector.is_null() {
            Some(1)
        } else {
            selector
                .as_u64()
                .or_else(|| selector.as_str()?.parse().ok())
        };
        index
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| self.sheets.get(n as usize))
            .context("Unknown worksheet")
    }

    fn cell(
        &self,
        node: &Element,
        row: usize,
        col: usize,
        shared: Option<&BTreeMap<String, SharedFormula>>,
    ) -> Cell {
        let raw = node.child("v").map(Element::text).unwrap_or_default();
        let cell_type = node.attr("t").unwrap_or_default();
        let style = node
            .attr("s")
            .and_then(|s| s.parse::<usize>().ok())
            .and_then(|i| self.formats.get(i));
        let is_numeric = matches!(cell_type.as_str(), "" | "n") && raw.parse::<f64>().is_ok();
        let value = match cell_type.as_str() {
            "s" => raw
                .parse::<usize>()
                .ok()
                .and_then(|i| self.strings.get(i))
                .cloned()
                .unwrap_or_default(),
            "inlineStr" => node.child("is").map(inline_text).unwrap_or_default(),
            "b" if raw == "1" => "TRUE".to_string(),
            "b" if raw == "0" => "FALSE".to_string(),
            _ if is_numeric => display_number(
                &raw,
                style.map(String::as_str).unwrap_or(""),
                self.date_1904,
            ),
            _ => raw,
        };
        let formula = shared
            .and_then(|shared| formula_at(node.child("f")?, row, col, shared))
            .map(|formula| format!("={formula}"));
        Cell {
            cell: address(row, col),
            row,
            col,
            value,
            formula,
            is_numeric,
            row_span: 1,
            col_span: 1,
            merged_into: None,
        }
    }
}

fn inline_text(node: &Element) -> String {
    node.elements()
        .filter(|e| matches!(e.local(), "t" | "r"))
        .map(|e| {
            if e.local() == "t" {
                e.text()
            } else {
                e.text_content("t")
            }
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub struct Cell {
    pub cell: String,
    pub row: usize,
    pub col: usize,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    pub is_numeric: bool,
    pub row_span: usize,
    pub col_span: usize,
    pub merged_into: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SheetDigest {
    pub name: String,
    pub used_range: Option<String>,
    pub nonempty_rows: usize,
    pub nonempty_cols: usize,
    pub samples: Vec<Cell>,
    pub columns: BTreeMap<String, &'static str>,
    pub formula_examples: BTreeMap<String, String>,
    pub last_formula: Option<String>,
    pub merges: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct WorkbookDigest {
    pub sheets: Vec<SheetDigest>,
    pub defined_names: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
pub struct SheetPreview {
    pub name: String,
    pub cells: Vec<Cell>,
    pub total_rows: usize,
    pub total_cols: usize,
    pub truncated: bool,
}

pub fn coordinates(address: &str) -> Result<(usize, usize)> {
    let trimmed = address.trim();
    let split = trimmed
        .find(|c: char| !c.is_ascii_alphabetic())
        .context("Invalid Excel cell address")?;
    ensure!((1..=3).contains(&split), "Invalid Excel column");
    let col = trimmed[..split].bytes().fold(0, |col, b| {
        col * 26 + usize::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    let row: usize = trimmed[split..].parse().context("Invalid Excel row")?;
    ensure!(
        (1..=MAX_ROW).contains(&row) && col <= MAX_COL,
        "Excel cell outside worksheet bounds"
    );
    Ok((row, col))
}

pub fn column_name(mut col: usize) -> String {
    let mut name = Vec::new();
    while col > 0 {
        col -= 1;
        name.push((b'A' + (col % 26) as u8) as char);
        col /= 26;
    }
    name.into_iter().rev().collect()
}

fn address(row: usize, col: usize) -> String {
    format!("{}{row}", column_name(col))
}

#[derive(Clone, Copy)]
struct Range {
    top: usize,
    left: usize,
    bottom: usize,
    right: usize,
}

impl Range {
    fn parse(range: &str) -> Result<Self> {
        let (first, last) = range.split_once(':').unwrap_or((range, range));
        let (top, left) = coordinates(first)?;
        let (bottom, right) = coordinates(last)?;
        ensure!(bottom >= top && right >= left, "Invalid Excel range order");
        Ok(Self {
            top,
            left,
            bottom,
            right,
        })
    }
    fn contains(self, row: usize, col: usize) -> bool {
        (self.top..=self.bottom).contains(&row) && (self.left..=self.right).contains(&col)
    }
}

fn used_cells(sheet: &Element) -> impl Iterator<Item = (&Element, usize, usize)> {
    sheet
        .child("sheetData")
        .into_iter()
        .flat_map(Element::elements)
        .filter(|row| row.local() == "row")
        .flat_map(Element::elements)
        .filter(|c| c.local() == "c")
        .filter_map(|c| {
            coordinates(&c.attr("r")?)
                .ok()
                .map(|(row, col)| (c, row, col))
        })
        .filter(|(c, _, _)| {
            c.child("v").is_some() || c.child("is").is_some() || c.child("f").is_some()
        })
}

struct SharedFormula {
    row: usize,
    col: usize,
    expression: String,
}

fn shared_formulas(sheet: &Element) -> BTreeMap<String, SharedFormula> {
    used_cells(sheet)
        .filter_map(|(node, row, col)| {
            let formula = node.child("f")?;
            if formula.attr("t").as_deref() != Some("shared") {
                return None;
            }
            let expression = formula.text();
            (!expression.is_empty()).then_some((
                formula.attr("si")?,
                SharedFormula {
                    row,
                    col,
                    expression,
                },
            ))
        })
        .collect()
}

fn formula_at(
    formula: &Element,
    row: usize,
    col: usize,
    shared: &BTreeMap<String, SharedFormula>,
) -> Option<String> {
    let text = formula.text();
    if !text.is_empty() {
        return Some(text);
    }
    let base = shared.get(&formula.attr("si")?)?;
    Some(translate_formula(
        &base.expression,
        row as isize - base.row as isize,
        col as isize - base.col as isize,
    ))
}

pub(super) fn translate_formula(formula: &str, rows: isize, cols: isize) -> String {
    use regex::{Captures, Regex};
    use std::sync::LazyLock;
    // Skip strings, escaped sheet names and structured reference brackets. Shift
    // only relative coordinates, and leave function names and named references intact.
    static REF: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#""(?:[^"]|"")*"|'(?:[^']|'')*'|\[[^\]]*\]|(?<col>\$?[A-Za-z]{1,3})(?<row>\$?[1-9][0-9]{0,6})"#,
    ).unwrap()
    });
    REF.replace_all(formula, |captures: &Captures<'_>| {
        let token = captures.get(0).unwrap();
        let original = token.as_str();
        let (Some(column), Some(row)) = (captures.name("col"), captures.name("row")) else {
            return original.to_owned();
        };
        let before = formula[..token.start()].chars().next_back();
        let after = formula[token.end()..].chars().next();
        let in_identifier = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '$');
        if before.is_some_and(in_identifier)
            || after.is_some_and(|c| in_identifier(c) || matches!(c, '(' | '!'))
        {
            return original.to_owned();
        }
        let col = column.as_str();
        let row = row.as_str();
        let Ok((number, index)) = coordinates(&format!(
            "{}{}",
            col.trim_start_matches('$'),
            row.trim_start_matches('$')
        )) else {
            return original.to_owned();
        };
        let new_index = index.checked_add_signed(if col.starts_with('$') { 0 } else { cols });
        let new_number = number.checked_add_signed(if row.starts_with('$') { 0 } else { rows });
        let Some((index, number)) = new_index
            .zip(new_number)
            .filter(|&(c, r)| (1..=MAX_COL).contains(&c) && (1..=MAX_ROW).contains(&r))
        else {
            return "#REF!".to_owned();
        };
        format!(
            "{}{}{}{}",
            if col.starts_with('$') { "$" } else { "" },
            column_name(index),
            if row.starts_with('$') { "$" } else { "" },
            number
        )
    })
    .into_owned()
}

fn expand_edited_shared_formulas(sheet: &mut Element, edits: &[&Value]) {
    let edited = edits
        .iter()
        .filter_map(|p| coordinates(p["cell"].as_str()?).ok())
        .collect::<BTreeSet<_>>();
    let impacted = used_cells(sheet)
        .filter(|(_, r, c)| edited.contains(&(*r, *c)))
        .filter_map(|(c, _, _)| c.child("f")?.attr("si"))
        .collect::<BTreeSet<_>>();
    if impacted.is_empty() {
        return;
    }
    let shared = shared_formulas(sheet);
    if let Some(data) = sheet.child_mut("sheetData") {
        for cell in data
            .elements_mut()
            .flat_map(Element::elements_mut)
            .filter(|e| e.local() == "c")
        {
            let Some((row, col)) = cell.attr("r").and_then(|r| coordinates(&r).ok()) else {
                continue;
            };
            let Some(formula) = cell.child_mut("f") else {
                continue;
            };
            if formula.attr("si").is_some_and(|id| impacted.contains(&id))
                && let Some(expression) = formula_at(formula, row, col, &shared)
            {
                for attr in ["t", "si", "ref"] {
                    formula.set(attr, None);
                }
                formula.put_text(&expression);
            }
        }
    }
}

fn merges(sheet: &Element) -> impl Iterator<Item = String> {
    sheet
        .child("mergeCells")
        .into_iter()
        .flat_map(Element::elements)
        .filter_map(|e| e.attr("ref"))
}

pub fn summarize_workbook(path: &Path) -> Result<WorkbookDigest> {
    let mut p = Package::open(path)?;
    let workbook = Workbook::open(&mut p)?;
    let mut sheets = Vec::new();
    for sheet in &workbook.sheets {
        let root = p.xml(&sheet.part)?;
        let mut rows = BTreeSet::new();
        let mut cols = BTreeSet::new();
        let mut samples = Vec::new();
        let mut columns = BTreeMap::new();
        let mut formula_examples = BTreeMap::new();
        let mut last_formula = None;
        let shared = shared_formulas(&root);
        for (node, row, col) in used_cells(&root) {
            rows.insert(row);
            cols.insert(col);
            let cell = workbook.cell(node, row, col, Some(&shared));
            let column = column_name(col);
            let cell_type = if node.child("f").is_some() {
                "formula"
            } else if cell.is_numeric
                && cell.value == node.child("v").map(Element::text).unwrap_or_default()
            {
                "number"
            } else if cell.is_numeric || node.attr("t").as_deref() == Some("d") {
                "date_or_styled_num"
            } else {
                "text"
            };
            let entry = columns.entry(column.clone()).or_insert(cell_type);
            if cell_type == "formula" || *entry == "text" {
                *entry = cell_type;
            }
            if let Some(formula) = &cell.formula {
                let example: String = formula.chars().take(200).collect();
                formula_examples
                    .entry(column)
                    .or_insert_with(|| format!("{}: {}", cell.cell, example));
                last_formula = Some(format!("{}: {}", cell.cell, example));
            }
            if rows.len() <= 5 && samples.len() < 150 {
                let mut cell = cell;
                cell.value = cell.value.chars().take(160).collect();
                samples.push(cell);
            }
        }
        sheets.push(SheetDigest {
            name: sheet.name.clone(),
            used_range: rows
                .first()
                .zip(rows.last())
                .zip(cols.first().zip(cols.last()))
                .map(|((top, bottom), (left, right))| {
                    format!("{}:{}", address(*top, *left), address(*bottom, *right))
                }),
            nonempty_rows: rows.len(),
            nonempty_cols: cols.len(),
            samples,
            columns,
            formula_examples,
            last_formula,
            merges: merges(&root).take(20).collect(),
        });
    }
    let defined_names = workbook
        .root
        .child("definedNames")
        .into_iter()
        .flat_map(Element::elements)
        .filter_map(|e| Some((e.attr("name")?, e.text())))
        .collect();
    Ok(WorkbookDigest {
        sheets,
        defined_names,
    })
}

fn preview_sheet(
    workbook: &Workbook,
    sheet: &Sheet,
    xml: &Element,
    range: Range,
    formulas: bool,
) -> SheetPreview {
    let mut cells = BTreeMap::new();
    let mut total_rows = 0;
    let mut total_cols = 0;
    let shared = formulas.then(|| shared_formulas(xml));
    for (node, row, col) in used_cells(xml) {
        total_rows = total_rows.max(row);
        total_cols = total_cols.max(col);
        if range.contains(row, col) {
            cells.insert((row, col), workbook.cell(node, row, col, shared.as_ref()));
        }
    }
    for merge in merges(xml).filter_map(|a| Range::parse(&a).ok()) {
        total_rows = total_rows.max(merge.bottom);
        total_cols = total_cols.max(merge.right);
        let top = range.top.max(merge.top);
        let left = range.left.max(merge.left);
        let bottom = range.bottom.min(merge.bottom);
        let right = range.right.min(merge.right);
        if top > bottom || left > right {
            continue;
        }
        let anchor = address(merge.top, merge.left);
        for row in top..=bottom {
            for col in left..=right {
                let cell = cells.entry((row, col)).or_insert_with(|| blank(row, col));
                if row == top && col == left {
                    cell.row_span = bottom - top + 1;
                    cell.col_span = right - left + 1;
                    if row != merge.top || col != merge.left {
                        cell.merged_into = Some(anchor.clone());
                    }
                } else {
                    cell.merged_into = Some(anchor.clone());
                }
            }
        }
    }
    SheetPreview {
        name: sheet.name.clone(),
        cells: cells.into_values().collect(),
        total_rows,
        total_cols,
        truncated: total_rows > range.bottom || total_cols > range.right,
    }
}

fn blank(row: usize, col: usize) -> Cell {
    Cell {
        cell: address(row, col),
        row,
        col,
        value: String::new(),
        formula: None,
        is_numeric: false,
        row_span: 1,
        col_span: 1,
        merged_into: None,
    }
}

pub fn inspect(path: &Path, args: &Value) -> Result<Value> {
    let mut p = Package::open(path)?;
    let workbook = Workbook::open(&mut p)?;
    let sheet = workbook.sheet(&args["sheet"])?;
    let range = Range::parse(args["range"].as_str().unwrap_or("A1:O30"))?;
    ensure!(
        range.bottom - range.top < 200 && range.right - range.left < 30,
        "Inspect up to 200 rows by 30 columns at a time"
    );
    let xml = p.xml(&sheet.part)?;
    let preview = preview_sheet(
        &workbook,
        sheet,
        &xml,
        range,
        args["include_formulas"].as_bool().unwrap_or(true),
    );
    let grid: BTreeMap<_, _> = preview
        .cells
        .iter()
        .map(|cell| ((cell.row, cell.col), cell))
        .collect();
    let mut markdown = format!(
        "| Row | {} |\n| --- |{}|\n",
        (range.left..=range.right)
            .map(column_name)
            .collect::<Vec<_>>()
            .join(" | "),
        " --- |".repeat(range.right - range.left + 1)
    );
    for row in range.top..=range.bottom.min(preview.total_rows).min(range.top + 39) {
        markdown.push_str(&format!("| {row} |"));
        for col in range.left..=range.right {
            let value = grid.get(&(row, col)).map_or("", |c| c.value.as_str());
            let sample: String = value.chars().take(120).collect();
            markdown.push_str(&format!(
                " {} |",
                sample.replace('|', "\\|").replace(['\n', '\r'], " ")
            ));
        }
        markdown.push('\n');
    }
    Ok(
        json!({"kind":"workbook", "sheet":preview, "markdown":markdown, "merges":merges(&xml).take(200).collect::<Vec<_>>(),
        "sheets":workbook.sheets.iter().map(|s|&s.name).collect::<Vec<_>>()}),
    )
}

pub fn preview(path: &Path) -> Result<Value> {
    let mut p = Package::open(path)?;
    let workbook = Workbook::open(&mut p)?;
    let range = Range::parse("A1:AD200")?;
    let sheets = workbook
        .sheets
        .iter()
        .map(|sheet| {
            let xml = p.xml(&sheet.part)?;
            let mut result = preview_sheet(&workbook, sheet, &xml, range, true);
            for cell in &mut result.cells {
                cell.value = cell.value.chars().take(4096).collect();
            }
            Ok(result)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"kind":"workbook", "sheets":sheets}))
}

pub fn preview_delimited(path: &Path, tab: bool) -> Result<Value> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(if tab { b'\t' } else { b',' })
        .has_headers(false)
        .flexible(true)
        .from_path(path)?;
    let mut sheet = SheetPreview {
        name: path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        cells: Vec::new(),
        total_rows: 0,
        total_cols: 0,
        truncated: false,
    };
    for (i, record) in reader.records().enumerate() {
        let record = record?;
        sheet.total_rows = i + 1;
        sheet.total_cols = sheet.total_cols.max(record.len());
        if i < 200 {
            for (j, value) in record.iter().take(30).enumerate() {
                let mut cell = blank(i + 1, j + 1);
                cell.value = value.chars().take(4096).collect();
                cell.is_numeric = value.parse::<f64>().is_ok();
                sheet.cells.push(cell);
            }
        }
    }
    sheet.truncated = sheet.total_rows > 200 || sheet.total_cols > 30;
    Ok(json!({"kind":"workbook", "sheets":[sheet]}))
}

pub fn patch(path: &Path, dest: &Path, args: &Value) -> Result<()> {
    let mut p = Package::open(path)?;
    let mut workbook = Workbook::open(&mut p)?;
    let patches = args
        .get("cells")
        .or_else(|| args.get("patches"))
        .and_then(Value::as_array)
        .context("Supply a cells array")?;
    ensure!(
        !patches.is_empty() && patches.len() <= 5000,
        "Supply 1 to 5000 cell patches"
    );
    let mut per_sheet = BTreeMap::<String, Vec<&Value>>::new();
    for patch in patches {
        per_sheet
            .entry(workbook.sheet(&patch["sheet"])?.part.clone())
            .or_default()
            .push(patch);
    }
    for sheet in &workbook.sheets {
        let mut xml = p.xml(&sheet.part)?;
        let mut changed = false;
        if let Some(data) = xml.child_mut("sheetData") {
            // Without a formula dependency graph, conservatively invalidate every formula cache.
            for c in data
                .elements_mut()
                .flat_map(Element::elements_mut)
                .filter(|e| e.local() == "c")
            {
                if c.child("f").is_some() && c.child("v").is_some() {
                    c.remove("v");
                    changed = true;
                }
            }
        }
        if let Some(entries) = per_sheet.get(&sheet.part) {
            expand_edited_shared_formulas(&mut xml, entries);
            let data = xml
                .child_mut("sheetData")
                .context("Worksheet has no sheet data")?;
            for patch in entries {
                patch_cell(data, patch)?;
            }
            let bounds = used_cells(&xml).fold(
                None::<(usize, usize, usize, usize)>,
                |bounds, (_, row, col)| {
                    Some(
                        bounds.map_or((row, col, row, col), |(top, left, bottom, right)| {
                            (top.min(row), left.min(col), bottom.max(row), right.max(col))
                        }),
                    )
                },
            );
            if let Some(dimension) = xml.child_mut("dimension")
                && let Some((top, left, bottom, right)) = bounds
            {
                dimension.set(
                    "ref",
                    Some(&format!(
                        "{}:{}",
                        address(top, left),
                        address(bottom, right)
                    )),
                );
            }
            changed = true;
        }
        if changed {
            p.put_xml(&sheet.part, &xml)?;
        }
    }
    mark_recalc(&mut workbook.root);
    p.put_xml(WORKBOOK, &workbook.root)?;
    p.save(dest)
}

fn patch_cell(data: &mut Element, patch: &Value) -> Result<()> {
    let (row_num, col) = coordinates(patch["cell"].as_str().context("Missing cell address")?)?;
    let key = address(row_num, col);
    let row_pos = ordered_child(data, "row", row_num, |e| e.attr("r")?.parse().ok());
    if row_pos == data.children.len()
        || data.children[row_pos]
            .element()
            .and_then(|e| e.attr("r"))
            .and_then(|r| r.parse().ok())
            != Some(row_num)
    {
        data.children.insert(
            row_pos,
            Node::Element(Element::new(&data.qualified("row")).with("r", row_num.to_string())),
        );
    }
    let row = data.children[row_pos].element_mut().unwrap();
    let cell_pos = ordered_child(row, "c", col, |e| {
        coordinates(&e.attr("r")?).ok().map(|(_, col)| col)
    });
    if row
        .children
        .get(cell_pos)
        .and_then(Node::element)
        .and_then(|e| e.attr("r"))
        .as_deref()
        != Some(&key)
    {
        row.children.insert(
            cell_pos,
            Node::Element(Element::new(&row.qualified("c")).with("r", &key)),
        );
    }
    let cell = row.children[cell_pos].element_mut().unwrap();
    cell.set("t", None);
    for local in ["f", "v", "is"] {
        cell.remove(local);
    }
    if let Some(formula) = patch["formula"].as_str() {
        let formula = formula.trim().trim_start_matches('=');
        ensure!(
            !formula.is_empty() && formula.len() <= 8192,
            "Invalid Excel formula"
        );
        insert_cell_content(cell, leaf(&cell.qualified("f"), formula));
    } else {
        match patch
            .get("value")
            .context("Provide a cell value or formula")?
        {
            Value::String(value) => {
                ensure!(
                    value.chars().count() <= 32_767,
                    "Excel text exceeds cell limit"
                );
                cell.set("t", Some("inlineStr"));
                let mut inline = Element::new(&cell.qualified("is"));
                inline.push(leaf(&cell.qualified("t"), value).with("xml:space", "preserve"));
                insert_cell_content(cell, inline);
            }
            Value::Number(n) => {
                insert_cell_content(cell, leaf(&cell.qualified("v"), &n.to_string()))
            }
            Value::Bool(b) => {
                cell.set("t", Some("b"));
                insert_cell_content(cell, leaf(&cell.qualified("v"), if *b { "1" } else { "0" }));
            }
            Value::Null => (),
            _ => bail!("Excel cell values must be scalar"),
        }
    }
    Ok(())
}

fn insert_cell_content(cell: &mut Element, value: Element) {
    let i = cell
        .children
        .iter()
        .position(|n| n.element().is_some())
        .unwrap_or(cell.children.len());
    cell.children.insert(i, Node::Element(value));
}

fn ordered_child(
    node: &Element,
    name: &str,
    target: usize,
    index: impl Fn(&Element) -> Option<usize>,
) -> usize {
    node.children
        .iter()
        .position(|n| {
            n.element()
                .is_some_and(|e| e.local() != name || index(e).is_some_and(|i| i >= target))
        })
        .unwrap_or(node.children.len())
}

fn mark_recalc(root: &mut Element) {
    if root.child("calcPr").is_none() {
        let idx = root
            .children
            .iter()
            .position(|n| {
                n.element().is_some_and(|e| {
                    matches!(
                        e.local(),
                        "oleSize"
                            | "customWorkbookViews"
                            | "pivotCaches"
                            | "smartTagPr"
                            | "smartTagTypes"
                            | "webPublishing"
                            | "fileRecoveryPr"
                            | "webPublishObjects"
                            | "extLst"
                    )
                })
            })
            .unwrap_or(root.children.len());
        root.children
            .insert(idx, Node::Element(Element::new(&root.qualified("calcPr"))));
    }
    root.child_mut("calcPr")
        .unwrap()
        .set("fullCalcOnLoad", Some("1"));
}

pub fn clone_sheet(path: &Path, dest: &Path, args: &Value) -> Result<()> {
    let mut p = Package::open(path)?;
    let mut wb = Workbook::open(&mut p)?;
    let source = wb
        .sheet(args.get("source_sheet").unwrap_or(&args["sheet"]))?
        .clone();
    let name = args["new_sheet"]
        .as_str()
        .or_else(|| args["name"].as_str())
        .context("Supply new_sheet")?;
    ensure!(
        !name.trim().is_empty()
            && name.chars().count() <= 31
            && !name.contains(['[', ']', ':', '*', '?', '/', '\\'])
            && !name.starts_with('\'')
            && !name.ends_with('\'')
            && !wb
                .sheets
                .iter()
                .any(|sheet| sheet.name.eq_ignore_ascii_case(name)),
        "Invalid or duplicate worksheet name"
    );
    let part = p.next_part("xl/worksheets/sheet", ".xml");
    let bytes = p.get(&source.part)?;
    p.put(&part, bytes);
    p.copy_type(&source.part, &part)?;
    super::clone_parts::clone_relationships(
        &mut p,
        &source.part,
        &part,
        &[
            "drawing",
            "chart",
            "table",
            "comments",
            "vmlDrawing",
            "pivotTable",
        ],
    )?;
    let mut rels = p.xml(&rels_path(WORKBOOK))?;
    let id = add_rel(&mut rels, "worksheet", part.trim_start_matches("xl/"));
    p.put_xml(&rels_path(WORKBOOK), &rels)?;
    wb.root.set("xmlns:r", Some(REL_NS));
    let sheets = wb.root.child_mut("sheets").unwrap();
    let sheet_id = sheets
        .elements()
        .filter_map(|e| e.attr("sheetId")?.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    sheets.push(
        Element::new(&sheets.qualified("sheet"))
            .with("name", name)
            .with("sheetId", sheet_id.to_string())
            .with("r:id", id),
    );
    let source_index = wb
        .sheets
        .iter()
        .position(|sheet| sheet.part == source.part)
        .unwrap()
        .to_string();
    if let Some(names) = wb.root.child_mut("definedNames") {
        let copies = names
            .elements()
            .filter(|e| e.attr("localSheetId").as_deref() == Some(&source_index))
            .cloned()
            .collect::<Vec<_>>();
        for mut item in copies {
            item.set("localSheetId", Some(&wb.sheets.len().to_string()));
            let source_ref = format!("'{}'!", source.name.replace('\'', "''"));
            let target_ref = format!("'{}'!", name.replace('\'', "''"));
            item.put_text(
                &item
                    .text()
                    .replace(&source_ref, &target_ref)
                    .replace(&format!("{}!", source.name), &target_ref),
            );
            names.push(item);
        }
    }
    mark_recalc(&mut wb.root);
    p.put_xml(WORKBOOK, &wb.root)?;
    p.save(dest)
}

fn builtin_format(id: &str) -> &'static str {
    match id {
        "1" => "0",
        "2" => "0.00",
        "3" => "#,##0",
        "4" => "#,##0.00",
        "9" => "0%",
        "10" => "0.00%",
        "11" => "0.00E+00",
        "14" | "15" | "16" | "17" | "27" | "30" | "36" | "50" | "57" => "yyyy-mm-dd",
        "18" | "19" | "20" | "21" | "45" | "46" | "47" => "hh:mm:ss",
        "22" => "yyyy-mm-dd hh:mm:ss",
        "37" | "38" => "#,##0",
        "39" | "40" => "#,##0.00",
        _ => "",
    }
}

fn display_number(raw: &str, format: &str, date_1904: bool) -> String {
    let Ok(number) = raw.parse::<f64>() else {
        return raw.to_owned();
    };
    if !number.is_finite() || format.is_empty() || format.eq_ignore_ascii_case("general") {
        return raw.to_owned();
    }
    let format = format.split(';').next().unwrap_or_default();
    let lower = format.to_ascii_lowercase();
    let is_date = lower.contains("yy")
        || lower.contains("dd")
        || lower.contains("m/d")
        || lower.contains("d/m");
    let is_time = lower.contains("h:") || lower.contains("hh") || lower.contains("ss");
    if is_date || is_time {
        let (year, month, day) = if date_1904 {
            (1904, 1, 1)
        } else {
            (1899, 12, 31)
        };
        let days = number.floor() as i64 - i64::from(!date_1904 && number >= 60.0);
        let date = NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|d| d.checked_add_signed(Duration::try_days(days)?));
        let seconds = ((number.rem_euclid(1.0) * 86400.0).round() as u32) % 86400;
        let time = format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        );
        return match (is_date, date, is_time) {
            (true, Some(date), true) => format!("{date} {time}"),
            (true, Some(date), false) => date.to_string(),
            (false, _, true) => time,
            _ => raw.to_owned(),
        };
    }
    let decimals = format
        .split_once('.')
        .map_or(0, |(_, tail)| {
            tail.chars()
                .take_while(|ch| matches!(ch, '0' | '#'))
                .count()
        })
        .min(12);
    let percent = format.contains('%');
    if lower.contains("e+") || lower.contains("e-") {
        return format!("{number:.decimals$e}");
    }
    if !format.contains('0') && !format.contains('#') {
        return raw.to_owned();
    }
    let value = if percent { number * 100.0 } else { number };
    let mut rendered = format!("{value:.decimals$}");
    if format.contains(',') {
        let (whole, fraction) = rendered.split_once('.').unwrap_or((rendered.as_str(), ""));
        let digits = whole.trim_start_matches('-');
        let mut grouped = String::new();
        if whole.starts_with('-') {
            grouped.push('-');
        }
        for (i, digit) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(digit);
        }
        if !fraction.is_empty() {
            grouped.push('.');
            grouped.push_str(fraction);
        }
        rendered = grouped;
    }
    if let Some(currency) = format
        .chars()
        .find(|ch| matches!(ch, '$' | '¥' | '€' | '£'))
    {
        rendered.insert(0, currency);
    }
    if percent {
        rendered.push('%');
    }
    rendered
}

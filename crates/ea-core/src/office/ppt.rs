use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::package::{Element, Node, Package, REL_NS, add_rel, leaf, rels_path};

pub const PRESENTATION: &str = "ppt/presentation.xml";
pub const P_NS: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
pub const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LayoutSlot {
    pub kind: String,
    pub index: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Layout {
    pub name: String,
    pub kind: String,
    pub slots: Vec<LayoutSlot>,
    #[serde(skip)]
    pub part: String,
}

#[derive(Clone)]
pub(super) struct Slide {
    pub part: String,
    pub id: String,
}

pub(super) struct Deck {
    pub root: Element,
    pub width: f64,
    pub height: f64,
    pub slides: Vec<Slide>,
}

impl Deck {
    pub(super) fn open(p: &mut Package) -> Result<Self> {
        let root = p.xml(PRESENTATION)?;
        ensure!(root.local() == "presentation", "Invalid PowerPoint root");
        let size = root.child("sldSz");
        let width = size.map_or(12192000.0, |s| number(s, "cx").max(1.0));
        let height = size.map_or(6858000.0, |s| number(s, "cy").max(1.0));
        let rels = p.relationships(PRESENTATION)?;
        let slides = root
            .child("sldIdLst")
            .into_iter()
            .flat_map(Element::elements)
            .filter(|e| e.local() == "sldId")
            .map(|e| {
                let id = e.rel_id().context("Slide relationship not found")?;
                let part = rels
                    .get(&id)
                    .filter(|r| !r.external && r.kind.ends_with("/slide"))
                    .context("Slide part not found")?
                    .target
                    .clone();
                ensure!(p.has(&part), "Slide part not found");
                Ok(Slide { part, id })
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(slides.len() <= 500, "Presentation exceeds 500 slides");
        Ok(Self {
            root,
            width,
            height,
            slides,
        })
    }
}

pub fn layouts(p: &mut Package) -> Result<Vec<Layout>> {
    let parts: Vec<_> = p
        .names()
        .filter(|n| n.starts_with("ppt/slideLayouts/") && n.ends_with(".xml"))
        .map(str::to_owned)
        .collect();
    parts
        .into_iter()
        .map(|part| {
            let xml = p.xml(&part)?;
            ensure!(xml.local() == "sldLayout", "Invalid slide layout");
            let name = xml
                .child("cSld")
                .and_then(|e| e.attr("name"))
                .or_else(|| xml.attr("matchingName"))
                .unwrap_or_else(|| part.rsplit('/').next().unwrap_or(&part).to_owned());
            let slots = xml
                .descendants("sp")
                .into_iter()
                .filter_map(|shape| {
                    let ph = shape.descendants("ph").into_iter().next()?;
                    Some(LayoutSlot {
                        kind: ph.attr("type").unwrap_or_else(|| "body".into()),
                        index: ph.attr("idx"),
                        name: shape
                            .descendants("cNvPr")
                            .first()
                            .and_then(|n| n.attr("name"))
                            .unwrap_or_default(),
                    })
                })
                .collect();
            Ok(Layout {
                name,
                kind: xml.attr("type").unwrap_or_default(),
                slots,
                part,
            })
        })
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct Shape {
    pub shape_id: String,
    pub name: String,
    pub placeholder_type: String,
    pub x_pct: f64,
    pub y_pct: f64,
    pub w_pct: f64,
    pub h_pct: f64,
    pub pt: f64,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub table: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chart_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SlideDigest {
    pub page: usize,
    pub title: String,
    pub layout: String,
    pub notes: String,
    pub shapes: Vec<Shape>,
    pub layout_warnings: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct DeckDigest {
    pub aspect_ratio: f64,
    pub width: u64,
    pub height: u64,
    pub layouts: Vec<Layout>,
    pub slides: Vec<SlideDigest>,
}

pub fn summarize_presentation(path: &Path) -> Result<DeckDigest> {
    let mut p = Package::open(path)?;
    let deck = Deck::open(&mut p)?;
    let layouts = layouts(&mut p)?;
    let mut slides = Vec::with_capacity(deck.slides.len());
    for (i, slide) in deck.slides.iter().enumerate() {
        slides.push(slide_digest(&mut p, &deck, &layouts, slide, i + 1)?);
    }
    Ok(DeckDigest {
        aspect_ratio: deck.width / deck.height,
        width: deck.width as u64,
        height: deck.height as u64,
        layouts,
        slides,
    })
}

fn slide_digest(
    p: &mut Package,
    deck: &Deck,
    layouts: &[Layout],
    slide: &Slide,
    page: usize,
) -> Result<SlideDigest> {
    let xml = p.xml(&slide.part)?;
    let rels = p.relationships(&slide.part)?;
    let related = |kind: &str| {
        rels.values()
            .find(|r| !r.external && r.kind.rsplit('/').next() == Some(kind))
    };
    let layout = related("slideLayout").and_then(|r| layouts.iter().find(|x| x.part == r.target));
    let layout_xml = layout.map(|x| p.xml(&x.part)).transpose()?;
    let master_xml = if let Some(layout) = layout {
        let rels = p.relationships(&layout.part)?;
        rels.values()
            .find(|r| !r.external && r.kind.ends_with("/slideMaster"))
            .map(|r| p.xml(&r.target))
            .transpose()?
    } else {
        None
    };
    let mut shapes = Vec::new();
    if let Some(tree) = xml.child("cSld").and_then(|x| x.child("spTree")) {
        collect_shapes(tree, None, None, &mut shapes);
    }
    let mut result = Vec::with_capacity(shapes.len());
    for (node, parent_id, transform) in shapes.into_iter().take(500) {
        let Some(meta) = shape_meta(node) else {
            continue;
        };
        if meta.attr("hidden").as_deref() == Some("1") {
            continue;
        }
        let ph = placeholder(node);
        let inherited = ph.and_then(|ph| {
            layout_xml
                .as_ref()
                .and_then(|l| matching_placeholder(l, ph))
        });
        let master = ph.and_then(|ph| {
            master_xml
                .as_ref()
                .and_then(|l| matching_placeholder(l, ph))
        });
        let shape_id = meta.attr("id").unwrap_or_default();
        let rect = shape_rect(node)
            .or_else(|| inherited.and_then(shape_rect))
            .or_else(|| master.and_then(shape_rect));
        let rect = rect
            .map(|rect| transform.map_or(rect, |t| t.map(rect)))
            .unwrap_or_default();
        let table = node
            .descendants("tbl")
            .first()
            .map(|table| {
                table
                    .elements()
                    .filter(|e| e.local() == "tr")
                    .take(200)
                    .map(|row| {
                        row.elements()
                            .filter(|e| e.local() == "tc")
                            .take(30)
                            .map(|e| paragraph_text(e))
                            .collect()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let kind = ph.and_then(|p| p.attr("type")).unwrap_or_else(|| {
            if !node.descendants("tbl").is_empty() {
                "tbl"
            } else if !node.descendants("chart").is_empty() {
                "chart"
            } else if node.local() == "pic" {
                "pic"
            } else {
                "shape"
            }
            .into()
        });
        let chart_title = node
            .descendants("chart")
            .first()
            .and_then(|e| e.rel_id())
            .and_then(|id| rels.get(&id))
            .filter(|r| !r.external)
            .map(|r| p.xml(&r.target))
            .transpose()?
            .and_then(|x| x.descendants("title").first().map(|e| e.text_content("t")))
            .filter(|t| !t.is_empty());
        let pt = font_size(node)
            .or_else(|| inherited.and_then(font_size))
            .or_else(|| master.and_then(font_size))
            .unwrap_or(if matches!(kind.as_str(), "title" | "ctrTitle") {
                32.0
            } else {
                18.0
            });
        result.push(Shape {
            shape_id,
            name: meta.attr("name").unwrap_or_default(),
            placeholder_type: kind,
            x_pct: 100.0 * rect.x / deck.width,
            y_pct: 100.0 * rect.y / deck.height,
            w_pct: 100.0 * rect.w / deck.width,
            h_pct: 100.0 * rect.h / deck.height,
            pt,
            text: paragraph_text(node).chars().take(4000).collect(),
            table,
            chart_title,
            parent_id,
        });
    }
    let title = result
        .iter()
        .find(|s| matches!(s.placeholder_type.as_str(), "title" | "ctrTitle") && !s.text.is_empty())
        .or_else(|| result.iter().find(|s| !s.text.is_empty()))
        .map(|s| s.text.lines().next().unwrap_or_default().to_owned())
        .unwrap_or_default();
    let notes = related("notesSlide")
        .map(|r| p.xml(&r.target))
        .transpose()?
        .map(|xml| {
            xml.descendants("sp")
                .into_iter()
                .filter(|shape| {
                    placeholder(shape).and_then(|ph| ph.attr("type")).as_deref() == Some("body")
                })
                .map(paragraph_text)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    let layout_warnings = warnings(&result, deck.width, deck.height);
    Ok(SlideDigest {
        page,
        title,
        layout: layout.map(|l| l.name.clone()).unwrap_or_default(),
        notes,
        shapes: result,
        layout_warnings,
    })
}

#[derive(Clone, Copy, Default)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Clone, Copy)]
struct Transform {
    frame: Rect,
    children: Rect,
}

impl Transform {
    fn map(self, rect: Rect) -> Rect {
        let sx = self.frame.w / self.children.w.max(1.0);
        let sy = self.frame.h / self.children.h.max(1.0);
        Rect {
            x: self.frame.x + (rect.x - self.children.x) * sx,
            y: self.frame.y + (rect.y - self.children.y) * sy,
            w: rect.w * sx,
            h: rect.h * sy,
        }
    }
}

fn xfrm(node: &Element) -> Option<&Element> {
    node.child("spPr")
        .or_else(|| node.child("grpSpPr"))
        .and_then(|p| p.child("xfrm"))
        .or_else(|| node.child("xfrm"))
}

fn rect_of(node: &Element, off: &str, ext: &str) -> Option<Rect> {
    let (start, size) = (node.child(off)?, node.child(ext)?);
    Some(Rect {
        x: number(start, "x"),
        y: number(start, "y"),
        w: number(size, "cx"),
        h: number(size, "cy"),
    })
}

fn shape_rect(node: &Element) -> Option<Rect> {
    rect_of(xfrm(node)?, "off", "ext")
}

pub(super) fn graphic_slot(layout: &Element, kinds: &[&str]) -> Option<([i64; 4], String)> {
    layout.descendants("sp").into_iter().find_map(|shape| {
        let placeholder = placeholder(shape)?;
        let kind = placeholder.attr("type")?;
        if !kinds.contains(&kind.as_str()) {
            return None;
        }
        let rect = shape_rect(shape)?;
        let mut element = Element::new("p:ph").with("type", kind);
        if let Some(index) = placeholder.attr("idx") {
            element.set("idx", Some(&index));
        }
        let xml = String::from_utf8(element.bytes().ok()?).ok()?;
        Some((
            [rect.x as i64, rect.y as i64, rect.w as i64, rect.h as i64],
            xml.split_once("?>")?.1.into(),
        ))
    })
}

fn collect_shapes<'a>(
    tree: &'a Element,
    parent: Option<String>,
    transform: Option<Transform>,
    output: &mut Vec<(&'a Element, Option<String>, Option<Transform>)>,
) {
    for node in tree
        .elements()
        .filter(|x| matches!(x.local(), "sp" | "pic" | "graphicFrame" | "cxnSp" | "grpSp"))
    {
        output.push((node, parent.clone(), transform));
        if node.local() == "grpSp" {
            let id = shape_meta(node).and_then(|meta| meta.attr("id"));
            let mapping = xfrm(node).and_then(|x| {
                let frame = rect_of(x, "off", "ext")?;
                Some(Transform {
                    frame: transform.map_or(frame, |t| t.map(frame)),
                    children: rect_of(x, "chOff", "chExt")?,
                })
            });
            collect_shapes(node, id, mapping.or(transform), output);
        }
    }
}

fn shape_meta(node: &Element) -> Option<&Element> {
    node.elements()
        .find(|n| n.local().starts_with("nv"))?
        .child("cNvPr")
}

fn placeholder(node: &Element) -> Option<&Element> {
    node.elements()
        .find(|n| n.local().starts_with("nv"))?
        .child("nvPr")?
        .child("ph")
}

fn matching_placeholder<'a>(xml: &'a Element, ph: &Element) -> Option<&'a Element> {
    let shapes = xml.descendants("sp");
    if let Some(idx) = ph.attr("idx")
        && let Some(shape) = shapes
            .iter()
            .find(|shape| placeholder(shape).and_then(|x| x.attr("idx")).as_ref() == Some(&idx))
    {
        return Some(shape);
    }
    let kind = ph.attr("type").unwrap_or_else(|| "body".into());
    shapes.into_iter().find(|shape| {
        placeholder(shape).is_some_and(|x| x.attr("type").unwrap_or_else(|| "body".into()) == kind)
    })
}

fn paragraph_text(node: &Element) -> String {
    node.descendants("p")
        .into_iter()
        .map(|p| {
            let mut rendered = String::new();
            for e in p.elements() {
                if e.local() == "br" {
                    rendered.push('\n');
                } else {
                    rendered.push_str(&e.text_content("t"));
                }
            }
            rendered
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn font_size(node: &Element) -> Option<f64> {
    for local in ["rPr", "defRPr", "endParaRPr"] {
        if let Some(size) = node
            .descendants(local)
            .into_iter()
            .find_map(|e| e.attr("sz")?.parse::<f64>().ok())
        {
            return Some(size / 100.0);
        }
    }
    None
}

fn number(e: &Element, key: &str) -> f64 {
    e.attr(key)
        .and_then(|x| x.parse::<f64>().ok())
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
}

fn warnings(shapes: &[Shape], width: f64, height: f64) -> Vec<String> {
    let text: Vec<_> = shapes
        .iter()
        .filter(|s| {
            !s.text.trim().is_empty()
                && s.w_pct > 0.0
                && s.h_pct > 0.0
                && s.table.is_empty()
                && !matches!(s.placeholder_type.as_str(), "sldNum" | "dt" | "ftr")
        })
        .collect();
    let mut warnings = Vec::new();
    for (i, s) in text.iter().enumerate() {
        let usable_width = (s.w_pct / 100.0 * width / 12700.0 - 10.0).max(1.0);
        let available_height = s.h_pct / 100.0 * height / 12700.0;
        let lines: f64 = s
            .text
            .lines()
            .map(|line| {
                let count: f64 = line
                    .chars()
                    .map(|c| if c.is_ascii() { 0.55 } else { 1.0 })
                    .sum();
                (count * s.pt / usable_width).ceil().max(1.0)
            })
            .sum();
        if lines * s.pt * 1.18 > available_height * 1.15 {
            warnings.push(format!("overflow_risk: shape {} ({})", s.shape_id, s.name));
        }
        for other in text.iter().skip(i + 1) {
            let w = (s.x_pct + s.w_pct).min(other.x_pct + other.w_pct) - s.x_pct.max(other.x_pct);
            let h = (s.y_pct + s.h_pct).min(other.y_pct + other.h_pct) - s.y_pct.max(other.y_pct);
            if w > 0.0
                && h > 0.0
                && w * h > 0.45 * (s.w_pct * s.h_pct).min(other.w_pct * other.h_pct)
            {
                warnings.push(format!(
                    "overlap_risk: shapes {} and {}",
                    s.shape_id, other.shape_id
                ));
            }
            if warnings.len() >= 80 {
                return warnings;
            }
        }
    }
    warnings
}

pub fn patch(path: &Path, dest: &Path, args: &Value) -> Result<()> {
    let mut p = Package::open(path)?;
    let mut deck = Deck::open(&mut p)?;
    let mut edits = BTreeMap::<usize, Vec<&Value>>::new();
    for entry in args["shapes"].as_array().into_iter().flatten() {
        edits
            .entry(page(entry, deck.slides.len())?)
            .or_default()
            .push(entry);
    }
    if args.get("slide_number").is_some()
        && (args.get("shape_id").is_some() || args.get("notes").is_some())
    {
        edits
            .entry(page(args, deck.slides.len())?)
            .or_default()
            .push(args);
    }
    let tokens = args["replace_tokens"].as_object();
    if edits.is_empty()
        && tokens.is_none()
        && !["clone_slide", "delete_slide", "reorder_slides"]
            .iter()
            .any(|key| args.get(key).is_some())
    {
        anyhow::bail!("Supply a shape, token, or slide edit");
    }
    for (i, slide) in deck.slides.iter().enumerate() {
        let selected = edits.get(&(i + 1));
        if selected.is_none() && tokens.is_none() {
            continue;
        }
        let mut xml = p.xml(&slide.part)?;
        let mut notes = None;
        let mut changes = false;
        if let Some(tokens) = tokens {
            changes = replace_tokens(&mut xml, tokens);
        }
        for entry in selected.into_iter().flatten() {
            if let Some(text) = entry["notes"].as_str() {
                notes = Some(text);
            }
            let id = entry["shape_id"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| entry["shape_id"].as_u64().map(|n| n.to_string()));
            if let Some(id) = id {
                let shape = find_shape(&mut xml, &id).context("Shape not found")?;
                let autofit = entry["autofit"]
                    .as_bool()
                    .or_else(|| args["autofit"].as_bool())
                    .unwrap_or(false);
                if let Some(text) = entry["text"].as_str() {
                    let body = shape
                        .child_mut("txBody")
                        .context("Shape has no text body")?;
                    patch_text(body, text, autofit);
                    changes = true;
                }
                if let Some(cells) = entry["table_cells"].as_array() {
                    for cell in cells {
                        patch_table_cell(shape, cell, autofit)?;
                    }
                    changes = true;
                }
            }
        }
        if changes {
            p.put_xml(&slide.part, &xml)?;
        }
        if let Some(notes) = notes {
            super::compose::write_notes(&mut p, &slide.part, notes)?;
        }
        if let Some(tokens) = tokens {
            if let Some(part) = p
                .relationships(&slide.part)?
                .values()
                .find(|r| !r.external && r.kind.ends_with("/notesSlide"))
                .map(|r| r.target.clone())
            {
                let mut xml = p.xml(&part)?;
                if replace_tokens(&mut xml, tokens) {
                    p.put_xml(&part, &xml)?;
                }
            }
        }
    }
    if let Some(copy) = args.get("clone_slide") {
        let source = if let Some(n) = copy.as_u64() {
            n as usize
        } else {
            page(copy, deck.slides.len())?
        };
        ensure!((1..=deck.slides.len()).contains(&source), "Unknown slide");
        let dest_part = p.next_part("ppt/slides/slide", ".xml");
        let original = deck.slides[source - 1].part.clone();
        let bytes = p.get(&original)?;
        p.put(&dest_part, bytes);
        p.copy_type(&original, &dest_part)?;
        super::clone_parts::clone_relationships(
            &mut p,
            &original,
            &dest_part,
            &["notesSlide", "chart", "comments", "package"],
        )?;
        let after = copy["after"].as_u64().map(|x| x as usize).unwrap_or(source);
        ensure!(after <= deck.slides.len(), "Unknown insertion position");
        append_slide(&mut p, &mut deck.root, &dest_part, Some(after))?;
        deck.slides = current_slides(&mut p, &deck.root)?;
    }
    if let Some(delete) = args.get("delete_slide") {
        let n = delete
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or(page(delete, deck.slides.len()).unwrap_or(0));
        ensure!(
            (1..=deck.slides.len()).contains(&n),
            "Invalid slide deletion"
        );
        let id = &deck.slides[n - 1].id;
        deck.root
            .child_mut("sldIdLst")
            .unwrap()
            .children
            .retain(|x| x.element().and_then(Element::rel_id).as_ref() != Some(id));
        let rel_part = rels_path(PRESENTATION);
        let mut rels = p.xml(&rel_part)?;
        rels.children
            .retain(|x| x.element().and_then(|e| e.attr("Id")).as_ref() != Some(id));
        p.put_xml(&rel_part, &rels)?;
        deck.slides.remove(n - 1);
    }
    if let Some(order) = args["reorder_slides"].as_array() {
        let order = order
            .iter()
            .map(|n| {
                n.as_u64()
                    .map(|n| n as usize)
                    .context("Invalid slide order")
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(
            order.len() == deck.slides.len()
                && order
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .eq(1..=deck.slides.len()),
            "Provide a complete permutation of slide numbers"
        );
        let list = deck
            .root
            .child_mut("sldIdLst")
            .context("Slide list missing")?;
        let entries = list
            .elements()
            .filter(|e| e.local() == "sldId")
            .cloned()
            .collect::<Vec<_>>();
        list.children = order
            .iter()
            .map(|n| Node::Element(entries[n - 1].clone()))
            .collect();
    }
    if ["clone_slide", "delete_slide", "reorder_slides"]
        .iter()
        .any(|name| args.get(name).is_some())
    {
        p.put_xml(PRESENTATION, &deck.root)?;
    }
    p.save(dest)
}

pub(super) fn current_slides(p: &mut Package, root: &Element) -> Result<Vec<Slide>> {
    let rels = p.relationships(PRESENTATION)?;
    root.child("sldIdLst")
        .into_iter()
        .flat_map(Element::elements)
        .filter(|e| e.local() == "sldId")
        .map(|e| {
            let id = e.rel_id().context("Missing slide ID")?;
            let part = rels
                .get(&id)
                .context("Missing slide relationship")?
                .target
                .clone();
            Ok(Slide { part, id })
        })
        .collect()
}

pub(super) fn append_slide(
    p: &mut Package,
    root: &mut Element,
    part: &str,
    after: Option<usize>,
) -> Result<()> {
    let rel_part = rels_path(PRESENTATION);
    let mut rels = p.xml(&rel_part)?;
    let id = add_rel(&mut rels, "slide", part.trim_start_matches("ppt/"));
    p.put_xml(&rel_part, &rels)?;
    root.set("xmlns:r", Some(REL_NS));
    if root.child("sldIdLst").is_none() {
        let name = root.qualified("sldIdLst");
        let pos = root
            .children
            .iter()
            .position(|node| {
                node.element()
                    .is_some_and(|e| matches!(e.local(), "sldSz" | "notesSz"))
            })
            .unwrap_or(root.children.len());
        root.children
            .insert(pos, Node::Element(Element::new(&name)));
    }
    let list = root.child_mut("sldIdLst").unwrap();
    let slide_id = list
        .elements()
        .filter_map(|e| e.attr("id")?.parse::<u32>().ok())
        .max()
        .unwrap_or(255)
        .checked_add(1)
        .context("Too many slide IDs")?;
    let pos = after
        .and_then(|after| {
            list.children
                .iter()
                .enumerate()
                .filter(|(_, node)| node.element().is_some_and(|e| e.local() == "sldId"))
                .nth(after)
                .map(|(i, _)| i)
        })
        .unwrap_or(list.children.len());
    list.children.insert(
        pos,
        Node::Element(
            Element::new(&list.qualified("sldId"))
                .with("id", slide_id.to_string())
                .with("r:id", id),
        ),
    );
    Ok(())
}

fn page(args: &Value, total: usize) -> Result<usize> {
    let n = args
        .get("slide_number")
        .or_else(|| args.get("page"))
        .and_then(Value::as_u64)
        .context("Provide slide_number")? as usize;
    ensure!((1..=total).contains(&n), "Unknown slide number");
    Ok(n)
}

fn find_shape<'a>(root: &'a mut Element, id: &str) -> Option<&'a mut Element> {
    if matches!(
        root.local(),
        "sp" | "graphicFrame" | "pic" | "cxnSp" | "grpSp"
    ) && shape_meta(root).and_then(|e| e.attr("id")).as_deref() == Some(id)
    {
        return Some(root);
    }
    root.elements_mut().find_map(|e| find_shape(e, id))
}

fn replace_tokens(root: &mut Element, values: &serde_json::Map<String, Value>) -> bool {
    if root.local() == "p" {
        let before = paragraph_text(root);
        let mut text = before.clone();
        for (key, value) in values {
            if let Some(value) = value.as_str() {
                text = text.replace(key, value);
            }
        }
        return text != before && {
            if let Some(single) = root
                .elements_mut()
                .find(|e| e.local() == "r")
                .and_then(|r| r.child_mut("t"))
                && single.text() == before
                && !text.contains('\n')
            {
                single.put_text(&text);
            } else {
                let mut body = Element::new("p:txBody");
                body.push(root.clone());
                patch_text(&mut body, &text, false);
                // Replacement paragraphs are expanded by the containing text body below.
                *root = body.elements().find(|e| e.local() == "p").unwrap().clone();
            }
            true
        };
    }
    if root.local() == "txBody" {
        let mut changed = false;
        let mut rewritten = Vec::new();
        for node in std::mem::take(&mut root.children) {
            let Some(par) = node.element().filter(|e| e.local() == "p") else {
                rewritten.push(node);
                continue;
            };
            let before = paragraph_text(par);
            let mut after = before.clone();
            for (key, value) in values {
                if let Some(value) = value.as_str() {
                    after = after.replace(key, value);
                }
            }
            if before == after {
                rewritten.push(node);
            } else {
                let mut body = Element::new("p:txBody");
                body.push(par.clone());
                patch_text(&mut body, &after, false);
                rewritten.extend(body.children);
                changed = true;
            }
        }
        root.children = rewritten;
        return changed;
    }
    root.elements_mut().fold(false, |changed, child| {
        replace_tokens(child, values) || changed
    })
}

pub(super) fn patch_text(body: &mut Element, text: &str, autofit: bool) {
    let first = body.child("p");
    let ppr = first.and_then(|p| p.child("pPr")).cloned();
    let rpr = first
        .and_then(|p| p.descendants("rPr").into_iter().next())
        .cloned();
    let end = first.and_then(|p| p.child("endParaRPr")).cloned();
    let paragraph = first.map_or_else(|| "a:p".to_owned(), |p| p.name().to_owned());
    let run_name = first.map_or_else(|| "a:r".to_owned(), |p| p.qualified("r"));
    let text_name = first.map_or_else(|| "a:t".to_owned(), |p| p.qualified("t"));
    body.remove("p");
    for line in text.split('\n') {
        let mut p = Element::new(&paragraph);
        if let Some(ppr) = &ppr {
            p.push(ppr.clone());
        }
        let mut run = Element::new(&run_name);
        if let Some(rpr) = &rpr {
            run.push(rpr.clone());
        }
        run.push(leaf(&text_name, line.trim_end_matches('\r')));
        p.push(run);
        if let Some(end) = &end {
            p.push(end.clone());
        }
        body.push(p);
    }
    if autofit && let Some(props) = body.child_mut("bodyPr") {
        for name in ["noAutofit", "normAutofit", "spAutoFit"] {
            props.remove(name);
        }
        let idx = props
            .children
            .iter()
            .position(|e| {
                e.element()
                    .is_some_and(|e| matches!(e.local(), "scene3d" | "sp3d" | "flatTx" | "extLst"))
            })
            .unwrap_or(props.children.len());
        props.children.insert(
            idx,
            Node::Element(Element::new(&props.qualified("normAutofit")).with("fontScale", "85000")),
        );
    }
}

fn patch_table_cell(shape: &mut Element, cell: &Value, autofit: bool) -> Result<()> {
    fn table(root: &mut Element) -> Option<&mut Element> {
        if root.local() == "tbl" {
            Some(root)
        } else {
            root.elements_mut().find_map(table)
        }
    }
    let row = cell["row"]
        .as_u64()
        .and_then(|n| n.checked_sub(1))
        .context("Supply a 1-based table row")? as usize;
    let col = cell["col"]
        .as_u64()
        .and_then(|n| n.checked_sub(1))
        .context("Supply a 1-based table column")? as usize;
    let table = table(shape).context("Shape has no table")?;
    let cell_xml = table
        .elements_mut()
        .filter(|e| e.local() == "tr")
        .nth(row)
        .and_then(|row| row.elements_mut().filter(|e| e.local() == "tc").nth(col))
        .and_then(|cell| cell.child_mut("txBody"))
        .context("Table cell not found")?;
    patch_text(
        cell_xml,
        cell["text"].as_str().context("Provide table text")?,
        autofit,
    );
    Ok(())
}

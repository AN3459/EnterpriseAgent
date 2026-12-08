use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::package::{Element, Node, Package, REL_NS, add_rel, escape, fresh_rels, rels_path};
use super::ppt::{A_NS, Deck, Layout, P_NS, PRESENTATION, append_slide, layouts, patch_text};

const MASTER: &str = "ppt/slideMasters/slideMaster1.xml";
const THEME: &str = "ppt/theme/theme1.xml";
const CT: &str = "application/vnd.openxmlformats-officedocument.presentationml";
const CHART_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
const COLOR_MAP: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;
const OVERRIDE: &str = r#"<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"#;
const GROUP: &str = r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#;
const FONT: &str = r#"<a:latin typeface="Inter"/><a:ea typeface="PingFang SC"/>"#;

pub const SEMANTIC_LAYOUTS: [&str; 11] = [
    "cover",
    "agenda",
    "section_divider",
    "key_takeaways",
    "two_column",
    "three_cards",
    "kpi_metrics",
    "data_table",
    "native_chart",
    "timeline",
    "closing",
];

#[derive(Clone, Copy)]
struct Palette {
    bg: &'static str,
    ink: &'static str,
    accent: &'static str,
    card: &'static str,
    secondary: &'static str,
}

fn palette(id: &str) -> Palette {
    match id {
        "sand_editorial" => Palette {
            bg: "FAF7F0",
            ink: "2D2924",
            accent: "8B4C37",
            card: "EFE5D6",
            secondary: "665742",
        },
        "slate_executive" => Palette {
            bg: "182331",
            ink: "F2F5F8",
            accent: "84C9D7",
            card: "283B4E",
            secondary: "B9CCDC",
        },
        _ => Palette {
            bg: "F3F7FC",
            ink: "14294A",
            accent: "184AA3",
            card: "E0EBFA",
            secondary: "38567D",
        },
    }
}

fn root(name: &str, attrs: &str, content: &str) -> String {
    format!(
        r#"<p:{name} xmlns:p="{P_NS}" xmlns:a="{A_NS}" xmlns:r="{REL_NS}" {attrs}>{content}</p:{name}>"#
    )
}

fn part(p: &mut Package, path: &str, kind: &str, xml: String) -> Result<()> {
    p.put(path, xml.into_bytes());
    p.add_type(path, &format!("{CT}.{kind}+xml"))
}

fn rels(p: &mut Package, path: &str, pairs: &[(&str, &str)]) -> Result<()> {
    let mut r = fresh_rels();
    for (kind, target) in pairs {
        add_rel(&mut r, kind, target);
    }
    p.put_xml(&rels_path(path), &r)
}

fn xfrm(tag: &str, d: [i64; 4]) -> String {
    let [x, y, w, h] = d;
    format!(r#"<{tag}><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></{tag}>"#)
}

struct Canvas {
    width: i64,
    height: i64,
    palette: Palette,
}

impl Canvas {
    fn rect(&self, coords: [i64; 4]) -> [i64; 4] {
        let [x, y, w, h] = coords;
        [
            x * self.width / 100,
            y * self.height / 100,
            w * self.width / 100,
            h * self.height / 100,
        ]
    }

    fn text(
        &self,
        id: usize,
        name: &str,
        ph: &str,
        coords: [i64; 4],
        text: &str,
        style: TextStyle,
    ) -> String {
        let xfrm = xfrm("a:xfrm", self.rect(coords));
        let fill = if style.card {
            format!(
                r#"<a:solidFill><a:srgbClr val="{}"/></a:solidFill>"#,
                self.palette.card
            )
        } else {
            "<a:noFill/>".into()
        };
        let content = text
            .split('\n')
            .map(|s| paragraph(s, style))
            .collect::<String>();
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{}"/><p:cNvSpPr txBox="1"/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr>{xfrm}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>{fill}<a:ln><a:noFill/></a:ln></p:spPr><p:txBody><a:bodyPr wrap="square" anchor="ctr" lIns="127000" rIns="127000" tIns="55000" bIns="55000"><a:normAutofit fontScale="100000"/></a:bodyPr><a:lstStyle/>{content}</p:txBody></p:sp>"#,
            escape(name)
        )
    }

    fn bg(&self) -> String {
        format!(
            r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="{}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>"#,
            self.palette.bg
        )
    }
}

#[derive(Clone, Copy)]
struct TextStyle {
    pt: u32,
    color: &'static str,
    bold: bool,
    card: bool,
}

fn paragraph(text: &str, style: TextStyle) -> String {
    let sz = style.pt * 100;
    let b = u8::from(style.bold);
    let color = style.color;
    format!(
        r#"<a:p><a:r><a:rPr lang="en-US" sz="{sz}" b="{b}"><a:solidFill><a:srgbClr val="{color}"/></a:solidFill>{FONT}</a:rPr><a:t>{}</a:t></a:r><a:endParaRPr sz="{sz}"/></a:p>"#,
        escape(text)
    )
}

fn font_binding(body: &mut Element) {
    if body.local() == "r" && body.child("rPr").is_none() {
        let name = body.qualified("rPr");
        body.children.insert(0, Node::Element(Element::new(&name)));
    }
    if matches!(body.local(), "rPr" | "endParaRPr") {
        for (name, typeface) in [("latin", "Inter"), ("ea", "PingFang SC")] {
            if let Some(font) = body.child_mut(name) {
                font.set("typeface", Some(typeface));
            } else {
                let insertion = body
                    .children
                    .iter()
                    .position(|n| {
                        n.element().is_some_and(|e| {
                            matches!(
                                e.local(),
                                "cs" | "sym" | "hlinkClick" | "hlinkMouseOver" | "extLst"
                            ) || (name == "latin" && e.local() == "ea")
                        })
                    })
                    .unwrap_or(body.children.len());
                body.children.insert(
                    insertion,
                    Node::Element(Element::new(&body.qualified(name)).with("typeface", typeface)),
                );
            }
        }
    }
    for child in body.elements_mut() {
        font_binding(child);
    }
}

fn title_rect(layout: &str) -> [i64; 4] {
    if matches!(layout, "cover" | "section_divider" | "closing") {
        [7, 29, 86, 21]
    } else {
        [6, 10, 88, 14]
    }
}

fn layout_slots(name: &str) -> Vec<(&'static str, [i64; 4])> {
    let mut slots = vec![("title", title_rect(name))];
    slots.extend(match name {
        "cover" | "section_divider" | "closing" => vec![("subTitle", [7, 51, 86, 15])],
        "two_column" => vec![("body", [6, 29, 42, 61]), ("body", [52, 29, 42, 61])],
        "three_cards" | "kpi_metrics" => vec![
            ("body", [6, 30, 27, 54]),
            ("body", [36, 30, 27, 54]),
            ("body", [66, 30, 28, 54]),
        ],
        "data_table" => vec![("tbl", [7, 28, 86, 59])],
        "native_chart" => vec![("chart", [7, 28, 86, 59])],
        _ => vec![("body", [7, 29, 86, 58])],
    });
    slots
}

pub fn make_builtin(id: &str, dest: &Path) -> Result<()> {
    let palt = palette(id);
    let canvas = Canvas {
        width: 12192000,
        height: 6858000,
        palette: palt,
    };
    let mut p = Package::empty();
    p.put("[Content_Types].xml",br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/></Types>"#.to_vec());
    let mut package_rels = fresh_rels();
    add_rel(&mut package_rels, "officeDocument", PRESENTATION);
    p.put_xml("_rels/.rels", &package_rels)?;
    let defaults = r#"<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldSz cx="12192000" cy="6858000" type="screen16x9"/><p:notesSz cx="6858000" cy="9144000"/>"#;
    part(
        &mut p,
        PRESENTATION,
        "presentation.main",
        root("presentation", "", defaults),
    )?;
    rels(
        &mut p,
        PRESENTATION,
        &[("slideMaster", "slideMasters/slideMaster1.xml")],
    )?;
    let mut master_rels = fresh_rels();
    add_rel(&mut master_rels, "theme", "../theme/theme1.xml");
    let mut ids = String::new();
    for (i, name) in SEMANTIC_LAYOUTS.iter().enumerate() {
        let target = format!("slideLayout{}.xml", i + 1);
        let path = format!("ppt/slideLayouts/{target}");
        let rid = add_rel(
            &mut master_rels,
            "slideLayout",
            &format!("../slideLayouts/{target}"),
        );
        ids += &format!(
            r#"<p:sldLayoutId id="{}" r:id="{rid}"/>"#,
            2_147_483_649u32 + i as u32
        );
        let mut shapes = String::new();
        for (n, (kind, coords)) in layout_slots(name).into_iter().enumerate() {
            let ph = format!(r#"<p:ph type="{kind}" idx="{n}"/>"#);
            let style = TextStyle {
                pt: if n == 0 { 34 } else { 20 },
                color: palt.ink,
                bold: n == 0,
                card: false,
            };
            shapes += &canvas.text(n + 2, kind, &ph, coords, "", style);
        }
        let layout = format!(
            r#"<p:cSld name="{name}"><p:spTree>{GROUP}{shapes}</p:spTree></p:cSld>{OVERRIDE}"#
        );
        part(
            &mut p,
            &path,
            "slideLayout",
            root("sldLayout", r#"type="cust" preserve="1""#, &layout),
        )?;
        rels(
            &mut p,
            &path,
            &[("slideMaster", "../slideMasters/slideMaster1.xml")],
        )?;
    }
    let master = format!(
        "<p:cSld>{}<p:spTree>{GROUP}</p:spTree></p:cSld>{COLOR_MAP}<p:sldLayoutIdLst>{ids}</p:sldLayoutIdLst><p:txStyles><p:titleStyle/><p:bodyStyle/><p:otherStyle/></p:txStyles>",
        canvas.bg()
    );
    part(
        &mut p,
        MASTER,
        "slideMaster",
        root("sldMaster", "", &master),
    )?;
    p.put_xml(&rels_path(MASTER), &master_rels)?;
    p.put(THEME, theme(palt).into_bytes());
    p.add_type(
        THEME,
        "application/vnd.openxmlformats-officedocument.theme+xml",
    )?;
    p.save(dest)
}

fn theme(colors: Palette) -> String {
    let scheme = [
        ("dk1", colors.ink),
        ("lt1", colors.bg),
        ("dk2", colors.secondary),
        ("lt2", colors.card),
        ("accent1", colors.accent),
        ("accent2", "258A85"),
        ("accent3", "AB6251"),
        ("accent4", "7658A1"),
        ("accent5", "4A7BBA"),
        ("accent6", "AB761F"),
        ("hlink", "2975C9"),
        ("folHlink", "77459E"),
    ]
    .iter()
    .map(|(tag, color)| format!(r#"<a:{tag}><a:srgbClr val="{color}"/></a:{tag}>"#))
    .collect::<String>();
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let lines = format!(r#"<a:ln w="12700">{fill}</a:ln>"#).repeat(3);
    let effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3);
    let fills = fill.repeat(3);
    format!(
        r#"<a:theme xmlns:a="{A_NS}" name="Enterprise"><a:themeElements><a:clrScheme name="Enterprise">{scheme}</a:clrScheme><a:fontScheme name="Enterprise"><a:majorFont>{FONT}<a:cs typeface="Inter"/></a:majorFont><a:minorFont>{FONT}<a:cs typeface="Inter"/></a:minorFont></a:fontScheme><a:fmtScheme name="Enterprise"><a:fillStyleLst>{fills}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#
    )
}

pub fn compose(source: &Path, dest: &Path, args: &Value, builtin: Option<&str>) -> Result<()> {
    let mut p = Package::open(source)?;
    let mut deck = Deck::open(&mut p)?;
    let layouts = layouts(&mut p)?;
    ensure!(!layouts.is_empty(), "Template has no slide layouts");
    let slides = args["slides"].as_array().context("Provide slides")?;
    ensure!((1..=100).contains(&slides.len()), "Provide 1–100 slides");
    deck.root.remove("sldIdLst");
    deck.root.remove("custShowLst");
    // Section extensions reference the old slide IDs.
    if let Some(exts) = deck.root.child_mut("extLst") {
        exts.children.retain(|n| {
            n.element()
                .is_none_or(|e| e.descendants("sectionLst").is_empty())
        });
    }
    let path = rels_path(PRESENTATION);
    let mut relationships = p.xml(&path)?;
    relationships.children.retain(|n| {
        n.element()
            .and_then(|e| e.attr("Type"))
            .is_none_or(|t| !t.ends_with("/slide"))
    });
    p.put_xml(&path, &relationships)?;
    let canvas = Canvas {
        width: deck.width as i64,
        height: deck.height as i64,
        palette: palette(builtin.unwrap_or("")),
    };
    for slide in slides {
        let semantic = slide["layout"]
            .as_str()
            .context("Provide a semantic slide layout")?;
        ensure!(
            SEMANTIC_LAYOUTS.contains(&semantic),
            "Unsupported slide layout"
        );
        let layout = select_layout(&layouts, semantic, slide["layout_name"].as_str())?;
        let template = builtin.is_none().then(|| p.xml(&layout.part)).transpose()?;
        let path = p.next_part("ppt/slides/slide", ".xml");
        make_slide(
            &mut p,
            &canvas,
            &path,
            layout,
            template.as_ref(),
            semantic,
            slide,
        )?;
        append_slide(&mut p, &mut deck.root, &path, None)?;
    }
    // Persist before creating notes masters, which need to update presentation.xml.
    p.put_xml(PRESENTATION, &deck.root)?;
    for (spec, slide) in slides
        .iter()
        .zip(super::ppt::current_slides(&mut p, &deck.root)?)
    {
        if let Some(note) = spec["notes"].as_str() {
            write_notes(&mut p, &slide.part, note)?;
        }
    }
    p.save(dest)
}

fn select_layout<'a>(
    layouts: &'a [Layout],
    semantic: &str,
    explicit: Option<&str>,
) -> Result<&'a Layout> {
    if let Some(name) = explicit {
        return layouts
            .iter()
            .find(|l| l.name.eq_ignore_ascii_case(name))
            .context("Template layout not found");
    }
    let native = match semantic {
        "cover" => &["title"][..],
        "section_divider" => &["secHead", "title"][..],
        "two_column" | "three_cards" | "kpi_metrics" => {
            &["twoObj", "twoTx", "twoColTx", "objAndTx"][..]
        }
        "data_table" => &["tbl", "obj"][..],
        "native_chart" => &["chart", "obj"][..],
        "closing" => &["title", "titleOnly"][..],
        _ => &["obj", "tx"][..],
    };
    Ok(layouts
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(semantic))
        .or_else(|| {
            native
                .iter()
                .find_map(|kind| layouts.iter().find(|l| l.kind.eq_ignore_ascii_case(kind)))
        })
        .or_else(|| {
            layouts.iter().find(|l| {
                l.slots
                    .iter()
                    .any(|s| matches!(s.kind.as_str(), "title" | "ctrTitle"))
            })
        })
        .unwrap_or(&layouts[0]))
}

fn string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

fn bullets(v: &Value) -> String {
    if let Some(items) = v.as_array() {
        return items
            .iter()
            .map(|v| format!("• {}", string(v)))
            .collect::<Vec<_>>()
            .join("\n");
    }
    string(v)
}

fn card_text(v: &Value) -> String {
    if !v.is_object() {
        return string(v);
    }
    let heading = ["title", "label", "date", "phase"]
        .iter()
        .find_map(|k| v[*k].as_str())
        .unwrap_or_default();
    let body = if v["bullets"].is_array() {
        bullets(&v["bullets"])
    } else {
        string(&v["body"])
    };
    [
        heading.to_owned(),
        string(&v["value"]),
        string(&v["description"]),
        body,
    ]
    .into_iter()
    .filter(|text| !text.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

fn fill_slot(
    template: Option<&Element>,
    used: &mut Vec<String>,
    kinds: &[&str],
    id: usize,
    text: &str,
) -> Result<Option<String>> {
    let Some(template) = template else {
        return Ok(None);
    };
    for shape in template.descendants("sp") {
        let Some(ph) = shape.descendants("ph").into_iter().next() else {
            continue;
        };
        let kind = ph.attr("type").unwrap_or_else(|| "body".into());
        let key = ph.attr("idx").unwrap_or_else(|| kind.clone());
        if !kinds.contains(&kind.as_str()) || used.contains(&key) || shape.child("txBody").is_none()
        {
            continue;
        }
        let mut shape = shape.clone();
        shape
            .child_mut("nvSpPr")
            .context("Invalid template shape")?
            .child_mut("cNvPr")
            .context("Invalid template shape ID")?
            .set("id", Some(&id.to_string()));
        let body = shape.child_mut("txBody").unwrap();
        patch_text(body, text, true);
        font_binding(body);
        used.push(key);
        // Copy layout-specific namespace bindings used by its placeholder, while retaining the
        // presentation root bindings for all generated siblings.
        shape.copy_namespaces(template);
        let bytes = shape.bytes()?;
        let xml = String::from_utf8(bytes)?;
        return Ok(Some(
            xml.split_once("?>")
                .context("Invalid template XML")?
                .1
                .to_owned(),
        ));
    }
    Ok(None)
}

fn make_slide(
    p: &mut Package,
    canvas: &Canvas,
    path: &str,
    layout: &Layout,
    template: Option<&Element>,
    semantic: &str,
    spec: &Value,
) -> Result<()> {
    let mut used = Vec::new();
    let mut shapes = String::new();
    let mut id = 1;
    let palt = canvas.palette;
    let mut add = |name: &str,
                   kinds: &[&str],
                   rect: [i64; 4],
                   text: String,
                   style: TextStyle|
     -> Result<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        id += 1;
        shapes += &fill_slot(template, &mut used, kinds, id, &text)?
            .unwrap_or_else(|| canvas.text(id, name, "", rect, &text, style));
        Ok(())
    };
    add(
        "Kicker",
        &["hdr"],
        [6, 4, 88, 6],
        string(&spec["kicker"]),
        TextStyle {
            pt: 13,
            color: palt.accent,
            bold: true,
            card: false,
        },
    )?;
    let is_cover = matches!(semantic, "cover" | "section_divider" | "closing");
    add(
        "Title",
        &["title", "ctrTitle"],
        title_rect(semantic),
        string(&spec["title"]),
        TextStyle {
            pt: if is_cover { 40 } else { 32 },
            color: palt.ink,
            bold: true,
            card: false,
        },
    )?;
    let is_chart = semantic == "native_chart";
    let is_table = semantic == "data_table";
    add(
        "Subtitle",
        &["subTitle"],
        if is_cover {
            [7, 51, 86, 14]
        } else {
            [6, 23, 88, 6]
        },
        string(&spec["subtitle"]),
        TextStyle {
            pt: if is_cover { 21 } else { 15 },
            color: palt.secondary,
            bold: false,
            card: false,
        },
    )?;
    if matches!(
        semantic,
        "two_column" | "three_cards" | "kpi_metrics" | "timeline"
    ) {
        let field = match semantic {
            "kpi_metrics" => "metrics",
            "timeline" => "steps",
            "three_cards" if spec["cards"].is_array() => "cards",
            _ => "columns",
        };
        let items = spec[field]
            .as_array()
            .or_else(|| spec["bullets"].as_array());
        if let Some(items) = items {
            let limit = match semantic {
                "two_column" => 2,
                "timeline" => 5,
                _ => 3,
            };
            ensure!(items.len() <= limit, "Too many items for {semantic}");
            let width =
                (88 - 3 * (items.len().saturating_sub(1) as i64)) / items.len().max(1) as i64;
            for (i, item) in items.iter().enumerate() {
                add(
                    field,
                    &["body", "obj"],
                    [6 + i as i64 * (width + 3), 32, width, 53],
                    card_text(item),
                    TextStyle {
                        pt: if semantic == "timeline" { 17 } else { 22 },
                        color: palt.ink,
                        bold: false,
                        card: true,
                    },
                )?;
            }
        }
    } else if !is_chart && !is_table {
        add(
            "Body",
            &["body", "obj"],
            if is_cover {
                [7, 67, 86, 24]
            } else {
                [6, 31, 88, 56]
            },
            bullets(&spec["bullets"]),
            TextStyle {
                pt: 22,
                color: palt.ink,
                bold: false,
                card: !is_cover,
            },
        )?;
    }
    let mut r = fresh_rels();
    add_rel(&mut r, "slideLayout", &format!("/{}", layout.part));
    if is_table {
        let slot = template
            .and_then(|layout| super::ppt::graphic_slot(layout, &["tbl", "obj"]))
            .unwrap_or_else(|| (canvas.rect([7, 31, 86, 58]), String::new()));
        shapes += &table(canvas, id + 1, &spec["table"], slot, template.is_some())?;
    }
    if is_chart {
        let chart_path = write_chart(p, &spec["chart"])?;
        let rid = add_rel(&mut r, "chart", &format!("/{chart_path}"));
        let graphic = format!(r#"<c:chart xmlns:c="{CHART_NS}" r:id="{rid}"/>"#);
        let (rect, ph) = template
            .and_then(|layout| super::ppt::graphic_slot(layout, &["chart", "obj"]))
            .unwrap_or_else(|| (canvas.rect([7, 30, 86, 59]), String::new()));
        shapes += &frame(id + 1, "Chart", rect, CHART_NS, &graphic, &ph);
    }
    let bg = if template.is_some() {
        String::new()
    } else {
        canvas.bg()
    };
    part(
        p,
        path,
        "slide",
        root(
            "sld",
            "",
            &format!("<p:cSld>{bg}<p:spTree>{GROUP}{shapes}</p:spTree></p:cSld>{OVERRIDE}"),
        ),
    )?;
    p.put_xml(&rels_path(path), &r)
}

fn frame(
    id: usize,
    name: &str,
    rect: [i64; 4],
    uri: &str,
    graphic: &str,
    placeholder: &str,
) -> String {
    let transform = xfrm("p:xfrm", rect);
    format!(
        r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="{name}"/><p:cNvGraphicFramePr/><p:nvPr>{placeholder}</p:nvPr></p:nvGraphicFramePr>{transform}<a:graphic><a:graphicData uri="{uri}">{graphic}</a:graphicData></a:graphic></p:graphicFrame>"#
    )
}

fn table(
    canvas: &Canvas,
    id: usize,
    table: &Value,
    (rect, placeholder): ([i64; 4], String),
    use_theme: bool,
) -> Result<String> {
    let headers = table["headers"]
        .as_array()
        .context("Table headers are required")?;
    let rows = table["rows"]
        .as_array()
        .context("Table rows are required")?;
    ensure!(
        (1..=12).contains(&headers.len()) && rows.len() <= 14,
        "Table exceeds slide capacity"
    );
    let col_width = rect[2] / headers.len() as i64;
    let row_height = rect[3] / (rows.len() + 1) as i64;
    let grid = format!(r#"<a:gridCol w="{col_width}"/>"#).repeat(headers.len());
    let mut output = format!("<a:tbl><a:tblPr/><a:tblGrid>{grid}</a:tblGrid>");
    for (i, row) in std::iter::once(Some(headers))
        .chain(rows.iter().map(Value::as_array))
        .enumerate()
    {
        let row = row.context("Invalid table row")?;
        ensure!(
            row.len() == headers.len(),
            "Table row width differs from headers"
        );
        output += &format!(r#"<a:tr h="{row_height}">"#);
        for cell in row {
            let colors = canvas.palette;
            let mut text = paragraph(
                &string(cell),
                TextStyle {
                    pt: if rows.len() > 8 { 11 } else { 14 },
                    color: if i == 0 && colors.bg == "182331" {
                        colors.bg
                    } else if i == 0 {
                        "FFFFFF"
                    } else {
                        colors.ink
                    },
                    bold: i == 0,
                    card: false,
                },
            );
            let fill = if i == 0 {
                colors.accent
            } else if i % 2 == 1 {
                colors.card
            } else {
                colors.bg
            };
            let fill = if use_theme {
                let ink = if i == 0 { "bg1" } else { "tx1" };
                let color = if i == 0 {
                    "accent1"
                } else if i % 2 == 1 {
                    "bg2"
                } else {
                    "bg1"
                };
                if let Some(start) = text.find("<a:srgbClr")
                    && let Some(end) = text[start..].find("/>")
                {
                    text.replace_range(
                        start..start + end + 2,
                        &format!(r#"<a:schemeClr val="{ink}"/>"#),
                    );
                }
                format!(r#"<a:schemeClr val="{color}"/>"#)
            } else {
                format!(r#"<a:srgbClr val="{fill}"/>"#)
            };
            output += &format!(
                r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{text}</a:txBody><a:tcPr><a:solidFill>{fill}</a:solidFill></a:tcPr></a:tc>"#
            );
        }
        output += "</a:tr>";
    }
    output += "</a:tbl>";
    Ok(frame(
        id,
        "Table",
        rect,
        "http://schemas.openxmlformats.org/drawingml/2006/table",
        &output,
        &placeholder,
    ))
}

fn write_chart(p: &mut Package, spec: &Value) -> Result<String> {
    use std::fmt::Write;
    let kind = spec["kind"].as_str().context("Chart kind is required")?;
    ensure!(
        matches!(kind, "bar" | "line" | "pie"),
        "Unsupported chart type"
    );
    let categories = spec["categories"]
        .as_array()
        .context("Chart categories are required")?;
    let series = spec["series"]
        .as_array()
        .context("Chart series are required")?;
    ensure!(
        (1..=100).contains(&categories.len())
            && (1..=12).contains(&series.len())
            && (kind != "pie" || series.len() == 1),
        "Invalid chart size"
    );
    let sheet = tempfile::NamedTempFile::new()?;
    let mut workbook = Package::empty();
    workbook.put("[Content_Types].xml",br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#.to_vec());
    let mut sheet_rels = fresh_rels();
    add_rel(&mut sheet_rels, "officeDocument", "xl/workbook.xml");
    workbook.put_xml("_rels/.rels", &sheet_rels)?;
    rels(
        &mut workbook,
        "xl/workbook.xml",
        &[("worksheet", "worksheets/sheet1.xml")],
    )?;
    let xns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    workbook.put("xl/workbook.xml",format!(r#"<workbook xmlns="{xns}" xmlns:r="{REL_NS}"><sheets><sheet name="Chart" sheetId="1" r:id="rId1"/></sheets></workbook>"#).into_bytes());
    let inline = |addr: &str, v: &str| {
        format!(
            r#"<c r="{addr}" t="inlineStr"><is><t>{}</t></is></c>"#,
            escape(v)
        )
    };
    let mut cells = vec![String::new(); categories.len() + 1];
    cells[0] = inline("A1", "Category");
    let category_cache = categories
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let label = string(c);
            cells[i + 1] = inline(&format!("A{}", i + 2), &label);
            format!(r#"<c:pt idx="{i}"><c:v>{}</c:v></c:pt>"#, escape(&label))
        })
        .collect::<String>();
    let count = categories.len();
    let end = count + 1;
    let mut series_xml = String::new();
    for (i, entry) in series.iter().enumerate() {
        let name = entry["name"].as_str().unwrap_or("Series");
        let values = entry["values"]
            .as_array()
            .context("Chart series values are required")?;
        ensure!(values.len() == count, "Chart values must match categories");
        let col = super::excel::column_name(i + 2);
        cells[0] += &inline(&format!("{col}1"), name);
        let mut cache = String::new();
        for (j, value) in values.iter().enumerate() {
            let number = value.as_f64().context("Chart values must be numbers")?;
            write!(cells[j + 1], r#"<c r="{col}{}"><v>{number}</v></c>"#, j + 2)?;
            write!(cache, r#"<c:pt idx="{j}"><c:v>{number}</c:v></c:pt>"#)?;
        }
        write!(
            series_xml,
            r#"<c:ser><c:idx val="{i}"/><c:order val="{i}"/><c:tx><c:strRef><c:f>Chart!${col}$1</c:f><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx><c:cat><c:strRef><c:f>Chart!$A$2:$A${end}</c:f><c:strCache><c:ptCount val="{count}"/>{category_cache}</c:strCache></c:strRef></c:cat><c:val><c:numRef><c:f>Chart!${col}$2:${col}${end}</c:f><c:numCache><c:formatCode>General</c:formatCode><c:ptCount val="{count}"/>{cache}</c:numCache></c:numRef></c:val></c:ser>"#,
            escape(name)
        )?;
    }
    let rows = cells
        .iter()
        .enumerate()
        .map(|(i, xml)| format!(r#"<row r="{}">{xml}</row>"#, i + 1))
        .collect::<String>();
    workbook.put(
        "xl/worksheets/sheet1.xml",
        format!(r#"<worksheet xmlns="{xns}"><sheetData>{rows}</sheetData></worksheet>"#)
            .into_bytes(),
    );
    workbook.save(sheet.path())?;
    let embedded = p.next_part("ppt/embeddings/officeChart", ".xlsx");
    p.put(&embedded, std::fs::read(sheet.path())?);
    p.add_type(
        &embedded,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    )?;
    let path = p.next_part("ppt/charts/chart", ".xml");
    let axids = r#"<c:axId val="1"/><c:axId val="2"/>"#;
    let axes = r#"<c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="b"/><c:crossAx val="2"/><c:crosses val="autoZero"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/><c:crosses val="autoZero"/></c:valAx>"#;
    let plot = match kind {
        "bar" => format!(
            r#"<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{series_xml}{axids}</c:barChart>{axes}"#
        ),
        "line" => format!(
            r#"<c:lineChart><c:grouping val="standard"/>{series_xml}{axids}</c:lineChart>{axes}"#
        ),
        _ => format!(r#"<c:pieChart><c:varyColors val="1"/>{series_xml}</c:pieChart>"#),
    };
    let title = spec["title"]
        .as_str()
        .map(|title| {
            format!(
                "<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/>{}</c:rich></c:tx></c:title>",
                paragraph(
                    title,
                    TextStyle {
                        pt: 16,
                        color: "14294A",
                        bold: true,
                        card: false
                    }
                )
            )
        })
        .unwrap_or_default();
    let legend = if series.len() > 1 || kind == "pie" {
        r#"<c:legend><c:legendPos val="b"/></c:legend>"#
    } else {
        ""
    };
    p.put(&path,format!(r#"<c:chartSpace xmlns:c="{CHART_NS}" xmlns:a="{A_NS}" xmlns:r="{REL_NS}"><c:chart>{title}<c:plotArea><c:layout/>{plot}</c:plotArea>{legend}<c:plotVisOnly val="1"/></c:chart><c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData></c:chartSpace>"#).into_bytes());
    p.add_type(
        &path,
        "application/vnd.openxmlformats-officedocument.drawingml.chart+xml",
    )?;
    rels(p, &path, &[("package", &format!("/{embedded}"))])?;
    Ok(path)
}

pub(super) fn write_notes(p: &mut Package, slide: &str, content: &str) -> Result<()> {
    let path = rels_path(slide);
    let mut slide_rels = p.optional_xml(&path)?.unwrap_or_else(fresh_rels);
    if let Some(notes) = p
        .relationships(slide)?
        .values()
        .find(|r| !r.external && r.kind.ends_with("/notesSlide"))
        .map(|r| r.target.clone())
    {
        let mut xml = p.xml(&notes)?;
        if let Some(body) = xml
            .child_mut("cSld")
            .and_then(|e| e.child_mut("spTree"))
            .and_then(|tree| {
                tree.elements_mut().find(|e| {
                    e.descendants("ph")
                        .iter()
                        .any(|ph| ph.attr("type").as_deref() == Some("body"))
                })
            })
            .and_then(|sp| sp.child_mut("txBody"))
        {
            patch_text(body, content, false);
            return p.put_xml(&notes, &xml);
        }
        let shape = note_shape(content);
        let tree = xml
            .child_mut("cSld")
            .and_then(|e| e.child_mut("spTree"))
            .context("Invalid notes tree")?;
        tree.push(
            Element::parse(root("spTree", "", &shape).as_bytes())?
                .child("sp")
                .unwrap()
                .clone()
                .with("xmlns:p", P_NS)
                .with("xmlns:a", A_NS),
        );
        return p.put_xml(&notes, &xml);
    }
    let master = notes_master(p)?;
    let notes = p.next_part("ppt/notesSlides/notesSlide", ".xml");
    let shape = note_shape(content);
    let canvas = Canvas {
        width: 6858000,
        height: 9144000,
        palette: palette(""),
    };
    let image = canvas.text(
        3,
        "Slide Image",
        r#"<p:ph type="sldImg" idx="1"/>"#,
        [8, 8, 84, 35],
        "",
        TextStyle {
            pt: 12,
            color: "222222",
            bold: false,
            card: false,
        },
    );
    part(
        p,
        &notes,
        "notesSlide",
        root(
            "notes",
            "",
            &format!("<p:cSld><p:spTree>{GROUP}{image}{shape}</p:spTree></p:cSld>{OVERRIDE}"),
        ),
    )?;
    rels(
        p,
        &notes,
        &[
            ("notesMaster", &format!("/{master}")),
            ("slide", &format!("/{slide}")),
        ],
    )?;
    add_rel(&mut slide_rels, "notesSlide", &format!("/{notes}"));
    p.put_xml(&path, &slide_rels)
}

fn note_shape(content: &str) -> String {
    let canvas = Canvas {
        width: 6858000,
        height: 9144000,
        palette: palette(""),
    };
    canvas.text(
        2,
        "Speaker Notes",
        r#"<p:ph type="body" idx="2"/>"#,
        [8, 46, 84, 43],
        content,
        TextStyle {
            pt: 12,
            color: "222222",
            bold: false,
            card: false,
        },
    )
}

fn notes_master(p: &mut Package) -> Result<String> {
    if let Some(master) = p
        .relationships(PRESENTATION)?
        .values()
        .find(|r| !r.external && r.kind.ends_with("/notesMaster"))
        .map(|r| r.target.clone())
    {
        return Ok(master);
    }
    let path = p.next_part("ppt/notesMasters/notesMaster", ".xml");
    let shape = note_shape("");
    part(
        p,
        &path,
        "notesMaster",
        root(
            "notesMaster",
            "",
            &format!(
                "<p:cSld><p:spTree>{GROUP}{shape}</p:spTree></p:cSld>{COLOR_MAP}<p:notesStyle/>"
            ),
        ),
    )?;
    let theme_part = p
        .names()
        .find(|name| name.starts_with("ppt/theme/") && name.ends_with(".xml"))
        .map(str::to_owned);
    if let Some(theme) = theme_part {
        rels(p, &path, &[("theme", &format!("/{theme}"))])?;
    }
    let rel_part = rels_path(PRESENTATION);
    let mut r = p.xml(&rel_part)?;
    let id = add_rel(&mut r, "notesMaster", &format!("/{path}"));
    p.put_xml(&rel_part, &r)?;
    let mut root = p.xml(PRESENTATION)?;
    root.set("xmlns:r", Some(REL_NS));
    let mut list = Element::new(&root.qualified("notesMasterIdLst"));
    list.push(Element::new(&root.qualified("notesMasterId")).with("r:id", id));
    let pos = root
        .children
        .iter()
        .position(|n| {
            n.element().is_some_and(|e| {
                matches!(
                    e.local(),
                    "handoutMasterIdLst" | "sldIdLst" | "sldSz" | "notesSz"
                )
            })
        })
        .unwrap_or(root.children.len());
    root.children.insert(pos, Node::Element(list));
    p.put_xml(PRESENTATION, &root)?;
    Ok(path)
}

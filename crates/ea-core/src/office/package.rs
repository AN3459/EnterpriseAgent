use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use quick_xml::{
    Reader, Writer,
    events::{BytesEnd, BytesStart, BytesText, Event},
};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAX_PACKAGE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_PART_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Element {
    start: BytesStart<'static>,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug)]
pub enum Node {
    Element(Element),
    Raw(Event<'static>),
}

impl Element {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut reader = Reader::from_reader(bytes);
        let mut stack: Vec<Element> = Vec::new();
        let mut root = None;
        loop {
            let node = match reader.read_event()? {
                Event::Start(start) => {
                    ensure!(stack.len() < 128, "Office XML exceeds maximum depth");
                    stack.push(Element {
                        start: start.into_owned(),
                        children: Vec::new(),
                    });
                    continue;
                }
                Event::Empty(start) => Node::Element(Element {
                    start: start.into_owned(),
                    children: Vec::new(),
                }),
                Event::End(_) => Node::Element(stack.pop().context("Unexpected XML closing tag")?),
                Event::DocType(_) => bail!("Office XML must not contain a document type"),
                Event::Eof => break,
                event => Node::Raw(event.into_owned()),
            };
            if let Some(parent) = stack.last_mut() {
                parent.children.push(node);
            } else if let Node::Element(element) = node {
                ensure!(root.replace(element).is_none(), "Multiple Office XML roots");
            }
        }
        ensure!(stack.is_empty(), "Incomplete Office XML");
        root.context("Missing Office XML root")
    }

    pub fn new(name: &str) -> Self {
        Self {
            start: BytesStart::new(name).into_owned(),
            children: Vec::new(),
        }
    }

    pub fn name(&self) -> &str {
        std::str::from_utf8(self.start.name().into_inner()).unwrap_or_default()
    }

    pub fn local(&self) -> &str {
        self.name().rsplit(':').next().unwrap_or_default()
    }

    pub fn qualified(&self, local: &str) -> String {
        self.name().split_once(':').map_or_else(
            || local.to_owned(),
            |(prefix, _)| format!("{prefix}:{local}"),
        )
    }

    pub fn attr(&self, name: &str) -> Option<String> {
        self.start
            .attributes()
            .flatten()
            .find(|a| a.key.as_ref() == name.as_bytes())
            .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
    }

    pub fn rel_id(&self) -> Option<String> {
        self.start
            .attributes()
            .flatten()
            .find(|a| a.key.as_ref().ends_with(b":id"))
            .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
    }

    pub fn set(&mut self, name: &str, value: Option<&str>) {
        // Preserve the original escaping of untouched attributes.
        let mut start = BytesStart::new(self.name().to_owned());
        for attr in self
            .start
            .attributes()
            .flatten()
            .filter(|a| a.key.as_ref() != name.as_bytes())
        {
            start.push_attribute(attr);
        }
        if let Some(value) = value {
            start.push_attribute((name, value));
        }
        self.start = start;
    }

    pub fn copy_namespaces(&mut self, source: &Self) {
        for attr in source.start.attributes().flatten() {
            let Ok(key) = std::str::from_utf8(attr.key.as_ref()) else {
                continue;
            };
            if (key == "xmlns" || key.starts_with("xmlns:")) && self.attr(key).is_none() {
                self.start.push_attribute(attr);
            }
        }
    }

    pub fn with(mut self, name: &str, value: impl AsRef<str>) -> Self {
        self.set(name, Some(value.as_ref()));
        self
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(Node::element)
    }

    pub fn elements_mut(&mut self) -> impl Iterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(Node::element_mut)
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.elements().find(|e| e.local() == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Element> {
        self.elements_mut().find(|e| e.local() == name)
    }

    pub fn all<'a>(&'a self, local: &str, result: &mut Vec<&'a Element>) {
        if self.local() == local {
            result.push(self);
        }
        for element in self.elements() {
            element.all(local, result);
        }
    }

    pub fn descendants(&self, local: &str) -> Vec<&Element> {
        let mut found = Vec::new();
        self.all(local, &mut found);
        found
    }

    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|node| match node {
                Node::Raw(Event::Text(text)) => text.unescape().ok().map(|v| v.into_owned()),
                Node::Raw(Event::CData(text)) => {
                    std::str::from_utf8(text.as_ref()).ok().map(str::to_owned)
                }
                _ => None,
            })
            .collect()
    }

    pub fn text_content(&self, name: &str) -> String {
        self.descendants(name).iter().map(|n| n.text()).collect()
    }

    pub fn put_text(&mut self, value: &str) {
        self.children = vec![Node::Raw(Event::Text(BytesText::new(value).into_owned()))];
    }

    pub fn push(&mut self, element: Element) {
        self.children.push(Node::Element(element));
    }

    pub fn remove(&mut self, local: &str) {
        self.children
            .retain(|n| n.element().is_none_or(|e| e.local() != local));
    }

    pub fn bytes(&self) -> Result<Vec<u8>> {
        let mut writer =
            Writer::new(b"<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>".to_vec());
        self.write(&mut writer)?;
        Ok(writer.into_inner())
    }

    fn write(&self, writer: &mut Writer<Vec<u8>>) -> Result<()> {
        if self.children.is_empty() {
            writer.write_event(Event::Empty(self.start.borrow()))?;
            return Ok(());
        }
        writer.write_event(Event::Start(self.start.borrow()))?;
        for node in &self.children {
            match node {
                Node::Element(e) => e.write(writer)?,
                Node::Raw(event) => writer.write_event(event.borrow())?,
            }
        }
        writer.write_event(Event::End(BytesEnd::new(self.name())))?;
        Ok(())
    }
}

impl Node {
    pub fn element(&self) -> Option<&Element> {
        match self {
            Self::Element(e) => Some(e),
            _ => None,
        }
    }

    pub fn element_mut(&mut self) -> Option<&mut Element> {
        match self {
            Self::Element(e) => Some(e),
            _ => None,
        }
    }
}

pub fn leaf(name: &str, text: &str) -> Element {
    let mut element = Element::new(name);
    element.put_text(text);
    element
}

pub fn escape(value: &str) -> String {
    quick_xml::escape::escape(value).into_owned()
}

pub struct Package {
    zip: Option<ZipArchive<File>>,
    names: BTreeSet<String>,
    changes: BTreeMap<String, Vec<u8>>,
}

impl Package {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        ensure!(
            file.metadata()?.len() <= MAX_PACKAGE_BYTES,
            "Office file exceeds 50 MB"
        );
        let mut zip = ZipArchive::new(file).context("Invalid Office ZIP package")?;
        ensure!(zip.len() <= 20_000, "Office package has too many entries");
        let mut size = 0u64;
        let mut names = BTreeSet::new();
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i)?;
            ensure!(
                entry.enclosed_name().is_some() && !entry.name().contains('\\'),
                "Invalid Office part path"
            );
            ensure!(
                names.insert(entry.name().to_owned()),
                "Duplicate Office part"
            );
            size = size.saturating_add(entry.size());
        }
        ensure!(
            size <= 512 * 1024 * 1024,
            "Office package exceeds maximum expanded size"
        );
        Ok(Self {
            zip: Some(zip),
            names,
            changes: BTreeMap::new(),
        })
    }

    pub fn empty() -> Self {
        Self {
            zip: None,
            names: BTreeSet::new(),
            changes: BTreeMap::new(),
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub fn get(&mut self, name: &str) -> Result<Vec<u8>> {
        if let Some(bytes) = self.changes.get(name) {
            return Ok(bytes.clone());
        }
        let file = self
            .zip
            .as_mut()
            .context("Missing Office part")?
            .by_name(name)?;
        ensure!(
            file.size() <= MAX_PART_BYTES,
            "Office part exceeds maximum size"
        );
        let mut bytes = Vec::new();
        file.take(MAX_PART_BYTES + 1).read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_PART_BYTES,
            "Office part exceeds maximum size"
        );
        Ok(bytes)
    }

    pub fn xml(&mut self, name: &str) -> Result<Element> {
        Element::parse(&self.get(name)?).with_context(|| format!("Invalid Office XML part {name}"))
    }

    pub fn optional_xml(&mut self, name: &str) -> Result<Option<Element>> {
        self.has(name).then(|| self.xml(name)).transpose()
    }

    pub fn put(&mut self, name: &str, bytes: impl Into<Vec<u8>>) {
        self.names.insert(name.to_owned());
        self.changes.insert(name.to_owned(), bytes.into());
    }

    pub fn put_xml(&mut self, name: &str, node: &Element) -> Result<()> {
        self.put(name, node.bytes()?);
        Ok(())
    }

    pub fn save(mut self, dest: &Path) -> Result<()> {
        let parent = dest
            .parent()
            .context("Office destination has no directory")?;
        let mut output = tempfile::NamedTempFile::new_in(parent)?;
        if let Ok(existing) = std::fs::metadata(dest) {
            output.as_file().set_permissions(existing.permissions())?;
        }
        {
            let mut zip = ZipWriter::new(output.as_file_mut());
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            if let Some(source) = self.zip.as_mut() {
                for i in 0..source.len() {
                    let entry = source.by_index_raw(i)?;
                    if !self.changes.contains_key(entry.name()) {
                        zip.raw_copy_file(entry)?;
                    }
                }
            }
            for (name, bytes) in self.changes {
                zip.start_file(name, options)?;
                zip.write_all(&bytes)?;
            }
            zip.finish()?;
        }
        output.persist(dest)?;
        Ok(())
    }

    pub fn relationships(&mut self, part: &str) -> Result<BTreeMap<String, Relationship>> {
        let Some(root) = self.optional_xml(&rels_path(part))? else {
            return Ok(BTreeMap::new());
        };
        root.elements()
            .filter(|e| e.local() == "Relationship")
            .map(|e| {
                let id = e.attr("Id").context("Missing Office relationship ID")?;
                let target = e
                    .attr("Target")
                    .context("Missing Office relationship target")?;
                let external = e
                    .attr("TargetMode")
                    .is_some_and(|mode| mode.eq_ignore_ascii_case("external"));
                Ok((
                    id,
                    Relationship {
                        target: if external {
                            target
                        } else {
                            resolve_target(part, &target)?
                        },
                        kind: e.attr("Type").unwrap_or_default(),
                        external,
                    },
                ))
            })
            .collect()
    }

    pub fn next_part(&self, prefix: &str, suffix: &str) -> String {
        (1..)
            .map(|n| format!("{prefix}{n}{suffix}"))
            .find(|name| !self.has(name))
            .unwrap()
    }

    pub fn add_type(&mut self, part: &str, content_type: &str) -> Result<()> {
        let mut types = self.xml("[Content_Types].xml")?;
        types.push(
            Element::new(&types.qualified("Override"))
                .with("PartName", format!("/{part}"))
                .with("ContentType", content_type),
        );
        self.put_xml("[Content_Types].xml", &types)
    }

    pub fn copy_type(&mut self, source: &str, dest: &str) -> Result<()> {
        let types = self.xml("[Content_Types].xml")?;
        let key = format!("/{source}");
        if let Some(content_type) = types
            .elements()
            .find(|e| e.attr("PartName").as_deref() == Some(&key))
            .and_then(|e| e.attr("ContentType"))
        {
            self.add_type(dest, &content_type)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Relationship {
    pub target: String,
    pub kind: String,
    pub external: bool,
}

pub const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const PACKAGE_REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";

pub fn rels_path(part: &str) -> String {
    let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
    format!(
        "{}_rels/{name}.rels",
        if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        }
    )
}

pub fn fresh_rels() -> Element {
    Element::new("Relationships").with("xmlns", PACKAGE_REL_NS)
}

pub fn add_rel(root: &mut Element, kind: &str, target: &str) -> String {
    let id = (1..)
        .map(|n| format!("rId{n}"))
        .find(|id| !root.elements().any(|e| e.attr("Id").as_ref() == Some(id)))
        .unwrap();
    root.push(
        Element::new(&root.qualified("Relationship"))
            .with("Id", &id)
            .with("Type", format!("{REL_NS}/{kind}"))
            .with("Target", target),
    );
    id
}

pub fn resolve_target(part: &str, target: &str) -> Result<String> {
    ensure!(
        !target.contains(['\\', ':', '?', '#']),
        "Invalid Office relationship target"
    );
    let parent = part.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    let mut parts: Vec<&str> = if target.starts_with('/') || parent.is_empty() {
        Vec::new()
    } else {
        parent.split('/').collect()
    };
    for item in target.split('/') {
        match item {
            "" | "." => (),
            ".." => {
                parts.pop().context("Office relationship leaves package")?;
            }
            name => parts.push(name),
        }
    }
    Ok(parts.join("/"))
}

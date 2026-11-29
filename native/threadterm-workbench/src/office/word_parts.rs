//! Package relationships and optional running text. Part names are ZIP keys, and
//! no Office content or relationship is ever resolved against the host filesystem.
use anyhow::{Context as _, Result, ensure};
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;

pub(super) fn parse_xml(text: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        text,
        ParsingOptions {
            nodes_limit: 650_000,
            ..Default::default()
        },
    )
    .context("unsupported_document")
}
pub(super) fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == name)
        .map(|a| a.value())
}
pub(super) fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

pub(super) struct Package {
    zip: ZipArchive<Cursor<Vec<u8>>>,
    expanded: usize,
    pub(super) main: String,
    relations: HashMap<String, (String, String)>,
}

fn part_name(base: &str, target: &str) -> Option<String> {
    if target.is_empty() || target.contains([':', '\\', '?', '#']) || target.starts_with("//") {
        return None;
    }
    let mut parts = Vec::new();
    if !target.starts_with('/') {
        parts.extend(
            base.rsplit_once('/')
                .map_or("", |(dir, _)| dir)
                .split('/')
                .filter(|s| !s.is_empty()),
        );
    }
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            name => parts.push(name),
        }
    }
    Some(parts.join("/"))
}

impl Package {
    pub(super) fn new(bytes: Vec<u8>) -> Result<Self> {
        ensure!(bytes.len() <= super::document::MAX_BYTES, "file_too_large");
        let zip = ZipArchive::new(Cursor::new(bytes)).context("unsupported_document")?;
        ensure!(zip.len() < 65_536, "document_too_complex");
        let mut this = Self {
            zip,
            expanded: 0,
            main: "word/document.xml".into(),
            relations: HashMap::new(),
        };
        if let Some((_, path)) = this
            .read_rels("", "_rels/.rels")?
            .into_values()
            .find(|(ty, _)| ty == "officeDocument")
        {
            this.main = path;
        }
        let main = this.main.clone();
        let (dir, filename) = main.rsplit_once('/').unwrap_or(("", main.as_str()));
        let rels = format!("{dir}/_rels/{filename}.rels");
        this.relations = this.read_rels(&main, rels.trim_start_matches('/'))?;
        Ok(this)
    }

    fn read_rels(&mut self, base: &str, part: &str) -> Result<HashMap<String, (String, String)>> {
        let mut rels = HashMap::new();
        if !self.exists(part) {
            return Ok(rels);
        }
        let xml = self.xml(part)?;
        let doc = parse_xml(&xml)?;
        for node in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("Relationship"))
        {
            if node
                .attribute("TargetMode")
                .is_some_and(|mode| mode != "Internal")
            {
                continue;
            }
            if let (Some(id), Some(ty), Some(path)) = (
                node.attribute("Id"),
                node.attribute("Type"),
                node.attribute("Target").and_then(|t| part_name(base, t)),
            ) {
                rels.insert(
                    id.to_string(),
                    (ty.rsplit('/').next().unwrap_or(ty).to_string(), path),
                );
            }
        }
        Ok(rels)
    }
    pub(super) fn target(&self, id: &str, kind: &str) -> Option<&str> {
        self.relations
            .get(id)
            .filter(|(ty, _)| ty == kind)
            .map(|(_, path)| path.as_str())
    }
    pub(super) fn exists(&self, path: &str) -> bool {
        self.zip.index_for_name(path).is_some()
    }
    pub(super) fn bytes(&mut self, name: &str) -> Result<Vec<u8>> {
        const MAX_EXPANDED: usize = 256 * 1024 * 1024;
        let member = self.zip.by_name(name).context("unsupported_document")?;
        let size = usize::try_from(member.size())?;
        ensure!(
            size <= super::document::MAX_BYTES && size <= MAX_EXPANDED - self.expanded,
            "document_too_complex"
        );
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(size)?;
        member
            .take(size as u64 + 1)
            .read_to_end(&mut bytes)
            .context("unsupported_document")?;
        ensure!(bytes.len() == size, "unsupported_document");
        self.expanded += size;
        Ok(bytes)
    }
    pub(super) fn xml(&mut self, name: &str) -> Result<String> {
        let bytes = self.bytes(name)?;
        if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
            ensure!(bytes.len() % 2 == 0, "unsupported_document");
            let units = bytes[2..]
                .chunks_exact(2)
                .map(|c| {
                    if bytes[0] == 0xff {
                        u16::from_le_bytes([c[0], c[1]])
                    } else {
                        u16::from_be_bytes([c[0], c[1]])
                    }
                })
                .collect::<Vec<_>>();
            return String::from_utf16(&units).context("unsupported_document");
        }
        String::from_utf8(bytes).context("unsupported_document")
    }
    pub(super) fn related_xml(&mut self, kind: &str) -> Result<Option<String>> {
        let path = self
            .relations
            .values()
            .find(|(ty, _)| ty == kind)
            .map(|(_, path)| path.clone());
        path.map(|part| self.xml(&part)).transpose()
    }
    pub(super) fn running_text(
        &mut self,
        section: Node<'_, '_>,
        role: &str,
    ) -> Result<Vec<String>> {
        let reference = format!("{role}Reference");
        let path = section
            .children()
            .find(|n| {
                n.is_element()
                    && n.tag_name().name() == reference
                    && attr(*n, "type") == Some("default")
            })
            .and_then(|n| attr(n, "id"))
            .and_then(|id| self.target(id, role))
            .map(str::to_owned);
        let Some(path) = path else {
            return Ok(Vec::new());
        };
        let xml = self.xml(&path)?;
        let doc = parse_xml(&xml)?;
        Ok(doc
            .descendants()
            .filter(|n| n.has_tag_name("p"))
            .map(paragraph_text)
            .collect())
    }
}

// XML 1.0 forbids NUL. Literal document text can never collide with this field.
const PAGE_FIELD: &str = "\0PAGE\0";
pub(super) fn page_text(line: &str, page: usize) -> String {
    line.replace(PAGE_FIELD, &page.to_string())
}
fn is_page_field(instruction: &str) -> bool {
    instruction
        .split_whitespace()
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case("PAGE"))
}

// Headers, footers, notes and comment paragraphs contain the same Word field runs.
pub(super) fn paragraph_text(paragraph: Node<'_, '_>) -> String {
    let mut line = String::new();
    let mut instruction = String::new();
    let mut replace_result = false;
    for node in paragraph.descendants().filter(Node::is_element) {
        match node.tag_name().name() {
            "fldSimple" if attr(node, "instr").is_some_and(is_page_field) => {
                line.push_str(PAGE_FIELD)
            }
            "instrText" => instruction.push_str(node.text().unwrap_or_default()),
            "fldChar" => match attr(node, "fldCharType") {
                Some("begin") | Some("end") => {
                    instruction.clear();
                    replace_result = false;
                }
                Some("separate") if is_page_field(&instruction) => {
                    line.push_str(PAGE_FIELD);
                    replace_result = true;
                }
                _ => {}
            },
            "t" if !replace_result
                && !node.ancestors().any(|a| {
                    a.has_tag_name("fldSimple") && attr(a, "instr").is_some_and(is_page_field)
                }) =>
            {
                line.push_str(node.text().unwrap_or_default())
            }
            "tab" => line.push('\t'),
            "br" => line.push('\n'),
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_package_parts_resolve() {
        assert_eq!(
            part_name("word/document.xml", "media/a.png").as_deref(),
            Some("word/media/a.png")
        );
        assert_eq!(
            part_name("word/document.xml", "../shared/a.png").as_deref(),
            Some("shared/a.png")
        );
        for path in [
            "../../outside",
            "//host/pic",
            "https://example.invalid/pic",
            "file:///pic",
        ] {
            assert!(part_name("word/document.xml", path).is_none());
        }
    }
    #[test]
    fn page_fields_preserve_literal_text_and_other_field_results() {
        let doc=parse_xml(r#"<p><t>Literal {PAGE} &amp; </t><tab/><fldSimple instr="PAGE"><r><t>1</t></r></fldSimple>
            <t> of </t><fldChar fldCharType="begin"/><instrText>NUMPAGES</instrText><fldChar fldCharType="separate"/>
            <t>27</t><fldChar fldCharType="end"/></p>"#).unwrap();
        assert_eq!(
            page_text(&paragraph_text(doc.root_element()), 12),
            "Literal {PAGE} & \t12 of 27"
        );
    }
}

//! A native, read-only projection of WordprocessingML. Neither fields, macros,
//! external relationships nor alternative HTML chunks are executed.
use super::word_parts::{Package, attr, child, paragraph_text, parse_xml};
use anyhow::{Context as _, Result, ensure};
use gpui_kit::{Image, ImageFormat};
use roxmltree::Node;
use std::{collections::HashMap, io::Cursor, sync::Arc};

#[derive(Default, Debug)]
pub(super) struct WordDocument {
    pub(super) pages: Vec<WordPage>,
    pub(super) comments: Vec<WordComment>,
    pub(super) header: Vec<String>,
    pub(super) footer: Vec<String>,
    pub(super) page_width: f32,
    pub(super) page_height: f32,
    pub(super) margin: [f32; 4],
}
#[derive(Default, Debug)]
pub(super) struct WordPage {
    pub(super) blocks: Vec<WordBlock>,
    pub(super) notes: Vec<String>,
}
#[derive(Debug)]
pub(super) enum WordBlock {
    Paragraph(WordParagraph),
    Table(Vec<Vec<String>>),
    Image(WordImage),
}
#[derive(Default, Debug)]
pub(super) struct WordParagraph {
    pub(super) runs: Vec<WordRun>,
    pub(super) heading: Option<u8>,
    pub(super) numbering: bool,
    pub(super) list_label: Option<String>,
    pub(super) references: Vec<String>,
}
#[derive(Default, Debug, Clone)]
pub(super) struct WordRun {
    pub(super) text: String,
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) underline: bool,
    pub(super) size: Option<f32>,
    pub(super) color: Option<[u8; 3]>,
    pub(super) comment_ids: Vec<String>,
}
#[derive(Debug, Clone)]
pub(super) struct WordImage {
    pub(super) image: Arc<Image>,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) description: String,
}
#[derive(Debug)]
pub(super) struct WordComment {
    pub(super) id: String,
    pub(super) author: String,
    pub(super) date: String,
    pub(super) text: String,
}

fn val<'a>(parent: Node<'a, '_>, name: &str) -> Option<&'a str> {
    attr(child(parent, name)?, "val")
}
fn measure(node: Node<'_, '_>, name: &str, divisor: f32) -> Option<f32> {
    let v = attr(node, name)?.parse::<u32>().ok()? as f32 / divisor;
    Some(v.min(4800.))
}

impl WordRun {
    fn apply(&mut self, properties: Node<'_, '_>) {
        let toggle =
            |n: Node<'_, '_>| !matches!(attr(n, "val"), Some("false" | "0" | "off" | "none"));
        for p in properties.children().filter(Node::is_element) {
            match p.tag_name().name() {
                "b" => self.bold = toggle(p),
                "i" => self.italic = toggle(p),
                "u" => self.underline = toggle(p),
                "sz" => self.size = measure(p, "val", 1.5).map(|n| n.clamp(1., 400.)),
                "color" => {
                    self.color = attr(p, "val")
                        .filter(|s| s.len() == 6)
                        .and_then(|s| u32::from_str_radix(s, 16).ok())
                        .map(|c| [(c >> 16) as u8, (c >> 8) as u8, c as u8])
                }
                _ => {}
            }
        }
    }
}

#[derive(Default)]
struct StyleSheet {
    paragraphs: HashMap<String, (Option<u8>, WordRun)>,
    default: WordRun,
}

impl StyleSheet {
    fn read(package: &mut Package) -> Result<Self> {
        let mut styles = Self::default();
        let Some(xml) = package.related_xml("styles")? else {
            return Ok(styles);
        };
        let doc = parse_xml(&xml)?;
        let root = doc.root_element();
        if let Some(properties) = child(root, "docDefaults")
            .and_then(|n| child(n, "rPrDefault"))
            .and_then(|n| child(n, "rPr"))
        {
            styles.default.apply(properties);
        }
        let nodes: HashMap<_, _> = root
            .children()
            .filter(|n| n.has_tag_name("style"))
            .filter_map(|n| Some((attr(n, "styleId")?, n)))
            .collect();
        for (&id, &node) in &nodes {
            let mut ancestors = vec![node];
            while ancestors.len() < 32 {
                let Some(parent) =
                    val(*ancestors.last().unwrap(), "basedOn").and_then(|id| nodes.get(id))
                else {
                    break;
                };
                if ancestors.contains(parent) {
                    break;
                }
                ancestors.push(*parent);
            }
            let mut run = styles.default.clone();
            let mut level = None;
            for style in ancestors.into_iter().rev() {
                if let Some(properties) = child(style, "rPr") {
                    run.apply(properties);
                }
                if let Some(n) = child(style, "pPr")
                    .and_then(|p| val(p, "outlineLvl"))
                    .and_then(|v| v.parse::<u8>().ok())
                    .filter(|n| *n < 9)
                {
                    level = Some(n + 1);
                } else if let Some(n) = val(style, "name").and_then(heading_level) {
                    level = Some(n);
                }
            }
            if attr(node, "default") == Some("1") && attr(node, "type") == Some("paragraph") {
                styles.default = run.clone();
            }
            styles.paragraphs.insert(id.into(), (level, run));
        }
        Ok(styles)
    }
}

fn heading_level(name: &str) -> Option<u8> {
    name.to_ascii_lowercase()
        .strip_prefix("heading")?
        .trim()
        .parse()
        .ok()
        .filter(|n| (1..=9).contains(n))
}

#[derive(Default)]
struct Lists {
    instances: HashMap<String, String>,
    levels: HashMap<(String, u8), (String, String, u32)>,
    counts: HashMap<(String, u8), u32>,
}
impl Lists {
    fn read(package: &mut Package) -> Result<Self> {
        let mut lists = Self::default();
        if let Some(xml) = package.related_xml("numbering")? {
            let doc = parse_xml(&xml)?;
            for node in doc.root_element().children().filter(Node::is_element) {
                if node.has_tag_name("num") {
                    if let (Some(id), Some(def)) = (attr(node, "numId"), val(node, "abstractNumId"))
                    {
                        lists.instances.insert(id.into(), def.into());
                    }
                } else if let Some(id) = attr(node, "abstractNumId") {
                    for level in node.children().filter(|n| n.has_tag_name("lvl")) {
                        let index = attr(level, "ilvl")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        lists.levels.insert(
                            (id.into(), index),
                            (
                                val(level, "numFmt").unwrap_or("bullet").into(),
                                val(level, "lvlText").unwrap_or("").into(),
                                val(level, "start")
                                    .and_then(|v| v.parse().ok())
                                    .unwrap_or(1),
                            ),
                        );
                    }
                }
            }
        }
        Ok(lists)
    }
    fn next(&mut self, num: Node<'_, '_>) -> Option<String> {
        let id = val(num, "numId")?;
        if id == "0" {
            return None;
        }
        let level = val(num, "ilvl")
            .and_then(|s| s.parse::<u8>().ok())
            .unwrap_or(0)
            .min(8);
        let def = self
            .instances
            .get(id)
            .and_then(|s| self.levels.get(&(s.clone(), level)));
        let Some((format, template, start)) = def else {
            return Some("•".into());
        };
        if format == "bullet" {
            return Some("•".into());
        }
        let key = (id.to_owned(), level);
        let next = self
            .counts
            .get(&key)
            .map_or(*start, |n| n.saturating_add(1));
        self.counts.insert(key, next);
        for nested in level + 1..9 {
            self.counts.remove(&(id.into(), nested));
        }
        let mut label = template.clone();
        for part in 0..=level {
            let value = self.counts.get(&(id.into(), part)).copied().unwrap_or(1);
            label = label.replace(&format!("%{}", part + 1), &value.to_string());
        }
        Some(label)
    }
}

struct Builder {
    package: Package,
    styles: StyleSheet,
    lists: Lists,
    images: HashMap<String, WordImage>,
    active_comments: Vec<String>,
    notes: HashMap<(String, String), String>,
    document: WordDocument,
}
impl Builder {
    fn page(&mut self) -> &mut WordPage {
        self.document.pages.last_mut().unwrap()
    }
    fn page_break(&mut self) {
        if !self.page().blocks.is_empty() {
            self.document.pages.push(WordPage::default());
        }
    }
    fn flush(&mut self, p: &mut WordParagraph) {
        if p.runs.is_empty() && p.references.is_empty() {
            return;
        }
        let rest = WordParagraph {
            heading: p.heading,
            ..Default::default()
        };
        let finished = std::mem::replace(p, rest);
        self.page().blocks.push(WordBlock::Paragraph(finished));
    }

    fn drawing(&mut self, node: Node<'_, '_>) -> Result<Option<WordImage>> {
        let id = node.descendants().find_map(|n| {
            if n.has_tag_name("blip") {
                attr(n, "embed")
            } else if n.has_tag_name("imagedata") {
                attr(n, "id")
            } else {
                None
            }
        });
        let Some(path) = id
            .and_then(|id| self.package.target(id, "image"))
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        if !self.images.contains_key(&path) {
            if !self.package.exists(&path) {
                return Ok(None);
            }
            let bytes = self.package.bytes(&path)?;
            let Ok(format) = image::guess_format(&bytes) else {
                return Ok(None);
            };
            let format_native = match format {
                image::ImageFormat::Png => ImageFormat::Png,
                image::ImageFormat::Jpeg => ImageFormat::Jpeg,
                image::ImageFormat::WebP => ImageFormat::Webp,
                image::ImageFormat::Gif => ImageFormat::Gif,
                image::ImageFormat::Bmp => ImageFormat::Bmp,
                image::ImageFormat::Tiff => ImageFormat::Tiff,
                _ => return Ok(None),
            };
            let (width, height) = image::ImageReader::with_format(Cursor::new(&bytes), format)
                .into_dimensions()
                .context("unsupported_document")?;
            ensure!(
                width > 0 && height > 0 && u64::from(width) * u64::from(height) <= 32_000_000,
                "document_too_complex"
            );
            self.images.insert(
                path.clone(),
                WordImage {
                    image: Arc::new(Image::from_bytes(format_native, bytes)),
                    width: width as f32,
                    height: height as f32,
                    description: path.rsplit('/').next().unwrap_or("").into(),
                },
            );
        }
        let mut image = self.images[&path].clone();
        if let Some(extent) = node.descendants().find(|n| n.has_tag_name("extent")) {
            if let (Some(w), Some(h)) = (measure(extent, "cx", 9525.), measure(extent, "cy", 9525.))
            {
                image.width = w.max(1.);
                image.height = h.max(1.);
            }
        }
        if let Some(label) = node
            .descendants()
            .find(|n| n.has_tag_name("docPr"))
            .and_then(|n| {
                attr(n, "descr")
                    .or_else(|| attr(n, "title"))
                    .or_else(|| attr(n, "name"))
            })
        {
            image.description = label.into();
        }
        Ok(Some(image))
    }

    fn inline(
        &mut self,
        node: Node<'_, '_>,
        template: &WordRun,
        p: &mut WordParagraph,
    ) -> Result<()> {
        let name = node.tag_name().name();
        let text = match name {
            "t" => node.text().unwrap_or(""),
            "tab" => "\t",
            "br" if attr(node, "type") != Some("page") => "\n",
            "cr" => "\n",
            "noBreakHyphen" => "‑",
            "softHyphen" => "\u{00ad}",
            _ => "",
        };
        if !text.is_empty() {
            p.runs.push(WordRun {
                text: text.into(),
                comment_ids: self.active_comments.clone(),
                ..template.clone()
            });
            return Ok(());
        }
        match name {
            "br" | "lastRenderedPageBreak" => {
                self.flush(p);
                self.page_break();
            }
            "drawing" | "pict" => {
                if let Some(image) = self.drawing(node)? {
                    self.flush(p);
                    self.page().blocks.push(WordBlock::Image(image));
                }
            }
            "commentRangeStart" => {
                if let Some(id) = attr(node, "id") {
                    ensure!(self.active_comments.len() < 64, "document_too_complex");
                    self.active_comments.push(id.into());
                }
            }
            "commentRangeEnd" => {
                if let Some(id) = attr(node, "id") {
                    self.active_comments.retain(|c| c != id);
                }
            }
            "commentReference" => {
                if let Some(id) = attr(node, "id") {
                    p.references.push(id.into());
                }
            }
            "footnoteReference" | "endnoteReference" => {
                if let Some(id) = attr(node, "id") {
                    let kind = name.trim_end_matches("Reference");
                    if let Some(note) = self.notes.get(&(kind.into(), id.into())) {
                        let note = format!("{id}  {note}");
                        self.page().notes.push(note);
                    }
                    p.runs.push(WordRun {
                        text: format!("[{id}]"),
                        ..template.clone()
                    });
                }
            }
            "r" => {
                let mut style = template.clone();
                if let Some(props) = child(node, "rPr") {
                    style.apply(props);
                }
                for item in node.children().filter(Node::is_element) {
                    self.inline(item, &style, p)?;
                }
            }
            "hyperlink" | "ins" | "fldSimple" | "sdt" | "sdtContent" | "smartTag" | "customXml" => {
                for item in node.children().filter(Node::is_element) {
                    self.inline(item, template, p)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn paragraph(&mut self, node: Node<'_, '_>) -> Result<()> {
        let props = child(node, "pPr");
        let name = props.and_then(|p| val(p, "pStyle")).unwrap_or_default();
        let (heading, run) = self
            .styles
            .paragraphs
            .get(name)
            .cloned()
            .unwrap_or_else(|| (heading_level(name), self.styles.default.clone()));
        let list_label = props
            .and_then(|p| child(p, "numPr"))
            .and_then(|n| self.lists.next(n));
        if props.and_then(|p| child(p, "pageBreakBefore")).is_some() {
            self.page_break();
        }
        let mut paragraph = WordParagraph {
            heading,
            numbering: list_label.is_some(),
            list_label,
            ..Default::default()
        };
        for item in node.children().filter(Node::is_element) {
            self.inline(item, &run, &mut paragraph)?;
        }
        self.flush(&mut paragraph);
        if props
            .and_then(|p| child(p, "sectPr"))
            .is_some_and(|s| !matches!(val(s, "type"), Some("continuous" | "nextColumn")))
        {
            self.page_break();
        }
        Ok(())
    }

    fn block(&mut self, node: Node<'_, '_>) -> Result<()> {
        match node.tag_name().name() {
            "p" => self.paragraph(node)?,
            "tbl" => {
                let rows = node
                    .children()
                    .filter(|n| n.has_tag_name("tr"))
                    .map(|row| {
                        row.children()
                            .filter(|n| n.has_tag_name("tc"))
                            .map(|cell| {
                                cell.descendants()
                                    .filter(|n| n.has_tag_name("p"))
                                    .map(paragraph_text)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect::<Vec<_>>();
                self.page().blocks.push(WordBlock::Table(rows));
            }
            "sdt" | "sdtContent" | "customXml" => {
                for n in node.children().filter(Node::is_element) {
                    self.block(n)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn parse_docx(bytes: Vec<u8>) -> Result<WordDocument> {
    let mut package = Package::new(bytes)?;
    let source = package.xml(&package.main.clone())?;
    let doc = parse_xml(&source)?;
    ensure!(
        doc.root_element().has_tag_name("document"),
        "unsupported_document"
    );
    let body = child(doc.root_element(), "body").context("unsupported_document")?;
    let styles = StyleSheet::read(&mut package)?;
    let lists = Lists::read(&mut package)?;
    let mut document = WordDocument {
        page_width: 816.,
        page_height: 1056.,
        margin: [96.; 4],
        pages: vec![WordPage::default()],
        ..Default::default()
    };
    if let Some(section) = child(body, "sectPr") {
        if let Some(sz) = child(section, "pgSz") {
            document.page_width = measure(sz, "w", 15.).unwrap_or(816.).max(96.);
            document.page_height = measure(sz, "h", 15.).unwrap_or(1056.).max(96.);
        }
        if let Some(m) = child(section, "pgMar") {
            document.margin =
                ["top", "right", "bottom", "left"].map(|name| measure(m, name, 15.).unwrap_or(96.));
        }
        document.header = package.running_text(section, "header")?;
        document.footer = package.running_text(section, "footer")?;
    }
    if let Some(xml) = package.related_xml("comments")? {
        let comments = parse_xml(&xml)?;
        document.comments = comments
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("comment"))
            .filter_map(|c| {
                Some(WordComment {
                    id: attr(c, "id")?.into(),
                    author: attr(c, "author").unwrap_or("").into(),
                    date: attr(c, "date").unwrap_or("").into(),
                    text: c
                        .children()
                        .filter(|n| n.has_tag_name("p"))
                        .map(paragraph_text)
                        .collect::<Vec<_>>()
                        .join("\n"),
                })
            })
            .collect();
    }
    let mut notes = HashMap::new();
    for (rel, kind) in [("footnotes", "footnote"), ("endnotes", "endnote")] {
        if let Some(xml) = package.related_xml(rel)? {
            let part = parse_xml(&xml)?;
            for node in part
                .root_element()
                .children()
                .filter(|n| n.has_tag_name(kind))
            {
                if let Some(id) = attr(node, "id") {
                    notes.insert(
                        (kind.into(), id.into()),
                        node.descendants()
                            .filter(|n| n.has_tag_name("p"))
                            .map(paragraph_text)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    );
                }
            }
        }
    }
    let mut builder = Builder {
        package,
        styles,
        lists,
        images: HashMap::new(),
        active_comments: Vec::new(),
        notes,
        document,
    };
    for node in body.children().filter(Node::is_element) {
        builder.block(node)?;
    }
    if builder.document.pages.len() > 1 && builder.page().blocks.is_empty() {
        builder.document.pages.pop();
    }
    Ok(builder.document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn docx(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in parts {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(text.as_bytes()).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }
    #[test]
    fn splits_a_run_preserves_entities_and_attaches_comments_at_the_reference() {
        let doc=parse_docx(docx(&[
            ("word/document.xml",r#"<document><body><p><commentRangeStart id="0"/><r><rPr><b/></rPr><t>A&amp;B</t><br type="page"/><t>C</t></r><commentRangeEnd id="0"/><r><commentReference id="0"/></r></p><tbl><tr><tc><p><r><t>D</t></r></p></tc></tr></tbl></body></document>"#),
            ("word/_rels/document.xml.rels",r#"<Relationships><Relationship Id="r3" Type="word/comments" Target="annotations.xml"/></Relationships>"#),
            ("word/annotations.xml",r#"<comments><comment id="0" author="Ada"><p><r><t>Review</t></r></p></comment></comments>"#),
        ])).unwrap();
        assert_eq!(doc.pages.len(), 2);
        let WordBlock::Paragraph(p) = &doc.pages[0].blocks[0] else {
            panic!()
        };
        assert_eq!(p.runs[0].text, "A&B");
        assert!(p.runs[0].bold);
        let WordBlock::Paragraph(p) = &doc.pages[1].blocks[0] else {
            panic!()
        };
        assert_eq!(p.runs[0].text, "C");
        assert_eq!(p.runs[0].comment_ids, ["0"]);
        assert_eq!(p.references, ["0"]);
        assert_eq!(doc.comments[0].author, "Ada");
        assert!(matches!(&doc.pages[1].blocks[1],WordBlock::Table(rows) if rows[0]==["D"]));
    }
    #[test]
    fn only_valid_word_bodies_open_and_empty_documents_keep_their_page() {
        for xml in ["<wrong/>", "<document><body>", "<document/>"] {
            assert!(parse_docx(docx(&[("word/document.xml", xml)])).is_err());
        }
        assert_eq!(
            parse_docx(docx(&[(
                "word/document.xml",
                "<document><body><p/></body></document>"
            )]))
            .unwrap()
            .pages
            .len(),
            1
        );
    }
}

//! A Word document's text read into blocks, each with where it stands in the original.

use std::{
    io::{Read, Seek},
    ops::Range,
};

use super::{
    blocks::{Block, Kept, KeptKind, Paragraph, ParagraphStyle, Span, TableBlock, TextSpan},
    runs,
    styles::{alignment, Listed, Looks, NAMESPACE},
    table::{self, SourceTable},
    NUMBERING, SETTINGS, STYLES, THEME,
};
use crate::office::{
    package::{Package, Part},
    theme::ThemeFonts,
    xml::{Element, Tree},
    OfficeError, ReadOnly,
};

const STRICT_NAMESPACE: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";

/// The most characters shown of something kept, such as a long table.
const MAX_KEPT_TEXT: usize = 5_000;

/// A4's between margins of 2.5 cm, for a document that doesn't say its own.
const USUAL_PAGE: (u32, u32) = (11_906, 1_417);

/// The parts of a document its blocks come from.
pub struct Document {
    pub xml: String,
    pub looks: Looks,
    pub read_only: Option<ReadOnly>,
    /// How wide its text is, in twentieths of a point.
    pub text_width: u32,
}

impl Document {
    pub fn read<R: Read + Seek>(package: &mut Package<R>) -> Result<Document, OfficeError> {
        let name = package.document.clone();
        let xml = package.part(&name)?.ok_or(OfficeError::Unreadable)?;
        let styles = read_part(package, STYLES)?;
        let numbering = read_part(package, NUMBERING)?;
        let settings = read_part(package, SETTINGS)?;
        // A document can be read without its theme, so a broken one doesn't refuse it.
        let theme = read_part(package, THEME)?;
        let fonts = theme.and_then(|xml| Some(ThemeFonts::read(&Tree::parse(&xml).ok()?)));
        let (namespace, text_width) = {
            let tree = Tree::parse(&xml)?;
            (namespace(&tree)?, text_width(&tree))
        };
        let read_only = if package.is_signed() {
            Some(ReadOnly::Signed)
        } else if settings.as_deref().map(is_protected).transpose()? == Some(true) {
            Some(ReadOnly::Protected)
        } else if namespace == STRICT_NAMESPACE {
            Some(ReadOnly::Strict)
        } else {
            None
        };
        Ok(Document {
            looks: Looks::read(styles, numbering, fonts.unwrap_or_default())?,
            xml,
            read_only,
            text_width,
        })
    }

    pub fn blocks(&self) -> Result<Vec<Block>, OfficeError> {
        let tree = Tree::parse(&self.xml)?;
        let source = Source::read(&tree, &self.looks)?;
        Ok(source.blocks.into_iter().map(|block| block.block).collect())
    }

    /// The styles to choose from, `blocks` being what the document holds.
    pub fn styles(&self, blocks: &[Block]) -> Vec<ParagraphStyle> {
        self.looks.offered(blocks)
    }
}

fn read_part<R: Read + Seek>(
    package: &mut Package<R>,
    part: Part,
) -> Result<Option<String>, OfficeError> {
    match package.name_of(part)? {
        Some(name) => package.part(&name),
        None => Ok(None),
    }
}

fn is_protected(settings: &str) -> Result<bool, OfficeError> {
    let tree = Tree::parse(settings)?;
    Ok(tree
        .child(&tree.root, "w:documentProtection")
        .and_then(|protection| tree.attribute(protection, "w:enforcement"))
        .is_some_and(|enforced| matches!(enforced.as_str(), "1" | "true" | "on")))
}

/// The namespace the document's `w:` stands for; every element is told by that prefix, which all
/// known programs write.
fn namespace(tree: &Tree) -> Result<String, OfficeError> {
    tree.attribute(&tree.root, "xmlns:w")
        .filter(|namespace| [NAMESPACE, STRICT_NAMESPACE].contains(&namespace.as_str()))
        .filter(|_| tree.name(&tree.root) == "w:document")
        .ok_or(OfficeError::Unreadable)
}

/// How wide the text of the document's last section is.
fn text_width(tree: &Tree) -> u32 {
    let section = tree
        .child(&tree.root, "w:body")
        .and_then(|body| tree.child(body, "w:sectPr"));
    let length = |element: &str, name: &str| -> Option<u32> {
        let element = tree.child(section?, element)?;
        tree.attribute(element, name)?.parse().ok()
    };
    let (page, margin) = USUAL_PAGE;
    let margins = [("w:left", margin), ("w:right", margin), ("w:gutter", 0)]
        .map(|(name, usual)| length("w:pgMar", name).unwrap_or(usual));
    let width = length("w:pgSz", "w:w").unwrap_or(page);
    let left = margins.into_iter().fold(width, u32::saturating_sub);
    match left {
        0 => page - 2 * margin,
        width => width.min(table::MAX_WIDTH),
    }
}

/// A document's blocks over its XML.
pub struct Source<'a> {
    pub blocks: Vec<SourceBlock<'a>>,
    pub kept: Vec<KeptSource>,
    /// Where a first block goes in a document without any.
    pub start: usize,
}

pub struct SourceBlock<'a> {
    pub block: Block,
    pub range: Range<usize>,
    /// Bookmarks and the like that stand before it, between the blocks.
    pub before: Vec<Mark<'a>>,
    pub paragraph: Option<SourceParagraph<'a>>,
    pub table: Option<SourceTable<'a>>,
}

pub struct SourceParagraph<'a> {
    pub start_tag: &'a str,
    pub properties: Option<Element>,
    pub style: Option<String>,
    pub list: Option<Listed>,
    pub pieces: Vec<Piece<'a>>,
}

pub struct KeptSource {
    pub xml: String,
    /// Whether it stands inside a paragraph.
    pub inline: bool,
}

pub enum Piece<'a> {
    Text {
        text: String,
        /// Its run's `w:rPr`.
        look: Option<&'a str>,
    },
    Kept(usize),
    Mark(Mark<'a>),
}

/// A place in the text that something elsewhere refers to. The app is never shown one, and an edit
/// around it leaves it there.
#[derive(Debug, Clone)]
pub struct Mark<'a> {
    pub xml: std::borrow::Cow<'a, str>,
    /// Whether it may also stand between paragraphs.
    pub anywhere: bool,
}

impl<'a> Source<'a> {
    pub fn read(tree: &Tree<'a>, looks: &Looks) -> Result<Source<'a>, OfficeError> {
        let body = tree
            .child(&tree.root, "w:body")
            .filter(|body| !tree.start_tag(body).ends_with("/>"))
            .ok_or(OfficeError::Unreadable)?;
        let mut kept = Vec::new();
        let (blocks, _) = read_blocks(tree, body, looks, Some(text_width(tree)), &mut kept);
        Ok(Source {
            blocks,
            kept,
            start: body.inner.start,
        })
    }
}

/// The blocks in `container`, the body or a cell, and what marks stand after the last. Tables in it
/// are kept whole unless it says how `wide` its text is.
pub fn read_blocks<'a>(
    tree: &Tree<'a>,
    container: &Element,
    looks: &Looks,
    wide: Option<u32>,
    kept: &mut Vec<KeptSource>,
) -> (Vec<SourceBlock<'a>>, Vec<Mark<'a>>) {
    let mut blocks = Vec::new();
    let mut before = Vec::new();
    // How many fields are open: a table of contents is one that spans many paragraphs.
    let mut fields = 0;
    for element in &container.children {
        let name = tree.name(element);
        if ["w:sectPr", "w:proofErr", "w:tcPr"].contains(&name) {
            continue;
        }
        if let Some(mark) = mark(tree, element) {
            before.push(mark);
            continue;
        }
        let (opened, closed) = fields_in(tree, element);
        let spans_fields = fields > 0 || opened > 0 || closed > 0;
        fields = (fields - closed).max(0) + opened;
        let mut source = SourceBlock {
            block: Block::Paragraph(Paragraph::default()),
            range: element.range.clone(),
            before: std::mem::take(&mut before),
            paragraph: None,
            table: None,
        };
        if name == "w:p" && !spans_fields && is_editable(tree, element) {
            let (block, paragraph) = paragraph(tree, element, looks, kept);
            source.block = Block::Paragraph(block);
            source.paragraph = Some(paragraph);
            blocks.push(source);
            continue;
        }
        let kind = match name {
            "w:tbl" => KeptKind::Table,
            "w:p" | "w:sdt" if spans_fields => KeptKind::Field,
            "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" => KeptKind::Change,
            _ => KeptKind::Other,
        };
        let text = shown_text(tree, element);
        let whole = keep(kept, kind, tree.raw(element).to_string(), text, false);
        let table = wide
            .filter(|_| name == "w:tbl" && !spans_fields)
            .and_then(|wide| table::read(tree, element, looks, wide));
        source.block = match table {
            Some((table, over)) => {
                source.table = Some(over);
                Block::Table(TableBlock {
                    kept: Some(whole.kept),
                    kind,
                    text: whole.text,
                    table,
                })
            }
            None => Block::Kept(whole),
        };
        blocks.push(source);
    }
    (blocks, before)
}

fn keep(
    all: &mut Vec<KeptSource>,
    kind: KeptKind,
    xml: String,
    text: String,
    inline: bool,
) -> Kept {
    all.push(KeptSource { xml, inline });
    Kept {
        kept: all.len() - 1,
        kind,
        text,
    }
}

fn paragraph<'a>(
    tree: &Tree<'a>,
    element: &Element,
    looks: &Looks,
    kept: &mut Vec<KeptSource>,
) -> (Paragraph, SourceParagraph<'a>) {
    let properties = tree.child(element, "w:pPr").cloned();
    let style = properties
        .as_ref()
        .and_then(|properties| tree.value_of(properties, "w:pStyle"));
    let list = properties
        .as_ref()
        .and_then(|properties| looks.list(tree, properties));
    let mut reading = Reading {
        tree,
        looks,
        kept,
        spans: Vec::new(),
        pieces: Vec::new(),
        field: None,
    };
    for child in &element.children {
        match tree.name(child) {
            "w:pPr" | "w:proofErr" => {}
            "w:r" => reading.run(child),
            name => reading.inline(child, name),
        }
    }
    let Reading { spans, pieces, .. } = reading;
    let paragraph = Paragraph {
        heading: style.as_ref().and_then(|style| looks.heading(style)),
        list: list.as_ref().map(|(_, list)| *list),
        alignment: properties
            .as_ref()
            .and_then(|properties| alignment(tree, properties)),
        style: looks.of_paragraph(style.as_deref()),
        spans,
    };
    let source = SourceParagraph {
        start_tag: tree.start_tag(element),
        properties,
        style,
        list,
        pieces,
    };
    (paragraph.tidied(), source)
}

/// A field being read: its code, and the result Word last put there.
struct Field {
    depth: usize,
    xml: String,
    text: String,
    in_result: bool,
}

struct Reading<'s, 'a> {
    tree: &'s Tree<'a>,
    looks: &'s Looks,
    kept: &'s mut Vec<KeptSource>,
    spans: Vec<Span>,
    pieces: Vec<Piece<'a>>,
    field: Option<Field>,
}

impl<'a> Reading<'_, 'a> {
    fn run(&mut self, run: &Element) {
        let tree = self.tree;
        let properties = tree.child(run, "w:rPr");
        let look = properties.map(|properties| tree.raw(properties));
        let shown = properties.map(|properties| {
            runs::read(tree, properties, &self.looks.fonts)
                .over(&self.looks.of_characters(tree, properties))
        });
        let shown = shown.unwrap_or_default();
        for child in &run.children {
            let name = tree.name(child);
            if name == "w:rPr" || name == "w:lastRenderedPageBreak" {
                continue;
            }
            // A run holds several things at times; each gets one of its own.
            let xml = || format!("<w:r>{}{}</w:r>", look.unwrap_or(""), tree.raw(child));
            if name == "w:fldChar" {
                self.field_mark(child, xml());
                continue;
            }
            if let Some(field) = &mut self.field {
                field.xml.push_str(&xml());
                if field.in_result {
                    field.text.push_str(&shown_text(tree, child));
                }
                continue;
            }
            let text = match name {
                "w:t" => written_text(tree, child),
                "w:tab" => Some("\t".to_string()),
                _ => None,
            };
            if let Some(text) = text {
                self.spans.push(Span::Text(TextSpan {
                    text: text.clone(),
                    look: shown.clone(),
                }));
                self.pieces.push(Piece::Text { text, look });
                continue;
            }
            let kind = match name {
                "w:commentReference" => {
                    self.pieces.push(Piece::Mark(Mark {
                        xml: xml().into(),
                        anywhere: false,
                    }));
                    continue;
                }
                "w:drawing" | "w:pict" | "w:object" | "mc:AlternateContent" => KeptKind::Picture,
                "w:footnoteReference" | "w:endnoteReference" => KeptKind::Note,
                "w:cr" => KeptKind::LineBreak,
                "w:br" => match tree.attribute(child, "w:type").as_deref() {
                    Some("page" | "column") => KeptKind::PageBreak,
                    _ => KeptKind::LineBreak,
                },
                _ => KeptKind::Other,
            };
            self.keep(kind, xml(), shown_text(tree, child));
        }
    }

    /// Something beside the paragraph's runs.
    fn inline(&mut self, element: &Element, name: &str) {
        let tree = self.tree;
        if let Some(field) = &mut self.field {
            field.xml.push_str(tree.raw(element));
            if field.in_result {
                field.text.push_str(&shown_text(tree, element));
            }
            return;
        }
        if let Some(mark) = mark(tree, element) {
            self.pieces.push(Piece::Mark(mark));
            return;
        }
        let kind = match name {
            "w:hyperlink" => KeptKind::Link,
            "w:fldSimple" => KeptKind::Field,
            "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" => KeptKind::Change,
            _ => KeptKind::Other,
        };
        self.keep(
            kind,
            tree.raw(element).to_string(),
            shown_text(tree, element),
        );
    }

    fn field_mark(&mut self, element: &Element, xml: String) {
        let kind = self.tree.attribute(element, "w:fldCharType");
        let field = self.field.get_or_insert_with(|| Field {
            depth: 0,
            xml: String::new(),
            text: String::new(),
            in_result: false,
        });
        field.xml.push_str(&xml);
        match kind.as_deref() {
            Some("begin") => field.depth += 1,
            Some("separate") if field.depth == 1 => field.in_result = true,
            Some("end") => field.depth = field.depth.saturating_sub(1),
            _ => {}
        }
        if field.depth == 0 {
            if let Some(Field { xml, text, .. }) = self.field.take() {
                self.keep(KeptKind::Field, xml, text);
            }
        }
    }

    fn keep(&mut self, kind: KeptKind, xml: String, text: String) {
        let kept = keep(self.kept, kind, xml, text, true);
        self.pieces.push(Piece::Kept(kept.kept));
        self.spans.push(Span::Kept(kept));
    }
}

pub fn mark<'a>(tree: &Tree<'a>, element: &Element) -> Option<Mark<'a>> {
    let anywhere = match tree.name(element) {
        "w:bookmarkStart" | "w:bookmarkEnd" | "w:permStart" | "w:permEnd" => true,
        "w:commentRangeStart" | "w:commentRangeEnd" => false,
        _ => return None,
    };
    Some(Mark {
        xml: tree.raw(element).into(),
        anywhere,
    })
}

/// Whether the paragraph `element` can be written anew from what is read of it.
fn is_editable(tree: &Tree, element: &Element) -> bool {
    let properties = tree.child(element, "w:pPr");
    let plain = properties.is_none_or(|properties| {
        // The last paragraph of a section holds its page layout.
        let ends_section = tree.child(properties, "w:sectPr").is_some();
        let changed = tree.child(properties, "w:rPr").is_some_and(|mark| {
            ["w:ins", "w:del", "w:moveFrom", "w:moveTo"]
                .iter()
                .any(|name| tree.child(mark, name).is_some())
        });
        !ends_section && !changed
    });
    // A field that starts inside a link and ends outside it can't be kept as one piece.
    plain
        && element
            .children
            .iter()
            .filter(|child| tree.name(child) != "w:r")
            .all(|child| fields_in(tree, child) == (0, 0))
}

/// How many fields `element` leaves open, and how many it closes that were opened before it.
pub fn fields_in(tree: &Tree, element: &Element) -> (i64, i64) {
    let (mut opened, mut closed) = (0, 0);
    tree.walk(element, &mut |element| {
        if tree.name(element) == "w:fldChar" {
            match tree.attribute(element, "w:fldCharType").as_deref() {
                Some("begin") => opened += 1,
                Some("end") if opened > 0 => opened -= 1,
                Some("end") => closed += 1,
                _ => {}
            }
        }
    });
    (opened, closed)
}

/// The text of a `w:t`; `None` when it holds more than text.
fn written_text(tree: &Tree, element: &Element) -> Option<String> {
    let text = tree.text(element)?;
    let kept_spaces = tree.attribute(element, "xml:space").as_deref() == Some("preserve");
    let text = match kept_spaces {
        true => &text,
        false => text.trim_matches([' ', '\t', '\r', '\n']),
    };
    Some(text.replace("\r\n", " ").replace(['\r', '\n'], " "))
}

/// What a reader sees of `element`, as far as it is text.
fn shown_text(tree: &Tree, element: &Element) -> String {
    let mut text = String::new();
    add_text(tree, element, &mut text);
    let text = text.trim_end_matches(['\n', '\t']);
    match text.char_indices().nth(MAX_KEPT_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

fn add_text(tree: &Tree, element: &Element, text: &mut String) {
    match tree.name(element) {
        "w:t" => text.push_str(&written_text(tree, element).unwrap_or_default()),
        "w:tab" => text.push('\t'),
        "w:br" | "w:cr" => text.push('\n'),
        "w:noBreakHyphen" => text.push('-'),
        // The same again, for programs that can't show the first; and what was moved away.
        "mc:Fallback" | "w:moveFrom" | "w:pPr" | "w:rPr" => {}
        name => {
            for child in &element.children {
                add_text(tree, child, text);
            }
            match name {
                "w:tc" => {
                    while text.ends_with('\n') {
                        text.pop();
                    }
                    text.push('\t');
                }
                "w:tr" => {
                    text.pop();
                    text.push('\n');
                }
                "w:p" => text.push('\n'),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::package::MAX_PART_BYTES;
    use crate::word::{
        blocks::ListKind::{Bullet, Number},
        blocks::TextLook,
        styles::NAMESPACE,
        template,
        test_files::{
            blocks, document_xml, heading, item, kept, opened, paragraph, plain, styled, text,
            word, word_with, zip_of,
        },
    };

    fn only_kept(file: &[u8]) -> Kept {
        match blocks(file).remove(0) {
            Block::Kept(kept) => kept,
            Block::Table(block) => panic!("{block:?} isn't only kept"),
            Block::Paragraph(mut paragraph) => match paragraph.spans.remove(0) {
                Span::Kept(kept) => kept,
                span => panic!("{span:?} isn't kept"),
            },
        }
    }

    #[test]
    fn paragraphs_are_read_with_their_emphasis_spaces_and_escapes() {
        let file = word(
            "<w:p><w:r><w:t xml:space=\"preserve\">a &amp; </w:t></w:r>\
             <w:r><w:rPr><w:b/></w:rPr><w:t>b</w:t></w:r>\
             <w:r><w:rPr><w:b w:val=\"0\"/><w:i/></w:rPr><w:tab/><w:t> c </w:t></w:r></w:p>\
             <w:p/><w:p></w:p>",
        );
        let first = vec![
            text("a & "),
            styled("b", true, false),
            Span::Text(TextSpan {
                text: "\tc".to_string(),
                look: TextLook {
                    bold: Some(false),
                    italic: Some(true),
                    ..TextLook::default()
                },
            }),
        ];
        assert_eq!(
            blocks(&file),
            [paragraph(first), paragraph(vec![]), paragraph(vec![])]
        );
    }

    #[test]
    fn headings_are_told_by_the_name_of_their_style_and_lists_by_their_definition() {
        let styled = |style: &str, more: &str| {
            format!(
                "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/>{more}</w:pPr>\
                 <w:r><w:t>x</w:t></w:r></w:p>"
            )
        };
        let number = |id: u8, level: u8| {
            format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{id}\"/></w:numPr>")
        };
        let body = [
            styled("berschrift1", ""),
            styled("berschrift1", &number(2, 0)),
            styled("Titel", ""),
            styled("Listenabsatz", &number(1, 2)),
            styled("Listenabsatz", &number(2, 0)),
            styled("Aufzhlung", ""),
            styled("Eigene", ""),
            styled("Aufzhlung", &number(0, 0)),
            styled("Unbekannt", &number(77, 0)),
        ];
        let of = |style: &str, block: Block| match block {
            Block::Paragraph(paragraph) => Block::Paragraph(Paragraph {
                style: Some(style.to_string()),
                ..paragraph
            }),
            kept => kept,
        };
        assert_eq!(
            blocks(&word(&body.concat())),
            [
                of("berschrift1", heading(1, "x")),
                of("berschrift1", heading(1, "x")),
                of("Titel", plain("x")),
                of("Listenabsatz", item(Bullet, 2, "x")),
                of("Listenabsatz", item(Number, 0, "x")),
                of("Aufzhlung", item(Bullet, 0, "x")),
                of("Eigene", item(Bullet, 0, "x")),
                of("Aufzhlung", plain("x")),
                plain("x"),
            ]
        );
    }

    #[test]
    fn what_isnt_text_is_kept_in_its_place_with_what_it_says() {
        let table = "<w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p></w:tc>\
             <w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr>\
             <w:tr><w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc></w:tr></w:tbl>";
        let kept = only_kept(&word(table));
        assert_eq!(
            (kept.kind, kept.text.as_str()),
            (KeptKind::Table, "a\tb\nc")
        );

        let field = "<w:p><w:r><w:fldChar w:fldCharType=\"begin\"/></w:r>\
             <w:r><w:instrText>PAGE</w:instrText></w:r>\
             <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r><w:r><w:t>7</w:t></w:r>\
             <w:r><w:fldChar w:fldCharType=\"end\"/></w:r></w:p>";
        let kept = only_kept(&word(field));
        assert_eq!((kept.kind, kept.text.as_str()), (KeptKind::Field, "7"));

        for (xml, kind, says) in [
            (
                "<w:hyperlink><w:r><w:t>here</w:t></w:r></w:hyperlink>",
                KeptKind::Link,
                "here",
            ),
            ("<w:r><w:drawing/></w:r>", KeptKind::Picture, ""),
            ("<w:r><w:br/></w:r>", KeptKind::LineBreak, "\n"),
            (
                "<w:r><w:br w:type=\"page\"/></w:r>",
                KeptKind::PageBreak,
                "\n",
            ),
            (
                "<w:r><w:footnoteReference w:id=\"2\"/></w:r>",
                KeptKind::Note,
                "",
            ),
            (
                "<w:ins><w:r><w:t>new</w:t></w:r></w:ins>",
                KeptKind::Change,
                "new",
            ),
        ] {
            let kept = only_kept(&word(&format!("<w:p>{xml}</w:p>")));
            assert_eq!(kept.kind, kind, "{xml}");
            assert_eq!(kept.text, says.trim_end(), "{xml}");
        }
    }

    #[test]
    fn a_table_of_contents_over_many_paragraphs_is_kept_whole() {
        let mark = |kind: &str| format!("<w:r><w:fldChar w:fldCharType=\"{kind}\"/></w:r>");
        let (begin, end) = (mark("begin"), mark("end"));
        let body = format!(
            "<w:p>{begin}<w:r><w:t>One</w:t></w:r></w:p><w:p><w:r><w:t>Two</w:t></w:r></w:p>\
             <w:p>{end}</w:p><w:p><w:r><w:t>Text</w:t></w:r></w:p>"
        );
        assert_eq!(
            blocks(&word(&body)),
            [
                Block::Kept(kept(0)),
                Block::Kept(kept(1)),
                Block::Kept(kept(2)),
                plain("Text"),
            ]
        );
    }

    #[test]
    fn a_paragraph_that_ends_a_section_or_was_added_as_a_change_is_kept() {
        for properties in ["<w:sectPr/>", "<w:rPr><w:ins/></w:rPr>"] {
            let file = word(&format!(
                "<w:p><w:pPr>{properties}</w:pPr><w:r><w:t>x</w:t></w:r></w:p>"
            ));
            assert_eq!(blocks(&file), [Block::Kept(kept(0))], "{properties}");
        }
    }

    #[test]
    fn a_signed_protected_or_strict_document_is_only_read() {
        let body = "<w:p><w:r><w:t>x</w:t></w:r></w:p>";
        let strict = document_xml(body).replace(NAMESPACE, STRICT_NAMESPACE);
        let protection = |enforced: &str| {
            format!("<w:settings><w:documentProtection w:enforcement=\"{enforced}\"/></w:settings>")
        };
        for (name, xml, expected) in [
            (
                "_xmlsignatures/sig1.xml",
                String::new(),
                Some(ReadOnly::Signed),
            ),
            (
                "word/settings.xml",
                protection("1"),
                Some(ReadOnly::Protected),
            ),
            ("word/settings.xml", protection("0"), None),
            ("word/document.xml", strict, Some(ReadOnly::Strict)),
        ] {
            let file = word_with(body, &[(name, &xml)]);
            assert_eq!(opened(&file).unwrap().read_only, expected, "{name}");
            assert_eq!(blocks(&file), [plain("x")]);
        }
    }

    #[test]
    fn a_broken_or_hostile_file_is_refused() {
        let refused = |file: &[u8]| opened(file).and_then(|document| document.blocks()).err();
        assert_eq!(refused(b"no zip"), Some(OfficeError::Unreadable));
        // What a password makes of a Word file.
        assert_eq!(
            refused(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"),
            Some(OfficeError::Unreadable)
        );
        assert_eq!(
            refused(&zip_of(&[("other.txt", b"x")])),
            Some(OfficeError::Unreadable)
        );
        let with = |xml: &str| word_with("", &[("word/document.xml", xml)]);
        let bomb = "<!DOCTYPE w:document [<!ENTITY a \"aaaaaaaa\">]>".to_string()
            + document_xml("").trim_start_matches("<?xml version=\"1.0\"?>\r\n");
        assert_eq!(refused(&with(&bomb)), Some(OfficeError::Unreadable));
        assert_eq!(
            refused(&with("<w:document>")),
            Some(OfficeError::Unreadable)
        );
        assert_eq!(
            refused(&with("<html><body/></html>")),
            Some(OfficeError::Unreadable)
        );
        let deep = "<w:sdt>".repeat(100_000);
        assert_eq!(
            refused(&word(&deep)),
            Some(OfficeError::Unreadable),
            "not a stack overflow"
        );
        let huge = " ".repeat(MAX_PART_BYTES as usize + 1);
        assert_eq!(refused(&with(&huge)), Some(OfficeError::TooLarge));
    }

    #[test]
    fn the_template_is_an_empty_document() {
        assert_eq!(blocks(&template::empty().unwrap()), [paragraph(vec![])]);
    }
}

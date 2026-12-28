//! Word files made in memory, as a German Word would write them.

use std::io::{Cursor, Read, Write};

use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};

use super::{
    blocks::{Block, Kept, List, ListKind, Paragraph, Span, TextLook, TextSpan},
    document::Document,
    patch,
    styles::NAMESPACE,
};
use crate::office::{package::Package, OfficeError};

pub const PICTURE: &[u8] = b"\x89PNG not really a picture, but the same bytes before and after";

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub fn styles() -> String {
    format!(
        "<w:styles xmlns:w=\"{NAMESPACE}\">\
         <w:style w:styleId=\"Standard\"><w:name w:val=\"Normal\"/></w:style>\
         <w:style w:styleId=\"berschrift1\"><w:name w:val=\"heading 1\"/>\
         <w:next w:val=\"Standard\"/></w:style>\
         <w:style w:styleId=\"Titel\"><w:name w:val=\"Title\"/><w:next w:val=\"Standard\"/></w:style>\
         <w:style w:styleId=\"Listenabsatz\"><w:name w:val=\"List Paragraph\"/></w:style>\
         <w:style w:styleId=\"Aufzhlung\"><w:name w:val=\"List Bullet\"/><w:pPr><w:numPr>\
         <w:numId w:val=\"1\"/></w:numPr></w:pPr></w:style>\
         <w:style w:styleId=\"Eigene\"><w:name w:val=\"Mine\"/><w:basedOn w:val=\"Aufzhlung\"/>\
         </w:style></w:styles>"
    )
}

/// Number 1 has bullets, number 2 counts.
pub fn numbering() -> String {
    let levels = |format: &str| -> String {
        (0..9)
            .map(|level| {
                format!("<w:lvl w:ilvl=\"{level}\"><w:numFmt w:val=\"{format}\"/></w:lvl>")
            })
            .collect()
    };
    format!(
        "<w:numbering xmlns:w=\"{NAMESPACE}\">\
         <w:abstractNum w:abstractNumId=\"0\">{}</w:abstractNum>\
         <w:abstractNum w:abstractNumId=\"1\">{}</w:abstractNum>\
         <w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num>\
         <w:num w:numId=\"2\"><w:abstractNumId w:val=\"1\"/></w:num></w:numbering>",
        levels("bullet"),
        levels("decimal")
    )
}

pub fn document_xml(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\r\n<w:document xmlns:w=\"{NAMESPACE}\"><w:body>{body}\
         <w:sectPr><w:pgSz w:w=\"11906\"/></w:sectPr></w:body></w:document>"
    )
}

pub fn zip_of(parts: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in parts {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A file with `body`, the styles and lists above, a picture and `more`, which replaces a part of
/// the same name.
pub fn word_with(body: &str, more: &[(&str, &str)]) -> Vec<u8> {
    let relation = |id: usize, kind: &str, target: &str| {
        format!("<Relationship Id=\"rId{id}\" Type=\"{OFFICE}/{kind}\" Target=\"{target}\"/>")
    };
    let relations = |inner: String| format!("<Relationships>{inner}</Relationships>");
    let mut parts: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", "<Types></Types>".to_string()),
        (
            "_rels/.rels",
            relations(relation(1, "officeDocument", "word/document.xml")),
        ),
        ("word/document.xml", document_xml(body)),
        (
            "word/_rels/document.xml.rels",
            relations(
                relation(1, "styles", "styles.xml")
                    + &relation(2, "numbering", "/word/numbering.xml")
                    + &relation(3, "settings", "../word/settings.xml"),
            ),
        ),
        ("word/styles.xml", styles()),
        ("word/numbering.xml", numbering()),
        ("word/settings.xml", "<w:settings/>".to_string()),
    ];
    for (name, xml) in more {
        match parts.iter_mut().find(|(part, _)| part == name) {
            Some((_, part)) => *part = xml.to_string(),
            None => parts.push((name, xml.to_string())),
        }
    }
    let mut bytes: Vec<(&str, &[u8])> = parts
        .iter()
        .map(|(name, xml)| (*name, xml.as_bytes()))
        .collect();
    bytes.push(("word/media/image1.png", PICTURE));
    zip_of(&bytes)
}

pub fn word(body: &str) -> Vec<u8> {
    word_with(body, &[])
}

pub fn opened(file: &[u8]) -> Result<Document, OfficeError> {
    Document::read(&mut Package::open(Cursor::new(file.to_vec()))?)
}

pub fn blocks(file: &[u8]) -> Vec<Block> {
    opened(file).unwrap().blocks().unwrap()
}

/// `file` with `blocks` saved into it by an app that knows no looks but bold and italic.
pub fn saved(file: &[u8], blocks: Vec<Block>) -> Result<Vec<u8>, OfficeError> {
    saved_with(file, blocks, false)
}

/// `file` with `blocks` saved into it, all their looks meant.
pub fn dressed(file: &[u8], blocks: Vec<Block>) -> Result<Vec<u8>, OfficeError> {
    saved_with(file, blocks, true)
}

/// Saved and read back as a save does.
fn saved_with(file: &[u8], blocks: Vec<Block>, looks: bool) -> Result<Vec<u8>, OfficeError> {
    let mut package = Package::open(Cursor::new(file.to_vec()))?;
    let document = Document::read(&mut package)?;
    let (changes, blocks) = patch::patch(&mut package, document, blocks, looks)?;
    let mut new = Cursor::new(Vec::new());
    package.write(&changes, &mut new).unwrap();
    let new = new.into_inner();
    let mut written = Package::open(Cursor::new(new.clone())).unwrap();
    assert!(
        patch::says(&mut written, blocks, looks).unwrap(),
        "{}",
        body(&new)
    );
    Ok(new)
}

pub fn part(file: &[u8], name: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(file)).unwrap();
    let mut text = String::new();
    archive
        .by_name(name)
        .unwrap_or_else(|_| panic!("no part {name}"))
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// What stands between the body's start and its page layout.
pub fn body(file: &[u8]) -> String {
    let xml = part(file, "word/document.xml");
    let start = xml.find("<w:body>").unwrap() + "<w:body>".len();
    let end = xml.rfind("<w:sectPr>").unwrap();
    xml[start..end].to_string()
}

pub fn text(text: &str) -> Span {
    Span::Text(TextSpan {
        text: text.to_string(),
        ..TextSpan::default()
    })
}

pub fn styled(text: &str, bold: bool, italic: bool) -> Span {
    Span::Text(TextSpan {
        text: text.to_string(),
        look: TextLook {
            bold: bold.then_some(true),
            italic: italic.then_some(true),
            ..TextLook::default()
        },
    })
}

pub fn kept(number: usize) -> Kept {
    Kept {
        kept: number,
        kind: Default::default(),
        text: String::new(),
    }
}

pub fn paragraph(spans: Vec<Span>) -> Block {
    Block::Paragraph(Paragraph {
        spans,
        ..Paragraph::default()
    })
}

pub fn plain(words: &str) -> Block {
    paragraph(vec![text(words)])
}

pub fn heading(level: u8, words: &str) -> Block {
    Block::Paragraph(Paragraph {
        heading: Some(level),
        list: None,
        style: None,
        alignment: None,
        spans: vec![text(words)],
    })
}

pub fn item(kind: ListKind, level: u8, words: &str) -> Block {
    Block::Paragraph(Paragraph {
        heading: None,
        list: Some(List { kind, level }),
        style: None,
        alignment: None,
        spans: vec![text(words)],
    })
}

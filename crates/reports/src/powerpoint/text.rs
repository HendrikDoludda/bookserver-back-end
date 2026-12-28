//! A text of a slide, its paragraphs each with where it stands in the original.

use std::ops::Range;

use super::model::{Paragraph, MAX_LEVEL};
use crate::office::{
    text::{Kept, KeptKind, Span, TextLook, TextSpan},
    xml::{Element, Tree},
};

/// Whether each level is bold and italic unless a run says otherwise.
pub type Emphasis = [(bool, bool); MAX_LEVEL as usize + 1];

pub struct SourceParagraph<'e, 'a> {
    pub range: Range<usize>,
    pub start_tag: &'a str,
    pub level: u8,
    /// Its `a:pPr`.
    pub properties: Option<&'e Element>,
    /// Its `a:endParaRPr`: the look of a text typed at its end.
    pub end: Option<&'e Element>,
    pub pieces: Vec<Piece<'e, 'a>>,
}

pub struct Piece<'e, 'a> {
    pub span: Span,
    /// Its `a:rPr`.
    pub look: Option<&'e Element>,
    /// It as it stands, its tags included.
    pub xml: &'a str,
}

impl SourceParagraph<'_, '_> {
    pub fn plain(&self) -> Paragraph {
        Paragraph {
            level: self.level,
            spans: self.pieces.iter().map(|piece| piece.span.clone()).collect(),
        }
        .tidied()
    }
}

/// The paragraphs of `body`, a text in which each level is as `emphasis` says.
pub fn paragraphs<'e, 'a>(
    tree: &Tree<'a>,
    body: &'e Element,
    emphasis: &Emphasis,
) -> Vec<SourceParagraph<'e, 'a>> {
    let mut kept = 0;
    let mut paragraphs = Vec::new();
    for element in tree.children(body, "a:p") {
        let properties = tree.child(element, "a:pPr");
        let level = properties
            .and_then(|properties| tree.attribute(properties, "lvl"))
            .and_then(|level| level.parse::<u8>().ok())
            .unwrap_or(0)
            .min(MAX_LEVEL);
        let mut pieces = Vec::new();
        for child in &element.children {
            let name = tree.name(child);
            if name == "a:pPr" || name == "a:endParaRPr" {
                continue;
            }
            let look = tree.child(child, "a:rPr");
            let text = match name {
                "a:r" => written_text(tree, child),
                _ => None,
            };
            let span = match text {
                Some(text) => {
                    let (bold, italic) = emphasis[usize::from(level)];
                    let says = |name| super::looks::switch(tree, look?, name);
                    Span::Text(TextSpan {
                        text,
                        look: TextLook {
                            bold: Some(says("b").unwrap_or(bold)),
                            italic: Some(says("i").unwrap_or(italic)),
                            ..TextLook::default()
                        },
                    })
                }
                None => {
                    let kind = match name {
                        "a:br" => KeptKind::LineBreak,
                        "a:fld" => KeptKind::Field,
                        _ => KeptKind::Other,
                    };
                    kept += 1;
                    Span::Kept(Kept {
                        kept: kept - 1,
                        kind,
                        text: shown_text(tree, child),
                    })
                }
            };
            pieces.push(Piece {
                span,
                look,
                xml: tree.raw(child),
            });
        }
        paragraphs.push(SourceParagraph {
            range: element.range.clone(),
            start_tag: tree.start_tag(element),
            level,
            properties,
            end: tree.child(element, "a:endParaRPr"),
            pieces,
        });
    }
    paragraphs
}

/// The text of a run; `None` when it holds more than text.
fn written_text(tree: &Tree, run: &Element) -> Option<String> {
    let only_text = run
        .children
        .iter()
        .all(|child| matches!(tree.name(child), "a:rPr" | "a:t"));
    let mut texts = tree.children(run, "a:t");
    let (Some(text), None, true) = (texts.next(), texts.next(), only_text) else {
        return None;
    };
    let text = tree.text(text)?;
    Some(text.replace("\r\n", " ").replace(['\r', '\n'], " "))
}

/// What a reader sees of `element`, as far as it is text.
pub fn shown_text(tree: &Tree, element: &Element) -> String {
    let mut text = String::new();
    add_text(tree, element, &mut text);
    text
}

fn add_text(tree: &Tree, element: &Element, text: &mut String) {
    match tree.name(element) {
        "a:t" | "m:t" => text.push_str(&tree.text(element).unwrap_or_default()),
        "a:br" => text.push('\n'),
        // The same again, for programs that can't show the first.
        "mc:Fallback" => {}
        _ => {
            for child in &element.children {
                add_text(tree, child, text);
            }
        }
    }
}

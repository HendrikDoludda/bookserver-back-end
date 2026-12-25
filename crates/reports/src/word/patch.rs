//! Edited blocks put into the original document: only the paragraphs that changed are written
//! anew, and in those every letter that stayed keeps the look it had.

use std::{
    collections::HashMap,
    io::{Read, Seek},
    time::{Duration, Instant},
};

use quick_xml::escape::partial_escape;
use similar::{capture_diff_slices_deadline, Algorithm, DiffOp};

use super::{
    blocks::{renumbered, Block, List, Paragraph, Span, MAX_LEVEL},
    document::{Document, Mark, Piece, Source, SourceBlock, SourceParagraph},
    styles::Looks,
    NUMBERING, STYLES,
};
use crate::office::{
    package::{Changes, Package},
    xml::Tree,
    OfficeError,
};

/// How long one comparison takes at most: past it the rest counts as changed, which keeps the text
/// right but may lose a font.
const DIFF_LIMIT: Duration = Duration::from_secs(1);

/// The parts that make `document` say `blocks`; none when it does already.
pub fn patch<R: Read + Seek>(
    package: &mut Package<R>,
    document: Document,
    blocks: Vec<Block>,
) -> Result<Changes, OfficeError> {
    let Document { xml, mut looks, .. } = document;
    let tree = Tree::parse(&xml)?;
    let source = Source::read(&tree, &looks)?;
    let blocks: Vec<Block> = blocks.into_iter().map(Block::tidied).collect();
    check(&blocks, &source)?;

    let regions = regions(&source.blocks, &blocks);
    let mut changes = Changes::new();
    if regions.is_empty() {
        return Ok(changes);
    }
    let had = (looks.styles_xml.clone(), looks.numbering_xml.clone());
    let patched = Patching {
        tree: &tree,
        source: &source,
        blocks: &blocks,
        numbers: vec![None; blocks.len()],
        looks: &mut looks,
    }
    .run(&regions)?;
    changes.insert(package.document.clone(), patched);
    for (part, had, has) in [
        (STYLES, had.0, looks.styles_xml),
        (NUMBERING, had.1, looks.numbering_xml),
    ] {
        let Some(xml) = has.filter(|xml| Some(xml) != had.as_ref()) else {
            continue;
        };
        match (had, package.name_of(part)?) {
            (Some(_), Some(name)) => {
                changes.insert(name, xml);
            }
            _ => package.add_part(part, xml, &mut changes)?,
        }
    }
    Ok(changes)
}

/// Whether `package`, just written, says `blocks`.
pub fn says<R: Read + Seek>(
    package: &mut Package<R>,
    blocks: Vec<Block>,
) -> Result<bool, OfficeError> {
    let blocks = blocks.into_iter().map(Block::tidied).collect();
    Ok(Document::read(package)?.blocks()? == renumbered(blocks))
}

/// Refuses blocks no edit of the document leads to.
fn check(blocks: &[Block], source: &Source) -> Result<(), OfficeError> {
    let mut next = 0;
    let mut kept = |number: usize, inline: bool| {
        let fits = number >= next
            && source
                .kept
                .get(number)
                .is_some_and(|kept| kept.inline == inline);
        next = number.saturating_add(1);
        fits
    };
    let fits = blocks.iter().all(|block| match block {
        Block::Kept(block) => kept(block.kept, false),
        Block::Paragraph(paragraph) => {
            paragraph
                .heading
                .is_none_or(|level| (1..=6).contains(&level))
                && paragraph.list.is_none_or(|list| list.level <= MAX_LEVEL)
                && paragraph.spans.iter().all(|span| match span {
                    Span::Kept(span) => kept(span.kept, true),
                    Span::Text(span) => span.text.chars().all(is_allowed),
                })
        }
    });
    match fits {
        true => Ok(()),
        false => Err(OfficeError::Misfit),
    }
}

/// Whether XML can hold `character`, and a paragraph too: a line break would be another paragraph.
fn is_allowed(character: char) -> bool {
    character == '\t' || (character >= ' ' && !matches!(character, '\u{fffe}' | '\u{ffff}'))
}

/// Blocks of the document, by their places in it, that others take the place of.
struct Region {
    old: std::ops::Range<usize>,
    new: std::ops::Range<usize>,
}

fn regions(old: &[SourceBlock], new: &[Block]) -> Vec<Region> {
    // Compared by number: a block is long, and compared often.
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut number = |block: &Block| {
        let next = known.len();
        *known.entry(key_of(block)).or_insert(next)
    };
    let old: Vec<usize> = old.iter().map(|block| number(&block.block)).collect();
    let new: Vec<usize> = new.iter().map(number).collect();
    let mut regions: Vec<Region> = Vec::new();
    for step in compare(&old, &new) {
        if matches!(step, DiffOp::Equal { .. }) {
            continue;
        }
        let (old, new) = (step.old_range(), step.new_range());
        match regions.last_mut() {
            Some(last) if last.old.end == old.start && last.new.end == new.start => {
                last.old.end = old.end;
                last.new.end = new.end;
            }
            _ => regions.push(Region { old, new }),
        }
    }
    regions
}

fn key_of(block: &Block) -> String {
    let paragraph = match block {
        Block::Kept(kept) => return format!("kept {}", kept.kept),
        Block::Paragraph(paragraph) => paragraph,
    };
    let mut key = format!("{:?} {:?}", paragraph.heading, paragraph.list);
    for span in &paragraph.spans {
        key.push_str(&match span {
            Span::Kept(kept) => format!(" kept {}", kept.kept),
            Span::Text(text) => format!(" {:?} {} {}", text.text, text.bold, text.italic),
        });
    }
    key
}

fn compare<T: std::hash::Hash + Eq + Ord>(old: &[T], new: &[T]) -> Vec<DiffOp> {
    let deadline = Some(Instant::now() + DIFF_LIMIT);
    capture_diff_slices_deadline(Algorithm::Myers, old, new, deadline)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Letter(char),
    Kept(usize),
    /// Where a paragraph ends.
    End,
}

/// The region's old blocks, letter by letter.
#[derive(Default)]
struct Old<'a> {
    keys: Vec<Key>,
    /// The look of each, and the block it is in.
    from: Vec<(Option<&'a str>, usize)>,
    /// What stands before the letter at a place.
    marks: Vec<(usize, Mark<'a>)>,
}

impl<'a> Old<'a> {
    fn push(&mut self, key: Key, look: Option<&'a str>, block: usize) {
        self.keys.push(key);
        self.from.push((look, block));
    }

    fn of(blocks: &[SourceBlock<'a>], range: std::ops::Range<usize>) -> Old<'a> {
        let mut old = Old::default();
        for index in range.clone() {
            let block = &blocks[index];
            // Those before the region's first block stay where they are.
            if index > range.start {
                for mark in &block.before {
                    old.marks.push((old.keys.len(), mark.clone()));
                }
            }
            let Some(paragraph) = &block.paragraph else {
                if let Block::Kept(kept) = &block.block {
                    old.push(Key::Kept(kept.kept), None, index);
                }
                continue;
            };
            for piece in &paragraph.pieces {
                match piece {
                    Piece::Text { text, look } => {
                        for letter in text.chars() {
                            old.push(Key::Letter(letter), *look, index);
                        }
                    }
                    Piece::Kept(number) => old.push(Key::Kept(*number), None, index),
                    Piece::Mark(mark) => old.marks.push((old.keys.len(), mark.clone())),
                }
            }
            old.push(Key::End, None, index);
        }
        old
    }
}

struct Letter {
    key: Key,
    bold: bool,
    italic: bool,
    /// Its place among the old ones, if it was there.
    was: Option<usize>,
}

fn letters_of(paragraph: &Paragraph) -> Vec<Letter> {
    let letter = |key, bold, italic| Letter {
        key,
        bold,
        italic,
        was: None,
    };
    let mut letters = Vec::new();
    for span in &paragraph.spans {
        match span {
            Span::Kept(kept) => letters.push(letter(Key::Kept(kept.kept), false, false)),
            Span::Text(text) => letters.extend(
                text.text
                    .chars()
                    .map(|c| letter(Key::Letter(c), text.bold, text.italic)),
            ),
        }
    }
    letters.push(letter(Key::End, false, false));
    letters
}

/// A block to write.
struct Draft {
    index: usize,
    letters: Vec<Letter>,
    /// The old paragraph whose properties it takes.
    like: Option<usize>,
    /// Whether it is that paragraph, not one split off it.
    same: bool,
}

struct Patching<'p, 'a> {
    tree: &'p Tree<'a>,
    source: &'p Source<'a>,
    blocks: &'p [Block],
    /// The list each new block is in, as far as it is known.
    numbers: Vec<Option<String>>,
    looks: &'p mut Looks,
}

impl<'a> Patching<'_, 'a> {
    /// The document's XML with every region written anew.
    fn run(mut self, regions: &[Region]) -> Result<String, OfficeError> {
        self.number_unchanged(regions);
        let mut drafts = Vec::new();
        for region in regions {
            let old = Old::of(&self.source.blocks, region.old.clone());
            let made = self.drafts(region, &old);
            for draft in &made {
                // One that stays in its list tells its new neighbours which that is.
                if let Some((number, list)) = self.old_list(draft.like) {
                    if self.list(draft.index) == Some(list) {
                        self.numbers[draft.index] = Some(number);
                    }
                }
            }
            drafts.push((region, old, made));
        }
        let mut xml = String::new();
        let mut done = 0;
        for (region, old, made) in drafts {
            let (from, to) = self.place(region);
            xml.push_str(&self.tree.source[done..from]);
            self.write_region(&old, &made, &mut xml)?;
            done = to;
        }
        xml.push_str(&self.tree.source[done..]);
        Ok(xml)
    }

    /// The bytes of the document `region` takes the place of.
    fn place(&self, region: &Region) -> (usize, usize) {
        let blocks = &self.source.blocks;
        if !region.old.is_empty() {
            let last = &blocks[region.old.end - 1];
            return (blocks[region.old.start].range.start, last.range.end);
        }
        let at = match region.old.start.checked_sub(1) {
            Some(above) => blocks[above].range.end,
            None => blocks
                .first()
                .map_or(self.source.start, |first| first.range.start),
        };
        (at, at)
    }

    fn number_unchanged(&mut self, regions: &[Region]) {
        let ends = std::iter::once((0, 0)).chain(regions.iter().map(|r| (r.old.end, r.new.end)));
        let starts = regions
            .iter()
            .map(|r| r.new.start)
            .chain(std::iter::once(self.blocks.len()));
        for ((old, new), until) in ends.zip(starts) {
            for index in new..until {
                self.numbers[index] = self.old_list(Some(old + index - new)).map(|(n, _)| n);
            }
        }
    }

    fn old_paragraph(&self, index: Option<usize>) -> Option<&SourceParagraph<'a>> {
        self.source.blocks.get(index?)?.paragraph.as_ref()
    }

    fn old_list(&self, index: Option<usize>) -> Option<(String, List)> {
        let list = self.old_paragraph(index)?.list.clone()?;
        // A numbered heading is shown as a heading alone.
        self.old_heading(index).is_none().then_some(list)
    }

    fn old_heading(&self, index: Option<usize>) -> Option<u8> {
        self.looks
            .heading(self.old_paragraph(index)?.style.as_ref()?)
    }

    fn list(&self, index: usize) -> Option<List> {
        match self.blocks.get(index)? {
            Block::Paragraph(paragraph) => paragraph.list,
            Block::Kept(_) => None,
        }
    }

    fn drafts(&self, region: &Region, old: &Old) -> Vec<Draft> {
        let mut drafts: Vec<Draft> = region
            .new
            .clone()
            .map(|index| Draft {
                index,
                letters: match &self.blocks[index] {
                    Block::Paragraph(paragraph) => letters_of(paragraph),
                    Block::Kept(kept) => vec![Letter {
                        key: Key::Kept(kept.kept),
                        bold: false,
                        italic: false,
                        was: None,
                    }],
                },
                like: None,
                same: false,
            })
            .collect();
        let keys: Vec<Key> = drafts
            .iter()
            .flat_map(|draft| draft.letters.iter().map(|letter| letter.key))
            .collect();
        let mut was = vec![None; keys.len()];
        for step in compare(&old.keys, &keys) {
            if let DiffOp::Equal {
                old_index,
                new_index,
                len,
            } = step
            {
                for offset in 0..len {
                    was[new_index + offset] = Some(old_index + offset);
                }
            }
        }
        let mut was = was.into_iter();
        let mut above = region.old.start.checked_sub(1);
        for draft in &mut drafts {
            for letter in &mut draft.letters {
                letter.was = was.next().flatten();
            }
            let block_of = |letter: &Letter| letter.was.map(|was| old.from[was].1);
            let end = draft.letters.last().and_then(block_of);
            let first = draft.letters.iter().find_map(block_of);
            draft.same = end.is_some();
            draft.like = end
                .or(first)
                .or_else(|| above.filter(|_| self.goes_on(above, draft.index)));
            above = draft.like.or(above);
        }
        drafts
    }

    /// Whether the new block `index` looks like the old one `above` it: as in Word, Enter goes on
    /// in the same look unless the style names another to follow it.
    fn goes_on(&self, above: Option<usize>, index: usize) -> bool {
        let (Some(old), Block::Paragraph(new)) = (self.old_paragraph(above), &self.blocks[index])
        else {
            return false;
        };
        let changes_style = old
            .style
            .as_ref()
            .is_some_and(|style| self.looks.ends_with_paragraph(style));
        !changes_style && self.old_heading(above) == new.heading
    }

    fn write_region(
        &mut self,
        old: &Old<'a>,
        drafts: &[Draft],
        xml: &mut String,
    ) -> Result<(), OfficeError> {
        let mut marks = old.marks.iter().peekable();
        for draft in drafts {
            let Block::Paragraph(paragraph) = &self.blocks[draft.index] else {
                for letter in &draft.letters {
                    while let Some((_, mark)) = marks.next_if(|(at, _)| Some(*at) <= letter.was) {
                        push_between(mark, xml);
                    }
                    if let Key::Kept(number) = letter.key {
                        xml.push_str(&self.source.kept[number].xml);
                    }
                }
                continue;
            };
            let start_tag = self
                .old_paragraph(draft.like.filter(|_| draft.same))
                .map_or("<w:p>", |old| old.start_tag);
            let open = start_tag.trim_end_matches('>').trim_end_matches('/');
            xml.push_str(open);
            xml.push('>');
            let properties = self.properties(draft, paragraph)?;
            xml.push_str(&properties);

            let looks = self.letter_looks(old, draft);
            let mut run = Run::default();
            for (letter, look) in draft.letters.iter().zip(looks) {
                while let Some((_, mark)) = marks.next_if(|(at, _)| Some(*at) <= letter.was) {
                    run.end(xml);
                    xml.push_str(&mark.xml);
                }
                match letter.key {
                    Key::Letter(c) => run.push(c, (look, letter.bold, letter.italic), xml)?,
                    Key::Kept(number) => {
                        run.end(xml);
                        xml.push_str(&self.source.kept[number].xml);
                    }
                    Key::End => run.end(xml),
                }
            }
            xml.push_str("</w:p>");
        }
        for (_, mark) in marks {
            push_between(mark, xml);
        }
        Ok(())
    }

    /// The old look of each letter; a new one takes that of the letter before it, else after it.
    fn letter_looks(&self, old: &Old<'a>, draft: &Draft) -> Vec<Option<&'a str>> {
        let known = |letter: &Letter| match letter.key {
            Key::Letter(_) => letter.was.map(|was| old.from[was].0),
            _ => None,
        };
        let of_paragraph = || {
            let pieces = &self.old_paragraph(draft.like)?.pieces;
            pieces.iter().rev().find_map(|piece| match piece {
                Piece::Text { look, .. } => Some(*look),
                _ => None,
            })
        };
        let mut look = draft
            .letters
            .iter()
            .find_map(known)
            .or_else(of_paragraph)
            .flatten();
        draft
            .letters
            .iter()
            .map(|letter| {
                if let Some(known) = known(letter) {
                    look = known;
                }
                look
            })
            .collect()
    }

    /// The `w:pPr` of `draft`: that of the paragraph it is like, with its own heading and list.
    fn properties(&mut self, draft: &Draft, paragraph: &Paragraph) -> Result<String, OfficeError> {
        let old = self.old_paragraph(draft.like);
        let mut parts: Vec<(String, String)> = Vec::new();
        if let Some(properties) = old.and_then(|old| old.properties.as_ref()) {
            for child in &properties.children {
                let name = self.tree.name(child);
                // Whose change it was no longer holds.
                if name != "w:pPrChange" {
                    parts.push((name.to_string(), self.tree.raw(child).to_string()));
                }
            }
        }
        let mut style = old.and_then(|old| old.style.clone());
        let old_heading = self.old_heading(draft.like);
        let old_list = self.old_list(draft.like);
        let mut remove = |names: &[&str]| parts.retain(|(name, _)| !names.contains(&&**name));

        if paragraph.heading != old_heading {
            remove(&["w:pStyle", "w:outlineLvl", "w:numPr"]);
            style = match paragraph.heading {
                Some(level) => Some(self.looks.heading_style(level)?),
                None => None,
            };
        }
        let list_changed = paragraph.list != old_list.as_ref().map(|(_, list)| *list);
        let mut number = None;
        if list_changed {
            remove(&["w:numPr", "w:ind"]);
            if let Some(list) = paragraph.list {
                let id = self.list_number(draft.index, list, old_list)?;
                number = Some((id.clone(), list.level));
                self.numbers[draft.index] = Some(id);
            } else if style
                .as_ref()
                .is_some_and(|style| self.looks.is_named(style, "list paragraph"))
            {
                style = None;
            } else if paragraph.heading.is_none()
                && style
                    .as_ref()
                    .is_some_and(|style| self.looks.style_lists(style))
            {
                // Number 0 takes a paragraph out of the list its style puts it in.
                number = Some(("0".to_string(), 0));
            }
        }
        parts.retain(|(name, _)| name != "w:pStyle");
        if let Some(style) = style {
            let xml = format!(
                "<w:pStyle w:val=\"{}\"/>",
                quick_xml::escape::escape(style.as_str())
            );
            parts.insert(0, ("w:pStyle".to_string(), xml));
        }
        if let Some((id, level)) = number {
            let xml = format!(
                "<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{}\"/></w:numPr>",
                quick_xml::escape::escape(id.as_str())
            );
            insert_after(
                &mut parts,
                &[
                    "w:pStyle",
                    "w:keepNext",
                    "w:keepLines",
                    "w:pageBreakBefore",
                    "w:framePr",
                    "w:widowControl",
                ],
                ("w:numPr".to_string(), xml),
            );
        }
        if parts.is_empty() {
            return Ok(String::new());
        }
        let inner: String = parts.into_iter().map(|(_, xml)| xml).collect();
        Ok(format!("<w:pPr>{inner}</w:pPr>"))
    }

    /// The number for the new block `index`, now in `list`: its own from before, that of the list
    /// it stands in, or a new one.
    fn list_number(
        &mut self,
        index: usize,
        list: List,
        old: Option<(String, List)>,
    ) -> Result<String, OfficeError> {
        let fits = |number: &String| self.looks.kind(number, list.level) == Some(list.kind);
        if let Some((number, _)) = old.filter(|(number, _)| fits(number)) {
            return Ok(number);
        }
        let above = (0..index).rev();
        let below = index + 1..self.blocks.len();
        let around = above
            .take_while(|&at| self.list(at).is_some())
            .chain(below.take_while(|&at| self.list(at).is_some()))
            .find_map(|at| self.numbers[at].clone().filter(fits));
        match around {
            Some(number) => Ok(number),
            None => self.looks.new_list(list.kind),
        }
    }
}

/// Writes `mark` between two paragraphs, where not every kind may stand: a comment whose whole
/// paragraph went is gone with it.
fn push_between(mark: &Mark, xml: &mut String) {
    if mark.anywhere {
        xml.push_str(&mark.xml);
    }
}

/// Puts `part` behind the last of `before` in `parts`: Word refuses a file with them out of order.
fn insert_after(parts: &mut Vec<(String, String)>, before: &[&str], part: (String, String)) {
    let at = parts
        .iter()
        .rposition(|(name, _)| before.contains(&name.as_str()))
        .map_or(0, |last| last + 1);
    parts.insert(at, part);
}

type LetterLook<'a> = (Option<&'a str>, bool, bool);

/// The run being written: letters of one look.
#[derive(Default)]
struct Run<'a> {
    look: Option<LetterLook<'a>>,
    /// The `w:rPr` written for it.
    properties: String,
    text: String,
}

impl<'a> Run<'a> {
    fn push(&mut self, c: char, look: LetterLook<'a>, xml: &mut String) -> Result<(), OfficeError> {
        if self.look != Some(look) {
            let (old, bold, italic) = look;
            let properties = with_emphasis(old, bold, italic)?;
            // Two old looks can come to the same, as a word no longer bold beside others.
            if self.look.is_none() || properties != self.properties {
                self.end(xml);
                xml.push_str("<w:r>");
                xml.push_str(&properties);
                self.properties = properties;
            }
            self.look = Some(look);
        }
        if c == '\t' {
            self.end_text(xml);
            xml.push_str("<w:tab/>");
        } else {
            self.text.push(c);
        }
        Ok(())
    }

    fn end_text(&mut self, xml: &mut String) {
        if !self.text.is_empty() {
            xml.push_str("<w:t xml:space=\"preserve\">");
            xml.push_str(&partial_escape(self.text.as_str()));
            xml.push_str("</w:t>");
            self.text.clear();
        }
    }

    fn end(&mut self, xml: &mut String) {
        self.end_text(xml);
        if self.look.take().is_some() {
            xml.push_str("</w:r>");
        }
    }
}

/// The run properties `look` made `bold` and `italic`, or not.
fn with_emphasis(look: Option<&str>, bold: bool, italic: bool) -> Result<String, OfficeError> {
    let look = look.unwrap_or("<w:rPr></w:rPr>");
    let tree = Tree::parse(look)?;
    let is = (tree.is_on(&tree.root, "w:b"), tree.is_on(&tree.root, "w:i"));
    let mut parts: Vec<(String, String)> = tree
        .root
        .children
        .iter()
        .map(|child| (tree.name(child).to_string(), tree.raw(child).to_string()))
        .collect();
    let mut set = |name: &str, complex: &str, on: bool, before: &[&str]| {
        parts.retain(|(part, _)| part != name && part != complex);
        if on {
            let at = |name: &str| (name.to_string(), format!("<{name}/>"));
            insert_after(&mut parts, before, at(complex));
            insert_after(&mut parts, before, at(name));
        }
    };
    if bold != is.0 {
        set("w:b", "w:bCs", bold, &["w:rStyle", "w:rFonts"]);
    }
    if italic != is.1 {
        let before = ["w:rStyle", "w:rFonts", "w:b", "w:bCs"];
        set("w:i", "w:iCs", italic, &before);
    }
    if parts.is_empty() {
        return Ok(String::new());
    }
    let inner: String = parts.into_iter().map(|(_, xml)| xml).collect();
    Ok(format!("<w:rPr>{inner}</w:rPr>"))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use zip::ZipArchive;

    use super::*;
    use crate::word::{
        blocks::{
            ListKind::{Bullet, Number},
            TextSpan,
        },
        template,
        test_files::{
            blocks, body, heading, item, kept, paragraph, part, plain, saved, styled, text, word,
            word_with,
        },
    };

    const RED: &str = "<w:rPr><w:rFonts w:ascii=\"Arial\"/><w:color w:val=\"FF0000\"/></w:rPr>";

    fn red(words: &str) -> String {
        format!("<w:r>{RED}<w:t xml:space=\"preserve\">{words}</w:t></w:r>")
    }

    fn black(words: &str) -> String {
        format!("<w:r><w:t xml:space=\"preserve\">{words}</w:t></w:r>")
    }

    #[test]
    fn blocks_as_they_were_change_nothing() {
        let file = word("<w:p w:rsidR=\"1\"><w:r><w:t>a</w:t></w:r></w:p><w:tbl/>");
        let mut package = Package::open(Cursor::new(file.clone())).unwrap();
        let document = Document::read(&mut package).unwrap();
        let changes = patch(&mut package, document, blocks(&file)).unwrap();
        assert!(changes.is_empty());
    }

    #[test]
    fn an_edit_changes_its_paragraph_and_no_other_byte() {
        let first = "<w:p w:rsidR=\"00A1\"  ><w:proofErr/><w:r><w:t>one</w:t></w:r></w:p>\r\n";
        let table = "<w:tbl><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>";
        let file = word(&format!("{first}<w:p>{}</w:p>{table}{first}", black("two")));
        let edited = vec![
            plain("one"),
            plain("two!"),
            Block::Kept(kept(0)),
            plain("one"),
        ];
        let new = saved(&file, edited).unwrap();
        assert_eq!(
            body(&new),
            format!("{first}<w:p>{}</w:p>{table}{first}", black("two!"))
        );

        let packed = |file: &[u8]| {
            let mut archive = ZipArchive::new(Cursor::new(file.to_vec())).unwrap();
            (0..archive.len())
                .map(|index| {
                    let mut entry = archive.by_index_raw(index).unwrap();
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes).unwrap();
                    (entry.name().unwrap().into_owned(), bytes)
                })
                .filter(|(name, _)| name != "word/document.xml")
                .collect::<Vec<_>>()
        };
        assert_eq!(packed(&new), packed(&file), "even packed the same");
    }

    #[test]
    fn letters_keep_their_look_and_new_ones_take_that_of_the_one_before() {
        let file = word(&format!("<w:p>{}{}</w:p>", red("red"), black("black")));
        let new = saved(&file, vec![plain("reddish, black & <blue>")]).unwrap();
        assert_eq!(
            body(&new),
            format!(
                "<w:p>{}{}</w:p>",
                red("reddish, "),
                black("black &amp; &lt;blue&gt;")
            )
        );
    }

    #[test]
    fn emphasis_is_set_and_taken_in_the_order_word_wants() {
        let file = word(&format!("<w:p>{}</w:p>", red("abc")));
        let spans = vec![text("a"), styled("b", true, true), text("c")];
        let new = saved(&file, vec![paragraph(spans)]).unwrap();
        assert!(body(&new).contains(
            "<w:rPr><w:rFonts w:ascii=\"Arial\"/><w:b/><w:bCs/><w:i/><w:iCs/>\
             <w:color w:val=\"FF0000\"/></w:rPr><w:t xml:space=\"preserve\">b</w:t>"
        ));
        let again = saved(&new, vec![plain("abc")]).unwrap();
        assert_eq!(body(&again), format!("<w:p>{}</w:p>", red("abc")));
    }

    #[test]
    fn a_paragraph_split_or_joined_keeps_its_looks() {
        let centred = "<w:pPr><w:jc w:val=\"center\"/></w:pPr>";
        let file = word(&format!("<w:p>{centred}{}</w:p>", red("onetwo")));
        let split = saved(&file, vec![plain("one"), plain("two")]).unwrap();
        assert_eq!(
            body(&split),
            format!(
                "<w:p>{centred}{}</w:p><w:p>{centred}{}</w:p>",
                red("one"),
                red("two")
            )
        );
        let joined = saved(&split, vec![plain("onetwo")]).unwrap();
        assert_eq!(body(&joined), body(&file));
    }

    #[test]
    fn a_new_paragraph_goes_on_like_the_one_above_but_not_like_a_title() {
        let with = |style: &str| {
            word(&format!(
                "<w:p><w:pPr><w:pStyle w:val=\"{style}\"/></w:pPr>{}</w:p>",
                red("a")
            ))
        };
        let new = saved(&with("Standard"), vec![plain("a"), plain("b")]).unwrap();
        assert!(body(&new).ends_with(&format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Standard\"/></w:pPr>{}</w:p>",
            red("b")
        )));
        let new = saved(&with("Titel"), vec![plain("a"), plain("b")]).unwrap();
        assert!(body(&new).ends_with(&format!("<w:p>{}</w:p>", black("b"))));
    }

    #[test]
    fn bookmarks_and_comments_stay_around_an_edit() {
        let start = "<w:bookmarkStart w:id=\"0\" w:name=\"here\"/>";
        let end = "<w:bookmarkEnd w:id=\"0\"/>";
        let comment = "<w:commentRangeStart w:id=\"4\"/>";
        let file = word(&format!(
            "<w:p>{}{start}{comment}{}{end}</w:p>",
            black("one "),
            black("two")
        ));
        let new = saved(&file, vec![plain("one, two!")]).unwrap();
        assert_eq!(
            body(&new),
            format!(
                "<w:p>{}{start}{comment}{}{end}</w:p>",
                black("one, "),
                black("two!")
            )
        );
        // Links lead to a bookmark even once its text is gone.
        let emptied = saved(&file, vec![]).unwrap();
        assert_eq!(body(&emptied), format!("{start}{end}"));
    }

    #[test]
    fn kept_things_move_with_their_text_and_go_when_deleted() {
        let picture = "<w:r><w:drawing><x/></w:drawing></w:r>";
        let table = "<w:tbl><w:tr/></w:tbl>";
        let file = word(&format!(
            "<w:p>{}{picture}</w:p>{table}<w:p>{}</w:p>",
            black("a"),
            black("b")
        ));
        let edited = vec![
            plain("a"),
            paragraph(vec![text("new "), Span::Kept(kept(0))]),
            Block::Kept(kept(1)),
            plain("b"),
        ];
        let new = body(&saved(&file, edited).unwrap());
        assert!(new.contains(&format!("{}{picture}</w:p>{table}", black("new "))));

        let gone = body(&saved(&file, vec![plain("a"), plain("b")]).unwrap());
        assert_eq!(
            gone,
            format!("<w:p>{}</w:p><w:p>{}</w:p>", black("a"), black("b"))
        );
    }

    #[test]
    fn blocks_that_cant_come_from_the_document_are_refused() {
        let file = word("<w:p><w:r><w:drawing/></w:r><w:r><w:br/></w:r></w:p><w:tbl/>");
        let level = |level| item(Bullet, level, "x");
        for blocks in [
            vec![Block::Kept(kept(3))],
            vec![Block::Kept(kept(0))],
            vec![paragraph(vec![Span::Kept(kept(2))])],
            vec![Block::Kept(kept(2)), Block::Kept(kept(2))],
            vec![paragraph(vec![Span::Kept(kept(1)), Span::Kept(kept(0))])],
            vec![Block::Kept(kept(usize::MAX))],
            vec![heading(0, "x")],
            vec![heading(7, "x")],
            vec![level(9)],
            vec![plain("a\nb")],
            vec![plain("a\u{0}")],
        ] {
            let refused = saved(&file, blocks.clone()).err();
            assert_eq!(refused, Some(OfficeError::Misfit), "{blocks:?}");
        }
    }

    #[test]
    fn a_heading_takes_the_documents_own_style_or_a_new_one() {
        let file = word(&format!("<w:p>{}</w:p>", black("a")));
        let new = saved(&file, vec![heading(1, "a")]).unwrap();
        assert!(body(&new).contains("<w:pStyle w:val=\"berschrift1\"/>"));
        assert_eq!(
            part(&new, "word/styles.xml"),
            part(&file, "word/styles.xml")
        );
        let back = saved(&new, vec![plain("a")]).unwrap();
        assert_eq!(body(&back), body(&file));

        let new = saved(&file, vec![heading(2, "a"), heading(2, "b")]).unwrap();
        let styles = part(&new, "word/styles.xml");
        assert_eq!(styles.matches("w:val=\"heading 2\"").count(), 1);
    }

    #[test]
    fn an_item_added_to_a_list_belongs_to_it() {
        let listed = |number: u8, level: u8, words: &str| {
            format!(
                "<w:p><w:pPr><w:keepNext/><w:numPr><w:ilvl w:val=\"{level}\"/>\
                 <w:numId w:val=\"{number}\"/></w:numPr></w:pPr>{}</w:p>",
                black(words)
            )
        };
        let file = word(&(listed(2, 0, "one") + &listed(2, 0, "three")));
        let new = saved(
            &file,
            vec![
                item(Number, 0, "zero"),
                item(Number, 0, "one"),
                item(Number, 1, "two"),
                item(Number, 0, "three"),
            ],
        )
        .unwrap();
        assert_eq!(body(&new).matches("<w:numId w:val=\"2\"/>").count(), 4);
        assert_eq!(
            part(&new, "word/numbering.xml"),
            part(&file, "word/numbering.xml")
        );
        let out = saved(&file, vec![plain("one"), item(Number, 0, "three")]).unwrap();
        assert!(!body(&out).split("</w:p>").next().unwrap().contains("numPr"));
    }

    #[test]
    fn a_list_a_style_makes_is_left_by_number_zero() {
        let file = word(&format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Aufzhlung\"/></w:pPr>{}</w:p>",
            black("a")
        ));
        let new = saved(&file, vec![plain("a")]).unwrap();
        assert!(body(&new).contains("<w:numId w:val=\"0\"/>"));
    }

    #[test]
    fn a_new_list_gets_a_definition_where_word_looks_for_it() {
        let file = word(&format!("<w:p>{}</w:p>", black("a")));
        let two_lists = vec![
            item(Number, 0, "a"),
            item(Bullet, 1, "b"),
            item(Number, 0, "c"),
            plain("between"),
            item(Number, 0, "d"),
        ];
        let new = saved(&file, two_lists).unwrap();
        let numbering = part(&new, "word/numbering.xml");
        assert!(
            numbering.rfind("<w:abstractNum ").unwrap() < numbering.find("<w:num ").unwrap(),
            "{numbering}"
        );
        let body = body(&new);
        let numbers: Vec<&str> = body
            .split("<w:numId w:val=\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        assert_eq!(numbers, ["3", "4", "3", "5"], "the last counts from 1");
    }

    #[test]
    fn a_document_without_lists_or_styles_gets_the_parts() {
        let bare = [
            ("word/_rels/document.xml.rels", "<Relationships/>"),
            ("[Content_Types].xml", "<Types/>"),
        ];
        let file = word_with("<w:p/>", &bare);
        let new = saved(&file, vec![heading(3, "a"), item(Bullet, 0, "b")]).unwrap();
        // The names were taken by parts the document doesn't refer to.
        for name in ["word/styles2.xml", "word/numbering2.xml"] {
            assert!(part(&new, "[Content_Types].xml").contains(name));
            assert!(part(&new, "word/_rels/document.xml.rels").contains(name));
            part(&new, name);
        }
    }

    #[test]
    fn a_new_document_is_written_in() {
        let file = template::empty().unwrap();
        let blocks = vec![
            heading(1, "Trip"),
            paragraph(vec![text("to "), styled("Rome", true, false)]),
            item(Bullet, 0, "hat"),
            item(Bullet, 1, "straw\thut 🎩"),
        ];
        let new = saved(&file, blocks.clone()).unwrap();
        assert_eq!(super::super::test_files::blocks(&new), blocks);
        assert!(body(&saved(&new, vec![]).unwrap()).is_empty());
    }

    /// Edits made up at random, from a fixed start: each is saved, read back and saved again.
    #[test]
    fn any_edit_is_read_back_as_it_was_sent() {
        let mut state = 7_u64;
        let mut random = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let mut file = word(&format!(
            "<w:p>{}<w:r><w:br/></w:r>{}</w:p><w:tbl/><w:p><w:pPr><w:pStyle \
             w:val=\"Aufzhlung\"/></w:pPr>{}</w:p><w:bookmarkStart/><w:p>{}</w:p>",
            red("some words"),
            black("and more"),
            black("item"),
            red("end")
        ));
        for _ in 0..300 {
            let mut now = blocks(&file);
            for _ in 0..=random(3) {
                let at = random(now.len() + 1);
                match random(6) {
                    0 if at < now.len() => drop(now.remove(at)),
                    1 => now.insert(at, plain(["x", "", "some words"][random(3)])),
                    2 => now.insert(at, item([Bullet, Number][random(2)], random(9) as u8, "i")),
                    _ => {
                        let Some(Block::Paragraph(paragraph)) = now.get_mut(at) else {
                            continue;
                        };
                        match random(4) {
                            0 => paragraph.heading = [None, Some(1), Some(4)][random(3)],
                            1 => paragraph.list = None,
                            2 => paragraph.spans.insert(
                                random(paragraph.spans.len() + 1),
                                Span::Text(TextSpan {
                                    text: ["é", "a\tb", " ", "<&>"][random(4)].to_string(),
                                    bold: random(2) == 0,
                                    italic: random(2) == 0,
                                }),
                            ),
                            _ => paragraph.spans.truncate(random(4)),
                        }
                    }
                }
            }
            file = saved(&file, now).unwrap();
        }
    }
}

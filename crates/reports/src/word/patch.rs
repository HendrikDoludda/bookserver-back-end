//! Edited blocks put into the original document: only the paragraphs that changed are written
//! anew, and in those every letter that stayed keeps the look it had.

use std::{
    collections::{HashMap, HashSet},
    io::{Read, Seek},
};

use quick_xml::escape::partial_escape;
use similar::DiffOp;

use super::{
    blocks::{
        renumbered, Alignment, Block, List, Paragraph, Span, TableBlock, TextLook, MAX_LEVEL,
    },
    document::{Document, KeptSource, Mark, Piece, Source, SourceBlock, SourceParagraph},
    runs::{self, dressed},
    styles::{alignment, Looks},
    table::{self, Content, SourceTable},
    NUMBERING, STYLES,
};
use crate::office::{
    package::{Changes, Package},
    text::{compare, insert_after, is_allowed, stayed},
    xml::Tree,
    OfficeError,
};

/// The order in which Word reads a paragraph's properties.
const ORDER: [&str; 36] = [
    "w:pStyle",
    "w:keepNext",
    "w:keepLines",
    "w:pageBreakBefore",
    "w:framePr",
    "w:widowControl",
    "w:numPr",
    "w:suppressLineNumbers",
    "w:pBdr",
    "w:shd",
    "w:tabs",
    "w:suppressAutoHyphens",
    "w:kinsoku",
    "w:wordWrap",
    "w:overflowPunct",
    "w:topLinePunct",
    "w:autoSpaceDE",
    "w:autoSpaceDN",
    "w:bidi",
    "w:adjustRightInd",
    "w:snapToGrid",
    "w:spacing",
    "w:ind",
    "w:contextualSpacing",
    "w:mirrorIndents",
    "w:suppressOverlap",
    "w:jc",
    "w:textDirection",
    "w:textAlignment",
    "w:textboxTightWrap",
    "w:outlineLvl",
    "w:divId",
    "w:cnfStyle",
    "w:rPr",
    "w:sectPr",
    "w:pPrChange",
];

/// The parts that make `document` say `blocks`, none when it does already, and all that they say
/// then: a table sent by its number alone stays as it is. Unless `is_whole`, those come from an app
/// that knows bold, italic, headings and lists alone, and every other look stays.
pub fn patch<R: Read + Seek>(
    package: &mut Package<R>,
    document: Document,
    blocks: Vec<Block>,
    is_whole: bool,
) -> Result<(Changes, Vec<Block>), OfficeError> {
    let Document { xml, mut looks, .. } = document;
    let tree = Tree::parse(&xml)?;
    let source = Source::read(&tree, &looks)?;
    let blocks = comparable(completed(blocks, &source), &looks, is_whole);
    check(&blocks, &source, is_whole.then_some(&looks))?;

    let old = source.blocks.iter().map(|block| block.block.clone());
    let was = comparable(old.collect(), &looks, is_whole);
    let regions = regions(&was, &blocks);
    let mut changes = Changes::new();
    if regions.is_empty() {
        return Ok((changes, blocks));
    }
    let had = (looks.styles_xml.clone(), looks.numbering_xml.clone());
    let patched = Patching {
        tree: &tree,
        old: source.blocks.iter().collect(),
        was: &was,
        kept: &source.kept,
        blocks: &blocks,
        is_whole,
        numbers: vec![None; blocks.len()],
        looks: &mut looks,
    }
    .document(&regions, source.start)?;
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
            _ => {
                package.add_part(part, xml, &mut changes)?;
            }
        }
    }
    Ok((changes, blocks))
}

/// `blocks` with every table that is named by its number alone, as apps before API version 28 do,
/// as `source` has it.
fn completed(blocks: Vec<Block>, source: &Source) -> Vec<Block> {
    let tables: HashMap<usize, &Block> = source
        .blocks
        .iter()
        .filter_map(|over| match &over.block {
            Block::Table(table) => Some((table.kept?, &over.block)),
            _ => None,
        })
        .collect();
    let one = |block| match &block {
        Block::Kept(kept) => tables.get(&kept.kept).copied().cloned().unwrap_or(block),
        _ => block,
    };
    blocks.into_iter().map(one).collect()
}

/// Whether `package`, just written, says `blocks`.
pub fn says<R: Read + Seek>(
    package: &mut Package<R>,
    blocks: Vec<Block>,
    is_whole: bool,
) -> Result<bool, OfficeError> {
    let document = Document::read(package)?;
    let now = comparable(document.blocks()?, &document.looks, is_whole);
    Ok(now == renumbered(comparable(blocks, &document.looks, is_whole)))
}

/// `blocks` in the one form that tells whether two say the same, as far as the app that sent them
/// knows.
fn comparable(blocks: Vec<Block>, looks: &Looks, is_whole: bool) -> Vec<Block> {
    let one = |block: Block| {
        let block = match is_whole {
            true => block,
            false => block.plain(),
        };
        let unnamed = |mut paragraph: Paragraph| {
            paragraph.style.take_if(|style| looks.is_default(style));
            paragraph
        };
        block.map(&unnamed).tidied()
    };
    blocks.into_iter().map(one).collect()
}

fn is_writable(look: &TextLook) -> bool {
    look.font.as_deref().is_none_or(runs::is_font_name)
        && look
            .half_points
            .is_none_or(|size| runs::SIZES.contains(&size))
}

/// Refuses blocks no edit of the document leads to; their styles too, given its `looks`.
fn check(blocks: &[Block], source: &Source, looks: Option<&Looks>) -> Result<(), OfficeError> {
    let mut next = 0;
    let mut kept = |number: usize, inline: bool| {
        let fits = number >= next && is_kept(&source.kept, number, inline);
        next = number.saturating_add(1);
        fits
    };
    let fits = blocks.iter().all(|block| match block {
        Block::Kept(block) => kept(block.kept, false),
        Block::Paragraph(paragraph) => paragraph_fits(paragraph, looks, &mut |n| kept(n, true)),
        Block::Table(block) => {
            let old = block.kept.map(|number| table_of(&source.blocks, number));
            block.kept.is_none_or(|number| kept(number, false))
                && old.is_none_or(|old| old.is_some())
                && table_fits(block, old.flatten(), looks)
        }
    });
    match fits {
        true => Ok(()),
        false => Err(OfficeError::Misfit),
    }
}

fn is_kept(all: &[KeptSource], number: usize, inline: bool) -> bool {
    all.get(number).is_some_and(|kept| kept.inline == inline)
}

fn paragraph_fits(
    paragraph: &Paragraph,
    looks: Option<&Looks>,
    kept: &mut dyn FnMut(usize) -> bool,
) -> bool {
    paragraph
        .heading
        .is_none_or(|level| (1..=6).contains(&level))
        && paragraph.list.is_none_or(|list| list.level <= MAX_LEVEL)
        && looks.is_none_or(|looks| looks.takes(paragraph.style.as_deref(), paragraph.heading))
        && paragraph.spans.iter().all(|span| match span {
            Span::Kept(span) => kept(span.kept),
            Span::Text(span) => span.text.chars().all(is_allowed) && is_writable(&span.look),
        })
}

fn table_fits(block: &TableBlock, old: Option<&SourceTable>, looks: Option<&Looks>) -> bool {
    let all = old.map_or(&[][..], |old| &old.kept);
    // In any order: merging puts the texts of a column's cells behind one another.
    let mut seen = HashSet::new();
    let mut kept = |number, inline| is_kept(all, number, inline) && seen.insert(number);
    table::fits(&block.table, old)
        && block.table.cells().all(|cell| {
            let ends_well = match cell.blocks.last() {
                Some(Block::Paragraph(_)) => true,
                Some(Block::Kept(last)) => all.get(last.kept).is_some_and(|last| {
                    last.xml.starts_with("<w:p>") || last.xml.starts_with("<w:p ")
                }),
                _ => false,
            };
            ends_well
                && cell.blocks.iter().all(|block| match block {
                    Block::Kept(block) => kept(block.kept, false),
                    Block::Paragraph(paragraph) => {
                        paragraph_fits(paragraph, looks, &mut |number| kept(number, true))
                    }
                    Block::Table(_) => false,
                })
        })
}

/// The table that is the document's kept thing `number`.
fn table_of<'s, 'a>(blocks: &'s [SourceBlock<'a>], number: usize) -> Option<&'s SourceTable<'a>> {
    blocks.iter().find_map(|over| match &over.block {
        Block::Table(table) if table.kept == Some(number) => over.table.as_ref(),
        _ => None,
    })
}

/// Blocks of the document, by their places in it, that others take the place of.
struct Region {
    old: std::ops::Range<usize>,
    new: std::ops::Range<usize>,
}

fn regions(old: &[Block], new: &[Block]) -> Vec<Region> {
    // Compared by number: a block is long, and compared often.
    let mut known: HashMap<String, usize> = HashMap::new();
    let mut number = |block: &Block| {
        let next = known.len();
        *known.entry(key_of(block)).or_insert(next)
    };
    let old: Vec<usize> = old.iter().map(&mut number).collect();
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
        Block::Table(block) => return format!("table {:?} {:?}", block.kept, block.table),
        Block::Paragraph(paragraph) => paragraph,
    };
    let mut key = format!(
        "{:?} {:?} {:?} {:?}",
        paragraph.heading, paragraph.list, paragraph.style, paragraph.alignment
    );
    for span in &paragraph.spans {
        key.push_str(&match span {
            Span::Kept(kept) => format!(" kept {}", kept.kept),
            Span::Text(text) => format!(" {:?} {:?}", text.text, text.look),
        });
    }
    key
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Letter(char),
    Kept(usize),
    /// A table the document doesn't have yet.
    Added,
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

    fn of(blocks: &[&SourceBlock<'a>], range: std::ops::Range<usize>) -> Old<'a> {
        let mut old = Old::default();
        for index in range.clone() {
            let block = blocks[index];
            // Those before the region's first block stay where they are.
            if index > range.start {
                for mark in &block.before {
                    old.marks.push((old.keys.len(), mark.clone()));
                }
            }
            let Some(paragraph) = &block.paragraph else {
                let number = match &block.block {
                    Block::Kept(kept) => Some(kept.kept),
                    Block::Table(table) => table.kept,
                    Block::Paragraph(_) => None,
                };
                if let Some(number) = number {
                    old.push(Key::Kept(number), None, index);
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

struct Letter<'p> {
    key: Key,
    /// How it is to look; `None` for what isn't text.
    look: Option<&'p TextLook>,
    /// Its place among the old ones, if it was there.
    was: Option<usize>,
}

impl Letter<'_> {
    fn of(key: Key) -> Self {
        Letter {
            key,
            look: None,
            was: None,
        }
    }
}

fn letters_of(paragraph: &Paragraph) -> Vec<Letter<'_>> {
    let letter = |key, look| Letter {
        key,
        look,
        was: None,
    };
    let mut letters = Vec::new();
    for span in &paragraph.spans {
        match span {
            Span::Kept(kept) => letters.push(letter(Key::Kept(kept.kept), None)),
            Span::Text(text) => letters.extend(
                text.text
                    .chars()
                    .map(|c| letter(Key::Letter(c), Some(&text.look))),
            ),
        }
    }
    letters.push(letter(Key::End, None));
    letters
}

/// A block to write.
struct Draft<'p> {
    index: usize,
    letters: Vec<Letter<'p>>,
    /// The old paragraph whose properties it takes.
    like: Option<usize>,
    /// Whether it is that paragraph, not one split off it.
    same: bool,
}

/// The blocks of the body or of a cell, being written.
struct Patching<'p, 'a> {
    tree: &'p Tree<'a>,
    old: Vec<&'p SourceBlock<'a>>,
    /// What `old` says, as `blocks` are compared with it.
    was: &'p [Block],
    /// What the numbers of kept things stand for.
    kept: &'p [KeptSource],
    blocks: &'p [Block],
    /// Whether they say all their looks: see [`patch`].
    is_whole: bool,
    /// The list each new block is in, as far as it is known.
    numbers: Vec<Option<String>>,
    looks: &'p mut Looks,
}

impl<'p, 'a> Patching<'p, 'a> {
    /// The document's XML with every region written anew. `start` is where a first block goes.
    fn document(mut self, regions: &[Region], start: usize) -> Result<String, OfficeError> {
        let mut xml = String::new();
        let mut done = 0;
        for (region, written) in regions.iter().zip(self.write(regions)?) {
            let (from, to) = self.place(region, start);
            xml.push_str(&self.tree.source[done..from]);
            xml.push_str(&written);
            done = to;
        }
        xml.push_str(&self.tree.source[done..]);
        Ok(xml)
    }

    /// The blocks one after another, wherever the old ones stand, and then the marks `after` them.
    fn cell(mut self, regions: &[Region], after: &[&Mark]) -> Result<String, OfficeError> {
        let mut xml = String::new();
        let mut done = 0;
        let written = self.write(regions)?;
        let ends = regions.iter().map(|region| region.old.clone());
        let last = self.old.len()..self.old.len();
        let written = written.into_iter().chain(std::iter::once(String::new()));
        for (old, written) in ends.chain(std::iter::once(last)).zip(written) {
            for block in &self.old[done..old.start] {
                block.before.iter().for_each(|mark| xml.push_str(&mark.xml));
                xml.push_str(&self.tree.source[block.range.clone()]);
            }
            if let Some(first) = self.old[old.clone()].first() {
                first.before.iter().for_each(|mark| xml.push_str(&mark.xml));
            }
            xml.push_str(&written);
            done = old.end;
        }
        after.iter().for_each(|mark| xml.push_str(&mark.xml));
        Ok(xml)
    }

    /// The XML of every region's new blocks.
    fn write(&mut self, regions: &[Region]) -> Result<Vec<String>, OfficeError> {
        self.number_unchanged(regions);
        let mut drafts = Vec::new();
        for region in regions {
            let old = Old::of(&self.old, region.old.clone());
            let made = self.drafts(region, &old);
            for draft in &made {
                // One that stays in its list tells its new neighbours which that is.
                if let Some((number, list)) = self.old_list(draft.like) {
                    if self.list(draft.index) == Some(list) {
                        self.numbers[draft.index] = Some(number);
                    }
                }
            }
            drafts.push((old, made));
        }
        let mut written = Vec::new();
        for (old, made) in drafts {
            let mut xml = String::new();
            self.write_region(&old, &made, &mut xml)?;
            written.push(xml);
        }
        Ok(written)
    }

    /// The bytes of the document `region` takes the place of.
    fn place(&self, region: &Region, start: usize) -> (usize, usize) {
        let blocks = &self.old;
        if !region.old.is_empty() {
            let last = &blocks[region.old.end - 1];
            return (blocks[region.old.start].range.start, last.range.end);
        }
        let at = match region.old.start.checked_sub(1) {
            Some(above) => blocks[above].range.end,
            None => blocks.first().map_or(start, |first| first.range.start),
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
        self.old.get(index?)?.paragraph.as_ref()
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
            Block::Kept(_) | Block::Table(_) => None,
        }
    }

    fn drafts(&self, region: &Region, old: &Old) -> Vec<Draft<'p>> {
        let mut drafts: Vec<Draft> = region
            .new
            .clone()
            .map(|index| Draft {
                index,
                letters: match &self.blocks[index] {
                    Block::Paragraph(paragraph) => letters_of(paragraph),
                    Block::Kept(kept) => vec![Letter::of(Key::Kept(kept.kept))],
                    Block::Table(table) => {
                        vec![Letter::of(table.kept.map_or(Key::Added, Key::Kept))]
                    }
                },
                like: None,
                same: false,
            })
            .collect();
        let keys: Vec<Key> = drafts
            .iter()
            .flat_map(|draft| draft.letters.iter().map(|letter| letter.key))
            .collect();
        let mut was = stayed(&old.keys, &keys).into_iter();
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
        if self.is_whole {
            return self.looks.of_paragraph(old.style.as_deref()) == new.style;
        }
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
                    match (&self.blocks[draft.index], letter.key) {
                        (Block::Table(table), _) => xml.push_str(&self.table(table)?),
                        (_, Key::Kept(number)) => xml.push_str(&self.kept[number].xml),
                        _ => {}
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
            let plain = TextLook::default();
            let mut run = Run::default();
            for (letter, look) in draft.letters.iter().zip(looks) {
                while let Some((_, mark)) = marks.next_if(|(at, _)| Some(*at) <= letter.was) {
                    run.end(xml);
                    xml.push_str(&mark.xml);
                }
                match letter.key {
                    Key::Letter(c) => {
                        let wanted = letter.look.unwrap_or(&plain);
                        let dress = || dressed(look, wanted, self.is_whole, self.looks);
                        run.push(c, (look, wanted), dress, xml)?;
                    }
                    Key::Kept(number) => {
                        run.end(xml);
                        xml.push_str(&self.kept[number].xml);
                    }
                    Key::Added | Key::End => run.end(xml),
                }
            }
            xml.push_str("</w:p>");
        }
        for (_, mark) in marks {
            push_between(mark, xml);
        }
        Ok(())
    }

    fn table(&mut self, new: &TableBlock) -> Result<String, OfficeError> {
        let old = self
            .old
            .iter()
            .zip(self.was)
            .find_map(|(over, was)| match was {
                Block::Table(was) if was.kept.is_some() && was.kept == new.kept => {
                    Some((&was.table, over.table.as_ref()?))
                }
                _ => None,
            });
        let kept = old.map_or(&[][..], |(_, over)| &over.kept);
        let (tree, is_whole) = (self.tree, self.is_whole);
        table::written(tree, &new.table, old, &mut |content| {
            let Content {
                blocks,
                old,
                after,
                is_new,
            } = content;
            let was = old.iter().map(|block| block.block.clone()).collect();
            let was = comparable(was, self.looks, is_whole);
            // A new cell takes the look of the last paragraph of another, and none of its text.
            let regions = match is_new {
                true => vec![Region {
                    old: old.len()..old.len(),
                    new: 0..blocks.len(),
                }],
                false => regions(&was, blocks),
            };
            let mut patching = Patching {
                tree,
                old,
                was: &was,
                kept,
                blocks,
                is_whole,
                numbers: vec![None; blocks.len()],
                looks: &mut *self.looks,
            };
            match is_new {
                true => Ok(patching.write(&regions)?.concat()),
                false => patching.cell(&regions, &after),
            }
        })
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
        let old_alignment = old
            .and_then(|old| old.properties.as_ref())
            .and_then(|properties| alignment(self.tree, properties));
        let old_heading = self.old_heading(draft.like);
        let old_list = self.old_list(draft.like);
        let mut remove = |names: &[&str]| parts.retain(|(name, _)| !names.contains(&&**name));

        let old_style = self.looks.of_paragraph(style.as_deref());
        let changes_style = match self.is_whole {
            true => paragraph.style != old_style,
            false => paragraph.heading != old_heading,
        };
        if changes_style {
            remove(&["w:pStyle", "w:outlineLvl"]);
            if paragraph.heading.is_some() || old_heading.is_some() {
                remove(&["w:numPr"]);
            }
            style = match (self.is_whole, paragraph.heading) {
                (false, Some(level)) => Some(self.looks.heading_style(level)?),
                (false, None) => None,
                (true, _) => paragraph.style.clone(),
            };
            if let Some(style) = &style {
                self.looks.ensure(style)?;
            }
        }
        // The list it is in as it stands now.
        let has_number = parts.iter().any(|(name, _)| name == "w:numPr");
        let list = match (changes_style, paragraph.heading) {
            (true, Some(_)) => None,
            (true, None) if !has_number => {
                style.as_ref().and_then(|id| self.looks.list_of_style(id))
            }
            _ => old_list.as_ref().map(|(_, list)| *list),
        };
        let mut remove = |names: &[&str]| parts.retain(|(name, _)| !names.contains(&&**name));
        let mut number = None;
        if paragraph.list.is_none() && old_list.is_some() {
            remove(&["w:numPr", "w:ind"]);
        }
        if paragraph.list != list {
            remove(&["w:numPr", "w:ind"]);
            if let Some(list) = paragraph.list {
                let id = self.list_number(draft.index, list, old_list)?;
                number = Some((id.clone(), list.level));
                self.numbers[draft.index] = Some(id);
            } else if !self.is_whole
                && style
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
        let mut put = |name: &str, xml: String| {
            let place = ORDER.iter().position(|known| *known == name);
            let before = &ORDER[..place.unwrap_or(ORDER.len())];
            insert_after(&mut parts, before, (name.to_string(), xml));
        };
        if let Some(style) = style {
            let style = quick_xml::escape::escape(style.as_str());
            put("w:pStyle", format!("<w:pStyle w:val=\"{style}\"/>"));
        }
        if let Some((id, level)) = number {
            let id = quick_xml::escape::escape(id.as_str());
            put(
                "w:numPr",
                format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{id}\"/></w:numPr>"),
            );
        }
        if self.is_whole && paragraph.alignment != old_alignment {
            parts.retain(|(name, _)| name != "w:jc");
            if let Some(alignment) = paragraph.alignment {
                let value = match alignment {
                    Alignment::Left => "left",
                    Alignment::Center => "center",
                    Alignment::Right => "right",
                    Alignment::Justify => "both",
                };
                let before = &ORDER[..ORDER.iter().position(|name| *name == "w:jc").unwrap_or(0)];
                let xml = format!("<w:jc w:val=\"{value}\"/>");
                insert_after(&mut parts, before, ("w:jc".to_string(), xml));
            }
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

/// The one it had, and the one it is to have.
type LetterLook<'a> = (Option<&'a str>, &'a TextLook);

/// The run being written: letters of one look.
#[derive(Default)]
struct Run<'a> {
    look: Option<LetterLook<'a>>,
    /// The `w:rPr` written for it.
    properties: String,
    text: String,
}

impl<'a> Run<'a> {
    fn push(
        &mut self,
        c: char,
        look: LetterLook<'a>,
        dress: impl FnOnce() -> Result<String, OfficeError>,
        xml: &mut String,
    ) -> Result<(), OfficeError> {
        if self.look != Some(look) {
            let properties = dress()?;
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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use zip::ZipArchive;

    use super::*;
    use crate::office::text::Paint;
    use crate::word::{
        blocks::{
            ListKind::{Bullet, Number},
            TextSpan,
        },
        template,
        test_files::{
            blocks, body, dressed, heading, item, kept, opened, paragraph, part, plain, saved,
            styled, text, word, word_with,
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
        let (changes, _) = patch(&mut package, document, blocks(&file), false).unwrap();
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
        let read = super::super::test_files::blocks(&new);
        let known = |blocks: Vec<Block>| blocks.into_iter().map(Block::plain).collect::<Vec<_>>();
        assert_eq!(known(read), known(blocks));
        assert!(body(&saved(&new, vec![]).unwrap()).is_empty());
    }

    fn looking(words: &str, look: TextLook) -> Span {
        Span::Text(TextSpan {
            text: words.to_string(),
            look,
        })
    }

    fn run(properties: &str, words: &str) -> String {
        format!(
            "<w:p><w:r><w:rPr>{properties}</w:rPr>\
             <w:t xml:space=\"preserve\">{words}</w:t></w:r></w:p>"
        )
    }

    /// The look of the only text of `file`.
    fn look_in(file: &[u8]) -> TextLook {
        match blocks(file).remove(0) {
            Block::Paragraph(mut paragraph) => match paragraph.spans.remove(0) {
                Span::Text(text) => text.look,
                span => panic!("{span:?} is no text"),
            },
            block => panic!("{block:?} is no paragraph"),
        }
    }

    #[test]
    fn each_look_is_written_in_the_order_word_wants_and_taken_again() {
        let around = "<w:caps/><w:kern w:val=\"2\"/><w:lang w:val=\"de\"/>";
        let file = word(&run(around, "a"));
        let look = TextLook {
            bold: Some(true),
            italic: Some(false),
            underline: Some(true),
            strikethrough: Some(true),
            color: Some(Paint::Rgb(0xff0000)),
            highlight: Some(Paint::Rgb(0xffff00)),
            font: Some("A & B".to_string()),
            half_points: Some(23),
        };
        let new = dressed(&file, vec![paragraph(vec![looking("a", look)])]).unwrap();
        assert_eq!(
            body(&new),
            run(
                "<w:rFonts w:ascii=\"A &amp; B\" w:hAnsi=\"A &amp; B\" w:cs=\"A &amp; B\"/>\
                 <w:b/><w:bCs/><w:i w:val=\"0\"/><w:iCs w:val=\"0\"/><w:caps/><w:strike/>\
                 <w:color w:val=\"FF0000\"/><w:kern w:val=\"2\"/><w:sz w:val=\"23\"/>\
                 <w:szCs w:val=\"23\"/><w:highlight w:val=\"yellow\"/><w:u w:val=\"single\"/>\
                 <w:lang w:val=\"de\"/>",
                "a"
            )
        );
        let back = dressed(&new, vec![plain("a")]).unwrap();
        assert_eq!(body(&back), body(&file));
    }

    #[test]
    fn looks_of_the_theme_a_double_line_and_a_shading_are_read_and_give_way() {
        let theme = "<a:theme><a:themeElements><a:fontScheme><a:majorFont>\
             <a:latin typeface=\"Big\"/></a:majorFont><a:minorFont><a:latin typeface=\"Small\"/>\
             </a:minorFont></a:fontScheme></a:themeElements></a:theme>";
        let relations = "<Relationships><Relationship Id=\"rId1\" \
             Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme\" \
             Target=\"theme/theme1.xml\"/></Relationships>";
        let properties = "<w:rFonts w:asciiTheme=\"majorHAnsi\" w:eastAsia=\"E\"/>\
             <w:color w:val=\"4472c4\" w:themeColor=\"accent1\"/>\
             <w:u w:val=\"double\"/><w:shd w:val=\"clear\" w:fill=\"ABCDEF\"/>";
        let parts = [
            ("word/theme/theme1.xml", theme),
            ("word/_rels/document.xml.rels", relations),
        ];
        let file = word_with(&run(properties, "a"), &parts);
        let read = look_in(&file);
        let expected = TextLook {
            underline: Some(true),
            color: Some(Paint::Rgb(0x4472c4)),
            highlight: Some(Paint::Rgb(0xabcdef)),
            font: Some("Big".to_string()),
            ..TextLook::default()
        };
        assert_eq!(read, expected);

        let bold = TextLook {
            bold: Some(true),
            ..read.clone()
        };
        let new = dressed(&file, vec![paragraph(vec![looking("a", bold)])]).unwrap();
        let bold = properties.replace("<w:color", "<w:b/><w:bCs/><w:color");
        assert_eq!(body(&new), run(&bold, "a"), "the rest as it was");

        let other = TextLook {
            color: Some(Paint::Rgb(0)),
            highlight: Some(Paint::Rgb(0xff0000)),
            font: Some("Arial".to_string()),
            ..read
        };
        let new = dressed(&file, vec![paragraph(vec![looking("a", other)])]).unwrap();
        assert_eq!(
            body(&new),
            run(
                "<w:rFonts w:eastAsia=\"E\" w:ascii=\"Arial\" w:hAnsi=\"Arial\" w:cs=\"Arial\"/>\
                 <w:color w:val=\"000000\"/><w:highlight w:val=\"red\"/><w:u w:val=\"double\"/>",
                "a"
            )
        );
    }

    #[test]
    fn a_look_is_taken_out_of_a_character_style_whose_others_stay() {
        let strong = "<w:style w:type=\"character\" w:styleId=\"Fett\"><w:name w:val=\"Strong\"/>\
             <w:rPr><w:b/><w:color w:val=\"00FF00\"/></w:rPr></w:style></w:styles>";
        let styles = super::super::test_files::styles().replace("</w:styles>", strong);
        let file = word_with(
            &run("<w:rStyle w:val=\"Fett\"/>", "a"),
            &[("word/styles.xml", &styles)],
        );
        let look = look_in(&file);
        assert_eq!(look.bold, Some(true));
        assert_eq!(look.color, Some(Paint::Rgb(0x00ff00)));

        let green = TextLook { bold: None, ..look };
        let new = dressed(&file, vec![paragraph(vec![looking("a", green)])]).unwrap();
        assert_eq!(body(&new), run("<w:color w:val=\"00FF00\"/>", "a"));

        let older = saved(&file, vec![plain("a")]).unwrap();
        assert_eq!(
            body(&older),
            run(
                "<w:rStyle w:val=\"Fett\"/><w:b w:val=\"0\"/><w:bCs w:val=\"0\"/>",
                "a"
            )
        );
    }

    #[test]
    fn an_older_app_strips_no_look_it_doesnt_know() {
        let red = "<w:color w:val=\"FF0000\"/><w:u w:val=\"single\"/>";
        let centred = "<w:pPr><w:pStyle w:val=\"Titel\"/><w:jc w:val=\"center\"/></w:pPr>";
        let titled = |words| run(red, words).replace("<w:p>", &format!("<w:p>{centred}"));
        let file = word(&titled("a"));
        assert_eq!(body(&saved(&file, vec![plain("a")]).unwrap()), titled("a"));
        assert_eq!(
            body(&saved(&file, vec![plain("ab")]).unwrap()),
            titled("ab")
        );
        let blocks = blocks(&file);
        assert_eq!(body(&dressed(&file, blocks).unwrap()), titled("a"));
    }

    #[test]
    fn a_style_is_given_taken_and_added_when_the_document_lacks_it() {
        let file = word(&format!("<w:p>{}</w:p>", black("a")));
        let with = |style: &str| {
            Block::Paragraph(Paragraph {
                style: Some(style.to_string()),
                spans: vec![text("a")],
                ..Paragraph::default()
            })
        };
        let new = dressed(&file, vec![with("Titel")]).unwrap();
        assert!(body(&new).contains("<w:pStyle w:val=\"Titel\"/>"));
        assert_eq!(
            part(&new, "word/styles.xml"),
            part(&file, "word/styles.xml")
        );
        assert_eq!(body(&dressed(&new, vec![plain("a")]).unwrap()), body(&file));

        let new = dressed(&file, vec![with("Quote"), with("Quote")]).unwrap();
        let styles = part(&new, "word/styles.xml");
        assert_eq!(styles.matches("w:styleId=\"Quote\"").count(), 1);

        let Block::Paragraph(titled) = with("Heading2") else {
            unreachable!()
        };
        let headless = Block::Paragraph(titled);
        for refused in [with("Nothing"), headless, heading(1, "a")] {
            assert_eq!(
                dressed(&file, vec![refused]).err(),
                Some(OfficeError::Misfit)
            );
        }
    }

    #[test]
    fn a_style_that_lists_needs_no_number_and_one_that_doesnt_gets_it() {
        let file = word(&format!("<w:p>{}</w:p>", black("a")));
        let styled = |style: Option<&str>, listed: bool| {
            Block::Paragraph(Paragraph {
                style: style.map(str::to_string),
                list: listed.then_some(List {
                    kind: Bullet,
                    level: 0,
                }),
                spans: vec![text("a")],
                ..Paragraph::default()
            })
        };
        let item = dressed(&file, vec![styled(Some("Aufzhlung"), true)]).unwrap();
        assert!(!body(&item).contains("numPr"));
        let out = dressed(&item, vec![styled(Some("Aufzhlung"), false)]).unwrap();
        assert!(body(&out).contains("<w:numId w:val=\"0\"/>"));
        let own = dressed(&item, vec![styled(None, true)]).unwrap();
        assert!(body(&own).contains("<w:numPr>") && !body(&own).contains("pStyle"));
    }

    #[test]
    fn an_alignment_stands_where_word_looks_for_it() {
        let file = word(&format!(
            "<w:p><w:pPr><w:ind w:left=\"5\"/><w:outlineLvl w:val=\"3\"/></w:pPr>{}</w:p>",
            black("a")
        ));
        let with = |alignment| {
            Block::Paragraph(Paragraph {
                alignment,
                spans: vec![text("a")],
                ..Paragraph::default()
            })
        };
        for (alignment, value) in [
            (Alignment::Left, "left"),
            (Alignment::Center, "center"),
            (Alignment::Right, "right"),
            (Alignment::Justify, "both"),
        ] {
            let new = dressed(&file, vec![with(Some(alignment))]).unwrap();
            assert!(body(&new).contains(&format!(
                "<w:ind w:left=\"5\"/><w:jc w:val=\"{value}\"/><w:outlineLvl w:val=\"3\"/>"
            )));
            let back = dressed(&new, vec![with(None)]).unwrap();
            assert_eq!(body(&back), body(&file));
        }
    }

    #[test]
    fn a_size_or_font_word_wouldnt_take_is_refused() {
        let file = word(&format!("<w:p>{}</w:p>", black("a")));
        let sized = |half_points| TextLook {
            half_points: Some(half_points),
            ..TextLook::default()
        };
        let named = |font: String| TextLook {
            font: Some(font),
            ..TextLook::default()
        };
        for look in [
            sized(0),
            sized(1),
            sized(3277),
            named(String::new()),
            named("a\u{0}".to_string()),
            named("a".repeat(256)),
        ] {
            let blocks = vec![paragraph(vec![looking("a", look.clone())])];
            let refused = dressed(&file, blocks).err();
            assert_eq!(refused, Some(OfficeError::Misfit), "{look:?}");
        }
    }

    /// Edits made up at random, from a fixed start: each is saved, read back and saved again.
    #[test]
    fn any_edit_is_read_back_as_it_was_sent() {
        for is_whole in [false, true] {
            edit_at_random(is_whole);
        }
    }

    fn random_look(random: &mut impl FnMut(usize) -> usize) -> TextLook {
        let mut switch = || [None, Some(false), Some(true)][random(3)];
        let (bold, italic) = (switch(), switch());
        let (underline, strikethrough) = (switch(), switch());
        let mut paint = || {
            let paints = [Paint::None, Paint::Rgb(0xff0000), Paint::Rgb(0x123456)];
            paints.get(random(4)).copied()
        };
        TextLook {
            bold,
            italic,
            underline,
            strikethrough,
            color: paint(),
            highlight: paint(),
            font: [None, Some("Arial & <Co>".to_string())][random(2)].clone(),
            half_points: [None, Some(2), Some(23)][random(3)],
        }
    }

    fn edit_at_random(is_whole: bool) {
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
                            0 if is_whole => {
                                let styles = opened(&file).unwrap().styles(&[]);
                                let style = &styles[random(styles.len())];
                                paragraph.style = Some(style.id.clone());
                                paragraph.heading = style.heading;
                                paragraph.alignment =
                                    [None, Some(Alignment::Left), Some(Alignment::Justify)]
                                        [random(3)];
                            }
                            0 => paragraph.heading = [None, Some(1), Some(4)][random(3)],
                            1 => paragraph.list = None,
                            2 => paragraph.spans.insert(
                                random(paragraph.spans.len() + 1),
                                Span::Text(TextSpan {
                                    text: ["é", "a\tb", " ", "<&>"][random(4)].to_string(),
                                    look: random_look(&mut random),
                                }),
                            ),
                            _ => paragraph.spans.truncate(random(4)),
                        }
                    }
                }
            }
            let save = if is_whole { dressed } else { saved };
            file = save(&file, now).unwrap();
        }
    }
}

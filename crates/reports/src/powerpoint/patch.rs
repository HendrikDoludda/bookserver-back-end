//! Edited texts put into the original presentation: only the paragraphs that changed are written
//! anew, and in those every letter that stayed keeps the look it had.

use std::{
    collections::{BTreeMap, HashSet},
    io::{Read, Seek},
    ops::Range,
};

use quick_xml::escape::partial_escape;
use similar::DiffOp;

use super::{
    looks::switch,
    model::{renumbered, Paragraph, TextChange, MAX_LEVEL},
    presentation::Presentation,
    slide::TextPlace,
    text::{paragraphs, Emphasis, SourceParagraph},
};
use crate::office::{
    package::{Changes, Package},
    text::{compare, is_allowed, stayed, Span},
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

const LINKS: [&str; 2] = ["a:hlinkClick", "a:hlinkMouseOver"];

/// The paragraphs of each text of each slide.
type Texts = Vec<Vec<Vec<Paragraph>>>;

#[derive(Debug)]
pub struct Patch {
    pub changes: Changes,
    /// What the presentation then says.
    says: Texts,
}

/// The parts that make `presentation` say what `edits` do; none when it does already.
pub fn patch<R: Read + Seek>(
    package: &mut Package<R>,
    presentation: &Presentation,
    edits: Vec<TextChange>,
) -> Result<Patch, OfficeError> {
    let mut says = texts_of(presentation);
    let mut by_part: BTreeMap<&str, Vec<(&TextPlace, Vec<Paragraph>)>> = BTreeMap::new();
    let mut seen = HashSet::new();
    for edit in edits {
        let place = presentation
            .slides
            .get(edit.slide)
            .and_then(|slide| slide.texts.get(edit.text))
            .filter(|_| seen.insert((edit.slide, edit.text)))
            .ok_or(OfficeError::Misfit)?;
        let new: Vec<Paragraph> = edit.paragraphs.into_iter().map(Paragraph::tidied).collect();
        check(&new, &place.paragraphs)?;
        if new == place.paragraphs {
            continue;
        }
        says[edit.slide][edit.text] = renumbered(new.clone());
        by_part.entry(&place.part).or_default().push((place, new));
    }
    let mut changes = Changes::new();
    for (part, mut texts) in by_part {
        texts.sort_by_key(|(place, _)| place.at);
        let xml = package.part(part)?.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let mut patched = String::with_capacity(xml.len());
        let mut done = 0;
        for (place, new) in texts {
            let body = at(&tree.root, place.at).ok_or(OfficeError::Unreadable)?;
            let writing = Writing {
                tree: &tree,
                emphasis: &place.emphasis,
                old: paragraphs(&tree, body, &place.emphasis),
                new: &new,
            };
            for (range, text) in writing.run()? {
                patched.push_str(&xml[done..range.start]);
                patched.push_str(&text);
                done = range.end;
            }
        }
        patched.push_str(&xml[done..]);
        changes.insert(part.to_string(), patched);
    }
    Ok(Patch { changes, says })
}

/// Whether `package`, just written, says what `patch` was to make it say, and all else as before.
pub fn says<R: Read + Seek>(package: &mut Package<R>, patch: &Patch) -> Result<bool, OfficeError> {
    Ok(texts_of(&Presentation::read(package)?) == patch.says)
}

fn texts_of(presentation: &Presentation) -> Texts {
    let of_slide = |texts: &Vec<TextPlace>| texts.iter().map(|t| t.paragraphs.clone()).collect();
    presentation
        .slides
        .iter()
        .map(|slide| of_slide(&slide.texts))
        .collect()
}

/// The element that starts at `start`.
fn at(element: &Element, start: usize) -> Option<&Element> {
    if element.range.start == start {
        return Some(element);
    }
    let child = element
        .children
        .iter()
        .find(|child| child.range.contains(&start))?;
    at(child, start)
}

fn kept_in(paragraphs: &[Paragraph]) -> impl Iterator<Item = usize> + '_ {
    let spans = paragraphs.iter().flat_map(|paragraph| &paragraph.spans);
    spans.filter_map(|span| match span {
        Span::Kept(kept) => Some(kept.kept),
        Span::Text(_) => None,
    })
}

/// Refuses paragraphs no edit of `old` leads to.
fn check(new: &[Paragraph], old: &[Paragraph]) -> Result<(), OfficeError> {
    let there = kept_in(old).count();
    let mut next = 0;
    let keeps = kept_in(new).all(|kept| {
        let fits = kept >= next && kept < there;
        next = kept.saturating_add(1);
        fits
    });
    let fits = new.iter().all(|paragraph| {
        paragraph.level <= MAX_LEVEL
            && paragraph.spans.iter().all(|span| match span {
                Span::Text(text) => text.text.chars().all(is_allowed),
                Span::Kept(_) => true,
            })
    });
    match keeps && fits && !new.is_empty() {
        true => Ok(()),
        false => Err(OfficeError::Misfit),
    }
}

fn key_of(paragraph: &Paragraph) -> String {
    let mut key = paragraph.level.to_string();
    for span in &paragraph.spans {
        key.push_str(&match span {
            Span::Kept(kept) => format!(" kept {}", kept.kept),
            Span::Text(text) => format!(
                " {:?} {:?} {:?}",
                text.text, text.look.bold, text.look.italic
            ),
        });
    }
    key
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Letter(char),
    Kept(usize),
    /// Where a paragraph ends.
    End,
}

/// A letter as it was: the paragraph it is in, and its look.
type Was<'e> = (usize, Option<&'e Element>);

struct Letter {
    key: Key,
    bold: bool,
    italic: bool,
}

fn letters_of(paragraph: &Paragraph) -> Vec<Letter> {
    let mut letters = Vec::new();
    for span in &paragraph.spans {
        match span {
            Span::Kept(kept) => letters.push(Letter {
                key: Key::Kept(kept.kept),
                bold: false,
                italic: false,
            }),
            Span::Text(text) => letters.extend(text.text.chars().map(|letter| Letter {
                key: Key::Letter(letter),
                bold: text.look.is_bold(),
                italic: text.look.is_italic(),
            })),
        }
    }
    letters.push(Letter {
        key: Key::End,
        bold: false,
        italic: false,
    });
    letters
}

/// One text being written.
struct Writing<'w, 'e, 'a> {
    tree: &'w Tree<'a>,
    emphasis: &'w Emphasis,
    old: Vec<SourceParagraph<'e, 'a>>,
    new: &'w [Paragraph],
}

impl<'e> Writing<'_, 'e, '_> {
    /// The ranges to replace, in order, and what takes their place.
    fn run(&self) -> Result<Vec<(Range<usize>, String)>, OfficeError> {
        let keys = |paragraph: &Paragraph| key_of(paragraph);
        let old: Vec<String> = self.old.iter().map(|one| keys(&one.plain())).collect();
        let new: Vec<String> = self.new.iter().map(keys).collect();
        let mut regions: Vec<(Range<usize>, Range<usize>)> = Vec::new();
        for step in compare(&old, &new) {
            if matches!(step, DiffOp::Equal { .. }) {
                continue;
            }
            let (old, new) = (step.old_range(), step.new_range());
            match regions.last_mut() {
                Some(last) if last.0.end == old.start && last.1.end == new.start => {
                    last.0.end = old.end;
                    last.1.end = new.end;
                }
                _ => regions.push((old, new)),
            }
        }
        regions
            .into_iter()
            .map(|(old, new)| Ok((self.place(&old), self.region(old, new)?)))
            .collect()
    }

    /// The bytes the paragraphs `old` take up.
    fn place(&self, old: &Range<usize>) -> Range<usize> {
        if !old.is_empty() {
            return self.old[old.start].range.start..self.old[old.end - 1].range.end;
        }
        let at = match old.start.checked_sub(1) {
            Some(above) => self.old[above].range.end,
            None => self.old[0].range.start,
        };
        at..at
    }

    fn region(&self, old: Range<usize>, new: Range<usize>) -> Result<String, OfficeError> {
        let mut keys = Vec::new();
        let mut from: Vec<Was<'e>> = Vec::new();
        for index in old.clone() {
            for piece in &self.old[index].pieces {
                let mut push = |key| {
                    keys.push(key);
                    from.push((index, piece.look));
                };
                match &piece.span {
                    Span::Text(text) => text.text.chars().map(Key::Letter).for_each(push),
                    Span::Kept(kept) => push(Key::Kept(kept.kept)),
                }
            }
            keys.push(Key::End);
            from.push((index, None));
        }
        let drafts: Vec<Vec<Letter>> = self.new[new.clone()].iter().map(letters_of).collect();
        let new_keys: Vec<Key> = drafts.iter().flatten().map(|letter| letter.key).collect();
        let was = stayed(&keys, &new_keys);
        let was: Vec<Option<Was>> = was.into_iter().map(|at| at.map(|at| from[at])).collect();

        let mut xml = String::new();
        let mut above = old.start.saturating_sub(1);
        let mut start = 0;
        for (letters, paragraph) in drafts.iter().zip(&self.new[new]) {
            let was = &was[start..start + letters.len()];
            start += letters.len();
            let end = was.last().copied().flatten();
            let like = end.or_else(|| was.iter().find_map(|was| *was));
            above = like.map_or(above, |(index, _)| index);
            self.paragraph(
                letters,
                was,
                paragraph.level,
                (above, end.is_some()),
                &mut xml,
            )?;
        }
        Ok(xml)
    }

    /// Writes a paragraph like the old one `like`, or that one itself when it is the `same`.
    fn paragraph(
        &self,
        letters: &[Letter],
        was: &[Option<Was<'e>>],
        level: u8,
        (like, same): (usize, bool),
        xml: &mut String,
    ) -> Result<(), OfficeError> {
        let like = &self.old[like];
        let tag = if same { like.start_tag } else { "<a:p>" };
        xml.push_str(tag.trim_end_matches('>').trim_end_matches('/'));
        xml.push('>');
        xml.push_str(&self.properties(like, level)?);

        let inherited = self.emphasis[usize::from(level)];
        let last_of_like = like.pieces.iter().rev().find_map(|piece| match piece.span {
            Span::Text(_) => Some(piece.look),
            Span::Kept(_) => None,
        });
        // What is typed first looks like what follows it, else like what the paragraph held.
        let mut look = letters
            .iter()
            .zip(was)
            .find_map(|(letter, was)| match letter.key {
                Key::Letter(_) => was.map(|(_, look)| look),
                _ => None,
            })
            .or(last_of_like)
            .unwrap_or(like.end);
        let mut run: Option<(Run, String)> = None;
        let mut text = String::new();
        let mut before = None;
        for (index, letter) in letters.iter().enumerate() {
            let Key::Letter(character) = letter.key else {
                end_run(&mut run, &mut text, xml);
                if let Key::Kept(number) = letter.key {
                    xml.push_str(self.kept(number).ok_or(OfficeError::Misfit)?);
                }
                continue;
            };
            let is_new = was[index].is_none();
            if let Some((_, known)) = was[index] {
                look = known;
                before = known;
            }
            let next = || was[index..].iter().flatten().next().and_then(|was| was.1);
            let unlinks = is_new
                && self.link(look).is_some()
                && (self.link(before) != self.link(look) || self.link(next()) != self.link(look));
            let this = Run {
                look: look.map(|look| look.range.start),
                unlinks,
                bold: letter.bold,
                italic: letter.italic,
            };
            if run.as_ref().is_none_or(|(run, _)| *run != this) {
                let emphasis = Some(((letter.bold, letter.italic), inherited));
                let properties = self.look(look, "a:rPr", emphasis, unlinks)?;
                // Two looks can come to the same, as a word no longer bold beside others.
                if run.as_ref().is_none_or(|(_, last)| *last != properties) {
                    end_run(&mut run, &mut text, xml);
                    xml.push_str("<a:r>");
                    xml.push_str(&properties);
                }
                run = Some((this, properties));
            }
            text.push(character);
        }

        match like.end {
            Some(end) => xml.push_str(self.tree.raw(end)),
            // Without it, an emptied box would forget how its text looked.
            None if letters.len() == 1 => {
                xml.push_str(&self.look(look, "a:endParaRPr", None, true)?);
            }
            None => {}
        }
        xml.push_str("</a:p>");
        Ok(())
    }

    fn kept(&self, number: usize) -> Option<&str> {
        let mut pieces = self.old.iter().flat_map(|paragraph| &paragraph.pieces);
        pieces.find_map(|piece| match &piece.span {
            Span::Kept(kept) if kept.kept == number => Some(piece.xml),
            _ => None,
        })
    }

    /// The `a:pPr` of `like`, at `level`.
    fn properties(&self, like: &SourceParagraph, level: u8) -> Result<String, OfficeError> {
        let Some(properties) = like.properties else {
            return Ok(match level {
                0 => String::new(),
                level => format!("<a:pPr lvl=\"{level}\"/>"),
            });
        };
        if like.level == level {
            return Ok(self.tree.raw(properties).to_string());
        }
        let number = level.to_string();
        let number = (level > 0).then_some(number.as_str());
        let mut tag = with_attribute(self.tree.start_tag(properties), "lvl", number)?;
        // How far in it stood was its old level's.
        for own in ["marL", "indent"] {
            tag = with_attribute(&tag, own, None)?;
        }
        let rest = properties.inner.start..properties.range.end;
        Ok(tag + &self.tree.source[rest])
    }

    /// What the text `look` is the look of links to.
    fn link(&self, look: Option<&Element>) -> Option<&str> {
        Some(self.tree.raw(self.tree.child(look?, LINKS[0])?))
    }

    /// `look` as an element `name`: bold and italic as the first pair of `emphasis` says, where
    /// the second is what it is unless it says so itself, and without its links if it `unlinks`.
    fn look(
        &self,
        look: Option<&Element>,
        name: &str,
        emphasis: Option<((bool, bool), (bool, bool))>,
        unlinks: bool,
    ) -> Result<String, OfficeError> {
        let tree = self.tree;
        let mut tag = look
            .map_or("<a:rPr/>", |look| tree.start_tag(look))
            .to_string();
        if let Some((wanted, inherited)) = emphasis {
            for (attribute, wanted, inherited) in
                [("b", wanted.0, inherited.0), ("i", wanted.1, inherited.1)]
            {
                let is = look
                    .and_then(|look| switch(tree, look, attribute))
                    .unwrap_or(inherited);
                if is != wanted {
                    let value = if wanted { "1" } else { "0" };
                    tag = with_attribute(&tag, attribute, Some(value))?;
                }
            }
        }
        let inner: String = match look {
            Some(look) if unlinks => look
                .children
                .iter()
                .filter(|child| !LINKS.contains(&tree.name(child)))
                .map(|child| tree.raw(child))
                .collect(),
            Some(look) => tree.source[look.inner.clone()].to_string(),
            None => String::new(),
        };
        let old_name = look.map_or("a:rPr", |look| tree.name(look));
        let attributes = tag[1 + old_name.len()..]
            .trim_end_matches('>')
            .trim_end_matches('/')
            .trim_end();
        Ok(match (attributes.is_empty(), inner.is_empty()) {
            (true, true) => String::new(),
            (false, true) => format!("<{name}{attributes}/>"),
            _ => format!("<{name}{attributes}>{inner}</{name}>"),
        })
    }
}

/// What the letters of one run have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    /// Where their look starts.
    look: Option<usize>,
    unlinks: bool,
    bold: bool,
    italic: bool,
}

fn end_run(run: &mut Option<(Run, String)>, text: &mut String, xml: &mut String) {
    if run.take().is_some() {
        xml.push_str("<a:t>");
        xml.push_str(&partial_escape(text.as_str()));
        xml.push_str("</a:t></a:r>");
        text.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use zip::ZipArchive;

    use super::*;
    use crate::powerpoint::test_files::{
        at as level, change, content, deck, deck_with, kept, opened, part, plain, saved, shape,
        styled, title, NOTES, SLIDE,
    };

    const RED: &str = "<a:rPr lang=\"de-DE\" sz=\"1200\"><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:rPr>";
    const LINK: &str = "<a:rPr lang=\"de-DE\"><a:hlinkClick r:id=\"rId5\"/></a:rPr>";

    fn run(look: &str, text: &str) -> String {
        format!("<a:r>{look}<a:t>{text}</a:t></a:r>")
    }

    /// The paragraphs of the first text once `new` is saved into `paragraphs`.
    fn after(paragraphs: &str, new: Vec<Paragraph>) -> String {
        let file = saved(&deck(&content(paragraphs)), vec![change(0, new)]).unwrap();
        let xml = part(&file, SLIDE);
        let start = xml.find("<a:lstStyle/>").unwrap() + "<a:lstStyle/>".len();
        xml[start..xml.find("</p:txBody>").unwrap()].to_string()
    }

    #[test]
    fn an_edit_changes_its_paragraph_and_no_other_byte() {
        let odd = "<a:p  ><a:r><a:rPr  lang='de'/><a:t>one</a:t></a:r></a:p>\r\n";
        let xml = format!("{odd}<a:p>{}</a:p>{odd}", run(RED, "two"));
        let new = vec![plain("one"), plain("two!"), plain("one")];
        assert_eq!(after(&xml, new), xml.replace("two", "two!"));
    }

    #[test]
    fn every_other_part_stays_byte_for_byte() {
        let file = deck_with(&[&title("<a:p/>"), &title("<a:p/>")], &[]);
        let new = saved(&file, vec![change(0, vec![plain("New")])]).unwrap();
        let mut before = ZipArchive::new(Cursor::new(&file)).unwrap();
        let mut after = ZipArchive::new(Cursor::new(&new)).unwrap();
        assert_eq!(before.len(), after.len());
        for index in 0..before.len() {
            let read = |archive: &mut ZipArchive<Cursor<&Vec<u8>>>| {
                let mut entry = archive.by_index(index).unwrap();
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                (entry.name().unwrap().into_owned(), bytes)
            };
            let (old, new) = (read(&mut before), read(&mut after));
            assert_eq!(old == new, old.0 != SLIDE, "{}", old.0);
        }
    }

    #[test]
    fn texts_as_they_were_change_nothing() {
        let file = deck(&title(&format!("<a:p>{}</a:p>", run(RED, "a"))));
        let mut package = Package::open(Cursor::new(file.clone())).unwrap();
        let read = opened(&file).unwrap();
        let same = change(0, read.slides[0].texts[0].paragraphs.clone());
        assert!(patch(&mut package, &read, vec![same])
            .unwrap()
            .changes
            .is_empty());
    }

    #[test]
    fn letters_keep_their_look_and_new_ones_take_that_of_the_one_before() {
        let xml = format!("<a:p>{}{}</a:p>", run("", "plain "), run(RED, "red"));
        assert_eq!(
            after(&xml, vec![plain("plain & red!")]),
            format!("<a:p>{}{}</a:p>", run("", "plain &amp; "), run(RED, "red!"))
        );
    }

    #[test]
    fn a_new_paragraph_is_like_the_one_it_came_from() {
        let properties = "<a:pPr marL=\"5\" lvl=\"1\"><a:buNone/></a:pPr>";
        let end = "<a:endParaRPr lang=\"de-DE\" sz=\"1200\"/>";
        let xml = format!("<a:p>{properties}{}{end}</a:p>", run(RED, "one two"));
        let item = |text: &str| level(1, vec![styled(text, false, true)]);
        let xml = xml.replace("sz=\"1200\"><a:s", "sz=\"1200\" i=\"1\"><a:s");
        let red = RED.replace("sz=\"1200\"", "sz=\"1200\" i=\"1\"");
        let written = |text: &str| format!("<a:p>{properties}{}{end}</a:p>", run(&red, text));
        assert_eq!(
            after(&xml, vec![item("one"), item("two"), item("three")]),
            written("one") + &written("two") + &written("three")
        );
        // Above all others, it is like the first.
        assert_eq!(
            after(&xml, vec![item("new"), item("one two")]),
            written("new") + &written("one two")
        );
    }

    #[test]
    fn a_level_is_changed_and_the_old_ones_margin_goes() {
        let xml = format!(
            "<a:p><a:pPr marL=\"5\" indent=\"-5\" algn=\"ctr\"/>{}</a:p>",
            run("", "a")
        );
        let deeper = after(&xml, vec![level(1, vec![styled("a", false, false)])]);
        assert_eq!(
            deeper,
            format!(
                "<a:p><a:pPr algn=\"ctr\" lvl=\"1\"/>{}</a:p>",
                run("<a:rPr i=\"0\"/>", "a")
            ),
            "the second level is slanted by the master"
        );
        assert_eq!(
            after(&deeper, vec![plain("a")]),
            format!(
                "<a:p><a:pPr algn=\"ctr\"/>{}</a:p>",
                run("<a:rPr i=\"0\"/>", "a")
            )
        );
        let bare = format!("<a:p>{}</a:p>", run("", "a"));
        let deepest = after(&bare, vec![level(8, vec![styled("a", false, false)])]);
        assert!(deepest.starts_with("<a:p><a:pPr lvl=\"8\"/>"), "{deepest}");
    }

    #[test]
    fn what_the_master_makes_bold_can_be_made_thin() {
        let file = deck(&title(&format!("<a:p>{}</a:p>", run("", "ab"))));
        let halves = vec![level(
            0,
            vec![styled("a", true, false), styled("b", false, true)],
        )];
        let new = saved(&file, vec![change(0, halves)]).unwrap();
        let expected = run("", "a") + &run("<a:rPr b=\"0\" i=\"1\"/>", "b");
        assert!(part(&new, SLIDE).contains(&expected));
    }

    #[test]
    fn a_link_grows_from_inside_and_not_at_its_ends() {
        let xml = format!("<a:p>{}</a:p>", run(LINK, "site"));
        let unlinked = "<a:rPr lang=\"de-DE\"/>";
        assert_eq!(
            after(&xml, vec![plain("a siite now")]),
            format!(
                "<a:p>{}{}{}</a:p>",
                run(unlinked, "a "),
                run(LINK, "siite"),
                run(unlinked, " now")
            )
        );
        let below = after(&xml, vec![plain("site"), plain("x")]);
        assert_eq!(below, format!("{xml}<a:p>{}</a:p>", run(unlinked, "x")));
    }

    #[test]
    fn kept_pieces_stay_as_they_are_or_go() {
        let line_break = "<a:br><a:rPr lang=\"x\"/></a:br>";
        let field = "<a:fld id=\"{1}\" type=\"slidenum\"><a:t>7</a:t></a:fld>";
        let xml = format!("<a:p>{}{line_break}{field}</a:p>", run("", "a"));
        let text = |text| styled(text, false, false);
        assert_eq!(
            after(
                &xml,
                vec![level(0, vec![text("ab"), kept(0), text("c"), kept(1)])]
            ),
            format!(
                "<a:p>{}{line_break}{}{field}</a:p>",
                run("", "ab"),
                run("", "c")
            )
        );
        assert_eq!(
            after(&xml, vec![level(0, vec![text("a"), kept(1)])]),
            format!("<a:p>{}{field}</a:p>", run("", "a"))
        );
    }

    #[test]
    fn an_empty_box_is_filled_and_an_emptied_one_remembers_its_look() {
        let end = RED.replace("a:rPr", "a:endParaRPr");
        let empty = format!("<a:p>{end}</a:p>");
        assert_eq!(
            after(&empty, vec![plain("new")]),
            format!("<a:p>{}{end}</a:p>", run(RED, "new"))
        );
        let xml = format!("<a:p>{}</a:p>", run(RED, "old"));
        assert_eq!(after(&xml, vec![level(0, vec![])]), empty);
        assert_eq!(
            after("<a:p/>", vec![plain("x"), plain("y")]),
            format!("<a:p>{}</a:p><a:p>{}</a:p>", run("", "x"), run("", "y"))
        );
    }

    #[test]
    fn notes_and_several_texts_are_saved_at_once() {
        let line = |text: &str| format!("<a:p>{}</a:p>", run("", text));
        let slides =
            content(&line("one")) + &shape("", None, "", &format!("<a:bodyPr/>{}", line("two")));
        let new = saved(
            &deck(&slides),
            vec![
                change(2, vec![plain("Say goodbye")]),
                change(1, vec![plain("2")]),
                change(0, vec![plain("1")]),
            ],
        )
        .unwrap();
        assert!(part(&new, NOTES).contains("Say goodbye"));
        let slide = part(&new, SLIDE);
        assert!(
            slide.contains("<a:t>1</a:t>") && slide.contains("<a:t>2</a:t>"),
            "{slide}"
        );
    }

    #[test]
    fn changes_that_cant_come_from_the_presentation_are_refused() {
        let file = deck(&title("<a:p><a:br/><a:br/></a:p>"));
        let mut other_slide = change(0, vec![plain("a")]);
        other_slide.slide = 1;
        let twice = level(0, vec![kept(0), kept(0)]);
        let swapped = level(0, vec![kept(1), kept(0)]);
        for changes in [
            vec![change(2, vec![plain("a")])],
            vec![other_slide],
            vec![change(0, vec![])],
            vec![change(0, vec![plain("a")]), change(0, vec![plain("b")])],
            vec![change(0, vec![plain("a\u{b}")])],
            vec![change(0, vec![plain("a\nb")])],
            vec![change(0, vec![level(9, vec![])])],
            vec![change(0, vec![twice])],
            vec![change(0, vec![swapped])],
            vec![change(0, vec![level(0, vec![kept(2)])])],
        ] {
            assert_eq!(
                saved(&file, changes.clone()),
                Err(OfficeError::Misfit),
                "{changes:?}"
            );
        }
    }

    #[test]
    fn any_edit_is_read_back_as_it_was_sent() {
        let line = |level: u8, inner: &str| format!("<a:p><a:pPr lvl=\"{level}\"/>{inner}</a:p>");
        let file = deck(&content(
            &[
                line(
                    0,
                    &(run(RED, "red wine") + "<a:br/>" + &run(LINK, "a link")),
                ),
                line(1, &run("<a:rPr b=\"1\"/>", "bold")),
                line(1, ""),
                line(0, &(run("", "seven ") + "<a:fld><a:t>7</a:t></a:fld>")),
            ]
            .concat(),
        ));
        let start = opened(&file).unwrap().slides[0].texts[0].paragraphs.clone();
        // The same numbers each time, so that a failure can be looked into.
        let mut seed: u64 = 7;
        let mut below = move |limit: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % limit.max(1)
        };
        for _ in 0..400 {
            let mut edited = start.clone();
            for _ in 0..1 + below(4) {
                let index = below(edited.len());
                match below(5) {
                    0 => edited[index].level = below(9) as u8,
                    1 if edited.len() > 1 => {
                        edited.remove(index);
                    }
                    2 => {
                        let spans = &mut edited[index].spans;
                        let cut = below(spans.len() + 1);
                        let rest = spans.split_off(cut);
                        let level = edited[index].level;
                        edited.insert(index + 1, Paragraph { level, spans: rest });
                    }
                    3 => {
                        let at = below(edited[index].spans.len() + 1);
                        let text = ["x", "wine <&> ", "ä\t🦀", "link"][below(4)];
                        let span = styled(text, below(2) == 0, below(2) == 0);
                        edited[index].spans.insert(at, span);
                    }
                    _ => {
                        for span in &mut edited[index].spans {
                            if let Span::Text(text) = span {
                                text.look.bold = Some(!text.look.is_bold());
                                text.text = text.text.chars().skip(below(3)).collect();
                            }
                        }
                    }
                }
            }
            // `saved` checks what the new file says.
            saved(&file, vec![change(0, edited)]).unwrap();
        }
    }
}

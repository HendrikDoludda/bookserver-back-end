//! What a document's styles and list definitions make of a paragraph: its heading and its list.

use std::collections::{HashMap, HashSet};

use super::{
    blocks::{Alignment, Block, List, ListKind, ParagraphStyle, TextLook, MAX_LEVEL},
    runs,
};
use crate::office::{
    package::inserted_last,
    theme::ThemeFonts,
    xml::{Element, Tree},
    OfficeError,
};

/// Styles build on one another; a file can have them do so in a ring.
const MAX_CHAIN: usize = 20;

pub const NAMESPACE: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

#[derive(Debug, Default)]
struct Style {
    /// In small letters: how it is told.
    name: String,
    shown_name: String,
    /// Whether it is for characters, not for paragraphs.
    of_characters: bool,
    /// Whether it is for paragraphs, and Word offers it.
    is_offered: bool,
    look: TextLook,
    alignment: Option<Alignment>,
    based_on: Option<String>,
    next: Option<String>,
    number: Option<String>,
    level: Option<u8>,
    /// Its XML while the document lacks it: it is one of [`BUILT_IN`] then.
    missing: Option<String>,
}

/// The styles offered in every document.
const BUILT_IN: [&str; 9] = [
    "title",
    "subtitle",
    "heading 1",
    "heading 2",
    "heading 3",
    "heading 4",
    "heading 5",
    "heading 6",
    "quote",
];

/// Word's size where a file names none.
const USUAL_SIZE: u16 = 20;

#[derive(Debug, Default)]
struct Definition {
    levels: HashMap<u8, Option<ListKind>>,
    /// The list style that holds the levels in its place.
    style: Option<String>,
}

/// A paragraph's list, and the number (`w:numId`) by which it belongs to the others of it.
pub type Listed = (String, List);

#[derive(Debug, Default)]
pub struct Looks {
    styles: HashMap<String, Style>,
    numbers: HashMap<String, String>,
    definitions: HashMap<String, Definition>,
    /// The style of paragraphs that name none.
    default: Option<String>,
    /// What holds where no style says otherwise.
    usual: (TextLook, Option<Alignment>),
    pub fonts: ThemeFonts,
    /// The parts as they are now; `None` while the document has none.
    pub styles_xml: Option<String>,
    pub numbering_xml: Option<String>,
}

impl Looks {
    pub fn read(
        styles_xml: Option<String>,
        numbering_xml: Option<String>,
        fonts: ThemeFonts,
    ) -> Result<Looks, OfficeError> {
        let mut looks = Looks {
            fonts,
            ..Looks::default()
        };
        if let Some(xml) = &styles_xml {
            let tree = Tree::parse(xml)?;
            looks.read_usual(&tree);
            for style in tree.children(&tree.root, "w:style") {
                looks.read_style(&tree, style);
            }
        }
        if let Some(xml) = &numbering_xml {
            let tree = Tree::parse(xml)?;
            for definition in tree.children(&tree.root, "w:abstractNum") {
                looks.read_definition(&tree, definition);
            }
            for number in tree.children(&tree.root, "w:num") {
                if let (Some(id), Some(definition)) = (
                    tree.attribute(number, "w:numId"),
                    tree.value_of(number, "w:abstractNumId"),
                ) {
                    looks.numbers.insert(id, definition);
                }
            }
        }
        looks.styles_xml = styles_xml;
        looks.numbering_xml = numbering_xml;
        looks.add_missing()?;
        Ok(looks)
    }

    fn read_usual(&mut self, tree: &Tree) {
        let Some(defaults) = tree.child(&tree.root, "w:docDefaults") else {
            return;
        };
        let inner = |outer, name| tree.child(tree.child(defaults, outer)?, name);
        self.usual = (
            inner("w:rPrDefault", "w:rPr")
                .map(|properties| runs::read(tree, properties, &self.fonts))
                .unwrap_or_default(),
            inner("w:pPrDefault", "w:pPr").and_then(|properties| alignment(tree, properties)),
        );
    }

    /// Those of [`BUILT_IN`] the document has no style for, as they would be added to it.
    fn add_missing(&mut self) -> Result<(), OfficeError> {
        for name in BUILT_IN {
            if self.styles.values().any(|style| style.name == name) {
                continue;
            }
            let mut id = built_in_id(name);
            while self.styles.contains_key(&id) {
                id.push('x');
            }
            let xml = built_in_xml(&id, name, self.default.as_deref());
            let tree = Tree::parse(&xml)?;
            self.read_style(&tree, &tree.root);
            if let Some(style) = self.styles.get_mut(&id) {
                style.missing = Some(xml.clone());
            }
        }
        Ok(())
    }

    fn read_style(&mut self, tree: &Tree, style: &Element) {
        let Some(id) = tree.attribute(style, "w:styleId") else {
            return;
        };
        let kind = tree.attribute(style, "w:type");
        let of_paragraphs = kind.as_deref().is_none_or(|kind| kind == "paragraph");
        let says = |name: &str| {
            matches!(
                tree.attribute(style, name).as_deref(),
                Some("1" | "true" | "on")
            )
        };
        if of_paragraphs && says("w:default") {
            self.default = Some(id.clone());
        }
        let is_hidden = tree.is_on(style, "w:hidden") || tree.is_on(style, "w:semiHidden");
        let is_known = tree.is_on(style, "w:qFormat") || says("w:customStyle");
        let name = tree.value_of(style, "w:name").unwrap_or_default();
        let number = tree
            .child(style, "w:pPr")
            .and_then(|properties| tree.child(properties, "w:numPr"));
        self.styles.insert(
            id,
            Style {
                name: name.to_lowercase(),
                shown_name: name,
                of_characters: kind.as_deref() == Some("character"),
                is_offered: of_paragraphs && is_known && !is_hidden,
                look: tree
                    .child(style, "w:rPr")
                    .map(|properties| runs::read(tree, properties, &self.fonts))
                    .unwrap_or_default(),
                alignment: tree
                    .child(style, "w:pPr")
                    .and_then(|properties| alignment(tree, properties)),
                based_on: tree.value_of(style, "w:basedOn"),
                next: tree.value_of(style, "w:next"),
                number: number.and_then(|number| tree.value_of(number, "w:numId")),
                level: number.and_then(|number| level_in(tree, number)),
                missing: None,
            },
        );
    }

    fn read_definition(&mut self, tree: &Tree, definition: &Element) {
        let Some(id) = tree.attribute(definition, "w:abstractNumId") else {
            return;
        };
        let levels = tree.children(definition, "w:lvl").filter_map(|level| {
            let number = tree.attribute(level, "w:ilvl")?.parse().ok()?;
            let kind = match tree.value_of(level, "w:numFmt").as_deref() {
                Some("bullet") => Some(ListKind::Bullet),
                Some("none") => None,
                _ => Some(ListKind::Number),
            };
            Some((number, kind))
        });
        self.definitions.insert(
            id,
            Definition {
                levels: levels.collect(),
                style: tree.value_of(definition, "w:numStyleLink"),
            },
        );
    }

    /// The heading the style `id` is, 1 to 6. By its name: the id is in the language of the Word
    /// that wrote the file.
    pub fn heading(&self, id: &str) -> Option<u8> {
        heading_in(&self.known(id)?.name)
    }

    pub fn is_named(&self, id: &str, name: &str) -> bool {
        self.known(id).is_some_and(|style| style.name == name)
    }

    /// The style `id`, if the document has it.
    fn known(&self, id: &str) -> Option<&Style> {
        self.styles.get(id).filter(|style| style.missing.is_none())
    }

    /// The style a paragraph has that names `id`; `None` for the default one, which it has too if
    /// there is no such style.
    pub fn of_paragraph(&self, id: Option<&str>) -> Option<String> {
        let id = id.filter(|id| self.known(id).is_some_and(|style| !style.of_characters))?;
        (self.default.as_deref() != Some(id)).then(|| id.to_string())
    }

    /// Whether `id` is a style a paragraph can be given, for headings of `heading` or not for any.
    pub fn takes(&self, id: Option<&str>, heading: Option<u8>) -> bool {
        match id.or(self.default.as_deref()) {
            Some(id) => self
                .styles
                .get(id)
                .is_some_and(|style| !style.of_characters && heading_in(&style.name) == heading),
            None => heading.is_none(),
        }
    }

    pub fn is_default(&self, id: &str) -> bool {
        self.default.as_deref() == Some(id)
    }

    /// The styles to choose from in a document of `blocks`: those Word offers, those in use, and
    /// [`BUILT_IN`].
    pub fn offered(&self, blocks: &[Block]) -> Vec<ParagraphStyle> {
        let used: HashSet<&String> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(paragraph) => paragraph.style.as_ref(),
                Block::Kept(_) => None,
            })
            .collect();
        let mut offered: Vec<(usize, ParagraphStyle)> = self
            .styles
            .iter()
            .filter_map(|(id, style)| {
                let built_in = BUILT_IN.iter().position(|name| *name == style.name);
                let is_default = self.is_default(id);
                let is_shown =
                    is_default || style.is_offered || built_in.is_some() || used.contains(id);
                if style.of_characters || !is_shown {
                    return None;
                }
                let place = match built_in {
                    _ if is_default => 0,
                    Some(place) => place + 1,
                    None => BUILT_IN.len() + 1,
                };
                let (look, alignment) = self.of_style(id);
                let shown = ParagraphStyle {
                    id: id.clone(),
                    name: style.shown_name.clone(),
                    is_default,
                    heading: heading_in(&style.name),
                    list: self.list_of_style(id),
                    next: style.next.clone().filter(|next| next != id),
                    alignment,
                    look,
                };
                Some((place, shown))
            })
            .collect();
        offered.sort_by(|(place, one), (other, two)| {
            (place, &one.name, &one.id).cmp(&(other, &two.name, &two.id))
        });
        offered.into_iter().map(|(_, style)| style).collect()
    }

    /// What the style `id` makes of a paragraph.
    fn of_style(&self, id: &str) -> (TextLook, Option<Alignment>) {
        let mut look = TextLook::default();
        let mut alignment = None;
        for style in self.chain(id) {
            look = look.over(&style.look);
            alignment = alignment.or(style.alignment);
        }
        look = look.over(&self.usual.0);
        look.half_points = look.half_points.or(Some(USUAL_SIZE));
        (look, alignment.or(self.usual.1))
    }

    /// What the character style of the run `properties` makes of it.
    pub fn of_characters(&self, tree: &Tree, properties: &Element) -> TextLook {
        let mut look = TextLook::default();
        if let Some(id) = tree.value_of(properties, "w:rStyle") {
            for style in self.chain(&id).filter(|style| style.of_characters) {
                look = look.over(&style.look);
            }
        }
        look
    }

    /// The style `id`, the one it builds on, and so on.
    fn chain(&self, id: &str) -> impl Iterator<Item = &Style> + '_ {
        let next = |style: &&Style| self.styles.get(style.based_on.as_ref()?);
        std::iter::successors(self.styles.get(id), next).take(MAX_CHAIN)
    }

    /// Whether Word goes on in another style after a paragraph of the style `id`.
    pub fn ends_with_paragraph(&self, id: &str) -> bool {
        self.known(id)
            .and_then(|style| style.next.as_ref())
            .is_some_and(|next| next != id)
    }

    /// The number and level the style `id` puts its paragraphs in.
    fn number_of_style(&self, id: &str) -> Option<(String, u8)> {
        self.chain(id)
            .find_map(|style| Some((style.number.clone()?, style.level.unwrap_or(0))))
    }

    /// The list the style `id` alone puts its paragraphs in; none for a heading, numbered or not.
    pub fn list_of_style(&self, id: &str) -> Option<List> {
        if heading_in(&self.styles.get(id)?.name).is_some() {
            return None;
        }
        let (number, level) = self.number_of_style(id)?;
        let kind = self.kind(&number, level)?;
        Some(List { kind, level })
    }

    /// The kind of the list `number` at `level`; `None` when nothing stands before its items.
    pub fn kind(&self, number: &str, level: u8) -> Option<ListKind> {
        let mut number = number.to_string();
        for _ in 0..MAX_CHAIN {
            let definition = self.definitions.get(self.numbers.get(&number)?)?;
            match &definition.style {
                Some(style) if definition.levels.is_empty() => {
                    number = self.number_of_style(style)?.0;
                }
                _ => return *definition.levels.get(&level)?,
            }
        }
        None
    }

    /// The list of a paragraph with `properties` (`w:pPr`).
    pub fn list(&self, tree: &Tree, properties: &Element) -> Option<Listed> {
        let own = tree.child(properties, "w:numPr");
        let of_style = tree
            .value_of(properties, "w:pStyle")
            .and_then(|style| self.number_of_style(&style));
        let number = own
            .and_then(|own| tree.value_of(own, "w:numId"))
            .or_else(|| of_style.as_ref().map(|(number, _)| number.clone()))?;
        let level = own
            .and_then(|own| level_in(tree, own))
            .or(of_style.map(|(_, level)| level))
            .unwrap_or(0);
        let kind = self.kind(&number, level)?;
        Some((number, List { kind, level }))
    }

    /// Whether the style `id` alone makes a list of its paragraphs.
    pub fn style_lists(&self, id: &str) -> bool {
        self.number_of_style(id)
            .is_some_and(|(number, level)| self.kind(&number, level).is_some())
    }

    /// The id of the style for headings of `level`, made if the document has none.
    pub fn heading_style(&mut self, level: u8) -> Result<String, OfficeError> {
        // The smallest: a file may define it twice, and a map has no order.
        let id = self
            .styles
            .iter()
            .filter(|(_, style)| heading_in(&style.name) == Some(level))
            .map(|(id, _)| id)
            .min()
            .cloned()
            .ok_or(OfficeError::Misfit)?;
        self.ensure(&id)?;
        Ok(id)
    }

    /// Adds the style `id` to the document if that lacks it.
    pub fn ensure(&mut self, id: &str) -> Result<(), OfficeError> {
        let Some(added) = self
            .styles
            .get_mut(id)
            .and_then(|style| style.missing.take())
        else {
            return Ok(());
        };
        let xml = self
            .styles_xml
            .take()
            .unwrap_or_else(|| format!("<w:styles xmlns:w=\"{NAMESPACE}\"></w:styles>"));
        self.styles_xml = Some(inserted_last(&xml, &added)?);
        Ok(())
    }

    /// The number of a new list of `kind`, which starts at 1.
    pub fn new_list(&mut self, kind: ListKind) -> Result<String, OfficeError> {
        let xml = self
            .numbering_xml
            .take()
            .unwrap_or_else(|| format!("<w:numbering xmlns:w=\"{NAMESPACE}\"></w:numbering>"));
        let free = |ids: &mut dyn Iterator<Item = &String>| {
            ids.filter_map(|id| id.parse::<u32>().ok())
                .max()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or(OfficeError::Unreadable)
        };
        let definition = free(&mut self.definitions.keys())?;
        let number = free(&mut self.numbers.keys())?.to_string();
        let tree = Tree::parse(&xml)?;
        // In this order alone Word reads the part: pictures, definitions, numbers, the rest.
        let last = |names: &[&str]| {
            tree.root
                .children
                .iter()
                .rev()
                .find(|child| names.contains(&tree.name(child)))
                .map(|child| child.range.end)
        };
        let definition_xml = list_xml(definition, kind);
        let number_xml = format!(
            "<w:num w:numId=\"{number}\"><w:abstractNumId w:val=\"{definition}\"/></w:num>"
        );
        let pictures = last(&["w:numPicBullet"]);
        let definitions = last(&["w:abstractNum"]).or(pictures);
        let numbers = last(&["w:num"]).or(definitions);
        let first = tree.root.inner.start;
        let xml = match tree.start_tag(&tree.root).ends_with("/>") {
            true => inserted_last(&xml, &format!("{definition_xml}{number_xml}"))?,
            false => {
                let at = definitions.unwrap_or(first);
                let then = numbers.unwrap_or(first);
                format!(
                    "{}{definition_xml}{}{number_xml}{}",
                    &xml[..at],
                    &xml[at..then],
                    &xml[then..]
                )
            }
        };
        self.numbering_xml = Some(xml);
        let definition = definition.to_string();
        self.definitions.insert(
            definition.clone(),
            Definition {
                levels: (0..=MAX_LEVEL).map(|level| (level, Some(kind))).collect(),
                style: None,
            },
        );
        self.numbers.insert(number.clone(), definition);
        Ok(number)
    }
}

fn level_in(tree: &Tree, number: &Element) -> Option<u8> {
    let level: u8 = tree.value_of(number, "w:ilvl")?.parse().ok()?;
    Some(level.min(MAX_LEVEL))
}

/// The heading a style called `name`, in small letters, is.
fn heading_in(name: &str) -> Option<u8> {
    let level = name.strip_prefix("heading ")?;
    level.parse().ok().filter(|level| (1..=6).contains(level))
}

pub fn alignment(tree: &Tree, properties: &Element) -> Option<Alignment> {
    match tree.value_of(properties, "w:jc")?.as_str() {
        "left" | "start" => Some(Alignment::Left),
        "center" => Some(Alignment::Center),
        "right" | "end" => Some(Alignment::Right),
        _ => Some(Alignment::Justify),
    }
}

/// The id Word gives the style `name`, one of [`BUILT_IN`].
fn built_in_id(name: &str) -> String {
    let (first, rest) = name.split_at(1);
    first.to_uppercase() + &rest.replace(' ', "")
}

/// Every style of [`BUILT_IN`], for a document whose default style is `default`.
pub fn built_in_styles(default: &str) -> String {
    BUILT_IN
        .iter()
        .map(|name| built_in_xml(&built_in_id(name), name, Some(default)))
        .collect()
}

/// The style `name`, one of [`BUILT_IN`], close to Word's own look of it.
fn built_in_xml(id: &str, name: &str, default: Option<&str>) -> String {
    let size = |half: u8| format!("<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>");
    let (shown, priority, paragraph, run) = match name {
        "title" => (
            "Title".to_string(),
            10,
            "<w:spacing w:after=\"80\"/><w:contextualSpacing/>".to_string(),
            size(56),
        ),
        "subtitle" => (
            "Subtitle".to_string(),
            11,
            "<w:spacing w:after=\"160\"/>".to_string(),
            format!("<w:color w:val=\"595959\"/>{}", size(28)),
        ),
        "quote" => (
            "Quote".to_string(),
            29,
            "<w:spacing w:before=\"160\"/><w:jc w:val=\"center\"/>".to_string(),
            "<w:i/><w:iCs/><w:color w:val=\"404040\"/>".to_string(),
        ),
        heading => {
            let level = heading_in(heading).unwrap_or(1);
            let outline = level - 1;
            let half_points = [32, 28, 26, 24, 24, 22][usize::from(outline)];
            (
                heading.to_string(),
                9,
                format!(
                    "<w:keepNext/><w:keepLines/><w:spacing w:before=\"240\" w:after=\"80\"/>\
                     <w:outlineLvl w:val=\"{outline}\"/>"
                ),
                format!("<w:b/><w:bCs/>{}", size(half_points)),
            )
        }
    };
    let around = default.map_or(String::new(), |default| {
        let default = quick_xml::escape::escape(default);
        format!("<w:basedOn w:val=\"{default}\"/><w:next w:val=\"{default}\"/>")
    });
    format!(
        "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{shown}\"/>{around}\
         <w:uiPriority w:val=\"{priority}\"/><w:qFormat/><w:pPr>{paragraph}</w:pPr>\
         <w:rPr>{run}</w:rPr></w:style>"
    )
}

fn list_xml(id: u32, kind: ListKind) -> String {
    let levels: String = (0..=MAX_LEVEL)
        .map(|level| {
            let (format, text) = match (kind, level % 3) {
                (ListKind::Bullet, 0) => ("bullet", "•".to_string()),
                (ListKind::Bullet, 1) => ("bullet", "◦".to_string()),
                (ListKind::Bullet, _) => ("bullet", "▪".to_string()),
                (ListKind::Number, 0) => ("decimal", format!("%{}.", level + 1)),
                (ListKind::Number, 1) => ("lowerLetter", format!("%{}.", level + 1)),
                (ListKind::Number, _) => ("lowerRoman", format!("%{}.", level + 1)),
            };
            let left = 720 * (u32::from(level) + 1);
            format!(
                "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/>\
                 <w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/>\
                 <w:pPr><w:ind w:left=\"{left}\" w:hanging=\"360\"/></w:pPr></w:lvl>"
            )
        })
        .collect();
    format!(
        "<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>\
         {levels}</w:abstractNum>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::text::Paint;

    fn offered(styles: &str) -> Vec<ParagraphStyle> {
        let xml = format!("<w:styles xmlns:w=\"{NAMESPACE}\">{styles}</w:styles>");
        let looks = Looks::read(Some(xml), None, ThemeFonts::default()).unwrap();
        looks.offered(&[])
    }

    fn style(id: &str, inner: &str) -> String {
        format!(
            "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"{id}\"/>{inner}\
             </w:style>"
        )
    }

    #[test]
    fn a_style_looks_as_what_it_builds_on_and_the_documents_defaults_say() {
        let styles = "<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Base\"/>\
             <w:sz w:val=\"24\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>\
             <w:jc w:val=\"both\"/></w:pPr></w:pPrDefault></w:docDefaults>"
            .to_string()
            + &style(
                "One",
                "<w:qFormat/><w:rPr><w:b/><w:color w:val=\"0000FF\"/></w:rPr>",
            )
            + &style(
                "Two",
                "<w:basedOn w:val=\"One\"/><w:qFormat/><w:pPr><w:jc w:val=\"center\"/></w:pPr>\
                 <w:rPr><w:b w:val=\"0\"/></w:rPr>",
            );
        let offered = offered(&styles);
        let of = |id: &str| offered.iter().find(|style| style.id == id).unwrap();
        assert_eq!(of("One").alignment, Some(Alignment::Justify));
        let two = of("Two");
        assert_eq!(two.alignment, Some(Alignment::Center));
        assert_eq!(
            two.look,
            TextLook {
                bold: Some(false),
                color: Some(Paint::Rgb(0x0000ff)),
                font: Some("Base".to_string()),
                half_points: Some(24),
                ..TextLook::default()
            }
        );
    }

    #[test]
    fn hidden_and_unknown_styles_arent_offered_but_the_usual_ones_always_are() {
        let styles = "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Standard\">\
             <w:name w:val=\"Normal\"/></w:style>"
            .to_string()
            + &style("Titel", "").replace("\"Titel\"/>", "\"Title\"/>")
            + &style("Hidden", "<w:semiHidden/><w:qFormat/>")
            + &style("Rare", "")
            + &style("Mine", "<w:qFormat/>")
            + &style("Letters", "<w:qFormat/>").replace("\"paragraph\"", "\"character\"");
        let offered = offered(&styles);
        let ids: Vec<&str> = offered.iter().map(|style| style.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "Standard", "Titel", "Subtitle", "Heading1", "Heading2", "Heading3", "Heading4",
                "Heading5", "Heading6", "Quote", "Mine"
            ]
        );
        assert!(offered[0].is_default);
        assert_eq!(offered[3].heading, Some(1));
        assert_eq!(offered[3].next.as_deref(), Some("Standard"));
    }

    #[test]
    fn styles_that_build_on_each_other_in_a_ring_are_read() {
        let styles = style("One", "<w:basedOn w:val=\"Two\"/><w:qFormat/>")
            + &style("Two", "<w:basedOn w:val=\"One\"/><w:rPr><w:i/></w:rPr>");
        let offered = offered(&styles);
        let one = offered.iter().find(|style| style.id == "One").unwrap();
        assert_eq!(one.look.italic, Some(true));
    }
}

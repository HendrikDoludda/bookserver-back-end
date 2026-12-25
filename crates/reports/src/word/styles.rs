//! What a document's styles and list definitions make of a paragraph: its heading and its list.

use std::collections::HashMap;

use super::blocks::{List, ListKind, MAX_LEVEL};
use crate::office::{
    package::inserted_last,
    xml::{Element, Tree},
    OfficeError,
};

/// Styles build on one another; a file can have them do so in a ring.
const MAX_CHAIN: usize = 20;

pub const NAMESPACE: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

#[derive(Debug, Default)]
struct Style {
    name: String,
    based_on: Option<String>,
    next: Option<String>,
    number: Option<String>,
    level: Option<u8>,
}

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
    /// The parts as they are now; `None` while the document has none.
    pub styles_xml: Option<String>,
    pub numbering_xml: Option<String>,
}

impl Looks {
    pub fn read(
        styles_xml: Option<String>,
        numbering_xml: Option<String>,
    ) -> Result<Looks, OfficeError> {
        let mut looks = Looks::default();
        if let Some(xml) = &styles_xml {
            let tree = Tree::parse(xml)?;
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
        Ok(looks)
    }

    fn read_style(&mut self, tree: &Tree, style: &Element) {
        let Some(id) = tree.attribute(style, "w:styleId") else {
            return;
        };
        let number = tree
            .child(style, "w:pPr")
            .and_then(|properties| tree.child(properties, "w:numPr"));
        self.styles.insert(
            id,
            Style {
                name: tree
                    .value_of(style, "w:name")
                    .unwrap_or_default()
                    .to_lowercase(),
                based_on: tree.value_of(style, "w:basedOn"),
                next: tree.value_of(style, "w:next"),
                number: number.and_then(|number| tree.value_of(number, "w:numId")),
                level: number.and_then(|number| level_in(tree, number)),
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
        let level = self.styles.get(id)?.name.strip_prefix("heading ")?;
        level.parse().ok().filter(|level| (1..=6).contains(level))
    }

    pub fn is_named(&self, id: &str, name: &str) -> bool {
        self.styles.get(id).is_some_and(|style| style.name == name)
    }

    /// Whether Word goes on in another style after a paragraph of the style `id`.
    pub fn ends_with_paragraph(&self, id: &str) -> bool {
        self.styles
            .get(id)
            .and_then(|style| style.next.as_ref())
            .is_some_and(|next| next != id)
    }

    /// The number and level the style `id` puts its paragraphs in.
    fn number_of_style(&self, id: &str) -> Option<(String, u8)> {
        let mut at = self.styles.get(id);
        for _ in 0..MAX_CHAIN {
            let style = at?;
            if let Some(number) = &style.number {
                return Some((number.clone(), style.level.unwrap_or(0)));
            }
            at = self.styles.get(style.based_on.as_ref()?);
        }
        None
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
        let known = self
            .styles
            .keys()
            .filter(|id| self.heading(id) == Some(level))
            .min();
        if let Some(id) = known {
            return Ok(id.clone());
        }
        let mut id = format!("Heading{level}");
        while self.styles.contains_key(&id) {
            id.push('x');
        }
        let xml = self
            .styles_xml
            .take()
            .unwrap_or_else(|| format!("<w:styles xmlns:w=\"{NAMESPACE}\"></w:styles>"));
        self.styles_xml = Some(inserted_last(&xml, &heading_xml(&id, level))?);
        let style = Style {
            name: format!("heading {level}"),
            ..Style::default()
        };
        self.styles.insert(id.clone(), style);
        Ok(id)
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

/// A heading as Word's own look: larger and bold.
pub fn heading_xml(id: &str, level: u8) -> String {
    let half_points = [32, 28, 26, 24, 24, 22][usize::from(level.clamp(1, 6)) - 1];
    let outline = level - 1;
    format!(
        "<w:style w:type=\"paragraph\" w:styleId=\"{id}\"><w:name w:val=\"heading {level}\"/>\
         <w:uiPriority w:val=\"9\"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/>\
         <w:spacing w:before=\"240\" w:after=\"80\"/><w:outlineLvl w:val=\"{outline}\"/></w:pPr>\
         <w:rPr><w:b/><w:bCs/><w:sz w:val=\"{half_points}\"/><w:szCs w:val=\"{half_points}\"/>\
         </w:rPr></w:style>"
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

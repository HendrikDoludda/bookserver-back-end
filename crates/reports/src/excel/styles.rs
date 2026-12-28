//! How cells look: `styles.xml`, read, and added to when a cell gets a look no other has.

use std::collections::HashMap;

use super::{
    model::{
        Align, AlignChoice, BorderChange, Borders, FormatKind, Line, LineChoice, LineWidth, Look,
        NumberLook, Paint, RuleLook, VerticalAlign,
    },
    shown::{Format, Language},
    NAMESPACE,
};
use crate::office::{
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

/// Excel's own limit for the looks of a workbook.
const MAX_LOOKS: usize = 65_490;

/// What Excel takes for the size of a font that names none.
const USUAL_SIZE: f64 = 11.0;

/// The order Excel wants a font's parts in; it calls a file with another one damaged.
const FONT_PARTS: [&str; 15] = [
    "b",
    "i",
    "strike",
    "condense",
    "extend",
    "outline",
    "shadow",
    "u",
    "vertAlign",
    "sz",
    "color",
    "name",
    "family",
    "charset",
    "scheme",
];

/// Excel keeps the numbers up to it for formats of its own.
const LAST_KNOWN_FORMAT: u32 = 163;

/// The order of the lists in `styles.xml`.
const LISTS: [&str; 11] = [
    "numFmts",
    "fonts",
    "fills",
    "borders",
    "cellStyleXfs",
    "cellXfs",
    "cellStyles",
    "dxfs",
    "tableStyles",
    "colors",
    "extLst",
];

/// Excel takes the first two fills for these, whatever the file has there.
const FIRST_FILLS: [&str; 2] = [
    "<fill><patternFill patternType=\"none\"/></fill>",
    "<fill><patternFill patternType=\"gray125\"/></fill>",
];

#[derive(Clone)]
struct Font {
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    size: Option<f64>,
    color: Option<String>,
    raw: String,
}

impl Font {
    /// The font `element`, or the look of a piece of text.
    fn read(tree: &Tree, element: &Element, theme: &[String]) -> Font {
        Font {
            bold: is_on(tree, element, "b"),
            italic: is_on(tree, element, "i"),
            underline: is_on(tree, element, "u"),
            strikethrough: is_on(tree, element, "strike"),
            size: tree
                .child(element, "sz")
                .and_then(|size| tree.attribute(size, "val")?.parse().ok())
                .filter(|size: &f64| size.is_finite()),
            color: color_in(tree, element, theme),
            raw: tree.raw(element).to_string(),
        }
    }

    /// Makes it look as `wanted`, but for `raw`; answers its parts that change, each with what
    /// takes its place.
    fn dress(&mut self, wanted: &Wanted) -> Vec<(&'static str, String)> {
        let mut changed = Vec::new();
        for (name, is, wanted) in [
            ("b", &mut self.bold, wanted.bold),
            ("i", &mut self.italic, wanted.italic),
            ("u", &mut self.underline, wanted.underline),
            ("strike", &mut self.strikethrough, wanted.strikethrough),
        ] {
            if let Some(on) = wanted.filter(|on| on != is) {
                *is = on;
                let part = if on {
                    format!("<{name}/>")
                } else {
                    String::new()
                };
                changed.push((name, part));
            }
        }
        if let Some(half_points) = wanted.half_points {
            let size = f64::from(half_points) / 2.0;
            if self.size != Some(size) {
                self.size = Some(size);
                changed.push(("sz", format!("<sz val=\"{size}\"/>")));
            }
        }
        if let Some(paint) = wanted.color.filter(|paint| paint.shown() != self.color) {
            self.color = paint.shown();
            let part = match paint {
                Paint::None => String::new(),
                Paint::Rgb(rgb) => format!("<color rgb=\"FF{rgb:06X}\"/>"),
            };
            changed.push(("color", part));
        }
        changed
    }
}

struct Fill {
    /// `None` for a pattern or a gradient too.
    color: Option<String>,
    is_empty: bool,
    raw: String,
}

#[derive(Clone)]
struct Border {
    lines: Borders,
    raw: String,
}

/// The order of a border's parts.
const BORDER_PARTS: [&str; 7] = [
    "left",
    "right",
    "top",
    "bottom",
    "diagonal",
    "vertical",
    "horizontal",
];

/// The order of the parts of a rule's look.
const RULE_LOOK_PARTS: [&str; 7] = [
    "font",
    "numFmt",
    "fill",
    "alignment",
    "border",
    "protection",
    "extLst",
];

/// How a rule of conditional formatting makes cells look.
struct Dressing {
    /// `None` when it does something the app doesn't show.
    look: Option<RuleLook>,
    raw: String,
}

const NO_BORDER: &str = "<border/>";

#[derive(Clone)]
struct CellLook {
    font: usize,
    fill: usize,
    border: usize,
    format: u32,
    /// As the file names it: it has more kinds than the app.
    horizontal: Option<String>,
    vertical: VerticalAlign,
    wrap: bool,
    raw: String,
}

impl CellLook {
    fn align(&self) -> Option<Align> {
        match self.horizontal.as_deref() {
            Some("left") => Some(Align::Left),
            Some("center" | "centerContinuous") => Some(Align::Center),
            Some("right") => Some(Align::Right),
            _ => None,
        }
    }
}

pub struct Styles {
    /// `None` while the workbook has no such part.
    xml: Option<String>,
    fonts: Vec<Font>,
    fills: Vec<Fill>,
    borders: Vec<Border>,
    codes: HashMap<u32, String>,
    /// Those of `codes` the file doesn't have.
    new_codes: Vec<u32>,
    theme: Vec<String>,
    looks: Vec<CellLook>,
    dressings: Vec<Dressing>,
    /// How many of `fonts`, `fills`, `borders`, `looks` and `dressings` the file has.
    known: [usize; 5],
    /// What [`Styles::variant`] answered: many cells often change alike.
    made: HashMap<(usize, Wanted), usize>,
}

/// What a cell is to look like; the rest stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Wanted {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub strikethrough: Option<bool>,
    /// The size in halves of a point.
    pub half_points: Option<u16>,
    pub color: Option<Paint>,
    pub fill: Option<Paint>,
    pub align: Option<AlignChoice>,
    pub vertical: Option<VerticalAlign>,
    pub wrap: Option<bool>,
    pub borders: Option<BorderChange>,
    pub format: Option<u32>,
}

impl Wanted {
    pub fn changes_font(&self) -> bool {
        self.bold.is_some()
            || self.italic.is_some()
            || self.underline.is_some()
            || self.strikethrough.is_some()
            || self.half_points.is_some()
            || self.color.is_some()
    }
}

impl Styles {
    /// `theme` are the workbook's theme colours, as [`theme_colors`] reads them.
    pub fn read(xml: Option<String>, theme: &[String]) -> Result<Styles, OfficeError> {
        let mut styles = Styles {
            xml: None,
            fonts: Vec::new(),
            fills: Vec::new(),
            borders: Vec::new(),
            codes: HashMap::new(),
            new_codes: Vec::new(),
            theme: theme.to_vec(),
            looks: Vec::new(),
            dressings: Vec::new(),
            known: [0; 5],
            made: HashMap::new(),
        };
        let base = || {
            format!(
                "<styleSheet xmlns=\"{NAMESPACE}\"><fonts count=\"1\"><font><sz val=\"11\"/>\
                 <name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill \
                 patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>\
                 </fills><borders count=\"1\"><border/></borders><cellStyleXfs count=\"1\">\
                 <xf/></cellStyleXfs><cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" \
                 fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs></styleSheet>"
            )
        };
        let source = xml.unwrap_or_else(base);
        let tree = Tree::parse(&source)?;
        let list = |list: &str, item: &'static str| -> Vec<Element> {
            tree.child(&tree.root, list)
                .map(|list| tree.children(list, item).cloned().collect())
                .unwrap_or_default()
        };
        for format in list("numFmts", "numFmt") {
            let id = tree.attribute(&format, "numFmtId");
            if let (Some(Ok(id)), Some(code)) = (
                id.map(|id| id.parse()),
                tree.attribute(&format, "formatCode"),
            ) {
                styles.codes.insert(id, code);
            }
        }
        for border in list("borders", "border") {
            styles.borders.push(Border {
                lines: Borders {
                    left: line_of(&tree, &border, "left", theme),
                    right: line_of(&tree, &border, "right", theme),
                    top: line_of(&tree, &border, "top", theme),
                    bottom: line_of(&tree, &border, "bottom", theme),
                },
                raw: tree.raw(&border).to_string(),
            });
        }
        for font in list("fonts", "font") {
            styles.fonts.push(Font::read(&tree, &font, theme));
        }
        for fill in list("fills", "fill") {
            let pattern = tree.child(&fill, "patternFill");
            let kind = pattern.and_then(|pattern| tree.attribute(pattern, "patternType"));
            let color = pattern
                .filter(|_| kind.as_deref() == Some("solid"))
                .and_then(|pattern| tree.child(pattern, "fgColor"));
            styles.fills.push(Fill {
                color: color.and_then(|color| color_of(&tree, color, theme)),
                is_empty: matches!(kind.as_deref(), None | Some("none"))
                    && tree.child(&fill, "gradientFill").is_none(),
                raw: tree.raw(&fill).to_string(),
            });
        }
        for look in list("cellXfs", "xf") {
            let number = |name| -> u32 {
                let text = tree.attribute(&look, name);
                text.and_then(|text| text.parse().ok()).unwrap_or(0)
            };
            let alignment = tree.child(&look, "alignment");
            let aligned = |name| alignment.and_then(|align| tree.attribute(align, name));
            styles.looks.push(CellLook {
                font: number("fontId") as usize,
                fill: number("fillId") as usize,
                border: number("borderId") as usize,
                format: number("numFmtId"),
                horizontal: aligned("horizontal").filter(|kind| kind != "general"),
                vertical: match aligned("vertical").as_deref() {
                    Some("top" | "justify") => VerticalAlign::Top,
                    Some("center" | "distributed") => VerticalAlign::Center,
                    _ => VerticalAlign::Bottom,
                },
                wrap: matches!(aligned("wrapText").as_deref(), Some("1" | "true")),
                raw: tree.raw(&look).to_string(),
            });
        }
        for dressing in list("dxfs", "dxf") {
            styles.dressings.push(Dressing {
                look: rule_look(&tree, &dressing, theme),
                raw: tree.raw(&dressing).to_string(),
            });
        }
        styles.known = styles.counts();
        styles.xml = Some(source);
        Ok(styles)
    }

    pub fn format(&self, look: usize, language: Language, from_1904: bool) -> Format {
        let id = self.looks.get(look).map_or(0, |look| look.format);
        let code = self.codes.get(&id).map(String::as_str);
        Format::new(id, code, language, from_1904)
    }

    /// The size of a cell's text nobody gave another.
    pub fn default_size(&self) -> f64 {
        let font = self
            .looks
            .first()
            .and_then(|look| self.fonts.get(look.font));
        font.and_then(|font| font.size).unwrap_or(USUAL_SIZE)
    }

    pub fn look(&self, look: usize, format: &Format) -> Look {
        let Some(look) = self.looks.get(look) else {
            return Look::default();
        };
        let font = self.fonts.get(look.font);
        Look {
            bold: font.is_some_and(|font| font.bold),
            italic: font.is_some_and(|font| font.italic),
            underline: font.is_some_and(|font| font.underline),
            strikethrough: font.is_some_and(|font| font.strikethrough),
            size: font
                .and_then(|font| font.size)
                .filter(|size| *size != self.default_size()),
            color: font.and_then(|font| font.color.clone()),
            fill: self
                .fills
                .get(look.fill)
                .and_then(|fill| fill.color.clone()),
            align: look.align(),
            vertical: look.vertical,
            wrap: look.wrap,
            borders: self
                .borders
                .get(look.border)
                .map(|border| border.lines.clone())
                .unwrap_or_default(),
            format: if format.is_text {
                FormatKind::Text
            } else if format.is_date {
                FormatKind::Date
            } else if format.is_percent {
                FormatKind::Percent
            } else {
                FormatKind::Number
            },
            number_format: self.number_look(look.format),
        }
    }

    /// The number of a look that is as `base` but for what is `wanted`, added when there is none.
    /// No look the file has is changed: other cells have it too.
    pub fn variant(&mut self, base: usize, wanted: Wanted) -> Result<usize, OfficeError> {
        if let Some(made) = self.made.get(&(base, wanted)) {
            return Ok(*made);
        }
        let made = self.find_or_add(base, wanted)?;
        self.made.insert((base, wanted), made);
        Ok(made)
    }

    fn find_or_add(&mut self, base: usize, wanted: Wanted) -> Result<usize, OfficeError> {
        let old = self.looks.get(base).or(self.looks.first());
        let mut look = old.ok_or(OfficeError::Unreadable)?.clone();
        let font = self.font_like(look.font, &wanted)?;
        if font != look.font {
            look.font = font;
            let font = font.to_string();
            look.raw = with_start(&look.raw, &[("fontId", &font), ("applyFont", "1")])?;
        }
        let fill = wanted
            .fill
            .map_or(look.fill, |paint| self.fill_like(look.fill, paint));
        if fill != look.fill {
            look.fill = fill;
            let fill = fill.to_string();
            look.raw = with_start(&look.raw, &[("fillId", &fill), ("applyFill", "1")])?;
        }
        let border = match wanted.borders {
            Some(change) => self.border_like(look.border, change)?,
            None => look.border,
        };
        if border != look.border {
            look.border = border;
            let border = border.to_string();
            look.raw = with_start(&look.raw, &[("borderId", &border), ("applyBorder", "1")])?;
        }
        align(&mut look, &wanted)?;
        if let Some(format) = wanted.format.filter(|format| *format != look.format) {
            look.format = format;
            let format = format.to_string();
            let attributes = [("numFmtId", &*format), ("applyNumberFormat", "1")];
            look.raw = with_start(&look.raw, &attributes)?;
        }
        // The one asked for, when it is as wanted already.
        if self.looks.get(base).is_some_and(|old| old.raw == look.raw) {
            return Ok(base);
        }
        if let Some(same) = self.looks.iter().position(|old| old.raw == look.raw) {
            return Ok(same);
        }
        if self.looks.len() >= MAX_LOOKS {
            return Err(OfficeError::TooLarge);
        }
        self.looks.push(look);
        Ok(self.looks.len() - 1)
    }

    fn font_like(&mut self, font: usize, wanted: &Wanted) -> Result<usize, OfficeError> {
        let Some(old) = self.fonts.get(font) else {
            return match wanted.changes_font() {
                true => Err(OfficeError::Unreadable),
                false => Ok(font),
            };
        };
        let mut new = old.clone();
        let changed = new.dress(wanted);
        if changed.is_empty() {
            return Ok(font);
        }
        new.raw = with_font_parts(&old.raw, &changed)?;
        if let Some(same) = self.fonts.iter().position(|font| font.raw == new.raw) {
            return Ok(same);
        }
        self.fonts.push(new);
        Ok(self.fonts.len() - 1)
    }

    /// The `pieces` of a text, each looking as `wanted`. One that names no look has its cell's.
    pub fn pieces_like(&self, pieces: &str, wanted: &Wanted) -> Result<String, OfficeError> {
        let xml = format!("<is>{pieces}</is>");
        let tree = Tree::parse(&xml)?;
        let mut new = String::with_capacity(pieces.len());
        let mut from = tree.root.inner.start;
        for look in tree
            .children(&tree.root, "r")
            .filter_map(|piece| tree.child(piece, "rPr"))
        {
            let changed = Font::read(&tree, look, &self.theme).dress(wanted);
            if !changed.is_empty() {
                new += &xml[from..look.range.start];
                new += &with_font_parts(tree.raw(look), &changed)?;
                from = look.range.end;
            }
        }
        Ok(new + &xml[from..tree.root.inner.end])
    }

    /// The number of the format `wanted` for a cell that looks as `base`, added when there is none.
    pub fn format_like(&mut self, base: usize, wanted: NumberLook) -> Result<u32, OfficeError> {
        let (code, known) = wanted.code().ok_or(OfficeError::Misfit)?;
        let old = self.looks.get(base).map_or(0, |look| look.format);
        if self.number_look(old) == Some(wanted) {
            return Ok(old);
        }
        if let Some(known) = known.filter(|known| !self.codes.contains_key(known)) {
            return Ok(known);
        }
        let same = self.codes.iter().filter(|(_, old)| **old == code);
        if let Some(same) = same.map(|(id, _)| *id).min() {
            return Ok(same);
        }
        let last = self.codes.keys().copied().max().unwrap_or(0);
        let id = last.max(LAST_KNOWN_FORMAT).checked_add(1);
        let id = id.ok_or(OfficeError::Unreadable)?;
        self.codes.insert(id, code);
        self.new_codes.push(id);
        Ok(id)
    }

    fn number_look(&self, format: u32) -> Option<NumberLook> {
        NumberLook::read(format, self.codes.get(&format).map(String::as_str))
    }

    fn fill_like(&mut self, fill: usize, paint: Paint) -> usize {
        let raw = match (paint, self.fills.get(fill)) {
            (Paint::None, None) => return fill,
            (Paint::None, Some(old)) if old.is_empty => return fill,
            (Paint::None, _) => FIRST_FILLS[0].to_string(),
            (Paint::Rgb(_), Some(old)) if old.color == paint.shown() => return fill,
            (Paint::Rgb(rgb), _) => format!(
                "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{rgb:06X}\"/>\
                 <bgColor indexed=\"64\"/></patternFill></fill>"
            ),
        };
        while let Some(first) = FIRST_FILLS.get(self.fills.len()) {
            self.fills.push(Fill {
                color: None,
                is_empty: self.fills.is_empty(),
                raw: first.to_string(),
            });
        }
        let same = |old: &Fill| match paint {
            Paint::None => old.is_empty,
            Paint::Rgb(_) => old.raw == raw,
        };
        if let Some(same) = self.fills.iter().position(same) {
            return same;
        }
        self.fills.push(Fill {
            color: paint.shown(),
            is_empty: paint == Paint::None,
            raw,
        });
        self.fills.len() - 1
    }

    fn border_like(&mut self, border: usize, change: BorderChange) -> Result<usize, OfficeError> {
        let none = || Border {
            lines: Borders::default(),
            raw: NO_BORDER.to_string(),
        };
        let old = self.borders.get(border).cloned().unwrap_or_else(none);
        let mut lines = old.lines;
        let mut changed: Vec<(&str, LineChoice)> = Vec::new();
        for (name, line, choice) in [
            ("left", &mut lines.left, change.left),
            ("right", &mut lines.right, change.right),
            ("top", &mut lines.top, change.top),
            ("bottom", &mut lines.bottom, change.bottom),
        ] {
            let Some(choice) = choice else {
                continue;
            };
            let width = match choice {
                LineChoice::None => None,
                LineChoice::Thin => Some(LineWidth::Thin),
                LineChoice::Thick => Some(LineWidth::Thick),
            };
            if width != line.as_ref().map(|line| line.width) {
                let color = line.take().and_then(|line| line.color);
                *line = width.map(|width| Line { width, color });
                changed.push((name, choice));
            }
        }
        if changed.is_empty() {
            return Ok(border);
        }

        let tree = Tree::parse(&old.raw)?;
        let mut parts: Vec<(&str, String)> = tree
            .root
            .children
            .iter()
            .map(|child| (tree.name(child), tree.raw(child).to_string()))
            .filter(|(name, _)| !changed.iter().any(|(changed, _)| changed == name))
            .collect();
        for (name, choice) in changed {
            let style = match choice {
                LineChoice::None => {
                    parts.push((name, format!("<{name}/>")));
                    continue;
                }
                LineChoice::Thin => "thin",
                LineChoice::Thick => "thick",
            };
            let color = tree
                .child(&tree.root, name)
                .and_then(|side| tree.child(side, "color"))
                .map_or("<color auto=\"1\"/>", |color| tree.raw(color));
            let part = format!("<{name} style=\"{style}\">{color}</{name}>");
            parts.push((name, part));
        }
        parts.sort_by_key(|(name, _)| BORDER_PARTS.iter().position(|part| part == name));
        let start = tree.start_tag(&tree.root);
        let start = start.trim_end_matches('>').trim_end_matches('/');
        let inner: String = parts.into_iter().map(|(_, part)| part).collect();
        let raw = format!("{start}>{inner}</border>");
        if self.borders.is_empty() {
            // Every look without a border names the first.
            self.borders.push(none());
        }
        if let Some(same) = self.borders.iter().position(|border| border.raw == raw) {
            return Ok(same);
        }
        self.borders.push(Border { lines, raw });
        Ok(self.borders.len() - 1)
    }

    /// How a rule that names the look `dressing` makes cells look; `None` when that isn't all shown.
    pub fn rule_look(&self, dressing: Option<usize>) -> Option<RuleLook> {
        match dressing.and_then(|dressing| self.dressings.get(dressing)) {
            Some(dressing) => dressing.look.clone(),
            None => Some(RuleLook::default()),
        }
    }

    /// The number of a rule's look that is as `base` but looks as `wanted`, added when there is
    /// none; `None` for one that changes nothing. Tables and pivot tables name these looks too, so
    /// none is changed.
    pub fn dressing_like(
        &mut self,
        base: Option<usize>,
        wanted: &RuleLook,
    ) -> Result<Option<usize>, OfficeError> {
        let base = base.filter(|base| *base < self.dressings.len());
        let old = self.rule_look(base).ok_or(OfficeError::Misfit)?;
        let wanted = RuleLook {
            borders: old.borders.clone(),
            ..wanted.clone()
        };
        if wanted == old {
            return Ok(base);
        }
        let paint = |name: &str, color: &Option<String>| match color {
            None => Ok(None),
            Some(color) => match Paint::try_from(color.clone()) {
                Ok(Paint::Rgb(rgb)) => Ok(Some(format!("<{name} rgb=\"FF{rgb:06X}\"/>"))),
                _ => Err(OfficeError::Misfit),
            },
        };
        let raw = base.map_or("<dxf/>", |base| &self.dressings[base].raw);
        let tree = Tree::parse(raw)?;
        let mut font = Vec::new();
        for (name, old, new, off) in [
            ("b", old.bold, wanted.bold, "0"),
            ("i", old.italic, wanted.italic, "0"),
            ("strike", old.strikethrough, wanted.strikethrough, "0"),
            ("u", old.underline, wanted.underline, "none"),
        ] {
            if old != new {
                let part = match new {
                    None => String::new(),
                    Some(true) => format!("<{name}/>"),
                    Some(false) => format!("<{name} val=\"{off}\"/>"),
                };
                font.push((name, part));
            }
        }
        if old.color != wanted.color {
            let part = paint("color", &wanted.color)?;
            font.push(("color", part.unwrap_or_default()));
        }
        let mut changed = Vec::new();
        if !font.is_empty() {
            let old = tree.child(&tree.root, "font");
            let font = with_font_parts(old.map_or("<font/>", |font| tree.raw(font)), &font)?;
            changed.push(("font", Some(font).filter(|font| font != "<font></font>")));
        }
        if old.fill != wanted.fill {
            // Unlike a cell's, a rule's plain fill is its background.
            let fill = paint("bgColor", &wanted.fill)?.map(|color| {
                format!("<fill><patternFill patternType=\"solid\">{color}</patternFill></fill>")
            });
            changed.push(("fill", fill));
        }
        let mut parts: Vec<(&str, &str)> = tree
            .root
            .children
            .iter()
            .map(|child| (tree.name(child), tree.raw(child)))
            .filter(|(name, _)| !changed.iter().any(|(changed, _)| changed == name))
            .collect();
        for (name, part) in &changed {
            parts.extend(part.as_deref().map(|part| (*name, part)));
        }
        parts.sort_by_key(|(name, _)| RULE_LOOK_PARTS.iter().position(|part| part == name));
        if parts.is_empty() {
            return Ok(None);
        }
        let inner: String = parts.into_iter().map(|(_, part)| part).collect();
        let raw = format!("<dxf>{inner}</dxf>");
        if let Some(same) = self.dressings.iter().position(|old| old.raw == raw) {
            return Ok(Some(same));
        }
        if self.dressings.len() >= MAX_LOOKS {
            return Err(OfficeError::TooLarge);
        }
        self.dressings.push(Dressing {
            look: Some(wanted),
            raw,
        });
        Ok(Some(self.dressings.len() - 1))
    }

    /// The colour `element` names, as `#rrggbb`.
    pub fn color(&self, tree: &Tree, element: &Element) -> Option<String> {
        color_of(tree, element, &self.theme)
    }

    /// The part with what was added; `None` when nothing was.
    pub fn added_to(&self) -> Result<Option<String>, OfficeError> {
        let Some(xml) = self.xml.as_ref().filter(|_| self.counts() != self.known) else {
            return Ok(None);
        };
        let [fonts, fills, borders, looks, dressings] = self.known;
        let new_fonts: String = self.fonts[fonts..].iter().map(|f| f.raw.as_str()).collect();
        let new_fills: String = self.fills[fills..].iter().map(|f| f.raw.as_str()).collect();
        let new_borders = self.borders[borders..].iter().map(|b| b.raw.as_str());
        let new_borders: String = new_borders.collect();
        let new_looks: String = self.looks[looks..].iter().map(|l| l.raw.as_str()).collect();
        let new_formats = self.new_codes.iter().map(|id| {
            let code = quick_xml::escape::escape(&self.codes[id]);
            format!("<numFmt numFmtId=\"{id}\" formatCode=\"{code}\"/>")
        });
        let new_formats: String = new_formats.collect();
        let xml = with_items(xml, "numFmts", &new_formats, self.codes.len())?;
        let xml = with_items(&xml, "fonts", &new_fonts, self.fonts.len())?;
        let xml = with_items(&xml, "fills", &new_fills, self.fills.len())?;
        let xml = with_items(&xml, "borders", &new_borders, self.borders.len())?;
        let xml = with_items(&xml, "cellXfs", &new_looks, self.looks.len())?;
        let new_dressings = self.dressings[dressings..].iter().map(|d| d.raw.as_str());
        let new_dressings: String = new_dressings.collect();
        with_items(&xml, "dxfs", &new_dressings, self.dressings.len()).map(Some)
    }

    fn counts(&self) -> [usize; 5] {
        [
            self.fonts.len(),
            self.fills.len(),
            self.borders.len(),
            self.looks.len(),
            self.dressings.len(),
        ]
    }
}

/// Gives `look` the alignment `wanted`; what else its `alignment` says, such as a turned text, stays.
fn align(look: &mut CellLook, wanted: &Wanted) -> Result<(), OfficeError> {
    let mut changed: Vec<(&str, Option<&str>)> = Vec::new();
    if let Some(choice) = wanted.align {
        let (align, name) = match choice {
            AlignChoice::Auto => (None, None),
            AlignChoice::Left => (Some(Align::Left), Some("left")),
            AlignChoice::Center => (Some(Align::Center), Some("center")),
            AlignChoice::Right => (Some(Align::Right), Some("right")),
        };
        let is_so = match align {
            // One the app doesn't know, such as justified, goes too.
            None => look.horizontal.is_none(),
            Some(_) => look.align() == align,
        };
        if !is_so {
            look.horizontal = name.map(str::to_string);
            changed.push(("horizontal", name));
            if !matches!(align, Some(Align::Left | Align::Right)) {
                // Only text at a side is indented.
                changed.push(("indent", None));
            }
        }
    }
    if let Some(vertical) = wanted.vertical.filter(|wanted| *wanted != look.vertical) {
        look.vertical = vertical;
        let name = match vertical {
            VerticalAlign::Top => Some("top"),
            VerticalAlign::Center => Some("center"),
            VerticalAlign::Bottom => None,
        };
        changed.push(("vertical", name));
    }
    if let Some(wrap) = wanted.wrap.filter(|wrap| *wrap != look.wrap) {
        look.wrap = wrap;
        changed.push(("wrapText", wrap.then_some("1")));
    }
    if changed.is_empty() {
        return Ok(());
    }
    let raw = with_start(&look.raw, &[("applyAlignment", "1")])?;
    let tree = Tree::parse(&raw)?;
    let old = tree.child(&tree.root, "alignment");
    let mut tag = old
        .map_or("<alignment/>", |old| tree.start_tag(old))
        .to_string();
    for (name, value) in changed {
        tag = with_attribute(&tag, name, value)?;
    }
    if !tag.ends_with("/>") {
        tag = tag.trim_end_matches('>').to_string() + "/>";
    }
    let rest = tree
        .root
        .children
        .iter()
        .filter(|child| tree.name(child) != "alignment");
    let rest: String = rest.map(|child| tree.raw(child)).collect();
    let start = tree
        .start_tag(&tree.root)
        .trim_end_matches('>')
        .trim_end_matches('/');
    look.raw = format!("{start}>{tag}{rest}</xf>");
    Ok(())
}

/// The font `raw` with the parts `changed`.
fn with_font_parts(raw: &str, changed: &[(&str, String)]) -> Result<String, OfficeError> {
    let tree = Tree::parse(raw)?;
    let is_changed = |name: &str| changed.iter().any(|(changed, _)| *changed == name);
    let kept = tree.root.children.iter();
    let kept = kept.map(|child| (tree.name(child), tree.raw(child)));
    let mut parts: Vec<(&str, &str)> = kept.filter(|(name, _)| !is_changed(name)).collect();
    parts.extend(changed.iter().map(|(name, part)| (*name, part.as_str())));
    parts.sort_by_key(|(name, _)| {
        // In a piece of text, a font's name has another one.
        let name = if *name == "rFont" { "name" } else { name };
        let place = FONT_PARTS.iter().position(|part| *part == name);
        place.unwrap_or(FONT_PARTS.len())
    });
    let inner: String = parts.into_iter().map(|(_, part)| part).collect();
    let name = tree.name(&tree.root);
    Ok(format!("<{name}>{inner}</{name}>"))
}

/// `xml` with `items` at the end of its list `list`, made if there is none, which then holds
/// `count`.
fn with_items(xml: &str, list: &str, items: &str, count: usize) -> Result<String, OfficeError> {
    if items.is_empty() {
        return Ok(xml.to_string());
    }
    let tree = Tree::parse(xml)?;
    let (range, start, inner) = match tree.child(&tree.root, list) {
        Some(element) => {
            let tag = tree.start_tag(element);
            let start = with_attribute(tag, "count", Some(&count.to_string()))?;
            (element.range.clone(), start, &xml[element.inner.clone()])
        }
        None => {
            let place = |name: &str| LISTS.iter().position(|list| *list == name);
            let after = tree
                .root
                .children
                .iter()
                .find(|child| place(tree.name(child)) > place(list));
            let at = after.map_or(tree.root.inner.end, |after| after.range.start);
            (at..at, format!("<{list} count=\"{count}\">"), "")
        }
    };
    let start = start.trim_end_matches('>').trim_end_matches('/');
    Ok(format!(
        "{}{start}>{inner}{items}</{list}>{}",
        &xml[..range.start],
        &xml[range.end..]
    ))
}

/// The element `raw` with these attributes.
fn with_start(raw: &str, attributes: &[(&str, &str)]) -> Result<String, OfficeError> {
    let tree = Tree::parse(raw)?;
    let mut start = tree.start_tag(&tree.root).to_string();
    let rest = &raw[start.len()..];
    for (name, value) in attributes {
        start = with_attribute(&start, name, Some(value))?;
    }
    Ok(start + rest)
}

fn is_on(tree: &Tree, element: &Element, name: &str) -> bool {
    tree.child(element, name).is_some_and(|switch| {
        !matches!(
            tree.attribute(switch, "val").as_deref(),
            // The last is how an underline is off.
            Some("0" | "false" | "none")
        )
    })
}

/// The colours of a theme, in the order styles number them; empty for one that can't be read.
pub fn theme_colors(xml: &str) -> Vec<String> {
    let Ok(tree) = Tree::parse(xml) else {
        return Vec::new();
    };
    let scheme = tree
        .child(&tree.root, "a:themeElements")
        .and_then(|elements| tree.child(elements, "a:clrScheme"));
    // Not the order they stand in: each light one comes before its dark one.
    let names = [
        "a:lt1",
        "a:dk1",
        "a:lt2",
        "a:dk2",
        "a:accent1",
        "a:accent2",
        "a:accent3",
        "a:accent4",
        "a:accent5",
        "a:accent6",
        "a:hlink",
        "a:folHlink",
    ];
    let color = |name: &str| -> Option<String> {
        let color = tree.child(scheme?, name)?.children.first()?;
        let value = match tree.name(color) {
            "a:sysClr" => tree.attribute(color, "lastClr"),
            _ => tree.attribute(color, "val"),
        };
        value.filter(|value| is_hex(value, 6))
    };
    names
        .iter()
        .map(|name| color(name).unwrap_or_else(|| "000000".to_string()))
        .collect()
}

fn is_hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|digit| digit.is_ascii_hexdigit())
}

/// The `color` in `element`; `None` for the default.
fn color_in(tree: &Tree, element: &Element, theme: &[String]) -> Option<String> {
    let color = tree.child(element, "color")?;
    // The theme's first two are the plain text and page, which the app has its own of.
    let is_plain = tree.attribute(color, "theme").as_deref() == Some("1")
        && tree.attribute(color, "tint").is_none();
    match is_plain {
        true => None,
        false => color_of(tree, color, theme),
    }
}

/// `None` for a look that does more than the app shows.
fn rule_look(tree: &Tree, dressing: &Element, theme: &[String]) -> Option<RuleLook> {
    if tree.child(dressing, "numFmt").is_some() {
        return None;
    }
    let mut look = RuleLook::default();
    if let Some(font) = tree.child(dressing, "font") {
        let switch = |name| tree.child(font, name).map(|_| is_on(tree, font, name));
        look.bold = switch("b");
        look.italic = switch("i");
        look.underline = switch("u");
        look.strikethrough = switch("strike");
        let color = tree.child(font, "color");
        look.color = color.and_then(|color| color_of(tree, color, theme));
    }
    if let Some(fill) = tree.child(dressing, "fill") {
        let pattern = tree.child(fill, "patternFill")?;
        let kind = tree.attribute(pattern, "patternType");
        look.fill = match kind.as_deref() {
            Some("none") => None,
            None | Some("solid") => Some(color_of(tree, tree.child(pattern, "bgColor")?, theme)?),
            Some(_) => return None,
        };
    }
    if let Some(border) = tree.child(dressing, "border") {
        look.borders = Borders {
            left: line_of(tree, border, "left", theme),
            right: line_of(tree, border, "right", theme),
            top: line_of(tree, border, "top", theme),
            bottom: line_of(tree, border, "bottom", theme),
        };
    }
    Some(look)
}

fn line_of(tree: &Tree, border: &Element, side: &str, theme: &[String]) -> Option<Line> {
    let side = tree.child(border, side)?;
    let width = match tree.attribute(side, "style")?.as_str() {
        "none" => return None,
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => {
            LineWidth::Medium
        }
        "thick" | "double" => LineWidth::Thick,
        _ => LineWidth::Thin,
    };
    Some(Line {
        width,
        color: color_in(tree, side, theme),
    })
}

fn color_of(tree: &Tree, color: &Element, theme: &[String]) -> Option<String> {
    let attribute = |name| tree.attribute(color, name);
    let base = if let Some(rgb) = attribute("rgb") {
        match rgb.len() {
            8 if is_hex(&rgb, 8) => rgb[2..].to_string(),
            _ => Some(rgb).filter(|rgb| is_hex(rgb, 6))?,
        }
    } else if let Some(number) = attribute("theme") {
        theme.get(number.parse::<usize>().ok()?)?.clone()
    } else {
        let number: usize = attribute("indexed")?.parse().ok()?;
        // The first eight repeat the next eight; the last two are the system's own.
        let number = if number < 8 { number } else { number - 8 };
        format!("{:06x}", INDEXED.get(number)?)
    };
    let value = u32::from_str_radix(&base, 16).ok()?;
    let tint = attribute("tint").and_then(|tint| tint.parse::<f64>().ok());
    let mut color = "#".to_string();
    for shift in [16, 8, 0] {
        let part = f64::from((value >> shift) & 0xff);
        // Excel shifts the lightness; on each part alone it comes out close enough to tell a look.
        let part = match tint {
            Some(tint) if tint < 0.0 => part * (1.0 + tint.max(-1.0)),
            Some(tint) => part + (255.0 - part) * tint.min(1.0),
            None => part,
        };
        color += &format!("{:02x}", part.round() as u8);
    }
    Some(color)
}

/// The palette of old Excel files, which new ones still name by number.
const INDEXED: [u32; 56] = [
    0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000,
    0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366,
    0xffffcc, 0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x000080, 0xff00ff, 0xffff00,
    0x00ffff, 0x800080, 0x800000, 0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99,
    0x99ccff, 0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900,
    0xff6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366,
    0x333399, 0x333333,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::model::NumberKind;
    use crate::excel::test_files;

    fn styles() -> Styles {
        let theme = theme_colors(&test_files::theme());
        Styles::read(Some(test_files::styles()), &theme).unwrap()
    }

    fn look(styles: &Styles, look: usize) -> Look {
        styles.look(look, &styles.format(look, Language::German, false))
    }

    #[test]
    fn looks_are_read_with_their_colours() {
        let styles = styles();
        assert_eq!(look(&styles, 0), Look::default());
        let header = look(&styles, 1);
        assert_eq!((header.bold, header.italic), (true, false));
        assert_eq!(header.color.as_deref(), Some("#ff0000"));
        assert_eq!(
            header.fill.as_deref(),
            Some("#a2b9e2"),
            "a tinted theme colour"
        );
        assert_eq!(header.align, Some(Align::Center));
        assert_eq!(look(&styles, 2).format, FormatKind::Date);
        assert_eq!(look(&styles, 3).format, FormatKind::Number);
        assert_eq!(look(&styles, 4).format, FormatKind::Text);
        assert_eq!(look(&styles, 5).format, FormatKind::Percent);
        assert_eq!(
            look(&styles, 99).number_format,
            look(&styles, 0).number_format
        );
    }

    #[test]
    fn a_new_look_is_added_once_and_keeps_the_rest_of_the_old_one() {
        let mut styles = styles();
        let count = styles.looks.len();
        let italic = Wanted {
            italic: Some(true),
            ..Wanted::default()
        };
        let new = styles.variant(1, italic).unwrap();
        assert_eq!(new, count);
        assert_eq!(styles.variant(1, italic).unwrap(), new, "no second one");
        assert_eq!(styles.variant(new, italic).unwrap(), new);
        let expected = Look {
            italic: true,
            ..look(&styles, 1)
        };
        assert_eq!(look(&styles, new), expected);

        let xml = styles.added_to().unwrap().unwrap();
        let theme = theme_colors(&test_files::theme());
        let read = Styles::read(Some(xml.clone()), &theme).unwrap();
        assert_eq!(look(&read, new), expected);
        for old in 0..count {
            assert_eq!(look(&read, old), look(&styles, old));
        }
        assert!(
            xml.contains(&format!("<cellXfs count=\"{}\">", count + 1)),
            "{xml}"
        );
    }

    #[test]
    fn a_new_format_is_added_once_under_a_number_of_its_own() {
        let wanted = |decimals| NumberLook {
            kind: NumberKind::Number,
            decimals,
            currency: None,
        };
        let mut styles = styles();
        assert_eq!(styles.format_like(0, wanted(2)).unwrap(), 2);
        assert_eq!(
            styles.format_like(0, wanted(3)).unwrap(),
            165,
            "164 is taken"
        );
        assert_eq!(styles.format_like(0, wanted(3)).unwrap(), 165);
        let format = Some(165);
        let new = styles
            .variant(
                0,
                Wanted {
                    format,
                    ..Wanted::default()
                },
            )
            .unwrap();
        let read = reread(&styles);
        assert_eq!(look(&read, new).number_format, Some(wanted(3)));
        assert_eq!(look(&read, 3), look(&styles, 3));

        let bare = "<styleSheet><fonts/><cellXfs><xf/></cellXfs></styleSheet>".to_string();
        let mut bare = Styles::read(Some(bare), &[]).unwrap();
        assert_eq!(bare.format_like(0, wanted(5)).unwrap(), 164);
        bare.variant(
            0,
            Wanted {
                format: Some(164),
                ..Wanted::default()
            },
        )
        .unwrap();
        let xml = bare.added_to().unwrap().unwrap();
        assert!(
            xml.starts_with("<styleSheet><numFmts count=\"1\">"),
            "{xml}"
        );
    }

    #[test]
    fn going_back_to_an_old_look_adds_none() {
        let mut styles = styles();
        let wanted = |bold| Wanted {
            bold: Some(bold),
            ..Wanted::default()
        };
        assert_eq!(styles.variant(0, wanted(false)).unwrap(), 0);
        assert!(styles.added_to().unwrap().is_none());
        let bold = styles.variant(3, wanted(true)).unwrap();
        let plain = styles.variant(bold, wanted(false)).unwrap();
        assert_eq!(look(&styles, plain), look(&styles, 3));
    }

    /// A workbook whose looks 1 and 2 are those given, over the fonts and fills given.
    fn styles_with(fonts: &str, fills: &str, looks: &str) -> Styles {
        let xml = format!(
            "<styleSheet xmlns=\"{NAMESPACE}\"><fonts count=\"2\"><font><sz val=\"11\"/>\
             <name val=\"Calibri\"/></font>{fonts}</fonts>{fills}<borders count=\"1\"><border/>\
             </borders><cellXfs count=\"2\"><xf fontId=\"0\" fillId=\"0\"/>{looks}</cellXfs>\
             </styleSheet>"
        );
        Styles::read(Some(xml), &theme_colors(&test_files::theme())).unwrap()
    }

    /// `styles` as its file says them once written.
    fn reread(styles: &Styles) -> Styles {
        let xml = styles.added_to().unwrap().expect("something was added");
        Styles::read(Some(xml), &theme_colors(&test_files::theme())).unwrap()
    }

    fn every() -> Wanted {
        Wanted {
            bold: Some(true),
            italic: Some(true),
            underline: Some(true),
            strikethrough: Some(true),
            half_points: Some(29),
            color: Some(Paint::Rgb(0x0000ff)),
            fill: Some(Paint::Rgb(0xffff00)),
            align: Some(AlignChoice::Right),
            vertical: Some(VerticalAlign::Top),
            wrap: Some(true),
            borders: None,
            format: None,
        }
    }

    #[test]
    fn every_part_of_a_look_is_read() {
        let styles = styles_with(
            "<font><strike/><u val=\"double\"/><sz val=\"14.5\"/><color theme=\"4\"/></font>\
             <font><strike val=\"0\"/><u val=\"none\"/></font>",
            "<fills count=\"1\"><fill><gradientFill/></fill></fills>",
            "<xf fontId=\"1\" fillId=\"0\"><alignment horizontal=\"centerContinuous\" \
             vertical=\"distributed\" wrapText=\"true\"/></xf><xf fontId=\"2\"><alignment \
             horizontal=\"justify\" vertical=\"justify\" wrapText=\"0\"/></xf>",
        );
        let expected = Look {
            underline: true,
            strikethrough: true,
            size: Some(14.5),
            color: Some("#4472c4".to_string()),
            align: Some(Align::Center),
            vertical: VerticalAlign::Center,
            wrap: true,
            ..Look::default()
        };
        assert_eq!(look(&styles, 1), expected);
        let plain = Look {
            vertical: VerticalAlign::Top,
            ..Look::default()
        };
        assert_eq!(look(&styles, 2), plain);
        assert_eq!(styles.default_size(), 11.0);
    }

    #[test]
    fn each_part_is_set_and_taken_back_alone() {
        let on = every();
        let plain = Wanted::default();
        let cases = [
            (
                Wanted {
                    underline: on.underline,
                    ..plain
                },
                Wanted {
                    underline: Some(false),
                    ..plain
                },
            ),
            (
                Wanted {
                    strikethrough: on.strikethrough,
                    ..plain
                },
                Wanted {
                    strikethrough: Some(false),
                    ..plain
                },
            ),
            (
                Wanted {
                    half_points: on.half_points,
                    ..plain
                },
                Wanted {
                    half_points: Some(22),
                    ..plain
                },
            ),
            (
                Wanted {
                    color: on.color,
                    ..plain
                },
                Wanted {
                    color: Some(Paint::None),
                    ..plain
                },
            ),
            (
                Wanted {
                    fill: on.fill,
                    ..plain
                },
                Wanted {
                    fill: Some(Paint::None),
                    ..plain
                },
            ),
            (
                Wanted {
                    align: on.align,
                    ..plain
                },
                Wanted {
                    align: Some(AlignChoice::Auto),
                    ..plain
                },
            ),
            (
                Wanted {
                    vertical: on.vertical,
                    ..plain
                },
                Wanted {
                    vertical: Some(VerticalAlign::Bottom),
                    ..plain
                },
            ),
            (
                Wanted {
                    wrap: on.wrap,
                    ..plain
                },
                Wanted {
                    wrap: Some(false),
                    ..plain
                },
            ),
        ];
        for (set, unset) in cases {
            let mut styles = styles();
            let before = look(&styles, 3);
            let expected = Look {
                underline: set.underline.is_some(),
                strikethrough: set.strikethrough.is_some(),
                size: set.half_points.map(|_| 14.5),
                color: set.color.and_then(Paint::shown),
                fill: set.fill.and_then(Paint::shown),
                align: set.align.map(|_| Align::Right),
                vertical: set.vertical.unwrap_or_default(),
                wrap: set.wrap.is_some(),
                ..before.clone()
            };
            let new = styles.variant(3, set).unwrap();
            let back = styles.variant(new, unset).unwrap();
            for styles in [&styles, &reread(&styles)] {
                assert_eq!(look(styles, new), expected, "{set:?}");
                assert_eq!(look(styles, back), before, "{unset:?}");
            }
            assert_eq!(styles.variant(3, unset).unwrap(), 3, "it was so already");
        }
    }

    #[test]
    fn a_font_keeps_its_other_parts_in_the_order_excel_wants() {
        let mut styles = styles_with(
            "<font><name val=\"Arial\"/><family val=\"2\"/><u val=\"double\"/><shadow/>\
             <color theme=\"4\" tint=\"0.5\"/><sz val=\"10\"/><scheme val=\"minor\"/></font>",
            "<fills/>",
            "<xf fontId=\"1\"/>",
        );
        styles.variant(1, every()).unwrap();
        assert_eq!(
            styles.fonts.last().unwrap().raw,
            "<font><b/><i/><strike/><shadow/><u val=\"double\"/><sz val=\"14.5\"/>\
             <color rgb=\"FF0000FF\"/><name val=\"Arial\"/><family val=\"2\"/>\
             <scheme val=\"minor\"/></font>"
        );
    }

    #[test]
    fn a_look_keeps_its_border_format_turn_and_protection() {
        let mut styles = styles_with(
            "",
            "<fills count=\"2\"><fill/><fill/></fills>",
            "<xf numFmtId=\"4\" fontId=\"0\" fillId=\"0\" borderId=\"7\" xfId=\"0\">\
             <alignment horizontal=\"left\" textRotation=\"90\" indent=\"2\"/>\
             <protection locked=\"0\"/></xf>",
        );
        let center = Wanted {
            align: Some(AlignChoice::Center),
            fill: Some(Paint::Rgb(0xff0000)),
            ..Wanted::default()
        };
        styles.variant(1, center).unwrap();
        assert_eq!(
            styles.looks.last().unwrap().raw,
            "<xf numFmtId=\"4\" fontId=\"0\" fillId=\"2\" borderId=\"7\" xfId=\"0\" \
             applyFill=\"1\" applyAlignment=\"1\"><alignment horizontal=\"center\" \
             textRotation=\"90\"/><protection locked=\"0\"/></xf>"
        );
    }

    #[test]
    fn automatic_alignment_takes_one_the_app_does_not_know() {
        let mut styles = styles_with(
            "",
            "<fills/>",
            "<xf fontId=\"0\"><alignment horizontal=\"justify\" vertical=\"top\"/></xf>",
        );
        let auto = Wanted {
            align: Some(AlignChoice::Auto),
            ..Wanted::default()
        };
        let new = styles.variant(1, auto).unwrap();
        assert_ne!(new, 1);
        assert!(styles.looks[new]
            .raw
            .contains("<alignment vertical=\"top\"/>"));
    }

    #[test]
    fn a_fill_never_takes_the_two_places_excel_keeps_for_itself() {
        let yellow = Wanted {
            fill: Some(Paint::Rgb(0xffff00)),
            ..Wanted::default()
        };
        let one = "<fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills>";
        for fills in ["", "<fills/>", "<fills count=\"0\"></fills>", one] {
            let mut styles = styles_with("", fills, "");
            let new = styles.variant(0, yellow).unwrap();
            let xml = styles.added_to().unwrap().unwrap();
            assert!(xml.contains("</fonts><fills count=\"3\"><fill>"), "{xml}");
            assert!(xml.contains("</fills><borders"), "{xml}");
            let read = reread(&styles);
            assert_eq!(read.looks[new].fill, 2);
            assert_eq!(look(&read, new).fill.as_deref(), Some("#ffff00"));
        }
    }

    #[test]
    fn a_gradient_goes_with_the_fill() {
        let mut styles = styles_with(
            "",
            "<fills count=\"3\"><fill><patternFill patternType=\"none\"/></fill>\
             <fill><patternFill patternType=\"gray125\"/></fill><fill><gradientFill/></fill></fills>",
            "<xf fontId=\"0\" fillId=\"2\"/>",
        );
        let none = Wanted {
            fill: Some(Paint::None),
            ..Wanted::default()
        };
        let new = styles.variant(1, none).unwrap();
        assert_eq!(styles.looks[new].fill, 0);
        assert_eq!(styles.fills.len(), 3);
    }

    #[test]
    fn many_cells_changed_alike_share_what_is_added() {
        let mut styles = styles();
        let [fonts, fills, _, looks, _] = styles.known;
        let new = styles.variant(0, every()).unwrap();
        for _ in 0..3 {
            assert_eq!(styles.variant(0, every()).unwrap(), new);
        }
        assert_eq!(styles.variant(new, every()).unwrap(), new);
        let count = (styles.fonts.len(), styles.fills.len(), styles.looks.len());
        assert_eq!(count, (fonts + 1, fills + 1, looks + 1));
    }

    /// A workbook whose look 1 has the border `raw`, and the number of borders before it.
    fn bordered(raw: &str) -> Styles {
        let xml = format!(
            "<styleSheet xmlns=\"{NAMESPACE}\"><fonts count=\"1\"><font/></fonts><borders count=\"2\">\
             <border/>{raw}</borders><cellXfs count=\"2\"><xf/><xf borderId=\"1\"/></cellXfs>\
             </styleSheet>"
        );
        Styles::read(Some(xml), &theme_colors(&test_files::theme())).unwrap()
    }

    fn line(width: LineWidth, color: Option<&str>) -> Option<Line> {
        let color = color.map(str::to_string);
        Some(Line { width, color })
    }

    #[test]
    fn every_kind_of_line_is_read_as_its_nearest_width() {
        use LineWidth::{Medium, Thick, Thin};
        for (style, width) in [
            ("hair", Thin),
            ("thin", Thin),
            ("dotted", Thin),
            ("dashed", Thin),
            ("dashDot", Thin),
            ("dashDotDot", Thin),
            ("medium", Medium),
            ("mediumDashed", Medium),
            ("mediumDashDot", Medium),
            ("mediumDashDotDot", Medium),
            ("slantDashDot", Medium),
            ("double", Thick),
            ("thick", Thick),
        ] {
            let styles = bordered(&format!(
                "<border><left style=\"{style}\"><color theme=\"4\"/></left><right/>\
                 <top style=\"none\"/><bottom style=\"{style}\"><color indexed=\"64\"/></bottom></border>"
            ));
            let expected = Borders {
                left: line(width, Some("#4472c4")),
                bottom: line(width, None),
                ..Borders::default()
            };
            assert_eq!(look(&styles, 1).borders, expected, "{style}");
        }
    }

    #[test]
    fn each_side_is_set_and_taken_back_alone() {
        let side = |at: usize, choice| {
            let mut change = BorderChange::default();
            let sides = [
                &mut change.left,
                &mut change.right,
                &mut change.top,
                &mut change.bottom,
            ];
            *sides.into_iter().nth(at).unwrap() = Some(choice);
            Wanted {
                borders: Some(change),
                ..Wanted::default()
            }
        };
        for at in 0..4 {
            for (choice, width) in [
                (LineChoice::Thin, LineWidth::Thin),
                (LineChoice::Thick, LineWidth::Thick),
            ] {
                let mut styles = styles();
                let before = look(&styles, 1);
                let new = styles.variant(1, side(at, choice)).unwrap();
                let back = styles.variant(new, side(at, LineChoice::None)).unwrap();
                let mut lines = [None, None, None, None];
                lines[at] = line(width, None);
                let [left, right, top, bottom] = lines;
                let borders = Borders {
                    left,
                    right,
                    top,
                    bottom,
                };
                let expected = Look {
                    borders,
                    ..before.clone()
                };
                for styles in [&styles, &reread(&styles)] {
                    assert_eq!(look(styles, new), expected);
                    assert_eq!(look(styles, back), before);
                }
                assert_eq!(styles.variant(1, side(at, LineChoice::None)).unwrap(), 1);
            }
        }
    }

    #[test]
    fn a_border_keeps_what_isnt_asked_for() {
        let mut styles = bordered(
            "<border diagonalUp=\"1\"><left style=\"dashed\"><color rgb=\"FFFF0000\"/></left>\
             <right style=\"medium\"><color rgb=\"FF00FF00\"/></right><top/>\
             <bottom style=\"double\"/><diagonal style=\"thin\"/></border>",
        );
        let change = BorderChange {
            left: Some(LineChoice::Thin),
            right: Some(LineChoice::Thick),
            top: Some(LineChoice::Thin),
            bottom: None,
        };
        let wanted = Wanted {
            borders: Some(change),
            ..Wanted::default()
        };
        let new = styles.variant(1, wanted).unwrap();
        assert_eq!(styles.variant(1, wanted).unwrap(), new);
        assert_eq!(styles.variant(new, wanted).unwrap(), new);
        assert_eq!(styles.borders.len(), 3);
        assert_eq!(
            styles.borders[2].raw,
            "<border diagonalUp=\"1\"><left style=\"dashed\"><color rgb=\"FFFF0000\"/></left>\
             <right style=\"thick\"><color rgb=\"FF00FF00\"/></right>\
             <top style=\"thin\"><color auto=\"1\"/></top><bottom style=\"double\"/>\
             <diagonal style=\"thin\"/></border>"
        );
        assert_eq!(
            styles.looks[new].raw,
            "<xf borderId=\"2\" applyBorder=\"1\"/>"
        );
    }

    #[test]
    fn a_file_without_borders_gets_an_empty_first_one() {
        let bottom = Wanted {
            borders: Some(BorderChange {
                bottom: Some(LineChoice::Thin),
                ..BorderChange::default()
            }),
            ..Wanted::default()
        };
        for borders in ["", "<borders/>", "<borders count=\"0\"></borders>"] {
            let xml = format!(
                "<styleSheet><fonts><font/></fonts><fills><fill/></fills>{borders}<cellXfs><xf/>\
                 </cellXfs></styleSheet>"
            );
            let mut styles = Styles::read(Some(xml), &[]).unwrap();
            let new = styles.variant(0, bottom).unwrap();
            let xml = styles.added_to().unwrap().unwrap();
            assert!(
                xml.contains("</fills><borders count=\"2\"><border/><border><bottom"),
                "{xml}"
            );
            assert!(xml.contains("</borders><cellXfs"), "{xml}");
            let read = reread(&styles);
            assert!(look(&read, 0).borders.is_none());
            assert_eq!(look(&read, new).borders.bottom, line(LineWidth::Thin, None));
        }
    }

    #[test]
    fn a_workbook_without_styles_gets_them() {
        let mut styles = Styles::read(None, &[]).unwrap();
        let bold = Wanted {
            bold: Some(true),
            ..Wanted::default()
        };
        let new = styles.variant(0, bold).unwrap();
        let read = Styles::read(styles.added_to().unwrap(), &[]).unwrap();
        assert!(look(&read, new).bold);
    }
}

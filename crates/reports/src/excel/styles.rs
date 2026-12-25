//! How cells look: `styles.xml`, read, and added to when a cell gets a look no other has.

use std::collections::HashMap;

use super::{
    model::{Align, FormatKind, Look},
    shown::{Format, Language},
    NAMESPACE,
};
use crate::office::{
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

/// Excel's own limit for the looks of a workbook.
const MAX_LOOKS: usize = 65_490;

struct Font {
    bold: bool,
    italic: bool,
    color: Option<String>,
    raw: String,
}

struct CellLook {
    font: usize,
    fill: usize,
    format: u32,
    align: Option<Align>,
    raw: String,
}

pub struct Styles {
    /// `None` while the workbook has no such part.
    xml: Option<String>,
    fonts: Vec<Font>,
    fills: Vec<Option<String>>,
    codes: HashMap<u32, String>,
    looks: Vec<CellLook>,
    /// How many of `fonts` and `looks` the file has.
    known: (usize, usize),
}

/// What a cell is to look like; the rest stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Wanted {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub format: Option<u32>,
}

impl Styles {
    /// `theme` are the workbook's theme colours, as [`theme_colors`] reads them.
    pub fn read(xml: Option<String>, theme: &[String]) -> Result<Styles, OfficeError> {
        let mut styles = Styles {
            xml: None,
            fonts: Vec::new(),
            fills: Vec::new(),
            codes: HashMap::new(),
            looks: Vec::new(),
            known: (0, 0),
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
        for font in list("fonts", "font") {
            let color = tree.child(&font, "color");
            // The theme's first two are the plain text and page, which the app has its own of.
            let is_plain = color.is_some_and(|color| {
                tree.attribute(color, "theme").as_deref() == Some("1")
                    && tree.attribute(color, "tint").is_none()
            });
            styles.fonts.push(Font {
                bold: is_on(&tree, &font, "b"),
                italic: is_on(&tree, &font, "i"),
                color: color
                    .filter(|_| !is_plain)
                    .and_then(|color| color_of(&tree, color, theme)),
                raw: tree.raw(&font).to_string(),
            });
        }
        for fill in list("fills", "fill") {
            let pattern = tree.child(&fill, "patternFill").filter(|pattern| {
                tree.attribute(pattern, "patternType").as_deref() == Some("solid")
            });
            let color = pattern.and_then(|pattern| tree.child(pattern, "fgColor"));
            styles
                .fills
                .push(color.and_then(|color| color_of(&tree, color, theme)));
        }
        for look in list("cellXfs", "xf") {
            let number = |name| -> u32 {
                let text = tree.attribute(&look, name);
                text.and_then(|text| text.parse().ok()).unwrap_or(0)
            };
            let alignment = tree.child(&look, "alignment");
            let align = alignment.and_then(|align| tree.attribute(align, "horizontal"));
            styles.looks.push(CellLook {
                font: number("fontId") as usize,
                fill: number("fillId") as usize,
                format: number("numFmtId"),
                align: match align.as_deref() {
                    Some("left") => Some(Align::Left),
                    Some("center" | "centerContinuous") => Some(Align::Center),
                    Some("right") => Some(Align::Right),
                    _ => None,
                },
                raw: tree.raw(&look).to_string(),
            });
        }
        styles.known = (styles.fonts.len(), styles.looks.len());
        styles.xml = Some(source);
        Ok(styles)
    }

    pub fn format(&self, look: usize, language: Language, from_1904: bool) -> Format {
        let id = self.looks.get(look).map_or(0, |look| look.format);
        let code = self.codes.get(&id).map(String::as_str);
        Format::new(id, code, language, from_1904)
    }

    pub fn look(&self, look: usize, format: &Format) -> Look {
        let Some(look) = self.looks.get(look) else {
            return Look::default();
        };
        let font = self.fonts.get(look.font);
        Look {
            bold: font.is_some_and(|font| font.bold),
            italic: font.is_some_and(|font| font.italic),
            color: font.and_then(|font| font.color.clone()),
            fill: self.fills.get(look.fill).cloned().flatten(),
            align: look.align,
            format: if format.is_text {
                FormatKind::Text
            } else if format.is_date {
                FormatKind::Date
            } else if format.is_percent {
                FormatKind::Percent
            } else {
                FormatKind::Number
            },
        }
    }

    /// Whether the look `look` is bold and whether it is italic.
    pub fn emphasis(&self, look: usize) -> (bool, bool) {
        let font = self
            .looks
            .get(look)
            .and_then(|look| self.fonts.get(look.font));
        font.map_or((false, false), |font| (font.bold, font.italic))
    }

    /// The number of a look that is as `base` but for what is `wanted`, added when there is none.
    /// No look the file has is changed: other cells have it too.
    pub fn variant(&mut self, base: usize, wanted: Wanted) -> Result<usize, OfficeError> {
        let (bold, italic) = self.emphasis(base);
        let (to_bold, to_italic) = (wanted.bold.unwrap_or(bold), wanted.italic.unwrap_or(italic));
        let old = self.looks.get(base).or(self.looks.first());
        let old = old.ok_or(OfficeError::Unreadable)?;
        let (mut font, fill, format, align, mut raw) =
            (old.font, old.fill, old.format, old.align, old.raw.clone());
        if (to_bold, to_italic) != (bold, italic) {
            font = self.font_like(font, to_bold, to_italic)?;
            raw = with_start(&raw, &[("fontId", &font.to_string()), ("applyFont", "1")])?;
        }
        let new_format = wanted.format.unwrap_or(format);
        if new_format != format {
            raw = with_start(
                &raw,
                &[
                    ("numFmtId", &new_format.to_string()),
                    ("applyNumberFormat", "1"),
                ],
            )?;
        }
        if let Some(same) = self.looks.iter().position(|look| look.raw == raw) {
            // The one asked for, when it is as wanted already.
            return Ok(
                if self.looks.get(base).is_some_and(|look| look.raw == raw) {
                    base
                } else {
                    same
                },
            );
        }
        if self.looks.len() >= MAX_LOOKS {
            return Err(OfficeError::TooLarge);
        }
        self.looks.push(CellLook {
            font,
            fill,
            format: new_format,
            align,
            raw,
        });
        Ok(self.looks.len() - 1)
    }

    fn font_like(&mut self, font: usize, bold: bool, italic: bool) -> Result<usize, OfficeError> {
        let old = self.fonts.get(font).ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&old.raw)?;
        let rest: String = tree
            .root
            .children
            .iter()
            .filter(|child| !matches!(tree.name(child), "b" | "i"))
            .map(|child| tree.raw(child))
            .collect();
        let raw = format!(
            "<font>{}{}{rest}</font>",
            if bold { "<b/>" } else { "" },
            if italic { "<i/>" } else { "" }
        );
        if let Some(same) = self.fonts.iter().position(|font| font.raw == raw) {
            return Ok(same);
        }
        let color = old.color.clone();
        self.fonts.push(Font {
            bold,
            italic,
            color,
            raw,
        });
        Ok(self.fonts.len() - 1)
    }

    /// The part with what was added; `None` when nothing was.
    pub fn added_to(&self) -> Result<Option<String>, OfficeError> {
        let (fonts, looks) = self.known;
        let Some(xml) = self
            .xml
            .as_ref()
            .filter(|_| self.fonts.len() > fonts || self.looks.len() > looks)
        else {
            return Ok(None);
        };
        let new_fonts: String = self.fonts[fonts..].iter().map(|f| f.raw.as_str()).collect();
        let new_looks: String = self.looks[looks..].iter().map(|l| l.raw.as_str()).collect();
        let xml = with_items(xml, "fonts", &new_fonts, self.fonts.len())?;
        with_items(&xml, "cellXfs", &new_looks, self.looks.len()).map(Some)
    }
}

/// `xml` with `items` at the end of its list `list`, which then holds `count`.
fn with_items(xml: &str, list: &str, items: &str, count: usize) -> Result<String, OfficeError> {
    if items.is_empty() {
        return Ok(xml.to_string());
    }
    let tree = Tree::parse(xml)?;
    let element = tree
        .child(&tree.root, list)
        .filter(|element| !element.inner.is_empty())
        .ok_or(OfficeError::Unreadable)?;
    let start = with_attribute(tree.start_tag(element), "count", Some(&count.to_string()))?;
    Ok(format!(
        "{}{start}{}{items}{}",
        &xml[..element.range.start],
        &xml[element.inner.clone()],
        &xml[element.inner.end..]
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
            Some("0" | "false")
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
        assert_eq!(look(&styles, 99), Look::default());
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

    #[test]
    fn a_workbook_without_styles_gets_them() {
        let mut styles = Styles::read(None, &[]).unwrap();
        let bold = Wanted {
            bold: Some(true),
            ..Wanted::default()
        };
        let new = styles.variant(0, bold).unwrap();
        let read = Styles::read(styles.added_to().unwrap(), &[]).unwrap();
        assert_eq!(read.emphasis(new), (true, false));
    }
}

//! How a run looks (`w:rPr`): what of it the app edits, and that put in without touching the rest.

use super::styles::Looks;
use crate::office::{
    text::{Paint, TextLook},
    theme::ThemeFonts,
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

/// Half points Word takes as a size.
pub const SIZES: std::ops::RangeInclusive<u16> = 2..=3276;

/// Longer than any font's name; Word itself offers up to 31 characters, but files have more.
const MAX_FONT_NAME: usize = 255;

/// The order in which Word reads a run's properties; it takes a file with another for damaged.
const ORDER: [&str; 39] = [
    "w:rStyle",
    "w:rFonts",
    "w:b",
    "w:bCs",
    "w:i",
    "w:iCs",
    "w:caps",
    "w:smallCaps",
    "w:strike",
    "w:dstrike",
    "w:outline",
    "w:shadow",
    "w:emboss",
    "w:imprint",
    "w:noProof",
    "w:snapToGrid",
    "w:vanish",
    "w:webHidden",
    "w:color",
    "w:spacing",
    "w:w",
    "w:kern",
    "w:position",
    "w:sz",
    "w:szCs",
    "w:highlight",
    "w:u",
    "w:effect",
    "w:bdr",
    "w:shd",
    "w:fitText",
    "w:vertAlign",
    "w:rtl",
    "w:cs",
    "w:em",
    "w:lang",
    "w:eastAsianLayout",
    "w:specVanish",
    "w:oMath",
];

/// The colours Word's highlighter has; any other background is a shading.
const HIGHLIGHTS: [(&str, u32); 16] = [
    ("yellow", 0xffff00),
    ("green", 0x00ff00),
    ("cyan", 0x00ffff),
    ("magenta", 0xff00ff),
    ("blue", 0x0000ff),
    ("red", 0xff0000),
    ("darkBlue", 0x000080),
    ("darkCyan", 0x008080),
    ("darkGreen", 0x008000),
    ("darkMagenta", 0x800080),
    ("darkRed", 0x800000),
    ("darkYellow", 0x808000),
    ("darkGray", 0x808080),
    ("lightGray", 0xc0c0c0),
    ("black", 0x000000),
    ("white", 0xffffff),
];

pub fn is_font_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= MAX_FONT_NAME
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
}

/// What `properties` themselves say, their character style left out.
pub fn read(tree: &Tree, properties: &Element, fonts: &ThemeFonts) -> TextLook {
    let switch = |name| {
        tree.child(properties, name)
            .map(|_| tree.is_on(properties, name))
    };
    let strikes = [switch("w:strike"), switch("w:dstrike")];
    let color = tree
        .value_of(properties, "w:color")
        .and_then(|value| match value.as_str() {
            "auto" => Some(Paint::None),
            hex => Paint::of_hex(hex),
        });
    let size = tree.value_of(properties, "w:sz");
    TextLook {
        bold: switch("w:b"),
        italic: switch("w:i"),
        underline: switch("w:u"),
        strikethrough: strikes.into_iter().flatten().reduce(|one, two| one || two),
        color,
        highlight: highlight(tree, properties),
        font: tree
            .child(properties, "w:rFonts")
            .and_then(|element| font(tree, element, fonts))
            .filter(|name| is_font_name(name)),
        half_points: size
            .and_then(|size| size.parse().ok())
            .filter(|size| SIZES.contains(size)),
    }
}

fn highlight(tree: &Tree, properties: &Element) -> Option<Paint> {
    let named = tree.value_of(properties, "w:highlight");
    let highlighted = named.as_deref().and_then(|name| {
        let (_, value) = HIGHLIGHTS.iter().find(|(known, _)| *known == name)?;
        Some(Paint::Rgb(*value))
    });
    let shading = tree.child(properties, "w:shd");
    let shaded = shading
        .and_then(|shading| tree.attribute(shading, "w:fill"))
        .and_then(|fill| Paint::of_hex(&fill));
    let is_said = named.is_some() || shading.is_some();
    highlighted.or(shaded).or(is_said.then_some(Paint::None))
}

fn font(tree: &Tree, element: &Element, fonts: &ThemeFonts) -> Option<String> {
    let of_theme =
        tree.attribute(element, "w:asciiTheme")
            .and_then(|role| match role.starts_with("major") {
                true => fonts.headings.clone(),
                false => fonts.text.clone(),
            });
    of_theme
        .or_else(|| tree.attribute(element, "w:ascii"))
        .or_else(|| tree.attribute(element, "w:hAnsi"))
}

/// The run properties `look`, made to look as `wanted`. Unless `is_whole`, that says no more than
/// whether they are bold and italic.
pub fn dressed(
    look: Option<&str>,
    wanted: &TextLook,
    is_whole: bool,
    looks: &Looks,
) -> Result<String, OfficeError> {
    let tree = Tree::parse(look.unwrap_or("<w:rPr></w:rPr>"))?;
    let direct = read(&tree, &tree.root, &looks.fonts);
    let of_style = looks.of_characters(&tree, &tree.root);
    let is = direct.clone().over(&of_style);
    let wanted = match is_whole {
        true => wanted.clone(),
        false => TextLook {
            bold: emphasis(is.bold, wanted.is_bold(), of_style.bold),
            italic: emphasis(is.italic, wanted.is_italic(), of_style.italic),
            ..is.clone()
        },
    };
    let mut parts = Parts(
        tree.root
            .children
            .iter()
            .map(|child| (tree.name(child).to_string(), tree.raw(child).to_string()))
            .collect(),
    );
    // Nothing takes one look out of a character style: it goes, and its other looks are written out.
    let leaves_style = wanted.clone().over(&of_style) != wanted;
    if leaves_style {
        parts.remove(&["w:rStyle"]);
    }
    let from = if leaves_style { &direct } else { &is };

    for (name, complex, wanted, from) in [
        ("w:b", "w:bCs", wanted.bold, from.bold),
        ("w:i", "w:iCs", wanted.italic, from.italic),
    ] {
        if wanted != from {
            parts.remove(&[name, complex]);
            if let Some(on) = wanted {
                parts.put(name, switch(name, on));
                parts.put(complex, switch(complex, on));
            }
        }
    }
    if wanted.underline != from.underline {
        parts.remove(&["w:u"]);
        if let Some(on) = wanted.underline {
            let kind = if on { "single" } else { "none" };
            parts.put("w:u", format!("<w:u w:val=\"{kind}\"/>"));
        }
    }
    if wanted.strikethrough != from.strikethrough {
        parts.remove(&["w:strike", "w:dstrike"]);
        if let Some(on) = wanted.strikethrough {
            parts.put("w:strike", switch("w:strike", on));
        }
    }
    if wanted.color != from.color {
        parts.remove(&["w:color"]);
        if let Some(paint) = wanted.color {
            let value = hex(paint);
            parts.put("w:color", format!("<w:color w:val=\"{value}\"/>"));
        }
    }
    if wanted.highlight != from.highlight {
        parts.remove(&["w:highlight", "w:shd"]);
        if let Some(paint) = wanted.highlight {
            let named = HIGHLIGHTS
                .iter()
                .find(|(_, value)| paint == Paint::Rgb(*value))
                .map(|(name, _)| *name)
                .or((paint == Paint::None).then_some("none"));
            if let Some(name) = named {
                parts.put("w:highlight", format!("<w:highlight w:val=\"{name}\"/>"));
            }
            // A style's shading would show through no highlight.
            if named.is_none() || paint == Paint::None {
                let fill = hex(paint);
                parts.put(
                    "w:shd",
                    format!("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill}\"/>"),
                );
            }
        }
    }
    if wanted.font != from.font {
        let old = tree.child(&tree.root, "w:rFonts");
        let mut tag = old
            .map_or("<w:rFonts/>", |old| tree.start_tag(old))
            .to_string();
        // The theme's font would win over the one named.
        for name in ["w:asciiTheme", "w:hAnsiTheme", "w:cstheme"] {
            tag = with_attribute(&tag, name, None)?;
        }
        for name in ["w:ascii", "w:hAnsi", "w:cs"] {
            tag = with_attribute(&tag, name, wanted.font.as_deref())?;
        }
        parts.remove(&["w:rFonts"]);
        if tag.contains('=') {
            let tag = tag.trim_end_matches('>').trim_end_matches('/');
            parts.put("w:rFonts", format!("{tag}/>"));
        }
    }
    if wanted.half_points != from.half_points {
        parts.remove(&["w:sz", "w:szCs"]);
        if let Some(size) = wanted.half_points {
            for name in ["w:sz", "w:szCs"] {
                parts.put(name, format!("<{name} w:val=\"{size}\"/>"));
            }
        }
    }
    if parts.0.is_empty() {
        return Ok(String::new());
    }
    let inner: String = parts.0.into_iter().map(|(_, xml)| xml).collect();
    Ok(format!("<w:rPr>{inner}</w:rPr>"))
}

/// What to say of a switch that `is` so and is wanted `on` or off.
fn emphasis(is: Option<bool>, on: bool, of_style: Option<bool>) -> Option<bool> {
    match on {
        _ if (is == Some(true)) == on => is,
        true => Some(true),
        false => (of_style == Some(true)).then_some(false),
    }
}

fn switch(name: &str, on: bool) -> String {
    match on {
        true => format!("<{name}/>"),
        false => format!("<{name} w:val=\"0\"/>"),
    }
}

fn hex(paint: Paint) -> String {
    match paint {
        Paint::None => "auto".to_string(),
        Paint::Rgb(value) => format!("{value:06X}"),
    }
}

/// Properties by name, in Word's order.
struct Parts(Vec<(String, String)>);

impl Parts {
    fn remove(&mut self, names: &[&str]) {
        self.0.retain(|(name, _)| !names.contains(&name.as_str()));
    }

    fn put(&mut self, name: &str, xml: String) {
        let place = ORDER.iter().position(|known| *known == name);
        let before = &ORDER[..place.unwrap_or(ORDER.len())];
        crate::office::text::insert_after(&mut self.0, before, (name.to_string(), xml));
    }
}

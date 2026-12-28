//! How text looks, as far as each place says: the run, its box, the layout's, the master's.

use super::{
    color::{share, Palette},
    model::{Align, MAX_LEVEL},
};
use crate::office::xml::{Element, Tree};

/// Lengths in the files, in one point.
const PER_POINT: f64 = 12_700.0;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunLook {
    pub size: Option<f64>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub underline: Option<bool>,
    pub color: Option<u32>,
    pub font: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Space {
    Points(f64),
    /// Of the text's size.
    Part(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Bullet {
    None,
    Sign(String),
    Number { kind: String, start: i64 },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParagraphLook {
    pub align: Option<Align>,
    pub margin: Option<f64>,
    pub indent: Option<f64>,
    pub before: Option<Space>,
    pub line: Option<f64>,
    pub bullet: Option<Bullet>,
    pub run: RunLook,
}

/// The look of each level of paragraphs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Levels(pub [ParagraphLook; MAX_LEVEL as usize + 1]);

impl RunLook {
    /// What `properties` say, an `a:rPr` or any of its kind.
    pub fn read(tree: &Tree, properties: &Element, palette: &Palette) -> RunLook {
        let fill = tree.child(properties, "a:solidFill");
        let is_link = tree.child(properties, "a:hlinkClick").is_some();
        let font = tree
            .child(properties, "a:latin")
            .and_then(|latin| tree.attribute(latin, "typeface"))
            .and_then(|font| match font.as_str() {
                "+mj-lt" => palette.fonts.headings.clone(),
                "+mn-lt" => palette.fonts.text.clone(),
                _ => Some(font),
            });
        RunLook {
            size: number(tree, properties, "sz").map(|size| size / 100.0),
            bold: switch(tree, properties, "b"),
            italic: switch(tree, properties, "i"),
            underline: match is_link {
                true => Some(true),
                false => tree.attribute(properties, "u").map(|line| line != "none"),
            },
            color: match is_link {
                true => palette.named("hlink"),
                false => fill.and_then(|fill| palette.color_in(tree, fill)),
            },
            font,
        }
    }

    /// It, and what `under` says where it says nothing.
    pub fn over(&self, under: &RunLook) -> RunLook {
        RunLook {
            size: self.size.or(under.size),
            bold: self.bold.or(under.bold),
            italic: self.italic.or(under.italic),
            underline: self.underline.or(under.underline),
            color: self.color.or(under.color),
            font: self.font.clone().or_else(|| under.font.clone()),
        }
    }
}

impl ParagraphLook {
    /// What `properties` say, an `a:pPr` or an `a:lvl1pPr`.
    pub fn read(tree: &Tree, properties: &Element, palette: &Palette) -> ParagraphLook {
        let spacing = |name| tree.child(properties, name)?.children.first();
        let space = |space| {
            let value = tree.attribute(space, "val")?;
            match tree.name(space) {
                "a:spcPts" => value
                    .parse()
                    .ok()
                    .map(|pts: f64| Space::Points(pts / 100.0)),
                _ => share(&value).map(Space::Part),
            }
        };
        let length = |name| number(tree, properties, name).map(|length| length / PER_POINT);
        ParagraphLook {
            align: tree
                .attribute(properties, "algn")
                .map(|align| match align.as_str() {
                    "ctr" => Align::Center,
                    "r" => Align::Right,
                    "just" | "dist" => Align::Justify,
                    _ => Align::Left,
                }),
            margin: length("marL"),
            indent: length("indent"),
            before: spacing("a:spcBef").and_then(space),
            line: spacing("a:lnSpc")
                .and_then(space)
                .and_then(|line| match line {
                    Space::Part(part) => Some(part.clamp(0.1, 10.0)),
                    Space::Points(_) => None,
                }),
            bullet: bullet(tree, properties),
            run: tree
                .child(properties, "a:defRPr")
                .map(|run| RunLook::read(tree, run, palette))
                .unwrap_or_default(),
        }
    }

    pub fn over(&self, under: &ParagraphLook) -> ParagraphLook {
        ParagraphLook {
            align: self.align.or(under.align),
            margin: self.margin.or(under.margin),
            indent: self.indent.or(under.indent),
            before: self.before.or(under.before),
            line: self.line.or(under.line),
            bullet: self.bullet.clone().or_else(|| under.bullet.clone()),
            run: self.run.over(&under.run),
        }
    }
}

impl Levels {
    /// What `list` says, an `a:lstStyle` or any of its kind.
    pub fn read(tree: &Tree, list: &Element, palette: &Palette) -> Levels {
        let all = tree
            .child(list, "a:defPPr")
            .map(|all| ParagraphLook::read(tree, all, palette))
            .unwrap_or_default();
        Levels(std::array::from_fn(|level| {
            let name = format!("a:lvl{}pPr", level + 1);
            match tree.child(list, &name) {
                Some(own) => ParagraphLook::read(tree, own, palette).over(&all),
                None => all.clone(),
            }
        }))
    }

    pub fn over(&self, under: &Levels) -> Levels {
        Levels(std::array::from_fn(|level| {
            self.0[level].over(&under.0[level])
        }))
    }

    /// Every level in the colour `color`.
    pub fn colored(color: Option<u32>) -> Levels {
        let mut levels = Levels::default();
        for level in &mut levels.0 {
            level.run.color = color;
        }
        levels
    }

    /// Whether each level is bold and italic unless a run says otherwise.
    pub fn emphasis(&self) -> [(bool, bool); MAX_LEVEL as usize + 1] {
        std::array::from_fn(|level| {
            let run = &self.0[level].run;
            (run.bold.unwrap_or(false), run.italic.unwrap_or(false))
        })
    }
}

fn bullet(tree: &Tree, properties: &Element) -> Option<Bullet> {
    if tree.child(properties, "a:buNone").is_some() {
        return Some(Bullet::None);
    }
    if let Some(number) = tree.child(properties, "a:buAutoNum") {
        return Some(Bullet::Number {
            kind: tree.attribute(number, "type").unwrap_or_default(),
            start: tree
                .attribute(number, "startAt")
                .and_then(|start| start.parse().ok())
                .filter(|start| (1..=32_767).contains(start))
                .unwrap_or(1),
        });
    }
    if tree.child(properties, "a:buBlip").is_some() {
        return Some(Bullet::Sign("•".to_string()));
    }
    let sign = tree.attribute(tree.child(properties, "a:buChar")?, "char")?;
    let font = tree
        .child(properties, "a:buFont")
        .and_then(|font| tree.attribute(font, "typeface"))
        .unwrap_or_default();
    Some(Bullet::Sign(readable_sign(&sign, &font)))
}

/// `sign` of a symbol font as a character other fonts have.
fn readable_sign(sign: &str, font: &str) -> String {
    let first = sign.chars().next().unwrap_or('•');
    let is_symbol = font.starts_with("Wingdings") || font.starts_with("Webdings");
    let is_private = ('\u{e000}'..='\u{f8ff}').contains(&first);
    if !is_symbol && !is_private {
        return first.to_string();
    }
    match char::from_u32(u32::from(first) & 0xff) {
        Some('§' | 'n') if is_symbol => "▪",
        Some('Ø') if is_symbol => "➢",
        Some('ü') if is_symbol => "✓",
        Some('q') if is_symbol => "❑",
        Some('v') if is_symbol => "❖",
        Some('à') if is_symbol => "→",
        _ => "•",
    }
    .to_string()
}

/// The number `count` as a list of `kind` writes it.
pub fn numbered(kind: &str, count: i64) -> String {
    let (digits, form) = ["Period", "ParenBoth", "ParenR", "Plain"]
        .iter()
        .find_map(|form| Some((kind.strip_suffix(form)?, *form)))
        .unwrap_or(("arabic", "Period"));
    let number = match digits {
        "alphaLc" => letters(count),
        "alphaUc" => letters(count).to_uppercase(),
        "romanLc" => roman(count),
        "romanUc" => roman(count).to_uppercase(),
        _ => count.to_string(),
    };
    match form {
        "ParenBoth" => format!("({number})"),
        "ParenR" => format!("{number})"),
        "Plain" => number,
        _ => format!("{number}."),
    }
}

/// As Office counts on after `z`: `aa`, `bb`.
fn letters(count: i64) -> String {
    let at = (count - 1).max(0);
    let letter = char::from(b'a' + (at % 26) as u8);
    std::iter::repeat_n(letter, ((at / 26) as usize + 1).min(10)).collect()
}

fn roman(count: i64) -> String {
    let mut left = count.clamp(0, 32_767);
    let mut text = String::new();
    for (value, sign) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while left >= value {
            text.push_str(sign);
            left -= value;
        }
    }
    text
}

/// The attribute `name` of `element` as a number.
pub fn number(tree: &Tree, element: &Element, name: &str) -> Option<f64> {
    let number: f64 = tree.attribute(element, name)?.parse().ok()?;
    number.is_finite().then_some(number)
}

/// The attribute `name` of `element`, a length, in points.
pub fn points(tree: &Tree, element: &Element, name: &str) -> Option<f64> {
    number(tree, element, name).map(|length| length / PER_POINT)
}

pub fn switch(tree: &Tree, element: &Element, name: &str) -> Option<bool> {
    let value = tree.attribute(element, name)?;
    Some(matches!(value.as_str(), "1" | "true" | "on"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_as_the_list_says() {
        for (kind, count, expected) in [
            ("arabicPeriod", 12, "12."),
            ("arabicParenR", 2, "2)"),
            ("alphaLcParenBoth", 27, "(aa)"),
            ("alphaUcPeriod", 2, "B."),
            ("romanUcPeriod", 14, "XIV."),
            ("romanLcPlain", 9, "ix"),
            ("somethingNew", 3, "3."),
        ] {
            assert_eq!(numbered(kind, count), expected);
        }
    }

    #[test]
    fn a_symbol_fonts_bullet_becomes_one_any_font_has() {
        for (sign, font, expected) in [
            ("•", "Arial", "•"),
            ("–", "", "–"),
            ("§", "Wingdings", "▪"),
            ("\u{f0d8}", "Wingdings", "➢"),
            ("\u{f0b7}", "Symbol", "•"),
            ("?", "Webdings", "•"),
        ] {
            assert_eq!(readable_sign(sign, font), expected);
        }
    }
}

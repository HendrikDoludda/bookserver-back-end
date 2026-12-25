//! A theme's colours and fonts, and the colours a slide makes from them.

use std::collections::HashMap;

use crate::office::xml::{Element, Tree};

/// What the colour names of a slide stand for.
#[derive(Debug, Clone, Default)]
pub struct Palette {
    /// The theme's, by their names there.
    scheme: HashMap<String, u32>,
    /// The theme's name for each of the slide's, where they differ.
    names: HashMap<String, String>,
    /// The fonts of headings and of text.
    pub fonts: (Option<String>, Option<String>),
}

pub const BLACK: u32 = 0xff00_0000;
pub const WHITE: u32 = 0xffff_ffff;

impl Palette {
    pub fn of_theme(tree: &Tree) -> Palette {
        let mut palette = Palette::default();
        let Some(elements) = tree.child(&tree.root, "a:themeElements") else {
            return palette;
        };
        let colors = tree.child(elements, "a:clrScheme");
        for color in colors.iter().flat_map(|scheme| &scheme.children) {
            let name = tree.name(color).trim_start_matches("a:");
            if let Some(argb) = color.children.first().and_then(|c| palette.value(tree, c)) {
                palette.scheme.insert(name.to_string(), argb);
            }
        }
        let font = |name| {
            let fonts = tree.child(elements, "a:fontScheme")?;
            let latin = tree.child(tree.child(fonts, name)?, "a:latin")?;
            tree.attribute(latin, "typeface")
                .filter(|font| !font.is_empty())
        };
        palette.fonts = (font("a:majorFont"), font("a:minorFont"));
        palette
    }

    /// It with the names `map` gives its colours, a `p:clrMap` or one that takes its place.
    pub fn mapped(mut self, tree: &Tree, map: &Element) -> Palette {
        for name in [
            "bg1", "tx1", "bg2", "tx2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6", "hlink", "folHlink",
        ] {
            if let Some(stands_for) = tree.attribute(map, name) {
                self.names.insert(name.to_string(), stands_for);
            }
        }
        self
    }

    pub fn named(&self, name: &str) -> Option<u32> {
        let usual = match name {
            "tx1" => "dk1",
            "bg1" => "lt1",
            "tx2" => "dk2",
            "bg2" => "lt2",
            name => name,
        };
        let name = self.names.get(name).map_or(usual, String::as_str);
        self.scheme.get(name).copied()
    }

    /// The first colour directly in `parent`, such as in an `a:solidFill`.
    pub fn color_in(&self, tree: &Tree, parent: &Element) -> Option<u32> {
        parent.children.iter().find_map(|one| self.value(tree, one))
    }

    fn value(&self, tree: &Tree, color: &Element) -> Option<u32> {
        let value = tree.attribute(color, "val");
        let base = match tree.name(color) {
            "a:srgbClr" => hex(&value?)?,
            "a:sysClr" => tree
                .attribute(color, "lastClr")
                .and_then(|last| hex(&last))
                .unwrap_or(match value?.as_str() {
                    "window" => WHITE,
                    _ => BLACK,
                }),
            "a:schemeClr" => self.named(&value?)?,
            "a:prstClr" => preset(&value?)?,
            "a:scrgbClr" => {
                let part = |name| {
                    let part = share(&tree.attribute(color, name)?)?;
                    Some((part.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u32)
                };
                BLACK | part("r")? << 16 | part("g")? << 8 | part("b")?
            }
            _ => return None,
        };
        Some(changed(tree, color, base))
    }
}

fn hex(text: &str) -> Option<u32> {
    (text.len() == 6)
        .then(|| u32::from_str_radix(text, 16).ok())
        .flatten()
        .map(|rgb| BLACK | rgb)
}

fn preset(name: &str) -> Option<u32> {
    let rgb = match name {
        "black" => 0,
        "white" => 0xff_ffff,
        "red" => 0xff_0000,
        "green" => 0x00_8000,
        "lime" => 0x00_ff00,
        "blue" => 0x00_00ff,
        "yellow" => 0xff_ff00,
        "orange" => 0xff_a500,
        "purple" => 0x80_0080,
        "gray" | "grey" => 0x80_8080,
        "ltGray" | "lightGray" => 0xd3_d3d3,
        "dkGray" | "darkGray" => 0xa9_a9a9,
        _ => return None,
    };
    Some(BLACK | rgb)
}

/// A part of one as the files write it: in thousandths of a percent, or with a `%`.
pub fn share(text: &str) -> Option<f64> {
    let part = match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok()? / 100.0,
        None => text.parse::<f64>().ok()? / 100_000.0,
    };
    part.is_finite().then_some(part)
}

/// `argb` made lighter, darker or clearer as the children of `color` say.
fn changed(tree: &Tree, color: &Element, argb: u32) -> u32 {
    let mut alpha = f64::from(argb >> 24) / 255.0;
    let mut rgb = [16, 8, 0].map(|shift| f64::from(argb >> shift & 0xff) / 255.0);
    for change in &color.children {
        let Some(by) = tree.attribute(change, "val").and_then(|by| share(&by)) else {
            continue;
        };
        let light = |change: &dyn Fn(f64) -> f64| {
            let (hue, saturation, light) = to_hsl(rgb);
            from_hsl(hue, saturation, change(light).clamp(0.0, 1.0))
        };
        rgb = match tree.name(change) {
            "a:lumMod" => light(&|light| light * by),
            "a:lumOff" => light(&|light| light + by),
            "a:shade" => rgb.map(|part| part * by),
            "a:tint" => rgb.map(|part| 1.0 - (1.0 - part) * by),
            "a:satMod" => {
                let (hue, saturation, light) = to_hsl(rgb);
                from_hsl(hue, (saturation * by).clamp(0.0, 1.0), light)
            }
            "a:alpha" => {
                alpha = by;
                rgb
            }
            _ => rgb,
        };
    }
    let byte = |part: f64| (part.clamp(0.0, 1.0) * 255.0).round() as u32;
    let [red, green, blue] = rgb.map(byte);
    byte(alpha) << 24 | red << 16 | green << 8 | blue
}

fn to_hsl([red, green, blue]: [f64; 3]) -> (f64, f64, f64) {
    let most = red.max(green).max(blue);
    let least = red.min(green).min(blue);
    let light = (most + least) / 2.0;
    let range = most - least;
    if range == 0.0 {
        return (0.0, 0.0, light);
    }
    let saturation = range / (1.0 - (2.0 * light - 1.0).abs());
    let hue = if most == red {
        ((green - blue) / range).rem_euclid(6.0)
    } else if most == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    (hue, saturation, light)
}

fn from_hsl(hue: f64, saturation: f64, light: f64) -> [f64; 3] {
    let range = (1.0 - (2.0 * light - 1.0).abs()) * saturation;
    let middle = range * (1.0 - (hue % 2.0 - 1.0).abs());
    let least = light - range / 2.0;
    let rgb = match hue as u8 {
        0 => [range, middle, 0.0],
        1 => [middle, range, 0.0],
        2 => [0.0, range, middle],
        3 => [0.0, middle, range],
        4 => [middle, 0.0, range],
        _ => [range, 0.0, middle],
    };
    rgb.map(|part| part + least)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::powerpoint::test_files::theme;

    fn color(palette: &Palette, xml: &str) -> Option<String> {
        let xml = format!("<a:solidFill>{xml}</a:solidFill>");
        let tree = Tree::parse(&xml).unwrap();
        let color = palette.color_in(&tree, &tree.root);
        color.map(|argb| format!("{argb:08X}"))
    }

    #[test]
    fn colours_come_from_the_theme_and_are_changed_as_office_does() {
        let theme = theme();
        let palette = Palette::of_theme(&Tree::parse(&theme).unwrap());
        assert_eq!(palette.fonts.0.as_deref(), Some("Calibri Light"));
        for (xml, expected) in [
            ("<a:srgbClr val=\"12aBeF\"/>", "FF12ABEF"),
            ("<a:schemeClr val=\"tx1\"/>", "FF000000"),
            ("<a:schemeClr val=\"bg1\"/>", "FFFFFFFF"),
            ("<a:schemeClr val=\"accent1\"/>", "FF4472C4"),
            // As PowerPoint names it: "Accent 1, Lighter 40%", then "Darker 25%".
            (
                "<a:schemeClr val=\"accent1\"><a:lumMod val=\"60000\"/><a:lumOff val=\"40000\"/></a:schemeClr>",
                "FF8FAADC",
            ),
            (
                "<a:schemeClr val=\"accent1\"><a:lumMod val=\"75000\"/></a:schemeClr>",
                "FF2F5597",
            ),
            (
                "<a:schemeClr val=\"tx1\"><a:lumMod val=\"50000\"/><a:lumOff val=\"50000\"/></a:schemeClr>",
                "FF808080",
            ),
            (
                "<a:srgbClr val=\"FF0000\"><a:alpha val=\"50%\"/></a:srgbClr>",
                "80FF0000",
            ),
            ("<a:prstClr val=\"white\"/>", "FFFFFFFF"),
        ] {
            assert_eq!(color(&palette, xml).as_deref(), Some(expected), "{xml}");
        }
        for unknown in [
            "",
            "<a:srgbClr val=\"é1234\"/>",
            "<a:schemeClr val=\"phClr\"/>",
        ] {
            assert_eq!(color(&palette, unknown), None);
        }
    }

    #[test]
    fn a_map_gives_the_names_other_colours() {
        let theme = theme();
        let map = Tree::parse("<p:clrMap tx1=\"lt1\" bg1=\"dk1\"/>").unwrap();
        let palette = Palette::of_theme(&Tree::parse(&theme).unwrap()).mapped(&map, &map.root);
        assert_eq!(palette.named("tx1"), Some(WHITE));
        assert_eq!(palette.named("bg1"), Some(BLACK));
        assert_eq!(palette.named("accent1"), Some(0xff44_72c4));
    }
}

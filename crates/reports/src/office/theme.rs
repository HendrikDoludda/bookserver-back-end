//! The fonts of a file's theme, which Word and PowerPoint texts name by their role alone.

use super::xml::Tree;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeFonts {
    pub headings: Option<String>,
    pub text: Option<String>,
}

impl ThemeFonts {
    pub fn read(tree: &Tree) -> ThemeFonts {
        let font = |name| {
            let elements = tree.child(&tree.root, "a:themeElements")?;
            let fonts = tree.child(elements, "a:fontScheme")?;
            let latin = tree.child(tree.child(fonts, name)?, "a:latin")?;
            tree.attribute(latin, "typeface")
                .filter(|font| !font.is_empty())
        };
        ThemeFonts {
            headings: font("a:majorFont"),
            text: font("a:minorFont"),
        }
    }
}

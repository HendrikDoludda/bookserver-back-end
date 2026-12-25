//! A presentation read: its slides in order, each with what its layout and master give it.

use std::{
    collections::{HashMap, HashSet},
    io::{Read, Seek},
};

use super::{
    color::{Palette, WHITE},
    looks::{points, switch, Levels},
    model::{Shape, Slide},
    slide::{background, two_places, Backdrop, Background, Counted, Pictures, Reading, TextPlace},
};
use crate::office::{
    package::{folder_of, relations_in, relations_name, Package, Relation},
    xml::{Element, Tree},
    OfficeError, ReadOnly,
};

const NAMESPACE: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
const STRICT_NAMESPACE: &str = "http://purl.oclc.org/ooxml/presentationml/main";

const MAX_SLIDES: usize = 500;

/// What all parts read may unpack to together: each alone may be small.
const MAX_READ_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct Presentation {
    pub read_only: Option<ReadOnly>,
    pub width: f64,
    pub height: f64,
    /// What stands behind the slides' own shapes, once for all slides that share it.
    pub backdrops: Vec<Vec<Shape>>,
    pub slides: Vec<ReadSlide>,
}

#[derive(Debug)]
pub struct ReadSlide {
    pub slide: Slide,
    pub backdrop: Option<usize>,
    /// The texts edited, by their numbers.
    pub texts: Vec<TextPlace>,
}

struct Parts<'p, R> {
    package: &'p mut Package<R>,
    left: usize,
}

impl<R: Read + Seek> Parts<'_, R> {
    fn read(&mut self, name: &str) -> Result<Option<String>, OfficeError> {
        let part = self.package.part(name)?;
        let length = part.as_ref().map_or(0, String::len);
        self.left = self.left.checked_sub(length).ok_or(OfficeError::TooLarge)?;
        Ok(part)
    }

    fn relations(&mut self, of: &str) -> Result<Vec<Relation>, OfficeError> {
        match self.read(&relations_name(of))? {
            Some(relations) => relations_in(&relations, folder_of(of)),
            None => Ok(Vec::new()),
        }
    }

    /// The part `from` names by a relation of `kind`, with its name; `None` when it isn't there.
    fn related(
        &mut self,
        from: &[Relation],
        kind: &str,
    ) -> Result<Option<(String, String)>, OfficeError> {
        let Some(relation) = from.iter().find(|relation| relation.kind == kind) else {
            return Ok(None);
        };
        let part = self.read(&relation.target)?;
        Ok(part.map(|xml| (relation.target.clone(), xml)))
    }
}

impl Presentation {
    pub fn read<R: Read + Seek>(package: &mut Package<R>) -> Result<Presentation, OfficeError> {
        let is_signed = package.is_signed();
        let name = package.document.clone();
        let counted = Counted {
            pictures: Pictures::among(package.names()),
            ..Counted::default()
        };
        let mut parts = Parts {
            package,
            left: MAX_READ_BYTES,
        };
        let xml = parts.read(&name)?.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let root = &tree.root;
        let namespace = tree.attribute(root, "xmlns:p").unwrap_or_default();
        let is_strict = namespace == STRICT_NAMESPACE;
        if tree.name(root) != "p:presentation" || !(is_strict || namespace == NAMESPACE) {
            return Err(OfficeError::Unreadable);
        }
        let read_only = if is_signed {
            Some(ReadOnly::Signed)
        } else if tree.child(root, "p:modifyVerifier").is_some() {
            Some(ReadOnly::Protected)
        } else {
            is_strict.then_some(ReadOnly::Strict)
        };
        let size = tree.child(root, "p:sldSz");
        let length = |name, usual| {
            let length = size.and_then(|size| points(&tree, size, name));
            two_places(length.filter(|length| *length >= 1.0).unwrap_or(usual))
        };
        let (width, height) = (length("cx", 960.0), length("cy", 540.0));

        let targets: HashMap<String, String> = parts
            .relations(&name)?
            .into_iter()
            .map(|relation| (relation.id, relation.target))
            .collect();
        let list = tree.child(root, "p:sldIdLst");
        let ids: Vec<&Element> = list
            .iter()
            .flat_map(|list| tree.children(list, "p:sldId"))
            .collect();
        if ids.len() > MAX_SLIDES {
            return Err(OfficeError::TooLarge);
        }
        let mut reading = Slides {
            parts,
            counted,
            default_text: tree
                .child(root, "p:defaultTextStyle")
                .map(|list| (&tree, list)),
            known: HashMap::new(),
            backdrops: Vec::new(),
            seen: HashSet::new(),
        };
        let mut slides = Vec::with_capacity(ids.len());
        for id in ids {
            let id = tree.attribute(id, "r:id").ok_or(OfficeError::Unreadable)?;
            let name = targets.get(&id).ok_or(OfficeError::Unreadable)?;
            slides.push(reading.slide(name)?);
        }
        Ok(Presentation {
            read_only,
            width,
            height,
            backdrops: reading.backdrops,
            slides,
        })
    }
}

struct Slides<'p, 't, 'x, R> {
    parts: Parts<'p, R>,
    counted: Counted,
    default_text: Option<(&'t Tree<'x>, &'t Element)>,
    /// By the layout's name and the colours the slide gives other names.
    known: HashMap<(String, String), (Backdrop, usize)>,
    backdrops: Vec<Vec<Shape>>,
    /// The parts whose texts are edited: one that stood for two slides would be changed twice.
    seen: HashSet<String>,
}

impl<R: Read + Seek> Slides<'_, '_, '_, R> {
    fn slide(&mut self, name: &str) -> Result<ReadSlide, OfficeError> {
        if !self.seen.insert(name.to_string()) {
            return Err(OfficeError::Unreadable);
        }
        let xml = self.parts.read(name)?.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        if tree.name(&tree.root) != "p:sld" {
            return Err(OfficeError::Unreadable);
        }
        let relations = self.parts.relations(name)?;
        let own_map = color_map(&tree);
        let key = (
            relations
                .iter()
                .find(|relation| relation.kind == "slideLayout")
                .map(|relation| relation.target.clone())
                .unwrap_or_default(),
            own_map
                .map(|map| tree.raw(map).to_string())
                .unwrap_or_default(),
        );
        if !self.known.contains_key(&key) {
            let made = self.backdrop(&relations, own_map.map(|map| (&tree, map)))?;
            self.known.insert(key.clone(), made);
        }
        let (backdrop, behind) = &self.known[&key];
        let mut reading = Reading {
            tree: &tree,
            part: name,
            relations: &relations,
            backdrop,
            counted: &mut self.counted,
            is_slide: true,
            shapes: Vec::new(),
            texts: Vec::new(),
        };
        reading.run()?;
        let Reading {
            shapes, mut texts, ..
        } = reading;
        let pictures = &self.counted.pictures;
        let Background { color, picture } =
            background(&tree, &backdrop.palette, &relations, pictures)
                .or(backdrop.background)
                .unwrap_or(Background {
                    color: WHITE,
                    picture: None,
                });

        let mut notes = None;
        if let Some((name, xml)) = self.parts.related(&relations, "notesSlide")? {
            if self.seen.insert(name.clone()) {
                let tree = Tree::parse(&xml)?;
                let mut reading = Reading {
                    tree: &tree,
                    part: &name,
                    relations: &[],
                    backdrop: &Backdrop::default(),
                    counted: &mut self.counted,
                    is_slide: true,
                    shapes: Vec::new(),
                    texts,
                };
                notes = reading.notes();
                texts = reading.texts;
            }
        }
        let is_shown = switch(&tree, &tree.root, "show") != Some(false);
        let has_backdrop = switch(&tree, &tree.root, "showMasterSp") != Some(false);
        Ok(ReadSlide {
            slide: Slide {
                hidden: !is_shown,
                background: color,
                background_picture: picture,
                shapes,
                notes,
            },
            backdrop: has_backdrop.then_some(*behind),
            texts,
        })
    }

    /// What the layout `relations` name gives its slides, and the number of the shapes it shows.
    fn backdrop(
        &mut self,
        relations: &[Relation],
        slide_map: Option<(&Tree, &Element)>,
    ) -> Result<(Backdrop, usize), OfficeError> {
        let layout = self.parts.related(relations, "slideLayout")?;
        let (layout_name, layout_xml) =
            layout.unwrap_or_else(|| (String::new(), "<p:sldLayout/>".to_string()));
        let layout = Tree::parse(&layout_xml)?;
        let layout_relations = self.parts.relations(&layout_name)?;
        let master = self.parts.related(&layout_relations, "slideMaster")?;
        let (master_name, master_xml) =
            master.unwrap_or_else(|| (String::new(), "<p:sldMaster/>".to_string()));
        let master = Tree::parse(&master_xml)?;
        let master_relations = self.parts.relations(&master_name)?;

        let mut palette = match self.parts.related(&master_relations, "theme")? {
            Some((_, theme)) => Palette::of_theme(&Tree::parse(&theme)?),
            None => Palette::default(),
        };
        if let Some(map) = master.child(&master.root, "p:clrMap") {
            palette = palette.mapped(&master, map);
        }
        if let Some(map) = color_map(&layout) {
            palette = palette.mapped(&layout, map);
        }
        if let Some((tree, map)) = slide_map {
            palette = palette.mapped(tree, map);
        }

        let styles = master.child(&master.root, "p:txStyles");
        let style = |name| {
            let list = styles.and_then(|styles| master.child(styles, name));
            list.map(|list| Levels::read(&master, list, &palette))
                .unwrap_or_default()
        };
        let default = self
            .default_text
            .map(|(tree, list)| Levels::read(tree, list, &palette))
            .unwrap_or_default();
        let mut backdrop = Backdrop {
            styles: [
                style("p:titleStyle"),
                style("p:bodyStyle"),
                default.over(&style("p:otherStyle")),
            ],
            palette,
            ..Backdrop::default()
        };

        let hides_master = switch(&layout, &layout.root, "showMasterSp") == Some(false);
        let mut shapes = Vec::new();
        for (place, tree, name, relations, is_shown) in [
            (1, &master, &master_name, &master_relations, !hides_master),
            (0, &layout, &layout_name, &layout_relations, true),
        ] {
            let mut reading = Reading {
                tree,
                part: name,
                relations,
                backdrop: &backdrop,
                counted: &mut self.counted,
                is_slide: false,
                shapes: std::mem::take(&mut shapes),
                texts: Vec::new(),
            };
            if is_shown {
                reading.run()?;
            }
            let holders = reading.holders();
            shapes = reading.shapes;
            let pictures = &self.counted.pictures;
            let own = background(tree, &backdrop.palette, relations, pictures);
            backdrop.background = own.or(backdrop.background);
            backdrop.holders[place] = holders;
        }
        self.backdrops.push(shapes);
        Ok((backdrop, self.backdrops.len() - 1))
    }
}

/// The colours the slide or layout `tree` is of gives other names than its master.
fn color_map<'t>(tree: &'t Tree) -> Option<&'t Element> {
    let own = tree.child(&tree.root, "p:clrMapOvr")?;
    tree.child(own, "a:overrideClrMapping")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        office::package::MAX_PART_BYTES,
        powerpoint::{
            model::{Align, Anchor, Form, Frame, Line, Placeholder, TextBox},
            test_files::{
                at, content, deck, deck_with, kept, opened, plain, shape, styled, theme, title,
                tree, zip_of, SLIDE,
            },
        },
    };

    const RUN: &str = "<a:p><a:r><a:t>One</a:t></a:r></a:p>";

    fn first(file: &[u8]) -> Slide {
        opened(file).unwrap().slides.remove(0).slide
    }

    fn text_of(shape: &Shape) -> &TextBox {
        shape.text.as_ref().unwrap()
    }

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
        Frame {
            x,
            y,
            width,
            height,
            rotation: 0.0,
        }
    }

    #[test]
    fn a_slide_takes_what_it_doesnt_say_from_layout_master_and_theme() {
        let slides = title(RUN)
            + &content(&format!(
                "{RUN}<a:p><a:pPr lvl=\"1\"/><a:r><a:rPr sz=\"1050\"/><a:t>Two</a:t></a:r></a:p>"
            ));
        let read = opened(&deck(&slides)).unwrap();
        assert_eq!((read.width, read.height), (960.0, 540.0));
        assert_eq!(read.read_only, None);
        let slide = &read.slides[0].slide;
        assert_eq!((slide.background, slide.hidden), (WHITE, false));

        let title = &slide.shapes[0];
        assert_eq!(title.frame, frame(50.0, 30.0, 860.0, 100.0), "the master's");
        let text = text_of(title);
        assert_eq!((text.number, text.anchor), (Some(0), Anchor::Middle));
        let line = &text.paragraphs[0];
        assert_eq!((line.align, line.line), (Align::Center, 0.9));
        assert_eq!(line.bullet, None);
        assert_eq!(line.spans[0].span, styled("One", true, false));
        let look = &line.spans[0].look;
        assert_eq!((look.size, look.color), (44.0, 0xff44_546a));
        assert_eq!(look.font.as_deref(), Some("Calibri Light"));

        let content = &slide.shapes[1];
        assert_eq!(
            content.frame,
            frame(50.0, 150.0, 400.0, 350.0),
            "the layout's"
        );
        let text = text_of(content);
        assert_eq!(text.insets, [0.0, 3.6, 7.2, 3.6]);
        let [one, two] = &text.paragraphs[..] else {
            panic!("{text:?}");
        };
        assert_eq!((one.margin, one.indent, one.before), (18.0, -18.0, 10.0));
        assert_eq!(one.bullet.as_deref(), Some("•"));
        assert_eq!(one.look.size, 20.0, "the layout's over the master's");
        assert_eq!(two.bullet.as_deref(), Some("–"));
        assert_eq!(two.spans[0].look.size, 10.5);
        assert_eq!(two.plain(), at(1, vec![styled("Two", false, true)]));

        // Shown behind the slide, the holders' own texts left out.
        let behind = &read.backdrops[read.slides[0].backdrop.unwrap()];
        assert_eq!(behind.len(), 2);
        assert_eq!(behind[0].fill, Some(0xffed_7d31));
        assert_eq!(text_of(&behind[1]).number, None, "isn't edited");
        assert_eq!(read.slides[0].texts.len(), 3, "with the notes");
        assert_eq!(slide.notes.as_ref().unwrap().number, Some(2));
        assert_eq!(
            slide.notes.as_ref().unwrap().paragraphs[0].plain(),
            plain("Say hello")
        );
    }

    #[test]
    fn shapes_have_their_own_looks() {
        let style = "<p:style><a:lnRef idx=\"2\"><a:srgbClr val=\"111111\"/></a:lnRef>\
            <a:fillRef idx=\"1\"><a:schemeClr val=\"accent1\"/></a:fillRef>\
            <a:fontRef idx=\"minor\"><a:schemeClr val=\"lt1\"/></a:fontRef></p:style>";
        let styled = shape(
            "",
            Some([1, 2, 3, 4]),
            "<a:prstGeom prst=\"ellipse\"/>",
            &format!("<a:bodyPr wrap=\"none\" anchor=\"b\"/>{RUN}"),
        )
        .replace("<p:txBody>", &format!("{style}<p:txBody>"));
        let bare = styled.replace("<a:prstGeom prst=\"ellipse\"/>", "<a:noFill/><a:ln w=\"25400\"><a:solidFill><a:srgbClr val=\"FF0000\"/></a:solidFill></a:ln>");
        let line = "<p:cxnSp><p:spPr><a:xfrm flipV=\"1\"><a:off x=\"0\" y=\"0\"/><a:ext cx=\"12700\" cy=\"12700\"/></a:xfrm></p:spPr></p:cxnSp>";
        let hidden = styled.replace("name=\"x\"", "name=\"x\" hidden=\"1\"");
        let slide = first(&deck(&format!("{styled}{bare}{line}{hidden}")));
        let [one, two, three] = &slide.shapes[..] else {
            panic!("{slide:?}");
        };
        assert_eq!((one.form, one.fill), (Form::Ellipse, Some(0xff44_72c4)));
        assert_eq!(
            one.line,
            Some(Line {
                color: 0xff11_1111,
                width: 1.0
            })
        );
        let text = text_of(one);
        assert_eq!((text.anchor, text.wraps), (Anchor::Bottom, false));
        assert_eq!(text.paragraphs[0].spans[0].look.color, WHITE);
        assert_eq!((two.form, two.fill), (Form::Rectangle, None));
        assert_eq!(
            two.line,
            Some(Line {
                color: 0xffff_0000,
                width: 2.0
            })
        );
        assert_eq!(three.form, Form::Rising);
    }

    #[test]
    fn groups_place_their_shapes() {
        let inner = shape("", Some([10, 10, 20, 10]), "", "");
        let group = |place: &str| {
            format!(
                "<p:grpSp><p:nvGrpSpPr/><p:grpSpPr><a:xfrm {place}><a:off x=\"1270000\" y=\"0\"/>\
                <a:ext cx=\"2540000\" cy=\"1270000\"/><a:chOff x=\"0\" y=\"0\"/>\
                <a:chExt cx=\"1270000\" cy=\"1270000\"/></a:xfrm></p:grpSpPr>{inner}</p:grpSp>"
            )
        };
        let slide = first(&deck(&(group("") + &group("rot=\"5400000\""))));
        assert_eq!(slide.shapes[0].frame, frame(120.0, 10.0, 40.0, 10.0));
        // A quarter turn around the group's middle at 200, 50.
        let turned = slide.shapes[1].frame;
        assert_eq!((turned.x, turned.y, turned.rotation), (215.0, -15.0, 90.0));
    }

    #[test]
    fn tables_pictures_and_what_is_only_named() {
        let cell = |more: &str, text: &str| {
            format!("<a:tc {more}><a:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></a:txBody>\
                <a:tcPr anchor=\"ctr\"><a:solidFill><a:srgbClr val=\"00FF00\"/></a:solidFill></a:tcPr></a:tc>")
        };
        let frame = |content: &str| {
            format!("<p:graphicFrame><p:nvGraphicFramePr/><p:xfrm><a:off x=\"0\" y=\"12700\"/>\
                <a:ext cx=\"25400\" cy=\"25400\"/></p:xfrm><a:graphic>{content}</a:graphic></p:graphicFrame>")
        };
        let table = frame(&format!("<a:graphicData uri=\"x/table\"><a:tbl><a:tblGrid><a:gridCol w=\"12700\"/>\
            <a:gridCol w=\"12700\"/></a:tblGrid><a:tr h=\"12700\">{}{}</a:tr><a:tr h=\"25400\">{}{}</a:tr></a:tbl></a:graphicData>",
            cell("gridSpan=\"2\"", "Both"), cell("hMerge=\"1\"", ""), cell("", "Left"), cell("", "Right")));
        let chart = frame(
            "<a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"/>",
        );
        let picture = |id: &str| {
            format!("<p:pic><p:nvPicPr/><p:blipFill><a:blip r:embed=\"{id}\"/><a:srcRect l=\"10000\"/></p:blipFill><p:spPr/></p:pic>")
        };
        let choice = format!("<mc:AlternateContent><mc:Choice Requires=\"p14\">{chart}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>",
            shape("", None, "", &format!("<a:bodyPr/>{RUN}")));
        let read = opened(&deck(&format!(
            "{table}{chart}{}{}{choice}",
            picture("rId9"),
            picture("rId7")
        )))
        .unwrap();
        let shapes = &read.slides[0].slide.shapes;
        let table = shapes[0].table.as_ref().unwrap();
        assert_eq!(
            (&table.columns[..], &table.rows[..]),
            (&[1.0, 1.0][..], &[1.0, 2.0][..])
        );
        let cells: Vec<_> = table
            .cells
            .iter()
            .map(|cell| (cell.row, cell.column, cell.columns, cell.text.number))
            .collect();
        assert_eq!(
            cells,
            [(0, 0, 2, Some(0)), (1, 0, 1, Some(1)), (1, 1, 1, Some(2))]
        );
        assert_eq!(table.cells[0].fill, Some(0xff00_ff00));
        assert_eq!(table.cells[0].text.anchor, Anchor::Middle);
        assert_eq!(shapes[1].placeholder, Some(Placeholder::Chart));
        assert_eq!((shapes[2].picture, shapes[2].cropped), (Some(12), true));
        assert_eq!(
            shapes[3].placeholder,
            Some(Placeholder::Picture),
            "it isn't there"
        );
        assert_eq!(
            text_of(&shapes[4]).number,
            None,
            "said twice, so not edited"
        );
    }

    #[test]
    fn lists_are_counted_and_shrunk_texts_are_small() {
        let item = |level: u8, more: &str| {
            format!("<a:p><a:pPr lvl=\"{level}\">{more}</a:pPr><a:r><a:t>x</a:t></a:r></a:p>")
        };
        let number = "<a:buAutoNum type=\"arabicPeriod\" startAt=\"3\"/>";
        let letter = "<a:buAutoNum type=\"alphaLcParenR\"/>";
        let body = format!(
            "<a:bodyPr><a:normAutofit fontScale=\"50000\" lnSpcReduction=\"20000\"/></a:bodyPr>{}{}{}<a:p/>{}{}{}{}",
            item(0, number), item(1, letter), item(1, letter), item(0, number), item(1, letter),
            item(0, "<a:buNone/>"), item(0, number),
        );
        let slide = first(&deck(&shape("", None, "", &body)));
        let paragraphs = &text_of(&slide.shapes[0]).paragraphs;
        let bullets: Vec<_> = paragraphs
            .iter()
            .map(|one| one.bullet.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(bullets, ["3.", "a)", "b)", "", "4.", "a)", "", "3."]);
        assert_eq!((paragraphs[0].look.size, paragraphs[0].line), (9.0, 0.8));
    }

    #[test]
    fn pieces_that_arent_text_are_kept_and_links_look_like_links() {
        let body =
            "<a:p><a:r><a:rPr><a:hlinkClick r:id=\"rId5\"/></a:rPr><a:t>Site</a:t></a:r><a:br/>\
            <a:fld type=\"slidenum\"><a:rPr/><a:t>7</a:t></a:fld></a:p>";
        let slide = first(&deck(&title(body)));
        let line = &text_of(&slide.shapes[0]).paragraphs[0];
        assert_eq!(
            line.plain(),
            at(0, vec![styled("Site", true, false), kept(0), kept(1)])
        );
        assert!(line.spans[0].look.underline);
        assert_eq!(line.spans[0].look.color, 0xff05_63c1);
        assert!(
            matches!(&line.spans[2].span, crate::office::text::Span::Kept(kept) if kept.text == "7")
        );
    }

    #[test]
    fn slides_can_hide_their_master_change_its_colours_and_have_a_background() {
        let background = "<p:cSld><p:bg><p:bgPr><a:blipFill><a:blip r:embed=\"rId9\"/></a:blipFill></p:bgPr></p:bg>";
        let dark = tree(
            "sld",
            &content(RUN),
            "<p:clrMapOvr><a:overrideClrMapping bg1=\"dk1\" tx1=\"lt1\"/></p:clrMapOvr>",
        )
        .replace("<p:cSld>", background)
        .replacen("<p:sld ", "<p:sld show=\"0\" showMasterSp=\"0\" ", 1);
        let plain = content(RUN);
        let read = opened(&deck_with(&["", &plain], &[(SLIDE, &dark)])).unwrap();
        let first = &read.slides[0];
        assert_eq!((first.backdrop, first.slide.hidden), (None, true));
        assert_eq!(first.slide.background_picture, Some(14));
        let color = |slide: &ReadSlide| text_of(&slide.slide.shapes[0]).paragraphs[0].look.color;
        assert_eq!(color(first), WHITE);
        assert_eq!(
            color(&read.slides[1]),
            0xff00_0000,
            "the other keeps the master's"
        );
        assert!(read.slides[1].backdrop.is_some());
    }

    #[test]
    fn files_that_cant_be_edited_say_why() {
        let presentation = "ppt/presentation.xml";
        let start = |namespace: &str, inner: &str| {
            format!("<p:presentation xmlns:p=\"{namespace}\">{inner}</p:presentation>")
        };
        for (parts, expected) in [
            ((presentation, start(NAMESPACE, "")), None),
            (
                (presentation, start(NAMESPACE, "<p:modifyVerifier/>")),
                Some(ReadOnly::Protected),
            ),
            (
                (presentation, start(STRICT_NAMESPACE, "")),
                Some(ReadOnly::Strict),
            ),
            (
                ("_xmlsignatures/sig1.xml", String::new()),
                Some(ReadOnly::Signed),
            ),
        ] {
            let read = opened(&deck_with(&[""], &[(parts.0, &parts.1)])).unwrap();
            assert_eq!(read.read_only, expected);
        }
    }

    #[test]
    fn broken_or_hostile_files_are_refused() {
        let refused = |file: &[u8]| opened(file).unwrap_err();
        assert_eq!(
            refused(b"\xd0\xcf\x11\xe0"),
            OfficeError::Unreadable,
            "encrypted"
        );
        assert_eq!(refused(&zip_of(&[("x", b"")])), OfficeError::Unreadable);
        for xml in [
            "<p:sld",
            "<p:other/>",
            "<!DOCTYPE x [<!ENTITY a \"b\">]><p:sld>&a;</p:sld>",
        ] {
            let file = deck_with(&[""], &[(SLIDE, xml)]);
            assert_eq!(refused(&file), OfficeError::Unreadable, "{xml}");
        }
        let bomb = format!("<p:sld>{}</p:sld>", " ".repeat(MAX_PART_BYTES as usize));
        assert_eq!(
            refused(&deck_with(&[""], &[(SLIDE, &bomb)])),
            OfficeError::TooLarge
        );

        let many = vec![""; MAX_SLIDES + 1];
        assert_eq!(refused(&deck_with(&many, &[])), OfficeError::TooLarge);
        let shapes = "<p:sp/>".repeat(20_001);
        assert_eq!(refused(&deck(&shapes)), OfficeError::TooLarge);
        let large = format!("<!--{}-->", " ".repeat(15 * 1024 * 1024));
        let large = vec![large.as_str(); 5];
        assert_eq!(
            refused(&deck_with(&large, &[])),
            OfficeError::TooLarge,
            "together"
        );

        let twice = "<Relationships><Relationship Id=\"rId1\" Type=\"x/slide\" Target=\"slides/slide1.xml\"/>\
            <Relationship Id=\"rId2\" Type=\"x/slide\" Target=\"slides/slide1.xml\"/></Relationships>";
        let file = deck_with(&["", ""], &[("ppt/_rels/presentation.xml.rels", twice)]);
        assert_eq!(
            refused(&file),
            OfficeError::Unreadable,
            "one part as two slides"
        );
    }

    #[test]
    fn numbers_no_program_writes_do_no_harm() {
        let odd = "<a:xfrm rot=\"NaN\"><a:off x=\"1e308\" y=\"-inf\"/><a:ext cx=\"-5\" cy=\"x\"/></a:xfrm>";
        let body = "<a:bodyPr lIns=\"NaN\"><a:normAutofit fontScale=\"-1\"/></a:bodyPr>\
            <a:p><a:pPr lvl=\"200\"><a:buAutoNum type=\"alphaLcPeriod\" startAt=\"99999999999\"/></a:pPr>\
            <a:r><a:rPr sz=\"inf\"/><a:t>x</a:t></a:r></a:p>";
        let slide = first(&deck(&shape("", None, odd, body)));
        let text = serde_json::to_string(&slide).unwrap();
        assert!(!text.contains("null,\"height"), "{text}");
        assert_eq!(slide.shapes[0].frame, Frame::default());
        assert_eq!(text_of(&slide.shapes[0]).paragraphs[0].level, 8);
    }

    #[test]
    fn a_file_without_layout_master_or_theme_is_still_read() {
        let none = "<Relationships/>";
        let file = deck_with(
            &[&title(RUN)],
            &[("ppt/slides/_rels/slide1.xml.rels", none)],
        );
        let slide = first(&file);
        assert_eq!(
            text_of(&slide.shapes[0]).paragraphs[0].plain(),
            plain("One")
        );
        let no_theme = deck_with(
            &[&title(RUN)],
            &[(
                "ppt/theme/theme1.xml",
                &theme().replace("a:themeElements", "a:x"),
            )],
        );
        assert_eq!(first(&no_theme).background, WHITE);
    }
}

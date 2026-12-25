//! The shapes of a slide, a layout or a master, with the looks each takes from the next.

use std::collections::HashMap;

use super::{
    color::{Palette, BLACK, WHITE},
    looks::{number, numbered, points, switch, Bullet, Levels, ParagraphLook, RunLook, Space},
    model::{
        Anchor, Cell, Form, Frame, Line, Look, Paragraph, Placeholder, Shape, ShownParagraph,
        ShownSpan, Table, TextBox,
    },
    text::{paragraphs, Emphasis},
};
use crate::office::{
    package::Relation,
    text::Span,
    xml::{Element, Tree},
    OfficeError,
};

/// What a text looks like that no place says anything of.
const USUAL_SIZE: f64 = 18.0;

/// More than the app could draw; a real presentation has some thousand.
const MAX_SHAPES: usize = 20_000;

/// The pictures of a file the app can show, by their parts' names: each one's place in the file.
/// Others, such as the EMF of older charts, are only named.
#[derive(Debug, Default)]
pub struct Pictures(HashMap<String, usize>);

impl Pictures {
    /// Those among the parts `names`, in the file's order.
    pub fn among(names: impl Iterator<Item = String>) -> Pictures {
        let is_picture = |name: &str| {
            let ending = name.rsplit('.').next().unwrap_or_default();
            ["png", "jpg", "jpeg", "gif", "webp"].contains(&ending.to_ascii_lowercase().as_str())
        };
        let numbered = names.enumerate().filter(|(_, name)| is_picture(name));
        Pictures(numbered.map(|(number, name)| (name, number)).collect())
    }
}

/// What is counted over the whole presentation.
#[derive(Debug, Default)]
pub struct Counted {
    pub pictures: Pictures,
    pub shapes: usize,
}

impl Counted {
    fn add_shape(&mut self) -> Result<(), OfficeError> {
        self.shapes += 1;
        match self.shapes > MAX_SHAPES {
            true => Err(OfficeError::TooLarge),
            false => Ok(()),
        }
    }
}

/// Where a text that is edited stands.
#[derive(Debug, Clone)]
pub struct TextPlace {
    pub part: String,
    /// Where its element starts in the part.
    pub at: usize,
    pub emphasis: Emphasis,
    pub paragraphs: Vec<Paragraph>,
}

/// A place for content on a layout or a master, which a slide's shape fills.
#[derive(Debug, Clone, Default)]
pub struct Holder {
    group: Group,
    index: String,
    base: Base,
}

/// What of a shape can come from the holder it fills. `None` where nothing is said.
#[derive(Debug, Clone, Default)]
struct Base {
    place: Option<Place>,
    /// `Some(None)` for a shape that is to have none.
    fill: Option<Option<u32>>,
    line: Option<Option<Line>>,
    anchor: Option<Anchor>,
    insets: [Option<f64>; 4],
    wraps: Option<bool>,
    levels: Levels,
}

impl Base {
    fn over(&self, under: &Base) -> Base {
        Base {
            place: self.place.or(under.place),
            fill: self.fill.or(under.fill),
            line: self.line.or(under.line),
            anchor: self.anchor.or(under.anchor),
            insets: std::array::from_fn(|side| self.insets[side].or(under.insets[side])),
            wraps: self.wraps.or(under.wraps),
            levels: self.levels.over(&under.levels),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Group {
    Title,
    #[default]
    Body,
    Date,
    Footer,
    Number,
}

#[derive(Debug, Clone, Copy, Default)]
struct Place {
    frame: Frame,
    flips: bool,
}

/// What the slides of one layout share.
#[derive(Debug, Clone, Default)]
pub struct Backdrop {
    pub palette: Palette,
    /// The layout's, then the master's.
    pub holders: [Vec<Holder>; 2],
    /// The master's text styles: titles', contents', and all others'.
    pub styles: [Levels; 3],
    pub background: Option<Background>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Background {
    pub color: u32,
    pub picture: Option<usize>,
}

impl Backdrop {
    /// What a shape filling the holder `group` and `index` starts from.
    fn base(&self, group: Group, index: &str) -> Base {
        let [layout, master] = &self.holders;
        let same = |holder: &&Holder| {
            holder.group == group && (group != Group::Body || holder.index == index)
        };
        let of_layout = layout.iter().find(same).map(|holder| &holder.base);
        let of_master = master.iter().find(|holder| holder.group == group);
        let style = match group {
            Group::Title => &self.styles[0],
            Group::Body => &self.styles[1],
            _ => &self.styles[2],
        };
        let mut base = Base::default();
        if let Some(layout) = of_layout {
            base = base.over(layout);
        }
        if let Some(master) = of_master {
            base = base.over(&master.base);
        }
        base.levels = base.levels.over(style);
        base
    }
}

/// One part's shapes being read.
pub struct Reading<'r, 'a> {
    pub tree: &'r Tree<'a>,
    pub part: &'r str,
    pub relations: &'r [Relation],
    pub backdrop: &'r Backdrop,
    pub counted: &'r mut Counted,
    /// Whether this is a slide, whose texts are edited and whose holders are shown.
    pub is_slide: bool,
    pub shapes: Vec<Shape>,
    pub texts: Vec<TextPlace>,
}

/// From a group's own measures to the slide's.
#[derive(Debug, Clone, Copy)]
struct Inside {
    outer: Frame,
    inner: Frame,
}

impl Inside {
    fn moved(&self, mut frame: Frame) -> Frame {
        let scale = |outer: f64, inner: f64| match inner {
            0.0 => 1.0,
            _ => outer / inner,
        };
        let (across, down) = (
            scale(self.outer.width, self.inner.width),
            scale(self.outer.height, self.inner.height),
        );
        frame.x = self.outer.x + (frame.x - self.inner.x) * across;
        frame.y = self.outer.y + (frame.y - self.inner.y) * down;
        frame.width *= across;
        frame.height *= down;
        if self.outer.rotation != 0.0 {
            let turn = self.outer.rotation.to_radians();
            let center =
                |frame: &Frame| (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
            let (around, at) = (center(&self.outer), center(&frame));
            let (x, y) = (at.0 - around.0, at.1 - around.1);
            frame.x += x * turn.cos() - y * turn.sin() - x;
            frame.y += x * turn.sin() + y * turn.cos() - y;
            frame.rotation += self.outer.rotation;
        }
        frame
    }
}

impl<'a> Reading<'_, 'a> {
    /// Reads the shapes of the part, whose root holds a `p:cSld`.
    pub fn run(&mut self) -> Result<(), OfficeError> {
        let tree = self.tree;
        let content = tree.child(&tree.root, "p:cSld");
        match content.and_then(|content| tree.child(content, "p:spTree")) {
            Some(shapes) => self.read(shapes, &mut Vec::new(), self.is_slide),
            None => Ok(()),
        }
    }

    fn read(
        &mut self,
        parent: &Element,
        groups: &mut Vec<Inside>,
        edits: bool,
    ) -> Result<(), OfficeError> {
        let tree = self.tree;
        for element in &parent.children {
            let name = tree.name(element);
            if is_hidden(tree, element) {
                continue;
            }
            match name {
                "p:grpSp" => {
                    let group = tree
                        .child(element, "p:grpSpPr")
                        .and_then(|properties| tree.child(properties, "a:xfrm"))
                        .and_then(|place| inside(tree, place));
                    let is_moved = group.is_some();
                    groups.extend(group);
                    self.read(element, groups, edits)?;
                    if is_moved {
                        groups.pop();
                    }
                }
                "mc:AlternateContent" => {
                    // The way older programs see it is the one this server knows. An edit of one
                    // way alone would make the two say different things.
                    let ways = ["mc:Fallback", "mc:Choice"];
                    let mut ways = ways.iter().filter_map(|way| tree.child(element, way));
                    if let Some(way) = ways.find(|way| !way.children.is_empty()) {
                        self.read(way, groups, false)?;
                    }
                }
                "p:sp" | "p:cxnSp" | "p:pic" | "p:graphicFrame" => {
                    if let Some(mut shape) = self.shape(element, name, edits) {
                        self.counted.add_shape()?;
                        for group in groups.iter().rev() {
                            shape.frame = group.moved(shape.frame);
                        }
                        shape.frame = rounded(shape.frame);
                        self.shapes.push(shape);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn shape(&mut self, element: &Element, name: &str, edits: bool) -> Option<Shape> {
        let tree = self.tree;
        let holder = holder_of(tree, element);
        if holder.is_some() && !self.is_slide {
            return None;
        }
        let own = self.own_base(element);
        let mut base = match &holder {
            Some((group, index, _)) => own.over(&self.backdrop.base(*group, index)),
            None => own.over(&Base {
                levels: self.backdrop.styles[2].clone(),
                ..Base::default()
            }),
        };
        if name == "p:graphicFrame" {
            let place = tree.child(element, "p:xfrm");
            base.place = place.and_then(|xfrm| place_of(tree, xfrm)).or(base.place);
        }
        let place = base.place.unwrap_or_default();
        let mut shape = Shape {
            frame: place.frame,
            form: form_of(tree, element, place.flips),
            fill: base.fill.flatten(),
            line: base.line.flatten(),
            picture: None,
            cropped: false,
            text: None,
            table: None,
            placeholder: None,
        };
        match name {
            "p:pic" => {
                let fill = tree.child(element, "p:blipFill");
                shape.picture = fill.and_then(|fill| self.picture(fill));
                shape.cropped = fill
                    .and_then(|fill| tree.child(fill, "a:srcRect"))
                    .is_some_and(|part| {
                        ["l", "t", "r", "b"]
                            .iter()
                            .any(|side| number(tree, part, side).is_some_and(|cut| cut != 0.0))
                    });
                if shape.picture.is_none() {
                    shape.placeholder = Some(Placeholder::Picture);
                }
            }
            "p:graphicFrame" => {
                let data = tree
                    .child(element, "a:graphic")
                    .and_then(|graphic| tree.child(graphic, "a:graphicData"));
                match data.and_then(|data| tree.child(data, "a:tbl")) {
                    Some(table) => shape.table = Some(self.table(table, edits)),
                    None => {
                        let kind = data.and_then(|data| tree.attribute(data, "uri"));
                        shape.placeholder = Some(match kind.unwrap_or_default() {
                            kind if kind.contains("/chart") => Placeholder::Chart,
                            kind if kind.ends_with("/diagram") => Placeholder::Diagram,
                            _ => Placeholder::Other,
                        });
                    }
                }
            }
            _ => {
                // One waiting for a picture or a chart takes no text.
                let takes_text = holder.is_none_or(|(_, _, kind)| {
                    !["pic", "chart", "tbl", "dgm", "media", "clipArt"].contains(&kind.as_str())
                });
                if let Some(body) = tree.child(element, "p:txBody") {
                    shape.text = Some(self.text(body, &base, edits && takes_text));
                }
                if let Some(fill) = tree
                    .child(element, "p:spPr")
                    .and_then(|properties| tree.child(properties, "a:blipFill"))
                {
                    shape.picture = self.picture(fill);
                }
            }
        }
        Some(shape)
    }

    /// What `element` itself says of what it could take from a holder.
    fn own_base(&self, element: &Element) -> Base {
        let tree = self.tree;
        let palette = &self.backdrop.palette;
        let mut base = Base::default();
        if let Some(properties) = tree.child(element, "p:spPr") {
            let place = tree.child(properties, "a:xfrm");
            base.place = place.and_then(|place| place_of(tree, place));
            base.fill = fill_of(tree, properties, palette);
            base.line = tree
                .child(properties, "a:ln")
                .and_then(|line| line_of(tree, line, palette));
        }
        let style = tree.child(element, "p:style");
        let styled = |name| {
            let style = tree.child(style?, name)?;
            let color = palette.color_in(tree, style);
            Some(color.filter(|_| tree.attribute(style, "idx").as_deref() != Some("0")))
        };
        base.fill = base.fill.or_else(|| styled("a:fillRef"));
        base.line = base.line.or_else(|| {
            let color = styled("a:lnRef")?;
            Some(color.map(|color| Line { color, width: 1.0 }))
        });
        if let Some(body) = tree.child(element, "p:txBody") {
            if let Some(list) = tree.child(body, "a:lstStyle") {
                base.levels = Levels::read(tree, list, palette);
            }
            if let Some(properties) = tree.child(body, "a:bodyPr") {
                base.anchor = anchor_of(tree, properties, "anchor");
                base.insets =
                    ["lIns", "tIns", "rIns", "bIns"].map(|side| points(tree, properties, side));
                base.wraps = tree
                    .attribute(properties, "wrap")
                    .map(|wrap| wrap != "none");
            }
        }
        if let Some(Some(color)) = styled("a:fontRef") {
            base.levels = base.levels.over(&Levels::colored(Some(color)));
        }
        base
    }

    fn picture(&mut self, fill: &Element) -> Option<usize> {
        picture_in(self.tree, fill, self.relations, &self.counted.pictures)
    }

    fn text(&mut self, body: &Element, base: &Base, edits: bool) -> TextBox {
        let anchor = base.anchor.unwrap_or_default();
        let usual = [7.2, 3.6, 7.2, 3.6];
        let insets =
            std::array::from_fn(|side| two_places(base.insets[side].unwrap_or(usual[side])));
        let wraps = base.wraps.unwrap_or(true);
        let shown = shown(self.tree, body, &base.levels, &self.backdrop.palette);
        let mut number = None;
        if edits && !shown.is_empty() {
            number = Some(self.texts.len());
            self.texts.push(TextPlace {
                part: self.part.to_string(),
                at: body.range.start,
                emphasis: base.levels.emphasis(),
                paragraphs: shown.iter().map(ShownParagraph::plain).collect(),
            });
        }
        TextBox {
            number,
            anchor,
            insets,
            wraps,
            paragraphs: shown,
        }
    }

    fn table(&mut self, table: &Element, edits: bool) -> Table {
        let tree = self.tree;
        let grid = tree.child(table, "a:tblGrid");
        let columns = grid
            .iter()
            .flat_map(|grid| tree.children(grid, "a:gridCol"))
            .map(|column| two_places(points(tree, column, "w").unwrap_or(0.0)))
            .collect();
        let mut rows = Vec::new();
        let mut cells = Vec::new();
        for (row, element) in tree.children(table, "a:tr").enumerate() {
            rows.push(two_places(points(tree, element, "h").unwrap_or(0.0)));
            for (column, cell) in tree.children(element, "a:tc").enumerate() {
                // Under a cell that reaches over it.
                let covered = |name| switch(tree, cell, name) == Some(true);
                if covered("hMerge") || covered("vMerge") {
                    continue;
                }
                let reach = |name| {
                    let reach = tree.attribute(cell, name).and_then(|n| n.parse().ok());
                    reach
                        .filter(|reach| (1..=1_000).contains(reach))
                        .unwrap_or(1)
                };
                let properties = tree.child(cell, "a:tcPr");
                let mut base = Base {
                    levels: self.backdrop.styles[2].clone(),
                    ..Base::default()
                };
                let mut fill = None;
                if let Some(properties) = properties {
                    fill = fill_of(tree, properties, &self.backdrop.palette).flatten();
                    base.anchor = anchor_of(tree, properties, "anchor");
                    base.insets =
                        ["marL", "marT", "marR", "marB"].map(|side| points(tree, properties, side));
                }
                let Some(body) = tree.child(cell, "a:txBody") else {
                    continue;
                };
                cells.push(Cell {
                    row,
                    column,
                    rows: reach("rowSpan"),
                    columns: reach("gridSpan"),
                    fill,
                    text: self.text(body, &base, edits),
                });
            }
        }
        Table {
            columns,
            rows,
            cells,
        }
    }

    /// The holders of the part, a layout or a master.
    pub fn holders(&self) -> Vec<Holder> {
        let tree = self.tree;
        let shapes = tree
            .child(&tree.root, "p:cSld")
            .and_then(|content| tree.child(content, "p:spTree"));
        shapes
            .iter()
            .flat_map(|shapes| tree.children(shapes, "p:sp"))
            .filter_map(|shape| {
                let (group, index, _) = holder_of(tree, shape)?;
                Some(Holder {
                    group,
                    index,
                    base: self.own_base(shape),
                })
            })
            .collect()
    }

    /// The text of the notes, when the part is a slide's notes.
    pub fn notes(&mut self) -> Option<TextBox> {
        let tree = self.tree;
        let shapes = tree.child(tree.child(&tree.root, "p:cSld")?, "p:spTree")?;
        let body = tree
            .children(shapes, "p:sp")
            .find(|shape| holder_of(tree, shape).is_some_and(|(_, _, kind)| kind == "body"))
            .and_then(|shape| tree.child(shape, "p:txBody"))?;
        let notes = self.text(body, &Base::default(), true);
        notes.number.is_some().then_some(notes)
    }
}

/// The background the part `tree` is of states, a slide, a layout or a master.
pub fn background(
    tree: &Tree,
    palette: &Palette,
    relations: &[Relation],
    pictures: &Pictures,
) -> Option<Background> {
    let background = tree.child(tree.child(&tree.root, "p:cSld")?, "p:bg")?;
    if let Some(style) = tree.child(background, "p:bgRef") {
        let color = palette.color_in(tree, style)?;
        return Some(Background {
            color,
            picture: None,
        });
    }
    let properties = tree.child(background, "p:bgPr")?;
    let picture = tree
        .child(properties, "a:blipFill")
        .and_then(|fill| picture_in(tree, fill, relations, pictures));
    let color = fill_of(tree, properties, palette).flatten();
    Some(Background {
        color: color.unwrap_or(WHITE),
        picture,
    })
}

fn picture_in(
    tree: &Tree,
    fill: &Element,
    relations: &[Relation],
    pictures: &Pictures,
) -> Option<usize> {
    let id = tree.attribute(tree.child(fill, "a:blip")?, "r:embed")?;
    let part = relations
        .iter()
        .find(|relation| relation.id == id && relation.kind == "image")?;
    pictures.0.get(&part.target).copied()
}

fn is_hidden(tree: &Tree, element: &Element) -> bool {
    details(tree, element)
        .and_then(|details| tree.child(details, "p:cNvPr"))
        .and_then(|name| switch(tree, name, "hidden"))
        == Some(true)
}

/// The element that names a shape, whatever its kind.
fn details<'e>(tree: &Tree, element: &'e Element) -> Option<&'e Element> {
    element
        .children
        .iter()
        .find(|child| tree.name(child).starts_with("p:nv"))
}

/// Which holder `element` is or fills: its group, its index and its type.
fn holder_of(tree: &Tree, element: &Element) -> Option<(Group, String, String)> {
    let more = tree.child(details(tree, element)?, "p:nvPr")?;
    let holder = tree.child(more, "p:ph")?;
    let kind = tree
        .attribute(holder, "type")
        .unwrap_or_else(|| "obj".to_string());
    let group = match kind.as_str() {
        "title" | "ctrTitle" => Group::Title,
        "dt" => Group::Date,
        "ftr" => Group::Footer,
        "sldNum" => Group::Number,
        _ => Group::Body,
    };
    let index = tree.attribute(holder, "idx");
    Some((group, index.unwrap_or_else(|| "0".to_string()), kind))
}

fn frame_of(tree: &Tree, place: &Element, at: &str, size: &str) -> Option<Frame> {
    let (at, size) = (tree.child(place, at)?, tree.child(place, size)?);
    Some(Frame {
        x: points(tree, at, "x")?,
        y: points(tree, at, "y")?,
        width: points(tree, size, "cx")?.max(0.0),
        height: points(tree, size, "cy")?.max(0.0),
        rotation: 0.0,
    })
}

fn place_of(tree: &Tree, place: &Element) -> Option<Place> {
    let flipped = |name| switch(tree, place, name) == Some(true);
    let turned = number(tree, place, "rot").unwrap_or(0.0);
    Some(Place {
        frame: Frame {
            rotation: (turned / 60_000.0).rem_euclid(360.0),
            ..frame_of(tree, place, "a:off", "a:ext")?
        },
        flips: flipped("flipH") != flipped("flipV"),
    })
}

fn inside(tree: &Tree, place: &Element) -> Option<Inside> {
    Some(Inside {
        outer: place_of(tree, place)?.frame,
        inner: frame_of(tree, place, "a:chOff", "a:chExt")?,
    })
}

fn form_of(tree: &Tree, element: &Element, flips: bool) -> Form {
    let form = tree
        .child(element, "p:spPr")
        .and_then(|properties| tree.child(properties, "a:prstGeom"))
        .and_then(|form| tree.attribute(form, "prst"))
        .unwrap_or_default();
    let is_line = tree.name(element) == "p:cxnSp" || form == "line";
    match form.as_str() {
        _ if is_line && flips => Form::Rising,
        _ if is_line => Form::Falling,
        "ellipse" => Form::Ellipse,
        "roundRect" => Form::Rounded,
        _ => Form::Rectangle,
    }
}

/// `Some(None)` where there is to be none, `None` where nothing is said.
fn fill_of(tree: &Tree, properties: &Element, palette: &Palette) -> Option<Option<u32>> {
    properties
        .children
        .iter()
        .find_map(|child| match tree.name(child) {
            "a:noFill" | "a:blipFill" => Some(None),
            "a:solidFill" => Some(palette.color_in(tree, child)),
            "a:gradFill" => {
                let first = tree.child(child, "a:gsLst")?.children.first()?;
                Some(palette.color_in(tree, first))
            }
            "a:pattFill" => {
                let behind = tree.child(child, "a:bgClr")?;
                Some(palette.color_in(tree, behind))
            }
            _ => None,
        })
}

fn line_of(tree: &Tree, line: &Element, palette: &Palette) -> Option<Option<Line>> {
    let width = points(tree, line, "w").unwrap_or(0.75).clamp(0.0, 200.0);
    let color = fill_of(tree, line, palette)?;
    Some(color.map(|color| Line {
        color,
        width: two_places(width),
    }))
}

fn anchor_of(tree: &Tree, properties: &Element, name: &str) -> Option<Anchor> {
    let anchor = tree.attribute(properties, name)?;
    Some(match anchor.as_str() {
        "ctr" => Anchor::Middle,
        "b" => Anchor::Bottom,
        _ => Anchor::Top,
    })
}

/// The paragraphs of `body` with the looks they have in the end.
fn shown(tree: &Tree, body: &Element, levels: &Levels, palette: &Palette) -> Vec<ShownParagraph> {
    let shrinks = tree
        .child(body, "a:bodyPr")
        .and_then(|properties| tree.child(properties, "a:normAutofit"));
    let part = |name| {
        let part = tree.attribute(shrinks?, name)?;
        super::color::share(&part)
    };
    let scale = part("fontScale").unwrap_or(1.0).clamp(0.01, 1.0);
    let closer = part("lnSpcReduction").unwrap_or(0.0).clamp(0.0, 0.9);
    let mut counts = [0; 9];
    let emphasis = levels.emphasis();
    let mut shown = Vec::new();
    for paragraph in paragraphs(tree, body, &emphasis) {
        let level = usize::from(paragraph.level);
        let own = paragraph
            .properties
            .map(|own| ParagraphLook::read(tree, own, palette))
            .unwrap_or_default();
        // PowerPoint takes no notice of a run's look stated for the whole paragraph.
        let look = ParagraphLook {
            run: RunLook::default(),
            ..own
        }
        .over(&levels.0[level]);
        let looks = |own: Option<&Element>| {
            let run = own
                .map(|own| RunLook::read(tree, own, palette))
                .unwrap_or_default()
                .over(&look.run);
            Look {
                size: two_places(run.size.unwrap_or(USUAL_SIZE).clamp(1.0, 4_000.0) * scale),
                color: run.color.or_else(|| palette.named("tx1")).unwrap_or(BLACK),
                underline: run.underline.unwrap_or(false),
                font: run.font,
            }
        };
        let spans: Vec<ShownSpan> = paragraph
            .pieces
            .iter()
            .filter(|piece| !matches!(&piece.span, Span::Text(text) if text.text.is_empty()))
            .map(|piece| ShownSpan {
                span: piece.span.clone(),
                look: looks(piece.look),
            })
            .collect();
        let is_empty = spans.is_empty();
        let last = paragraph.pieces.last().and_then(|piece| piece.look);
        let typed = looks(last.or(paragraph.end));
        let (bullet, is_number) = match &look.bullet {
            Some(Bullet::Sign(sign)) if !is_empty => (Some(sign.clone()), false),
            Some(Bullet::Number { kind, start }) if !is_empty => {
                counts[level] = match counts[level] {
                    0 => *start,
                    count => count + 1,
                };
                counts[level + 1..].fill(0);
                (Some(numbered(kind, counts[level])), true)
            }
            _ => (None, false),
        };
        if !is_number && !is_empty {
            counts[level..].fill(0);
        }
        shown.push(ShownParagraph {
            level: paragraph.level,
            align: look.align.unwrap_or_default(),
            margin: two_places(look.margin.unwrap_or(0.0)),
            indent: two_places(look.indent.unwrap_or(0.0)),
            before: two_places(match look.before {
                Some(Space::Points(points)) => points,
                Some(Space::Part(part)) => part * typed.size,
                None => 0.0,
            }),
            line: two_places((look.line.unwrap_or(1.0) - closer).max(0.1)),
            bullet,
            numbered: is_number,
            look: typed,
            spans,
        });
    }
    shown
}

pub fn two_places(length: f64) -> f64 {
    if !length.is_finite() {
        return 0.0;
    }
    (length * 100.0).round() / 100.0
}

fn rounded(frame: Frame) -> Frame {
    Frame {
        x: two_places(frame.x),
        y: two_places(frame.y),
        width: two_places(frame.width),
        height: two_places(frame.height),
        rotation: two_places(frame.rotation.rem_euclid(360.0)),
    }
}

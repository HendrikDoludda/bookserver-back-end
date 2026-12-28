//! PowerPoint files made in memory, with a layout, a master and a theme.

use std::io::Cursor;

use super::{
    model::{Paragraph, TextChange},
    patch,
    presentation::Presentation,
};
use crate::office::{
    package::Package,
    text::{Kept, Span, TextLook, TextSpan},
    OfficeError,
};
pub use crate::word::test_files::{part, zip_of};

pub const SPACES: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
    xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
    xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub const SLIDE: &str = "ppt/slides/slide1.xml";
pub const NOTES: &str = "ppt/notesSlides/notesSlide1.xml";

/// The smallest PNG.
pub const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\xcf\xc0\xf0\x1f\0\x05\0\x01\xff\x89\x99=\x1d\0\0\0\0IEND\xaeB`\x82";

pub fn theme() -> String {
    let colors: String = [
        ("dk2", "44546A"),
        ("lt2", "E7E6E6"),
        ("accent1", "4472C4"),
        ("accent2", "ED7D31"),
        ("hlink", "0563C1"),
    ]
    .iter()
    .map(|(name, rgb)| format!("<a:{name}><a:srgbClr val=\"{rgb}\"/></a:{name}>"))
    .collect();
    format!(
        "<a:theme {SPACES}><a:themeElements><a:clrScheme name=\"Office\">\
         <a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1>\
         <a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1>{colors}</a:clrScheme>\
         <a:fontScheme name=\"Office\"><a:majorFont><a:latin typeface=\"Calibri Light\"/></a:majorFont>\
         <a:minorFont><a:latin typeface=\"Calibri\"/></a:minorFont></a:fontScheme></a:themeElements>\
         </a:theme>"
    )
}

/// A shape at `place` (in points), or without a place of its own.
pub fn shape(holder: &str, place: Option<[i64; 4]>, more: &str, body: &str) -> String {
    let place = place.map_or(String::new(), |place| {
        let [x, y, width, height] = place.map(|length| length * 12_700);
        format!(
            "<a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{width}\" cy=\"{height}\"/></a:xfrm>"
        )
    });
    let body = match body {
        "" => String::new(),
        body => format!("<p:txBody>{body}</p:txBody>"),
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"x\"/><p:cNvSpPr/><p:nvPr>{holder}</p:nvPr>\
         </p:nvSpPr><p:spPr>{place}{more}</p:spPr>{body}</p:sp>"
    )
}

pub fn tree(name: &str, shapes: &str, after: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\r\n<p:{name} {SPACES}><p:cSld><p:spTree><p:nvGrpSpPr/><p:grpSpPr/>\
         {shapes}</p:spTree></p:cSld>{after}</p:{name}>"
    )
}

fn master() -> String {
    let shapes = shape(
        "",
        Some([0, 0, 960, 20]),
        "<a:solidFill><a:schemeClr val=\"accent2\"/></a:solidFill>",
        "",
    ) + &shape(
        "<p:ph type=\"title\"/>",
        Some([50, 30, 860, 100]),
        "",
        "<a:bodyPr anchor=\"ctr\"/><a:lstStyle/><a:p><a:r><a:t>Click</a:t></a:r></a:p>",
    ) + &shape(
        "<p:ph type=\"body\" idx=\"1\"/>",
        Some([50, 150, 860, 350]),
        "",
        "<a:bodyPr lIns=\"0\"/><a:lstStyle/><a:p/>",
    );
    let styles = "<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" \
        accent2=\"accent2\" hlink=\"hlink\"/><p:txStyles><p:titleStyle><a:lvl1pPr algn=\"ctr\">\
        <a:lnSpc><a:spcPct val=\"90000\"/></a:lnSpc><a:buNone/><a:defRPr sz=\"4400\" b=\"1\">\
        <a:solidFill><a:schemeClr val=\"tx2\"/></a:solidFill><a:latin typeface=\"+mj-lt\"/></a:defRPr>\
        </a:lvl1pPr></p:titleStyle><p:bodyStyle><a:lvl1pPr marL=\"228600\" indent=\"-228600\">\
        <a:spcBef><a:spcPts val=\"1000\"/></a:spcBef><a:buFont typeface=\"Arial\"/><a:buChar char=\"•\"/>\
        <a:defRPr sz=\"2800\"><a:latin typeface=\"+mn-lt\"/></a:defRPr></a:lvl1pPr>\
        <a:lvl2pPr marL=\"685800\" indent=\"-228600\"><a:buChar char=\"–\"/><a:defRPr sz=\"2400\" i=\"1\"/>\
        </a:lvl2pPr></p:bodyStyle><p:otherStyle><a:lvl1pPr><a:defRPr sz=\"1800\"/></a:lvl1pPr>\
        </p:otherStyle></p:txStyles>";
    tree("sldMaster", &shapes, styles)
}

fn layout() -> String {
    let shapes = shape(
        "<p:ph type=\"title\"/>",
        None,
        "",
        "<a:bodyPr/><a:lstStyle/><a:p/>",
    ) + &shape(
        "<p:ph idx=\"1\"/>",
        Some([50, 150, 400, 350]),
        "",
        "<a:bodyPr/><a:lstStyle><a:lvl1pPr><a:defRPr sz=\"2000\"/></a:lvl1pPr></a:lstStyle><a:p/>",
    ) + &shape(
        "",
        Some([0, 520, 960, 20]),
        "",
        "<a:bodyPr/><a:p><a:r><a:t>Our company</a:t></a:r></a:p>",
    );
    tree("sldLayout", &shapes, "")
}

/// A slide's title and content, as the layout holds them.
pub fn title(paragraphs: &str) -> String {
    let body = format!("<a:bodyPr/><a:lstStyle/>{paragraphs}");
    shape("<p:ph type=\"title\"/>", None, "", &body)
}

pub fn content(paragraphs: &str) -> String {
    let body = format!("<a:bodyPr/><a:lstStyle/>{paragraphs}");
    shape("<p:ph idx=\"1\"/>", None, "", &body)
}

/// A file with a slide of each of `slides`, the first with notes and a picture under `rId9`;
/// `more` adds parts or replaces those of the same name.
pub fn deck_with(slides: &[&str], more: &[(&str, &str)]) -> Vec<u8> {
    let relation = |id: usize, kind: &str, target: &str| {
        format!("<Relationship Id=\"rId{id}\" Type=\"{OFFICE}/{kind}\" Target=\"{target}\"/>")
    };
    let relations = |inner: String| format!("<Relationships>{inner}</Relationships>");
    let ids: String = (1..=slides.len())
        .map(|slide| format!("<p:sldId id=\"{}\" r:id=\"rId{slide}\"/>", 255 + slide))
        .collect();
    let mut parts: Vec<(String, String)> = [
        ("[Content_Types].xml", "<Types></Types>".to_string()),
        (
            "_rels/.rels",
            relations(relation(1, "officeDocument", "ppt/presentation.xml")),
        ),
        (
            "ppt/presentation.xml",
            format!(
                "<p:presentation {SPACES}><p:sldIdLst>{ids}</p:sldIdLst>\
                 <p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:defaultTextStyle><a:lvl1pPr>\
                 <a:defRPr sz=\"1800\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill></a:defRPr>\
                 </a:lvl1pPr></p:defaultTextStyle></p:presentation>"
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            relations(
                (1..=slides.len())
                    .map(|slide| relation(slide, "slide", &format!("slides/slide{slide}.xml")))
                    .collect(),
            ),
        ),
        ("ppt/slideMasters/slideMaster1.xml", master()),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            relations(relation(1, "theme", "../theme/theme1.xml")),
        ),
        ("ppt/slideLayouts/slideLayout1.xml", layout()),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            relations(relation(1, "slideMaster", "../slideMasters/slideMaster1.xml")),
        ),
        ("ppt/theme/theme1.xml", theme()),
        (
            NOTES,
            tree(
                "notes",
                &shape(
                    "<p:ph type=\"body\" idx=\"1\"/>",
                    None,
                    "",
                    "<a:bodyPr/><a:p><a:r><a:t>Say hello</a:t></a:r></a:p>",
                ),
                "",
            ),
        ),
    ]
    .map(|(name, xml)| (name.to_string(), xml))
    .into();
    for (index, shapes) in slides.iter().enumerate() {
        let name = format!("slide{}.xml", index + 1);
        let mut named = relation(1, "slideLayout", "../slideLayouts/slideLayout1.xml");
        if index == 0 {
            named += &relation(2, "notesSlide", "../notesSlides/notesSlide1.xml");
            named += &relation(9, "image", "../media/image1.png");
        }
        parts.push((format!("ppt/slides/{name}"), tree("sld", shapes, "")));
        parts.push((format!("ppt/slides/_rels/{name}.rels"), relations(named)));
    }
    for (name, xml) in more {
        match parts.iter_mut().find(|(part, _)| part == name) {
            Some((_, part)) => *part = xml.to_string(),
            None => parts.push((name.to_string(), xml.to_string())),
        }
    }
    let mut bytes: Vec<(&str, &[u8])> = parts
        .iter()
        .map(|(name, xml)| (name.as_str(), xml.as_bytes()))
        .collect();
    bytes.push(("ppt/media/image1.png", PICTURE));
    zip_of(&bytes)
}

pub fn deck(shapes: &str) -> Vec<u8> {
    deck_with(&[shapes], &[])
}

pub fn opened(file: &[u8]) -> Result<Presentation, OfficeError> {
    Presentation::read(&mut Package::open(Cursor::new(file.to_vec()))?)
}

/// `file` with `changes` saved into it, read back as a save does.
pub fn saved(file: &[u8], changes: Vec<TextChange>) -> Result<Vec<u8>, OfficeError> {
    let mut package = Package::open(Cursor::new(file.to_vec()))?;
    let presentation = Presentation::read(&mut package)?;
    let patch = patch::patch(&mut package, &presentation, changes)?;
    let mut new = Cursor::new(Vec::new());
    package.write(&patch.changes, &mut new).unwrap();
    let new = new.into_inner();
    let mut written = Package::open(Cursor::new(new.clone())).unwrap();
    assert!(
        patch::says(&mut written, &patch).unwrap(),
        "{}",
        part(&new, SLIDE)
    );
    Ok(new)
}

pub fn change(text: usize, paragraphs: Vec<Paragraph>) -> TextChange {
    TextChange {
        slide: 0,
        text,
        paragraphs,
    }
}

pub fn styled(text: &str, bold: bool, italic: bool) -> Span {
    Span::Text(TextSpan {
        text: text.to_string(),
        look: TextLook {
            bold: Some(bold),
            italic: Some(italic),
            ..TextLook::default()
        },
    })
}

pub fn kept(number: usize) -> Span {
    Span::Kept(Kept {
        kept: number,
        kind: Default::default(),
        text: String::new(),
    })
}

pub fn at(level: u8, spans: Vec<Span>) -> Paragraph {
    Paragraph { level, spans }
}

pub fn plain(text: &str) -> Paragraph {
    at(0, vec![styled(text, false, false)])
}

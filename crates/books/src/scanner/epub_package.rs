//! What an EPUB's package document states — its title, authors, description, cover, layout and
//! spine — read once, without the rest of the book.

use std::{
    collections::HashMap,
    io::{Read, Seek},
    str,
};

use percent_encoding::percent_decode_str;
use quick_xml::{
    escape::resolve_predefined_entity,
    events::{BytesStart, Event},
    Reader, XmlVersion,
};
use zip::ZipArchive;

use crate::{book_errors::BookFileError, book_pages};

/// Where every EPUB names its package document.
const CONTAINER: &str = "META-INF/container.xml";

/// The largest `container.xml`, package document or chapter read. A package document lists every
/// file of the book, yet stays below a megabyte even with thousands of chapters.
pub(crate) const MAX_XML_BYTES: u64 = 8 * 1024 * 1024;

/// An item of the package's manifest whose media type is an image's.
struct Image {
    id: String,
    href: String,
    /// Lowercase: media types ignore case.
    media_type: String,
    /// EPUB 3's mark of the cover: `properties="cover-image"`.
    marked_cover: bool,
}

/// What an EPUB's package document states, each as written.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Package {
    /// Where the package document lies in the archive: its hrefs are relative to its folder.
    pub path: String,
    /// Its first `dc:title`.
    pub title: Option<String>,
    /// Its `dc:creator`s whose role is `aut` or not stated, in its order.
    pub creators: Vec<String>,
    /// Its first `dc:description`: often escaped HTML.
    pub description: Option<String>,
    /// The href of the cover picture it names, and the extension its media type gives; `None` when
    /// it names none in a format the app can draw.
    pub cover: Option<(String, &'static str)>,
    /// Whether its pages are laid out fixed — `rendition:layout` `pre-paginated` — not flowing.
    pub fixed_layout: bool,
    /// The archive entries of its reading order: those its spine lists, but those it marks
    /// `linear="no"`, which a reader leaves out, and an href leading out of the archive.
    pub reading_order: Vec<String>,
}

/// What the package document of the EPUB `archive` holds states.
pub(crate) fn read<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<Package, BookFileError> {
    let container = book_pages::read_entry(archive, CONTAINER, MAX_XML_BYTES)?;
    let Some(path) = package_path(str::from_utf8(&container)?)? else {
        return Err(BookFileError::EpubWithoutPackage);
    };
    let document = book_pages::read_entry(archive, &path, MAX_XML_BYTES)?;
    let xml = str::from_utf8(&document)?;
    let cover =
        named_cover(xml)?.and_then(|image| Some((image.href, extension_for(&image.media_type)?)));
    let reading_order = spine_in(xml)?
        .iter()
        .filter(|itemref| itemref.linear)
        .filter_map(|itemref| entry_name(&path, &itemref.href))
        .collect();
    Ok(Package {
        title: first_text(xml, b"title")?,
        creators: authors_in(xml)?,
        description: first_text(xml, b"description")?,
        cover,
        fixed_layout: fixed_layout_in(xml)?,
        reading_order,
        path,
    })
}

/// The cover picture `package` names, read from `archive`, and the extension of its type; `None`
/// when it names none the app can draw.
pub(crate) fn cover_picture<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    package: &Package,
) -> Result<Option<(Vec<u8>, &'static str)>, BookFileError> {
    let Some((href, extension)) = &package.cover else {
        return Ok(None);
    };
    let entry = entry_name(&package.path, href)
        .ok_or_else(|| BookFileError::EpubCoverHref(href.clone()))?;
    let image = book_pages::read_entry(archive, &entry, book_pages::MAX_PAGE_BYTES)?;
    Ok(Some((image, extension)))
}

/// The text of the package document's first element named `name` — `dc:description`, `dc:title` —
/// its entities resolved and its CDATA kept — often escaped HTML, which the caller makes plain text
/// of; `None` without one.
fn first_text(xml: &str, name: &[u8]) -> Result<Option<String>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    // How many elements deep inside the element the reader is; `None` outside it.
    let mut depth: Option<usize> = None;
    let mut text = String::new();
    loop {
        match reader.read_event()? {
            Event::Start(element) => match depth.as_mut() {
                Some(depth) => *depth += 1,
                None if element.local_name().as_ref() == name => depth = Some(0),
                None => {}
            },
            Event::Text(part) if depth.is_some() => text.push_str(&part.decode()?),
            Event::CData(part) if depth.is_some() => text.push_str(&part.decode()?),
            Event::GeneralRef(reference) if depth.is_some() => {
                if let Some(character) = reference.resolve_char_ref()? {
                    text.push(character);
                } else if let Some(entity) = resolve_predefined_entity(&reference.decode()?) {
                    text.push_str(entity);
                }
            }
            Event::End(_) => match depth.as_mut() {
                Some(0) => return Ok(Some(text)),
                Some(depth) => *depth -= 1,
                None => {}
            },
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

/// What the package document's text is being read for.
enum Reading {
    /// A `dc:creator`, its `id` and the role its own attribute states.
    Creator {
        id: Option<String>,
        role: Option<String>,
    },
    /// An EPUB 3 `<meta property="role">`, naming the role of the creator its `refines` points to.
    Role { refines: String },
}

/// The creators of the package document `xml` whose role is `aut` or not stated, each as written.
/// A role comes from the creator's own `role` attribute (EPUB 2) or a `<meta property="role">`
/// that refines it (EPUB 3), which wins.
fn authors_in(xml: &str) -> Result<Vec<String>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut creators = Vec::new();
    let mut roles = HashMap::new();
    let mut reading = None;
    let mut text = String::new();
    loop {
        match reader.read_event()? {
            Event::Start(element) => match element.local_name().as_ref() {
                b"creator" => {
                    reading = Some(Reading::Creator {
                        id: attribute(&element, "id")?,
                        role: role_attribute(&element)?,
                    });
                    text.clear();
                }
                b"meta" if attribute(&element, "property")?.as_deref() == Some("role") => {
                    reading = attribute(&element, "refines")?.map(|refines| Reading::Role {
                        refines: refines.trim_start_matches('#').to_string(),
                    });
                    text.clear();
                }
                _ => {}
            },
            Event::Text(part) if reading.is_some() => text.push_str(&part.decode()?),
            Event::GeneralRef(reference) if reading.is_some() => {
                if let Some(character) = reference.resolve_char_ref()? {
                    text.push(character);
                } else if let Some(entity) = resolve_predefined_entity(&reference.decode()?) {
                    text.push_str(entity);
                }
            }
            Event::End(_) => match reading.take() {
                Some(Reading::Creator { id, role }) => creators.push((id, role, text.clone())),
                Some(Reading::Role { refines }) => {
                    roles.insert(refines, text.clone());
                }
                None => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(creators
        .into_iter()
        .filter(|(id, role, _)| {
            let refined = id.as_ref().and_then(|id| roles.get(id));
            refined
                .or(role.as_ref())
                .is_none_or(|role| role.trim().eq_ignore_ascii_case("aut"))
        })
        .map(|(_, _, name)| name)
        .collect())
}

/// The value of an attribute named `role` in any namespace, as EPUB 2 writes `opf:role`.
fn role_attribute(element: &BytesStart) -> Result<Option<String>, quick_xml::Error> {
    for found in element.attributes() {
        let found = found.map_err(quick_xml::Error::from)?;
        if found.key.local_name().as_ref() == b"role" {
            return Ok(Some(
                found
                    .normalized_value(XmlVersion::Implicit1_0)?
                    .into_owned(),
            ));
        }
    }
    Ok(None)
}

/// The package document's path in the archive: the `full-path` of the first `rootfile` that
/// `container.xml` lists.
fn package_path(xml: &str) -> Result<Option<String>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event()? {
            Event::Start(element) | Event::Empty(element)
                if element.local_name().as_ref() == b"rootfile" =>
            {
                if let Some(path) = attribute(&element, "full-path")? {
                    return Ok(Some(path));
                }
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

/// The image the package document names as the cover: EPUB 3's `cover-image` item, else the item
/// EPUB 2's `<meta name="cover">` names, else the first image whose id says cover.
fn named_cover(xml: &str) -> Result<Option<Image>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut images = Vec::new();
    let mut cover_id = None;
    loop {
        match reader.read_event()? {
            Event::Start(element) | Event::Empty(element) => match element.local_name().as_ref() {
                b"item" => {
                    if let Some(image) = image_item(&element)? {
                        images.push(image);
                    }
                }
                b"meta"
                    if cover_id.is_none()
                        && attribute(&element, "name")?.as_deref() == Some("cover") =>
                {
                    cover_id = attribute(&element, "content")?;
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    let chosen = images
        .iter()
        .position(|image| image.marked_cover)
        .or_else(|| {
            let id = cover_id.as_deref()?;
            images.iter().position(|image| image.id == id)
        })
        .or_else(|| {
            images
                .iter()
                .position(|image| image.id.to_lowercase().contains("cover"))
        });
    Ok(chosen.map(|index| images.swap_remove(index)))
}

/// The manifest item `element` when it is an image; `None` for any other.
fn image_item(element: &BytesStart) -> Result<Option<Image>, quick_xml::Error> {
    let media_type = attribute(element, "media-type")?
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if !media_type.starts_with("image/") {
        return Ok(None);
    }
    let Some(href) = attribute(element, "href")? else {
        return Ok(None);
    };
    let marked_cover = attribute(element, "properties")?.is_some_and(|properties| {
        properties
            .split_ascii_whitespace()
            .any(|property| property == "cover-image")
    });
    Ok(Some(Image {
        id: attribute(element, "id")?.unwrap_or_default(),
        href,
        media_type,
        marked_cover,
    }))
}

/// One item the spine lists: its manifest item's href, as written, and whether it stands in the
/// reading order — unless the spine marks it `linear="no"`.
struct Itemref {
    href: String,
    linear: bool,
}

/// The items the package document's spine lists, in its order; an `itemref` naming no item is
/// left out.
fn spine_in(xml: &str) -> Result<Vec<Itemref>, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut hrefs = HashMap::new();
    let mut order = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(element) | Event::Empty(element) => match element.local_name().as_ref() {
                b"item" => {
                    if let (Some(id), Some(href)) =
                        (attribute(&element, "id")?, attribute(&element, "href")?)
                    {
                        hrefs.insert(id, href);
                    }
                }
                b"itemref" => {
                    if let Some(idref) = attribute(&element, "idref")? {
                        let linear = attribute(&element, "linear")?.as_deref() != Some("no");
                        order.push((idref, linear));
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(order
        .into_iter()
        .filter_map(|(idref, linear)| {
            Some(Itemref {
                href: hrefs.get(&idref)?.clone(),
                linear,
            })
        })
        .collect())
}

/// Whether the package document lays its pages out fixed: its `<meta property="rendition:layout">`
/// states `pre-paginated`.
fn fixed_layout_in(xml: &str) -> Result<bool, quick_xml::Error> {
    let mut reader = Reader::from_str(xml);
    let mut in_layout = false;
    let mut text = String::new();
    loop {
        match reader.read_event()? {
            Event::Start(element) if element.local_name().as_ref() == b"meta" => {
                // A `refines` makes it a property of one item, not of the book.
                in_layout = attribute(&element, "property")?.as_deref() == Some("rendition:layout")
                    && attribute(&element, "refines")?.is_none();
                text.clear();
            }
            Event::Text(part) if in_layout => text.push_str(&part.decode()?),
            Event::End(_) if in_layout => return Ok(text.trim() == "pre-paginated"),
            Event::Eof => return Ok(false),
            _ => {}
        }
    }
}

/// The value of the attribute `name`, its escapes such as `&amp;` resolved.
fn attribute(element: &BytesStart, name: &str) -> Result<Option<String>, quick_xml::Error> {
    match element.try_get_attribute(name)? {
        Some(found) => Ok(Some(
            found
                .normalized_value(XmlVersion::Implicit1_0)?
                .into_owned(),
        )),
        None => Ok(None),
    }
}

/// The extension of a cover of `media_type`; `None` for any other type, such as SVG, which the
/// app can't draw and which can carry script.
fn extension_for(media_type: &str) -> Option<&'static str> {
    match media_type {
        // `image/jpg` isn't a registered type, but EPUB tools write it.
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

/// The archive entry that `href`, a URL in the package document at `package`, points to: resolved
/// against the package's folder and percent-decoded. `None` when it climbs out of the archive, or
/// its bytes decode to no text.
fn entry_name(package: &str, href: &str) -> Option<String> {
    let href = percent_decode_str(href).decode_utf8().ok()?;
    let folder = package.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut parts = Vec::new();
    for part in folder.split('/').chain(href.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        book_errors::PageError,
        test_support::{package_document, BookFiles},
    };
    use bookserver_core::test_support::TempDir;

    const COVER: &[u8] = b"the cover";
    const OTHER: &[u8] = b"another picture";

    /// The cover of an EPUB whose package document, at `OEBPS/content.opf`, lists `metadata` and
    /// `manifest`, and which holds `files`.
    fn cover_of(
        metadata: &str,
        manifest: &str,
        files: &[(&str, &[u8])],
    ) -> Option<(Vec<u8>, &'static str)> {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "Dune.epub",
            "OEBPS/content.opf",
            &package_document(metadata, manifest),
            files,
        );
        cover_of_book(&epub).unwrap()
    }

    /// The cover the EPUB at `path` names, read as the scan reads it: its package document first.
    fn cover_of_book(
        path: &std::path::Path,
    ) -> Result<Option<(Vec<u8>, &'static str)>, BookFileError> {
        let mut archive = book_pages::open_archive(path)?;
        let package = read(&mut archive)?;
        cover_picture(&mut archive, &package)
    }

    #[test]
    fn epub_3s_cover_image_item_is_the_cover_wherever_the_manifest_lists_it() {
        let cover = cover_of(
            r#"<meta name="cover" content="ornament"/>"#,
            r#"<item id="ornament" href="images/ornament.png" media-type="image/png"/>
               <item id="cover-old" href="images/old.png" media-type="image/png"/>
               <item id="front" href="images/front.jpg" media-type="image/jpeg" properties="svg cover-image"/>"#,
            &[
                ("OEBPS/images/ornament.png", OTHER),
                ("OEBPS/images/old.png", OTHER),
                ("OEBPS/images/front.jpg", COVER),
            ],
        );

        assert_eq!(cover, Some((COVER.to_vec(), "jpg")));
    }

    #[test]
    fn epub_2s_cover_meta_names_the_cover_item_also_with_prefixed_elements() {
        let cover = cover_of(
            r#"<opf:meta name="cover" content="image-2"/>"#,
            r#"<opf:item id="image-1" href="one.png" media-type="image/png"/>
               <opf:item id="cover-old" href="old.png" media-type="image/png"/>
               <opf:item id="image-2" href="two.gif" media-type="image/gif"/>"#,
            &[
                ("OEBPS/one.png", OTHER),
                ("OEBPS/old.png", OTHER),
                ("OEBPS/two.gif", COVER),
            ],
        );

        assert_eq!(cover, Some((COVER.to_vec(), "gif")));
    }

    #[test]
    fn when_nothing_names_a_cover_image_the_first_image_whose_id_says_cover_is_taken() {
        // The meta names the cover page, which is no image, so it names no cover image.
        let cover = cover_of(
            r#"<meta name="cover" content="cover"/>"#,
            r#"<item id="cover" href="cover.xhtml" media-type="application/xhtml+xml"/>
               <item id="logo" href="logo.png" media-type="image/png"/>
               <item id="Book-Cover" href="art.webp" media-type="image/webp"/>
               <item id="cover-back" href="back.png" media-type="image/png"/>"#,
            &[
                ("OEBPS/logo.png", OTHER),
                ("OEBPS/art.webp", COVER),
                ("OEBPS/back.png", OTHER),
            ],
        );

        assert_eq!(cover, Some((COVER.to_vec(), "webp")));
    }

    #[test]
    fn a_book_that_names_no_cover_image_has_none() {
        for (metadata, manifest) in [
            ("", ""),
            (
                "",
                r#"<item id="logo" href="logo.png" media-type="image/png"/>"#,
            ),
            (
                r#"<meta name="cover" content="title"/>"#,
                r#"<item id="title" href="title.xhtml" media-type="application/xhtml+xml"/>
                   <item id="logo" href="logo.png" media-type="image/png"/>"#,
            ),
        ] {
            assert_eq!(
                cover_of(metadata, manifest, &[("OEBPS/logo.png", OTHER)]),
                None,
                "{metadata} {manifest}"
            );
        }
    }

    #[test]
    fn a_named_cover_the_app_cant_draw_gives_none_and_no_other_image_stands_in() {
        for media_type in ["image/svg+xml", "image/tiff"] {
            let manifest = format!(
                r#"<item id="front" href="front.img" media-type="{media_type}" properties="cover-image"/>
                   <item id="cover-jpg" href="fallback.jpg" media-type="image/jpeg"/>"#
            );
            assert_eq!(
                cover_of(
                    "",
                    &manifest,
                    &[("OEBPS/front.img", COVER), ("OEBPS/fallback.jpg", OTHER)]
                ),
                None,
                "{media_type}"
            );
        }
    }

    #[test]
    fn the_media_type_in_any_case_gives_the_extension() {
        for (media_type, extension) in [
            ("image/jpeg", "jpg"),
            ("image/jpg", "jpg"),
            ("IMAGE/PNG", "png"),
            (" image/gif ", "gif"),
            ("image/webp", "webp"),
        ] {
            let manifest = format!(
                r#"<item id="front" href="front" media-type="{media_type}" properties="cover-image"/>"#
            );
            assert_eq!(
                cover_of("", &manifest, &[("OEBPS/front", COVER)]),
                Some((COVER.to_vec(), extension)),
                "{media_type}"
            );
        }
    }

    #[test]
    fn an_href_is_resolved_against_the_package_folder_and_percent_decoded() {
        for (package, href, entry) in [
            (
                "OEBPS/content.opf",
                "images/front.jpg",
                "OEBPS/images/front.jpg",
            ),
            ("content.opf", "front.jpg", "front.jpg"),
            (
                "OEBPS/content.opf",
                "../Images/Front%20Cover.jpg",
                "Images/Front Cover.jpg",
            ),
            (
                "OPS/package/content.opf",
                "./../img/%C3%BCber.jpg",
                "OPS/img/über.jpg",
            ),
        ] {
            assert_eq!(entry_name(package, href).as_deref(), Some(entry), "{href}");
        }
    }

    #[test]
    fn an_href_that_climbs_out_of_the_book_or_decodes_to_no_text_names_no_entry() {
        for (package, href) in [
            ("OEBPS/content.opf", "../../front.jpg"),
            ("content.opf", "../front.jpg"),
            ("OEBPS/content.opf", "front%FF.jpg"),
        ] {
            assert_eq!(entry_name(package, href), None, "{href}");
        }
    }

    #[test]
    fn a_cover_beside_the_package_folder_is_read_by_its_escaped_and_encoded_name() {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "Dune.epub",
            "OEBPS/content.opf",
            &package_document(
                "",
                r#"<item id="front" href="../Images/Front%20Cover&amp;Back.png" media-type="image/png" properties="cover-image"/>"#,
            ),
            &[("Images/Front Cover&Back.png", COVER)],
        );

        assert_eq!(cover_of_book(&epub).unwrap(), Some((COVER.to_vec(), "png")));
    }

    #[test]
    fn a_byte_order_mark_and_html_entities_in_the_metadata_dont_hide_the_cover() {
        let document = package_document(
            "<dc:description>Caf&eacute; au lait&nbsp;&amp; more</dc:description>",
            r#"<item id="front" href="front.png" media-type="image/png" properties="cover-image"/>"#,
        );
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "Dune.epub",
            "OEBPS/content.opf",
            &format!("\u{feff}{document}"),
            &[("OEBPS/front.png", COVER)],
        );

        assert_eq!(cover_of_book(&epub).unwrap(), Some((COVER.to_vec(), "png")));
    }

    #[test]
    fn a_broken_book_is_an_error_that_says_what_broke() {
        let dir = TempDir::new();
        let cover_item = r#"<item id="front" href="front.png" media-type="image/png" properties="cover-image"/>"#;
        let missing_package =
            br#"<container><rootfiles><rootfile full-path="OEBPS/gone.opf"/></rootfiles></container>"#;
        for book in [
            dir.write("not-a-zip.epub", b"plain text"),
            dir.write_cbz(
                "no-container.epub",
                &[("mimetype", b"application/epub+zip")],
            ),
            dir.write_cbz(
                "no-package.epub",
                &[("META-INF/container.xml", missing_package)],
            ),
            dir.write_epub(
                "missing-cover.epub",
                "content.opf",
                &package_document("", cover_item),
                &[],
            ),
        ] {
            assert!(
                matches!(
                    cover_of_book(&book),
                    Err(BookFileError::Pages(PageError::Archive(_)))
                ),
                "{book:?}"
            );
        }

        let outside = dir.write_epub(
            "outside.epub",
            "content.opf",
            &package_document(
                "",
                r#"<item id="front" href="../front.png" media-type="image/png" properties="cover-image"/>"#,
            ),
            &[("front.png", COVER)],
        );
        assert!(matches!(
            cover_of_book(&outside),
            Err(BookFileError::EpubCoverHref(href)) if href == "../front.png"
        ));

        let no_rootfile = dir.write_cbz(
            "no-rootfile.epub",
            &[(
                "META-INF/container.xml",
                b"<container><rootfiles/></container>",
            )],
        );
        assert!(matches!(
            cover_of_book(&no_rootfile),
            Err(BookFileError::EpubWithoutPackage)
        ));

        let unclosed_container = dir.write_cbz(
            "unclosed-container.epub",
            &[(
                "META-INF/container.xml",
                b"<container><rootfiles></container>",
            )],
        );
        let unclosed_package = dir.write_epub(
            "unclosed-package.epub",
            "content.opf",
            &format!("<package><manifest>{cover_item}</package>"),
            &[("front.png", COVER)],
        );
        for book in [unclosed_container, unclosed_package] {
            assert!(
                matches!(cover_of_book(&book), Err(BookFileError::Xml(_))),
                "{book:?}"
            );
        }

        let not_utf8 = dir.write_cbz(
            "not-utf8.epub",
            &[("META-INF/container.xml", &[0xff, 0xfe, 0x3c, 0x00])],
        );
        assert!(matches!(
            cover_of_book(&not_utf8),
            Err(BookFileError::NotUtf8(_))
        ));
    }

    fn authors(metadata: &str) -> Vec<String> {
        authors_in(&package_document(metadata, "")).unwrap()
    }

    #[test]
    fn every_creator_without_a_role_is_an_author_in_order() {
        assert_eq!(
            authors(
                r#"<dc:creator id="pub-creator1">Scott F. Fitzgerald</dc:creator>
                   <dc:creator>Zelda Fitzgerald</dc:creator>"#
            ),
            ["Scott F. Fitzgerald", "Zelda Fitzgerald"]
        );
        assert_eq!(authors(""), Vec::<String>::new());
    }

    #[test]
    fn an_epub_2_role_attribute_keeps_the_authors_and_leaves_out_the_others() {
        assert_eq!(
            authors(
                r#"<dc:creator opf:role="aut" opf:file-as="Austen, Jane">Jane Austen</dc:creator>
                   <dc:creator opf:role="ill">Hugh Thomson</dc:creator>
                   <dc:creator opf:role=" AUT ">Second Author</dc:creator>
                   <dc:creator opf:role="trl">A Translator</dc:creator>"#
            ),
            ["Jane Austen", "Second Author"]
        );
    }

    #[test]
    fn an_epub_3_role_refining_a_creator_decides_and_wins_over_its_own_attribute() {
        assert_eq!(
            authors(
                r##"<dc:creator id="a">Makoto Yukimura</dc:creator>
                    <meta refines="#a" property="role" scheme="marc:relators">aut</meta>
                    <dc:creator id="b">An Editor</dc:creator>
                    <meta refines="#b" property="role" scheme="marc:relators">edt</meta>
                    <dc:creator id="c" opf:role="ill">Named Twice</dc:creator>
                    <meta refines="#c" property="role">aut</meta>
                    <dc:creator id="d">No Meta</dc:creator>
                    <meta property="role">aut</meta>"##
            ),
            ["Makoto Yukimura", "Named Twice", "No Meta"]
        );
    }

    #[test]
    fn a_creator_s_entities_are_resolved() {
        assert_eq!(
            authors(r#"<dc:creator>Tom &amp; Jerry &#233;crivains &#x41;</dc:creator>"#),
            ["Tom & Jerry écrivains A"]
        );
    }

    fn described(metadata: &str) -> Option<String> {
        first_text(&package_document(metadata, ""), b"description").unwrap()
    }

    fn titled(metadata: &str) -> Option<String> {
        first_text(&package_document(metadata, ""), b"title").unwrap()
    }

    #[test]
    fn the_first_title_is_read_with_its_entities_and_a_book_without_one_has_none() {
        assert_eq!(
            titled(
                r#"<dc:title id="main">Dune &amp; Desert: &#201;dition</dc:title>
                   <dc:title id="sub">A second title</dc:title>"#
            )
            .as_deref(),
            Some("Dune & Desert: Édition")
        );
        assert_eq!(
            titled("<dc:title><![CDATA[Messiah <i>II</i>]]></dc:title>").as_deref(),
            Some("Messiah <i>II</i>")
        );
        assert_eq!(titled("<dc:title/>"), None);
        assert_eq!(titled(r#"<dc:creator>Frank Herbert</dc:creator>"#), None);
    }

    #[test]
    fn the_package_of_an_epub_on_disk_states_everything_in_one_read() {
        let dir = TempDir::new();
        let epub = dir.write_epub(
            "dune.epub",
            "OEBPS/content.opf",
            &package_document(
                r#"<dc:title>Dune</dc:title>
                   <dc:creator>Frank Herbert</dc:creator>
                   <dc:description>Spice.</dc:description>"#,
                r#"<item id="front" href="images/front.jpg" media-type="image/jpeg" properties="cover-image"/>"#,
            ),
            &[("OEBPS/images/front.jpg", COVER)],
        );
        let mut archive = book_pages::open_archive(&epub).unwrap();

        let package = read(&mut archive).unwrap();

        assert_eq!(
            package,
            Package {
                path: "OEBPS/content.opf".to_string(),
                title: Some("Dune".to_string()),
                creators: vec!["Frank Herbert".to_string()],
                description: Some("Spice.".to_string()),
                cover: Some(("images/front.jpg".to_string(), "jpg")),
                fixed_layout: false,
                reading_order: vec!["OEBPS/chapter.xhtml".to_string()],
            }
        );
        assert_eq!(
            cover_picture(&mut archive, &package).unwrap(),
            Some((COVER.to_vec(), "jpg")),
            "the cover from the archive already open"
        );
        let silent = dir.write_epub("silent.epub", "content.opf", &package_document("", ""), &[]);
        let package = read(&mut book_pages::open_archive(&silent).unwrap()).unwrap();
        assert_eq!(
            (package.title, package.creators, package.description),
            (None, vec![], None)
        );
    }

    #[test]
    fn the_spine_lists_its_items_in_its_order_resolved_against_the_package_folder() {
        let xml = r#"<package><manifest>
              <item id="two" href="Text/Chapter%202.xhtml" media-type="application/xhtml+xml"/>
              <item id="one" href="Text/one.xhtml" media-type="application/xhtml+xml"/>
              <item id="notes" href="../Notes/notes.xhtml" media-type="application/xhtml+xml"/>
              <item id="away" href="../../away.xhtml" media-type="application/xhtml+xml"/>
            </manifest>
            <spine><itemref idref="one"/><itemref idref="two" linear="yes"/>
              <itemref idref="missing"/><itemref idref="notes" linear="no"/>
              <itemref idref="away"/></spine></package>"#;

        let itemrefs = spine_in(xml).unwrap();
        let hrefs: Vec<&str> = itemrefs.iter().map(|item| item.href.as_str()).collect();
        let entries: Vec<String> = hrefs
            .iter()
            .filter_map(|href| entry_name("OEBPS/content.opf", href))
            .collect();

        assert_eq!(
            hrefs,
            [
                "Text/one.xhtml",
                "Text/Chapter%202.xhtml",
                "../Notes/notes.xhtml",
                "../../away.xhtml"
            ],
            "an itemref naming no item is left out"
        );
        assert_eq!(
            itemrefs.iter().map(|item| item.linear).collect::<Vec<_>>(),
            [true, true, false, true],
            "only linear=\"no\" stands outside the reading order"
        );
        assert_eq!(
            entries,
            [
                "OEBPS/Text/one.xhtml",
                "OEBPS/Text/Chapter 2.xhtml",
                "Notes/notes.xhtml"
            ],
            "one leading out of the archive is left out"
        );
    }

    #[test]
    fn a_book_is_fixed_layout_only_when_its_rendition_layout_is_pre_paginated() {
        let layout = |metadata: &str| fixed_layout_in(&package_document(metadata, "")).unwrap();

        assert!(layout(
            r#"<meta property="rendition:layout">pre-paginated</meta>"#
        ));
        assert!(layout(
            r#"<meta property="rendition:layout"> pre-paginated </meta>"#
        ));
        assert!(!layout(
            r#"<meta property="rendition:layout">reflowable</meta>"#
        ));
        assert!(!layout(
            r##"<meta refines="#page-1" property="rendition:layout">pre-paginated</meta>"##
        ));
        assert!(!layout(
            r#"<meta property="rendition:orientation">pre-paginated</meta>"#
        ));
        assert!(!layout(""));
    }

    #[test]
    fn the_first_description_is_read_with_its_entities_cdata_and_inner_markup_as_text() {
        assert_eq!(
            described(
                r#"<dc:description>Paul &amp; the &lt;b&gt;spice&lt;/b&gt; &#233;</dc:description>
                   <dc:description>A second one</dc:description>"#
            )
            .as_deref(),
            Some("Paul & the <b>spice</b> é")
        );
        assert_eq!(
            described("<dc:description><![CDATA[<p>Arrakis</p>]]></dc:description>").as_deref(),
            Some("<p>Arrakis</p>")
        );
        assert_eq!(
            described("<dc:description>Desert <i>planet</i> tale</dc:description>").as_deref(),
            Some("Desert planet tale"),
            "an inner element doesn't end it"
        );
        assert_eq!(described("<dc:description/>"), None);
        assert_eq!(described(""), None);
    }
}

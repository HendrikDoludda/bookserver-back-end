//! An XML text as a tree of byte ranges in it, so a change can replace one element and leave every
//! other byte alone.

use std::{borrow::Cow, ops::Range};

use quick_xml::{escape, events::Event, Reader};

use super::OfficeError;

/// Far deeper than a real document nests; dropping and walking the tree recurses.
const MAX_DEPTH: usize = 200;

/// More than a part of the size read holds in practice; each takes several times its length.
const MAX_ELEMENTS: usize = 2_000_000;

#[derive(Debug, Clone)]
pub struct Element {
    /// With its tags.
    pub range: Range<usize>,
    /// Between its tags; empty for `<a/>`.
    pub inner: Range<usize>,
    name: Range<usize>,
    pub children: Vec<Element>,
}

#[derive(Debug)]
pub struct Tree<'a> {
    pub source: &'a str,
    pub root: Element,
}

impl<'a> Tree<'a> {
    pub fn parse(source: &'a str) -> Result<Tree<'a>, OfficeError> {
        let mut reader = Reader::from_str(source);
        let mut open: Vec<Element> = Vec::new();
        let mut root = None;
        let mut count = 0;
        loop {
            let start = reader.buffer_position() as usize;
            let event = reader.read_event().map_err(|_| OfficeError::Unreadable)?;
            let end = reader.buffer_position() as usize;
            if matches!(event, Event::Start(_) | Event::Empty(_)) {
                count += 1;
                if count > MAX_ELEMENTS {
                    return Err(OfficeError::TooLarge);
                }
            }
            let started = |name_length: usize| Element {
                range: start..end,
                inner: end..end,
                name: start + 1..start + 1 + name_length,
                children: Vec::new(),
            };
            let closed = match event {
                Event::Start(tag) => {
                    if open.len() == MAX_DEPTH {
                        return Err(OfficeError::Unreadable);
                    }
                    open.push(started(tag.name().as_ref().len()));
                    continue;
                }
                Event::Empty(tag) => started(tag.name().as_ref().len()),
                Event::End(_) => {
                    let mut element = open.pop().ok_or(OfficeError::Unreadable)?;
                    element.inner.end = start;
                    element.range.end = end;
                    element
                }
                // No Office file has one, and what it could declare would change what the rest means.
                Event::DocType(_) => return Err(OfficeError::Unreadable),
                Event::Eof => break,
                _ => continue,
            };
            match open.last_mut() {
                Some(parent) => parent.children.push(closed),
                None if root.is_none() => root = Some(closed),
                None => return Err(OfficeError::Unreadable),
            }
        }
        match (root, open.is_empty()) {
            (Some(root), true) => Ok(Tree { source, root }),
            _ => Err(OfficeError::Unreadable),
        }
    }

    pub fn name(&self, element: &Element) -> &'a str {
        &self.source[element.name.clone()]
    }

    /// `element` as it stands, with its tags.
    pub fn raw(&self, element: &Element) -> &'a str {
        &self.source[element.range.clone()]
    }

    /// Its start tag, `>` or `/>` included.
    pub fn start_tag(&self, element: &Element) -> &'a str {
        &self.source[element.range.start..element.inner.start]
    }

    pub fn child<'e>(&self, element: &'e Element, name: &str) -> Option<&'e Element> {
        self.children(element, name).next()
    }

    pub fn children<'e, 's>(
        &'s self,
        element: &'e Element,
        name: &'s str,
    ) -> impl Iterator<Item = &'e Element> + use<'e, 's, 'a> {
        element
            .children
            .iter()
            .filter(move |child| self.name(child) == name)
    }

    pub fn attribute(&self, element: &Element, name: &str) -> Option<String> {
        let mut reader = Reader::from_str(self.start_tag(element));
        let (Ok(Event::Start(tag)) | Ok(Event::Empty(tag))) = reader.read_event() else {
            return None;
        };
        let found = tag
            .attributes()
            .flatten()
            .find(|attribute| attribute.key.as_ref() == name.as_bytes())?;
        let raw = std::str::from_utf8(&found.value).ok()?;
        Some(escape::unescape(raw).ok()?.into_owned())
    }

    /// Every attribute of `element`, by its name with its prefix.
    pub fn attributes(&self, element: &Element) -> Vec<(String, String)> {
        let mut reader = Reader::from_str(self.start_tag(element));
        let (Ok(Event::Start(tag)) | Ok(Event::Empty(tag))) = reader.read_event() else {
            return Vec::new();
        };
        let read = |attribute: quick_xml::events::attributes::Attribute| {
            let name = std::str::from_utf8(attribute.key.as_ref()).ok()?;
            let raw = std::str::from_utf8(&attribute.value).ok()?;
            Some((name.to_string(), escape::unescape(raw).ok()?.into_owned()))
        };
        tag.attributes().flatten().filter_map(read).collect()
    }

    /// The `w:val` of the child `name`.
    pub fn value_of(&self, element: &Element, name: &str) -> Option<String> {
        self.attribute(self.child(element, name)?, "w:val")
    }

    /// Whether the child `name`, a switch, is there and on.
    pub fn is_on(&self, element: &Element, name: &str) -> bool {
        self.child(element, name).is_some_and(|switch| {
            !matches!(
                self.attribute(switch, "w:val").as_deref(),
                Some("0" | "false" | "off" | "none")
            )
        })
    }

    /// The text directly in `element`; `None` when it holds more than plain text.
    pub fn text(&self, element: &Element) -> Option<Cow<'a, str>> {
        let raw = &self.source[element.inner.clone()];
        match raw.contains('<') {
            true => None,
            false => escape::unescape(raw).ok(),
        }
    }

    /// `element` and everything in it, in reading order.
    pub fn walk<'e>(&self, element: &'e Element, visit: &mut impl FnMut(&'e Element)) {
        visit(element);
        for child in &element.children {
            self.walk(child, visit);
        }
    }
}

/// The start tag `tag` with its attribute `name` as `value`, or without it for `None`.
pub fn with_attribute(tag: &str, name: &str, value: Option<&str>) -> Result<String, OfficeError> {
    let mut reader = Reader::from_str(tag);
    let (Ok(Event::Start(start)) | Ok(Event::Empty(start))) = reader.read_event() else {
        return Err(OfficeError::Unreadable);
    };
    let mut written = format!("<{}", String::from_utf8_lossy(start.name().as_ref()));
    let mut value = value.map(|value| escape::escape(value).into_owned());
    let mut push = |name: &str, value: &str| {
        written.push_str(&format!(" {name}=\"{}\"", value.replace('"', "&quot;")));
    };
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|_| OfficeError::Unreadable)?;
        let key = String::from_utf8_lossy(attribute.key.as_ref());
        if key != name {
            push(&key, &String::from_utf8_lossy(&attribute.value));
        } else if let Some(value) = value.take() {
            push(name, &value);
        }
    }
    if let Some(value) = value {
        push(name, &value);
    }
    written.push_str(if tag.ends_with("/>") { "/>" } else { ">" });
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attribute_is_set_added_and_taken_out_with_the_others_as_they_were() {
        for (tag, value, expected) in [
            ("<c r='A1' s=\"1\"/>", Some("2"), "<c r=\"A1\" s=\"2\"/>"),
            (
                "<c a=\"&lt;\" r='say \"x\"'>",
                Some("2"),
                "<c a=\"&lt;\" r=\"say &quot;x&quot;\" s=\"2\">",
            ),
            ("<c s=\"1\" r=\"A1\">", None, "<c r=\"A1\">"),
            ("<c>", Some("a\"&"), "<c s=\"a&quot;&amp;\">"),
        ] {
            assert_eq!(with_attribute(tag, "s", value).unwrap(), expected);
        }
    }
}

//! An Office file as the zip it is: its parts read with a limit, and written again with some replaced.

use std::{
    collections::{HashMap, HashSet},
    io::{self, BufReader, Cursor, Read, Seek, Write},
};

use quick_xml::{events::Event, Reader};
use zip::{result::ZipError, write::SimpleFileOptions, ZipArchive, ZipWriter};

use super::{
    xml::{Element, Tree},
    OfficeError,
};

/// What one part may unpack to: a small zip can hold gigabytes.
pub const MAX_PART_BYTES: u64 = 16 * 1024 * 1024;

/// How far into a part its first element is looked for; its namespaces alone can take kilobytes.
const MAX_START_BYTES: u64 = 64 * 1024;

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

const CONTENT_TYPES: &str = "[Content_Types].xml";
const PACKAGE_RELATIONS: &str = "_rels/.rels";
const RELATIONS_TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub struct Package<R> {
    archive: ZipArchive<R>,
    /// The name of the part that holds the text, or names the sheets.
    pub document: String,
    removed: HashSet<String>,
}

/// A part the document names by its relations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    /// The last word of its relation's type.
    pub kind: &'static str,
    /// What its file is called, seen from the document's folder and without its ending.
    pub file: &'static str,
    pub content_type: &'static str,
}

/// What a part names another by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    pub id: String,
    /// The last word of its type.
    pub kind: String,
    /// The other part's name.
    pub target: String,
}

/// The parts to write anew or add, by name.
pub type Changes = HashMap<String, String>;

impl<R: Read + Seek> Package<R> {
    pub fn open(file: R) -> Result<Package<R>, OfficeError> {
        let archive = ZipArchive::new(file).map_err(|_| OfficeError::Unreadable)?;
        let mut package = Package {
            archive,
            document: String::new(),
            removed: HashSet::new(),
        };
        let relations = package
            .part(PACKAGE_RELATIONS)?
            .ok_or(OfficeError::Unreadable)?;
        package.document =
            related(&relations, "officeDocument", "")?.ok_or(OfficeError::Unreadable)?;
        match package.archive.index_for_name(&package.document) {
            Some(_) => Ok(package),
            None => Err(OfficeError::Unreadable),
        }
    }

    /// The text of the part `name`, without a byte order mark; `None` when there is none.
    pub fn part(&mut self, name: &str) -> Result<Option<String>, OfficeError> {
        let entry = match self.archive.by_name(name) {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(OfficeError::Unreadable),
        };
        let bytes = unpacked(entry, MAX_PART_BYTES)?;
        let text = String::from_utf8(bytes).map_err(|_| OfficeError::Unreadable)?;
        Ok(Some(match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_string(),
            None => text,
        }))
    }

    /// The names of the parts, each at its place in the file; empty for one that can't be read.
    pub fn names(&self) -> impl Iterator<Item = String> + '_ {
        self.archive
            .file_names()
            .map(|name| name.map(|name| name.to_string()).unwrap_or_default())
    }

    /// Whether the part `name` was taken out, and isn't written any more.
    pub fn is_removed(&self, name: &str) -> bool {
        self.removed.contains(name)
    }

    /// What the part at `place` in the file holds; `None` when there is none.
    pub fn bytes_at(&mut self, place: usize, most: u64) -> Result<Option<Vec<u8>>, OfficeError> {
        if place >= self.archive.len() {
            return Ok(None);
        }
        let entry = self
            .archive
            .by_index(place)
            .map_err(|_| OfficeError::Unreadable)?;
        unpacked(entry, most).map(Some)
    }

    /// The name of the element the document's part is, read without unpacking all of it.
    pub fn root_name(&mut self) -> Result<String, OfficeError> {
        let entry = self
            .archive
            .by_name(&self.document)
            .map_err(|_| OfficeError::Unreadable)?;
        let mut reader = Reader::from_reader(BufReader::new(entry.take(MAX_START_BYTES)));
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            match reader.read_event_into(&mut buffer) {
                Ok(Event::Start(tag) | Event::Empty(tag)) => {
                    return Ok(String::from_utf8_lossy(tag.name().as_ref()).into_owned());
                }
                Ok(Event::Eof | Event::DocType(_)) | Err(_) => return Err(OfficeError::Unreadable),
                Ok(_) => {}
            }
        }
    }

    /// The parts the part `of` names, those outside the file left out.
    pub fn relations(&mut self, of: &str) -> Result<Vec<Relation>, OfficeError> {
        match self.part(&relations_name(of))? {
            Some(relations) => relations_in(&relations, folder_of(of)),
            None => Ok(Vec::new()),
        }
    }

    /// The name of the document's `part`; `None` when it has none.
    pub fn name_of(&mut self, part: Part) -> Result<Option<String>, OfficeError> {
        match self.part(&self.relations_name())? {
            Some(relations) => related(&relations, part.kind, folder_of(&self.document)),
            None => Ok(None),
        }
    }

    pub fn is_signed(&self) -> bool {
        self.archive
            .file_names()
            .flatten()
            .any(|name| name.starts_with("_xmlsignatures/"))
    }

    /// Adds to `changes` the new `part` with `xml`, and what tells the programs that it is there;
    /// answers its relation's id.
    pub fn add_part(
        &mut self,
        part: Part,
        xml: String,
        changes: &mut Changes,
    ) -> Result<String, OfficeError> {
        let folder = folder_of(&self.document).to_string();
        let mut name = format!("{folder}{}.xml", part.file);
        let mut number = 1;
        while self.archive.index_for_name(&name).is_some() {
            number += 1;
            name = format!("{folder}{}{number}.xml", part.file);
        }
        let types = self.changed(CONTENT_TYPES, changes)?;
        let types = types.ok_or(OfficeError::Unreadable)?;
        let Part {
            kind, content_type, ..
        } = part;
        let types = inserted_last(
            &types,
            &format!("<Override PartName=\"/{name}\" ContentType=\"{content_type}\"/>"),
        )?;
        let relations_name = self.relations_name();
        let relations = self.changed(&relations_name, changes)?.unwrap_or_else(|| {
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
                 </Relationships>"
                .to_string()
        });
        let id = (1..)
            .map(|number| format!("rIdBookserver{number}"))
            .find(|id| !relations.contains(&format!("\"{id}\"")))
            .ok_or(OfficeError::Unreadable)?;
        let relations = inserted_last(
            &relations,
            &format!(
                "<Relationship Id=\"{id}\" Type=\"{RELATIONS_TYPE}/{kind}\" Target=\"/{name}\"/>"
            ),
        )?;
        changes.insert(CONTENT_TYPES.to_string(), types);
        changes.insert(relations_name, relations);
        changes.insert(name, xml);
        Ok(id)
    }

    /// Takes the part the document names by the relation `id` out, with every part that nothing
    /// else leads to.
    pub fn remove_related(&mut self, id: &str, changes: &mut Changes) -> Result<(), OfficeError> {
        let listed = self.relations_name();
        let relations = self.changed(&listed, changes)?;
        let relations = relations.ok_or(OfficeError::Unreadable)?;
        let folder = folder_of(&self.document).to_string();
        let part = relations_in(&relations, &folder)?
            .into_iter()
            .find(|relation| relation.id == id)
            .ok_or(OfficeError::Unreadable)?
            .target;
        let relations = without(&relations, "Relationship", |tree, relation| {
            tree.attribute(relation, "Id").as_deref() == Some(id)
        })?;
        let mut left: Vec<String> = relations_in(&relations, &folder)?
            .into_iter()
            .map(|relation| relation.target)
            .collect();
        changes.insert(listed, relations);
        let start = self.part(PACKAGE_RELATIONS)?;
        let start = relations_in(&start.ok_or(OfficeError::Unreadable)?, "")?;
        left.extend(start.into_iter().map(|relation| relation.target));
        let document = self.document.clone();
        let kept = self.reached(left, HashSet::from([document]))?;
        let gone = self.reached(vec![part], kept.clone())?;
        let gone: HashSet<String> = gone.difference(&kept).cloned().collect();
        if let Some(types) = self.changed(CONTENT_TYPES, changes)? {
            let types = without(&types, "Override", |tree, part| {
                let name = tree.attribute(part, "PartName");
                name.is_some_and(|name| gone.contains(name.trim_start_matches('/')))
            })?;
            changes.insert(CONTENT_TYPES.to_string(), types);
        }
        for name in gone {
            for name in [relations_name(&name), name] {
                changes.remove(&name);
                self.removed.insert(name);
            }
        }
        Ok(())
    }

    /// `known` with the parts `open` and all that they lead to.
    fn reached(
        &mut self,
        mut open: Vec<String>,
        mut known: HashSet<String>,
    ) -> Result<HashSet<String>, OfficeError> {
        while let Some(part) = open.pop() {
            if !known.contains(&part) {
                let relations = self.relations(&part)?;
                open.extend(relations.into_iter().map(|relation| relation.target));
                known.insert(part);
            }
        }
        Ok(known)
    }

    /// Takes the document's part of the relation type `kind` out, and with it every mention of it.
    pub fn remove_part(&mut self, kind: &str, changes: &mut Changes) -> Result<(), OfficeError> {
        let relations_name = self.relations_name();
        let Some(relations) = self.changed(&relations_name, changes)? else {
            return Ok(());
        };
        let folder = folder_of(&self.document).to_string();
        let Some(name) = related(&relations, kind, &folder)? else {
            return Ok(());
        };
        let relations = without(&relations, "Relationship", |tree, relation| {
            kind_of(tree, relation).as_deref() == Some(kind)
        })?;
        changes.insert(relations_name, relations);
        if let Some(types) = self.changed(CONTENT_TYPES, changes)? {
            let types = without(&types, "Override", |tree, part| {
                tree.attribute(part, "PartName")
                    .is_some_and(|part| part.trim_start_matches('/').eq_ignore_ascii_case(&name))
            })?;
            changes.insert(CONTENT_TYPES.to_string(), types);
        }
        changes.remove(&name);
        self.removed.insert(name);
        Ok(())
    }

    /// The part `name` as `changes` leave it.
    pub fn changed(
        &mut self,
        name: &str,
        changes: &Changes,
    ) -> Result<Option<String>, OfficeError> {
        match changes.get(name) {
            Some(changed) => Ok(Some(changed.clone())),
            None => self.part(name),
        }
    }

    fn relations_name(&self) -> String {
        relations_name(&self.document)
    }

    /// Writes the package with `changes` to `target`; every other part goes over still packed.
    pub fn write(&mut self, changes: &Changes, target: impl Write + Seek) -> io::Result<()> {
        let mut writer = ZipWriter::new(target);
        let options = SimpleFileOptions::default();
        for index in 0..self.archive.len() {
            let entry = self.archive.by_index_raw(index)?;
            let name = entry.name()?.into_owned();
            if self.removed.contains(&name) {
                continue;
            }
            match changes.get(&name) {
                Some(xml) => {
                    drop(entry);
                    writer.start_file(name, options)?;
                    writer.write_all(xml.as_bytes())?;
                }
                None => writer.raw_copy_file(entry)?,
            }
        }
        let mut added: Vec<_> = changes
            .iter()
            .filter(|(name, _)| self.archive.index_for_name(name).is_none())
            .collect();
        added.sort();
        for (name, xml) in added {
            writer.start_file(name.as_str(), options)?;
            writer.write_all(xml.as_bytes())?;
        }
        writer.finish()?;
        Ok(())
    }
}

/// What `entry` holds, at most `most` bytes.
fn unpacked(entry: impl Read, most: u64) -> Result<Vec<u8>, OfficeError> {
    let mut bytes = Vec::new();
    // Counted as it unpacks: the size the zip states may be a lie.
    entry
        .take(most + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OfficeError::Unreadable)?;
    match bytes.len() as u64 > most {
        true => Err(OfficeError::TooLarge),
        false => Ok(bytes),
    }
}

/// A new package of these parts.
pub fn packed(parts: &[(&str, String)]) -> io::Result<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, xml) in parts {
        writer.start_file(*name, SimpleFileOptions::default())?;
        writer.write_all(HEAD.as_bytes())?;
        writer.write_all(xml.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}

/// `xml` with `addition` as the last thing in its root.
pub fn inserted_last(xml: &str, addition: &str) -> Result<String, OfficeError> {
    let tree = Tree::parse(xml)?;
    let root = &tree.root;
    if root.inner.is_empty() && tree.start_tag(root).ends_with("/>") {
        let tag = tree.start_tag(root).trim_end_matches("/>");
        let name = tree.name(root);
        return Ok(format!(
            "{}{tag}>{addition}</{name}>{}",
            &xml[..root.range.start],
            &xml[root.range.end..]
        ));
    }
    let (before, after) = xml.split_at(root.inner.end);
    Ok(format!("{before}{addition}{after}"))
}

/// `xml` without the elements `name` in its root that `goes` picks.
fn without(
    xml: &str,
    name: &str,
    goes: impl Fn(&Tree, &Element) -> bool,
) -> Result<String, OfficeError> {
    let tree = Tree::parse(xml)?;
    let mut left = String::with_capacity(xml.len());
    let mut from = 0;
    for element in tree.children(&tree.root, name) {
        if goes(&tree, element) {
            left.push_str(&xml[from..element.range.start]);
            from = element.range.end;
        }
    }
    left.push_str(&xml[from..]);
    Ok(left)
}

/// The name of the part that holds the relations of the part `of`.
pub fn relations_name(of: &str) -> String {
    let folder = folder_of(of);
    format!("{folder}_rels/{}.rels", &of[folder.len()..])
}

/// The folder of the part `name`, with its `/`; empty for one at the top.
pub fn folder_of(name: &str) -> &str {
    &name[..name.rfind('/').map_or(0, |at| at + 1)]
}

/// The part `relations` name for the type that ends in `/kind`, seen from `folder`.
fn related(relations: &str, kind: &str, folder: &str) -> Result<Option<String>, OfficeError> {
    let found = relations_in(relations, folder)?
        .into_iter()
        .find(|relation| relation.kind == kind);
    Ok(found.map(|relation| relation.target))
}

/// The parts `relations` name, seen from `folder`; those outside the file left out.
pub fn relations_in(relations: &str, folder: &str) -> Result<Vec<Relation>, OfficeError> {
    let tree = Tree::parse(relations)?;
    let inside = tree
        .children(&tree.root, "Relationship")
        .filter(|relation| tree.attribute(relation, "TargetMode").as_deref() != Some("External"));
    Ok(inside
        .filter_map(|relation| {
            Some(Relation {
                id: tree.attribute(relation, "Id")?,
                kind: kind_of(&tree, relation)?,
                target: resolved(&tree.attribute(relation, "Target")?, folder),
            })
        })
        .collect())
}

fn kind_of(tree: &Tree, relation: &Element) -> Option<String> {
    let name = tree.attribute(relation, "Type")?;
    Some(name.rsplit('/').next()?.to_string())
}

/// The name of the part `target`, as a part in `folder` names it.
fn resolved(target: &str, folder: &str) -> String {
    let path = match target.strip_prefix('/') {
        Some(absolute) => absolute.to_string(),
        None => format!("{folder}{target}"),
    };
    let mut names: Vec<&str> = Vec::new();
    for name in path.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                names.pop();
            }
            name => names.push(name),
        }
    }
    names.join("/")
}

//! A Word file as the zip it is: its parts read with a limit, and written again with some replaced.

use std::{
    collections::HashMap,
    io::{self, Read, Seek, Write},
};

use zip::{result::ZipError, write::SimpleFileOptions, ZipArchive, ZipWriter};

use super::{xml::Tree, WordError};

/// What one part may unpack to: a small zip can hold gigabytes.
pub const MAX_PART_BYTES: u64 = 16 * 1024 * 1024;

const CONTENT_TYPES: &str = "[Content_Types].xml";
const PACKAGE_RELATIONS: &str = "_rels/.rels";
const RELATIONS_TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WORD_TYPE: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml";

pub struct Package<R> {
    archive: ZipArchive<R>,
    /// The name of the part that holds the text.
    pub document: String,
}

/// A part the document names by its relations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Styles,
    Numbering,
    Settings,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Part::Styles => "styles",
            Part::Numbering => "numbering",
            Part::Settings => "settings",
        }
    }
}

/// The parts to write anew or add, by name.
pub type Changes = HashMap<String, String>;

impl<R: Read + Seek> Package<R> {
    pub fn open(file: R) -> Result<Package<R>, WordError> {
        let archive = ZipArchive::new(file).map_err(|_| WordError::Unreadable)?;
        let mut package = Package {
            archive,
            document: String::new(),
        };
        let relations = package
            .part(PACKAGE_RELATIONS)?
            .ok_or(WordError::Unreadable)?;
        package.document =
            related(&relations, "officeDocument", "")?.ok_or(WordError::Unreadable)?;
        match package.archive.index_for_name(&package.document) {
            Some(_) => Ok(package),
            None => Err(WordError::Unreadable),
        }
    }

    /// The text of the part `name`, without a byte order mark; `None` when there is none.
    pub fn part(&mut self, name: &str) -> Result<Option<String>, WordError> {
        let entry = match self.archive.by_name(name) {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(WordError::Unreadable),
        };
        let mut bytes = Vec::new();
        // Counted as it unpacks: the size the zip states may be a lie.
        entry
            .take(MAX_PART_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| WordError::Unreadable)?;
        if bytes.len() as u64 > MAX_PART_BYTES {
            return Err(WordError::TooLarge);
        }
        let text = String::from_utf8(bytes).map_err(|_| WordError::Unreadable)?;
        Ok(Some(match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_string(),
            None => text,
        }))
    }

    /// The name of the document's `part`; `None` when it has none.
    pub fn name_of(&mut self, part: Part) -> Result<Option<String>, WordError> {
        match self.part(&self.relations_name())? {
            Some(relations) => related(&relations, part.name(), folder_of(&self.document)),
            None => Ok(None),
        }
    }

    pub fn is_signed(&self) -> bool {
        self.archive
            .file_names()
            .flatten()
            .any(|name| name.starts_with("_xmlsignatures/"))
    }

    /// Adds to `changes` the new `part` with `xml`, and what tells Word that it is there.
    pub fn add_part(
        &mut self,
        part: Part,
        xml: String,
        changes: &mut Changes,
    ) -> Result<(), WordError> {
        let folder = folder_of(&self.document).to_string();
        let mut name = format!("{folder}{}.xml", part.name());
        let mut number = 1;
        while self.archive.index_for_name(&name).is_some() {
            number += 1;
            name = format!("{folder}{}{number}.xml", part.name());
        }
        let types = self.changed(CONTENT_TYPES, changes)?;
        let types = types.ok_or(WordError::Unreadable)?;
        let kind = part.name();
        let types = inserted_last(
            &types,
            &format!("<Override PartName=\"/{name}\" ContentType=\"{WORD_TYPE}.{kind}+xml\"/>"),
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
            .ok_or(WordError::Unreadable)?;
        let relations = inserted_last(
            &relations,
            &format!(
                "<Relationship Id=\"{id}\" Type=\"{RELATIONS_TYPE}/{kind}\" Target=\"/{name}\"/>"
            ),
        )?;
        changes.insert(CONTENT_TYPES.to_string(), types);
        changes.insert(relations_name, relations);
        changes.insert(name, xml);
        Ok(())
    }

    /// The part `name` as `changes` leave it.
    fn changed(&mut self, name: &str, changes: &Changes) -> Result<Option<String>, WordError> {
        match changes.get(name) {
            Some(changed) => Ok(Some(changed.clone())),
            None => self.part(name),
        }
    }

    fn relations_name(&self) -> String {
        let folder = folder_of(&self.document);
        format!("{folder}_rels/{}.rels", &self.document[folder.len()..])
    }

    /// Writes the package with `changes` to `target`; every other part goes over still packed.
    pub fn write(&mut self, changes: &Changes, target: impl Write + Seek) -> io::Result<()> {
        let mut writer = ZipWriter::new(target);
        let options = SimpleFileOptions::default();
        for index in 0..self.archive.len() {
            let entry = self.archive.by_index_raw(index)?;
            let name = entry.name()?.into_owned();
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

/// `xml` with `addition` as the last thing in its root.
pub fn inserted_last(xml: &str, addition: &str) -> Result<String, WordError> {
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

/// The folder of the part `name`, with its `/`; empty for one at the top.
fn folder_of(name: &str) -> &str {
    &name[..name.rfind('/').map_or(0, |at| at + 1)]
}

/// The part `relations` name for the type that ends in `/kind`, seen from `folder`.
fn related(relations: &str, kind: &str, folder: &str) -> Result<Option<String>, WordError> {
    let tree = Tree::parse(relations)?;
    let found = tree.children(&tree.root, "Relationship").find(|relation| {
        tree.attribute(relation, "Type")
            .is_some_and(|name| name.rsplit('/').next() == Some(kind))
            && tree.attribute(relation, "TargetMode").as_deref() != Some("External")
    });
    let Some(target) = found.and_then(|relation| tree.attribute(relation, "Target")) else {
        return Ok(None);
    };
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
    Ok(Some(names.join("/")))
}

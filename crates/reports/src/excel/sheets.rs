//! A workbook's sheets added, renamed and deleted, and every mention of one in the file followed.

use std::{
    collections::{BTreeMap, HashMap},
    io::{Read, Seek},
    ops::Range,
};

use quick_xml::escape::{escape, partial_escape};

use super::{
    address::Place,
    formula::{self, is_same_sheet, Naming, Unclear},
    model::SheetChange,
    outdated::{outdated, Cells, Node},
    patch::{patch_sheet, recalculated, FrameEdit, MAX_READ},
    source::{Grid, Spread, Stored},
    template::empty_sheet,
    workbook::Workbook,
    WORKSHEET,
};
use crate::office::{
    package::{Changes, Package},
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

/// Excel's own limit, counted as it counts.
const MAX_NAME: usize = 31;

/// Far more than tabs are of use for; each costs a part of its own.
const MAX_SHEETS: usize = 255;

const RELATIONS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Parts that name no sheet of the workbook but in texts, by their root.
const WITHOUT_MENTIONS: [&str; 13] = [
    "sst",
    "styleSheet",
    "theme",
    "comments",
    "ThreadedComments",
    "personList",
    "externalLink",
    "pivotCacheRecords",
    "calcChain",
    "Properties",
    "coreProperties",
    "metadata",
    "Types",
];

/// Elements that hold a formula.
const FORMULAS: [&str; 12] = [
    "f",
    "formula",
    "formula1",
    "formula2",
    "definedName",
    "calculatedColumnFormula",
    "totalsRowFormula",
    "FmlaLink",
    "FmlaRange",
    "FmlaGroup",
    "FmlaPict",
    "FmlaTxbx",
];

/// Attributes that hold a formula.
const FORMULA_ATTRIBUTES: [&str; 7] = [
    "textlink",
    "fmlaLink",
    "fmlaRange",
    "fmlaGroup",
    "fmlaTxbx",
    "linkedCell",
    "listFillRange",
];

/// Elements and attributes that hold a text or a result, whatever it says.
const TEXTS: [&str; 18] = [
    "t",
    "v",
    "author",
    "oddHeader",
    "oddFooter",
    "evenHeader",
    "evenFooter",
    "firstHeader",
    "firstFooter",
    "formatCode",
    "display",
    "tooltip",
    "descr",
    "title",
    "name",
    "caption",
    "uniqueName",
    "comment",
];

/// The parts that make a workbook hold a change of its sheets, and what it then says.
#[derive(Debug)]
pub struct SheetPatch {
    pub changes: Changes,
    /// The number of the sheet to show from now on.
    pub shown: usize,
    expected: Facts,
}

/// What a workbook's formulas say and result in.
#[derive(Debug, Default, PartialEq)]
struct Facts {
    sheets: Vec<SheetFacts>,
    /// The names it gives, each with the number of the sheet it holds for.
    names: Vec<(Option<usize>, Naming)>,
}

#[derive(Debug, Default, PartialEq)]
struct SheetFacts {
    name: String,
    cells: BTreeMap<Place, (Option<Naming>, Stored)>,
}

/// Makes `change` on `workbook`, of which the sheet `shown` is on the screen; no parts at all when
/// it is so already.
pub fn patch<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    change: &SheetChange,
    shown: usize,
) -> Result<SheetPatch, OfficeError> {
    if workbook.sheets_locked {
        return Err(OfficeError::Misfit);
    }
    let mut changes = Changes::new();
    let mut expected = facts(package, workbook)?;
    let mut sheets: Vec<(String, Option<String>)> = workbook
        .sheets
        .iter()
        .map(|sheet| (sheet.name.clone(), sheet.part.clone()))
        .collect();
    let mut now_shown = shown;
    match change {
        SheetChange::Add { name } => {
            check_name(name, workbook, None)?;
            if workbook.sheets.len() >= MAX_SHEETS {
                return Err(OfficeError::Misfit);
            }
            now_shown = sheets.len();
            add(package, workbook, name, &mut changes)?;
            sheets.push((name.clone(), None));
            expected.sheets.push(SheetFacts::default());
        }
        SheetChange::Rename { sheet, name } => {
            let old = shown_name(workbook, *sheet)?;
            check_name(name, workbook, Some(*sheet))?;
            if old == name {
                return Ok(SheetPatch {
                    changes,
                    shown,
                    expected,
                });
            }
            rename(package, (*sheet, old, name), &mut changes)?;
            let of_cells = expected.sheets.iter_mut();
            let of_cells = of_cells
                .flat_map(|sheet| sheet.cells.values_mut())
                .filter_map(|(naming, _)| naming.as_mut());
            let of_names = expected.names.iter_mut().map(|(_, naming)| naming);
            for named in of_cells.chain(of_names).flat_map(|n| &mut n.sheets) {
                if is_same_sheet(named, old) {
                    named.clone_from(name);
                }
            }
            sheets[*sheet].0.clone_from(name);
        }
        SheetChange::Delete { sheet } => {
            delete(package, workbook, *sheet, &mut changes)?;
            now_shown = shown_after(workbook, *sheet, shown)?;
            sheets.remove(*sheet);
            expected.sheets.remove(*sheet);
            expected.names.retain(|(own, _)| *own != Some(*sheet));
            for own in expected
                .names
                .iter_mut()
                .filter_map(|(own, _)| own.as_mut())
            {
                *own -= usize::from(*own > *sheet);
            }
        }
    }
    for (facts, (name, _)) in expected.sheets.iter_mut().zip(&sheets) {
        facts.name.clone_from(name);
    }
    take_out_results(package, workbook, &sheets, &mut changes, &mut expected)?;
    Ok(SheetPatch {
        changes,
        shown: now_shown,
        expected,
    })
}

/// Whether `package`, just written, says what `patch` was to make it say.
pub fn says<R: Read + Seek>(
    package: &mut Package<R>,
    patch: &SheetPatch,
) -> Result<bool, OfficeError> {
    let workbook = Workbook::read(package)?;
    let shown = workbook.sheets.get(patch.shown);
    Ok(shown.is_some_and(|sheet| sheet.shown().is_some())
        && facts(package, &workbook)? == patch.expected)
}

fn facts<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
) -> Result<Facts, OfficeError> {
    let mut facts = Facts::default();
    let mut read = 0;
    for sheet in &workbook.sheets {
        let mut cells = BTreeMap::new();
        if let Some(part) = &sheet.part {
            let xml = package.part(part)?.ok_or(OfficeError::Unreadable)?;
            read += xml.len();
            if read > MAX_READ {
                return Err(OfficeError::TooLarge);
            }
            let tree = Tree::parse(&xml)?;
            for cell in Grid::read(&tree)?.cells() {
                let formula = cell.formula.as_ref();
                let naming = formula.map(|formula| formula::naming(&formula.text));
                if naming.is_some() || cell.stored != Stored::Nothing {
                    cells.insert(cell.place, (naming, cell.stored.clone()));
                }
            }
        }
        facts.sheets.push(SheetFacts {
            name: sheet.name.clone(),
            cells,
        });
    }
    let tree = Tree::parse(&workbook.xml)?;
    for name in defined_names(&tree) {
        let own = tree.attribute(name, "localSheetId");
        let own = own.and_then(|own| own.parse().ok());
        let formula = tree.text(name).unwrap_or_default();
        facts.names.push((own, formula::naming(&formula)));
    }
    Ok(facts)
}

fn defined_names<'e>(tree: &'e Tree) -> impl Iterator<Item = &'e Element> {
    let list = tree.child(&tree.root, "definedNames");
    list.into_iter()
        .flat_map(|list| tree.children(list, "definedName"))
}

/// The name of the sheet `number`, one the app shows.
fn shown_name(workbook: &Workbook, number: usize) -> Result<&String, OfficeError> {
    let sheet = workbook.sheets.get(number);
    let sheet = sheet.filter(|sheet| sheet.shown().is_some());
    Ok(&sheet.ok_or(OfficeError::Misfit)?.name)
}

/// Refuses what Excel takes for no sheet's name, and that of a sheet other than `own`.
fn check_name(name: &str, workbook: &Workbook, own: Option<usize>) -> Result<(), OfficeError> {
    let is_forbidden = |c: char| {
        c.is_control()
            || matches!(
                c,
                '[' | ']' | ':' | '*' | '?' | '/' | '\\' | '\u{fffe}' | '\u{ffff}'
            )
    };
    let is_name = name.encode_utf16().count() <= MAX_NAME
        && !name.trim().is_empty()
        && !name.contains(is_forbidden)
        && !name.starts_with('\'')
        && !name.ends_with('\'')
        // Excel keeps it for the list of changes of a shared workbook.
        && !name.eq_ignore_ascii_case("History");
    if !is_name {
        return Err(OfficeError::SheetName);
    }
    let mut others = workbook.sheets.iter().enumerate();
    match others.any(|(number, sheet)| Some(number) != own && is_same_sheet(&sheet.name, name)) {
        true => Err(OfficeError::SheetNameTaken),
        false => Ok(()),
    }
}

fn add<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    name: &str,
    changes: &mut Changes,
) -> Result<(), OfficeError> {
    let relation = package.add_part(WORKSHEET, empty_sheet(), changes)?;
    let tree = Tree::parse(&workbook.xml)?;
    let list = tree.child(&tree.root, "sheets");
    let list = list.ok_or(OfficeError::Unreadable)?;
    let ids = tree.children(list, "sheet").filter_map(|sheet| {
        let id = tree.attribute(sheet, "sheetId")?;
        id.parse::<u32>().ok()
    });
    let id = ids.max().unwrap_or(0).checked_add(1);
    let id = id.ok_or(OfficeError::Misfit)?;
    // The prefix may be declared on each sheet instead of above them all.
    let sheet = format!(
        "<sheet xmlns:r=\"{RELATIONS}\" name=\"{}\" sheetId=\"{id}\" r:id=\"{relation}\"/>",
        escape(name)
    );
    let xml = replaced(&workbook.xml, vec![(list.inner.end..list.inner.end, sheet)]);
    changes.insert(package.document.clone(), xml);
    Ok(())
}

fn rename<R: Read + Seek>(
    package: &mut Package<R>,
    (sheet, old, new): (usize, &str, &str),
    changes: &mut Changes,
) -> Result<(), OfficeError> {
    follow(package, &Sought::Rename { old, new }, changes)?;
    let document = package.document.clone();
    let xml = package.changed(&document, changes)?;
    let xml = xml.ok_or(OfficeError::Unreadable)?;
    let tree = Tree::parse(&xml)?;
    let element = sheet_element(&tree, sheet)?;
    let start = tree.start_tag(element);
    let range = element.range.start..element.range.start + start.len();
    let start = with_attribute(start, "name", Some(new))?;
    let xml = replaced(&xml, vec![(range, start)]);
    changes.insert(document, xml);
    Ok(())
}

fn sheet_element<'e>(tree: &'e Tree, number: usize) -> Result<&'e Element, OfficeError> {
    let list = tree.child(&tree.root, "sheets");
    let sheet = list.and_then(|list| tree.children(list, "sheet").nth(number));
    sheet.ok_or(OfficeError::Unreadable)
}

fn delete<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    number: usize,
    changes: &mut Changes,
) -> Result<(), OfficeError> {
    let name = shown_name(workbook, number)?;
    let next = shown_after(workbook, number, number)?;
    let part = workbook.sheets[number].part.clone().unwrap_or_default();
    // The workbook lists what these are drawn from, which would stay without them.
    let is_tied = |kind: &str| matches!(kind, "pivotTable" | "slicer" | "timeline");
    let relations = package.relations(&part)?;
    if relations.iter().any(|relation| is_tied(&relation.kind)) {
        return Err(OfficeError::SheetInUse);
    }
    let tree = Tree::parse(&workbook.xml)?;
    let sheet = sheet_element(&tree, number)?;
    let mut edits = vec![(sheet.range.clone(), String::new())];
    let mut set = |element: &Element, attribute: &str, value: Option<usize>| {
        let start = tree.start_tag(element);
        let range = element.range.start..element.range.start + start.len();
        let value = value.map(|value| value.to_string());
        let start = with_attribute(start, attribute, value.as_deref())?;
        edits.push((range, start));
        Ok::<(), OfficeError>(())
    };
    let number_in = |element: &Element, attribute: &str| {
        let value = tree.attribute(element, attribute)?;
        value.parse::<usize>().ok()
    };
    let views = |list: &str| {
        let list = tree.child(&tree.root, list);
        list.map_or(&[][..], |list| &list.children[..])
    };
    let id = number_in(sheet, "sheetId");
    let mut viewed = views("customWorkbookViews").iter();
    if viewed.any(|view| number_in(view, "activeSheetId") == id) {
        return Err(OfficeError::SheetInUse);
    }
    let names: Vec<&Element> = defined_names(&tree).collect();
    let is_own = |name: &Element| number_in(name, "localSheetId") == Some(number);
    for name in &names {
        if let Some(own) = number_in(name, "localSheetId").filter(|own| *own > number) {
            set(name, "localSheetId", Some(own - 1))?;
        }
    }
    let mut texts = Vec::new();
    for view in views("bookViews") {
        let mut start = tree.start_tag(view).to_string();
        let range = view.range.start..view.range.start + start.len();
        let active = number_in(view, "activeTab").unwrap_or(0);
        let active = match active == number {
            true => next,
            false => active - usize::from(active > number),
        };
        start = with_attribute(&start, "activeTab", Some(&active.to_string()))?;
        if let Some(first) = number_in(view, "firstSheet") {
            let first = Some(first).filter(|first| *first != number);
            let first = first.map(|first| (first - usize::from(first > number)).to_string());
            start = with_attribute(&start, "firstSheet", first.as_deref())?;
        }
        texts.push((range, start));
    }
    edits.append(&mut texts);
    match tree.child(&tree.root, "definedNames") {
        Some(list) if names.iter().all(|name| is_own(name)) => {
            edits.push((list.range.clone(), String::new()));
        }
        _ => edits.extend(
            names
                .iter()
                .filter(|name| is_own(name))
                .map(|name| (name.range.clone(), String::new())),
        ),
    }
    let relation = tree.attribute(sheet, "r:id");
    let xml = replaced(&workbook.xml, edits);
    changes.insert(package.document.clone(), xml);
    package.remove_related(&relation.ok_or(OfficeError::Unreadable)?, changes)?;
    package.remove_part("calcChain", changes)?;
    let sheets: Vec<String> = workbook.sheets.iter().map(|s| s.name.clone()).collect();
    let sought = Sought::Needed {
        sheet: name,
        sheets: &sheets,
    };
    follow(package, &sought, changes)
}

/// The number, once the sheet `deleted` is gone, of the sheet to show where `shown` was: itself, or
/// the next one of a deleted one, else the one before.
fn shown_after(workbook: &Workbook, deleted: usize, shown: usize) -> Result<usize, OfficeError> {
    if shown != deleted {
        return Ok(shown - usize::from(shown > deleted));
    }
    let is_shown = |number: &usize| workbook.sheets[*number].shown().is_some();
    let after = (deleted + 1..workbook.sheets.len()).find(is_shown);
    let before = || (0..deleted).rev().find(is_shown);
    // The app would have no sheet left to show.
    let next = after.map(|number| number - 1).or_else(before);
    next.ok_or(OfficeError::Misfit)
}

/// What is looked for in the parts of a file.
enum Sought<'a> {
    /// A sheet's name, to write another one there.
    Rename { old: &'a str, new: &'a str },
    /// Anything that needs `sheet`, one of `sheets`.
    Needed {
        sheet: &'a str,
        sheets: &'a [String],
    },
}

impl Sought<'_> {
    fn name(&self) -> &str {
        match self {
            Sought::Rename { old, .. } => old,
            Sought::Needed { sheet, .. } => sheet,
        }
    }

    /// What becomes of `formula`; `None` when it stays.
    fn in_formula(&self, formula: &str) -> Result<Option<String>, OfficeError> {
        let found = match self {
            Sought::Rename { old, new } => formula::renamed(formula, old, new),
            Sought::Needed { sheet, sheets } => {
                match formula::needs_sheet(formula, sheet, sheets) {
                    Ok(true) => Err(Unclear),
                    Ok(false) => Ok(None),
                    Err(unclear) => Err(unclear),
                }
            }
        };
        found.map_err(|Unclear| OfficeError::SheetInUse)
    }

    /// The same for the place a link leads to: some programs leave the quotes out there.
    fn in_link(&self, link: &str) -> Result<Option<String>, OfficeError> {
        let Some((sheet, place)) = link.rsplit_once('!') else {
            return Ok(None);
        };
        match is_same_sheet(sheet, self.name()) {
            true => self.in_formula(&format!("'{}'!{place}", sheet.replace('\'', "''"))),
            false => self.in_formula(link),
        }
    }

    /// What becomes of a sheet's bare name.
    fn in_name(&self, name: &str) -> Result<Option<String>, OfficeError> {
        match self {
            _ if !is_same_sheet(name, self.name()) => Ok(None),
            Sought::Rename { new, .. } => Ok(Some(new.to_string())),
            Sought::Needed { .. } => Err(OfficeError::SheetInUse),
        }
    }

    /// Refuses `text` if it names the sheet, where nobody knows what else that means.
    fn in_unknown(&self, text: &str) -> Result<Option<String>, OfficeError> {
        match self.in_formula(text)? {
            Some(_) => Err(OfficeError::SheetInUse),
            None => Ok(None),
        }
    }
}

/// Goes through every part of the file for what is `sought`.
fn follow<R: Read + Seek>(
    package: &mut Package<R>,
    sought: &Sought,
    changes: &mut Changes,
) -> Result<(), OfficeError> {
    let parts: Vec<String> = package
        .names()
        .filter(|name| {
            [".xml", ".rels", ".vml"]
                .iter()
                .any(|end| name.ends_with(end))
                && !name.starts_with("customXml/")
                && !package.is_removed(name)
        })
        .collect();
    for part in parts {
        let Some(xml) = package.changed(&part, changes)? else {
            continue;
        };
        if !xml.contains('!') && !xml.contains("sheet=") {
            continue;
        }
        let new = match Tree::parse(&xml) {
            Ok(tree) => followed(&tree, sought)?,
            // Old drawings needn't be well-formed.
            Err(OfficeError::Unreadable) if part.ends_with(".vml") => {
                match xml.to_lowercase().contains(&sought.name().to_lowercase()) {
                    true => return Err(OfficeError::SheetInUse),
                    false => None,
                }
            }
            Err(error) => return Err(error),
        };
        if let Some(xml) = new {
            changes.insert(part, xml);
        }
    }
    Ok(())
}

/// The part `tree` with what is `sought` in it followed; `None` when it stays as it is.
fn followed(tree: &Tree, sought: &Sought) -> Result<Option<String>, OfficeError> {
    if WITHOUT_MENTIONS.contains(&local(tree.name(&tree.root))) {
        return Ok(None);
    }
    let mut elements = Vec::new();
    tree.walk(&tree.root, &mut |element| elements.push(element));
    let mut edits = Vec::new();
    for element in elements {
        let name = local(tree.name(element));
        let start = tree.start_tag(element);
        if start.contains('!') || start.contains("sheet=") {
            let mut new = start.to_string();
            let attributes = tree.attributes(element);
            // It names the other file its sheet is in.
            let is_outside = attributes.iter().any(|(key, _)| key == "r:id");
            for (key, value) in &attributes {
                let value = match (name, local(key)) {
                    ("worksheetSource" | "rangeSet", "sheet") if is_outside => None,
                    ("worksheetSource" | "rangeSet", "sheet") => sought.in_name(value)?,
                    ("hyperlink", "location") => sought.in_link(value)?,
                    ("Relationship", "Target") => match value.strip_prefix('#') {
                        Some(link) => {
                            let link = sought.in_link(&link.replace("%20", " "))?;
                            link.map(|link| format!("#{}", link.replace(' ', "%20")))
                        }
                        None => None,
                    },
                    ("cfvo", "val") => sought.in_formula(value)?,
                    (_, key) if FORMULA_ATTRIBUTES.contains(&key) => sought.in_formula(value)?,
                    (_, key) if TEXTS.contains(&key) || !value.contains('!') => None,
                    _ => sought.in_unknown(value)?,
                };
                if let Some(value) = value {
                    new = with_attribute(&new, key, Some(&value))?;
                }
            }
            if new != start {
                edits.push((element.range.start..element.inner.start, new));
            }
        }
        let inner = &tree.source[element.inner.clone()];
        if !element.children.is_empty() || !inner.contains('!') || TEXTS.contains(&name) {
            continue;
        }
        // Broken entities, or a text in a CDATA section.
        let text = tree.text(element).ok_or(OfficeError::SheetInUse)?;
        let text = match FORMULAS.contains(&name) {
            true => sought.in_formula(&text)?,
            false => sought.in_unknown(&text)?,
        };
        if let Some(text) = text {
            edits.push((element.inner.clone(), partial_escape(text).into_owned()));
        }
    }
    Ok((!edits.is_empty()).then(|| replaced(tree.source, edits)))
}

/// A name without its prefix.
fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// `xml` with each of these ranges, none of which overlap, as the text beside it.
fn replaced(xml: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut written = String::with_capacity(xml.len());
    let mut from = 0;
    for (range, text) in edits {
        written.push_str(&xml[from..range.start]);
        written.push_str(&text);
        from = range.end;
    }
    written.push_str(&xml[from..]);
    written
}

/// Takes the results out of the formulas that ask which sheets there are, `sheets` from now on with
/// their parts, and of those that need them. A formula that names a sheet gives what it gave.
fn take_out_results<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    sheets: &[(String, Option<String>)],
    changes: &mut Changes,
    expected: &mut Facts,
) -> Result<(), OfficeError> {
    let tree = Tree::parse(&workbook.xml)?;
    let mut asks = defined_names(&tree)
        .filter_map(|name| tree.text(name))
        .any(|formula| formula::asks_for_sheets(&formula));
    let mut nodes = Vec::new();
    let mut asking: HashMap<usize, Cells> = HashMap::new();
    let mut stale: HashMap<usize, Cells> = HashMap::new();
    for (number, (_, part)) in sheets.iter().enumerate() {
        let Some(part) = part else {
            continue;
        };
        let xml = package.changed(part, changes)?;
        let xml = xml.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        for cell in Grid::read(&tree)?.cells() {
            let Some(formula) = &cell.formula else {
                continue;
            };
            let fills = match formula.spread {
                Spread::Over(area) => area,
                _ => cell.place.into(),
            };
            if formula::asks_for_sheets(&formula.text) {
                asks = true;
                asking.entry(number).or_default().add(fills);
                stale.entry(number).or_default().add(fills);
            } else {
                nodes.push(Node {
                    sheet: number,
                    fills,
                    needs: formula::needs(&formula.text),
                });
            }
        }
    }
    if !asks {
        return Ok(());
    }
    let names: Vec<String> = sheets.iter().map(|(name, _)| name.clone()).collect();
    let needing = outdated(&names, &nodes, asking);
    for (number, (_, part)) in sheets.iter().enumerate() {
        let Some(part) = part else {
            continue;
        };
        for cells in [stale.get(&number), needing.get(&number)]
            .into_iter()
            .flatten()
        {
            let xml = package.changed(part, changes)?;
            let xml = xml.ok_or(OfficeError::Unreadable)?;
            let none = (BTreeMap::new(), FrameEdit::default());
            let (xml, _) = patch_sheet(workbook, xml, &none.0, cells, &none.1)?;
            if let Some(xml) = xml {
                changes.insert(part.clone(), xml);
            }
            for (place, (_, stored)) in &mut expected.sheets[number].cells {
                if cells.contains(*place) {
                    *stored = Stored::Nothing;
                }
            }
        }
        // An array's other cells hold nothing but its result.
        expected.sheets[number]
            .cells
            .retain(|_, (naming, stored)| naming.is_some() || *stored != Stored::Nothing);
    }
    let document = package.document.clone();
    let xml = package.changed(&document, changes)?;
    let xml = recalculated(&xml.ok_or(OfficeError::Unreadable)?)?;
    changes.insert(document, xml);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use zip::ZipArchive;

    use super::*;
    use crate::excel::{
        model::Value,
        shown::Language,
        test_files::{
            number, opened, part, sheet_xml, text, view, workbook, workbook_with, written, SECOND,
            SHEET,
        },
    };

    const BOOK: &str = "xl/workbook.xml";

    /// `file` with `change` made while the sheet `shown` was open, checked to say so, and the sheet
    /// open then.
    fn made(
        file: &[u8],
        change: &SheetChange,
        shown: usize,
    ) -> Result<(Vec<u8>, usize), OfficeError> {
        let (mut package, workbook) = opened(file)?;
        let patch = patch(&mut package, &workbook, change, shown)?;
        let mut target = Cursor::new(Vec::new());
        package.write(&patch.changes, &mut target).unwrap();
        let written = target.into_inner();
        assert!(says(&mut opened(&written)?.0, &patch)?, "{change:?}");
        Ok((written, patch.shown))
    }

    fn change(file: &[u8], change: SheetChange) -> Result<Vec<u8>, OfficeError> {
        made(file, &change, 0).map(|(file, _)| file)
    }

    fn add(file: &[u8], name: &str) -> Result<Vec<u8>, OfficeError> {
        let name = name.to_string();
        change(file, SheetChange::Add { name })
    }

    fn rename(file: &[u8], sheet: usize, name: &str) -> Result<Vec<u8>, OfficeError> {
        let name = name.to_string();
        change(file, SheetChange::Rename { sheet, name })
    }

    fn delete(file: &[u8], sheet: usize) -> Result<Vec<u8>, OfficeError> {
        change(file, SheetChange::Delete { sheet })
    }

    fn xml(file: &[u8], name: &str) -> String {
        String::from_utf8(part(file, name)).unwrap()
    }

    fn names(file: &[u8]) -> Vec<String> {
        let sheets = opened(file).unwrap().1.sheets;
        sheets.into_iter().map(|sheet| sheet.name).collect()
    }

    fn parts(file: &[u8]) -> Vec<String> {
        let archive = ZipArchive::new(Cursor::new(file)).unwrap();
        let mut names: Vec<String> = archive
            .file_names()
            .map(|name| name.unwrap().to_string())
            .collect();
        names.sort();
        names
    }

    fn formula(cell: &str, formula: &str) -> String {
        format!("<c r=\"{cell}\"><f>{formula}</f><v>7</v></c>")
    }

    fn row(cells: &str) -> String {
        format!("<row r=\"1\">{cells}</row>")
    }

    /// [`workbook`] whose first sheet has `cells` in its row, and `more`.
    fn book(cells: &str, more: &[(&str, &str)]) -> Vec<u8> {
        let first = sheet_xml("", &row(cells), "");
        let mut all = vec![(SHEET, first.as_str())];
        all.extend(more);
        workbook_with(&all)
    }

    /// The workbook's own part with `more` behind its sheets.
    fn with_names(before: &str, more: &str) -> String {
        xml(&workbook(""), BOOK)
            .replace("<sheets>", &format!("{before}<sheets>"))
            .replace("</sheets>", &format!("</sheets>{more}"))
    }

    #[test]
    fn a_new_sheet_stands_last_and_can_be_written_in() {
        let file = book(&formula("A1", "1+1"), &[]);
        let name = "Größe & \"mehr\"";
        let new = SheetChange::Add {
            name: name.to_string(),
        };
        let (file, shown) = made(&file, &new, 0).unwrap();
        assert_eq!(shown, 4);
        assert_eq!(
            names(&file),
            ["Kosten", "Versteckt", "Diagramm", "Zweites & Blatt", name]
        );
        assert!(xml(&file, BOOK).contains("sheetId=\"10\""));
        assert!(xml(&file, "[Content_Types].xml").contains("worksheet+xml"));
        assert!(view(&file, 4, Language::English).cells.is_empty());
        let mut typed = text("B2", "x");
        typed.sheet = 4;
        let file = written(&file, vec![typed]).unwrap();
        assert_eq!(view(&file, 4, Language::English).cells.len(), 1);
        assert_eq!(
            xml(&file, SHEET),
            xml(&book(&formula("A1", "1+1"), &[]), SHEET)
        );

        // Two more get parts of their own.
        let file = add(&add(&file, "Two").unwrap(), "Three").unwrap();
        assert_eq!(names(&file).len(), 7);
        assert_eq!(view(&file, 4, Language::English).cells.len(), 1);
    }

    #[test]
    fn only_names_excel_takes_are_given() {
        let file = workbook("");
        let long = "x".repeat(32);
        for bad in [
            "", " ", "a/b", "a\\b", "a?", "a*", "[a", "a]", "a:b", "'a", "a'", "history", "a\nb",
            &long,
        ] {
            assert_eq!(add(&file, bad), Err(OfficeError::SheetName), "{bad}");
            assert_eq!(rename(&file, 0, bad), Err(OfficeError::SheetName), "{bad}");
        }
        for taken in ["KOSTEN", "versteckt", "Diagramm"] {
            assert_eq!(add(&file, taken), Err(OfficeError::SheetNameTaken));
            assert_eq!(rename(&file, 3, taken), Err(OfficeError::SheetNameTaken));
        }
        assert!(add(&file, &long[1..]).is_ok());
        assert_eq!(names(&rename(&file, 0, "KOSTEN").unwrap())[0], "KOSTEN");
        assert_eq!(rename(&file, 0, "Kosten").unwrap(), file, "nothing written");
    }

    #[test]
    fn hidden_missing_and_locked_sheets_are_refused() {
        let file = workbook("");
        for sheet in [1, 2, 9] {
            assert_eq!(rename(&file, sheet, "New"), Err(OfficeError::Misfit));
            assert_eq!(delete(&file, sheet), Err(OfficeError::Misfit));
        }
        let locked = with_names("<workbookProtection lockStructure=\"1\"/>", "");
        let locked = workbook_with(&[(BOOK, &locked)]);
        assert_eq!(add(&locked, "New"), Err(OfficeError::Misfit));
        assert_eq!(rename(&locked, 0, "New"), Err(OfficeError::Misfit));
        assert_eq!(delete(&locked, 0), Err(OfficeError::Misfit));
    }

    #[test]
    fn a_new_name_reaches_everything_that_names_the_sheet() {
        let cells = formula("A1", "Kosten!B1+'KOSTEN'!B2&amp;\"Kosten!A1\"")
            + "<c r=\"B1\" t=\"inlineStr\"><is><t>Kosten!A1</t></is></c>";
        let other = sheet_xml(
            "",
            &row(&formula("A1", "SUM(Kosten!A:A)")),
            "<conditionalFormatting sqref=\"A1\"><cfRule type=\"expression\" priority=\"1\">\
             <formula>Kosten!A1&gt;1</formula></cfRule><cfRule type=\"colorScale\" priority=\"2\">\
             <colorScale><cfvo type=\"formula\" val=\"Kosten!$A$1\"/><cfvo type=\"max\"/>\
             <color rgb=\"FFFFFFFF\"/><color rgb=\"FFFF0000\"/></colorScale></cfRule>\
             </conditionalFormatting><dataValidations><dataValidation type=\"list\" sqref=\"B1\">\
             <formula1>Kosten!$A$1:$A$9</formula1></dataValidation></dataValidations><hyperlinks>\
             <hyperlink ref=\"A1\" location=\"Kosten!A1\" display=\"Kosten!A1\"/></hyperlinks>",
        );
        let book_xml = with_names(
            "",
            "<definedNames><definedName name=\"Tax\">Kosten!$B$1</definedName></definedNames>",
        );
        let file = book(
            &cells,
            &[
                (SECOND, &other),
                (BOOK, &book_xml),
                (
                    "xl/charts/chart1.xml",
                    "<c:chart><c:f>Kosten!$A$1:$A$3</c:f><c:v>Kosten!A1</c:v></c:chart>",
                ),
                (
                    "xl/drawings/drawing1.xml",
                    "<xdr:wsDr><xdr:sp textlink=\"Kosten!$A$1\"><a:t>Kosten!A1</a:t></xdr:sp></xdr:wsDr>",
                ),
                (
                    "xl/drawings/_rels/drawing1.xml.rels",
                    "<Relationships><Relationship Id=\"rId1\" Type=\"a/hyperlink\" Target=\"#Kosten!A1\"/>\
                     </Relationships>",
                ),
                (
                    "xl/tables/table1.xml",
                    "<table><calculatedColumnFormula>Kosten!A1</calculatedColumnFormula></table>",
                ),
                (
                    "xl/pivotCache/pivotCacheDefinition1.xml",
                    "<pivotCacheDefinition><worksheetSource ref=\"A1:B2\" sheet=\"Kosten\"/>\
                     </pivotCacheDefinition>",
                ),
                (
                    "xl/externalLinks/externalLink1.xml",
                    "<externalLink><sheetName val=\"Kosten!\"/></externalLink>",
                ),
            ],
        );
        let after = rename(&file, 0, "Neue 'Kosten' & mehr").unwrap();
        let new = "'Neue ''Kosten'' &amp; mehr'!";
        let quoted = |xml: String| xml.replace("&apos;", "'").replace("&#39;", "'");
        let first = xml(&after, SHEET);
        assert!(first.contains(&format!("<f>{new}B1+{new}B2&amp;\"Kosten!A1\"</f><v>7</v>")));
        assert!(first.contains("<t>Kosten!A1</t>"), "a text stays: {first}");
        let second = quoted(xml(&after, SECOND));
        for expected in [
            format!("<f>SUM({new}A:A)</f>"),
            format!("<formula>{new}A1&gt;1</formula>"),
            format!("val=\"{new}$A$1\""),
            format!("<formula1>{new}$A$1:$A$9</formula1>"),
            format!("location=\"{new}A1\""),
            "display=\"Kosten!A1\"".to_string(),
        ] {
            assert!(second.contains(&expected), "{expected} in {second}");
        }
        for (part, expected) in [
            (
                BOOK,
                format!("<definedName name=\"Tax\">{new}$B$1</definedName>"),
            ),
            (
                "xl/charts/chart1.xml",
                format!("<c:f>{new}$A$1:$A$3</c:f><c:v>Kosten!A1</c:v>"),
            ),
            (
                "xl/drawings/drawing1.xml",
                format!("textlink=\"{new}$A$1\""),
            ),
            (
                "xl/drawings/_rels/drawing1.xml.rels",
                format!("Target=\"#{}A1\"", new.replace(' ', "%20")),
            ),
            ("xl/tables/table1.xml", format!(">{new}A1<")),
            (
                "xl/pivotCache/pivotCacheDefinition1.xml",
                "sheet=\"Neue 'Kosten' &amp; mehr\"".to_string(),
            ),
            (
                "xl/externalLinks/externalLink1.xml",
                "val=\"Kosten!\"".to_string(),
            ),
        ] {
            let xml = quoted(xml(&after, part));
            assert!(xml.contains(&expected), "{expected} in {xml}");
        }
        let back = rename(&after, 0, "Kosten").unwrap();
        assert_eq!(
            view(&back, 3, Language::English),
            view(&file, 3, Language::English)
        );
    }

    #[test]
    fn a_name_in_an_unknown_place_keeps_the_sheet_as_it_is() {
        for (name, xml) in [
            ("xl/new/new1.xml", "<new><odd>Kosten!A1</odd></new>"),
            ("xl/new/new1.xml", "<new odd=\"Kosten!A1\"/>"),
            ("xl/drawings/old.vml", "<xml><br><x:F>Kosten!A1</x:F></xml>"),
        ] {
            let file = workbook_with(&[(name, xml)]);
            assert_eq!(
                rename(&file, 0, "New"),
                Err(OfficeError::SheetInUse),
                "{xml}"
            );
            assert_eq!(delete(&file, 0), Err(OfficeError::SheetInUse), "{xml}");
            assert!(rename(&file, 3, "New").is_ok(), "{xml}");
        }
    }

    #[test]
    fn a_deleted_sheet_goes_with_what_only_it_uses() {
        let relations = |more: &str| {
            format!(
                "<Relationships><Relationship Id=\"rId1\" Type=\"a/drawing\" \
                 Target=\"../drawings/drawing1.xml\"/>{more}</Relationships>"
            )
        };
        let image = "<Relationships><Relationship Id=\"rId1\" Type=\"a/image\" \
            Target=\"../media/image1.png\"/></Relationships>";
        let own = relations(
            "<Relationship Id=\"rId2\" Type=\"a/comments\" Target=\"/xl/comments1.xml\"/>",
        );
        let types = "<Types><Override PartName=\"/xl/worksheets/sheet4.xml\" ContentType=\"s\"/>\
            <Override PartName=\"/xl/comments1.xml\" ContentType=\"c\"/>\
            <Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"s\"/></Types>";
        let book_xml = with_names(
            "<bookViews><workbookView firstSheet=\"3\" activeTab=\"3\"/></bookViews>",
            "<definedNames><definedName name=\"_xlnm.Print_Area\" localSheetId=\"3\">\
             'Zweites &amp; Blatt'!$A$1</definedName></definedNames>",
        );
        let more: Vec<(&str, &str)> = vec![
            ("xl/worksheets/_rels/sheet4.xml.rels", &own),
            ("xl/drawings/drawing1.xml", "<d/>"),
            ("xl/drawings/_rels/drawing1.xml.rels", image),
            ("xl/comments1.xml", "<comments/>"),
            ("[Content_Types].xml", types),
            (BOOK, &book_xml),
        ];
        let file = book(&formula("A1", "1+1"), &more);
        let last = SheetChange::Delete { sheet: 3 };
        let (after, shown) = made(&file, &last, 3).unwrap();
        assert_eq!(shown, 0, "the one before, past the hidden ones");
        assert_eq!(names(&after), ["Kosten", "Versteckt", "Diagramm"]);
        let left = parts(&after);
        for gone in [
            SECOND,
            "xl/worksheets/_rels/sheet4.xml.rels",
            "xl/drawings/drawing1.xml",
            "xl/drawings/_rels/drawing1.xml.rels",
            "xl/comments1.xml",
            "xl/media/image1.png",
            "xl/calcChain.xml",
        ] {
            assert!(!left.iter().any(|name| name == gone), "{gone}");
        }
        assert_eq!(
            xml(&after, "[Content_Types].xml"),
            "<Types><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"s\"/></Types>"
        );
        let book_after = xml(&after, BOOK);
        assert!(!book_after.contains("definedName"), "{book_after}");
        assert!(book_after.contains("<workbookView activeTab=\"0\"/>"));

        // What the first sheet draws as well stays.
        let shared = relations("");
        let mut more = more;
        more.push(("xl/worksheets/_rels/sheet1.xml.rels", &shared));
        let after = delete(&book("", &more), 3).unwrap();
        let left = parts(&after);
        assert!(left.contains(&"xl/media/image1.png".to_string()));
        assert!(!left.contains(&"xl/comments1.xml".to_string()));
    }

    #[test]
    fn numbers_behind_a_deleted_sheet_move_up() {
        let book_xml = with_names(
            "<bookViews><workbookView activeTab=\"3\"/></bookViews>",
            "<definedNames><definedName name=\"A\" localSheetId=\"0\">1</definedName>\
             <definedName name=\"A\" localSheetId=\"3\">2</definedName></definedNames>",
        );
        let file = book("", &[(BOOK, &book_xml)]);
        let first = SheetChange::Delete { sheet: 0 };
        for shown in [0, 3] {
            let (after, now) = made(&file, &first, shown).unwrap();
            assert_eq!(now, 2);
            let xml = xml(&after, BOOK);
            assert!(xml.contains("activeTab=\"2\""), "{xml}");
            assert!(!xml.contains("localSheetId=\"0\""), "{xml}");
            assert!(xml.contains("localSheetId=\"2\">2<"), "{xml}");
        }
    }

    #[test]
    fn a_sheet_still_needed_is_not_deleted() {
        let mut add_pivot = vec![(
            "xl/worksheets/_rels/sheet4.xml.rels",
            "<Relationships><Relationship Id=\"rId1\" Type=\"a/pivotTable\" \
             Target=\"../pivotTables/pivotTable1.xml\"/></Relationships>",
        )];
        add_pivot.push(("xl/pivotTables/pivotTable1.xml", "<pivotTableDefinition/>"));
        assert_eq!(
            delete(&book("", &add_pivot), 3),
            Err(OfficeError::SheetInUse)
        );

        let name = "<definedNames><definedName name=\"T\">'Zweites &amp; Blatt'!A1</definedName>\
            </definedNames>";
        let named = with_names("", name);
        assert_eq!(
            delete(&book("", &[(BOOK, &named)]), 3),
            Err(OfficeError::SheetInUse)
        );
        for needs in [
            "'zweites &amp; blatt'!A1",
            "SUM('Kosten:Zweites &amp; Blatt'!A1)",
        ] {
            let file = book(&formula("A1", needs), &[]);
            assert_eq!(delete(&file, 3), Err(OfficeError::SheetInUse), "{needs}");
        }
        // Its own formulas don't hold it.
        let own = sheet_xml("", &row(&formula("A1", "'Zweites &amp; Blatt'!B1")), "");
        assert!(delete(&book("", &[(SECOND, &own)]), 3).is_ok());
        // The app would have none left to show.
        let one = delete(&workbook(""), 3).unwrap();
        assert_eq!(delete(&one, 0), Err(OfficeError::Misfit));
    }

    #[test]
    fn results_that_ask_for_the_sheets_go_with_those_that_need_them() {
        let cells = formula("A1", "SHEETS()")
            + &formula("B1", "A1*2")
            + &formula("C1", "1+1")
            + &formula("D1", "INDIRECT(\"Zweites!A1\")");
        let file = book(&cells, &[]);
        let outdated = |file: &[u8]| -> Vec<bool> {
            let cells = view(file, 0, Language::English).cells;
            cells.iter().map(|cell| cell.outdated).collect()
        };
        assert_eq!(outdated(&file), [false; 4]);
        for after in [
            add(&file, "New").unwrap(),
            rename(&file, 3, "Zweites").unwrap(),
            delete(&file, 3).unwrap(),
        ] {
            assert_eq!(outdated(&after), [true, true, false, true]);
            assert!(xml(&after, BOOK).contains("fullCalcOnLoad=\"1\""));
        }
        let calm = add(&book(&formula("A1", "Tax*2"), &[]), "New").unwrap();
        assert_eq!(outdated(&calm), [false], "nothing asked");
    }

    #[test]
    fn any_order_of_changes_is_read_back_as_it_was_made() {
        // Always the same numbers, so a failure comes again.
        let mut seed = 11_u64;
        let mut random = |most: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % most
        };
        let tried = [
            "Q1", "It's", "Ü & <x>", "Plain", "a b", "TRUE", "R1C1", "Sheet1",
        ];
        let mut done = [0; 3];
        for _ in 0..40 {
            let mut file = workbook("");
            for step in 0..12 {
                let sheets = opened(&file).unwrap().1.sheet_names();
                let sheet = &sheets[random(sheets.len())];
                let name = tried[random(tried.len())].to_string();
                let kind = random(3);
                let change = match kind {
                    0 => SheetChange::Add { name },
                    1 => SheetChange::Rename {
                        sheet: sheet.sheet,
                        name,
                    },
                    _ => SheetChange::Delete { sheet: sheet.sheet },
                };
                let shown = sheets[random(sheets.len())].sheet;
                match made(&file, &change, shown) {
                    Ok((after, _)) => {
                        file = after;
                        done[kind] += 1;
                    }
                    Err(error) => assert!(
                        matches!(
                            error,
                            OfficeError::SheetNameTaken
                                | OfficeError::SheetInUse
                                | OfficeError::Misfit
                        ),
                        "{change:?}: {error}"
                    ),
                }
                // A formula that names a sheet, as the app sends it.
                let sheets = opened(&file).unwrap().1.sheet_names();
                let at = &sheets[random(sheets.len())];
                let to = &sheets[random(sheets.len())];
                let mut typed = number(&format!("A{}", step + 1), 1.0);
                typed.sheet = at.sheet;
                typed.value = Some(Value::Formula {
                    formula: format!("SUM('{}'!B1:B9)", to.name.replace('\'', "''")),
                });
                if random(3) == 0 {
                    file = written(&file, vec![typed]).unwrap();
                }
            }
        }
        assert!(done.iter().all(|count| *count > 40), "{done:?}");
    }
}

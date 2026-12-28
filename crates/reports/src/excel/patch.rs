//! Changed cells put into the original workbook: only the rows they stand in are written anew,
//! and results that no longer hold are taken out.

use std::{
    collections::{hash_map::Entry, BTreeMap, HashMap, HashSet},
    io::{Read, Seek},
    sync::Arc,
};

use quick_xml::escape::partial_escape;

use super::{
    address::{Area, Place},
    calculate::Values,
    conditions::{self, with_rules, Planned},
    formula::{self, Names},
    frame::{check_sizes, default_width, merged_after, widths, with_merged, with_widths},
    model::{
        Change, Edits, FormatKind, Lock, Look, MergeChange, RuleEntry, SheetLine, SizeChange, Value,
    },
    outdated::{outdated, Cells, Node},
    shown::{self, serial_of, Language},
    source::{escaped, is_true, Cell, Grid, Spread, Stored},
    styles::Wanted,
    workbook::{is_protected, locked, merged, read_row, Locks, Workbook},
    STYLES,
};
use crate::office::{
    package::{Changes, Package},
    xml::{with_attribute, Tree},
    OfficeError,
};

/// Excel's own limit for a cell.
const MAX_TEXT: usize = 32_767;

/// More than anyone edits by hand between two saves; each is compared with every locked area.
const MAX_CHANGES: usize = 10_000;

/// What the sheets read to follow the formulas may take together.
pub(super) const MAX_READ: usize = 64 * 1024 * 1024;

/// What the texts with pieces of different looks may take together: each cell gets its own copy.
const MAX_PIECES: usize = 32 * 1024 * 1024;

/// What a cell holds, to compare a file written with what it was meant to say.
#[derive(Debug, Clone, Default, PartialEq)]
struct Fact {
    formula: Option<String>,
    stored: Stored,
    /// Its text with the looks of its pieces, as the file has them.
    pieces: Option<Arc<str>>,
    look: usize,
}

type Facts = BTreeMap<Place, Fact>;

/// What a sheet says, as far as a save can change it.
#[derive(Debug, PartialEq)]
pub(super) struct Said {
    cells: Facts,
    /// By column, and whether it is hidden.
    widths: Vec<(f64, bool)>,
    /// Of the rows that aren't like the others.
    heights: BTreeMap<u32, (Option<f64>, bool)>,
    merged: HashSet<Area>,
    rules: conditions::Lines,
}

/// What changes around the cells of a sheet.
#[derive(Default)]
pub(super) struct FrameEdit {
    sizes: Vec<SizeChange>,
    /// All areas merged from now on; `None` when they stay.
    merged: Option<Vec<Area>>,
    /// All rules from now on; `None` when they stay.
    rules: Option<Vec<Planned>>,
}

/// The parts that make a workbook hold the changes sent, and what its changed sheets then say.
pub struct Patch {
    pub changes: Changes,
    expected: HashMap<usize, Said>,
    /// Whether a cell holds something else, so that results may be missing.
    pub changes_content: bool,
    /// How the changed cells look.
    looks: Vec<(usize, Place, Look)>,
    rules: Vec<(usize, Vec<Planned>)>,
}

/// What becomes of one cell.
pub(super) struct Edit {
    /// `None` to leave what it holds.
    content: Option<Content>,
    /// The text it keeps, its pieces in their new looks.
    pieces: Option<String>,
    look: usize,
    /// Whether its row may need another height.
    fits: bool,
}

enum Content {
    Formula(String),
    Stored(Stored),
}

/// The changes sent for one sheet.
#[derive(Default)]
struct SheetEdits {
    cells: BTreeMap<Place, Change>,
    sizes: Vec<SizeChange>,
    merges: Vec<MergeChange>,
    rules: Option<Vec<RuleEntry>>,
}

/// The changes `sent`, made on `workbook`; no parts at all when it is so already.
pub fn patch<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &mut Workbook,
    sent: impl Into<Edits>,
) -> Result<Patch, OfficeError> {
    let sent = sent.into();
    let mut patch = Patch {
        changes: Changes::new(),
        expected: HashMap::new(),
        changes_content: false,
        looks: Vec::new(),
        rules: Vec::new(),
    };
    if sent.changes.len() > MAX_CHANGES {
        return Err(OfficeError::Misfit);
    }
    let mut by_sheet: BTreeMap<usize, SheetEdits> = BTreeMap::new();
    for size in sent.sizes {
        by_sheet.entry(size.sheet).or_default().sizes.push(size);
    }
    for merge in sent.merges {
        by_sheet.entry(merge.sheet).or_default().merges.push(merge);
    }
    for change in sent.rules {
        let sheet = by_sheet.entry(change.sheet).or_default();
        if sheet.rules.replace(change.rules).is_some() {
            return Err(OfficeError::Misfit);
        }
    }
    for change in sent.changes {
        let place = Place::parse(&change.cell).ok_or(OfficeError::Misfit)?;
        let sheet = by_sheet.entry(change.sheet).or_default();
        if sheet.cells.insert(place, change).is_some() {
            return Err(OfficeError::Misfit);
        }
    }
    let types_formula = by_sheet
        .values()
        .flat_map(|sheet| sheet.cells.values())
        .any(|change| matches!(change.value, Some(Value::Formula { .. })));
    let names = match types_formula {
        true => workbook.names(package)?,
        false => Names {
            sheets: Vec::new(),
            tables: Vec::new(),
        },
    };

    let mut edits: HashMap<usize, BTreeMap<Place, Edit>> = HashMap::new();
    let mut frames: HashMap<usize, FrameEdit> = HashMap::new();
    let mut formulas_changed = false;
    let mut pieces_length = 0;
    for (number, sent) in by_sheet {
        let part = workbook.sheets.get(number).and_then(|sheet| sheet.shown());
        let part = part.ok_or(OfficeError::Misfit)?.to_string();
        let xml = package.part(&part)?.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let grid = Grid::read(&tree)?;
        if is_protected(&tree) {
            return Err(OfficeError::Misfit);
        }
        let Locks { locked, tables } = locked(package, &part, &grid)?;
        let mut changes = sent.cells;
        let mut areas = merged(&tree);
        let mut frame = FrameEdit::default();
        if !sent.merges.is_empty() {
            let blocked: Vec<Area> = locked.iter().map(|(area, _)| *area).chain(tables).collect();
            let (all, new) = merged_after(&areas, &sent.merges, &blocked)?;
            // What a merged area covers would be lost from sight, yet still count in formulas.
            for cell in grid.cells() {
                let holds = cell.formula.is_some() || cell.stored != Stored::Nothing;
                let is_covered =
                    |area: &Area| area.contains(cell.place) && area.first != cell.place;
                if holds && new.iter().any(is_covered) {
                    let change = changes.entry(cell.place).or_default();
                    change.value.get_or_insert(Value::Empty);
                }
            }
            areas = all;
            frame.merged = Some(areas.clone());
        }
        check_sizes(&sent.sizes)?;
        frame.sizes = sent.sizes;
        if let Some(rules) = sent.rules {
            let from_1904 = workbook.from_1904;
            frame.rules = conditions::planned(&tree, &mut workbook.styles, rules, from_1904)?;
        }
        if let Some(rules) = &frame.rules {
            patch.rules.push((number, rules.clone()));
        }
        if frame.merged.is_some() || !frame.sizes.is_empty() || frame.rules.is_some() {
            frames.insert(number, frame);
        }
        // A locked cell may still look different, but a pivot table is drawn anew by Excel. The
        // cells under a merged one hold the lines at its right and bottom.
        let is_locked = |place, change: &Change| {
            locked.iter().any(|(area, why)| {
                area.contains(place) && (change.value.is_some() || *why == Lock::Pivot)
            }) || !matches!(change.value, None | Some(Value::Empty))
                && areas
                    .iter()
                    .any(|area| area.contains(place) && area.first != place)
        };
        let columns = column_looks(&tree);
        for (place, change) in changes {
            if is_locked(place, &change) {
                return Err(OfficeError::Misfit);
            }
            let old = grid.cell(place);
            let base = look_at(&grid, &columns, place);
            let edit = edit_of(workbook, (&tree, &names), old, base, &change)?;
            pieces_length += edit.pieces.as_ref().map_or(0, String::len);
            if pieces_length > MAX_PIECES {
                return Err(OfficeError::TooLarge);
            }
            let is_same = edit.look == old.map_or(base, |old| old.look.unwrap_or(0));
            if edit.content.is_none() && edit.pieces.is_none() && is_same {
                continue;
            }
            formulas_changed |= edit.content.as_ref().is_some_and(|content| {
                let had = old.is_some_and(|old| old.formula.is_some());
                had != matches!(content, Content::Formula(_))
            });
            let look = look_of(workbook, edit.look);
            patch.looks.push((number, place, look));
            edits.entry(number).or_default().insert(place, edit);
        }
    }
    if edits.is_empty() && frames.is_empty() {
        return Ok(patch);
    }

    let stale = follow(package, workbook, &edits)?;
    let touched = edits.keys().chain(stale.keys()).chain(frames.keys());
    let touched: HashSet<usize> = touched.copied().collect();
    let none = (BTreeMap::new(), Cells::default(), FrameEdit::default());
    for number in touched {
        let part = workbook.sheets[number].part.clone();
        let part = part.ok_or(OfficeError::Unreadable)?;
        let xml = package.part(&part)?.ok_or(OfficeError::Unreadable)?;
        let edits = edits.get(&number).unwrap_or(&none.0);
        let stale = stale.get(&number).unwrap_or(&none.1);
        let frame = frames.get(&number).unwrap_or(&none.2);
        let (xml, said) = patch_sheet(workbook, xml, edits, stale, frame)?;
        if let Some(xml) = xml {
            patch.changes.insert(part, xml);
        }
        patch.expected.insert(number, said);
    }
    if let Some(xml) = workbook.styles.added_to()? {
        match package.name_of(STYLES)? {
            Some(name) => {
                patch.changes.insert(name, xml);
            }
            None => {
                package.add_part(STYLES, xml, &mut patch.changes)?;
            }
        }
    }
    let holds_content = |edit: &Edit| edit.content.is_some();
    patch.changes_content = edits.values().flat_map(BTreeMap::values).any(holds_content);
    if patch.changes_content {
        let xml = recalculated(&workbook.xml)?;
        patch.changes.insert(package.document.clone(), xml);
    }
    if formulas_changed {
        // It lists the cells with formulas, and Excel takes a list that is wrong for damage.
        package.remove_part("calcChain", &mut patch.changes)?;
    }
    Ok(patch)
}

impl Patch {
    /// Writes the results `found` into their cells, on top of the changes.
    pub fn take_in<R: Read + Seek>(
        &mut self,
        package: &mut Package<R>,
        workbook: &Workbook,
        found: &Values,
    ) -> Result<(), OfficeError> {
        for (number, results) in found {
            let part = workbook.sheets.get(*number);
            let part = part.and_then(|sheet| sheet.part.as_ref());
            let part = part.ok_or(OfficeError::Unreadable)?;
            let xml = package.changed(part, &self.changes)?;
            let xml = with_addresses(xml.ok_or(OfficeError::Unreadable)?)?;
            let tree = Tree::parse(&xml)?;
            let grid = Grid::read(&tree)?;
            let expected = match self.expected.entry(*number) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(said(workbook, &tree, &grid)?),
            };
            let mut rows: BTreeMap<u32, RowEdit> = BTreeMap::new();
            for (place, result) in results {
                let cell = grid.cell(*place).ok_or(OfficeError::Unreadable)?;
                let fact = expected.cells.get_mut(place);
                fact.ok_or(OfficeError::Unreadable)?.stored = result.clone();
                let row = rows.entry(place.row).or_default();
                let cell = with_result(&tree, cell, result)?;
                row.cells.insert(place.column, Some(cell));
            }
            let xml = with_rows(&tree, &grid, &rows)?;
            self.changes.insert(part.clone(), xml);
        }
        Ok(())
    }
}

/// `cell`, which holds a formula, with `result`.
fn with_result(tree: &Tree, cell: &Cell, result: &Stored) -> Result<String, OfficeError> {
    let (kind, value) = match result {
        Stored::Number(number) => (None, number_text(*number)),
        Stored::Bool(value) => (Some("b"), u8::from(*value).to_string()),
        Stored::Text(text) => (Some("str"), partial_escape(escaped(text)).into_owned()),
        Stored::Error(error) => (Some("e"), error.clone()),
        Stored::Nothing | Stored::Shared(_) => return Err(OfficeError::Misfit),
    };
    let mut written = with_attribute(tree.start_tag(cell.element), "t", kind)?;
    for child in &cell.element.children {
        if !matches!(tree.name(child), "v" | "is") {
            written += tree.raw(child);
            if tree.name(child) == "f" {
                written += &format!("<v>{value}</v>");
            }
        }
    }
    Ok(written + "</c>")
}

/// Whether `package`, just written, says what `patch` was to make it say.
pub fn says<R: Read + Seek>(package: &mut Package<R>, patch: &Patch) -> Result<bool, OfficeError> {
    let workbook = Workbook::read(package)?;
    let mut read = HashMap::new();
    for number in patch.expected.keys() {
        let sheet = workbook.sheets.get(*number);
        let part = sheet.and_then(|sheet| sheet.part.clone());
        let xml = package.part(&part.ok_or(OfficeError::Unreadable)?)?;
        let xml = xml.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let mut rules = patch.rules.iter().filter(|(sheet, _)| sheet == number);
        if !rules.all(|(_, rules)| conditions::are(&tree, &workbook.styles, rules)) {
            return Ok(false);
        }
        read.insert(*number, said(&workbook, &tree, &Grid::read(&tree)?)?);
    }
    let looks_right = patch.looks.iter().all(|(sheet, place, look)| {
        let fact = read.get(sheet).and_then(|said| said.cells.get(place));
        fact.is_none_or(|fact| look_of(&workbook, fact.look) == *look)
    });
    Ok(looks_right && read == patch.expected)
}

fn look_of(workbook: &Workbook, look: usize) -> Look {
    let styles = &workbook.styles;
    styles.look(
        look,
        &styles.format(look, Language::default(), workbook.from_1904),
    )
}

fn said(workbook: &Workbook, tree: &Tree, grid: &Grid) -> Result<Said, OfficeError> {
    let heights = grid.rows.iter().filter_map(|row| read_row(tree, row));
    Ok(Said {
        cells: facts(workbook, tree, grid)?,
        widths: widths(tree),
        heights: heights
            .map(|row| (row.row, (row.height, row.hidden)))
            .collect(),
        merged: merged(tree).into_iter().collect(),
        rules: conditions::lines(tree)?,
    })
}

impl Said {
    /// Takes on what `frame` changes.
    fn change(&mut self, frame: &FrameEdit, usual_width: f64) {
        for change in &frame.sizes {
            for number in change.first..=change.last {
                match change.line {
                    SheetLine::Columns => {
                        let width = &mut self.widths[number as usize - 1].0;
                        *width = change.size.unwrap_or(usual_width);
                    }
                    SheetLine::Rows => {
                        let hidden = self.heights.get(&number).is_some_and(|row| row.1);
                        self.heights.insert(number, (change.size, hidden));
                    }
                }
            }
        }
        self.heights
            .retain(|_, (height, hidden)| height.is_some() || *hidden);
        if let Some(merged) = &frame.merged {
            self.merged = merged.iter().copied().collect();
        }
    }
}

/// What the cells of `grid` hold; those that hold nothing and look plain are left out.
fn facts(workbook: &Workbook, tree: &Tree, grid: &Grid) -> Result<Facts, OfficeError> {
    let mut facts = Facts::new();
    for cell in grid.cells() {
        let fact = Fact {
            formula: cell.formula.as_ref().map(|formula| formula.text.clone()),
            stored: workbook.resolved(&cell.stored)?,
            pieces: workbook.pieces(tree, cell),
            look: cell.look.unwrap_or(0),
        };
        if !fact.is_nothing() {
            facts.insert(cell.place, fact);
        }
    }
    Ok(facts)
}

impl Fact {
    fn is_nothing(&self) -> bool {
        self.formula.is_none() && self.stored == Stored::Nothing && self.look == 0
    }
}

fn column_looks(tree: &Tree) -> Vec<(u32, u32, usize)> {
    let columns = tree.child(&tree.root, "cols");
    columns
        .iter()
        .flat_map(|columns| tree.children(columns, "col"))
        .filter_map(|column| {
            let number = |name| tree.attribute(column, name)?.parse::<u32>().ok();
            Some((number("min")?, number("max")?, number("style")? as usize))
        })
        .collect()
}

/// The look of the cell at `place`, which a new one takes from its row, else its column.
fn look_at(grid: &Grid, columns: &[(u32, u32, usize)], place: Place) -> usize {
    if let Some(cell) = grid.cell(place) {
        return cell.look.unwrap_or(0);
    }
    let of_column = || {
        let mut columns = columns.iter();
        let column = columns.find(|(first, last, _)| (*first..=*last).contains(&place.column));
        column.map(|(_, _, look)| *look)
    };
    let of_row = grid.row(place.row).and_then(|row| row.look);
    of_row.or_else(of_column).unwrap_or(0)
}

fn edit_of(
    workbook: &mut Workbook,
    (tree, names): (&Tree, &Names),
    old: Option<&Cell>,
    base: usize,
    change: &Change,
) -> Result<Edit, OfficeError> {
    let old_look = look_of(workbook, base);
    let kind = old_look.format;
    let half_points = match change.size.map(|size| size * 2.0) {
        // Excel's own limits.
        Some(halves) if !(2.0..=818.0).contains(&halves) || halves.fract() != 0.0 => {
            return Err(OfficeError::Misfit);
        }
        halves => halves.map(|halves| halves as u16),
    };
    let mut wanted = Wanted {
        bold: change.bold,
        italic: change.italic,
        underline: change.underline,
        strikethrough: change.strikethrough,
        half_points,
        color: change.color,
        fill: change.fill,
        align: change.align,
        vertical: change.vertical,
        wrap: change.wrap,
        borders: change.borders,
        format: None,
    };
    let content = match &change.value {
        None => None,
        Some(Value::Empty) => Some(Content::Stored(Stored::Nothing)),
        Some(Value::Text { text }) => {
            let is_allowed = |c: char| !c.is_control() || matches!(c, '\t' | '\n');
            let fits = text.encode_utf16().count() <= MAX_TEXT
                && text.chars().all(is_allowed)
                && !text.contains(['\u{fffe}', '\u{ffff}']);
            if !fits {
                return Err(OfficeError::Misfit);
            }
            Some(Content::Stored(match text.is_empty() {
                true => Stored::Nothing,
                false => Stored::Text(text.clone()),
            }))
        }
        Some(Value::Number { number, percent }) => {
            if !number.is_finite() {
                return Err(OfficeError::Misfit);
            }
            if *percent && kind != FormatKind::Percent {
                let hundredth = number * 100.0;
                let is_whole = (hundredth - hundredth.round()).abs() < 1e-9;
                wanted.format = Some(match is_whole {
                    true => shown::PERCENT,
                    false => shown::PERCENT_WITH_DECIMALS,
                });
            }
            Some(Content::Stored(Stored::Number(*number)))
        }
        Some(Value::Date { date }) => {
            let (serial, format) =
                serial_of(date, workbook.from_1904).ok_or(OfficeError::Misfit)?;
            if kind != FormatKind::Date {
                wanted.format = Some(format);
            }
            Some(Content::Stored(Stored::Number(serial)))
        }
        Some(Value::Bool { bool }) => Some(Content::Stored(Stored::Bool(*bool))),
        Some(Value::Formula { formula }) => {
            let formula = formula::checked(formula, names).ok_or(OfficeError::Formula)?;
            Some(Content::Formula(formula))
        }
        Some(Value::Error { .. }) => return Err(OfficeError::Misfit),
    };
    // Typed again as it was, it changes nothing, and outdates nothing.
    let content = match (content, old) {
        (
            Some(Content::Formula(new)),
            Some(Cell {
                formula: Some(old), ..
            }),
        ) if old.text == new => None,
        (Some(Content::Stored(new)), Some(old))
            if old.formula.is_none() && workbook.resolved(&old.stored)? == new =>
        {
            None
        }
        (Some(Content::Stored(Stored::Nothing)), None) => None,
        (content, _) => content,
    };
    if let Some(format) = change.number_format {
        wanted.format = Some(workbook.styles.format_like(base, format)?);
    }
    let pieces = match old.filter(|_| content.is_none() && wanted.changes_font()) {
        Some(old) => workbook.pieces(tree, old),
        None => None,
    };
    let pieces = match pieces {
        Some(pieces) => {
            let new = workbook.styles.pieces_like(&pieces, &wanted)?;
            Some(new).filter(|new| **new != *pieces)
        }
        None => None,
    };
    let look = workbook.styles.variant(base, wanted)?;
    let new_look = look_of(workbook, look);
    Ok(Edit {
        fits: (new_look.size, new_look.wrap) != (old_look.size, old_look.wrap)
            || new_look.wrap && (content.is_some() || pieces.is_some()),
        content,
        pieces,
        look,
    })
}

/// The cells, by sheet, whose results the edits outdate.
fn follow<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    edits: &HashMap<usize, BTreeMap<Place, Edit>>,
) -> Result<HashMap<usize, Cells>, OfficeError> {
    let mut changed: HashMap<usize, Cells> = HashMap::new();
    for (sheet, edits) in edits {
        for (place, edit) in edits {
            if edit.content.is_some() {
                let cells = changed.entry(*sheet).or_default();
                cells.add((*place).into());
            }
        }
    }
    if changed.is_empty() {
        return Ok(HashMap::new());
    }
    let mut nodes = Vec::new();
    let mut read = 0;
    for (number, sheet) in workbook.sheets.iter().enumerate() {
        let Some(part) = &sheet.part else {
            continue;
        };
        let xml = package.part(part)?.ok_or(OfficeError::Unreadable)?;
        read += xml.len();
        if read > MAX_READ {
            return Err(OfficeError::TooLarge);
        }
        if !xml.contains("<f") {
            continue;
        }
        let tree = Tree::parse(&xml)?;
        for cell in Grid::read(&tree)?.cells() {
            let Some(formula) = &cell.formula else {
                continue;
            };
            let edit = edits.get(&number).and_then(|edits| edits.get(&cell.place));
            if edit.is_some_and(|edit| edit.content.is_some()) {
                continue;
            }
            nodes.push(Node {
                sheet: number,
                fills: match formula.spread {
                    Spread::Over(area) => area,
                    _ => cell.place.into(),
                },
                needs: formula::needs(&formula.text),
            });
        }
    }
    let names: Vec<_> = workbook.sheets.iter().map(|s| s.name.clone()).collect();
    Ok(outdated(&names, &nodes, changed))
}

/// What becomes of a row: its cells, by column, each `None` for one that goes, and its height.
#[derive(Default)]
struct RowEdit {
    cells: BTreeMap<u32, Option<String>>,
    height: Option<Height>,
}

enum Height {
    Points(f64),
    Usual,
    /// Worked out anew by Excel, unless a user set it.
    Fitting,
}

/// The sheet `xml` with `edits` and `frame`, and without the results in `stale`, `None` when it stays as it is,
/// and what it then says.
pub(super) fn patch_sheet(
    workbook: &Workbook,
    xml: String,
    edits: &BTreeMap<Place, Edit>,
    stale: &Cells,
    frame: &FrameEdit,
) -> Result<(Option<String>, Said), OfficeError> {
    let original = xml;
    let xml = with_addresses(original.clone())?;
    let tree = Tree::parse(&xml)?;
    let grid = Grid::read(&tree)?;
    let mut said = said(workbook, &tree, &grid)?;
    said.change(frame, default_width(&tree));
    let facts = &mut said.cells;

    // Groups whose first cell gets something else: the others then need the formula themselves.
    let broken: HashSet<usize> = grid
        .cells()
        .filter_map(|cell| match cell.formula.as_ref()?.spread {
            Spread::First(group) => {
                let edit = edits.get(&cell.place)?;
                edit.content.as_ref().map(|_| group)
            }
            _ => None,
        })
        .collect();
    let mut arrays: Vec<Area> = Vec::new();
    let mut rows: BTreeMap<u32, RowEdit> = BTreeMap::new();
    for (place, _) in edits.iter().filter(|(_, edit)| edit.fits) {
        rows.entry(place.row).or_default().height = Some(Height::Fitting);
    }
    for change in frame.sizes.iter().filter(|c| c.line == SheetLine::Rows) {
        for row in change.first..=change.last {
            let height = change.size.map_or(Height::Usual, Height::Points);
            rows.entry(row).or_default().height = Some(height);
        }
    }
    let mut put = |place: Place, cell: Option<String>| {
        rows.entry(place.row)
            .or_default()
            .cells
            .insert(place.column, cell);
    };
    for cell in grid.cells() {
        let edit = edits.get(&cell.place);
        if edit.is_some_and(|edit| edit.content.is_some()) {
            continue;
        }
        let look = edit.map(|edit| edit.look);
        let pieces = edit.and_then(|edit| edit.pieces.as_deref());
        let spread = cell.formula.as_ref().map(|formula| formula.spread);
        if let Some(Spread::Over(area)) = spread {
            arrays.push(area);
        }
        let is_result = spread.is_some() || arrays.iter().any(|area| area.contains(cell.place));
        let is_stale = is_result && cell.stored != Stored::Nothing && stale.contains(cell.place)
            || spread.is_some() && cell.has_result && stale.contains(cell.place);
        let loses_group = matches!(spread, Some(Spread::Member(group)) if broken.contains(&group));
        if !is_stale && !loses_group && look.is_none() {
            continue;
        }
        put(
            cell.place,
            Some(rewritten(
                &tree,
                cell,
                (is_stale, loses_group),
                (look, pieces),
            )?),
        );
        if let Some(mut fact) = facts.remove(&cell.place) {
            if is_stale {
                fact.stored = Stored::Nothing;
            }
            fact.look = look.unwrap_or(fact.look);
            if let Some(pieces) = pieces {
                fact.pieces = Some(pieces.into());
            }
            if !fact.is_nothing() {
                facts.insert(cell.place, fact);
            }
        } else if let Some(look) = look.filter(|look| *look != 0) {
            let fact = Fact {
                look,
                ..Fact::default()
            };
            facts.insert(cell.place, fact);
        }
    }
    for (place, edit) in edits {
        if edit.content.is_none() && grid.cell(*place).is_some() {
            continue;
        }
        let mut fact = Fact {
            look: edit.look,
            ..Fact::default()
        };
        match &edit.content {
            Some(Content::Formula(formula)) => fact.formula = Some(formula.clone()),
            Some(Content::Stored(stored)) => fact.stored = stored.clone(),
            None => {}
        }
        put(*place, new_cell(*place, &fact));
        facts.remove(place);
        if !fact.is_nothing() {
            facts.insert(*place, fact);
        }
    }
    let mut patched = match rows.is_empty() {
        true => original.clone(),
        false => with_dimension(with_rows(&tree, &grid, &rows)?, edits)?,
    };
    patched = with_widths(patched, &frame.sizes)?;
    if let Some(merged) = &frame.merged {
        patched = with_merged(&patched, merged)?;
    }
    if let Some(rules) = &frame.rules {
        (patched, said.rules) = with_rules(&patched, rules)?;
    }
    Ok((Some(patched).filter(|new| *new != original), said))
}

/// `cell` without its result, or with the formula it shared written out, and with another look,
/// also of the pieces of its text.
fn rewritten(
    tree: &Tree,
    cell: &Cell,
    (is_stale, loses_group): (bool, bool),
    (look, pieces): (Option<usize>, Option<&str>),
) -> Result<String, OfficeError> {
    let mut start = tree.start_tag(cell.element).to_string();
    if is_stale {
        // It says what kind of result there is.
        start = with_attribute(&start, "t", None)?;
    }
    if let Some(look) = look {
        start = with_attribute(&start, "s", Some(&look.to_string()))?;
    }
    if pieces.is_some() {
        start = with_attribute(&start, "t", Some("inlineStr"))?;
    }
    let mut written = start;
    for child in &cell.element.children {
        match (tree.name(child), &cell.formula) {
            ("v" | "is", _) if is_stale => {}
            ("v" | "is", _) if pieces.is_some() => {
                written += &format!("<is>{}</is>", pieces.unwrap_or_default());
            }
            ("f", Some(formula)) if loses_group => {
                written += &format!("<f>{}</f>", partial_escape(formula.text.as_str()));
            }
            _ => written += tree.raw(child),
        }
    }
    if written.ends_with("/>") && cell.element.children.is_empty() {
        return Ok(written);
    }
    Ok(written + "</c>")
}

/// `None` for a cell that needs no element of its own.
fn new_cell(place: Place, fact: &Fact) -> Option<String> {
    if fact.is_nothing() {
        return None;
    }
    let (kind, inner) = match (&fact.formula, &fact.stored) {
        (Some(formula), _) => ("", format!("<f>{}</f>", partial_escape(formula.as_str()))),
        (None, Stored::Text(text)) => (
            " t=\"inlineStr\"",
            format!(
                "<is><t xml:space=\"preserve\">{}</t></is>",
                partial_escape(escaped(text))
            ),
        ),
        (None, Stored::Number(number)) => ("", format!("<v>{}</v>", number_text(*number))),
        (None, Stored::Bool(value)) => (" t=\"b\"", format!("<v>{}</v>", u8::from(*value))),
        // Never sent: a cell is given neither a shared text nor an error.
        (None, Stored::Nothing | Stored::Shared(_) | Stored::Error(_)) => ("", String::new()),
    };
    let look = match fact.look {
        0 => String::new(),
        look => format!(" s=\"{look}\""),
    };
    Some(format!("<c r=\"{place}\"{look}{kind}>{inner}</c>"))
}

pub fn number_text(number: f64) -> String {
    let size = number.abs();
    match size != 0.0 && !(1e-5..1e15).contains(&size) {
        true => format!("{number:E}"),
        false => number.to_string(),
    }
}

/// The sheet with the cells in `rows`; every other row stays as it stands.
fn with_rows(
    tree: &Tree,
    grid: &Grid,
    rows: &BTreeMap<u32, RowEdit>,
) -> Result<String, OfficeError> {
    let source = tree.source;
    let mut data = String::with_capacity(grid.data.inner.len() + 1024);
    let mut from = grid.data.inner.start;
    let mut old_rows = grid.rows.iter().peekable();
    for (number, RowEdit { cells, height }) in rows {
        while old_rows.next_if(|row| row.number < *number).is_some() {}
        match old_rows.next_if(|row| row.number == *number) {
            Some(row) => {
                data += &source[from..row.element.range.start];
                from = row.element.range.end;
                let mut start = tree.start_tag(row.element).to_string();
                let is_new = |column: &u32| !row.cells.iter().any(|c| c.place.column == *column);
                if cells.keys().any(is_new) {
                    // How far the row reaches: a hint, and wrong once a cell is added.
                    start = with_attribute(&start, "spans", None)?;
                }
                let is_set = is_true(tree.attribute(row.element, "customHeight"));
                let own = match height {
                    Some(Height::Points(points)) => Some((Some(points.to_string()), Some("1"))),
                    Some(Height::Usual) => Some((None, None)),
                    Some(Height::Fitting) if !is_set => Some((None, None)),
                    _ => None,
                };
                if let Some((points, custom)) = own {
                    start = with_attribute(&start, "ht", points.as_deref())?;
                    start = with_attribute(&start, "customHeight", custom)?;
                }
                data += start.trim_end_matches("/>").trim_end_matches('>');
                data.push('>');
                let mut new = cells.iter().peekable();
                for cell in &row.cells {
                    while let Some((_, cell)) =
                        new.next_if(|(column, _)| **column < cell.place.column)
                    {
                        data.extend(cell.as_deref());
                    }
                    match new.next_if(|(column, _)| **column == cell.place.column) {
                        Some((_, changed)) => data.extend(changed.as_deref()),
                        None => data += tree.raw(cell.element),
                    }
                }
                data.extend(new.filter_map(|(_, cell)| cell.as_deref()));
                for other in &row.element.children {
                    if tree.name(other) != "c" {
                        data += tree.raw(other);
                    }
                }
                data += "</row>";
            }
            None => {
                let cells: String = cells.values().filter_map(|cell| cell.as_deref()).collect();
                let height = match height {
                    Some(Height::Points(points)) => {
                        format!(" ht=\"{points}\" customHeight=\"1\"")
                    }
                    _ => String::new(),
                };
                if cells.is_empty() && height.is_empty() {
                    continue;
                }
                let next = old_rows.peek();
                let at = next.map_or(grid.data.inner.end, |row| row.element.range.start);
                data += &source[from..at.max(from)];
                from = at.max(from);
                data += &format!("<row r=\"{number}\"{height}>{cells}</row>");
            }
        }
    }
    data += &source[from..grid.data.inner.end.max(from)];
    let element = grid.data;
    let start = tree.start_tag(element);
    let start = start.trim_end_matches("/>").trim_end_matches('>');
    Ok(format!(
        "{}{start}>{data}</sheetData>{}",
        &source[..element.range.start],
        &source[element.range.end..]
    ))
}

/// The sheet with the area it says it uses stretched over the edited cells.
fn with_dimension(xml: String, edits: &BTreeMap<Place, Edit>) -> Result<String, OfficeError> {
    let tree = Tree::parse(&xml)?;
    let Some(element) = tree.child(&tree.root, "dimension") else {
        return Ok(xml);
    };
    let area = tree.attribute(element, "ref");
    let Some(mut area) = area.and_then(|area| Area::parse(&area)) else {
        return Ok(xml);
    };
    let before = area;
    for place in edits.keys().filter(|place| !before.contains(**place)) {
        area.first.row = area.first.row.min(place.row);
        area.first.column = area.first.column.min(place.column);
        area.last.row = area.last.row.max(place.row);
        area.last.column = area.last.column.max(place.column);
    }
    if area == before {
        return Ok(xml);
    }
    let start = with_attribute(tree.start_tag(element), "ref", Some(&area.to_string()))?;
    let end = element.range.start + tree.start_tag(element).len();
    Ok(format!(
        "{}{start}{}",
        &xml[..element.range.start],
        &xml[end..]
    ))
}

/// The sheet with an address on every row and cell: with some left out, one put in between would
/// move those after it.
fn with_addresses(xml: String) -> Result<String, OfficeError> {
    let tree = Tree::parse(&xml)?;
    let grid = Grid::read(&tree)?;
    if grid.has_addresses {
        return Ok(xml);
    }
    let mut written = String::with_capacity(xml.len() * 2);
    let mut from = 0;
    let mut address = |element: &crate::office::xml::Element, name: String| {
        written.push_str(&xml[from..element.range.start]);
        let start = tree.start_tag(element);
        written.push_str(&with_attribute(start, "r", Some(&name))?);
        from = element.range.start + start.len();
        Ok::<(), OfficeError>(())
    };
    for row in &grid.rows {
        address(row.element, row.number.to_string())?;
        for cell in &row.cells {
            address(cell.element, cell.place.to_string())?;
        }
    }
    written.push_str(&xml[from..]);
    Ok(written)
}

/// The workbook's part, telling programs to work everything out anew on opening it.
pub(super) fn recalculated(xml: &str) -> Result<String, OfficeError> {
    let tree = Tree::parse(xml)?;
    if let Some(element) = tree.child(&tree.root, "calcPr") {
        let start = tree.start_tag(element);
        let new = with_attribute(start, "fullCalcOnLoad", Some("1"))?;
        let end = element.range.start + start.len();
        return Ok(format!(
            "{}{new}{}",
            &xml[..element.range.start],
            &xml[end..]
        ));
    }
    // The order of these is fixed.
    let before = [
        "definedNames",
        "externalReferences",
        "functionGroups",
        "sheets",
    ];
    let before = before.iter().find_map(|name| tree.child(&tree.root, name));
    let at = before.ok_or(OfficeError::Unreadable)?.range.end;
    let (head, rest) = xml.split_at(at);
    Ok(format!("{head}<calcPr fullCalcOnLoad=\"1\"/>{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::{
        model::{
            Align, AlignChoice, BorderChange, Borders, Currency, LineChoice, LineWidth, NumberKind,
            NumberLook, Paint, RuleContent, RuleLook, RulesChange, SheetView, Test, TextPart,
            VerticalAlign,
        },
        test_files::{
            cleared, date, formula as typed, number, opened, part, saved, sheet_xml, text, view,
            workbook, workbook_with, written, SECOND, SHEET,
        },
    };

    fn sheet_of(file: &[u8], name: &str) -> String {
        String::from_utf8(part(file, name)).unwrap()
    }

    fn rows_of(file: &[u8]) -> String {
        let xml = sheet_of(file, SHEET);
        let data = xml.split_once("<sheetData>").unwrap().1;
        data.split_once("</sheetData>").unwrap().0.to_string()
    }

    fn after(rows: &str, changes: Vec<Change>) -> String {
        rows_of(&written(&workbook(rows), changes).unwrap())
    }

    fn refused(file: &[u8], change: Change) -> Option<OfficeError> {
        written(file, vec![change]).err()
    }

    fn cell<'v>(view: &'v SheetView, name: &str) -> &'v crate::excel::model::Cell {
        view.cells.iter().find(|cell| cell.cell == name).unwrap()
    }

    const ONE: &str = "<row r=\"2\" spans=\"1:2\"><c r=\"A2\" s=\"3\"><v>1</v></c>\
        <c r=\"B2\" t=\"s\"><v>0</v></c></row>";

    #[test]
    fn an_edit_changes_its_cell_and_nothing_else() {
        assert_eq!(
            after(ONE, vec![number("A2", 2.5)]),
            ONE.replace("<v>1</v>", "<v>2.5</v>")
        );
        assert_eq!(
            after(ONE, vec![text("B2", " a<b\n")]),
            ONE.replace(
                " t=\"s\"><v>0</v>",
                " t=\"inlineStr\"><is><t xml:space=\"preserve\"> a&lt;b\n</t></is>"
            )
        );
        let before = workbook(ONE);
        let file = written(&before, vec![number("A2", 2.0)]).unwrap();
        for name in [
            "xl/styles.xml",
            "xl/sharedStrings.xml",
            SECOND,
            "xl/media/image1.png",
        ] {
            assert_eq!(part(&file, name), part(&before, name), "{name}");
        }
    }

    #[test]
    fn new_cells_stand_in_order_in_between_below_and_beside() {
        let rows = after(
            ONE,
            vec![
                number("D9", 4.0),
                number("C2", 1.0),
                number("A1", 2.0),
                number("B5", 3.0),
            ],
        );
        assert_eq!(
            rows,
            format!(
                "<row r=\"1\"><c r=\"A1\"><v>2</v></c></row>{}<c r=\"C2\"><v>1</v></c></row>\
                 <row r=\"5\"><c r=\"B5\"><v>3</v></c></row>\
                 <row r=\"9\"><c r=\"D9\"><v>4</v></c></row>",
                ONE.replace(" spans=\"1:2\"", "").trim_end_matches("</row>")
            )
        );
        assert_eq!(
            after("", vec![number("A1", 1.0)]),
            "<row r=\"1\"><c r=\"A1\"><v>1</v></c></row>"
        );
        assert_eq!(
            after("<row r=\"3\" ht=\"9\"/>", vec![number("A3", 1.0)]),
            "<row r=\"3\" ht=\"9\"><c r=\"A3\"><v>1</v></c></row>"
        );
        let empty = workbook_with(&[(
            SHEET,
            &sheet_xml("<dimension ref=\"B2:C3\"/>", "", "")
                .replace("<sheetData></sheetData>", "<sheetData/>"),
        )]);
        let xml = sheet_of(&written(&empty, vec![number("D1", 1.0)]).unwrap(), SHEET);
        assert!(xml.contains("<sheetData><row r=\"1\">"), "{xml}");
        assert!(xml.contains("<dimension ref=\"B1:D3\"/>"), "{xml}");
    }

    #[test]
    fn a_cleared_cell_keeps_its_look_and_a_plain_one_goes() {
        let rows = after(ONE, vec![cleared("A2"), cleared("B2"), cleared("Z99")]);
        assert_eq!(
            rows,
            "<row r=\"2\" spans=\"1:2\"><c r=\"A2\" s=\"3\"></c></row>"
        );
    }

    #[test]
    fn what_is_there_already_changes_nothing() {
        let file = workbook(
            "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\"><f>A1</f></c></row>",
        );
        let (mut package, mut book) = opened(&file).unwrap();
        let same = vec![
            text("A1", "Größe"),
            typed("B1", "A1"),
            Change {
                bold: Some(false),
                value: None,
                ..number("A1", 0.0)
            },
        ];
        // One cell twice is no change a device sends.
        assert!(patch(&mut package, &mut book, same.clone()).is_err());
        let changes = patch(&mut package, &mut book, same[..2].to_vec())
            .unwrap()
            .changes;
        assert!(changes.is_empty());
    }

    #[test]
    fn dates_and_percent_bring_their_format_but_not_into_a_cell_that_has_one() {
        let row = "<row r=\"1\"><c r=\"A1\" s=\"2\"><v>1</v></c><c r=\"B1\" s=\"1\"/></row>";
        let percent = Change {
            value: Some(Value::Number {
                number: 0.125,
                percent: true,
            }),
            ..number("C1", 0.0)
        };
        let file = written(
            &workbook(row),
            vec![date("A1", "2026-12-24"), date("B1", "2026-12-24"), percent],
        )
        .unwrap();
        let view = view(&file, 0, Language::German);
        let shown = |name| cell(&view, name).shown.as_deref();
        assert_eq!(shown("A1"), Some("24.12.2026"));
        assert!(rows_of(&file).contains("<c r=\"A1\" s=\"2\"><v>46380</v></c>"));
        assert_eq!(shown("B1"), Some("24.12.2026"));
        assert!(
            view.looks[cell(&view, "B1").look].bold,
            "the rest of its look stays"
        );
        assert_eq!(shown("C1"), Some("12,50%"));
    }

    #[test]
    fn emphasis_is_set_with_and_without_a_new_value() {
        let bold = |name, value| Change {
            value,
            bold: Some(true),
            ..number(name, 0.0)
        };
        let changes = vec![
            bold("A2", None),
            bold("D4", None),
            bold("B2", Some(Value::Bool { bool: true })),
        ];
        let file = written(&workbook(ONE), changes).unwrap();
        let view = view(&file, 0, Language::German);
        assert!(view.looks[cell(&view, "A2").look].bold);
        assert_eq!(cell(&view, "A2").shown.as_deref(), Some("1,00 €"));
        assert!(view.looks[cell(&view, "B2").look].bold);
        assert!(
            rows_of(&file).contains("<c r=\"D4\" s="),
            "ready for a text to come"
        );
        assert!(!sheet_of(&file, "xl/workbook.xml").contains("fullCalcOnLoad=\"0\""));
    }

    /// Every look the app sets, on `cell`.
    fn dressed(cell: &str, value: Option<Value>) -> Change {
        Change {
            value,
            underline: Some(true),
            strikethrough: Some(true),
            size: Some(14.5),
            color: Some(Paint::Rgb(0x0000ff)),
            fill: Some(Paint::Rgb(0xffff00)),
            align: Some(AlignChoice::Center),
            vertical: Some(VerticalAlign::Top),
            wrap: Some(true),
            ..number(cell, 0.0)
        }
    }

    #[test]
    fn looks_are_set_with_and_without_a_new_value() {
        let xml = sheet_xml(
            "<cols><col min=\"6\" max=\"6\" style=\"3\"/></cols>",
            ONE,
            "",
        );
        let two = Value::Number {
            number: 2.0,
            percent: false,
        };
        let changes = vec![
            dressed("A2", None),
            dressed("B2", Some(two.clone())),
            dressed("D4", None),
            dressed("F1", Some(two)),
        ];
        let file = written(&workbook_with(&[(SHEET, &xml)]), changes).unwrap();
        let view = view(&file, 0, Language::German);
        assert_eq!(view.default_size, 11.0);
        for name in ["A2", "B2", "D4", "F1"] {
            let look = &view.looks[cell(&view, name).look];
            let expected = Look {
                underline: true,
                strikethrough: true,
                size: Some(14.5),
                color: Some("#0000ff".to_string()),
                fill: Some("#ffff00".to_string()),
                align: Some(Align::Center),
                vertical: VerticalAlign::Top,
                wrap: true,
                number_format: match name {
                    "A2" | "F1" => Some(euros(2)),
                    _ => Look::default().number_format,
                },
                ..Look::default()
            };
            assert_eq!(*look, expected, "{name}");
        }
        let shown = |name| cell(&view, name).shown.as_deref();
        assert_eq!((shown("A2"), shown("F1")), (Some("1,00 €"), Some("2,00 €")));
    }

    #[test]
    fn locked_cells_take_looks_but_nothing_else() {
        let rows = "<row r=\"1\"><c r=\"A1\" t=\"inlineStr\"><is><t>Name</t></is></c></row>\
            <row r=\"3\"><c r=\"A3\"><v>1</v></c></row>\
            <row r=\"5\"><c r=\"C5\"><f t=\"array\" ref=\"C5:C6\">A2:A3*2</f><v>2</v></c></row>\
            <row r=\"6\"><c r=\"C6\"><v>4</v></c></row>\
            <row r=\"9\"><c r=\"A9\"><v>1</v></c></row>";
        let merged = "<mergeCells><mergeCell ref=\"E1:F1\"/></mergeCells>";
        let relations = "<Relationships><Relationship Id=\"a\" Type=\"x/table\" \
            Target=\"../tables/table1.xml\"/><Relationship Id=\"b\" Type=\"x/pivotTable\" \
            Target=\"../pivotTables/pivotTable1.xml\"/></Relationships>";
        let file = workbook_with(&[
            (SHEET, &sheet_xml("", rows, merged)),
            ("xl/worksheets/_rels/sheet1.xml.rels", relations),
            (
                "xl/tables/table1.xml",
                "<table ref=\"A1:A3\" totalsRowCount=\"1\"/>",
            ),
            (
                "xl/pivotTables/pivotTable1.xml",
                "<pivotTableDefinition><location ref=\"A9:B12\"/></pivotTableDefinition>",
            ),
        ]);
        let misfit = Some(OfficeError::Misfit);
        for name in ["A1", "A3", "C5", "C6"] {
            assert_eq!(refused(&file, number(name, 7.0)), misfit, "{name}");
            assert_eq!(refused(&file, cleared(name)), misfit, "{name}");
        }
        for name in ["A9", "B10"] {
            assert_eq!(refused(&file, dressed(name, None)), misfit, "{name}");
        }
        let names = ["A1", "A3", "C5", "C6", "E1"];
        let changes = names.map(|name| dressed(name, None)).to_vec();
        let after = written(&file, changes).unwrap();
        let xml = sheet_of(&after, SHEET);
        for kept in [
            "<is><t>Name</t></is>",
            "<f t=\"array\" ref=\"C5:C6\">A2:A3*2</f><v>2</v>",
            "<v>4</v>",
        ] {
            assert!(xml.contains(kept), "{xml}");
        }
        assert_eq!(part(&after, "xl/calcChain.xml"), b"<calcChain/>");
        let view = view(&after, 0, Language::German);
        for name in names {
            assert!(view.looks[cell(&view, name).look].wrap, "{name}");
        }
    }

    /// Lines at the sides of `cell` that `sides` names by their first letters.
    fn lined(cell: &str, sides: &str, choice: LineChoice) -> Change {
        let side = |letter| sides.contains(letter).then_some(choice);
        Change {
            value: None,
            borders: Some(BorderChange {
                left: side('l'),
                right: side('r'),
                top: side('t'),
                bottom: side('b'),
            }),
            ..number(cell, 0.0)
        }
    }

    /// The sides of `cell` with a line, as [`lined`] names them, thick ones in capitals.
    fn lines_of(view: &SheetView, name: &str) -> String {
        let Borders {
            left,
            right,
            top,
            bottom,
        } = &view.looks[cell(view, name).look].borders;
        [(left, 'l'), (right, 'r'), (top, 't'), (bottom, 'b')]
            .into_iter()
            .filter_map(|(line, letter)| {
                Some(match line.as_ref()?.width {
                    LineWidth::Thick => letter.to_ascii_uppercase(),
                    _ => letter,
                })
            })
            .collect()
    }

    #[test]
    fn borders_are_set_on_full_empty_new_and_locked_cells() {
        let relations = "<Relationships><Relationship Id=\"a\" Type=\"x/table\" \
            Target=\"../tables/table1.xml\"/></Relationships>";
        let table = "<table ref=\"A2:B4\"/>";
        let rows = format!("{ONE}<row r=\"3\"><c r=\"A3\" s=\"3\"/></row>");
        let file = workbook_with(&[
            (SHEET, &sheet_xml("", &rows, "")),
            ("xl/worksheets/_rels/sheet1.xml.rels", relations),
            ("xl/tables/table1.xml", table),
        ]);
        let changes = vec![
            lined("A2", "lrtb", LineChoice::Thin),
            lined("A3", "b", LineChoice::Thick),
            lined("D9", "t", LineChoice::Thin),
            Change {
                value: Some(Value::Bool { bool: true }),
                ..lined("D1", "r", LineChoice::Thin)
            },
        ];
        let file = written(&file, changes).unwrap();
        let view = view(&file, 0, Language::German);
        let lines = ["A2", "A3", "D9", "D1"].map(|name| lines_of(&view, name));
        assert_eq!(lines, ["lrtb", "B", "t", "r"]);
        assert_eq!(cell(&view, "A2").shown.as_deref(), Some("1,00 €"));

        let bare = written(&file, vec![lined("A2", "lt", LineChoice::None)]).unwrap();
        let view = crate::excel::test_files::view(&bare, 0, Language::German);
        assert_eq!(lines_of(&view, "A2"), "rb");
    }

    #[test]
    fn a_merged_area_gets_its_frame_through_the_cells_under_it() {
        let merged = "<mergeCells><mergeCell ref=\"D1:E2\"/></mergeCells>";
        let file = workbook_with(&[(SHEET, &sheet_xml("", ONE, merged))]);
        let frame = [("D1", "lt"), ("E1", "rt"), ("D2", "lb"), ("E2", "rb")];
        let changes = frame.map(|(name, sides)| lined(name, sides, LineChoice::Thick));
        let after = written(&file, changes.to_vec()).unwrap();
        let view = view(&after, 0, Language::German);
        for (name, sides) in frame {
            assert_eq!(lines_of(&view, name), sides.to_uppercase(), "{name}");
        }
        assert_eq!(view.merged, ["D1:E2"]);

        let line = || lined("E2", "r", LineChoice::Thin);
        for more in [
            number("E2", 1.0),
            text("D2", "x"),
            typed("E1", "A1"),
            Change {
                value: Some(Value::Bool { bool: true }),
                ..line()
            },
        ] {
            let shown = format!("{more:?}");
            assert_eq!(refused(&file, more), Some(OfficeError::Misfit), "{shown}");
        }
        assert!(written(&file, vec![cleared("E2"), dressed("D2", None)]).is_ok());
        let locked = sheet_xml("", ONE, "<sheetProtection sheet=\"1\"/>");
        let locked = workbook_with(&[(SHEET, &locked)]);
        assert_eq!(refused(&locked, line()), Some(OfficeError::Misfit));
    }

    #[test]
    fn only_sizes_excel_knows_are_taken() {
        let file = workbook(ONE);
        let sized = |size| Change {
            value: None,
            size: Some(size),
            ..number("A2", 0.0)
        };
        for size in [0.0, 0.5, 409.5, 1e9, 10.25, -12.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                refused(&file, sized(size)),
                Some(OfficeError::Misfit),
                "{size}"
            );
        }
        for size in [1.0, 10.5, 409.0] {
            let view = view(
                &written(&file, vec![sized(size)]).unwrap(),
                0,
                Language::German,
            );
            assert_eq!(view.looks[cell(&view, "A2").look].size, Some(size));
        }
    }

    #[test]
    fn a_file_with_another_look_is_noticed() {
        let file = workbook(ONE);
        let red = |rgb| Change {
            value: None,
            color: Some(Paint::Rgb(rgb)),
            ..number("A2", 0.0)
        };
        let (mut package, mut book) = opened(&file).unwrap();
        let patch = patch(&mut package, &mut book, vec![red(0xff0000)]).unwrap();
        let says_so = |rgb| {
            let file = written(&file, vec![red(rgb)]).unwrap();
            says(&mut opened(&file).unwrap().0, &patch).unwrap()
        };
        assert!(says_so(0xff0000));
        assert!(!says_so(0xfe0000));

        let line = |sides| vec![lined("A2", sides, LineChoice::Thin)];
        let (mut package, mut book) = opened(&file).unwrap();
        let patch = super::patch(&mut package, &mut book, line("lb")).unwrap();
        let says_so = |sides| {
            let file = written(&file, line(sides)).unwrap();
            says(&mut opened(&file).unwrap().0, &patch).unwrap()
        };
        assert!(says_so("lb"));
        assert!(!says_so("lt"));
    }

    #[test]
    fn a_new_cell_looks_like_its_row_or_column() {
        let xml = sheet_xml(
            "<cols><col min=\"2\" max=\"4\" style=\"3\"/></cols>",
            "<row r=\"2\" s=\"5\" customFormat=\"1\"/><row r=\"3\" s=\"5\"/>",
            "",
        );
        let changes = vec![
            number("C1", 1.0),
            number("C2", 1.0),
            number("C3", 1.0),
            number("E1", 1.0),
        ];
        let file = written(&workbook_with(&[(SHEET, &xml)]), changes).unwrap();
        let view = view(&file, 0, Language::German);
        let shown = |name| cell(&view, name).shown.as_deref().unwrap();
        assert_eq!(
            [shown("C1"), shown("C2"), shown("C3"), shown("E1")],
            ["1,00 €", "100%", "1,00 €", "1"]
        );
    }

    const TOTALS: &str = "<row r=\"1\"><c r=\"A1\"><v>1</v></c>\
        <c r=\"B1\" t=\"str\"><f>A1&amp;\"\"</f><v>1</v></c><c r=\"C1\"><f>Z1</f><v>0</v></c></row>";

    #[test]
    fn results_that_no_longer_hold_are_taken_out_in_every_sheet() {
        let second = sheet_xml(
            "",
            "<row r=\"1\"><c r=\"A1\" s=\"3\"><f>Kosten!B1</f><v>1</v></c><c r=\"B1\"><f>A9</f><v>7</v></c></row>",
            "",
        );
        let before = workbook_with(&[(SHEET, &sheet_xml("", TOTALS, "")), (SECOND, &second)]);
        let file = written(&before, vec![number("A1", 2.0)]).unwrap();
        assert_eq!(
            rows_of(&file),
            TOTALS
                .replace(
                    "<v>1</v></c><c r=\"B1\" t=\"str\">",
                    "<v>2</v></c><c r=\"B1\">"
                )
                .replace("</f><v>1</v>", "</f>")
        );
        assert_eq!(
            sheet_of(&file, SECOND),
            second.replace("</f><v>1</v>", "</f>"),
            "what doesn't depend on it keeps its result"
        );
        assert!(sheet_of(&file, "xl/workbook.xml").contains("fullCalcOnLoad=\"1\""));
        assert!(
            !part(&file, "xl/calcChain.xml").is_empty(),
            "the same cells have formulas"
        );
    }

    #[test]
    fn a_change_of_looks_outdates_nothing() {
        let bold = Change {
            value: None,
            bold: Some(true),
            ..number("A1", 0.0)
        };
        let before = workbook(TOTALS);
        let file = written(&before, vec![bold]).unwrap();
        assert!(rows_of(&file).contains("<f>Z1</f><v>0</v>"));
        assert!(rows_of(&file).contains("&amp;\"\"</f><v>1</v>"));
        assert_eq!(
            part(&file, "xl/workbook.xml"),
            part(&before, "xl/workbook.xml")
        );
    }

    #[test]
    fn the_list_of_formulas_goes_when_one_comes_or_goes() {
        for change in [typed("D1", "SUM(A1:A9)"), number("C1", 1.0)] {
            let file = written(&workbook(TOTALS), vec![change]).unwrap();
            assert!(part(&file, "xl/calcChain.xml").is_empty());
            for name in ["[Content_Types].xml", "xl/_rels/workbook.xml.rels"] {
                assert!(!sheet_of(&file, name).contains("calcChain"), "{name}");
                assert!(sheet_of(&file, name).contains("styles"), "{name}");
            }
        }
    }

    #[test]
    fn a_shared_formula_outlives_its_first_cell() {
        let rows = "<row r=\"1\"><c r=\"B1\"><f t=\"shared\" ref=\"B1:B3\" si=\"0\">A1&lt;$C$1</f><v>1</v></c></row>\
            <row r=\"2\"><c r=\"B2\"><f t=\"shared\" si=\"0\"/><v>2</v></c></row>\
            <row r=\"3\"><c r=\"B3\"><f t=\"shared\" si=\"0\"/><v>3</v></c></row>";
        assert_eq!(
            after(rows, vec![number("B1", 9.0)]),
            "<row r=\"1\"><c r=\"B1\"><v>9</v></c></row>\
             <row r=\"2\"><c r=\"B2\"><f>A2&lt;$C$1</f><v>2</v></c></row>\
             <row r=\"3\"><c r=\"B3\"><f>A3&lt;$C$1</f><v>3</v></c></row>"
        );
        assert_eq!(
            after(rows, vec![number("B2", 9.0)]),
            rows.replace("<f t=\"shared\" si=\"0\"/><v>2</v>", "<v>9</v>")
        );
    }

    #[test]
    fn a_new_look_doesnt_hold_on_to_a_formula_or_a_result_that_goes() {
        let rows = "<row r=\"1\"><c r=\"B1\"><f t=\"shared\" ref=\"B1:B2\" si=\"0\">C1</f><v>1</v></c></row>\
            <row r=\"2\"><c r=\"B2\"><f t=\"shared\" si=\"0\"/><v>2</v></c><c r=\"C2\"><v>2</v></c></row>";
        let bold = Change {
            value: None,
            bold: Some(true),
            ..number("B2", 0.0)
        };
        let rows = after(rows, vec![number("B1", 9.0), number("C2", 3.0), bold]);
        assert!(rows.contains("<c r=\"B2\" s=\"6\"><f>C2</f></c>"), "{rows}");
    }

    #[test]
    fn an_arrays_results_go_together() {
        let rows = "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\"><f t=\"array\" ref=\"B1:B2\">A1:A2*2</f><v>2</v></c></row>\
            <row r=\"2\"><c r=\"B2\"><v>4</v></c><c r=\"C2\"><f>B2</f><v>4</v></c></row>";
        assert_eq!(
            after(rows, vec![number("A1", 5.0)]),
            "<row r=\"1\"><c r=\"A1\"><v>5</v></c><c r=\"B1\"><f t=\"array\" ref=\"B1:B2\">A1:A2*2</f></c></row>\
             <row r=\"2\"><c r=\"B2\"></c><c r=\"C2\"><f>B2</f></c></row>"
        );
        assert_eq!(
            refused(&workbook(rows), number("B2", 1.0)),
            Some(OfficeError::Misfit)
        );
    }

    #[test]
    fn a_sheet_without_addresses_gets_them() {
        assert_eq!(
            after(
                "<row><c><v>1</v></c><c t=\"s\"><v>0</v></c></row>",
                vec![number("A2", 2.0)]
            ),
            "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c t=\"s\" r=\"B1\"><v>0</v></c></row>\
             <row r=\"2\"><c r=\"A2\"><v>2</v></c></row>"
        );
    }

    #[test]
    fn changes_that_cant_be_made_are_refused() {
        let xml = sheet_xml(
            "",
            ONE,
            "<mergeCells><mergeCell ref=\"D1:E2\"/></mergeCells>",
        );
        let file = workbook_with(&[(SHEET, &xml)]);
        let on = |sheet, change| Change { sheet, ..change };
        let misfit = Some(OfficeError::Misfit);
        for change in [
            number("a1", 1.0),
            number("A0", 1.0),
            number("XFE1", 1.0),
            number("E2", 1.0),
            on(1, number("A1", 1.0)),
            on(2, number("A1", 1.0)),
            on(99, number("A1", 1.0)),
            number("A1", f64::NAN),
            date("A1", "2026-02-30"),
            text("A1", &"x".repeat(MAX_TEXT + 1)),
            text("A1", "a\u{1}"),
            Change {
                value: Some(Value::Error {
                    error: "#N/A".to_string(),
                }),
                ..number("A1", 0.0)
            },
        ] {
            let shown = format!("{change:?}");
            assert_eq!(refused(&file, change), misfit, "{shown:.80}");
        }
        assert_eq!(
            refused(&file, typed("A1", "SUM(")),
            Some(OfficeError::Formula)
        );
        assert_eq!(
            refused(&file, typed("A1", "Fehlt!A1")),
            Some(OfficeError::Formula)
        );
        assert!(written(&file, vec![typed("D1", "'Zweites & Blatt'!A1&\"<\"")]).is_ok());
        assert!(written(&file, vec![text("A1", &"ä".repeat(MAX_TEXT))]).is_ok());

        let locked = sheet_xml("", ONE, "<sheetProtection sheet=\"1\"/>");
        assert_eq!(
            refused(&workbook_with(&[(SHEET, &locked)]), number("A1", 1.0)),
            misfit
        );
    }

    #[test]
    fn a_file_that_says_something_else_is_noticed() {
        let file = workbook(TOTALS);
        let (mut package, mut book) = opened(&file).unwrap();
        let patch = patch(&mut package, &mut book, vec![number("A1", 2.0)]).unwrap();
        let mut right = written(&file, vec![number("A1", 2.0)]).unwrap();
        let says_so = |file: &mut Vec<u8>| says(&mut opened(file).unwrap().0, &patch).unwrap();
        assert!(says_so(&mut right));
        assert!(!says_so(&mut file.clone()));
        for wrong in [
            vec![number("A1", 2.0), number("Q7", 1.0)],
            vec![number("A1", 3.0)],
        ] {
            assert!(!says_so(&mut written(&file, wrong).unwrap()));
        }
    }

    #[test]
    fn numbers_of_every_size_come_back() {
        for number in [
            0.0,
            -0.1,
            0.1 + 0.2,
            1e-300,
            1.7e308,
            123456789012345680.0,
            1e15,
            5e-324,
        ] {
            assert_eq!(number_text(number).parse::<f64>().unwrap(), number);
        }
    }

    #[test]
    fn any_edits_are_read_back_as_they_were_sent() {
        // Always the same numbers, so a failure comes again.
        let mut seed = 7_u64;
        let mut random = |most: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % most
        };
        let shared: String = (2..=6)
            .map(|row| {
                let formula = match row {
                    2 => "<f t=\"shared\" ref=\"D2:D6\" si=\"0\">A2+$B$1</f>",
                    _ => "<f t=\"shared\" si=\"0\"/>",
                };
                format!("<row r=\"{row}\"><c r=\"B{row}\" s=\"3\"><v>{row}</v></c><c r=\"D{row}\">{formula}<v>1</v></c></row>")
            })
            .collect();
        for _ in 0..60 {
            let mut file = workbook(&shared);
            for _ in 0..4 {
                let changes: HashMap<String, Change> = (0..random(6) + 1)
                    .map(|_| {
                        let place = Place {
                            row: random(8) as u32 + 1,
                            column: random(6) as u32 + 1,
                        };
                        let name = place.to_string();
                        let mut change = match random(7) {
                            0 => cleared(&name),
                            1 => text(&name, "_x0041_ <&> \n "),
                            2 => typed(&name, "SUM(B1:B9)&\"<\""),
                            3 => date(&name, "1999-12-31T23:59:59"),
                            4 => Change {
                                value: None,
                                ..number(&name, 0.0)
                            },
                            _ => number(&name, random(1_000) as f64 / 7.0),
                        };
                        change.sheet = [0, 3][random(2) as usize];
                        change.bold = [None, Some(true), Some(false)][random(3) as usize];
                        change.italic = [None, Some(true), Some(false)][random(3) as usize];
                        change.underline = [None, Some(true), Some(false)][random(3) as usize];
                        change.strikethrough = [None, None, Some(true)][random(3) as usize];
                        change.size = [None, Some(11.0), Some(20.5)][random(3) as usize];
                        let paints = [None, Some(Paint::None), Some(Paint::Rgb(0x00ff00))];
                        change.color = paints[random(3) as usize];
                        change.fill = paints[random(3) as usize];
                        let aligns = [None, Some(AlignChoice::Auto), Some(AlignChoice::Left)];
                        change.align = aligns[random(3) as usize];
                        let verticals = [
                            None,
                            Some(VerticalAlign::Bottom),
                            Some(VerticalAlign::Center),
                        ];
                        change.vertical = verticals[random(3) as usize];
                        change.wrap = [None, Some(true), Some(false)][random(3) as usize];
                        let lines = [
                            None,
                            Some(LineChoice::None),
                            Some(LineChoice::Thin),
                            Some(LineChoice::Thick),
                        ];
                        change.borders = Some(BorderChange {
                            left: lines[random(4) as usize],
                            right: lines[random(4) as usize],
                            top: None,
                            bottom: lines[random(4) as usize],
                        });
                        change.number_format = match random(4) {
                            0 => Some(NumberLook {
                                kind: NumberKind::Percent,
                                decimals: random(4) as u8,
                                currency: None,
                            }),
                            1 => Some(euros(random(4) as u8)),
                            _ => None,
                        };
                        (format!("{} {name}", change.sheet), change)
                    })
                    .collect();
                let mut edits: Edits = changes.into_values().collect::<Vec<_>>().into();
                let lines = [SheetLine::Rows, SheetLine::Columns];
                let first = random(8) as u32 + 1;
                edits.sizes.push(SizeChange {
                    sheet: 0,
                    line: lines[random(2) as usize],
                    first,
                    last: first + random(3) as u32,
                    size: [None, Some(33.25)][random(2) as usize],
                });
                let had = &view(&file, 3, Language::English).merged;
                edits.merges.push(match had.is_empty() {
                    true => merge(3, &["B2:C4"], &[]),
                    false => merge(3, &[], &["B2:C4"]),
                });
                let is_covered = |change: &Change| {
                    let area = Area::parse("B2:C4").unwrap();
                    let place = Place::parse(&change.cell).unwrap();
                    change.sheet == 3 && area.contains(place) && change.cell != "B2"
                };
                if had.is_empty() {
                    edits.changes.retain(|change| !is_covered(change));
                }
                // The rules moved round by one, the first of three deleted, and a new one last.
                let mut rules: Vec<RuleEntry> = (view(&file, 0, Language::English).rules)
                    .into_iter()
                    .map(|rule| RuleEntry {
                        id: Some(rule.id),
                        content: None,
                    })
                    .collect();
                if !rules.is_empty() {
                    rules.rotate_left(1);
                }
                if rules.len() == 3 {
                    rules.remove(0);
                }
                rules.push(RuleEntry {
                    id: None,
                    content: Some(RuleContent {
                        areas: vec![format!("A1:D{}", random(8) + 1)],
                        test: Some(Test::Text {
                            part: TextPart::Contains,
                            text: "<\"&>".to_string(),
                        }),
                        stop: random(2) == 0,
                        look: RuleLook {
                            bold: [None, Some(true), Some(false)][random(3) as usize],
                            fill: [None, Some("#00ff00".to_string())][random(2) as usize].clone(),
                            ..RuleLook::default()
                        },
                    }),
                });
                edits.rules.push(RulesChange { sheet: 0, rules });
                // `saved` compares.
                file = saved(&file, edits).unwrap();
            }
        }
    }

    const PIECES: &str = "<si><t>Größe</t></si><si><r><t xml:space=\"preserve\">Total </t></r><r><rPr>\
        <b/><sz val=\"9\"/><color theme=\"4\"/><rFont val=\"Arial\"/><family val=\"2\"/></rPr><t>now</t></r></si>";

    /// A1 and B1 with the same text in two pieces, C1 with one of its own.
    fn in_pieces() -> Vec<u8> {
        let rows = "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>1</v></c><c r=\"B1\" t=\"s\"><v>1</v></c>\
            <c r=\"C1\" t=\"inlineStr\"><is><r><rPr><i/></rPr><t>in</t></r><r><t>line</t></r></is></c></row>";
        workbook_with(&[
            (SHEET, &sheet_xml("", rows, "")),
            ("xl/sharedStrings.xml", &format!("<sst>{PIECES}</sst>")),
        ])
    }

    #[test]
    fn a_new_look_reaches_the_pieces_of_a_text_but_not_other_cells() {
        let before = in_pieces();
        let look = Change {
            value: None,
            bold: Some(false),
            underline: Some(true),
            color: Some(Paint::Rgb(0xff0000)),
            ..number("A1", 0.0)
        };
        let file = written(&before, vec![look]).unwrap();
        let rows = rows_of(&file);
        assert!(
            rows.contains(
                "t=\"inlineStr\" s=\"6\"><is><r><t xml:space=\"preserve\">Total </t></r><r><rPr><u/>\
                 <sz val=\"9\"/><color rgb=\"FFFF0000\"/><rFont val=\"Arial\"/><family val=\"2\"/></rPr>\
                 <t>now</t></r></is></c>"
            ),
            "{rows}"
        );
        assert!(rows.contains("<c r=\"B1\" t=\"s\"><v>1</v></c>"));
        let shared = "xl/sharedStrings.xml";
        assert_eq!(part(&file, shared), part(&before, shared));
        let view = view(&file, 0, Language::German);
        let total = Value::Text {
            text: "Total now".to_string(),
        };
        assert_eq!(cell(&view, "A1").value, total);

        let bold = Change {
            value: None,
            bold: Some(true),
            ..number("C1", 0.0)
        };
        let rows = rows_of(&written(&before, vec![bold]).unwrap());
        assert!(
            rows.contains("<is><r><rPr><b/><i/></rPr><t>in</t></r><r><t>line</t></r></is>"),
            "{rows}"
        );
    }

    #[test]
    fn pieces_stay_with_a_look_they_dont_have_and_go_with_a_new_text() {
        let filled = Change {
            value: None,
            fill: Some(Paint::Rgb(0xffff00)),
            wrap: Some(true),
            ..number("A1", 0.0)
        };
        let rows = rows_of(&written(&in_pieces(), vec![filled]).unwrap());
        assert!(rows.contains("t=\"s\" s=\"6\"><v>1</v>"), "{rows}");
        let typed = Change {
            bold: Some(true),
            ..text("A1", "New")
        };
        let rows = rows_of(&written(&in_pieces(), vec![typed]).unwrap());
        assert!(rows.contains("<is><t xml:space=\"preserve\">New</t></is>"));
        // Only its pieces differ: the cell itself is not bold already.
        let plain = Change {
            value: None,
            bold: Some(false),
            ..number("A1", 0.0)
        };
        let rows = rows_of(&written(&in_pieces(), vec![plain]).unwrap());
        assert!(rows.contains("<rPr><sz val=\"9\"/>"), "{rows}");
    }

    #[test]
    fn pieces_that_look_wrong_are_noticed_and_too_many_are_refused() {
        let red = |rgb| Change {
            value: None,
            color: Some(Paint::Rgb(rgb)),
            ..number("A1", 0.0)
        };
        let before = in_pieces();
        let (mut package, mut book) = opened(&before).unwrap();
        let patch = patch(&mut package, &mut book, vec![red(0xff0000)]).unwrap();
        let mut file = String::from_utf8(patch.changes[SHEET].clone().into()).unwrap();
        file = file.replacen("FFFF0000", "FFFE0000", 1);
        let wrong = workbook_with(&[
            (SHEET, &file),
            (
                "xl/styles.xml",
                std::str::from_utf8(&part(
                    &written(&before, vec![red(0xff0000)]).unwrap(),
                    "xl/styles.xml",
                ))
                .unwrap(),
            ),
            ("xl/sharedStrings.xml", &format!("<sst>{PIECES}</sst>")),
        ]);
        assert!(!says(&mut opened(&wrong).unwrap().0, &patch).unwrap());

        let long = format!(
            "<sst><si><r><rPr><i/></rPr><t>{}</t></r></si></sst>",
            "x".repeat(20_000)
        );
        let cells: String = (1..=2_000)
            .map(|row| format!("<row r=\"{row}\"><c r=\"A{row}\" t=\"s\"><v>0</v></c></row>"))
            .collect();
        let file = workbook_with(&[
            (SHEET, &sheet_xml("", &cells, "")),
            ("xl/sharedStrings.xml", &long),
        ]);
        let all = (1..=2_000).map(|row| Change {
            cell: format!("A{row}"),
            ..red(0)
        });
        let refused = written(&file, all.collect::<Vec<_>>()).err();
        assert_eq!(refused, Some(OfficeError::TooLarge));
    }

    fn euros(decimals: u8) -> NumberLook {
        NumberLook {
            kind: NumberKind::Currency,
            decimals,
            currency: Some(Currency::Euro),
        }
    }

    #[test]
    fn number_formats_are_set_and_win_over_what_is_typed() {
        let formatted = |change: Change, kind, decimals| Change {
            number_format: Some(NumberLook {
                kind,
                decimals,
                currency: None,
            }),
            ..change
        };
        let kept = |name| Change {
            value: None,
            ..number(name, 0.0)
        };
        let rows = "<row r=\"1\"><c r=\"A1\"><v>1234.5</v></c><c r=\"B1\" s=\"2\"><v>46380</v></c>\
            <c r=\"C1\" s=\"3\"><v>2</v></c><c r=\"D1\" s=\"3\"><v>2</v></c><c r=\"E1\"><v>0.5</v></c></row>";
        let changes = vec![
            formatted(kept("A1"), NumberKind::Thousands, 3),
            formatted(kept("B1"), NumberKind::Standard, 0),
            Change {
                number_format: Some(euros(0)),
                ..kept("C1")
            },
            Change {
                number_format: Some(euros(2)),
                ..kept("D1")
            },
            formatted(kept("E1"), NumberKind::Percent, 0),
            formatted(date("F1", "2026-12-24"), NumberKind::Number, 0),
            formatted(number("G1", 46_380.0), NumberKind::Date, 0),
        ];
        let file = written(&workbook(rows), changes).unwrap();
        let view = view(&file, 0, Language::German);
        let shown = ["A1", "B1", "C1", "D1", "E1", "F1", "G1"]
            .map(|name| cell(&view, name).shown.clone().unwrap());
        assert_eq!(
            shown,
            [
                "1.234,500",
                "46380",
                "2 €",
                "2,00 €",
                "50%",
                "46380",
                "24.12.2026"
            ]
        );
        assert!(
            rows_of(&file).contains("<c r=\"D1\" s=\"3\">"),
            "as wanted already"
        );
        for unfit in [
            formatted(kept("A1"), NumberKind::Number, 11),
            formatted(kept("A1"), NumberKind::Date, 1),
            formatted(kept("A1"), NumberKind::Currency, 2),
            Change {
                number_format: Some(NumberLook {
                    kind: NumberKind::Number,
                    ..euros(1)
                }),
                ..kept("A1")
            },
        ] {
            assert_eq!(refused(&workbook(rows), unfit), Some(OfficeError::Misfit));
        }
    }

    fn size(line: SheetLine, first: u32, last: u32, size: Option<f64>) -> SizeChange {
        SizeChange {
            sheet: 0,
            line,
            first,
            last,
            size,
        }
    }

    fn sized(sizes: &[SizeChange]) -> Edits {
        Edits {
            sizes: sizes.to_vec(),
            ..Edits::default()
        }
    }

    #[test]
    fn rows_and_columns_get_sizes_and_lose_them() {
        let file = workbook(
            "<row r=\"2\" ht=\"20\" customHeight=\"1\" hidden=\"1\"><c r=\"A2\"><v>1</v></c></row>",
        );
        let edits = sized(&[
            size(SheetLine::Rows, 2, 3, Some(30.5)),
            size(SheetLine::Columns, 2, 3, Some(12.25)),
        ]);
        let file = written(&file, edits).unwrap();
        assert_eq!(
            rows_of(&file),
            "<row r=\"2\" ht=\"30.5\" customHeight=\"1\" hidden=\"1\"><c r=\"A2\"><v>1</v></c></row>\
             <row r=\"3\" ht=\"30.5\" customHeight=\"1\"></row>"
        );
        let shown = view(&file, 0, Language::German);
        let heights: Vec<_> = shown.rows.iter().map(|row| (row.row, row.height)).collect();
        assert_eq!(heights, [(2, Some(30.5)), (3, Some(30.5))]);
        assert_eq!((shown.columns[0].first, shown.columns[0].last), (2, 3));
        assert_eq!(shown.columns[0].width, Some(12.25));
        assert!(
            part(&file, "xl/calcChain.xml").len() > 1,
            "no formula changed"
        );

        let edits = sized(&[
            size(SheetLine::Rows, 1, 9, None),
            size(SheetLine::Columns, 1, 9, None),
        ]);
        let file = written(&file, edits).unwrap();
        assert!(!sheet_of(&file, SHEET).contains("cols"));
        let shown = view(&file, 0, Language::German);
        let heights: Vec<_> = shown.rows.iter().map(|row| (row.row, row.height)).collect();
        assert_eq!(heights, [(2, None)], "still hidden");
        let zero = sized(&[size(SheetLine::Rows, 1, 1, Some(0.0))]);
        assert_eq!(written(&file, zero).err(), Some(OfficeError::Misfit));
        let locked = sheet_xml("", ONE, "<sheetProtection sheet=\"1\"/>");
        let wide = sized(&[size(SheetLine::Columns, 1, 1, Some(9.0))]);
        let refused = written(&workbook_with(&[(SHEET, &locked)]), wide.clone()).err();
        assert_eq!(refused, Some(OfficeError::Misfit));

        let (mut package, mut book) = opened(&file).unwrap();
        let patch = patch(&mut package, &mut book, wide.clone()).unwrap();
        assert!(!says(&mut opened(&file).unwrap().0, &patch).unwrap());
        let right = written(&file, wide).unwrap();
        assert!(says(&mut opened(&right).unwrap().0, &patch).unwrap());
    }

    #[test]
    fn a_row_fits_a_larger_or_wrapped_text_again_unless_its_height_was_set() {
        let rows = |more: &str| {
            format!("<row r=\"1\" ht=\"15\"{more}><c r=\"A1\" t=\"s\"><v>0</v></c></row>")
        };
        let plain = |change: Change| Change {
            value: None,
            ..change
        };
        let base = number("A1", 0.0);
        let larger = Change {
            size: Some(20.0),
            ..plain(base.clone())
        };
        let wrapped = Change {
            wrap: Some(true),
            ..text("A1", "long")
        };
        for change in [larger.clone(), wrapped] {
            assert!(!after(&rows(""), vec![change.clone()]).contains("ht="));
            let set = after(&rows(" customHeight=\"1\""), vec![change]);
            assert!(set.contains("ht=\"15\" customHeight=\"1\""), "{set}");
        }
        let bold = Change {
            bold: Some(true),
            ..plain(base)
        };
        for change in [bold, text("A1", "long")] {
            assert!(after(&rows(""), vec![change]).contains("ht=\"15\""));
        }
        let mut both = sized(&[size(SheetLine::Rows, 1, 1, Some(40.0))]);
        both.changes.push(larger);
        let file = written(&workbook(&rows("")), both).unwrap();
        assert!(rows_of(&file).contains("ht=\"40\" customHeight=\"1\""));
    }

    fn merge(sheet: usize, merge: &[&str], split: &[&str]) -> MergeChange {
        let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        MergeChange {
            sheet,
            merge: names(merge),
            split: names(split),
        }
    }

    fn merging(areas: &[&str], split: &[&str]) -> Edits {
        Edits {
            merges: vec![merge(0, areas, split)],
            ..Edits::default()
        }
    }

    #[test]
    fn a_merged_area_keeps_its_first_cell_alone() {
        let rows = "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\" s=\"3\"><v>2</v></c></row>\
            <row r=\"2\"><c r=\"B2\"><f>A1</f><v>1</v></c><c r=\"D2\"><f>B1</f><v>2</v></c><c r=\"E2\"><f>A1</f><v>1</v></c></row>";
        let file = written(&workbook(rows), merging(&["A1:B2"], &[])).unwrap();
        assert_eq!(
            rows_of(&file),
            "<row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\" s=\"3\"></c></row>\
             <row r=\"2\"><c r=\"D2\"><f>B1</f></c><c r=\"E2\"><f>A1</f><v>1</v></c></row>"
        );
        assert!(part(&file, "xl/calcChain.xml").is_empty(), "a formula went");
        assert_eq!(view(&file, 0, Language::German).merged, ["A1:B2"]);

        let split = written(&file, merging(&[], &["A1:B2"])).unwrap();
        assert!(!sheet_of(&split, SHEET).contains("mergeCell"));
        assert_eq!(rows_of(&split), rows_of(&file), "the looks are still there");

        let mut typed = merging(&["A1:B2"], &[]);
        typed.changes = vec![number("A1", 5.0), cleared("B1"), number("C1", 7.0)];
        assert!(written(&workbook(rows), typed.clone()).is_ok());
        typed.changes.push(number("A2", 5.0));
        let refused = written(&workbook(rows), typed).err();
        assert_eq!(refused, Some(OfficeError::Misfit));
        let mut free = merging(&[], &["A1:B2"]);
        free.changes = vec![number("B2", 5.0)];
        assert!(written(&file, free).is_ok(), "no longer covered");
    }

    #[test]
    fn what_cant_be_merged_is_refused() {
        let relations = "<Relationships><Relationship Id=\"a\" Type=\"x/table\" \
            Target=\"../tables/table1.xml\"/></Relationships>";
        let rows =
            "<row r=\"9\"><c r=\"A9\"><f t=\"array\" ref=\"A9:A10\">B1:B2</f><v>1</v></c></row>";
        let file = workbook_with(&[
            (SHEET, &sheet_xml("", rows, "")),
            ("xl/worksheets/_rels/sheet1.xml.rels", relations),
            ("xl/tables/table1.xml", "<table ref=\"A1:B5\"/>"),
        ]);
        assert_eq!(view(&file, 0, Language::German).tables, ["A1:B5"]);
        for area in ["B3:C3", "A10:B10", "D1", "D0:E1"] {
            let refused = written(&file, merging(&[area], &[])).err();
            assert_eq!(refused, Some(OfficeError::Misfit), "{area}");
        }
        assert!(written(&file, merging(&["C1:D9"], &[])).is_ok());
        let locked = sheet_xml("", ONE, "<sheetProtection sheet=\"1\"/>");
        let refused = written(
            &workbook_with(&[(SHEET, &locked)]),
            merging(&["C1:D9"], &[]),
        );
        assert_eq!(refused.err(), Some(OfficeError::Misfit));

        let (mut package, mut book) = opened(&file).unwrap();
        let patch = patch(&mut package, &mut book, merging(&["C1:D9"], &[])).unwrap();
        let other = written(&file, merging(&["C1:D8"], &[])).unwrap();
        assert!(!says(&mut opened(&other).unwrap().0, &patch).unwrap());
    }

    #[test]
    fn a_new_workbook_is_written_in() {
        let file = crate::excel::template::empty().unwrap();
        let bold = Change {
            bold: Some(true),
            ..text("A1", "Trip")
        };
        let file = written(
            &file,
            vec![bold, typed("B2", "SUM(A1:A9)"), date("C3", "2026-12-24")],
        )
        .unwrap();
        let view = view(&file, 0, Language::English);
        assert_eq!(view.cells.len(), 3);
        assert_eq!(cell(&view, "C3").shown.as_deref(), Some("12/24/2026"));
        assert!(cell(&view, "B2").outdated);
    }
}

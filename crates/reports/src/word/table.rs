//! A table's cells over its XML, and an edited table written over the original: a cell, a row and
//! the frame around them that didn't change are copied as they are.

use std::{collections::HashSet, ops::Range};

use super::{
    blocks::{Block, Cell, Paint, Row, Table},
    document::{fields_in, mark, read_blocks, KeptSource, Mark, SourceBlock},
    styles::Looks,
};
use crate::office::{
    text::insert_after,
    xml::{Element, Tree},
    OfficeError,
};

/// The editor draws a table in one go, so a larger one would hold it up. Those a merged cell
/// covers in further rows count too.
pub const MAX_CELLS: usize = 2_000;

/// Word's own limits: columns, and the width of one in twentieths of a point.
const MAX_COLUMNS: usize = 63;
pub const MAX_WIDTH: u32 = 31_680;

/// The order in which Word reads a cell's properties.
const ORDER: [&str; 14] = [
    "w:cnfStyle",
    "w:tcW",
    "w:gridSpan",
    "w:hMerge",
    "w:vMerge",
    "w:tcBorders",
    "w:shd",
    "w:noWrap",
    "w:tcMar",
    "w:textDirection",
    "w:tcFitText",
    "w:vAlign",
    "w:hideMark",
    "w:headers",
];

pub struct SourceTable<'a> {
    /// From its start to its first row.
    head: Range<usize>,
    properties: Option<Element>,
    grid: Option<Range<usize>>,
    rows: Vec<SourceRow<'a>>,
    /// From its last row to its end.
    tail: Range<usize>,
    /// Where each cell is, by its number: its row, and its place in that.
    places: Vec<(usize, usize)>,
    pub kept: Vec<KeptSource>,
}

struct SourceRow<'a> {
    /// What stands between it and the one before: bookmarks at most.
    lead: Range<usize>,
    range: Range<usize>,
    /// From its start to its first cell.
    head: Range<usize>,
    /// From its last cell to its end.
    tail: Range<usize>,
    /// Its own exceptions from the table's properties, and its properties.
    properties: Vec<Element>,
    cells: Vec<SourceCell<'a>>,
}

/// A `w:tc`: a cell, or what one merged with those below it covers in a further row.
struct SourceCell<'a> {
    lead: Range<usize>,
    range: Range<usize>,
    properties: Option<Element>,
    /// What it holds, from behind its properties.
    content: Range<usize>,
    /// Of the cell it is, or is covered by.
    number: usize,
    column: usize,
    is_first: bool,
    blocks: Vec<SourceBlock<'a>>,
    after: Vec<Mark<'a>>,
}

/// The table `element`, in a text `wide` twentieths of a point; `None` for one only kept as a whole.
pub fn read<'a>(
    tree: &Tree<'a>,
    element: &Element,
    looks: &Looks,
    wide: u32,
) -> Option<(Table, SourceTable<'a>)> {
    if is_tracked(tree, element) {
        return None;
    }
    let mut table = Table::default();
    let mut over = SourceTable {
        head: element.range.start..element.inner.start,
        properties: tree.child(element, "w:tblPr").cloned(),
        grid: None,
        rows: Vec::new(),
        tail: element.inner.end..element.range.end,
        places: Vec::new(),
        kept: Vec::new(),
    };
    let mut merged: Vec<Option<usize>> = Vec::new();
    let mut count = 0;
    let mut done = element.inner.start;
    for child in &element.children {
        match tree.name(child) {
            "w:tr" => {}
            "w:tblGrid" => {
                over.grid = Some(child.range.clone());
                continue;
            }
            "w:tblPr" | "w:proofErr" => continue,
            _ if mark(tree, child).is_some() => continue,
            _ => return None,
        }
        let lead = done..child.range.start;
        done = child.range.end;
        if table.rows.is_empty() {
            over.head.end = lead.end;
        }
        let row = table.rows.len();
        let mut read = SourceRow {
            lead: if row == 0 { lead.end..lead.end } else { lead },
            range: child.range.clone(),
            head: child.range.start..child.inner.start,
            tail: child.inner.end..child.range.end,
            properties: Vec::new(),
            cells: Vec::new(),
        };
        table.rows.push(Row {
            row: Some(row),
            cells: Vec::new(),
        });
        let mut column = 0;
        let mut cell_done = child.inner.start;
        for part in &child.children {
            match tree.name(part) {
                "w:tc" => {}
                "w:trPr" | "w:tblPrEx" => {
                    let is_shifted = ["w:gridBefore", "w:gridAfter"]
                        .iter()
                        .any(|name| tree.child(part, name).is_some());
                    if is_shifted {
                        return None;
                    }
                    read.properties.push(part.clone());
                    continue;
                }
                "w:proofErr" => continue,
                _ if mark(tree, part).is_some() => continue,
                _ => return None,
            }
            count += 1;
            // A field over several cells can't be kept as one piece.
            if count > MAX_CELLS || fields_in(tree, part) != (0, 0) {
                return None;
            }
            let lead = cell_done..part.range.start;
            cell_done = part.range.end;
            if read.cells.is_empty() {
                read.head.end = lead.end;
            }
            let properties = tree.child(part, "w:tcPr");
            let says = |name| properties.and_then(|properties| tree.child(properties, name));
            let columns = match says("w:gridSpan") {
                Some(span) => tree.attribute(span, "w:val")?.parse().ok()?,
                None => 1,
            };
            if says("w:hMerge").is_some() || !(1..=MAX_COLUMNS - column).contains(&columns) {
                return None;
            }
            merged.resize(merged.len().max(column + columns), None);
            let covered = column..column + columns;
            let merge = says("w:vMerge").map(|merge| tree.attribute(merge, "w:val"));
            let is_first = !matches!(&merge, Some(None))
                && !matches!(&merge, Some(Some(value)) if value != "restart");
            let mut cell = SourceCell {
                lead: if read.cells.is_empty() {
                    lead.end..lead.end
                } else {
                    lead
                },
                range: part.range.clone(),
                properties: properties.cloned(),
                content: properties.map_or(part.inner.start, |found| found.range.end)
                    ..part.inner.end,
                number: over.places.len(),
                column,
                is_first,
                blocks: Vec::new(),
                after: Vec::new(),
            };
            if is_first {
                (cell.blocks, cell.after) = read_blocks(tree, part, looks, None, &mut over.kept);
                // Word takes a cell for damaged that ends with anything else.
                let last =
                    part.children.iter().rev().find(|child| {
                        mark(tree, child).is_none() && tree.name(child) != "w:proofErr"
                    });
                if last.is_none_or(|last| tree.name(last) != "w:p") {
                    return None;
                }
                over.places.push((row, read.cells.len()));
                table.rows[row].cells.push(Cell {
                    cell: Some(cell.number),
                    columns,
                    rows: 1,
                    fill: says("w:shd").and_then(|shading| fill(tree, shading)),
                    blocks: cell.blocks.iter().map(|over| over.block.clone()).collect(),
                });
            } else {
                cell.number = merged[column]?;
                let (above_row, above) = over.places[cell.number];
                let begins = over.rows.get(above_row)?.cells[above].column;
                let origin = table.rows[above_row]
                    .cells
                    .iter_mut()
                    .find(|origin| origin.cell == Some(cell.number))?;
                let (hidden, _) = read_blocks(tree, part, looks, None, &mut Vec::new());
                let is_empty = hidden.iter().all(
                    |over| matches!(&over.block, Block::Paragraph(paragraph) if paragraph.spans.is_empty()),
                );
                if !is_empty || begins != column || origin.columns != columns {
                    return None;
                }
                origin.rows = row + 1 - above_row;
            }
            merged[covered].fill(merge.is_some().then_some(cell.number));
            column += columns;
            read.cells.push(cell);
        }
        if column == 0 || column != *table_width(&over.rows, &table).get_or_insert(column) {
            return None;
        }
        read.tail.start = cell_done;
        over.rows.push(read);
    }
    if table.rows.is_empty() {
        return None;
    }
    over.tail.start = done;
    let width = merged.len();
    table.columns = columns(tree, element)
        .filter(|columns| columns.len() == width)
        .unwrap_or_else(|| vec![(wide / width as u32).max(1); width]);
    Some((table, over))
}

/// How many columns the rows read so far have; `None` before the first.
fn table_width(rows: &[SourceRow], table: &Table) -> Option<usize> {
    let last = rows.first()?.cells.last()?;
    let cell = table.cells().find(|cell| cell.cell == Some(last.number))?;
    Some(last.column + cell.columns)
}

fn is_tracked(tree: &Tree, element: &Element) -> bool {
    let mut found = false;
    tree.walk(element, &mut |element| {
        let name = tree.name(element);
        let is_change = matches!(
            name,
            "w:ins" | "w:del" | "w:cellIns" | "w:cellDel" | "w:cellMerge"
        );
        found |= is_change || name.starts_with("w:move") || name.ends_with("Change");
    });
    found
}

/// The widths its grid says, if it says them all.
fn columns(tree: &Tree, table: &Element) -> Option<Vec<u32>> {
    let grid = tree.child(table, "w:tblGrid")?;
    tree.children(grid, "w:gridCol")
        .map(|column| tree.attribute(column, "w:w")?.parse().ok())
        .map(|width| width.filter(|width| (1..=MAX_WIDTH).contains(width)))
        .collect()
}

fn fill(tree: &Tree, shading: &Element) -> Option<Paint> {
    match tree.attribute(shading, "w:fill")?.as_str() {
        "auto" => Some(Paint::None),
        hex => Paint::of_hex(hex),
    }
}

/// The cell at each place of a table: its row, and its place among those that begin there.
type Layout = Vec<Vec<(usize, usize)>>;

/// `None` if its cells leave a gap or overlap, or are too many.
fn layout(table: &Table) -> Option<Layout> {
    let (height, width) = (table.rows.len(), table.columns.len());
    if !(1..=MAX_CELLS).contains(&height) || !(1..=MAX_COLUMNS).contains(&width) {
        return None;
    }
    let mut places: Vec<Vec<Option<(usize, usize)>>> = vec![vec![None; width]; height];
    let mut count = 0_usize;
    for (at, row) in table.rows.iter().enumerate() {
        for (number, cell) in row.cells.iter().enumerate() {
            let column = places[at].iter().position(Option::is_none)?;
            let fits = (1..=width - column).contains(&cell.columns)
                && (1..=height - at).contains(&cell.rows);
            count += if fits { cell.rows } else { return None };
            for covered in &mut places[at..at + cell.rows] {
                for place in &mut covered[column..column + cell.columns] {
                    if place.replace((at, number)).is_some() {
                        return None;
                    }
                }
            }
        }
    }
    let full = places.into_iter().map(|row| row.into_iter().collect());
    full.collect::<Option<Layout>>()
        .filter(|_| count <= MAX_CELLS)
}

/// Whether `new` can take the place of `old`, or be a new table without one. What its cells hold
/// is not looked at.
pub fn fits(new: &Table, old: Option<&SourceTable>) -> bool {
    let (rows, cells) = old.map_or((0, 0), |old| (old.rows.len(), old.places.len()));
    let numbers: Vec<usize> = new.rows.iter().filter_map(|row| row.row).collect();
    let mut seen = HashSet::new();
    layout(new).is_some()
        && new
            .columns
            .iter()
            .all(|width| (1..=MAX_WIDTH).contains(width))
        && numbers.iter().all(|number| *number < rows)
        && numbers.is_sorted_by(|one, next| one < next)
        && new
            .cells()
            .filter_map(|cell| cell.cell)
            .all(|number| number < cells && seen.insert(number))
}

/// What a cell is to hold, and what of the original goes into it.
pub struct Content<'c, 'a> {
    pub blocks: &'c [Block],
    pub old: Vec<&'c SourceBlock<'a>>,
    pub after: Vec<&'c Mark<'a>>,
    /// Whether `old` is only what a new cell is to look like.
    pub is_new: bool,
}

/// The table `new`, which [`fits`], as XML. `old` is the one it was, in the same form, and `write`
/// makes what a changed cell holds.
pub fn written(
    tree: &Tree,
    new: &Table,
    old: Option<(&Table, &SourceTable)>,
    write: &mut dyn FnMut(Content) -> Result<String, OfficeError>,
) -> Result<String, OfficeError> {
    let layout = layout(new).ok_or(OfficeError::Misfit)?;
    let Some((was, over)) = old else {
        return added(new, &layout, write);
    };
    let writing = Writing {
        tree,
        new,
        was,
        over,
        old_cells: was.cells().collect(),
        layout,
    };
    writing.table(write)
}

struct Writing<'w, 'a> {
    tree: &'w Tree<'a>,
    new: &'w Table,
    was: &'w Table,
    over: &'w SourceTable<'a>,
    old_cells: Vec<&'w Cell>,
    layout: Layout,
}

impl<'w, 'a> Writing<'w, 'a> {
    fn table(
        &self,
        write: &mut dyn FnMut(Content) -> Result<String, OfficeError>,
    ) -> Result<String, OfficeError> {
        let source = self.tree.source;
        let claims = self.claims();
        let mut xml = self.head();
        let mut leads = self.over.rows.iter();
        for (at, row) in self.new.rows.iter().enumerate() {
            let old = row.row.map(|number| &self.over.rows[number]);
            if let Some(number) = row.row {
                // Those of rows that went too: bookmarks stay.
                let passed = number + 1 - (self.over.rows.len() - leads.len());
                for passed in leads.by_ref().take(passed) {
                    xml.push_str(&source[passed.lead.clone()]);
                }
            }
            let mut cells = String::new();
            let mut same = Vec::new();
            let mut column = 0;
            while column < self.new.columns.len() {
                let (written, own) = self.cell(at, column, &claims, write)?;
                cells.push_str(&written);
                same.push(own);
                let (from, number) = self.layout[at][column];
                column += self.new.rows[from].cells[number].columns;
            }
            let Some(old) = old else {
                xml.push_str(&self.new_row_head(at));
                xml.push_str(&cells);
                xml.push_str("</w:tr>");
                continue;
            };
            let is_same = same.len() == old.cells.len()
                && same
                    .iter()
                    .zip(&old.cells)
                    .all(|(own, cell)| own.as_ref() == Some(&cell.range));
            if is_same {
                xml.push_str(&source[old.range.clone()]);
                continue;
            }
            xml.push_str(&source[old.head.clone()]);
            for cell in &old.cells {
                xml.push_str(&source[cell.lead.clone()]);
            }
            xml.push_str(&cells);
            xml.push_str(&source[old.tail.clone()]);
        }
        for passed in leads {
            xml.push_str(&source[passed.lead.clone()]);
        }
        xml.push_str(&source[self.over.tail.clone()]);
        Ok(xml)
    }

    /// What stands before the first row, with the columns as they are now.
    fn head(&self) -> String {
        let source = self.tree.source;
        let head = self.over.head.clone();
        if self.new.columns == self.was.columns {
            return source[head].to_string();
        }
        let mut changes: Vec<(Range<usize>, String)> = Vec::new();
        let properties = self.over.properties.as_ref();
        let sum = |table: &Table| table.columns.iter().sum::<u32>();
        let width = properties.and_then(|properties| self.tree.child(properties, "w:tblW"));
        if let Some(width) = width.filter(|width| {
            self.tree.attribute(width, "w:type").as_deref() == Some("dxa")
                && sum(self.new) != sum(self.was)
        }) {
            let sum = sum(self.new);
            changes.push((
                width.range.clone(),
                format!("<w:tblW w:w=\"{sum}\" w:type=\"dxa\"/>"),
            ));
        }
        let grid = self.over.grid.clone().unwrap_or_else(|| {
            let at = properties.map_or(self.over.head.end, |found| found.range.end);
            at..at
        });
        changes.push((grid, grid_xml(&self.new.columns)));
        let mut xml = String::new();
        let mut done = head.start;
        for (range, changed) in changes {
            xml.push_str(&source[done..range.start]);
            xml.push_str(&changed);
            done = range.end;
        }
        xml.push_str(&source[done..head.end]);
        xml
    }

    /// The start of a new row, like that of the old one above it, else below.
    fn new_row_head(&self, at: usize) -> String {
        let rows = &self.new.rows;
        let number = rows[..at].iter().rev().chain(&rows[at..]);
        let like = number.filter_map(|row| row.row).next();
        let mut xml = "<w:tr>".to_string();
        let properties = like.map(|number| &self.over.rows[number].properties);
        for part in properties.into_iter().flatten() {
            if self.tree.name(part) != "w:trPr" {
                xml.push_str(self.tree.raw(part));
                continue;
            }
            // A row added below the heading isn't one repeated on each page.
            let kept = part
                .children
                .iter()
                .filter(|child| !["w:tblHeader", "w:cnfStyle"].contains(&self.tree.name(child)));
            let kept: String = kept.map(|child| self.tree.raw(child)).collect();
            if !kept.is_empty() {
                xml.push_str(&format!("<w:trPr>{kept}</w:trPr>"));
            }
        }
        xml
    }

    /// The `w:tc` at a place, and where it stood if it is written as it was.
    fn cell(
        &self,
        row: usize,
        column: usize,
        claims: &[Vec<usize>],
        write: &mut dyn FnMut(Content) -> Result<String, OfficeError>,
    ) -> Result<(String, Option<Range<usize>>), OfficeError> {
        let source = self.tree.source;
        let (from, number) = self.layout[row][column];
        let cell = &self.new.rows[from].cells[number];
        let is_first = from == row;
        let own = match (is_first, cell.cell) {
            (_, None) => None,
            (true, Some(number)) => Some(self.old(number)),
            (false, Some(number)) => self.new.rows[row].row.and_then(|row| {
                let cells = &self.over.rows[row].cells;
                cells
                    .iter()
                    .find(|cell| cell.number == number && !cell.is_first)
            }),
        };
        let like = own.or_else(|| {
            let number = cell.cell.or_else(|| self.neighbour(from, column))?;
            Some(self.old(number))
        });
        let was = own.map(|own| self.old_cells[own.number]);
        let width: u32 = self.new.columns[column..column + cell.columns].iter().sum();
        let differs = |old: Option<bool>| old.unwrap_or(true);

        let mut parts: Vec<(String, String)> = Vec::new();
        for child in like
            .and_then(|like| like.properties.as_ref())
            .into_iter()
            .flat_map(|properties| &properties.children)
        {
            parts.push((
                self.tree.name(child).to_string(),
                self.tree.raw(child).to_string(),
            ));
        }
        let mut changed = false;
        let mut set = |name: &str, xml: Option<String>| {
            changed = true;
            parts.retain(|(known, _)| known != name);
            if let Some(xml) = xml {
                let place = ORDER.iter().position(|known| *known == name);
                let before = &ORDER[..place.unwrap_or(ORDER.len())];
                insert_after(&mut parts, before, (name.to_string(), xml));
            }
        };
        if own.is_none() {
            set("w:cnfStyle", None);
        }
        if differs(own.zip(was).map(|(own, was)| {
            let old = &self.was.columns[own.column..own.column + was.columns];
            old.iter().sum::<u32>() != width
        })) {
            let xml = format!("<w:tcW w:w=\"{width}\" w:type=\"dxa\"/>");
            set("w:tcW", Some(xml));
        }
        if differs(was.map(|was| was.columns != cell.columns)) {
            let xml = format!("<w:gridSpan w:val=\"{}\"/>", cell.columns);
            set("w:gridSpan", (cell.columns > 1).then_some(xml));
        }
        if differs(was.map(|was| is_first && (was.rows > 1) != (cell.rows > 1))) {
            let xml = match is_first {
                true => "<w:vMerge w:val=\"restart\"/>",
                false => "<w:vMerge/>",
            };
            set("w:vMerge", (cell.rows > 1).then(|| xml.to_string()));
        }
        if differs(was.map(|was| was.fill != cell.fill)) {
            set("w:shd", cell.fill.map(shading));
        }

        let holds_same = was.is_some_and(|was| !is_first || was.blocks == cell.blocks);
        if let Some(own) = own.filter(|_| holds_same && !changed) {
            return Ok((
                source[own.range.clone()].to_string(),
                Some(own.range.clone()),
            ));
        }
        let mut xml = match own {
            Some(own) => {
                let end = own.properties.as_ref().map(|found| found.range.start);
                source[own.range.start..end.unwrap_or(own.content.start)].to_string()
            }
            None => "<w:tc>".to_string(),
        };
        if !parts.is_empty() {
            let inner: String = parts.into_iter().map(|(_, xml)| xml).collect();
            xml.push_str(&format!("<w:tcPr>{inner}</w:tcPr>"));
        }
        match own {
            Some(own) if holds_same => xml.push_str(&source[own.content.clone()]),
            _ if !is_first => xml.push_str("<w:p/>"),
            _ => {
                let taken = cell.cell.into_iter().flat_map(|number| &claims[number]);
                let from: Vec<&SourceCell> = like
                    .into_iter()
                    .chain(taken.map(|number| self.old(*number)))
                    .collect();
                xml.push_str(&write(Content {
                    blocks: &cell.blocks,
                    old: from.iter().flat_map(|cell| &cell.blocks).collect(),
                    after: from.iter().flat_map(|cell| &cell.after).collect(),
                    is_new: own.is_none(),
                })?);
            }
        }
        xml.push_str("</w:tc>");
        Ok((xml, None))
    }

    fn old(&self, number: usize) -> &'w SourceCell<'a> {
        let (row, place) = self.over.places[number];
        &self.over.rows[row].cells[place]
    }

    /// The old cell a new one at a place is to look like: that beside it in an old row, that above
    /// or below it in a new one.
    fn neighbour(&self, row: usize, column: usize) -> Option<usize> {
        let at = |row: usize, column: usize| {
            let (row, place) = self.layout[row][column];
            self.new.rows[row].cells[place].cell
        };
        let beside = || {
            let mut near = (0..column).rev().chain(column..self.new.columns.len());
            near.find_map(|column| at(row, column))
        };
        let above = || {
            let mut near = (0..row).rev().chain(row..self.new.rows.len());
            near.find_map(|row| at(row, column))
        };
        match self.new.rows[row].row {
            Some(_) => beside().or_else(above),
            None => above().or_else(beside),
        }
    }

    /// By the number of each old cell, the ones that went when it was merged with them: their text
    /// keeps its fonts and bookmarks in it.
    fn claims(&self) -> Vec<Vec<usize>> {
        let mut claims = vec![Vec::new(); self.old_cells.len()];
        let stays: HashSet<usize> = self.new.cells().filter_map(|cell| cell.cell).collect();
        for gone in (0..self.old_cells.len()).filter(|number| !stays.contains(number)) {
            let (row, _) = self.over.places[gone];
            let Some(row) = self.new.rows.iter().position(|new| new.row == Some(row)) else {
                continue;
            };
            let grown = self.layout[row].iter().filter_map(|(row, place)| {
                let cell = &self.new.rows[*row].cells[*place];
                let was = self.old_cells[cell.cell?];
                (cell.rows > was.rows || cell.columns > was.columns).then_some(cell.cell?)
            });
            let into = grown
                .filter(|number| self.old(*number).column <= self.old(gone).column)
                .max_by_key(|number| self.old(*number).column);
            if let Some(into) = into {
                claims[into].push(gone);
            }
        }
        claims
    }
}

fn shading(paint: Paint) -> String {
    let fill = match paint {
        Paint::None => "auto".to_string(),
        Paint::Rgb(value) => format!("{value:06X}"),
    };
    format!("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill}\"/>")
}

fn grid_xml(columns: &[u32]) -> String {
    let columns: String = columns
        .iter()
        .map(|width| format!("<w:gridCol w:w=\"{width}\"/>"))
        .collect();
    format!("<w:tblGrid>{columns}</w:tblGrid>")
}

/// A table the document didn't have, with thin lines around every cell.
fn added(
    table: &Table,
    layout: &Layout,
    write: &mut dyn FnMut(Content) -> Result<String, OfficeError>,
) -> Result<String, OfficeError> {
    let lines: String = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .iter()
        .map(|side| {
            format!("<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/>")
        })
        .collect();
    let sum: u32 = table.columns.iter().sum();
    let mut xml = format!(
        "<w:tbl><w:tblPr><w:tblW w:w=\"{sum}\" w:type=\"dxa\"/>\
         <w:tblBorders>{lines}</w:tblBorders><w:tblCellMar><w:left w:w=\"108\" w:type=\"dxa\"/>\
         <w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr>{}",
        grid_xml(&table.columns)
    );
    for (at, places) in layout.iter().enumerate() {
        xml.push_str("<w:tr>");
        let mut column = 0;
        while column < places.len() {
            let (row, place) = places[column];
            let cell = &table.rows[row].cells[place];
            let width: u32 = table.columns[column..column + cell.columns].iter().sum();
            xml.push_str(&format!(
                "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/>"
            ));
            if cell.columns > 1 {
                xml.push_str(&format!("<w:gridSpan w:val=\"{}\"/>", cell.columns));
            }
            if cell.rows > 1 {
                xml.push_str(match row == at {
                    true => "<w:vMerge w:val=\"restart\"/>",
                    false => "<w:vMerge/>",
                });
            }
            xml.push_str(&cell.fill.map(shading).unwrap_or_default());
            xml.push_str("</w:tcPr>");
            if row == at {
                xml.push_str(&write(Content {
                    blocks: &cell.blocks,
                    old: Vec::new(),
                    after: Vec::new(),
                    is_new: true,
                })?);
            } else {
                xml.push_str("<w:p/>");
            }
            xml.push_str("</w:tc>");
            column += cell.columns;
        }
        xml.push_str("</w:tr>");
    }
    xml.push_str("</w:tbl>");
    Ok(xml)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::word::{
        blocks::{Kept, KeptKind, Paragraph, Span, TableBlock},
        template,
        test_files::{blocks, body, dressed, kept, opened, paragraph, plain, saved, text, word},
    };

    const PROPERTIES: &str = "<w:tblPr><w:tblW w:w=\"3000\" w:type=\"dxa\"/></w:tblPr>";
    const RED: &str = "<w:rPr><w:caps/><w:color w:val=\"FF0000\"/></w:rPr>";

    fn tc(properties: &str, content: &str) -> String {
        format!("<w:tc><w:tcPr>{properties}</w:tcPr>{content}</w:tc>")
    }

    /// A cell 1,000 wide with the word `word`.
    fn cell(word: &str) -> String {
        tc(
            "<w:tcW w:w=\"1000\" w:type=\"dxa\"/>",
            &format!("<w:p><w:r><w:t xml:space=\"preserve\">{word}</w:t></w:r></w:p>"),
        )
    }

    fn row(cells: &[String]) -> String {
        format!("<w:tr w:rsidR=\"1\">{}</w:tr>", cells.concat())
    }

    fn grid(columns: usize) -> String {
        grid_xml(&vec![1000; columns])
    }

    fn table(columns: usize, rows: &[String]) -> String {
        let grid = grid(columns);
        format!("<w:tbl>{PROPERTIES}{grid}{}</w:tbl>", rows.concat())
    }

    /// Two rows: a, b and c, d.
    fn square() -> String {
        table(
            2,
            &[row(&[cell("a"), cell("b")]), row(&[cell("c"), cell("d")])],
        )
    }

    /// The first table of `file`.
    fn first(file: &[u8]) -> TableBlock {
        let found = blocks(file).into_iter().find_map(|block| match block {
            Block::Table(table) => Some(table),
            _ => None,
        });
        found.expect("no table")
    }

    fn is_whole(xml: &str) -> bool {
        matches!(&blocks(&word(xml))[0], Block::Kept(kept) if kept.kind == KeptKind::Table)
    }

    /// The only table of `file` as `change` makes it, saved.
    fn changed(file: &[u8], change: impl FnOnce(&mut Table)) -> Result<Vec<u8>, OfficeError> {
        let mut blocks = blocks(file);
        for block in &mut blocks {
            if let Block::Table(block) = block {
                change(&mut block.table);
                break;
            }
        }
        dressed(file, blocks)
    }

    fn new_cell(word: &str) -> Cell {
        Cell {
            cell: None,
            columns: 1,
            rows: 1,
            fill: None,
            blocks: vec![plain(word)],
        }
    }

    /// Its texts, a row a line, each merged cell once.
    fn says(table: &Table) -> String {
        let of_cell = |cell: &Cell| {
            let text = cell.blocks.iter().map(|block| match block {
                Block::Paragraph(Paragraph { spans, .. }) => spans
                    .iter()
                    .map(|span| match span {
                        Span::Text(text) => text.text.as_str(),
                        Span::Kept(_) => "*",
                    })
                    .collect(),
                _ => "#".to_string(),
            });
            text.collect::<Vec<String>>().join("/")
        };
        let of_row = |row: &Row| row.cells.iter().map(of_cell).collect::<Vec<_>>().join("|");
        table.rows.iter().map(of_row).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_table_is_read_with_its_columns_merged_cells_and_fills() {
        let merged = |state: &str, content: &str| {
            tc(
                &format!("<w:gridSpan w:val=\"2\"/><w:vMerge{state}/><w:shd w:fill=\"AABBCC\"/>"),
                content,
            )
        };
        let paragraph = "<w:p><w:r><w:t>wide</w:t></w:r></w:p>";
        let xml = table(
            3,
            &[
                row(&[cell("a"), merged(" w:val=\"restart\"", paragraph)]),
                row(&[cell("b"), merged("", "<w:p/>")]),
                row(&[
                    cell("c"),
                    tc("<w:shd w:fill=\"auto\"/>", "<w:p/>"),
                    cell("e"),
                ]),
            ],
        );
        let read = first(&word(&xml));
        assert_eq!(read.kept, Some(0));
        assert_eq!(read.text, "a\twide\nb\t\nc\t\te");
        let read = read.table;
        assert_eq!(read.columns, [1000, 1000, 1000]);
        assert_eq!(says(&read), "a|wide\nb\nc||e");
        let wide = &read.rows[0].cells[1];
        assert_eq!((wide.columns, wide.rows, wide.cell), (2, 2, Some(1)));
        assert_eq!(wide.fill, Some(Paint::Rgb(0xaabbcc)));
        assert_eq!(read.rows[0].cells[0].fill, None);
        assert_eq!(read.rows[2].cells[1].fill, Some(Paint::None));
    }

    #[test]
    fn what_is_kept_in_cells_is_counted_for_the_table_alone() {
        let line = "<w:p><w:r><w:br/></w:r></w:p>";
        let inner = table(1, &[row(&[cell("in")])]);
        let holding = tc("", &format!("{inner}{line}"));
        let xml = format!(
            "{line}{}{line}",
            table(2, &[row(&[tc("", line), holding.clone()])])
        );
        let file = word(&xml);
        let read = blocks(&file);
        let numbers: Vec<usize> = read
            .iter()
            .map(|block| match block {
                Block::Table(table) => table.kept.unwrap(),
                Block::Kept(kept) => kept.kept,
                Block::Paragraph(paragraph) => match &paragraph.spans[0] {
                    Span::Kept(kept) => kept.kept,
                    span => panic!("{span:?}"),
                },
            })
            .collect();
        assert_eq!(numbers, [0, 1, 2]);
        let cells = &first(&file).table.rows[0].cells;
        let table_kept = Kept {
            kind: KeptKind::Table,
            ..kept(1)
        };
        assert_eq!(cells[1].blocks[0], Block::Kept(table_kept));
        assert_eq!(
            cells[1].blocks[1],
            paragraph(vec![Span::Kept(kept(2))]),
            "after the inner table"
        );

        // The text before the inner table changes, that stays.
        let new = changed(&file, |table| {
            table.rows[0].cells[1].blocks.insert(0, plain("x"));
        });
        let new = body(&new.unwrap());
        assert!(new.contains(&format!("{inner}{line}</w:tc>")), "{new}");
        assert!(new.contains("x</w:t>"));
    }

    #[test]
    fn a_table_that_cant_be_edited_cell_by_cell_is_kept_whole() {
        let one = || cell("a");
        let first_column = |state: &str| tc(&format!("<w:vMerge{state}/>"), "<w:p/>");
        let mark = |kind: &str| {
            tc(
                "",
                &format!("<w:p><w:r><w:fldChar w:fldCharType=\"{kind}\"/></w:r></w:p>"),
            )
        };
        let sixty_four: Vec<String> = (0..64).map(|_| one()).collect();
        let many: Vec<String> = (0..=MAX_CELLS).map(|_| row(&[one()])).collect();
        for (why, xml) in [
            ("no rows", "<w:tbl/>".to_string()),
            ("no cells", table(1, &["<w:tr/>".to_string()])),
            ("uneven", table(2, &[row(&[one(), one()]), row(&[one()])])),
            ("nothing above", table(1, &[row(&[first_column("")])])),
            (
                "another width above",
                table(
                    2,
                    &[
                        row(&[first_column(" w:val=\"restart\""), one()]),
                        row(&[tc("<w:gridSpan w:val=\"2\"/><w:vMerge/>", "<w:p/>")]),
                    ],
                ),
            ),
            (
                "hidden text",
                table(
                    1,
                    &[
                        row(&[first_column(" w:val=\"restart\"")]),
                        row(&[tc("<w:vMerge/>", "<w:p><w:r><w:t>x</w:t></w:r></w:p>")]),
                    ],
                ),
            ),
            (
                "a change",
                table(1, &[row(&[tc("<w:cellIns/>", "<w:p/>")])]),
            ),
            (
                "a change in its text",
                table(1, &[row(&[tc("", "<w:p><w:ins/></w:p>")])]),
            ),
            (
                "a shifted row",
                table(
                    1,
                    &["<w:tr><w:trPr><w:gridBefore w:val=\"1\"/></w:trPr><w:tc><w:p/></w:tc></w:tr>"
                        .to_string()],
                ),
            ),
            (
                "a content control",
                table(1, &[format!("<w:sdt><w:sdtContent>{}</w:sdtContent></w:sdt>", row(&[one()]))]),
            ),
            ("a field", table(2, &[row(&[mark("begin"), mark("end")])])),
            ("no paragraph", table(1, &[row(&[tc("", "")])])),
            ("a huge span", table(1, &[row(&[tc("<w:gridSpan w:val=\"99999999999\"/>", "<w:p/>")])])),
            ("columns", table(64, &[row(&sixty_four)])),
            ("cells", table(1, &many)),
        ] {
            assert!(is_whole(&xml), "{why}");
        }
    }

    #[test]
    fn a_grid_that_says_nothing_is_shared_out_over_the_page() {
        let xml = square().replace(&grid(2), "<w:tblGrid/>");
        let file = word(&xml);
        let width = opened(&file).unwrap().text_width;
        assert_eq!(width, 11_906 - 2 * 1_417);
        assert_eq!(first(&file).table.columns, [width / 2, width / 2]);
        let new = changed(&file, |table| {
            table.rows[0].cells[0].blocks = vec![plain("x")]
        });
        assert!(body(&new.unwrap()).contains("<w:tblGrid/>"), "left alone");
    }

    #[test]
    fn a_changed_cell_leaves_every_other_byte_of_the_table() {
        let red = format!("<w:p><w:pPr><w:keepNext/></w:pPr><w:r>{RED}<w:t>one</w:t></w:r></w:p>");
        let start = "<w:bookmarkStart w:id=\"1\" w:name=\"x\"/>";
        let end = "<w:bookmarkEnd w:id=\"1\"/>";
        let odd = format!("<w:tc  w:id=\"7\" >{start}{red}{end}</w:tc>");
        let xml = table(
            2,
            &[
                row(&[cell("a"), odd]) + "\r\n " + start,
                row(&[cell("c"), cell("d") + start]) + end,
            ],
        );
        let file = word(&xml);
        let new = changed(&file, |table| {
            let mut spans = vec![text("one more")];
            if let Block::Paragraph(old) = &table.rows[0].cells[1].blocks[0] {
                if let (Span::Text(old), Span::Text(new)) = (&old.spans[0], &mut spans[0]) {
                    new.look = old.look.clone();
                }
            }
            table.rows[0].cells[1].blocks = vec![paragraph(spans)];
        });
        assert_eq!(
            body(&new.unwrap()),
            xml.replace("<w:t>one<", "<w:t xml:space=\"preserve\">one more<")
        );

        let new = changed(&file, |table| {
            table.rows[1].cells[0].fill = Some(Paint::Rgb(0xffff00));
        });
        let new = new.unwrap();
        let yellow = "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"FFFF00\"/>";
        let filled = cell("c").replace("</w:tcPr>", &format!("{yellow}</w:tcPr>"));
        assert_eq!(body(&new), xml.replace(&cell("c"), &filled));
        let back = changed(&new, |table| table.rows[1].cells[0].fill = None);
        assert_eq!(body(&back.unwrap()), xml);
    }

    #[test]
    fn an_app_that_knows_no_tables_sends_the_number_and_changes_none() {
        let xml = format!("{}<w:p/>", square());
        let file = word(&xml);
        for save in [saved, dressed] {
            let new = save(&file, vec![Block::Kept(kept(0)), plain("x")]).unwrap();
            assert!(body(&new).starts_with(&square()));
        }
        let gone = saved(&file, vec![plain("x")]).unwrap();
        assert!(!body(&gone).contains("w:tbl"));
    }

    #[test]
    fn a_table_goes_over_the_wire_as_kept_and_comes_back_as_one() {
        let sent = serde_json::to_value(&blocks(&word(&square()))[0]).unwrap();
        assert_eq!(sent["type"], "kept");
        assert_eq!(sent["kind"], "table");
        assert_eq!(
            (&sent["kept"], &sent["text"]),
            (&0.into(), &"a\tb\nc\td".into())
        );
        assert_eq!(sent["table"]["rows"][1]["cells"][0]["cell"], 2);
        let back = serde_json::json!({ "type": "table", "table": {
            "columns": [500], "rows": [{ "cells": [{ "fill": "#ff0000", "blocks": [] }] }],
        }});
        let Block::Table(back) = serde_json::from_value(back).unwrap() else {
            panic!("no table");
        };
        assert_eq!((back.kept, back.table.rows[0].row), (None, None));
        let cell = &back.table.rows[0].cells[0];
        assert_eq!((cell.columns, cell.rows, cell.cell), (1, 1, None));
    }

    #[test]
    fn rows_are_added_like_the_one_above_and_deleted() {
        let height = "<w:trHeight w:val=\"500\"/>";
        let head = row(&[cell("a"), cell("b")]).replace(
            "\"1\">",
            &format!("\"1\"><w:trPr>{height}<w:tblHeader/></w:trPr>"),
        );
        let centred = "<w:p><w:pPr><w:spacing w:after=\"0\"/></w:pPr>";
        let head = head.replace("<w:p>", centred);
        let xml = table(2, &[head.clone(), row(&[cell("c"), cell("d")])]);
        let file = word(&xml);
        let new = changed(&file, |table| {
            let cells = vec![new_cell("x"), new_cell("")];
            table.rows.insert(1, Row { row: None, cells });
        });
        let new = new.unwrap();
        let added = format!(
            "<w:tr><w:trPr>{height}</w:trPr>{}{}</w:tr>",
            cell("x").replace("<w:p>", centred),
            tc(
                "<w:tcW w:w=\"1000\" w:type=\"dxa\"/>",
                &format!("{centred}</w:p>")
            )
        );
        assert_eq!(body(&new), xml.replace(&head, &format!("{head}{added}")));
        let back = changed(&new, |table| drop(table.rows.remove(1)));
        assert_eq!(body(&back.unwrap()), xml);
    }

    #[test]
    fn columns_are_added_and_deleted_and_the_widths_follow() {
        let file = word(&square());
        let new = changed(&file, |table| {
            table.columns = vec![700, 600, 700];
            for (row, word) in table.rows.iter_mut().zip(["x", "y"]) {
                row.cells.insert(1, new_cell(word));
            }
        });
        let new = new.unwrap();
        let sized = |word: &str, width: u32| cell(word).replace("1000", &width.to_string());
        let expected = |cells: [&str; 3]| {
            let [one, two, three] = cells;
            row(&[sized(one, 700), sized(two, 600), sized(three, 700)])
        };
        assert_eq!(
            body(&new),
            format!(
                "<w:tbl>{}{}{}{}</w:tbl>",
                PROPERTIES,
                grid_xml(&[700, 600, 700]),
                expected(["a", "x", "b"]),
                expected(["c", "y", "d"])
            ),
            "the sum of the columns is what it was"
        );
        let less = changed(&new, |table| {
            table.columns.remove(1);
            for row in &mut table.rows {
                row.cells.remove(1);
            }
        });
        let less = less.unwrap();
        assert_eq!(says(&first(&less).table), "a|b\nc|d");
        assert!(body(&less).contains("<w:tblW w:w=\"1400\" w:type=\"dxa\"/>"));
    }

    #[test]
    fn merged_cells_take_the_text_with_its_look_and_are_split_again() {
        let start = "<w:bookmarkStart w:id=\"1\" w:name=\"x\"/>";
        let end = "<w:bookmarkEnd w:id=\"1\"/>";
        let red = tc(
            "<w:tcBorders><w:top w:val=\"double\"/></w:tcBorders>",
            &format!(
                "<w:p><w:pPr><w:keepNext/></w:pPr>{start}<w:r>{RED}<w:t>red</w:t></w:r>{end}</w:p>"
            ),
        );
        let xml = table(
            3,
            &[
                row(&[cell("a"), red, cell("x")]),
                row(&[cell("c"), cell("d"), cell("y")]),
            ],
        );
        let file = word(&xml);
        let new = changed(&file, |table| {
            let (below, above) = {
                let [one, two] = &mut table.rows[..] else {
                    panic!("two rows");
                };
                (
                    two.cells.drain(..2).collect::<Vec<_>>(),
                    one.cells.remove(1),
                )
            };
            let into = &mut table.rows[0].cells[0];
            (into.columns, into.rows) = (2, 2);
            into.blocks.extend(above.blocks);
            into.blocks
                .extend(below.into_iter().flat_map(|cell| cell.blocks));
        });
        let new = new.unwrap();
        let merged = body(&new);
        assert_eq!(says(&first(&new).table), "a/red/c/d|x\ny");
        assert!(merged.contains("<w:gridSpan w:val=\"2\"/><w:vMerge w:val=\"restart\"/>"));
        assert!(merged.contains("<w:gridSpan w:val=\"2\"/><w:vMerge/></w:tcPr><w:p/></w:tc>"));
        assert!(merged.contains(&format!("<w:keepNext/></w:pPr>{start}<w:r>{RED}")));
        assert!(merged.contains(end));
        assert!(merged.contains(&cell("x")) && merged.contains(&cell("y")));

        let split = changed(&new, |table| {
            let cell = &mut table.rows[0].cells[0];
            (cell.columns, cell.rows) = (1, 1);
            table.rows[0].cells.insert(1, new_cell(""));
            table.rows[1]
                .cells
                .splice(0..0, [new_cell(""), new_cell("")]);
        });
        let split = split.unwrap();
        assert_eq!(says(&first(&split).table), "a/red/c/d||x\n||y");
        assert!(!body(&split).contains("vMerge") && !body(&split).contains("gridSpan"));
    }

    #[test]
    fn a_row_between_merged_ones_is_covered_and_the_rest_stays() {
        let above = tc("<w:vMerge w:val=\"restart\"/>", "<w:p/>");
        let below = tc("<w:vMerge/>", "<w:p w:rsidR=\"5\"/>");
        let rows = [row(&[above, cell("a")]), row(&[below, cell("b")])];
        let file = word(&table(2, &rows));
        let new = changed(&file, |table| {
            table.rows[0].cells[0].rows = 3;
            let cells = vec![new_cell("x")];
            table.rows.insert(1, Row { row: None, cells });
        });
        let new = body(&new.unwrap());
        let covered = "<w:tcW w:w=\"1000\" w:type=\"dxa\"/><w:vMerge/>";
        let middle = format!("<w:tr>{}{}</w:tr>", tc(covered, "<w:p/>"), cell("x"));
        assert_eq!(new, table(2, &[rows[0].clone(), middle, rows[1].clone()]));
    }

    #[test]
    fn a_new_table_is_written_with_lines_beside_what_was_there() {
        let file = template::empty().unwrap();
        let table = Table {
            columns: vec![2000, 3000],
            rows: vec![
                Row {
                    row: None,
                    cells: vec![Cell {
                        columns: 2,
                        fill: Some(Paint::Rgb(0xc0c0c0)),
                        ..new_cell("head")
                    }],
                },
                Row {
                    row: None,
                    cells: vec![
                        Cell {
                            rows: 2,
                            ..new_cell("a")
                        },
                        new_cell("b"),
                    ],
                },
                Row {
                    row: None,
                    cells: vec![new_cell("c")],
                },
            ],
        };
        let block = Block::Table(TableBlock {
            kept: None,
            kind: KeptKind::Table,
            text: String::new(),
            table: table.clone(),
        });
        let new = dressed(
            &file,
            vec![plain("before"), block.clone(), block, plain("after")],
        );
        let new = new.unwrap();
        assert_eq!(says(&first(&new).table), "head\na|b\nc");
        assert_eq!(first(&new).table.columns, table.columns);
        let xml = body(&new);
        assert_eq!(xml.matches("<w:tbl>").count(), 2);
        assert!(xml.contains("<w:insideV w:val=\"single\""));
        let gone = dressed(&new, vec![plain("before"), plain("after")]).unwrap();
        assert!(!body(&gone).contains("w:tbl"));
    }

    #[test]
    fn a_table_no_edit_leads_to_is_refused() {
        let line = "<w:p><w:r><w:br/></w:r></w:p>";
        let xml = table(
            2,
            &[
                row(&[cell("a"), tc("", line)]),
                row(&[cell("c"), cell("d")]),
            ],
        );
        let file = word(&(line.to_string() + &xml));
        type Change = fn(&mut Table);
        let changes: [(&str, Change); 20] = [
            ("a gap", |table| drop(table.rows[1].cells.pop())),
            ("a row too full", |table| {
                table.rows[1].cells.push(new_cell(""));
            }),
            ("an overlap", |table| table.rows[0].cells[0].rows = 2),
            ("beyond the last row", |table| {
                table.rows[1].cells[0].rows = 2
            }),
            ("no size", |table| table.rows[0].cells[0].columns = 0),
            ("a huge size", |table| {
                table.rows[0].cells[0].columns = usize::MAX;
                table.rows[0].cells[0].rows = usize::MAX;
            }),
            ("no rows", |table| table.rows.clear()),
            ("no columns", |table| {
                table.columns.clear();
                table.rows.iter_mut().for_each(|row| row.cells.clear());
            }),
            ("too many columns", |table| {
                table.columns.resize(64, 100);
                for row in &mut table.rows {
                    row.cells[1].columns = 63;
                }
            }),
            ("too many cells", |table| {
                let row = || Row {
                    row: None,
                    cells: vec![new_cell(""), new_cell("")],
                };
                table.rows.extend((0..MAX_CELLS / 2).map(|_| row()));
            }),
            ("no width", |table| table.columns[0] = 0),
            ("too wide", |table| table.columns[0] = MAX_WIDTH + 1),
            ("a cell twice", |table| {
                table.rows[0].cells[0].cell = Some(2)
            }),
            ("a strange cell", |table| {
                table.rows[0].cells[0].cell = Some(4)
            }),
            ("a row twice", |table| table.rows[1].row = Some(0)),
            ("a strange row", |table| table.rows[1].row = Some(2)),
            ("an empty cell", |table| {
                table.rows[0].cells[0].blocks.clear()
            }),
            ("a kept thing twice", |table| {
                table.rows[0].cells[0].blocks = table.rows[0].cells[1].blocks.clone();
            }),
            ("a table in it", |table| {
                let inner = Block::Table(TableBlock {
                    kept: None,
                    kind: KeptKind::Table,
                    text: String::new(),
                    table: Table {
                        columns: vec![1],
                        rows: vec![Row {
                            row: None,
                            cells: vec![new_cell("")],
                        }],
                    },
                });
                table.rows[0].cells[0].blocks.insert(0, inner);
            }),
            ("a control character", |table| {
                table.rows[0].cells[0].blocks = vec![plain("\u{1}")];
            }),
        ];
        for (why, change) in changes {
            assert_eq!(
                changed(&file, change).err(),
                Some(OfficeError::Misfit),
                "{why}"
            );
        }
        // One of the document's other things isn't a table, whatever it is called.
        let mut blocks = blocks(&file);
        if let Block::Table(table) = &mut blocks[1] {
            table.kept = Some(0);
        }
        blocks.remove(0);
        assert_eq!(dressed(&file, blocks).err(), Some(OfficeError::Misfit));
    }

    /// The places a table's cells begin at, by row and column.
    fn starts(table: &Table) -> Vec<(usize, usize, usize)> {
        let layout = layout(table).unwrap();
        let mut found = Vec::new();
        for (row, places) in layout.iter().enumerate() {
            for (column, (from, place)) in places.iter().enumerate() {
                if *from == row && (column == 0 || places[column - 1] != (*from, *place)) {
                    found.push((row, column, *place));
                }
            }
        }
        found
    }

    /// Adds a row at `at`, or a column, through merged cells too.
    fn stretch(table: &mut Table, at: usize, is_row: bool) {
        let places = layout(table).unwrap();
        let length = if is_row {
            table.columns.len()
        } else {
            places.len()
        };
        let place = |across: usize, along: usize| match is_row {
            true => places.get(along).map(|row| row[across]),
            false => places[across].get(along).copied(),
        };
        let mut grown = HashSet::new();
        let mut added = Vec::new();
        for across in 0..length {
            let before = at.checked_sub(1).and_then(|along| place(across, along));
            match before.filter(|before| place(across, at) == Some(*before)) {
                Some(through) => drop(grown.insert(through)),
                None => added.push(across),
            }
        }
        for (row, cell) in grown {
            let cell = &mut table.rows[row].cells[cell];
            *(if is_row {
                &mut cell.rows
            } else {
                &mut cell.columns
            }) += 1;
        }
        if is_row {
            let cells = added.iter().map(|_| new_cell("r")).collect();
            table.rows.insert(at, Row { row: None, cells });
            return;
        }
        table.columns.insert(at, 300);
        for row in added {
            let before = starts_of(&places, row, at);
            table.rows[row].cells.insert(before, new_cell("c"));
        }
    }

    /// How many cells begin in `row` left of `column`.
    fn starts_of(places: &Layout, row: usize, column: usize) -> usize {
        let seen = places[row][..column]
            .iter()
            .filter(|(from, _)| *from == row);
        seen.collect::<HashSet<_>>().len()
    }

    #[test]
    fn any_edit_of_a_table_is_read_back_as_it_was_sent() {
        let mut state = 11_u64;
        let mut random = move |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let picture = tc("", "<w:p><w:r><w:drawing/></w:r></w:p>");
        let marked = cell("d") + "<w:bookmarkStart w:id=\"3\" w:name=\"m\"/>";
        let mut file = word(&table(
            2,
            &[row(&[cell("a"), picture]), row(&[cell("c"), marked])],
        ));
        for step in 0..400 {
            let new = changed(&file, |table| {
                for _ in 0..=random(2) {
                    let (height, width) = (table.rows.len(), table.columns.len());
                    let starts = starts(table);
                    let (row, column, place) = starts[random(starts.len())];
                    match random(8) {
                        0 if height < 8 => stretch(table, random(height + 1), true),
                        1 if width < 8 => stretch(table, random(width + 1), false),
                        2 if height > 1 && table.rows[row].cells.len() == width => {
                            let is_plain = table.rows[row].cells.iter().all(|cell| cell.rows == 1);
                            if is_plain {
                                table.rows.remove(row);
                            }
                        }
                        3 | 4 => {
                            // Merged with the one to its right or below, if that is as long.
                            let is_right = random(2) == 0;
                            let cell = table.rows[row].cells[place].clone();
                            let next = match is_right {
                                true => (row, column + cell.columns),
                                false => (row + cell.rows, column),
                            };
                            let found = starts
                                .iter()
                                .find(|(row, column, _)| (*row, *column) == next);
                            let Some((row_of, _, other)) = found else {
                                continue;
                            };
                            let with = &table.rows[*row_of].cells[*other];
                            let is_even = match is_right {
                                true => with.rows == cell.rows,
                                false => with.columns == cell.columns,
                            };
                            if is_even {
                                let gone = table.rows[*row_of].cells.remove(*other);
                                let cell = &mut table.rows[row].cells[place];
                                match is_right {
                                    true => cell.columns += gone.columns,
                                    false => cell.rows += gone.rows,
                                }
                                cell.blocks.extend(gone.blocks);
                            }
                        }
                        5 => {
                            let places = layout(table).unwrap();
                            let cell = &mut table.rows[row].cells[place];
                            let (columns, rows) = (cell.columns, cell.rows);
                            (cell.columns, cell.rows) = (1, 1);
                            for (below, new) in
                                table.rows.iter_mut().enumerate().skip(row).take(rows)
                            {
                                let at =
                                    starts_of(&places, below, column) + usize::from(below == row);
                                let count = columns - usize::from(below == row);
                                let cells = (0..count).map(|_| new_cell(""));
                                new.cells.splice(at..at, cells);
                            }
                        }
                        6 => {
                            let fills = [None, Some(Paint::None), Some(Paint::Rgb(0xff00ff))];
                            table.rows[row].cells[place].fill = fills[random(3)];
                        }
                        _ => {
                            let blocks = &mut table.rows[row].cells[place].blocks;
                            let word = ["", "x & y", "words"][random(3)];
                            blocks.insert(random(blocks.len() + 1), plain(word));
                            blocks.truncate(4);
                        }
                    }
                }
            });
            file = new.unwrap_or_else(|error| panic!("step {step}: {error:?}"));
        }
        assert!(body(&file).matches("w:name=\"m\"").count() <= 1);
    }
}

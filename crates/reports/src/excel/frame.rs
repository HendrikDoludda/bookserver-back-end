//! What a sheet's XML says around its cells: how wide its columns are, and which cells are merged.

use std::collections::HashSet;

use super::{
    address::{Area, MAX_COLUMN, MAX_ROW},
    model::{MergeChange, SheetLine, SizeChange},
    source::is_true,
};
use crate::office::{
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

/// Excel's own limits, in characters and in points.
const MAX_WIDTH: f64 = 255.0;
const MAX_HEIGHT: f64 = 409.5;

/// Each of these rows is written, empty ones too.
const MAX_SIZED_ROWS: u32 = 10_000;

/// Each is compared with every area merged already.
const MAX_MERGES: usize = 1_000;

/// What a column has in a file that names no width.
const USUAL_WIDTH: f64 = 9.140625;

/// The order Excel wants a sheet's parts in; it calls a file with another one damaged.
const SHEET_PARTS: [&str; 38] = [
    "sheetPr",
    "dimension",
    "sheetViews",
    "sheetFormatPr",
    "cols",
    "sheetData",
    "sheetCalcPr",
    "sheetProtection",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// Where one more element `name` goes: after those the sheet has.
pub fn end_of(tree: &Tree, name: &str) -> usize {
    let place = |name: &str| SHEET_PARTS.iter().position(|part| *part == name);
    let mut children = tree.root.children.iter().rev();
    let before = children.find(|child| {
        let own = place(tree.name(child));
        own.is_some() && own <= place(name)
    });
    before.map_or(tree.root.inner.start, |before| before.range.end)
}

/// The sheet `xml` with `part` as its only element `name`, or without one.
fn with_part(xml: &str, name: &str, part: &str) -> Result<String, OfficeError> {
    let tree = Tree::parse(xml)?;
    let range = match tree.child(&tree.root, name) {
        Some(element) => element.range.clone(),
        None => {
            let at = end_of(&tree, name);
            at..at
        }
    };
    Ok(format!(
        "{}{part}{}",
        &xml[..range.start],
        &xml[range.end..]
    ))
}

/// Refuses what Excel's sheets can't have, and two sizes for one row or column.
pub fn check_sizes(sizes: &[SizeChange]) -> Result<(), OfficeError> {
    for (line, most, largest) in [
        (SheetLine::Rows, MAX_ROW, MAX_HEIGHT),
        (SheetLine::Columns, MAX_COLUMN, MAX_WIDTH),
    ] {
        let mut sizes: Vec<_> = sizes.iter().filter(|size| size.line == line).collect();
        sizes.sort_by_key(|size| size.first);
        let mut count = 0;
        let mut free = 1;
        for change in sizes {
            let fits = change.size.is_none_or(|size| size > 0.0 && size <= largest);
            if change.first < free || change.last < change.first || change.last > most || !fits {
                return Err(OfficeError::Misfit);
            }
            free = change.last + 1;
            count += free - change.first;
        }
        if line == SheetLine::Rows && count > MAX_SIZED_ROWS {
            return Err(OfficeError::Misfit);
        }
    }
    Ok(())
}

pub fn default_width(tree: &Tree) -> f64 {
    let format = tree.child(&tree.root, "sheetFormatPr");
    let width = format.and_then(|format| tree.attribute(format, "defaultColWidth"));
    width
        .and_then(|width| width.parse().ok())
        .unwrap_or(USUAL_WIDTH)
}

fn columns_of<'t>(tree: &'t Tree) -> Vec<(u32, u32, &'t Element)> {
    let list = tree.child(&tree.root, "cols");
    let columns = list.iter().flat_map(|list| tree.children(list, "col"));
    let mut columns: Vec<_> = columns
        .filter_map(|column| {
            let number = |name| tree.attribute(column, name)?.parse::<u32>().ok();
            Some((number("min")?.max(1), number("max")?, column))
        })
        .filter(|(first, last, _)| first <= last)
        .collect();
    columns.sort_by_key(|(first, _, _)| *first);
    columns
}

/// The width of every column a sheet can have, and whether it is hidden.
pub fn widths(tree: &Tree) -> Vec<(f64, bool)> {
    let default = default_width(tree);
    let mut widths = vec![(default, false); MAX_COLUMN as usize];
    for (first, last, column) in columns_of(tree) {
        let width = tree.attribute(column, "width");
        let width = width.and_then(|width| width.parse().ok());
        let own = (
            width.unwrap_or(default),
            is_true(tree.attribute(column, "hidden")),
        );
        for column in first..=last.min(MAX_COLUMN) {
            widths[column as usize - 1] = own;
        }
    }
    widths
}

/// The sheet with the columns among `sizes` changed; what else the file says of them stays.
pub fn with_widths(xml: String, sizes: &[SizeChange]) -> Result<String, OfficeError> {
    let sizes: Vec<_> = sizes
        .iter()
        .filter(|size| size.line == SheetLine::Columns)
        .collect();
    if sizes.is_empty() {
        return Ok(xml);
    }
    let tree = Tree::parse(&xml)?;
    let default = default_width(&tree);
    let mut columns: Vec<(u32, u32, String)> = columns_of(&tree)
        .into_iter()
        .map(|(first, last, column)| (first, last, tree.start_tag(column).to_string()))
        .collect();
    for SizeChange {
        first, last, size, ..
    } in sizes
    {
        let (first, last) = (*first, *last);
        let mut new = Vec::with_capacity(columns.len() + 2);
        // The first of the columns to size that no entry has named yet.
        let mut free = first;
        let unnamed = |from: u32, to: u32, new: &mut Vec<(u32, u32, String)>| {
            if let Some(width) = size.filter(|_| from <= to) {
                new.push((
                    from,
                    to,
                    format!("<col width=\"{width}\" customWidth=\"1\"/>"),
                ));
            }
        };
        for (from, to, tag) in columns {
            if to < first || from > last {
                new.push((from, to, tag));
                continue;
            }
            if from < first {
                new.push((from, first - 1, tag.clone()));
            }
            if to > last {
                new.push((last + 1, to, tag.clone()));
            }
            let (from, to) = (from.max(first), to.min(last));
            unnamed(free, from - 1, &mut new);
            free = free.max(to + 1);
            if let Some(tag) = sized(&tag, *size, default)? {
                new.push((from, to, tag));
            }
        }
        unnamed(free, last, &mut new);
        new.sort_by_key(|(first, _, _)| *first);
        columns = new;
    }
    let mut part = String::new();
    for (first, last, tag) in &columns {
        let tag = with_attribute(tag, "min", Some(&first.to_string()))?;
        let tag = with_attribute(&tag, "max", Some(&last.to_string()))?;
        part += tag.trim_end_matches('>').trim_end_matches('/');
        part += "/>";
    }
    if !part.is_empty() {
        part = format!("<cols>{part}</cols>");
    }
    with_part(&xml, "cols", &part)
}

/// The columns `tag` in another size; `None` when nothing is left to say of them.
fn sized(tag: &str, size: Option<f64>, default: f64) -> Result<Option<String>, OfficeError> {
    let tag = with_attribute(tag, "bestFit", None)?;
    if let Some(size) = size {
        let tag = with_attribute(&tag, "width", Some(&size.to_string()))?;
        return with_attribute(&tag, "customWidth", Some("1")).map(Some);
    }
    let tag = with_attribute(&tag, "customWidth", None)?;
    let says_more = ["style", "hidden", "outlineLevel", "collapsed"];
    let says_more = says_more
        .iter()
        .any(|name| tag.contains(&format!(" {name}=")));
    if !says_more {
        return Ok(None);
    }
    // Without a width at all, Excel hides them.
    with_attribute(&tag, "width", Some(&default.to_string())).map(Some)
}

/// The areas merged once `changes` are made to those in `old`, and which of them are new. None may
/// touch one in `blocked`.
pub fn merged_after(
    old: &[Area],
    changes: &[MergeChange],
    blocked: &[Area],
) -> Result<(Vec<Area>, Vec<Area>), OfficeError> {
    let area = |name: &String| Area::parse(name).ok_or(OfficeError::Misfit);
    let merges = changes.iter().flat_map(|change| &change.merge);
    let merges: Vec<Area> = merges.map(area).collect::<Result<_, _>>()?;
    let splits = changes.iter().flat_map(|change| &change.split);
    let splits: Vec<Area> = splits.map(area).collect::<Result<_, _>>()?;
    if merges.len() > MAX_MERGES || splits.len() > MAX_MERGES {
        return Err(OfficeError::Misfit);
    }
    if splits.iter().any(|split| !old.contains(split)) {
        return Err(OfficeError::Misfit);
    }
    let split: HashSet<Area> = splits.into_iter().collect();
    let left = old.iter().filter(|area| !split.contains(area));
    let mut merged: Vec<Area> = left.copied().collect();
    let mut new: Vec<Area> = Vec::new();
    for area in merges {
        if merged.contains(&area) {
            continue;
        }
        let is_refused = area.first == area.last
            || blocked.iter().any(|blocked| blocked.meets(&area))
            || new.iter().any(|other| other.meets(&area))
            || merged
                .iter()
                .any(|other| other.meets(&area) && !area.holds(other));
        if is_refused {
            return Err(OfficeError::Misfit);
        }
        merged.retain(|other| !area.holds(other));
        new.push(area);
    }
    merged.extend(&new);
    Ok((merged, new))
}

/// The sheet with these areas merged, and no others.
pub fn with_merged(xml: &str, areas: &[Area]) -> Result<String, OfficeError> {
    let list: String = areas
        .iter()
        .map(|area| format!("<mergeCell ref=\"{area}\"/>"))
        .collect();
    let part = match areas.len() {
        0 => String::new(),
        count => format!("<mergeCells count=\"{count}\">{list}</mergeCells>"),
    };
    with_part(xml, "mergeCells", &part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::test_files::sheet_xml;

    fn columns(first: u32, last: u32, size: Option<f64>) -> SizeChange {
        SizeChange {
            sheet: 0,
            line: SheetLine::Columns,
            first,
            last,
            size,
        }
    }

    fn cols(before: &str, sizes: &[SizeChange]) -> String {
        let xml = with_widths(sheet_xml(before, "", ""), sizes).unwrap();
        let start = xml.find("<cols>");
        start.map_or(String::new(), |start| {
            let end = xml.find("</cols>").unwrap();
            xml[start + 6..end].to_string()
        })
    }

    #[test]
    fn a_column_is_taken_out_of_its_range_and_keeps_what_else_it_says() {
        let range = "<cols><col min=\"2\" max=\"6\" width=\"9\" style=\"3\"/></cols>";
        assert_eq!(
            cols(range, &[columns(3, 3, Some(20.5))]),
            "<col min=\"2\" max=\"2\" width=\"9\" style=\"3\"/>\
             <col min=\"3\" max=\"3\" width=\"20.5\" style=\"3\" customWidth=\"1\"/>\
             <col min=\"4\" max=\"6\" width=\"9\" style=\"3\"/>"
        );
        assert_eq!(
            cols(range, &[columns(5, 8, Some(1.0)), columns(1, 2, Some(2.0))]),
            "<col width=\"2\" customWidth=\"1\" min=\"1\" max=\"1\"/>\
             <col min=\"2\" max=\"2\" width=\"2\" style=\"3\" customWidth=\"1\"/>\
             <col min=\"3\" max=\"4\" width=\"9\" style=\"3\"/>\
             <col min=\"5\" max=\"6\" width=\"1\" style=\"3\" customWidth=\"1\"/>\
             <col width=\"1\" customWidth=\"1\" min=\"7\" max=\"8\"/>"
        );
        let hidden = "<cols><col min=\"2\" max=\"2\" width=\"0\" hidden=\"1\"></col></cols>";
        assert_eq!(
            cols(hidden, &[columns(2, 2, Some(5.0))]),
            "<col min=\"2\" max=\"2\" width=\"5\" hidden=\"1\" customWidth=\"1\"/>"
        );
    }

    #[test]
    fn the_gaps_between_ranges_are_filled() {
        let two = "<cols><col min=\"2\" max=\"2\" width=\"9\"/><col min=\"4\" max=\"4\" width=\"9\"/></cols>";
        let read = |size: SizeChange| {
            let xml = with_widths(sheet_xml(two, "", ""), &[size]).unwrap();
            let widths = widths(&Tree::parse(&xml).unwrap());
            let widths: Vec<f64> = widths.into_iter().map(|(width, _)| width).collect();
            widths[..6].to_vec()
        };
        assert_eq!(
            read(columns(1, 5, Some(3.0))),
            [3.0, 3.0, 3.0, 3.0, 3.0, USUAL_WIDTH]
        );
        assert_eq!(read(columns(1, 16_384, Some(3.0))), [3.0; 6]);
        assert_eq!(read(columns(1, 16_384, None)), [USUAL_WIDTH; 6]);
    }

    #[test]
    fn the_default_leaves_no_entry_but_for_one_that_says_more() {
        let own = "<sheetFormatPr defaultColWidth=\"12\"/><cols>\
            <col min=\"1\" max=\"1\" width=\"9\" customWidth=\"1\"/>\
            <col min=\"2\" max=\"2\" width=\"9\" style=\"3\" customWidth=\"1\"/></cols>";
        assert_eq!(
            cols(own, &[columns(1, 1, None), columns(2, 2, None)]),
            "<col min=\"2\" max=\"2\" width=\"12\" style=\"3\"/>"
        );
        let one = "<cols><col min=\"1\" max=\"1\" width=\"9\"/></cols>";
        assert_eq!(cols(one, &[columns(1, 3, None)]), "");
        assert_eq!(cols("", &[columns(1, 3, None)]), "");
    }

    #[test]
    fn a_new_part_stands_where_excel_wants_it() {
        let xml = sheet_xml(
            "<sheetViews/>",
            "",
            "<autoFilter/><phoneticPr/><conditionalFormatting/><pageMargins/>",
        );
        let xml = with_widths(xml, &[columns(1, 1, Some(4.0))]).unwrap();
        let area = Area::parse("A1:B2").unwrap();
        let xml = with_merged(&xml, &[area]).unwrap();
        let tree = Tree::parse(&xml).unwrap();
        let names: Vec<_> = tree.root.children.iter().map(|c| tree.name(c)).collect();
        assert_eq!(
            names,
            [
                "sheetViews",
                "cols",
                "sheetData",
                "autoFilter",
                "mergeCells",
                "phoneticPr",
                "conditionalFormatting",
                "pageMargins"
            ]
        );
        assert!(!with_merged(&xml, &[]).unwrap().contains("merge"));
    }

    #[test]
    fn sizes_a_sheet_cant_have_are_refused() {
        let rows = |first, last, size| SizeChange {
            line: SheetLine::Rows,
            ..columns(first, last, size)
        };
        for fit in [
            vec![columns(1, 16_384, Some(255.0)), rows(1, 1, Some(409.5))],
            vec![columns(1, 2, None), columns(3, 3, Some(0.5))],
            vec![rows(5, 10_004, Some(1.0))],
        ] {
            assert_eq!(check_sizes(&fit), Ok(()), "{fit:?}");
        }
        for unfit in [
            vec![columns(0, 1, None)],
            vec![columns(2, 1, None)],
            vec![columns(1, 16_385, None)],
            vec![rows(1, u32::MAX, None)],
            vec![rows(1, 10_001, None)],
            vec![columns(1, 1, Some(0.0))],
            vec![columns(1, 1, Some(-1.0))],
            vec![columns(1, 1, Some(255.5))],
            vec![columns(1, 1, Some(f64::NAN))],
            vec![rows(1, 1, Some(410.0))],
            vec![columns(1, 3, Some(2.0)), columns(3, 4, Some(5.0))],
        ] {
            assert_eq!(check_sizes(&unfit), Err(OfficeError::Misfit), "{unfit:?}");
        }
    }

    #[test]
    fn areas_are_merged_split_and_replaced_but_never_cut() {
        let areas = |names: &[&str]| -> Vec<Area> {
            names
                .iter()
                .map(|name| Area::parse(name).unwrap())
                .collect()
        };
        let old = areas(&["A1:B1", "D1:E2"]);
        let change = |merge: &[&str], split: &[&str]| {
            let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
            let change = MergeChange {
                sheet: 0,
                merge: names(merge),
                split: names(split),
            };
            merged_after(&old, &[change], &areas(&["H1:H9"]))
        };
        for (merge, split, merged, new) in [
            (
                &["A3:A4"][..],
                &["A1:B1"][..],
                &["D1:E2", "A3:A4"][..],
                &["A3:A4"][..],
            ),
            (&["A1:C3"], &[], &["D1:E2", "A1:C3"], &["A1:C3"]),
            (&["A1:B1"], &[], &["A1:B1", "D1:E2"], &[]),
            (&["B1:C1"], &["A1:B1"], &["D1:E2", "B1:C1"], &["B1:C1"]),
        ] {
            assert_eq!(
                change(merge, split),
                Ok((areas(merged), areas(new))),
                "{merge:?}"
            );
        }
        for (merge, split) in [
            (&["B1:C1"][..], &[][..]),
            (&["A5"], &[]),
            (&["A5:A6", "A6:A7"], &[]),
            (&["G2:H2"], &[]),
            (&["x"], &[]),
            (&[], &["A1:B2"]),
            (&[], &["F1:F2"]),
        ] {
            assert_eq!(change(merge, split), Err(OfficeError::Misfit), "{merge:?}");
        }
    }
}

//! Which formulas' results no longer hold once cells have changed. What can't be followed counts
//! as outdated: a missing result is recalculated, a wrong one believed.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::{
    address::{Area, Place},
    formula::Needs,
};

/// Formulas that need others further down take a round each; past this all the rest is outdated.
const MAX_ROUNDS: usize = 50;

/// A formula, and the cells it fills.
pub struct Node {
    pub sheet: usize,
    pub fills: Area,
    pub needs: Needs,
}

/// Cells of one sheet, by column.
#[derive(Debug, Default)]
pub struct Cells {
    columns: BTreeMap<u32, BTreeSet<u32>>,
    areas: Vec<Area>,
}

impl Cells {
    pub fn add(&mut self, area: Area) {
        match area.first == area.last {
            true => {
                let rows = self.columns.entry(area.first.column).or_default();
                rows.insert(area.first.row);
            }
            false => self.areas.push(area),
        }
    }

    pub fn contains(&self, place: Place) -> bool {
        let rows = self.columns.get(&place.column);
        rows.is_some_and(|rows| rows.contains(&place.row))
            || self.areas.iter().any(|area| area.contains(place))
    }

    pub fn meets(&self, area: &Area) -> bool {
        let rows = area.first.row..=area.last.row;
        self.columns
            .range(area.first.column..=area.last.column)
            .any(|(_, column)| column.range(rows.clone()).next().is_some())
            || self.areas.iter().any(|other| {
                other.first.row <= area.last.row
                    && area.first.row <= other.last.row
                    && other.first.column <= area.last.column
                    && area.first.column <= other.last.column
            })
    }
}

/// The cells, by sheet, whose results are outdated by a change of those in `changed`; `sheets` are
/// the names of all sheets.
pub fn outdated(
    sheets: &[String],
    nodes: &[Node],
    mut changed: HashMap<usize, Cells>,
) -> HashMap<usize, Cells> {
    let numbers: HashMap<String, usize> = sheets
        .iter()
        .enumerate()
        .map(|(number, name)| (name.to_lowercase(), number))
        .collect();
    let mut outdated: HashMap<usize, Cells> = HashMap::new();
    let mut open: Vec<&Node> = nodes.iter().collect();
    for round in 0.. {
        let before = open.len();
        open.retain(|node| {
            let mut areas = node.needs.areas.iter();
            let is_outdated = node.needs.unsure
                || round == MAX_ROUNDS
                || areas.any(|(sheet, area)| {
                    let sheet = match sheet {
                        Some(name) => numbers.get(&name.to_lowercase()),
                        None => Some(&node.sheet),
                    };
                    sheet.is_none_or(|sheet| {
                        changed.get(sheet).is_some_and(|cells| cells.meets(area))
                    })
                });
            if is_outdated {
                changed.entry(node.sheet).or_default().add(node.fills);
                outdated.entry(node.sheet).or_default().add(node.fills);
            }
            !is_outdated
        });
        if open.is_empty() || open.len() == before {
            break;
        }
    }
    outdated
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::formula::needs;

    /// The formulas outdated by a change of `cell`, each given as its cells and its text.
    fn after(cell: (usize, &str), formulas: &[(usize, &str, &str)]) -> Vec<String> {
        let nodes: Vec<Node> = formulas
            .iter()
            .map(|(sheet, fills, formula)| Node {
                sheet: *sheet,
                fills: Area::parse(fills).unwrap(),
                needs: needs(formula),
            })
            .collect();
        let mut changed = Cells::default();
        changed.add(Area::parse(cell.1).unwrap());
        let sheets = ["One".to_string(), "Zwei Ö".to_string()];
        let outdated = outdated(&sheets, &nodes, HashMap::from([(cell.0, changed)]));
        nodes
            .iter()
            .filter(|node| {
                let cells = outdated.get(&node.sheet);
                cells.is_some_and(|cells| cells.contains(node.fills.first))
            })
            .map(|node| format!("{}!{}", node.sheet, node.fills))
            .collect()
    }

    #[test]
    fn only_what_depends_on_the_change_is_outdated() {
        let formulas = [
            (0, "B1", "SUM(A1:A9)"),
            (0, "B2", "A10"),
            (0, "C1", "B1*2"),
            (1, "A1", "One!C1"),
            (1, "A2", "A9"),
            (0, "D1", "'zwei ö'!A1"),
            (0, "D2", "SUM(A:A)"),
        ];
        assert_eq!(
            after((0, "A5"), &formulas),
            ["0!B1", "0!C1", "1!A1", "0!D1", "0!D2"]
        );
        assert_eq!(after((1, "A9"), &formulas), ["1!A2"]);
        assert!(after((0, "Z9"), &formulas).is_empty());
    }

    #[test]
    fn what_cant_be_followed_is_outdated_with_what_needs_it() {
        let formulas = [
            (0, "B1", "Tax*2"),
            (0, "B2", "B1"),
            (0, "B3", "Gone!A1"),
            (0, "B4", "Z1"),
        ];
        assert_eq!(after((1, "A1"), &formulas), ["0!B1", "0!B2", "0!B3"]);
    }

    #[test]
    fn a_circle_ends_and_an_array_passes_its_cells_on() {
        assert_eq!(
            after((0, "A1"), &[(0, "B1", "C1+A1"), (0, "C1", "B1")]),
            ["0!B1", "0!C1"]
        );
        assert_eq!(
            after((0, "A1"), &[(0, "B1:B9", "A1:A9"), (0, "C1", "B7")]),
            ["0!B1:B9", "0!C1"]
        );
    }

    #[test]
    fn a_long_chain_written_backwards_is_outdated_as_a_whole() {
        let formulas: Vec<(String, String)> = (1..=5_000)
            .map(|row| (format!("A{row}"), format!("A{}", row + 1)))
            .collect();
        let formulas: Vec<_> = formulas
            .iter()
            .map(|(fills, needs)| (0, fills.as_str(), needs.as_str()))
            .collect();
        assert_eq!(after((0, "A5001"), &formulas).len(), 5_000);
    }
}

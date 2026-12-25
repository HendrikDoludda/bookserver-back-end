//! A report's lines in memory, and how an edit changes them: the one place that decides what
//! comes of two devices changing the same line.

use std::collections::{HashMap, HashSet};

use uuid::Uuid;

use crate::{api_models::LineEntry, report_models::Op};

/// A line as its row holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredLine {
    pub id: String,
    /// The line before it, deleted ones counted; `None` for the first.
    pub previous: Option<String>,
    pub text: String,
    /// Its last change.
    pub revision: i64,
    pub deleted: bool,
}

/// An edit names a line the report never had, or adds one it has.
#[derive(Debug, PartialEq, Eq)]
pub struct UnknownLine;

/// Rows that don't form one list from a first line to a last.
#[derive(Debug, PartialEq, Eq)]
pub struct BrokenOrder;

#[derive(Debug)]
struct Node {
    id: String,
    text: String,
    revision: i64,
    deleted: bool,
    previous: Option<usize>,
    next: Option<usize>,
    changed: bool,
}

/// A report's lines, deleted ones included, as a linked list over `nodes`.
#[derive(Debug, Default)]
pub struct Lines {
    nodes: Vec<Node>,
    by_id: HashMap<String, usize>,
    first: Option<usize>,
    /// The revisions the device sending the batch made itself: its own changes never clash.
    own: HashSet<i64>,
}

impl Lines {
    pub fn from_rows(rows: Vec<StoredLine>) -> Result<Self, BrokenOrder> {
        let by_id: HashMap<String, usize> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.id.clone(), index))
            .collect();
        let mut nodes = Vec::with_capacity(rows.len());
        for row in rows {
            let previous = match row.previous {
                Some(id) => Some(*by_id.get(&id).ok_or(BrokenOrder)?),
                None => None,
            };
            nodes.push(Node {
                id: row.id,
                text: row.text,
                revision: row.revision,
                deleted: row.deleted,
                previous,
                next: None,
                changed: false,
            });
        }
        let mut first = None;
        for index in 0..nodes.len() {
            let taken = match nodes[index].previous {
                Some(previous) => nodes[previous].next.replace(index),
                None => first.replace(index),
            };
            if taken.is_some() {
                return Err(BrokenOrder);
            }
        }
        let lines = Lines {
            nodes,
            by_id,
            first,
            own: HashSet::new(),
        };
        // Each line follows one other at most, so rows left out of the walk form a ring.
        if lines.walk().count() != lines.nodes.len() {
            return Err(BrokenOrder);
        }
        Ok(lines)
    }

    /// The device sending the batch made the change `revision`, in this batch or in one whose
    /// answer it never got.
    pub fn own(&mut self, revision: i64) {
        self.own.insert(revision);
    }

    /// Whether the line `id` is one of them, deleted or not.
    pub fn has(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    /// Applies `op`, made on the report as it was at `based_on`, as the change `revision`. Answers
    /// what came of it for the log; `None` when nothing did. A text is never lost: when the line
    /// changed in the meantime, both stay.
    pub fn apply(
        &mut self,
        op: Op,
        based_on: i64,
        revision: i64,
    ) -> Result<Option<Op>, UnknownLine> {
        let came_of_it = match op {
            Op::Insert { line, after, text } => {
                if self.by_id.contains_key(&line) {
                    return Err(UnknownLine);
                }
                let after = after.map(|id| self.find(&id)).transpose()?;
                self.insert(line, after, text, revision)
            }
            Op::Edit { line, text } => {
                let index = self.find(&line)?;
                let clashes = self.changed_since(index, based_on);
                let node = &self.nodes[index];
                if node.deleted {
                    self.revive(index, text, revision)
                } else if clashes && node.text != text {
                    self.insert(Uuid::new_v4().to_string(), Some(index), text, revision)
                } else {
                    self.set_text(index, text, revision)
                }
            }
            Op::Delete { line } => {
                let index = self.find(&line)?;
                if self.nodes[index].deleted || self.changed_since(index, based_on) {
                    return Ok(None);
                }
                self.delete(index, revision)
            }
        };
        self.own(revision);
        Ok(Some(came_of_it))
    }

    /// Makes `target`, what the report showed at an earlier revision, what it shows again, by
    /// changes numbered from `first` on; answers them for the log.
    pub fn restore(&mut self, target: Vec<LineEntry>, first: i64) -> Vec<Op> {
        let mut target: HashMap<String, String> = target
            .into_iter()
            .map(|line| (line.id, line.text))
            .collect();
        // A line never moves among the others, deleted ones counted, so `target` has them in this
        // order too.
        let order: Vec<usize> =
            std::iter::successors(self.first, |&index| self.nodes[index].next).collect();
        let mut ops = Vec::new();
        for index in order {
            let revision = first + ops.len() as i64;
            let node = &self.nodes[index];
            let op = match target.remove(&node.id) {
                Some(text) if node.deleted => self.revive(index, text, revision),
                Some(text) if node.text != text => self.set_text(index, text, revision),
                None if !node.deleted => self.delete(index, revision),
                _ => continue,
            };
            ops.push(op);
        }
        ops
    }

    /// Follows the log by one entry, its edits taken as they stand. Such lines are only shown, not
    /// edited or stored: a deleted one is forgotten, for the log to add it again elsewhere.
    pub fn follow(&mut self, op: Op) -> Result<(), UnknownLine> {
        match op {
            Op::Insert { line, after, text } => {
                if self.by_id.contains_key(&line) {
                    return Err(UnknownLine);
                }
                let after = after.map(|id| self.find(&id)).transpose()?;
                self.insert(line, after, text, 0);
            }
            Op::Edit { line, text } => {
                let index = self.find(&line)?;
                self.nodes[index].text = text;
            }
            Op::Delete { line } => {
                let index = self.find(&line)?;
                self.unlink(index);
            }
        }
        Ok(())
    }

    /// Forgets the lines deleted at `until` or before, for good; answers their ids. Only a device
    /// that last saw the report before then can still name one.
    pub fn forget_deleted(&mut self, until: i64) -> Vec<String> {
        let old: Vec<usize> = (0..self.nodes.len())
            .filter(|&index| {
                let node = &self.nodes[index];
                node.deleted && node.revision <= until && self.by_id.contains_key(&node.id)
            })
            .collect();
        old.into_iter()
            .map(|index| {
                self.unlink(index);
                self.nodes[index].id.clone()
            })
            .collect()
    }

    /// The lines the report shows, in order.
    pub fn shown(&self) -> Vec<LineEntry> {
        self.walk()
            .filter(|node| !node.deleted)
            .map(|node| LineEntry {
                id: node.id.clone(),
                text: node.text.clone(),
            })
            .collect()
    }

    /// How many lines the report shows, and the bytes of their text, a line break after each.
    pub fn size(&self) -> (usize, usize) {
        self.nodes
            .iter()
            .filter(|node| !node.deleted)
            .fold((0, 0), |(lines, bytes), node| {
                (lines + 1, bytes + node.text.len() + 1)
            })
    }

    /// The rows changed or added since [`Lines::from_rows`].
    pub fn changed_rows(&self) -> impl Iterator<Item = StoredLine> + '_ {
        self.nodes
            .iter()
            .filter(|node| node.changed && self.by_id.contains_key(&node.id))
            .map(|node| StoredLine {
                id: node.id.clone(),
                previous: node.previous.map(|index| self.nodes[index].id.clone()),
                text: node.text.clone(),
                revision: node.revision,
                deleted: node.deleted,
            })
    }

    fn find(&self, id: &str) -> Result<usize, UnknownLine> {
        self.by_id.get(id).copied().ok_or(UnknownLine)
    }

    fn changed_since(&self, index: usize, based_on: i64) -> bool {
        let revision = self.nodes[index].revision;
        revision > based_on && !self.own.contains(&revision)
    }

    /// The nearest line shown at `from` or above it.
    fn shown_from(&self, from: Option<usize>) -> Option<usize> {
        let mut at = from;
        while let Some(index) = at {
            if !self.nodes[index].deleted {
                break;
            }
            at = self.nodes[index].previous;
        }
        at
    }

    fn unlink(&mut self, index: usize) {
        let Node { previous, next, .. } = self.nodes[index];
        match previous {
            Some(above) => self.nodes[above].next = next,
            None => self.first = next,
        }
        if let Some(below) = next {
            self.nodes[below].previous = previous;
            self.nodes[below].changed = true;
        }
        self.by_id.remove(&self.nodes[index].id);
    }

    fn set_text(&mut self, index: usize, text: String, revision: i64) -> Op {
        let node = &mut self.nodes[index];
        node.text = text.clone();
        node.revision = revision;
        node.changed = true;
        Op::Edit {
            line: node.id.clone(),
            text,
        }
    }

    fn delete(&mut self, index: usize, revision: i64) -> Op {
        let node = &mut self.nodes[index];
        node.deleted = true;
        node.text = String::new();
        node.revision = revision;
        node.changed = true;
        Op::Delete {
            line: node.id.clone(),
        }
    }

    /// Shows the deleted line `index` again, with `text`. To the devices, which forgot it, it is
    /// a new line.
    fn revive(&mut self, index: usize, text: String, revision: i64) -> Op {
        self.set_text(index, text.clone(), revision);
        self.nodes[index].deleted = false;
        let above = self.shown_from(self.nodes[index].previous);
        Op::Insert {
            line: self.nodes[index].id.clone(),
            after: above.map(|above| self.nodes[above].id.clone()),
            text,
        }
    }

    fn insert(&mut self, id: String, after: Option<usize>, text: String, revision: i64) -> Op {
        let index = self.nodes.len();
        let next = match after {
            Some(above) => self.nodes[above].next.replace(index),
            None => self.first.replace(index),
        };
        if let Some(below) = next {
            self.nodes[below].previous = Some(index);
            self.nodes[below].changed = true;
        }
        self.by_id.insert(id.clone(), index);
        self.nodes.push(Node {
            id: id.clone(),
            text: text.clone(),
            revision,
            deleted: false,
            previous: after,
            next,
            changed: true,
        });
        let above = self.shown_from(after);
        Op::Insert {
            line: id,
            after: above.map(|above| self.nodes[above].id.clone()),
            text,
        }
    }

    fn walk(&self) -> impl Iterator<Item = &Node> {
        std::iter::successors(self.first, |&index| self.nodes[index].next)
            .map(|index| &self.nodes[index])
    }
}

#[cfg(test)]
impl Lines {
    /// These lines as the next batch reads them from their rows.
    pub fn reloaded(&self) -> Lines {
        let rows = self.nodes.iter().map(|node| StoredLine {
            id: node.id.clone(),
            previous: node.previous.map(|index| self.nodes[index].id.clone()),
            text: node.text.clone(),
            revision: node.revision,
            deleted: node.deleted,
        });
        Lines::from_rows(rows.collect()).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{delete, edit, insert, replay};

    /// The lines `a`, `b` and `c`, made by the edits 1 to 3, each its own text.
    fn abc() -> Lines {
        let mut lines = Lines::default();
        for (revision, (line, after)) in [("a", None), ("b", Some("a")), ("c", Some("b"))]
            .into_iter()
            .enumerate()
        {
            lines
                .apply(insert(line, after, line), 0, revision as i64 + 1)
                .unwrap();
        }
        reloaded(&lines)
    }

    fn reloaded(lines: &Lines) -> Lines {
        lines.reloaded()
    }

    fn texts(lines: &Lines) -> Vec<String> {
        lines.shown().into_iter().map(|line| line.text).collect()
    }

    #[test]
    fn an_insert_goes_directly_below_the_line_it_names_or_first() {
        let mut lines = abc();
        lines.apply(insert("x", Some("a"), "x"), 3, 4).unwrap();
        lines.apply(insert("y", None, "y"), 3, 5).unwrap();
        lines.apply(insert("z", Some("c"), "z"), 3, 6).unwrap();
        assert_eq!(texts(&lines), ["y", "a", "x", "b", "c", "z"]);
        assert_eq!(texts(&reloaded(&lines)), ["y", "a", "x", "b", "c", "z"]);
    }

    #[test]
    fn an_edit_and_a_delete_of_a_line_unchanged_since_do_what_they_say() {
        let mut lines = abc();
        assert_eq!(lines.apply(edit("b", "B"), 3, 4), Ok(Some(edit("b", "B"))));
        assert_eq!(lines.apply(delete("a"), 3, 5), Ok(Some(delete("a"))));
        assert_eq!(texts(&lines), ["B", "c"]);
    }

    #[test]
    fn a_line_changed_since_keeps_its_text_and_the_edit_becomes_a_line_below_it() {
        let mut lines = abc();
        lines.apply(edit("b", "from the phone"), 3, 4).unwrap();
        let mut lines = reloaded(&lines);

        let op = lines.apply(edit("b", "from the Mac"), 3, 5).unwrap();

        assert_eq!(texts(&lines), ["a", "from the phone", "from the Mac", "c"]);
        let Some(Op::Insert { line, after, text }) = op else {
            panic!("not an insert: {op:?}");
        };
        assert_ne!(line, "b");
        assert_eq!(after.as_deref(), Some("b"));
        assert_eq!(text, "from the Mac");
    }

    #[test]
    fn the_same_text_from_two_devices_is_one_line() {
        let mut lines = abc();
        lines.apply(edit("b", "same"), 3, 4).unwrap();
        let mut lines = reloaded(&lines);
        lines.apply(edit("b", "same"), 3, 5).unwrap();
        assert_eq!(texts(&lines), ["a", "same", "c"]);
    }

    #[test]
    fn a_devices_own_changes_never_clash() {
        let mut lines = abc();
        lines.apply(insert("x", Some("c"), "x"), 3, 4).unwrap();
        lines.apply(edit("x", "xx"), 3, 5).unwrap();
        lines.apply(edit("x", "xxx"), 3, 6).unwrap();
        assert_eq!(texts(&lines), ["a", "b", "c", "xxx"]);

        // Revision 6 came in a batch whose answer the device never got.
        let mut lines = reloaded(&lines);
        lines.own(6);
        lines.apply(edit("x", "done"), 3, 7).unwrap();
        assert_eq!(texts(&lines), ["a", "b", "c", "done"]);
    }

    #[test]
    fn a_line_deleted_since_comes_back_with_the_edits_text() {
        let mut lines = abc();
        lines.apply(delete("a"), 3, 4).unwrap();
        lines.apply(delete("b"), 3, 5).unwrap();
        let mut lines = reloaded(&lines);

        // `a`, above it, is deleted, so the devices are told it is the first.
        assert_eq!(
            lines.apply(edit("b", "still here"), 3, 6),
            Ok(Some(insert("b", None, "still here")))
        );
        assert_eq!(texts(&lines), ["still here", "c"]);
    }

    #[test]
    fn a_line_changed_since_is_not_deleted_and_a_deleted_one_not_again() {
        let mut lines = abc();
        lines.apply(edit("b", "changed"), 3, 4).unwrap();
        lines.apply(delete("c"), 3, 5).unwrap();
        let mut lines = reloaded(&lines);
        assert_eq!(lines.apply(delete("b"), 3, 6), Ok(None));
        assert_eq!(lines.apply(delete("c"), 3, 6), Ok(None));
        assert_eq!(texts(&lines), ["a", "changed"]);
        assert_eq!(lines.changed_rows().count(), 0);
    }

    #[test]
    fn an_insert_below_a_deleted_line_takes_its_place_and_names_the_line_shown_above() {
        let mut lines = abc();
        lines.apply(delete("b"), 3, 4).unwrap();
        let mut lines = reloaded(&lines);
        assert_eq!(
            lines.apply(insert("x", Some("b"), "x"), 3, 5),
            Ok(Some(insert("x", Some("a"), "x")))
        );
        assert_eq!(texts(&lines), ["a", "x", "c"]);
    }

    #[test]
    fn an_edit_of_a_line_the_report_never_had_is_refused() {
        let mut lines = abc();
        for op in [
            edit("nope", "x"),
            delete("nope"),
            insert("x", Some("nope"), "x"),
            insert("a", None, "taken"),
        ] {
            assert_eq!(lines.apply(op.clone(), 3, 4), Err(UnknownLine), "{op:?}");
        }
        assert_eq!(texts(&lines), ["a", "b", "c"]);
    }

    #[test]
    fn the_size_counts_the_lines_shown_and_their_bytes_with_a_break_each() {
        let mut lines = abc();
        lines.apply(edit("a", "é"), 3, 4).unwrap();
        lines.apply(delete("b"), 3, 5).unwrap();
        assert_eq!(lines.size(), (2, 5));
    }

    #[test]
    fn restoring_changes_only_what_differs() {
        let mut lines = abc();
        let then = lines.shown();
        lines.apply(edit("a", "A"), 3, 4).unwrap();
        lines.apply(delete("b"), 3, 5).unwrap();
        lines.apply(insert("x", Some("c"), "x"), 3, 6).unwrap();
        assert_eq!(
            lines.restore(then.clone(), 7),
            [edit("a", "a"), insert("b", Some("a"), "b"), delete("x")]
        );
        assert_eq!(lines.shown(), then);
        assert_eq!(lines.restore(then, 10), []);
    }

    #[test]
    fn a_line_long_deleted_is_forgotten_and_the_others_keep_their_order() {
        let mut lines = abc();
        lines.apply(delete("a"), 3, 4).unwrap();
        lines.apply(delete("b"), 3, 5).unwrap();
        let mut lines = reloaded(&lines);
        assert_eq!(lines.forget_deleted(4), ["a"]);
        let changed: Vec<StoredLine> = lines.changed_rows().collect();
        assert_eq!(changed.len(), 1);
        assert_eq!((changed[0].id.as_str(), &changed[0].previous), ("b", &None));
        assert_eq!(lines.apply(edit("a", "x"), 3, 6), Err(UnknownLine));
        lines.apply(edit("b", "back"), 3, 6).unwrap();
        assert_eq!(texts(&lines), ["back", "c"]);
        assert!(lines.forget_deleted(9).is_empty());
    }

    #[test]
    fn rows_that_form_no_list_are_refused() {
        let row = |id: &str, previous: Option<&str>| StoredLine {
            id: id.to_string(),
            previous: previous.map(str::to_string),
            text: String::new(),
            revision: 1,
            deleted: false,
        };
        for rows in [
            vec![row("a", Some("gone"))],
            vec![row("a", None), row("b", None)],
            vec![row("a", None), row("b", Some("a")), row("c", Some("a"))],
            vec![row("a", None), row("b", Some("c")), row("c", Some("b"))],
        ] {
            assert_eq!(Lines::from_rows(rows).unwrap_err(), BrokenOrder);
        }
    }

    #[test]
    fn replaying_the_log_gives_the_lines_whatever_the_edits_were() {
        // A small fixed generator, so a failure repeats.
        let mut seed = 7_u64;
        let mut pick = move |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let mut lines = Lines::default();
        let mut log = Vec::new();
        let mut revision = 0;
        for round in 0..3_000 {
            if round % 7 == 0 {
                lines = reloaded(&lines);
            }
            let known: Vec<String> = lines.nodes.iter().map(|node| node.id.clone()).collect();
            let any = |at: usize| known[at].as_str();
            let text = format!("text {round}");
            let op = match pick(3) {
                _ if known.is_empty() => insert("first", None, &text),
                0 => {
                    let at = pick(known.len() + 1);
                    let after = (at < known.len()).then(|| any(at));
                    insert(&format!("line {round}"), after, &text)
                }
                1 => edit(any(pick(known.len())), &text),
                _ => delete(any(pick(known.len()))),
            };
            let based_on = revision - pick(20) as i64;
            if let Some(op) = lines.apply(op, based_on, revision + 1).unwrap() {
                revision += 1;
                log.push(op);
            }
        }
        assert!(log.len() > 1_000);
        assert_eq!(replay(&log), lines.shown());
        assert_eq!(reloaded(&lines).shown(), lines.shown());

        for _ in 0..40 {
            let at = pick(log.len() + 1);
            let mut then = Lines::default();
            for op in &log[..at] {
                then.follow(op.clone()).unwrap();
            }
            assert_eq!(then.shown(), replay(&log[..at]), "at {at}");
            let ops = lines.restore(then.shown(), log.len() as i64 + 1);
            assert_eq!(lines.shown(), then.shown(), "restored to {at}");
            log.extend(ops);
            assert_eq!(replay(&log), lines.shown());
            assert_eq!(reloaded(&lines).shown(), lines.shown());
        }
    }
}

//! A report as the bytes of a text file: reading them into lines, writing lines as them, and what
//! a change made to the file from outside means for the report's lines.

use std::time::{Duration, Instant};

use similar::{capture_diff_slices_deadline, Algorithm, DiffOp};
use uuid::Uuid;

use crate::{
    api_models::LineEntry,
    lines::{Lines, UnknownLine},
    report_models::{LogEntry, Op, TextForm},
    routes::reports::{MAX_BYTES, MAX_LINES, MAX_LINE_CHARS},
};
use bookserver_core::data_models::scan_model::ScanProblem;

const BOM: &str = "\u{feff}";

/// The most bytes a file of a report can have: its text at its most, every line break of two
/// bytes, and a byte order mark.
pub const MAX_FILE_BYTES: u64 = (MAX_BYTES + MAX_LINES + BOM.len()) as u64;

/// How long the lines of two texts are compared: past it the rest counts as one change, which is
/// right too, only longer.
const DIFF_LIMIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub lines: Vec<String>,
    pub form: TextForm,
}

impl Text {
    /// The text in `bytes`; `TextUnreadable` unless they are UTF-8 without a zero byte,
    /// `TextTooLarge` past what a report may hold.
    pub fn read(bytes: &[u8]) -> Result<Text, ScanProblem> {
        let text = std::str::from_utf8(bytes).map_err(|_| ScanProblem::TextUnreadable)?;
        if text.contains('\0') {
            return Err(ScanProblem::TextUnreadable);
        }
        let (bom, text) = match text.strip_prefix(BOM) {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let crlf = text.find('\n').is_some_and(|at| text[..at].ends_with('\r'));
        let unix = text.replace("\r\n", "\n").replace('\r', "\n");
        let final_break = unix.is_empty() || unix.ends_with('\n');
        let lines: Vec<String> = match unix.strip_suffix('\n').unwrap_or(&unix) {
            "" if unix.is_empty() => Vec::new(),
            text => text.split('\n').map(str::to_string).collect(),
        };
        let size: usize = lines.iter().map(|line| line.len() + 1).sum();
        if lines.len() > MAX_LINES
            || size > MAX_BYTES
            || lines
                .iter()
                .any(|line| line.chars().take(MAX_LINE_CHARS + 1).count() > MAX_LINE_CHARS)
        {
            return Err(ScanProblem::TextTooLarge);
        }
        Ok(Text {
            lines,
            form: TextForm {
                crlf,
                final_break,
                bom,
            },
        })
    }

    /// Whether `lines` say the same.
    pub fn says(&self, lines: &[LineEntry]) -> bool {
        self.lines.len() == lines.len()
            && self
                .lines
                .iter()
                .zip(lines)
                .all(|(one, other)| *one == other.text)
    }
}

/// The bytes of a file that holds `lines`.
pub fn render(lines: &[LineEntry], form: TextForm) -> Vec<u8> {
    let line_break = if form.crlf { "\r\n" } else { "\n" };
    let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
    let mut text = String::new();
    if form.bom {
        text.push_str(BOM);
    }
    text.push_str(&texts.join(line_break));
    if form.final_break && !lines.is_empty() {
        text.push_str(line_break);
    }
    text.into_bytes()
}

/// What came of a change made to a report's file.
#[derive(Debug, PartialEq, Eq)]
pub struct Merged {
    /// For the log.
    pub entries: Vec<LogEntry>,
    /// The file's lines, each under the id the report has it by.
    pub held: Vec<LineEntry>,
}

/// Takes into `lines` what a change from outside made of the file, which held `base` and now holds
/// `file`: only the lines that differ, as edits made on the revision `based_on` and numbered after
/// `revision`. A line the report changed meanwhile stays, the file's below it.
pub fn merge(
    lines: &mut Lines,
    base: &[LineEntry],
    file: &[String],
    based_on: i64,
    revision: i64,
) -> Result<Merged, UnknownLine> {
    let mut merging = Merging {
        lines,
        based_on,
        revision,
        entries: Vec::new(),
        held: Vec::with_capacity(file.len()),
    };
    let old: Vec<&str> = base.iter().map(|line| line.text.as_str()).collect();
    let new: Vec<&str> = file.iter().map(String::as_str).collect();
    let deadline = Some(Instant::now() + DIFF_LIMIT);
    for step in capture_diff_slices_deadline(Algorithm::Myers, &old, &new, deadline) {
        match step {
            DiffOp::Equal { old_index, len, .. } => {
                merging
                    .held
                    .extend_from_slice(&base[old_index..old_index + len]);
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => merging.delete(&base[old_index..old_index + old_len])?,
            DiffOp::Insert {
                new_index, new_len, ..
            } => merging.insert(&file[new_index..new_index + new_len])?,
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let both = old_len.min(new_len);
                for (line, text) in base[old_index..old_index + both]
                    .iter()
                    .zip(&file[new_index..new_index + both])
                {
                    merging.edit(line, text)?;
                }
                merging.delete(&base[old_index + both..old_index + old_len])?;
                merging.insert(&file[new_index + both..new_index + new_len])?;
            }
        }
    }
    let Merging { entries, held, .. } = merging;
    Ok(Merged { entries, held })
}

struct Merging<'a> {
    lines: &'a mut Lines,
    based_on: i64,
    revision: i64,
    entries: Vec<LogEntry>,
    held: Vec<LineEntry>,
}

impl Merging<'_> {
    fn insert(&mut self, texts: &[String]) -> Result<(), UnknownLine> {
        for text in texts {
            // A line deleted long ago may be forgotten; the one above it does as well.
            let above = self.held.iter().rev().find(|line| self.lines.has(&line.id));
            let op = Op::Insert {
                line: Uuid::new_v4().to_string(),
                after: above.map(|line| line.id.clone()),
                text: text.clone(),
            };
            self.keep(op, text)?;
        }
        Ok(())
    }

    fn edit(&mut self, line: &LineEntry, text: &String) -> Result<(), UnknownLine> {
        if !self.lines.has(&line.id) {
            return self.insert(std::slice::from_ref(text));
        }
        let op = Op::Edit {
            line: line.id.clone(),
            text: text.clone(),
        };
        self.keep(op, text)
    }

    /// Applies `op`, which leaves `text` in the file, and holds the line it became.
    fn keep(&mut self, op: Op, text: &str) -> Result<(), UnknownLine> {
        if let Some(Op::Insert { line, .. } | Op::Edit { line, .. }) = self.apply(op)? {
            self.held.push(LineEntry {
                id: line,
                text: text.to_string(),
            });
        }
        Ok(())
    }

    fn delete(&mut self, gone: &[LineEntry]) -> Result<(), UnknownLine> {
        for line in gone {
            if self.lines.has(&line.id) {
                self.apply(Op::Delete {
                    line: line.id.clone(),
                })?;
            }
        }
        Ok(())
    }

    fn apply(&mut self, op: Op) -> Result<Option<Op>, UnknownLine> {
        let came_of_it = self.lines.apply(op, self.based_on, self.revision + 1)?;
        if let Some(op) = &came_of_it {
            self.revision += 1;
            self.entries.push(LogEntry {
                revision: self.revision,
                op: op.clone(),
            });
        }
        Ok(came_of_it)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(lines: &[(&str, &str)]) -> Vec<LineEntry> {
        lines
            .iter()
            .map(|(id, text)| LineEntry {
                id: id.to_string(),
                text: text.to_string(),
            })
            .collect()
    }

    fn texts(lines: &[LineEntry]) -> Vec<&str> {
        lines.iter().map(|line| line.text.as_str()).collect()
    }

    /// Lines `a`, `b`, … with `texts`, all of revision 0, as an imported file's are.
    fn imported(texts: &[&str]) -> (Lines, Vec<LineEntry>) {
        let mut lines = Lines::default();
        let mut above = None;
        for (id, text) in ('a'..).zip(texts) {
            let op = Op::Insert {
                line: id.to_string(),
                after: above.replace(id.to_string()),
                text: text.to_string(),
            };
            lines.apply(op, 0, 0).unwrap();
        }
        let shown = lines.shown();
        (lines, shown)
    }

    fn strings(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| text.to_string()).collect()
    }

    #[test]
    fn a_text_reads_and_writes_back_byte_for_byte() {
        for text in [
            "",
            "\n",
            "a",
            "a\n",
            "a\n\n",
            "\na",
            "a\r\nb\r\n",
            "a\r\nb",
            "\u{feff}# Ä\nb\n",
            "  a\t\n\n\nb ",
        ] {
            let read = Text::read(text.as_bytes()).unwrap();
            let lines: Vec<LineEntry> = read
                .lines
                .iter()
                .map(|text| LineEntry {
                    id: String::new(),
                    text: text.clone(),
                })
                .collect();
            assert_eq!(render(&lines, read.form), text.as_bytes(), "{text:?}");
        }
        assert_eq!(Text::read(b"a\rb\r\nc").unwrap().lines, ["a", "b", "c"]);
        assert_eq!(Text::read("\u{feff}# A".as_bytes()).unwrap().lines, ["# A"]);
    }

    #[test]
    fn what_is_no_text_or_too_much_of_it_is_refused() {
        let line = "ä".repeat(MAX_LINE_CHARS);
        assert!(Text::read(line.as_bytes()).is_ok());
        for (bytes, problem) in [
            (vec![b'a', 0xff], ScanProblem::TextUnreadable),
            (vec![b'a', 0, b'b'], ScanProblem::TextUnreadable),
            (format!("{line}ä").into_bytes(), ScanProblem::TextTooLarge),
            (
                "\n".repeat(MAX_LINES + 1).into_bytes(),
                ScanProblem::TextTooLarge,
            ),
            (
                format!("{}\n", "a".repeat(9_999)).repeat(210).into_bytes(),
                ScanProblem::TextTooLarge,
            ),
        ] {
            assert_eq!(Text::read(&bytes), Err(problem));
        }
        assert!(Text::read("\n".repeat(MAX_LINES).as_bytes()).is_ok());
    }

    #[test]
    fn only_the_lines_changed_outside_are_edited() {
        let (mut lines, base) = imported(&["one", "two", "three", "four"]);
        let file = strings(&["zero", "one", "TWO", "four", "five"]);
        let merged = merge(&mut lines, &base, &file, 0, 0).unwrap();
        assert_eq!(
            texts(&lines.shown()),
            ["zero", "one", "TWO", "four", "five"]
        );
        assert_eq!(merged.held, lines.shown());
        assert_eq!(merged.entries.len(), 4, "{:?}", merged.entries);
        let revisions: Vec<i64> = merged.entries.iter().map(|entry| entry.revision).collect();
        assert_eq!(revisions, [1, 2, 3, 4]);
        assert_eq!(
            lines.shown()[2].id,
            "b",
            "an edited line stays the same line"
        );
    }

    #[test]
    fn a_line_changed_on_both_sides_is_kept_twice_and_one_deleted_outside_stays_if_changed() {
        let (mut lines, base) = imported(&["one", "two", "three"]);
        for (revision, (line, text)) in [("a", "one, app"), ("c", "three, app")]
            .into_iter()
            .enumerate()
        {
            let op = Op::Edit {
                line: line.to_string(),
                text: text.to_string(),
            };
            lines.apply(op, 0, revision as i64 + 1).unwrap();
        }
        // As after reading them back: the app's changes aren't the file's own.
        let mut lines = lines.reloaded();
        let file = strings(&["one, file", "two"]);
        let merged = merge(&mut lines, &base, &file, 0, 2).unwrap();
        assert_eq!(
            texts(&lines.shown()),
            ["one, app", "one, file", "two", "three, app"]
        );
        assert_eq!(texts(&merged.held), ["one, file", "two"]);
        assert_ne!(merged.held[0].id, "a");
    }

    #[test]
    fn a_line_the_report_forgot_is_no_obstacle() {
        let mut lines = Lines::default();
        let base = entries(&[("x", "gone"), ("y", "gone too")]);
        let file = strings(&["gone, changed", "new"]);
        merge(&mut lines, &base, &file, 0, 5).unwrap();
        assert_eq!(texts(&lines.shown()), ["gone, changed", "new"]);
    }

    #[test]
    fn two_long_texts_with_nothing_in_common_merge_quickly() {
        let long =
            |tag: &str| -> Vec<String> { (0..MAX_LINES).map(|n| format!("{tag} {n}")).collect() };
        let old = long("old");
        let old: Vec<&str> = old.iter().map(String::as_str).collect();
        let mut lines = Lines::default();
        let mut base = Vec::new();
        for (n, text) in old.iter().enumerate() {
            let line = LineEntry {
                id: n.to_string(),
                text: text.to_string(),
            };
            let op = Op::Insert {
                line: line.id.clone(),
                after: n.checked_sub(1).map(|above| above.to_string()),
                text: line.text.clone(),
            };
            lines.apply(op, 0, 0).unwrap();
            base.push(line);
        }
        let started = Instant::now();
        let file = long("new");
        merge(&mut lines, &base, &file, 0, 0).unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(texts(&lines.shown()), file);
    }
}

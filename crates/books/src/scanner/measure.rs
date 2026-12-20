//! What a scan measures as it runs: how long each step took over the whole scan, the bytes it
//! hashed and its slowest books.

use std::{
    cell::{Cell, RefCell},
    path::Path,
    time::{Duration, Instant},
};

use crate::data_models::book_models::BookFormat;
use bookserver_core::data_models::scan_model::{self, ScanMeasures, SlowBook};

/// One scan's measures, summed as it goes. Cells, as every step of a scan runs on its one thread
/// and adds to them through a shared reference.
#[derive(Debug, Default)]
pub(crate) struct Measure {
    pub walk: Cell<Duration>,
    pub hash: Cell<Duration>,
    pub details: Cell<Duration>,
    pub store: Cell<Duration>,
    bytes_hashed: Cell<u64>,
    /// The size of the book read now, once its file or its row told it.
    size: Cell<Option<u64>>,
    /// Slowest first.
    slowest: RefCell<Vec<(Duration, SlowBook)>>,
}

impl Measure {
    /// Runs `work`, adding the time it took to `step`.
    pub fn time<T>(&self, step: &Cell<Duration>, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let result = work();
        step.set(step.get() + started.elapsed());
        result
    }

    pub fn hashed(&self, bytes: usize) {
        self.bytes_hashed
            .set(self.bytes_hashed.get() + bytes as u64);
    }

    /// The book read now is `size` bytes; `None` forgets the last book's.
    pub fn sized(&self, size: Option<u64>) {
        self.size.set(size);
    }

    /// The book at `path`, in the directory `directory_id` at `root`, took `took`: kept if it is
    /// among the slowest so far.
    pub fn book(
        &self,
        directory_id: i64,
        root: &Path,
        path: &Path,
        format: &BookFormat,
        took: Duration,
    ) {
        let mut slowest = self.slowest.borrow_mut();
        let full = slowest.len() == ScanMeasures::SLOWEST;
        if full && slowest.last().is_some_and(|(fastest, _)| took <= *fastest) {
            return;
        }
        let book = SlowBook {
            directory_id,
            relative_path: scan_model::relative_path(root, path),
            format: format.as_str().to_string(),
            size: self.size.get(),
            ms: millis(took),
        };
        let at = slowest.partition_point(|(other, _)| *other >= took);
        slowest.insert(at, (took, book));
        slowest.truncate(ScanMeasures::SLOWEST);
    }

    pub fn finish(self) -> ScanMeasures {
        ScanMeasures {
            walk_ms: millis(self.walk.get()),
            hash_ms: millis(self.hash.get()),
            details_ms: millis(self.details.get()),
            store_ms: millis(self.store.get()),
            bytes_hashed: self.bytes_hashed.get(),
            slowest: self
                .slowest
                .into_inner()
                .into_iter()
                .map(|(_, book)| book)
                .collect(),
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn took(measure: &Measure, name: &str, ms: u64) {
        measure.book(
            7,
            Path::new("/books"),
            &PathBuf::from("/books").join(name),
            &BookFormat::Cbz,
            Duration::from_millis(ms),
        );
    }

    fn names(measures: &ScanMeasures) -> Vec<(&str, u64)> {
        measures
            .slowest
            .iter()
            .map(|book| (book.relative_path.as_str(), book.ms))
            .collect()
    }

    #[test]
    fn each_step_sums_every_time_it_ran_and_answers_what_its_work_answered() {
        let measure = Measure::default();

        let answer = measure.time(&measure.hash, || {
            std::thread::sleep(Duration::from_millis(20));
            "hashed"
        });
        measure.time(&measure.hash, || {
            std::thread::sleep(Duration::from_millis(20))
        });
        measure.time(&measure.store, || {});
        measure.hashed(1_000);
        measure.hashed(234);
        let measures = measure.finish();

        assert_eq!(answer, "hashed");
        assert!(measures.hash_ms >= 40, "{measures:?}");
        assert!(measures.store_ms < 20, "{measures:?}");
        assert_eq!((measures.walk_ms, measures.details_ms), (0, 0));
        assert_eq!(measures.bytes_hashed, 1_234);
        assert!(measures.slowest.is_empty());
    }

    #[test]
    fn it_keeps_the_ten_slowest_books_slowest_first_with_their_place_format_and_size() {
        let measure = Measure::default();
        measure.sized(Some(5_000));
        took(&measure, "Manga/Berserk v01.cbz", 30);
        measure.sized(None);
        for ms in 1..=12 {
            took(&measure, &format!("{ms}.cbz"), ms);
        }
        took(&measure, "tied.cbz", 4);

        let measures = measure.finish();

        assert_eq!(
            names(&measures),
            vec![
                ("Manga/Berserk v01.cbz", 30),
                ("12.cbz", 12),
                ("11.cbz", 11),
                ("10.cbz", 10),
                ("9.cbz", 9),
                ("8.cbz", 8),
                ("7.cbz", 7),
                ("6.cbz", 6),
                ("5.cbz", 5),
                ("4.cbz", 4),
            ],
            "a book no slower than the tenth stays out"
        );
        assert_eq!(
            measures.slowest[0],
            SlowBook {
                directory_id: 7,
                relative_path: "Manga/Berserk v01.cbz".to_string(),
                format: "cbz".to_string(),
                size: Some(5_000),
                ms: 30,
            }
        );
        assert_eq!(measures.slowest[1].size, None);
    }

    #[test]
    fn books_slower_than_the_list_so_far_take_their_place_in_it() {
        let measure = Measure::default();
        took(&measure, "middle.cbz", 5);
        took(&measure, "fast.cbz", 1);
        took(&measure, "slow.cbz", 9);
        took(&measure, "middle too.cbz", 5);

        assert_eq!(
            names(&measure.finish()),
            vec![
                ("slow.cbz", 9),
                ("middle.cbz", 5),
                ("middle too.cbz", 5),
                ("fast.cbz", 1),
            ]
        );
    }
}

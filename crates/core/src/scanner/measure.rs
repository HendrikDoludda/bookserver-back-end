//! What a module's scan measures as it runs: how long each step took over the whole scan, the
//! bytes it hashed and its slowest books or tracks.

use std::{
    path::Path,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Mutex, PoisonError,
    },
    time::{Duration, Instant},
};

use crate::{
    data_models::scan_model::{self, ScanMeasures, SlowBook},
    scanner::lock,
};

/// The time one step of a scan took, summed over its threads.
#[derive(Debug, Default)]
pub struct Step(AtomicU64);

impl Step {
    fn add(&self, took: Duration) {
        let nanos = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
        self.0.fetch_add(nanos, Ordering::Relaxed);
    }

    fn millis(&self) -> u64 {
        millis(Duration::from_nanos(self.0.load(Ordering::Relaxed)))
    }
}

/// One scan's measures, summed as it goes; every thread of the scan adds to them through a shared
/// reference.
#[derive(Debug, Default)]
pub struct Measure {
    pub walk: Step,
    pub hash: Step,
    pub details: Step,
    pub store: Step,
    bytes_hashed: AtomicU64,
    threads: AtomicUsize,
    /// Slowest first.
    slowest: Mutex<Vec<(Duration, SlowBook)>>,
}

impl Measure {
    /// Runs `work`, adding the time it took to `step`.
    pub fn time<T>(&self, step: &Step, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let result = work();
        step.add(started.elapsed());
        result
    }

    pub fn hashed(&self, bytes: usize) {
        self.bytes_hashed.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    /// Part of the scan was read by `threads` threads at once.
    pub fn read_by(&self, threads: usize) {
        self.threads.fetch_max(threads, Ordering::Relaxed);
    }

    /// The book or track at `path` in `format`, of `size` bytes if its file or its row told, in the
    /// directory `directory_id` at `root`, took `took`: kept if it is among the slowest so far.
    pub fn book(
        &self,
        directory_id: i64,
        root: &Path,
        path: &Path,
        format: &str,
        size: Option<u64>,
        took: Duration,
    ) {
        let mut slowest = lock(&self.slowest);
        let full = slowest.len() == ScanMeasures::SLOWEST;
        if full && slowest.last().is_some_and(|(fastest, _)| took <= *fastest) {
            return;
        }
        let book = SlowBook {
            directory_id,
            relative_path: scan_model::relative_path(root, path),
            format: format.to_string(),
            size,
            ms: millis(took),
        };
        let at = slowest.partition_point(|(other, _)| *other >= took);
        slowest.insert(at, (took, book));
        slowest.truncate(ScanMeasures::SLOWEST);
    }

    pub fn finish(self) -> ScanMeasures {
        ScanMeasures {
            walk_ms: self.walk.millis(),
            hash_ms: self.hash.millis(),
            details_ms: self.details.millis(),
            store_ms: self.store.millis(),
            threads: self.threads.into_inner().max(1),
            bytes_hashed: self.bytes_hashed.into_inner(),
            slowest: self
                .slowest
                .into_inner()
                .unwrap_or_else(PoisonError::into_inner)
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
        sized(measure, name, None, ms);
    }

    fn sized(measure: &Measure, name: &str, size: Option<u64>, ms: u64) {
        measure.book(
            7,
            Path::new("/books"),
            &PathBuf::from("/books").join(name),
            "cbz",
            size,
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
        assert_eq!(measures.threads, 1);
    }

    #[test]
    fn threads_add_to_the_same_measures_and_the_most_at_once_are_told() {
        let measure = Measure::default();
        measure.read_by(4);
        measure.read_by(2);

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    measure.time(&measure.details, || {
                        std::thread::sleep(Duration::from_millis(20))
                    });
                    measure.hashed(10);
                    took(&measure, "Pluto.cbz", 20);
                });
            }
        });
        let measures = measure.finish();

        assert!(measures.details_ms >= 80, "summed: {measures:?}");
        assert_eq!(measures.bytes_hashed, 40);
        assert_eq!(measures.slowest.len(), 4);
        assert_eq!(measures.threads, 4);
    }

    #[test]
    fn it_keeps_the_ten_slowest_books_slowest_first_with_their_place_format_and_size() {
        let measure = Measure::default();
        sized(&measure, "Manga/Berserk v01.cbz", Some(5_000), 30);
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

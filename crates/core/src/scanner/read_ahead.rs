//! Reading a scan's items on several threads while the scan's own thread stores them, in the order
//! the walk found them: what a scan leaves behind doesn't depend on which file was read first.

use std::{
    collections::HashMap,
    panic::{self, AssertUnwindSafe},
    sync::{Condvar, Mutex, PoisonError},
    thread,
};

use tracing::warn;

use crate::scanner::lock;

/// How many items a thread may be ahead of the one stored next. It bounds what waits in memory, and
/// has every thread stop behind a file that never answers, so the scan counts as stalled.
const AHEAD_PER_THREAD: usize = 8;

/// How many threads [`read_ahead`] reads `items` items with when it may use `threads`.
pub fn threads_for(threads: usize, items: usize) -> usize {
    threads.min(items).max(1)
}

/// Runs `read` on every one of `items`, on up to `threads` threads at once, and `store` on this
/// thread with what each gave — `Err` where it panicked — in the order of `items`. `waiting` hears
/// each item before its result is waited for. With one thread, all of it runs on this one, each
/// item stored before the next is read.
pub fn read_ahead<T: Sync, R: Send>(
    threads: usize,
    items: &[T],
    read: impl Fn(&T) -> R + Sync,
    mut waiting: impl FnMut(&T),
    mut store: impl FnMut(&T, thread::Result<R>),
) {
    let read = |item: &T| panic::catch_unwind(AssertUnwindSafe(|| read(item)));
    let threads = threads_for(threads, items.len());
    if threads == 1 {
        for item in items {
            waiting(item);
            store(item, read(item));
        }
        return;
    }
    let queue = Queue {
        state: Mutex::new(State {
            next: 0,
            stored: 0,
            closed: false,
            results: HashMap::new(),
        }),
        changed: Condvar::new(),
        items: items.len(),
        ahead: threads * AHEAD_PER_THREAD,
    };
    thread::scope(|scope| {
        // Also when `store` panics: the scope waits for its threads, and they for the queue.
        let _closing = Closing(&queue);
        let mut started = 0;
        for number in 0..threads {
            let work = || {
                while let Some(at) = queue.take() {
                    queue.put(at, read(&items[at]));
                }
            };
            match thread::Builder::new()
                .name(format!("scan-read-{number}"))
                .spawn_scoped(scope, work)
            {
                Ok(_) => started += 1,
                Err(error) => warn!("a thread of the scan couldn't start: {error}"),
            }
        }
        for (at, item) in items.iter().enumerate() {
            waiting(item);
            let result = if started == 0 {
                read(item)
            } else {
                queue.result(at)
            };
            store(item, result);
            queue.stored(at);
        }
    });
}

struct State<R> {
    /// The item the next free thread reads.
    next: usize,
    /// How many items are stored.
    stored: usize,
    /// Nothing more is to be read.
    closed: bool,
    /// What was read and waits to be stored.
    results: HashMap<usize, thread::Result<R>>,
}

struct Queue<R> {
    state: Mutex<State<R>>,
    changed: Condvar,
    items: usize,
    ahead: usize,
}

impl<R> Queue<R> {
    /// The next item to read, once it is near enough to the one stored next; `None` when there is
    /// none left.
    fn take(&self) -> Option<usize> {
        let mut state = lock(&self.state);
        loop {
            if state.closed || state.next == self.items {
                return None;
            }
            if state.next < state.stored + self.ahead {
                state.next += 1;
                return Some(state.next - 1);
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn put(&self, at: usize, result: thread::Result<R>) {
        lock(&self.state).results.insert(at, result);
        self.changed.notify_all();
    }

    /// What reading the item `at` gave, once it is there.
    fn result(&self, at: usize) -> thread::Result<R> {
        let mut state = lock(&self.state);
        loop {
            if let Some(result) = state.results.remove(&at) {
                return result;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn stored(&self, at: usize) {
        lock(&self.state).stored = at + 1;
        self.changed.notify_all();
    }
}

struct Closing<'a, R>(&'a Queue<R>);

impl<R> Drop for Closing<'_, R> {
    fn drop(&mut self) {
        lock(&self.0.state).closed = true;
        self.0.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Barrier,
        },
        time::Duration,
    };

    use super::*;

    #[test]
    fn items_are_stored_in_their_order_whichever_is_read_first() {
        for threads in [1, 2, 8] {
            let items: Vec<usize> = (0..100).collect();
            let mut told = Vec::new();
            let mut stored = Vec::new();

            read_ahead(
                threads,
                &items,
                |item| {
                    if *item == 0 {
                        thread::sleep(Duration::from_millis(50));
                    }
                    item * 2
                },
                |item| told.push(*item),
                |item, result| stored.push((*item, result.unwrap())),
            );

            assert_eq!(told, items, "{threads} threads");
            let expected: Vec<_> = items.iter().map(|item| (*item, item * 2)).collect();
            assert_eq!(stored, expected, "{threads} threads");
        }
    }

    #[test]
    fn several_items_are_read_at_once() {
        // Passed only once all three threads stand at it together.
        let together = Barrier::new(3);

        read_ahead(
            3,
            &[1, 2, 3],
            |_| {
                together.wait();
            },
            |_| {},
            |_, result| result.unwrap(),
        );
    }

    #[test]
    fn no_thread_gets_further_ahead_of_the_writer_than_the_window() {
        let items: Vec<usize> = (0..200).collect();
        let stored = AtomicUsize::new(0);
        let furthest = AtomicUsize::new(0);

        read_ahead(
            2,
            &items,
            |item| {
                let ahead = item - stored.load(Ordering::SeqCst).min(*item);
                furthest.fetch_max(ahead, Ordering::SeqCst);
            },
            |_| {},
            |item, _| {
                if item % 20 == 0 {
                    thread::sleep(Duration::from_millis(5));
                }
                stored.store(item + 1, Ordering::SeqCst);
            },
        );

        let furthest = furthest.load(Ordering::SeqCst);
        assert!(furthest < 2 * AHEAD_PER_THREAD, "{furthest} ahead");
        assert!(furthest > 0, "nothing was read ahead");
    }

    #[test]
    fn a_read_that_panics_costs_its_item_only() {
        for threads in [1, 4] {
            let mut stored = Vec::new();

            read_ahead(
                threads,
                &[1, 2, 3, 4],
                |item| {
                    assert_ne!(*item, 2, "a broken file");
                    *item
                },
                |_| {},
                |_, result| stored.push(result.ok()),
            );

            assert_eq!(stored, [Some(1), None, Some(3), Some(4)], "{threads}");
        }
    }

    #[test]
    fn a_store_that_panics_ends_the_threads_too() {
        let items: Vec<usize> = (0..100).collect();

        let ended = panic::catch_unwind(AssertUnwindSafe(|| {
            read_ahead(
                2,
                &items,
                |item| *item,
                |_| {},
                |item, _| assert_ne!(*item, 3, "the writer broke"),
            )
        }));

        assert!(ended.is_err());
    }

    #[test]
    fn one_thread_reads_an_item_only_once_the_one_before_is_stored() {
        let steps = Mutex::new(Vec::new());

        read_ahead(
            1,
            &[1, 2],
            |item| lock(&steps).push(("read", *item)),
            |_| {},
            |item, _| lock(&steps).push(("stored", *item)),
        );

        assert_eq!(
            *lock(&steps),
            [("read", 1), ("stored", 1), ("read", 2), ("stored", 2)]
        );
    }

    #[test]
    fn no_more_threads_are_used_than_there_are_items_and_never_none() {
        assert_eq!(threads_for(4, 100), 4);
        assert_eq!(threads_for(4, 2), 2);
        assert_eq!(threads_for(4, 0), 1);
        read_ahead(4, &[] as &[u8], |_| (), |_| {}, |_, _| unreachable!());
    }
}

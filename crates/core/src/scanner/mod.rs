pub mod cover_image_retriever;
pub mod file_scan;
pub mod folder_watch;
pub mod found_files;
pub mod heartbeat;
pub mod measure;
pub mod read_ahead;
pub mod scan;
pub mod scan_jobs;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The lock on `mutex`, also after a thread panicked holding it: every change made under the
/// scanner's locks is one insert, removal, call or assignment, so a panic leaves nothing half done.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

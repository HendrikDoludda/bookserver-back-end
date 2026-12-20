pub mod audio_tags;
pub mod authors;
pub mod comic_info;
pub mod cover_image_retriever;
pub mod descriptions;
pub mod epub_package;
pub mod file_details;
pub mod folder_scanner;
pub mod folder_watch;
pub mod heartbeat;
pub mod lengths;
pub(crate) mod measure;
pub mod mp4_chapters;
pub mod pdfium;
pub mod scan;
pub mod scan_jobs;
pub mod titles;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The lock on `mutex`, also after a thread panicked holding it: every change made under the
/// scanner's locks is one insert, removal, call or assignment, so a panic leaves nothing half done.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

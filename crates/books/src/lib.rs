pub mod audio_tracks;
pub mod book_errors;
pub mod book_module;
pub mod book_pages;
pub mod book_tracks;
pub mod data_models;
pub mod database_related_scripts;
pub mod metadata;
pub mod routes;
pub mod scanner;

// `cfg(test)` is set only for this crate's own tests; the server's tests reach these fixtures
// through the `test-support` feature its dev-dependency turns on.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

// Short paths for the most-used modules, so code can write `crate::book_models::…`
// instead of the full nested path.
pub use data_models::book_models;
pub use scanner::folder_scanner;

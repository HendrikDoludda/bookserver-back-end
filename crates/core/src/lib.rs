pub mod app_state;
pub mod child_process;
pub mod config;
pub mod data_models;
pub mod database_related_scripts;
pub mod error_types;
pub mod file_names;
pub mod listener;
pub mod listing;
pub mod modules;
pub mod providers;
pub mod routes;
pub mod scanner;
pub mod sealed;
pub mod search_words;
pub mod stream_reader;
pub mod time_spent;

// `cfg(test)` is set only for this crate's own tests; the modules' tests reach these fixtures
// through the `test-support` feature their dev-dependency turns on.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

// Short paths for the most-used modules, so code can write `crate::models::…`
// and `crate::db::…` instead of the full nested path.
pub use data_models::models;
pub use database_related_scripts::db;
pub use scanner::cover_image_retriever;

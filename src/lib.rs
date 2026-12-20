pub mod app_state;
pub mod audio;
pub mod audio_tracks;
pub mod book_errors;
pub mod book_module;
pub mod book_pages;
pub mod book_tracks;
pub mod config;
pub mod data_models;
pub mod database_related_scripts;
pub mod error_types;
pub mod listener;
pub mod metadata;
pub mod modules;
pub mod routes;
pub mod scanner;
pub mod sealed;
pub mod server;
pub mod stream_reader;
pub mod video_errors;
pub mod video_module;

#[cfg(test)]
mod error_keys;
#[cfg(test)]
mod test_support;

// Short paths for the most-used modules, so code can write `crate::models::…`
// and `crate::db::…` instead of the full nested path.
pub use data_models::book_models;
pub use data_models::models;
pub use database_related_scripts::db;
pub use scanner::cover_image_retriever;
pub use scanner::folder_scanner;

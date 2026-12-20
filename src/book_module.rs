//! Books as a module of the core: today's catalog, readers, metadata and uploads, their state and
//! their routes.

use std::sync::Arc;

use axum::{
    extract::FromRef,
    routing::{delete, get, patch, post, put},
    Router,
};

use crate::{
    app_state::CoreState,
    db::Database,
    metadata::{metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders},
    models::LibraryType,
    modules::{Module, ModuleId},
    routes::api_caller::{
        library::{
            add_chapter, add_checkpoint, add_library, add_series_to_library, choose_library_cover,
            choose_series_cover, clear_library_reading_mode, delete_chapter, delete_checkpoint,
            delete_library, delete_series, get_cover, get_current_book, get_libraries,
            get_library_authors, get_library_tags, get_next_book, get_page, get_pages,
            get_progress, get_series, get_series_children, get_series_in_library, get_track,
            get_tracks, list_chapters, list_checkpoints, list_series, merge_series, plan_series,
            planned_series, remove_series_from_library, remove_series_score, request_file,
            reset_library_cover, reset_series_cover, retrieve_metadata, save_progress,
            search_catalog, set_library_reading_mode, set_reading_mode, set_series_score,
            started_books, unplan_series, update_book, update_chapter, update_checkpoint,
            update_library, update_series,
        },
        metadata::{
            choose_metadata_source, get_metadata_candidates, get_metadata_contact,
            list_metadata_providers, metadata_scan_status, rematch_library_metadata,
            remove_metadata_contact, remove_provider_key, scan_all_metadata, scan_library_metadata,
            set_metadata_contact, set_provider_key,
        },
        uploads::{list_folders, preview_uploads, upload_file},
    },
    scanner::{cover_image_retriever::Covers, folder_watch::FolderWatch, scan_jobs::ScanJobs},
};

/// The state of books' routes: the core's parts and books' own.
#[derive(Clone)]
pub struct BooksState {
    pub core: CoreState,
    pub provider_keys: ProviderKeyCipher,
    pub metadata: MetadataProviders,
    pub metadata_jobs: MetadataJobs,
}

impl FromRef<BooksState> for Arc<Database> {
    fn from_ref(state: &BooksState) -> Self {
        Arc::clone(&state.core.db)
    }
}

impl FromRef<BooksState> for Covers {
    fn from_ref(state: &BooksState) -> Self {
        state.core.covers.clone()
    }
}

impl FromRef<BooksState> for ScanJobs {
    fn from_ref(state: &BooksState) -> Self {
        state.core.scans.clone()
    }
}

impl FromRef<BooksState> for FolderWatch {
    fn from_ref(state: &BooksState) -> Self {
        state.core.watch.clone()
    }
}

impl FromRef<BooksState> for ProviderKeyCipher {
    fn from_ref(state: &BooksState) -> Self {
        state.provider_keys.clone()
    }
}

impl FromRef<BooksState> for MetadataProviders {
    fn from_ref(state: &BooksState) -> Self {
        state.metadata.clone()
    }
}

impl FromRef<BooksState> for MetadataJobs {
    fn from_ref(state: &BooksState) -> Self {
        state.metadata_jobs.clone()
    }
}

/// Books' routes, relative to `/api/v1`.
fn books_routes() -> Router<BooksState> {
    Router::new()
        .route("/libraries", get(get_libraries).post(add_library))
        .route(
            "/libraries/{id}",
            delete(delete_library).patch(update_library),
        )
        .route("/libraries/{id}/series", get(get_series_in_library))
        .route("/libraries/{id}/tags", get(get_library_tags))
        .route("/libraries/{id}/authors", get(get_library_authors))
        .route(
            "/libraries/{id}/series/{series_id}",
            put(add_series_to_library).delete(remove_series_from_library),
        )
        .route(
            "/libraries/{id}/cover",
            put(choose_library_cover).delete(reset_library_cover),
        )
        .route(
            "/libraries/{id}/reading_mode",
            put(set_library_reading_mode).delete(clear_library_reading_mode),
        )
        .route("/libraries/{id}/metadata/scan", post(scan_library_metadata))
        .route(
            "/libraries/{id}/metadata/rematch",
            post(rematch_library_metadata),
        )
        .route("/series", get(list_series))
        .route("/series/planned", get(planned_series))
        .route(
            "/series/{id}",
            get(get_series).patch(update_series).delete(delete_series),
        )
        .route("/series/{id}/books", get(get_series_children))
        .route("/series/{id}/current_book", get(get_current_book))
        .route("/series/{id}/checkpoints", get(list_checkpoints))
        .route("/series/{id}/merges", post(merge_series))
        .route(
            "/series/{id}/cover",
            put(choose_series_cover).delete(reset_series_cover),
        )
        .route("/series/{id}/reading_mode", put(set_reading_mode))
        .route(
            "/series/{id}/planned",
            put(plan_series).delete(unplan_series),
        )
        .route(
            "/series/{id}/my_score",
            put(set_series_score).delete(remove_series_score),
        )
        .route(
            "/series/{id}/metadata/candidates",
            get(get_metadata_candidates),
        )
        .route("/series/{id}/metadata_source", put(choose_metadata_source))
        .route("/books/started", get(started_books))
        .route("/books/{id}", get(retrieve_metadata).patch(update_book))
        .route("/books/{id}/next", get(get_next_book))
        .route("/books/{id}/file", get(request_file))
        .route("/books/{id}/pages", get(get_pages))
        .route("/books/{id}/pages/{number}", get(get_page))
        .route("/books/{id}/tracks", get(get_tracks))
        .route("/books/{id}/tracks/{number}", get(get_track))
        .route(
            "/books/{id}/progress",
            get(get_progress).patch(save_progress),
        )
        .route("/books/{id}/chapters", get(list_chapters).post(add_chapter))
        .route(
            "/chapters/{id}",
            patch(update_chapter).delete(delete_chapter),
        )
        .route("/books/{id}/checkpoints", post(add_checkpoint))
        .route(
            "/checkpoints/{id}",
            patch(update_checkpoint).delete(delete_checkpoint),
        )
        .route("/covers/{kind}/{id}", get(get_cover))
        .route("/directories/{id}/folders", get(list_folders))
        .route("/directories/{id}/upload_previews", post(preview_uploads))
        .route("/directories/{id}/files/{*path}", put(upload_file))
        .route("/metadata/scan", post(scan_all_metadata))
        .route("/metadata/scan/status", get(metadata_scan_status))
        .route("/metadata/providers", get(list_metadata_providers))
        .route(
            "/metadata/contact",
            get(get_metadata_contact)
                .put(set_metadata_contact)
                .delete(remove_metadata_contact),
        )
        .route(
            "/metadata/providers/{name}/key",
            put(set_provider_key).delete(remove_provider_key),
        )
        .route("/search", get(search_catalog))
}

pub struct BooksModule {
    provider_keys: ProviderKeyCipher,
    metadata: MetadataProviders,
    metadata_jobs: MetadataJobs,
}

impl BooksModule {
    pub fn new(
        provider_keys: ProviderKeyCipher,
        metadata: MetadataProviders,
        metadata_jobs: MetadataJobs,
    ) -> Self {
        BooksModule {
            provider_keys,
            metadata,
            metadata_jobs,
        }
    }
}

impl Module for BooksModule {
    fn id(&self) -> ModuleId {
        ModuleId::Books
    }

    // Listed rather than `LibraryType::ALL`, which also holds the types other modules own.
    fn library_types(&self) -> &'static [LibraryType] {
        &[
            LibraryType::Books,
            LibraryType::Audiobooks,
            LibraryType::Comics,
            LibraryType::Manga,
            LibraryType::Magazines,
            LibraryType::Documents,
            LibraryType::Others,
        ]
    }

    fn router(&self, core: &CoreState) -> Router {
        books_routes().with_state(BooksState {
            core: core.clone(),
            provider_keys: self.provider_keys.clone(),
            metadata: self.metadata.clone(),
            metadata_jobs: self.metadata_jobs.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::{
        modules::Modules,
        test_support::{test_provider_keys, unused_port},
    };

    #[test]
    fn books_owns_every_library_type() {
        let metadata = MetadataProviders::at(
            &format!("http://127.0.0.1:{}", unused_port()),
            Duration::from_secs(5),
        );
        let books = BooksModule::new(test_provider_keys(), metadata, MetadataJobs::new());
        let modules = Modules::new(vec![Arc::new(books)]).unwrap();
        for library_type in LibraryType::ALL {
            let owner = modules.owner_of(library_type).map(|module| module.id());
            assert_eq!(owner, Some(ModuleId::Books), "{library_type:?}");
        }
    }
}

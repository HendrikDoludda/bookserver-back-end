//! The metadata handlers: looking a series up online, and the bulk pass that looks up many.

use std::{sync::Arc, time::SystemTime};

use axum::{extract::State, http::StatusCode, Json};

use crate::{
    data_models::metadata_model::{
        BulkPassMode, BulkPassScope, BulkPassStatus, CandidatesQuery, MetadataCandidates,
        MetadataContact, MetadataContactChange, MetadataSourceChoice, ProviderKeyChange,
        ProviderSummary,
    },
    db::Database,
    error_types::AppErrors,
    metadata::{
        bulk_pass, metadata_jobs::MetadataJobs, provider_keys::ProviderKeyCipher, MetadataProviders,
    },
    routes::{metadata_lookup, metadata_providers},
    scanner::cover_image_retriever::Covers,
};

use super::extractors::{AdminSession, JsonBody, PathParams, QueryParams};

/// `GET /api/v1/metadata/providers`: every provider, the most specialised first, with the library
/// types whose series it may describe — the choices of a library's provider picker — whether it
/// answers only with the admin's own key, and whether one is set; never the key.
pub async fn list_metadata_providers(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<ProviderSummary>>, AppErrors> {
    Ok(Json(metadata_providers::summaries(db).await?))
}

/// `GET /api/v1/metadata/contact`: the contact Open Library's and Wikimedia's requests name, and
/// where it comes from — `app` or `server`, the start-up setting — both `null` without one.
pub async fn get_metadata_contact(
    _admin: AdminSession,
    State(providers): State<MetadataProviders>,
) -> Json<MetadataContact> {
    Json(metadata_providers::contact(&providers))
}

/// `PUT /api/v1/metadata/contact` with `{"contact"}`: the contact the admin sets in the app, in
/// place of any before and over the start-up setting's; the next request names it. 204; 400
/// `invalid_metadata_contact` for one that isn't 1 to 200 printable ASCII characters once trimmed.
pub async fn set_metadata_contact(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    JsonBody(change): JsonBody<MetadataContactChange>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::set_contact(db, &providers, &change.contact, SystemTime::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/metadata/contact`: the contact set in the app is removed, and the start-up
/// setting's — if there is one — counts again. 204, also when none was set.
pub async fn remove_metadata_contact(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::remove_contact(db, &providers).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/metadata/providers/{name}/key` with `{"key"}`: the key the provider answers the
/// admin with, in place of any key before; it is never answered again. 204; 400
/// `invalid_provider_key` for one that isn't 1 to 200 printable ASCII characters once trimmed, 404
/// `not_found` for a provider that takes no key.
pub async fn set_provider_key(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(cipher): State<ProviderKeyCipher>,
    PathParams(name): PathParams<String>,
    JsonBody(change): JsonBody<ProviderKeyChange>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::set_key(db, &cipher, &name, &change.key, SystemTime::now()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/metadata/providers/{name}/key`: the provider's key is removed. 204, also when it
/// had none; 404 `not_found` for a provider that takes no key.
pub async fn remove_provider_key(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(name): PathParams<String>,
) -> Result<StatusCode, AppErrors> {
    metadata_providers::remove_key(db, &name).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/series/{id}/metadata/candidates?query=&provider=`: the candidates `provider` — by
/// default the series' own — finds for `query` — by default the series' name — each marked
/// `exact_match` when one of its titles is the query, exactly or but for spaces and punctuation,
/// its `cover_url` null unless it lies on the provider's image host; with the providers the series
/// may be looked up through, its own first. 409 `sensitive_item` or `no_metadata_provider`, 400
/// `invalid_query` or `invalid_metadata_provider`, 503 `provider_rate_limited` with
/// `Retry-After`, 502 `provider_unavailable`.
pub async fn get_metadata_candidates(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    PathParams(series_id): PathParams<i64>,
    QueryParams(query): QueryParams<CandidatesQuery>,
) -> Result<Json<MetadataCandidates>, AppErrors> {
    Ok(Json(
        metadata_lookup::candidates(
            db,
            &providers,
            series_id,
            query.query,
            query.provider,
            SystemTime::now(),
        )
        .await?,
    ))
}

/// `PUT /api/v1/series/{id}/metadata_source` with `{"external_id", "provider"?}`: the series is
/// that entry of `provider` — by default its own — which is fetched and merged: every field it has
/// replaces the series' and its books', and its cover becomes the series' own. 204, also when the
/// cover can't be fetched; 409 `sensitive_item` or `no_metadata_provider`, 400
/// `invalid_external_id` or `invalid_metadata_provider`, 404 `candidate_not_found`, 503
/// `provider_rate_limited` with `Retry-After`, 502 `provider_unavailable`.
pub async fn choose_metadata_source(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    PathParams(series_id): PathParams<i64>,
    JsonBody(choice): JsonBody<MetadataSourceChoice>,
) -> Result<StatusCode, AppErrors> {
    // Its volumes are described in the background: the answer doesn't wait for them.
    let _volumes = metadata_lookup::confirm(
        db,
        &providers,
        &covers,
        series_id,
        choice.external_id,
        choice.provider,
        SystemTime::now(),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/metadata/scan`: the bulk pass, in the background, over the series of every
/// library that were never matched — each gets the one candidate whose title is exactly its name,
/// filling only what it lacks. 202 and the status that shows the pass running; 409
/// `metadata_scan_in_progress` while one runs.
pub async fn scan_all_metadata(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    State(jobs): State<MetadataJobs>,
) -> Result<(StatusCode, Json<BulkPassStatus>), AppErrors> {
    let status = bulk_pass::start(
        &jobs,
        db,
        providers,
        covers,
        BulkPassScope::All,
        BulkPassMode::FillGaps,
    )?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `POST /api/v1/libraries/{id}/metadata/scan`: as `POST /api/v1/metadata/scan`, over one library's
/// series. 404 for a library that doesn't exist; 409 `sensitive_item` for a sensitive one, and
/// `no_metadata_provider` for one of a type no provider covers.
pub async fn scan_library_metadata(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    State(jobs): State<MetadataJobs>,
    PathParams(library_id): PathParams<i64>,
) -> Result<(StatusCode, Json<BulkPassStatus>), AppErrors> {
    let scope = Arc::clone(&db)
        .read(move |conn| bulk_pass::library_scope(conn, library_id))
        .await?;
    let status = bulk_pass::start(&jobs, db, providers, covers, scope, BulkPassMode::FillGaps)?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `POST /api/v1/libraries/{id}/metadata/rematch`: a pass over the library's series no admin
/// matched, asking the providers afresh and replacing the details of each single match — not its
/// cover; a series without one keeps the match it had. Answers and refuses as
/// `POST /api/v1/libraries/{id}/metadata/scan` does.
pub async fn rematch_library_metadata(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    State(providers): State<MetadataProviders>,
    State(covers): State<Covers>,
    State(jobs): State<MetadataJobs>,
    PathParams(library_id): PathParams<i64>,
) -> Result<(StatusCode, Json<BulkPassStatus>), AppErrors> {
    let scope = Arc::clone(&db)
        .read(move |conn| bulk_pass::library_scope(conn, library_id))
        .await?;
    let status = bulk_pass::start(&jobs, db, providers, covers, scope, BulkPassMode::Rematch)?;
    Ok((StatusCode::ACCEPTED, Json(status)))
}

/// `GET /api/v1/metadata/scan/status`: the bulk pass that runs and how far it got, and how the last
/// one ended.
pub async fn metadata_scan_status(
    _admin: AdminSession,
    State(jobs): State<MetadataJobs>,
) -> Json<BulkPassStatus> {
    Json(jobs.status())
}

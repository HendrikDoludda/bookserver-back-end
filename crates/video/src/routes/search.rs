//! What a video search finds: the movies, shows and episodes whose title holds every word typed.

use std::sync::Arc;

use crate::{
    data_models::browse_model::SearchResults,
    database_related_scripts::{db_browse, db_video_search::hits},
    video_models::{Episode, Movie, Show},
};
use bookserver_core::{db::Database, error_types::AppErrors, search_words};

/// The most movies, shows and episodes an answer holds, each.
const MOST_HITS: usize = 50;

/// The movies, shows and episodes `query` finds, best first, of those the user `user_id` may see;
/// 400 `invalid_request` for a query of no or more than 200 characters once trimmed. A query
/// without a word holding a letter or a digit finds nothing.
pub async fn search(
    db: Arc<Database>,
    user_id: i64,
    query: &str,
) -> Result<SearchResults, AppErrors> {
    let Some(words) = search_words::expression(query)? else {
        return Ok(SearchResults::default());
    };
    db.read(move |conn| {
        let movies = hits::<Movie>(conn, user_id, &words, MOST_HITS)?;
        let shows = hits::<Show>(conn, user_id, &words, MOST_HITS)?;
        let episodes = hits::<Episode>(conn, user_id, &words, MOST_HITS)?;
        Ok(SearchResults {
            movies: db_browse::movies(conn, user_id, &movies)?,
            shows: db_browse::shows(conn, user_id, &shows)?,
            episodes: db_browse::episodes(conn, user_id, &episodes)?,
        })
    })
    .await
}

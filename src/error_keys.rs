use std::collections::BTreeSet;

use bookserver_books::book_errors;
use bookserver_core::{error_types, test_support::shipped_text_names};
use bookserver_music::music_errors;
use bookserver_reports::report_errors;
use bookserver_video::video_errors;

#[test]
fn the_english_error_texts_cover_exactly_the_keys_the_api_answers() {
    let cases = [
        error_types::client_error_cases(),
        book_errors::client_error_cases(),
        music_errors::client_error_cases(),
        video_errors::client_error_cases(),
        report_errors::client_error_cases(),
    ];
    let mut answered: BTreeSet<&str> = cases.iter().flatten().map(|(_, _, key)| *key).collect();
    // Answered outside the error enums: every 500, and the router's own answers (`helpers.rs`).
    answered.extend([
        "internal_error",
        "not_found",
        "method_not_allowed",
        "not_implemented",
    ]);

    let texts = shipped_text_names("errors");
    let answered: BTreeSet<String> = answered.into_iter().map(str::to_string).collect();
    assert_eq!(texts, answered);
}

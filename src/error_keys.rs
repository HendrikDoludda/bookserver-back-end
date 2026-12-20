use std::collections::BTreeSet;

use crate::{book_errors, database_related_scripts::translation_seed, error_types, video_errors};

#[test]
fn the_english_error_texts_cover_exactly_the_keys_the_api_answers() {
    let cases = [
        error_types::tests::client_error_cases(),
        book_errors::tests::client_error_cases(),
        video_errors::tests::client_error_cases(),
    ];
    let mut answered: BTreeSet<&str> = cases.iter().flatten().map(|(_, _, key)| *key).collect();
    // Answered outside the error enums: every 500, and the router's own answers (`helpers.rs`).
    answered.extend([
        "internal_error",
        "not_found",
        "method_not_allowed",
        "not_implemented",
    ]);

    let catalog = translation_seed::shipped().unwrap();
    let texts: BTreeSet<&str> = catalog
        .keys
        .keys()
        .filter(|key| key.namespace == "errors")
        .map(|key| key.name.as_str())
        .collect();
    assert_eq!(texts, answered);
}

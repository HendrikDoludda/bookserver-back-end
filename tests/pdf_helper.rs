//! The server's real binary as a PDF helper, and the server's side talking to it.
#![cfg(feature = "books")]

use std::{
    io::Read,
    process::{Command, Stdio},
};

use bookserver_books::scanner::pdf_helper::ARGUMENT;

/// CI has no PDFium, a developer's machine may: either is a helper's right first word.
#[test]
fn the_binary_started_as_a_helper_says_whether_it_has_pdfium_and_ends_with_its_stdin() {
    // No setting of the server's: a helper reads none, and makes no data folder.
    let mut helper = Command::new(env!("CARGO_BIN_EXE_bookserver_backend"))
        .arg(ARGUMENT)
        .env("PORT", "not a port")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(helper.stdin.take());

    let mut said = Vec::new();
    helper
        .stdout
        .take()
        .unwrap()
        .read_to_end(&mut said)
        .unwrap();

    assert!(helper.wait().unwrap().success());
    assert!(matches!(said.first(), Some(b'R' | b'N')), "{said:?}");
    let length = u32::from_le_bytes(said[1..5].try_into().unwrap());
    assert_eq!(said.len(), 5 + length as usize, "one message, nothing else");
}

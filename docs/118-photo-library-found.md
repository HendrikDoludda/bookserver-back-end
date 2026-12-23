# Photo library: found on the way

- `crates/core/translations/*/frontend/manage.json` and `scan_problems.json` · the Scans screen and two of its problem texts say "books" and "this book" for every file a scan reads · a photo or music library's scan reads as if it were about books
- `Cargo.toml` · `cargo audit` warns that `chrono` (RUSTSEC-2026-0543) and `paste`, which `lofty` brings, are unmaintained, neither with a fixed version · stability: no known hole today, but one found later wouldn't be fixed

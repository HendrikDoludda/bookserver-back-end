# Replace chrono

State: in progress

`chrono`, the date and time crate, is no longer maintained (RUSTSEC-2026-0543): a hole found in it
would not be fixed. A maintained crate takes its place, and nothing a user sees changes.

## Build
- [x] 0.5 h · Every use of `chrono` in `crates/core` (`config.rs`, `time_spent.rs`, `migrations.rs`) and `crates/photos` (`photo_details.rs`) on `jiff`, each stored and answered time in the form it has today; `chrono` out of `Cargo.toml` and `cargo audit` no longer naming it [BE]

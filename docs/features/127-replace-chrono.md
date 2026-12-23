# Replace chrono

State: not started

`chrono`, the date and time crate, is no longer maintained (RUSTSEC-2026-0543): a hole found in it
would not be fixed. A maintained crate takes its place, and nothing a user sees changes.

## Build
- [ ] ? h · Every use of `chrono` in `crates/core` (`config.rs`, `time_spent.rs`, `migrations.rs`) and `crates/photos` (`photo_details.rs`) on the new crate, each stored and answered time in the form it has today; `chrono` out of `Cargo.toml` and `cargo audit` no longer naming it [BE]

## Open decisions
- [ ] Which crate — `jiff` or `time`? — blocks: every use of `chrono`

# Per-user visibility of sensitive items

State: not started

Decide per user who may see sensitive libraries and series at all. An optional extra on top of
the sensitive content flag; it overlaps with per-library
permissions ([92](92-per-library-permissions.md)) and
[download permissions](24-download-permissions.md).

## Build
- [ ] ? h · Schema for the setting on [92](92-per-library-permissions.md)'s user↔library table [DB]
- [ ] ? h · Apply it in every list and search query, with `user_id` from the session [BE]
- [ ] ? h · Per-user visibility settings in the admin web view [FE]

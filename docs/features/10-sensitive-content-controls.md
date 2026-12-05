# Sensitive content flag

State: in progress

An admin can mark a library or series as sensitive. Its titles are then never sent to an online
metadata service ([09](09-metadata-enrichment.md) owns that check). Further protections are
separate, optional features: [hidden from default views](67-hide-sensitive-items.md),
[per-user visibility](68-sensitive-per-user-visibility.md),
[blurred covers](69-blurred-sensitive-covers.md) and a
[PIN or re-login to open](62-sensitive-pin-or-reauth.md).

## Build
- [x] 1 h · `is_sensitive` in `PATCH /libraries/{id}` and `PATCH /series/{id}` (admin-only, beside `adult_metadata`), written in the transaction they already run; `IsSensitive` in `LibraryDatabaseColumns` and `SeriesDatabaseColumns` — the columns came with 09's migration 0011 [BE]
- [x] 0.5 h · A library's answer carries `is_sensitive`; `GET /series/{id}` its own `is_sensitive` and `library_sensitive` (one of its libraries is), with the same `EXISTS` as the libraries half of 09's lookup gate (`series_is_sensitive_with_connection`), so every endpoint gives the same answer [BE]
- [x] 0.5 h · Texts for the switch, its note and its reason, English and German [BE]
- [x] 2 h · A Sensitive switch in the library and series forms, sent only when changed; in a series of a sensitive library it shows on and disabled, with the reason; a server without the flag hides it [FE]
- [ ] 0.25 h · `errors.sensitive_item` says "This series, or a library it is in, is marked sensitive, so it is never looked up online."; a new `manage.library_sensitive_refused` says "This library is marked sensitive, so its series are never looked up online." — English and German [BE]
- [ ] 0.75 h · The library form says `manage.library_sensitive_refused` when Fetch details online or Re-match is refused with `sensitive_item`; the app's English refreshed [FE]
- [ ] 0.5 h · Check by hand: a series marked sensitive refuses Find details online; a library's flag shows in its series' forms; a sensitive library's passes name the library; the German texts

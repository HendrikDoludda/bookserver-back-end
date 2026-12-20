# Modular core & media modules

State: in progress

Split the server into a core — users, auth, settings, email, libraries, directories, scan jobs,
watching, covers, migrations — and modules attached to it, each owning its tables, migrations,
routes and format-specific code, and each switchable off: books (today's catalog, readers,
metadata and uploads), video (the watch rooms) and [music](117-music.md), whose crate starts
empty here and is filled by 117.

## Build
- [x] 2 h · The generic database functions name a table only through consts on its model (`TABLE`, `KEY`); `DatabaseTypes` goes [BE]
- [x] 4 h · Split `models.rs` in two: the core models — users, sessions, TOTP, settings, directories, invites, email, query building, `LibraryType` — and `book_models.rs` — books, series, `BookFormat`, chapters, checkpoints, reading modes and progress, the metadata cache, `LibraryMetadata`; `models.rs` imports no book model or books' metadata [BE]
- [x] 4 h · Split the errors: core's `AppErrors` keeps database, authentication, email, settings, translation, library (name, description), directory, scan and invalid request, and carries a module's error as `AppErrors::Module` through the `ModuleError` trait; books' errors (book files, pages, tracks, reading modes, scores, the catalog's changes, uploads, metadata, fetched covers) go to `book_errors.rs` and video's (watch rooms) to `video_errors.rs`, each with its own `status_and_key` match and no `_` arm [BE]
- [x] 2 h · `Module` in core (`modules.rs`): a trait without async methods, held as `Arc<dyn Module>`, with its `ModuleId` (`books`, `music`, `video`) and the library types it owns; `Modules`, the registry, refuses two modules of one id or a library type two modules claim, and names a library type's module; books (`book_module.rs`) owns every library type, video (`video_module.rs`) none [BE]
- [x] 4 h · Core's state and video's slice: `CoreState` (database, mail, setup code, TOTP cipher, covers, scan jobs, folder watch, auth limits), `AppState` holding it and books' parts until books' slice; video's state (core's and `WatchRooms`) and its `Router`, handed over by `Module::router`; `Module::stopping`, through which video ends its watch rooms as the server stops; the server builds its compiled-in modules' `Modules` registry at start (`server_modules`) and merges books' and video's routers at `/api/v1`, their paths unchanged, nests any other module's at `/api/v1/<module>`, and keeps the 404 and 405 answers on every route; video's route tests move out of `api_routes.rs` [BE]
- [x] 3 h · Books' slice: books' state (core's, the metadata providers, provider keys and metadata jobs) and its `Router` through `Module::router`; `AppState` goes and core's routes run on `CoreState`, each part reached through `FromRef` as now [BE]
- [ ] 5 h · `api_routes.rs`'s route tests move beside the routes they test, their shared helpers into `test_support.rs`; only the tests of the whole server stay [BE]
- [ ] 5.5 h · Libraries to core: the `library` table, `LibraryMetadata` in the core models without books' fields, and the `/libraries` routes; `GET /libraries` takes each library's numbers from its module (`Module::library_numbers`) — books': `series_count`, `book_count`, `finished_count`, `reading_mode` — and answers as now; a change to a library passes its module's check (`Module::check_library_change`) — books': `adult_metadata`, `metadata_provider`; books' per-library routes (series, tags, authors, reading mode, cover, metadata scan) answer 404 for another module's library [BE]
- [ ] 6 h · Split the scanner: core keeps `ScanJobs`, `FolderWatch`, `Heartbeat`, the guarded `transaction` and the walk's rules (`is_hidden`, no symlinks, `within`); a scan hands each module with a scanner (`Module::scanner`) its scanned directories — chosen by their library's type, a directory without a library going to books — or the folders of its scope inside them, and joins the modules' reports; books keeps its walk, `Measure` and its reconcile; dispatch tested with a stub module [BE]
- [ ] 3 h · Split `Covers`: core's — the folder, `write_cover`, `path_of`, the naming and deleting holds, the fallback cover — without PDFium, which books binds; a full scan deletes only the cover files no module's rows name (`Module::cover_names`) [BE]
- [ ] 2 h · Separate the audio code books and music share — `audio_tags.rs`, `mp4_chapters.rs`, `audio_tracks::media_type` — from the book scanner [BE]
- [ ] 6 h · Cargo workspace: the root package stays the server binary `bookserver_backend`; core moves to `crates/core`, its `test_support.rs` behind a `test-support` feature the other crates' dev-dependencies turn on; CI and commands.md run `cargo test --workspace` [BE]
- [ ] 1.5 h · `crates/audio`: the shared audio code [BE]
- [ ] 6 h · `crates/books`: the book models, routes, scanner, metadata and uploads; an upload into another module's directory answers 409 `uploads_not_supported` [BE]
- [ ] 1.5 h · `crates/video`: the watch rooms [BE]
- [ ] 4 h · Migrations per module: `schema_migrations` keyed by `(module, version)`, changed after the start's backup, its rows so far core's; the 33 migrations are core's, and each module numbers its own from 1 (`Module::migrations`), its new tables prefixed with its name (`music_…`) — books' keep theirs; core runs first, then each module; a database a newer module migrated stops the start only while that module is compiled in; a backup's file name carries the module [DB]
- [ ] 2 h · `LibraryType::Music` (`music`) in core, whether or not music is compiled in; retyping a library into another module's type, or deleting a library of a module other than books, answers 409 `library_has_directories` while a directory names it [BE]
- [ ] 1 h · `crates/music`: the music module, registered, with no tables, routes or scanner yet [BE]
- [ ] 3 h · `modules` table — `name` the key, `enabled` 0 or 1, no row meaning on; `GET /api/v1/modules` for any session: each compiled-in module and whether it is on; `PATCH /api/v1/modules/{name}` for admins: `enabled`; `ApiVersions::SERVED.current` raised [DB] [BE]
- [ ] 4 h · A module switched off: its routes answer 404 `not_found`, its directories are neither scanned nor watched — scanning one answers 409 `module_off` —, its libraries are left out of `GET /libraries`, and adding a directory or a library of its type answers 409 `module_off`; switched on again, its directories are watched and scanned; its rows stay either way [BE]
- [ ] 2 h · Cargo features `books`, `music` and `video` on the server, all on by default; a module compiled out is never registered; CI also builds `--no-default-features --features books` [BE]
- [ ] 0.5 h · Texts for Manage → Modules and the `module_off`, `library_has_directories` and `uploads_not_supported` errors, English and German [BE]
- [ ] 1 h · The app reads `GET /modules` and hides a switched-off module's screens [FE]
- [ ] 2 h · Manage → Modules: a switch per module [FE]
- [ ] 1 h · Check by hand: a release build with every module browses, reads, plays an audiobook, uploads and scans as before; a folder added with a music library is not scanned as books
- [ ] 0.5 h · Check by hand: music switched off and on again in the app; a `--no-default-features --features books` build starts on the same data folder

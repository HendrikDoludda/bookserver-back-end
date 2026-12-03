# Plan to read

State: in progress

A per-user list of the series someone means to read next — a standalone book through its series
of one.

## Build
- [x] 1 h · Migration: `plan_to_read` — `user_id` and `series_id`, each a foreign key `ON DELETE CASCADE`, and `added_at`, keyed by user and series — with an index by series [DB]
- [x] 2 h · `GET /series/planned`, the calling user's planned series — newest first, only those in a library, each as a library's series list sends it, with its `library_ids` —, and `PUT` and `DELETE /series/{id}/planned`, 204 either way and 404 for an unknown series; `user_id` from the session [BE]
- [x] 0.5 h · `planned` in a library's series list, in a search's series and in `GET /series/{id}` [BE]
- [x] 0.5 h · A series merge carries the merged series' plans over to the kept one, as it does reading modes [BE]
- [x] 0.5 h · Texts for Plan to read, adding, removing, a failed change and an empty list, English and German [BE]
- [ ] 2 h · Plan-to-read list, opened from its card after Continue reading in the [shortcuts](19-sidebar-and-home-shortcuts.md) of the sidebar and the home grid: the planned series as cards, each opened in the first of its libraries the app knows; opened from the sidebar in the library's place, and with the sidebar, Plan to read marked, as Continue reading is [FE]
- [ ] 1.5 h · Add to and Remove from Plan to read in a series card's menu, for every user, and a bookmark button in the series' top bar [FE]
- [ ] 0.5 h · Check by hand: a series added from its card and from its top bar shows in the list and opens from there, removing it takes it out, and another user's list stays empty

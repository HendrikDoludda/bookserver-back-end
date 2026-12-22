# Per-library permissions

State: in progress

An admin decides which libraries a member sees: all of them, as every account starts, or only the
ones ticked — a kids' library, for example. A library added later stays hidden from a restricted
member; admins see everything. What a user may not see answers 404, as if it didn't exist.

## Build
- [x] ? h · Migration: `users.all_libraries`, on for every account; `library_access` — `user_id` and `library_id`, both cascading, its key the pair —, the one user↔library table, which [download permissions](24-download-permissions.md) and [sensitive items](68-sensitive-per-user-visibility.md) build on; the view `visible_libraries`, the rule in one place [DB]
- [x] ? h · `GET` and `PUT /users/{id}/library_access` with `{"all", "library_ids"}`, admin only; an unknown library answers 400; a change is written to the security log [BE]
- [x] ? h · Books' member routes check through extractors — a library, a series, a book, a cover —; a series in several libraries shows through any of them, one in no library only to who sees everything [BE]
- [x] ? h · The libraries, books' search, the started books and the plan to read list only what the caller may see, filtered in SQL before any limit [BE]
- [x] ? h · Music's member routes and lists the same; a playlist leaves out hidden tracks, and saving its order keeps them at its end [BE]
- [x] ? h · "Libraries" in a member's menu under Manage → Users: a switch for all libraries, and a checklist [FE]
- [x] ? h · Texts for the screen, English and German [BE]
- [ ] ? h · [Checks by hand](../92-per-library-permissions-checks.md)

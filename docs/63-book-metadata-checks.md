# Book metadata — checks

## `METADATA_CONTACT`

- [ ] With both set, the server starts and its log says `OPENLIBRARY_CONTACT is left unread: METADATA_CONTACT is set`: `METADATA_CONTACT=you@example.org OPENLIBRARY_CONTACT=old@example.org cargo run`
- [ ] A contact with a character outside plain ASCII stops the server at start, naming `METADATA_CONTACT`: `METADATA_CONTACT='jürgen@example.org' cargo run`
- [ ] The older name alone still works — the server starts without the warning: `OPENLIBRARY_CONTACT=you@example.org cargo run`

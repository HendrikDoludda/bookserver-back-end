# Collaborative documents

State: not started

Editable markdown / plaintext documents on the server, private to the user who made them and
synced live between their devices. A document
is an ordered list of nodes with unique ids; edits are small append-only ops anchored to
neighbour ids, and the server serializes them into one order — deliberately not a CRDT,
because there is a central server to do the ordering.

## Build
- [ ] ? h · Schema for documents, nodes and ops, per the where-documents-live decision [DB]
- [ ] ? h · Node model: each node has a unique id and its neighbours' ids; edits anchor to those ids, never to character offsets [BE]
- [ ] ? h · Ops as one serde enum (`#[serde(tag = "type")]`, one variant per op kind), stored as text and sent over the wire unchanged — the same representation for storage, wire and sync [BE]
- [ ] ? h · Apply ops one at a time per document with a per-document lock (e.g. a `tokio::sync::Mutex` keyed by document id) — the pool runs up to 4 connections, so a transaction alone gives atomicity, not one order; concurrent edits of the same node resolve last-writer-wins [BE]
- [ ] ? h · Tombstone deleted nodes, so edits anchored to them still resolve [BE]
- [ ] ? h · Make applying an op idempotent with a client-generated op id, so an op re-sent after a flaky reconnect isn't applied twice [BE]
- [ ] ? h · History and undo from the op log: replaying it from empty rebuilds the document, and stepping back one op gives the previous state [BE]
- [ ] ? h · Endpoints to list the caller's documents, create one, read it, rename it, delete it and submit ops — the owner is the session's user, never a field of the request, and a document answers 404 `not_found` to everyone else, admins included, as a playlist does [BE]
- [ ] ? h · Push ops to each of the owner's devices with the document open, per the transport decision, over one `tokio::sync::broadcast` channel per open document, as watch rooms do (`watch_rooms.rs`) [BE]
- [ ] ? h · Editor with autosave and an offline queue that flushes in order on reconnect [FE]
- [ ] ? h · Show the edits made on another device live [FE]
- [ ] ? h · Create new documents in the app [FE]
- [ ] ? h · Check by hand: two devices of one user with the same document open see each other's edits without a refresh, edits made offline land in order after reconnecting, and another account finds no trace of the document

## Open decisions
- [ ] Where does a document live: its own `documents` table with node and op tables, or `books` rows in a `Documents` library? — blocks: the schema. Suggested: its own tables, in a `documents` module of its own that owns no library type; `LibraryType::Documents` stays only the library's label (`books` is built around an immutable file on disk).
- [ ] WebSocket or server-sent events? — blocks: pushing ops. Suggested: SSE (`axum::response::Sse`, already used by watch rooms) for fan-out plus normal POSTs for submitting ops; WebSocket (axum's `ws` feature) only if POST-per-edit latency hurts.
- [ ] Node granularity: sentence or block? — blocks: the node model. Suggested: paragraph / block for v1 — fewer ids and ops, and last-writer-wins is accepted anyway.
- [ ] Keep the whole op log, or snapshot and prune? — blocks: the schema. Suggested: keep everything for v1; documents are small.
- [ ] If same-node auto-merge is ever needed: `yrs`, `automerge`, or a hand-rolled WOOT / RGA? — blocks: nothing unless last-writer-wins proves insufficient. Suggested: leave it unchosen until then.

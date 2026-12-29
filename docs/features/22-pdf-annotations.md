# PDF annotations

State: in progress

Per-user highlights on PDFs, each with a comment or without, stored in the backend so any client can
read them back. They are private to their owner and never written into the PDF.

## Build
- [x] ? h · Schema: one table `pdf_annotations` — `id`, `user_id`, `book_id`, `page` counted from 0, the marked rectangles as shares of the page, an optional comment, `created_at` / `updated_at` — its rows going with their user and their book [DB]
- [x] ? h · Model and `FromRow` / `Insert` / `Search` / `Update` impls for the table [BE]
- [x] ? h · Endpoints to list, create, edit and delete annotations, scoped to the session's user; PDFs only, the page checked against `page_count` when there is one [BE]
- [x] ? h · Reader UI: highlight a selection or a dragged area, attach a comment, show existing annotations, delete one [FE]

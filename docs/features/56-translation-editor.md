# Translation editor

State: in progress

In Manage — in the app and the [admin web page](06-admin-web-view.md) — an admin adds languages
and fills in translations: one tab per namespace, one input box per key, with the English text
above it. Keys come from the code, so the editor can't add or delete them — except the extra count
forms a language needs.

## Build
- [x] 1 h · Migration 0026: `translations.by_admin`; the sync of the shipped files at start (`translation_seed.rs`) neither overwrites nor deletes a text with it; `ARCHITECTURE.md` says so [DB] [BE]
- [x] 1 h · The sync keeps an extra-form key (`….few`) whose base it ships with English `one` and `other`, even when no shipped file names it [BE]
- [x] 2 h · `POST /locales` and `PATCH /locales/{code}` (`AdminSession`): display name (1–200 characters), icon (an emoji, or a short id the app maps to a bundled icon; 1–32 characters, `null` clears it), enabled, default (only `true`: the default moves to the language named), sort order; a new code has a language code's shape (`de`, `pt-BR`) and isn't taken (409), and starts disabled and last; the default can't be disabled, and making one the default moves it in one transaction [BE]
- [x] 2.5 h · `PUT /locales/{code}/texts/{namespace}/{name}` — the key named as the catalog names it, as an extra form has no id before its first text — saves one text `by_admin`, keeping its English text's `{placeholders}` — an extra form those of English `other` — else 400 `placeholder_mismatch`; an extra form (zero, two, few, many) of a base with English `one` and `other` creates its key in the base's namespace and audience; English's texts, the source, are read-only (409); `DELETE` removes it — a shipped language's shipped text comes back at once, else the app shows English through the catalog's fallback; both answer the key as the editor lists it; the error texts in English and German [BE]
- [x] 1.5 h · `GET /locales/managed` (every language, disabled ones too, with "N of M translated") and `GET /locales/{code}/texts` (each key with its English text, hint and this language's text or none) [BE]
- [x] 3.5 h · Languages screen in Manage: the list with "N of M translated", Add (code, name, icon), and each language's form — name, icon, enabled, default, order — whose Translate texts opens the editor; leaving the screen after a change fetches the catalog on screen again, as saving the language setting does [FE]
- [x] 4.5 h · Editor screen: one tab per namespace, one field per key with its English text above it and the hint under it; saved on leaving the field, an emptied one deleted; a refusal shown under its field; under a count text a box for each extra form the language uses by Flutter's plural rules (`Intl.pluralLogic` over 0–200) [FE]
- [ ] 0.5 h · Check by hand: add Polish, translate a few texts, enable it, choose it in Settings and see them; "2 series" takes Polish's `few` form; a fixed German text survives a restart, and emptying it brings the shipped one back

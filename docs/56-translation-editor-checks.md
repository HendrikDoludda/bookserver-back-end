# Translation editor — checks

Stop and restart the server first — `cargo run` rebuilds it, and migration 0026 runs.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server as an admin; a new build asks for the keychain:
enter your Mac password and click Always Allow.

"Leave a field" means press Tab or click outside it. A language can't be removed afterwards:
Polski stays in the list.

## Languages

- [ ] Manage → Languages, the last entry: English with "en · the source: its texts come with the server" and "Default language"; Deutsch with "de · 466 of 466 translated" and "Offered"
- [ ] The + at the top ("New language"): Code `pl`, Name `Polski`, Icon 🇵🇱 (paste it from here) → Save: Polski is last, with "pl · 0 of 466 translated" and "Not offered"
- [ ] The same again with Code `pl`: "There's already a language with this code." shows and the form stays open; Back leaves it
- [ ] Polski's form shows "Offered" off, "Default language" off, "Order" and, at the end, "Translate texts"; English's form has no "Translate texts"

## The editor

- [ ] Polski → Translate texts: "Texts: Polski", one tab per namespace; each field shows its name, the English text above the box, the empty box and, for most, a hint under it
- [ ] Tab browse, scroll to `series_count`: four fields in the order one, few, many, other, each with the English "{count} series" above and "Under a library's name in the list of libraries; {count} is its number of series." under it; one says "For 1", few "For 2, 3, 4, 22, 23, 24 …", many "For 0, 5, 6, 7, 8, 9 …", other no "For" line
- [ ] Type and leave each: one `{count} seria`, few `{count} serie`, many `{count} serii`, other `{count} serii` — each shows a tick once left, "Saved" when hovered
- [ ] Change few to `serie` and leave it: in red under it "Keep the placeholders of the English text, the names in curly brackets, and add no others.", and a red mark beside "browse" in the tabs
- [ ] Back: "Leave without these texts?" with "Some texts weren't saved, as it says under each one's field. Leaving drops them."; Stay keeps the editor with `serie` in the field
- [ ] Few back to `{count} serie` and leave it: the tick shows, the red text and the tab's mark are gone
- [ ] Tab menu, `manage`: `Zarządzaj`; tab manage, `languages`: `Języki` — while the last one is still being typed in, Back saves it and leaves without asking
- [ ] Back to Languages: Polski shows "pl · 4 of 466 translated" (few and many have no English text to count against)

## Polish in the app

- [ ] Polski → Offered on → Save; leave Languages; Settings → Language → Polski: the user menu shows "Zarządzaj", and Manage "Języki"; the rest stays English
- [ ] The home screen: Favorites shows "2 serie", book test "1 seria", otherbookservertest "5 serii", BookserverTest "19 serii"
- [ ] Zarządzaj → Języki → Polski → Translate texts → manage, `title`: `Zarządzanie`, leave it; Back until Języki is left: Manage's title is "Zarządzanie" at once, without a restart

## German survives a restart

- [ ] Deutsch → Translate texts → manage, `languages`: change "Sprachen" to `Sprachen und Texte` and leave it
- [ ] Stop and restart the server; Deutsch → Translate texts → manage: `languages` still holds "Sprachen und Texte"
- [ ] Empty that field and leave it: "Sprachen" comes back in it, with the tick

## The form

- [ ] Polski → Default language on: "Offered" switches on with it and greys out ("The default language is always offered."); Save: Polski shows "Default language", English "Offered"
- [ ] Polski's form again: both switches greyed, "This is the default. To change it, make another language the default." under Default language
- [ ] English → Default language on → Save: English is the default again
- [ ] Polski → Order `0` → Save: Polski is first in Languages, and above English and Deutsch in Settings → Language; Order back to `3` → Save

## German

- [ ] Settings → Language → Deutsch: Verwalten → Sprachen shows "en · die Ausgangssprache: ihre Texte kommen mit dem Server", "Standardsprache", "de · 466 von 466 übersetzt", "Angeboten"; Polski's form "Angeboten", "Standardsprache", "Reihenfolge", "Texte übersetzen"; its editor "Texte: Polski" and "Für 2, 3, 4, 22, 23, 24 …"; Back with a refused text "Ohne diese Texte verlassen?" with "Bleiben" and "Verlassen"

## At the end

- [ ] Settings → Language: your own language again; then Polski → Offered off → Save

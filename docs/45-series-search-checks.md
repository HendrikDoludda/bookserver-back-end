# Series search in the library form — checks

Stop and restart the server first — `cargo run` rebuilds it.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server as an admin; a new build asks for the keychain:
enter your Mac password and click Always Allow.

Give one series an accent first: Manage → Series → any series → Name "Pokémon Test" → Save. Note
its old name; the last check sets it back.

- [ ] Manage → Libraries → any library: a field "Find a series" with a magnifier sits under "Series in this library"
- [ ] Typing part of a name — "hell" for Hellboy — leaves only the series whose names contain it, whatever the case
- [ ] "pokemon" finds "Pokémon Test", and so does "POKÉ"
- [ ] "zzz" leaves none and says "No series match."
- [ ] Tick a series while the list is narrowed, then delete the text: it is still ticked; Save, open the library again, and it is ticked there (untick it and save again if it shouldn't stay)
- [ ] The series in no library still come first, each marked "In no library"
- [ ] Settings → Language → Deutsch: the field reads "Serie suchen", and "zzz" says "Keine Serie passt."
- [ ] Manage → Series → "Pokémon Test" → its old name again → Save

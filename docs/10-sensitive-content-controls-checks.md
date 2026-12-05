# Sensitive content flag — checks

Stop and restart the server first — `cargo run` rebuilds it.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server as an admin; a new build asks for the keychain:
enter your Mac password and click Always Allow.

## A series

- [ ] Manage → Series → Vinland Saga: under its cover, a switch "Sensitive", off, with "Never looked up online." under it
- [ ] Switched on and saved, it is on when you open Vinland Saga again
- [ ] Find details online then says, in red, "This series, or a library it is in, is marked sensitive, so it is never looked up online." and lists no entries
- [ ] Switched off and saved, Find details online lists AniList's entries again

## A library

- [ ] Manage → Libraries → Favorites: a switch "Sensitive" with "Never looked up online." under it, above "Search adult entries"; switch it on and save
- [ ] Manage → Series → Vinland Saga: its switch is on and greyed out, with "Sensitive through one of its libraries." under it, and Find details online says "This series, or a library it is in, is marked sensitive, so it is never looked up online."
- [ ] The same greyed-out switch in the form Edit opens in Vinland Saga's card menu, in the Favorites library
- [ ] In Favorites' form, Fetch details online — and Re-match details online, after its question — each say "This library is marked sensitive, so its series are never looked up online." at the bottom of the window, and the form stays open
- [ ] With Vinland Saga's own switch on as well (switch Favorites off, Vinland Saga on, Favorites on again): once Favorites is switched off, Vinland Saga's switch is on and can be switched off — its own flag stayed
- [ ] Favorites and Vinland Saga both switched off again at the end

## German

- [ ] Settings → Language → Deutsch: Verwalten → Serien → Vinland Saga shows "Sensibel" with "Wird nie online nachgeschlagen."; with Favorites switched on, "Sensibel durch eine ihrer Bibliotheken.", and Details online suchen says "Diese Serie oder eine ihrer Bibliotheken ist als sensibel markiert, deshalb wird die Serie nie online nachgeschlagen."; Favorites' form (Verwalten → Bibliotheken) says "Diese Bibliothek ist als sensibel markiert, deshalb werden ihre Serien nie online nachgeschlagen." after Details online abrufen

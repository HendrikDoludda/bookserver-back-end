# Volume descriptions from more sources — checks

Stop and restart the server first — `cargo run` rebuilds it.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — signed in to this server as an admin.

Add the test copies: Manage → Folders → Add folder, with the full path of
`~/Documents/BookserverTest/More volume sources` and "A new library receives its series" off. Then
Manage → Libraries → New library three times, ticking the series under "Series in this library":
a Books library with "Harry Potter" (the one with 3 books — 86's copies make another), a Manga
library with "The Twelve Kingdoms", and a Comics library with "B.P.R.D.". Find details online is in
a series' form: Edit in its card's menu. Wikidata answers every 7 s without a contact (Manage →
Online sources → Your contact), so the books take their details up to a minute after a match; open
the series again to see them.

## Wikidata through another source's id

- [ ] Harry Potter: Find details online, Online source Open Library, search "Harry Potter and the Philosopher's Stone", use J. K. Rowling's from 1997. Book 01 is then named "Harry Potter and the Philosopher's Stone" and 03 "Harry Potter and the Prisoner of Azkaban", each with a description from Wikipedia ("… is a fantasy novel by British author J. K. Rowling…")
- [ ] Book 02 keeps its own name "Harry Potter 02 (test file)" and its description "Own description from the file: it must stay."
- [ ] The server's log says `Books of series … took their volume's details from wikidata: 2 a name, 2 a description`
- [ ] The Twelve Kingdoms: Find details online through AniList, use "The Twelve Kingdoms: Sea of Shadow" (1992). v05 is then named "Sea God in the East, Vast Sea in the West" and v08 "The Aspiring Wings", both still without a description — v05's Wikipedia link only redirects to the series' article — and the log says `… took their volume's details from wikidata: 2 a name, 0 a description`

## Open Library per volume

- [ ] B.P.R.D.: Find details online through Wikidata, use "B.P.R.D.: Plague of Frogs" — Wikidata has no item named B.P.R.D. alone; this only makes the series matched. Volume 1's description then starts "The Hollow Earth, by Mike Mignola, Chris Golden, Tom Sniegoski, and Ryan Sook", and the log says `… took their volume's details from openlibrary: 0 a name, 1 a description`

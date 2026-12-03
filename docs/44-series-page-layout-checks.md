# Series page layout — checks

No server change in this step: a server restarted for 45's checks is current.

Run the app on this Mac — [`run-macos`](../../bookserver-front-end/docs/run-deploy/local.md#commands)
in the app's folder — and on a phone: the iOS simulator or an Android emulator counts
([`run-device`](../../bookserver-front-end/docs/run-deploy/local.md#commands)); a new build asks for
the keychain on the Mac: enter your Mac password and click Always Allow.

## On the desktop

- [ ] Harry Potter (every detail): its cover on the left, "Harry Potter" in large type beside it, the years, score, authors, description, tags and the source under the name; then "Volumes" over a line, and the books under it
- [ ] A series without details — "Decimal Test", from the PDFs in `~/Documents/BookserverTest`, unless it was matched online: its cover and name alone, then "Volumes"
- [ ] A series with a long description: four lines and More; More shows it whole, Less cuts it again
- [ ] Hellboy BPRD opened from a Comics library — Manage → Libraries → New library, type Comics, tick "Hellboy BPRD", Save, if you have none — heads its books "Issues"
- [ ] The sort and filter button → Finished, in a series you haven't finished a book of: the header stays, "No books match these filters." under it, with Clear filters, which brings the books back
- [ ] Narrow the window below 600 wide: the cover moves above the name

## On the phone

- [ ] The same series: the cover above its name and details, "Volumes" or "Issues" and the line under them, then the books
- [ ] Settings → Language → Deutsch: "Bände" over Harry Potter's books, "Ausgaben" over Hellboy's

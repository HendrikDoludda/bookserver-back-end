# Own series scores — checks

Restart the server first — [`run`](run-deploy/local.md#commands); it rebuilds with the scores.
Then, in the app's folder, run `flutter run -d macos`. You need a second user, signed in on another
device such as a phone or the Android emulator; a member is enough. Without one, sign out and in
again on this Mac, but signing out deletes this Mac's downloads. Below, "you" is the Mac's user
and "the other user" is the second one; X is a series both of you open.

- [ ] You open X: under its name, "Give a score". Tap it and pick 8: it turns into "Your score 8/10", with "Users' average 8/10 · 1 score" beside it. If X has a match, the online source's "Score N/100" still shows further down, apart from these
- [ ] The other user opens X: "Give a score" and "Users' average 8/10 · 1 score". They pick 7: "Your score 7/10" and "Users' average 7.5/10 · 2 scores"
- [ ] You open X again: "Your score 8/10" and "Users' average 7.5/10 · 2 scores"
- [ ] Switch the app to Deutsch: "Deine Wertung 8/10" and "Schnitt aller Benutzer 7,5/10 · 2 Wertungen". The 1–10 dialog is titled "Deine Wertung", and Remove is "Wertung entfernen"
- [ ] Tap "Your score 8/10": 8 is marked. Cancel changes nothing. Remove score turns it back into "Give a score", with "Users' average 7/10 · 1 score". Then give X an 8 again
- [ ] In X's library, Sort and filter → Your score: X first, then every series you didn't score, by name. Ascending: still X first, the unscored still last. Score a second series 3, then: Descending puts X before it, Ascending puts it before X, and the unscored stay last both ways
- [ ] A merge can't be undone, so pick two series you would merge anyway (a series split in two by its file names), or leave this check open until you have such a pair. Call them Y, which goes, and Z, which stays. You give Z a 9 and Y a 2; the other user gives only Y a 6. Long-press Y → Edit → Merge into another series → Z: the question says scores and places on Plan to read move too. Merge. Z then shows "Your score 9/10" (the kept series' score wins) and "Users' average 7.5/10 · 2 scores"; the other user sees "Your score 6/10" on Z

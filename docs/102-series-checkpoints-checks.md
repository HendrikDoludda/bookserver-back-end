# Series checkpoints — checks

Do [78's checks](78-safe-schema-upgrades-checks.md) first: their restart applies migration 0030,
which holds the checkpoints. Then, in the app's folder, run `flutter run -d macos`.

Test books: in Finder, in a folder one of your libraries scans, duplicate a CBZ of at least six
pages three times and a novel EPUB (one that scrolls, not a comic EPUB) once, and name the copies
`Checkpoint Test v01.cbz`, `Checkpoint Test v02.cbz`, `Checkpoint Merge v04.cbz` and
`Checkpoint Test v03.epub`. About 15 s later the library holds the series "Checkpoint Test",
volumes 1 to 3, and "Checkpoint Merge", volume 4.

- [ ] As an admin, open Checkpoint Test: two tabs sit under the header, "Volumes" and "Checkpoints". Checkpoints shows "Add checkpoint" over "This series has no checkpoints yet."
- [ ] Add checkpoint: Book offers Volume 1 and Volume 2, not Volume 3. Page 99 says "A checkpoint lies on a page of its volume, from 1 to its last." under Page, and an empty Name says "A name needs 1 to 200 characters."
- [ ] Add "Arc A" in Volume 2, page 3, description "It starts here", Arc "None: it starts an arc". The tab shows it with "Volume 2, page 3" and the description
- [ ] Open Volume 1, turn to page 4 and tap the flag in the reader's bar, "Add checkpoint": the dialog says "On page 4" and offers Arc A. Name "Sub B", Arc "Arc A", Save: "Checkpoint added." Back on the tab, Sub B lies indented beneath Arc A, though it starts earlier
- [ ] Open Volume 3, scroll into a later chapter and tap the flag: the dialog says "Where the text on screen starts". Name "Arc C", Save. The tab lists Arc A, Sub B, Arc C — Arc C with "Volume 3" alone, no page
- [ ] Tap Arc C: Volume 3 opens with the same paragraph at the top. Tap Sub B: Volume 1 opens on page 4
- [ ] Edit Arc A: Arc is greyed out, with "It has sub-arcs, so it stays an arc." Edit Arc C: it has no Page field
- [ ] On Checkpoint Merge's tab, add "Arc M" in Volume 4, page 2. Then Edit series on Checkpoint Merge → Merge into another series → Checkpoint Test. Checkpoint Test's tab now lists Arc M too, with "Volume 4, page 2". Edit it and choose Arc "Arc A": it moves beneath Arc A, after Sub B
- [ ] Sign in as a member (or on another device): Checkpoint Test's tab lists the same checkpoints in the same order, with no Add, Edit or Remove; a tap opens the place as it did for you. A series without checkpoints shows "Volumes" over a line, without tabs
- [ ] Back as the admin, switch to Deutsch: the tabs "Bände" and "Checkpoints", "Checkpoint hinzufügen", Arc "Keiner: Er beginnt einen Arc"; in Volume 1's reader the flag's dialog "Auf Seite …" (Abbrechen); Entfernen beside Arc A asks "Arc A entfernen?" with "Seine Unter-Arcs werden mit entfernt: Sub B, Arc M." (Abbrechen). Switch back to English
- [ ] Remove beside Arc A asks "Remove Arc A?" and says "Its sub-arcs go with it: Sub B, Arc M." Cancel keeps all three. Remove again and confirm: all three go; Arc C stays
- [ ] Add "Arc D" in Volume 2, then from Volume 1's reader "Sub E" and "Sub F", both under Arc D. Remove beside Sub F removes it without asking. In Finder, move `Checkpoint Test v02.cbz` to the Desktop; some 15 s later Reload the series: Arc D is gone and Sub E shows as an arc — flag, not indented

Afterwards, move the copies — the one on the Desktop too — to the Trash, and delete the empty
series Checkpoint Test under Edit series.

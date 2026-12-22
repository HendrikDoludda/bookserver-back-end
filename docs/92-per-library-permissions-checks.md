# 92 — checks by hand

Restart the server first: it adds the new table, and the app needs API version 17. Sign in as an
admin on one device and as a member on another.

- [ ] Before any change, the member still sees every library.
- [ ] Manage → Users: a member's menu has "Libraries", an admin's doesn't.
- [ ] "All libraries" off, one library ticked: after a reload the member sees only that one.
- [ ] The member's search finds nothing from a hidden library, neither books nor music.
- [ ] Continue reading and Plan to read leave out books of a hidden library, and show them again once it is ticked.
- [ ] A playlist with tracks of a hidden music library leaves them out; reordered, then the library ticked again, it still has them, at the end.
- [ ] A library added now stays hidden from the member until it is ticked.
- [ ] "All libraries" on again brings everything back.

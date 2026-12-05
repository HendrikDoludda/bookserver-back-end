# Bulk upload — checks

## Dropping files on the Mac

The server and the app with step 8, signed in as an admin: Manage → Upload, files dragged from
Finder unless a check says otherwise.

- [ ] Twenty CBZs of one series dropped onto the screen, one of them already in the folder: while they are over it the screen says "Drop the files to add them", gone once they drop; all twenty get a line, and the one already there says "A file with this name is already there. …"
- [ ] Upload sends the nineteen, each ending "Uploaded as …"; after renaming the twentieth, Upload sends it too, and some 15 s later all twenty show in the series
- [ ] Files dragged over the screen and taken away again: the note goes with them, and nothing joins
- [ ] A folder dropped together with two CBZs: the CBZs join, and "1 folder was left out. Drop the files inside it instead." shows
- [ ] While files go up, files dragged over the screen show no note and don't join
- [ ] A CBZ dragged from VS Code's file list joins and uploads; while the screen is open, a dated folder in `~/Library/Containers/com.hendrikdoludda.bookserver/Data/tmp/Drops/` (Finder → Go → Go to Folder…) holds a copy of it, and once the screen is closed that folder is empty

## The Linux build

With Docker Desktop started, in the app's folder: `build-linux` from the app's
[linux.md](../../bookserver-front-end/docs/run-deploy/linux.md#commands). It publishes nothing.

- [ ] The build passes: it now compiles `desktop_drop`'s Linux code

# File upload & ingestion — checks

Commit and push step 5 first: the run builds what GitHub has. Then, on GitHub, the server's
repository → Actions → Release → Run workflow, branch `master`. A run by hand only tests and
packages: a release is made from a version tag alone.

## Windows with fs4

- [ ] `test (windows-latest)` passes
- [ ] `package (windows-x64)` passes

## Uploading in the app

The server and the app with step 7, signed in as an admin: Manage → Upload.

- [ ] A CBZ of a series you have, into a new folder typed inside the series' folder (`Berserk/Extras`): before Upload the screen says "Into Berserk/Extras. New folders: Extras" and the file "Joins Berserk …"; after it, "Uploaded as Berserk/Extras/…", and some 15 s later the book shows in its series
- [ ] A badly named file (`scan_0003.cbz`) says "Starts the new series scan_0003"; renamed after the series' other files it says "Joins …", and arrives under the new name
- [ ] A file whose name is already in the folder says "A file with this name is already there. …" and isn't sent, while the other files picked with it go up
- [ ] A folder of page images with a `ComicInfo.xml`, uploaded into a new folder, becomes one book after the scan
- [ ] Settings → Language → Deutsch: every text of Manage → Upload and of its Browse is German
- [ ] On the Android phone, a large CBZ: "Preparing the files…" shows while the phone copies it, then its line
- [ ] On Linux, if a desktop is at hand: Add files opens the desktop's file chooser

## Where files go

- [ ] An SMB share added as a folder on the Mac: a CBZ uploaded into it arrives and shows in its series
- [ ] An exFAT drive added as a folder: a CBZ arrives, and the same name uploaded again is refused as taken
- [ ] A 2 GB PDF from the app on your other Mac, through `tailscale serve`: it arrives whole and opens
- [ ] The phone locked while a large file goes up: once unlocked, its line says why it stopped ("Can't reach the server. …" or "The upload broke off …"), Upload sends it again, and no hidden `.bookserver-upload-…` file is left in the folder (Finder shows hidden files with ⌘⇧.)
- [ ] A nearly full drive: the screen warns "These files need …, but only … is free there." before Upload, and a file that doesn't fit says "There isn't enough free space for this file on the drive." with nothing of it left in the folder

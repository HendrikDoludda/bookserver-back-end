# 132 Own video library: your checks

Update the server first, then the app: this app needs API version 38.

- [ ] Manage → Add folder: add a Movies and a Shows folder. Once the scan is done, both libraries stand on Home and in the sidebar, with the titles, seasons and episode numbers right.
- [ ] Play a film, jump around in it, stop, and resume on another device: it goes on at the same place, and Continue watching on top of Home shows it.
- [ ] Watch an episode to its end: it is marked watched, and the next one is offered.
- [ ] Play a film for more than 15 minutes, pause it for more than 15 minutes, then play on and jump: it never stops with an error.
- [ ] Play a 4K film, and for one you have in two files choose the other under ⋮ → Version: it goes on at the same place.
- [ ] Subtitles inside a file and in a `.srt` beside it show, umlauts included, also from an old `.srt` that isn't UTF-8 if you have one.
- [ ] Search for a movie, a show and an episode by title.
- [ ] Watch together on your own film with a second account on another device.
- [ ] An account without access to the Movies library sees it neither on Home nor in the search.

Details from TMDB:

- [ ] Make a free account at themoviedb.org and an API key under Settings → API. Enter it in the app under Manage → Online sources → TMDB, nowhere else. The pass starts by itself, and the line under TMDB counts up.
- [ ] A well-known film and show have a description, cast with pictures, genres, a rating, and a poster where the folder has none; the episodes have their titles and pictures.
- [ ] Your own poster beside a film is still the one shown.
- [ ] Manage → Online sources → Titles without details: the titles in it really are ones TMDB can't know for sure. Find one its entry by hand.
- [ ] Forget the details of a film, scan, and look again: it stays without them.
- [ ] Change the language to German or English: after the pass, titles and descriptions come in it, and the search finds a film by both its titles.
- [ ] A show with specials: the specials have the right titles.
- [ ] TMDB's logo and notice stand under the details, and Page on IMDb opens the right title.
- [ ] An account that is no admin has neither Find details nor Forget details.
- [ ] Mark a Movies library as sensitive, then put a new film into it: it gets no details, and isn't in the list of titles without any.

Details from TVmaze:

- [ ] Before you enter a TMDB key, or after removing it: Manage → Online sources → switch on Look up shows at TVmaze too. The pass starts, and well-known shows get their details, cast, pictures and episode titles, in English.
- [ ] Details from TVmaze and its licence stand under such a show, and the first opens the show's page there; TMDB's logo isn't shown.
- [ ] Titles without details: look how many of your shows with a German title are left.
- [ ] Enter the TMDB key: after the pass, those shows have TMDB's details, in your language. One TMDB has no certain entry for keeps TVmaze's.
- [ ] Find details on a show offers TMDB and TVmaze, on a film TMDB alone. An entry chosen by hand is still there after the next scan.
- [ ] Switch TVmaze off: the details already here stay.

Conversion:

- [ ] Manage → Conversion names VideoToolbox. Choose All videos, 4K too for the next checks.
- [ ] Play a real 4K film on the phone, if possible away from home, and choose 4 Mbit/s under ⋮ → Quality: it goes on at the same place, and Info says why it is converted.
- [ ] The same with an HDR film: bright and dark scenes look natural, neither washed out nor too dark.
- [ ] Jump far ahead, back, and close to the end: it goes on within a few seconds each time.
- [ ] Resume a converted film in the middle: the picture is there after a few seconds.
- [ ] Pause a converted film for more than an hour, then play on.
- [ ] Two films converted at once on two devices: both run smoothly; Manage → Conversion lists both, and Stop ends one.
- [ ] A film with TrueHD sound on Android or Windows, if you have both: it has sound, and Info says only the sound is converted.
- [ ] A film with Blu-ray subtitles (PGS) at a lower quality: the subtitle chosen is drawn into the picture.
- [ ] After the last film is closed, Activity Monitor shows no `ffmpeg`, and the folder `conversions` in the data folder is empty.

Uploads, as an admin under Manage → Upload:

- [ ] From the computer, upload a film into the Movies folder, with a subtitle and a poster in one go: each line says what the file becomes, and about 15 seconds after the last one the film is in the library with both.
- [ ] From the phone, upload an episode: its show, season and number are right in the list and later in the library.
- [ ] Give an episode a name without a number: it is refused with the reason, and renaming it in the list fixes it.
- [ ] Add a subtitle whose film isn't there: the line says it belongs to no video yet, and it can still be uploaded.
- [ ] Stop an upload of a large film halfway: the folder holds nothing of it, and the same film uploads again from the start.
- [ ] Upload a book as before: its line still names its series and volume.

Docker image, on the work Mac, before or after the next release:

- [ ] Build it as in `docs/run-deploy/docker.md`, step 9: it starts, scans a film, and converts one on the processor.

On the DS220+, after a release with the new image:

- [ ] Follow `docs/run-deploy/synology.md`; say where a step doesn't match what you see, above all whether `tailscale serve` works there.
- [ ] The container's log names VAAPI as what converts pictures.
- [ ] A scan of your films ends without the container being stopped for lack of memory.
- [ ] A 4K film plays as it is, and the processor stays nearly idle in DSM's Resource Monitor.
- [ ] A 1080p film at a lower quality runs smoothly.
- [ ] An upload arrives in the folder on the NAS.

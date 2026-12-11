# Volume descriptions from more sources

State: blocked

**Blocked:** the Comic Vine task waits on 86's Metron and Comic Vine task, which waits for Comic Vine's live answers at 65's checks.

Online volume descriptions come only from Wikidata, and only for a series matched through it
([86](86-volume-descriptions.md)). These sources describe the volumes of series matched elsewhere,
and volumes Wikidata has nothing for — always only filling a book without a description.

## Build
- [x] 2 h · A matched series' volumes are described by three sources in turn, each asked only for the volumes still unfilled: its match's own volumes, then Wikidata found through its match's id, then Open Library by title; a source that fails leaves the next to run; Manga, Books and Comics series may use Wikidata and Open Library for this whatever their match; the fill pass lists every matched series with an unfilled numbered book [BE]
- [x] 4 h · Wikidata for every series: a series matched through AniList, MangaUpdates, Comic Vine or Open Library takes as its Wikidata item the one item holding its match's id — P8731 as is, P11149 its number in base 36, P5905 `4050-` and its id, P648 the work, whose item's part-of-the-series (P179) statements of the best rank then name the series, one item only; none when no item or two hold it, never one found by name; that item's parts describe its books as 86's Wikidata task does [BE]
- [ ] 1 h · Manga libraries may use Comic Vine: `providers_for(Manga)` lists it after Wikidata; its volumes' descriptions come with 86's Comic Vine task [BE]
- [x] 4 h · Open Library per volume: a book still without a description searches Open Library, once per series, for its series' name in English (`language=eng`); a work counts only when its title is that name with the book's volume number — `B.P.R.D. Volume 1`, `Vinland Saga, Vol. 4`, a subtitle after `:` allowed, no other word between, so an omnibus's `Book 7` counts as none — and one of its authors holds every word of one of the series' authors; the first such work's description fills the book's [BE]

## Missing information
- [ ] Whether Comic Vine lists English manga volumes as issues with descriptions — answered by: a live call with the admin's Comic Vine key, at 65's checks

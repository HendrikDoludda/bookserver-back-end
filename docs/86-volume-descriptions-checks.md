# Volume descriptions — checks

On your server, in the app, never with curl. Put this build on the server first: a new release
([release.md](run-deploy/release.md)), or this tree run there ([local.md](run-deploy/local.md)). Your
Metron token and Comic Vine key stay set under Manage → Online sources.

Use a Comics library holding series you have as numbered issues or volumes (`Saga #1`, `Saga 012`)
whose files carry no description of their own, and give one book of each series a description by hand
first (Edit in its menu). The books fill in the background: Metron asks one issue every 3.5 s, Comic
Vine one page of 100 issues every 20 s. Open the series again after a minute or two.

## Metron

- [ ] Edit a comics series → Find details online → Online source Metron, and use the right series. Its numbered books then show their issue's description under Info, and their cards the issue's name: a collection's title such as "Volume One", else its story titles
- [ ] The book you described by hand keeps its description, and a title set by hand stays
- [ ] The server's log says `Books of series … took their volume's details from metron: … a name, … a description`
- [ ] A book whose issue has a description on metron.cloud but got none: note the series and the issue number here

## Comic Vine

- [ ] Another comics series, through Comic Vine: its numbered books show their issue's description — ending before any "Collected in" list — and its name
- [ ] The book you described by hand keeps its description
- [ ] The server's log says `Books of series … took their volume's details from comicvine: … a name, … a description`
- [ ] A book whose issue has a description on comicvine.gamespot.com but got none: note the series and the issue number here

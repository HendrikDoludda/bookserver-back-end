# Theming & branding

State: blocked

**Blocked:** waits for the colour plan — colours, fonts, corner radius and logo.

The app's look — corner radius, light and dark colour schemes, fonts, spacing — plus its name,
logo and favicon live in one place, the app's `theme.dart`, which the apps and the
[admin web page](06-admin-web-view.md) share; components only ever read from it. Re-skinning is
then one edit, not a change to every screen.

## Build
- [ ] 2.5 h · Design tokens in `theme.dart`: border radius, colours for light and dark, fonts, spacing [FE]
- [ ] 1.5 h · App name, logo and favicon in the same place; the web page's favicon and manifest from them [FE]
- [ ] 1 h · Components read the theme's tokens, never hard-coded colours, sizes or fonts [FE]
- [ ] 0.5 h · [16](16-epub-reading-improvements.md)'s dark-page rule — the app's text colour on a dark page, no book backgrounds — checked against the new colours [FE]
- [ ] 0.5 h · Check by hand: changing one token changes every screen, light and dark swap the full palette, and a new app name shows up everywhere, including the browser tab

## Missing information
- [ ] The style and colour scheme the design tokens hold — answered by: you

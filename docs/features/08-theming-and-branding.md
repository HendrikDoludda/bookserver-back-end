# Theming & branding

State: blocked

**Blocked:** the name-and-logo task waits for the logo.

The app's look — corner radius, light and dark colour schemes, fonts, spacing — plus its name,
logo and favicon live in one place, the app's `theme.dart`, which the apps and the
[admin web page](06-admin-web-view.md) share; components only ever read from it. Re-skinning is
then one edit, not a change to every screen.

## Build
- [x] 2.5 h · Design tokens in `theme.dart`: the highlight — cyan `#22D3EE` on dark, orange `#EA580C` on light, black on both — text and buttons in `#B13B0A` on light, every surface and outline a solid neutral gray, Material's red for errors; the cards' radius and border; the platform's fonts and Material's other radii kept; the web manifest's colours from them [FE]
- [x] 2 h · Cover cards: a solid gray card with a thin highlight border round the cover, the name and the count; the finished check on a highlight circle; the read bar in the highlight [FE]
- [x] 1 h · The other highlights: ticked boxes, switches that are on, a shortcut's icon and the reader's Next button [FE]
- [x] 1 h · A test keeps colours out of every file but `theme.dart`, except the QR code, a fixed-layout page's paper and an EPUB's own colours [FE]
- [x] 0.5 h · [16](16-epub-reading-improvements.md)'s dark-page rule — the app's text colour on a dark page, no book backgrounds, a link in the app's colour on either page — checked against the new colours [FE]
- [x] 0.5 h · Check by hand: light and dark in the app and the web page — cards, checks, read bars, ticked boxes, switches and Next in the highlight — and one token changed in `theme.dart` changing every screen
- [ ] 1.5 h · App name, logo and favicon in the same place; the web page's favicon and manifest from them [FE]
- [ ] 0.25 h · Check by hand: the logo and the app's name everywhere, the browser tab included

## Missing information
- [ ] The logo — answered by: you

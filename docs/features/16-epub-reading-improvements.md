# EPUB reading improvements

State: not started

A flowing EPUB shows as its book designs it — its stylesheet and fonts, with a switch back to the
app's plain style — and the reader shows the book's own printed page while scrolling.

## Build
- [ ] 3 h · Read a flowing book's stylesheets once per book with the fixed-layout reader's parser (`BookStyles` in `epub_layout.dart`: tag, class and id selectors, `@import`, `@font-face`), and find the declarations each element of a block matches [FE]
- [ ] 4 h · Give a block's elements those declarations as styles `HtmlWidget` applies (`customStylesBuilder`): font family, size, weight and style, colour per the colours decision, text alignment and indent, margins, padding and borders, and an image's width; the reader's font size still scales them [FE]
- [ ] 2 h · Load a flowing book's `@font-face` fonts from its archive, as the fixed-layout reader does [FE]
- [ ] 2 h · The gap above a block from the margins the book gives it and the block before it, instead of one line for every block; the height guesses use the same gaps [FE]
- [ ] 2 h · An `aside`, or a `div` with a border or a background of its own, stays one block, so a box keeps its frame [FE]
- [ ] 1 h · A switch in the reader bar between the book's style and the app's plain style, kept on the device [FE]
- [ ] 2 h · The status line shows the book's own page at the top of the screen — "page 15 of 208" — from its `epub:type="pagebreak"` marks, when it has them [FE]
- [ ] 0.5 h · Texts for the switch and the page line, English and German [BE]
- [ ] 0.5 h · Check by hand with the anime cookbook: titles centred in the book's fonts and colours, tight ingredient lists, framed boxes, a portrait photo at 70 % width, the page line following the printed pages, and the switch back to the plain style

## Open decisions
- [ ] The book's colours on a dark page: its near-black text (`#0a161a`) can't be read on black — blocks: the colours in the styles task. Suggested: decided with [08](08-theming-and-branding.md)'s dark mode; until then a dark page keeps the app's text colour.

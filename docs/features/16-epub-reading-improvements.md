# EPUB reading improvements

State: in progress

A flowing EPUB shows as its book designs it — its stylesheet and fonts, with a switch back to the
app's plain style.

## Build
- [x] 3 h · Read a flowing book's stylesheets once per book with the fixed-layout reader's parser (`BookStyles` in `epub_layout.dart`: tag, class and id selectors, `@import`, `@font-face`), and find the declarations each element of a block matches, in cascade order, kept to what `HtmlWidget` can read [FE]
- [x] 1 h · Rules inside `@media screen` or `@media all` apply — print, Kindle (`amzn-*`) and conditional queries stay dropped; fixed-layout pages too [FE]
- [x] 2 h · A book's chapters are opened and split in a background isolate, so reading its styles never stalls the screen [FE]
- [x] 4 h · Give a block's elements, the body's included, those declarations as styles `HtmlWidget` applies (`customStylesBuilder`): font family, size, weight and style, colour — on a dark page the app's text colour and no backgrounds — text alignment, a positive indent, margins, padding and borders, and an image's width; the reader's font size still scales them [FE]
- [x] 2 h · Load a flowing book's `@font-face` fonts from its archive, as the fixed-layout reader does, before its first block shows [FE]
- [x] 2 h · The gap above a block from the margins the book gives it and the block before it, instead of 1 em for every block — a hidden block none; the height guesses use the same gaps [FE]
- [x] 0.25 h · The gaps follow the system's text size, as the text does [FE]
- [x] 0.5 h · An empty block element — the cookbook's `<p class="groupa"/>` — makes no block of its own; its anchors land on the next block [FE]
- [x] 2 h · An `aside`, or a `div` with a border or a background of its own, stays one block, so a box keeps its frame [FE]
- [x] 1 h · A switch in the reader bar between the book's style and the app's plain style — today's look — kept on the device, the book's style until switched [FE]
- [x] 2 h · Each block knows the printed page it starts on, from the book's `epub:type="pagebreak"` marks, and the reader follows the one at the top of the screen [FE]
- [x] 0.25 h · A flowing book shows no status line: the printed page stays hidden [FE]
- [x] 0.5 h · Texts for the switch, English and German [BE]
- [x] 0.25 h · `reader.page_label` leaves the English and German texts and the app's built-in English [BE]
- [x] 0.5 h · A picture's `title` shows in the app's own tooltip, in its theme (`_BookFactory.buildTooltip`) [FE]
- [x] 0.5 h · A book's `file:` and `asset:` pictures, in its text or behind it, show nothing, as one from the internet doesn't: a book shows only the pictures it holds [FE]
- [x] 0.5 h · Check by hand with the anime cookbook: titles centred in the book's fonts and colours, tight ingredient lists, framed boxes, a portrait photo at 70 % width, readable in dark mode, the switch back to the plain style, and no line under the text

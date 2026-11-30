//! A provider's text as plain text: what is stored and sent is never markup.

/// `text` without its HTML tags — a `<br>` or `<p>` becomes a line break — with HTML entities
/// decoded, trimmed, each line's end trimmed and at most one empty line in a row; `None` when
/// nothing is left.
pub fn plain_text(text: &str) -> Option<String> {
    tidy(&decode_entities(&without_tags(text, |_| true)))
}

/// `text` trimmed, each line's end trimmed and at most one empty line in a row; `None` when
/// nothing is left.
pub fn tidy(decoded: &str) -> Option<String> {
    let mut lines: Vec<&str> = Vec::new();
    for line in decoded.lines().map(str::trim_end) {
        let follows_empty = lines.last().is_none_or(|last| last.is_empty());
        if !(line.is_empty() && follows_empty) {
            lines.push(line);
        }
    }
    let joined = lines.join("\n");
    let trimmed = joined.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Markdown `text` as plain text: everything from its first rule on is left out — Open Library
/// and MangaDex append other editions, links and notes there — a link is its text, a link's
/// definition line goes, and so do the `*` marking emphasis and a `\` before punctuation; then as
/// `plain_text`, but a `<name>` is a tag only when it names an HTML element.
pub fn markdown_text(text: &str) -> Option<String> {
    let mut kept: Vec<&str> = Vec::new();
    for line in text.lines() {
        if is_rule(line) {
            // Only a line of `-` right under a line of text underlines it, as a heading.
            let underline = line.trim_start().starts_with('-')
                && kept.last().is_some_and(|last| !last.trim().is_empty());
            if underline {
                continue;
            }
            break;
        }
        if !is_link_definition(line) {
            kept.push(line);
        }
    }
    let text = without_escapes(&without_emphasis(&without_links(&kept.join("\n"))));
    tidy(&decode_entities(&without_tags(&text, |name| {
        HTML_ELEMENTS.contains(&name)
    })))
}

/// The HTML elements a description's markup is made of. In Markdown a `<name>` outside them is
/// text: MangaDex writes a character's code name as `<Twilight>`.
const HTML_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "big",
    "blockquote",
    "br",
    "center",
    "cite",
    "code",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "font",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
];

/// One run of `*` in a line of Markdown: where it starts, how many, and whether it can open or
/// close an emphasis.
struct Run {
    start: usize,
    len: usize,
    opens: bool,
    closes: bool,
}

/// `text` without the runs of one to three `*` that mark emphasis: each opening right before a
/// word and closed, on the same line, by as many right after one. A `*` between spaces, inside a
/// word or after a `\` stays.
fn without_emphasis(text: &str) -> String {
    text.split('\n')
        .map(line_without_emphasis)
        .collect::<Vec<_>>()
        .join("\n")
}

fn line_without_emphasis(line: &str) -> String {
    let characters: Vec<char> = line.chars().collect();
    let at_edge = |character: Option<char>| {
        character.is_none_or(|character| !character.is_alphanumeric() && character != '*')
    };
    let mut runs: Vec<Run> = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        let escaped = index > 0 && characters[index - 1] == '\\';
        if characters[index] != '*' || escaped {
            index += 1;
            continue;
        }
        let start = index;
        while characters.get(index) == Some(&'*') {
            index += 1;
        }
        let before = start.checked_sub(1).map(|before| characters[before]);
        let after = characters.get(index).copied();
        runs.push(Run {
            start,
            len: index - start,
            opens: after.is_some_and(|after| !after.is_whitespace()) && at_edge(before),
            closes: before.is_some_and(|before| !before.is_whitespace()) && at_edge(after),
        });
    }

    let mut dropped = vec![false; characters.len()];
    let mut openers: Vec<usize> = Vec::new();
    for (index, run) in runs.iter().enumerate() {
        let opener = openers
            .iter()
            .rposition(|&opener| runs[opener].len == run.len)
            .filter(|_| run.closes && run.len <= 3);
        if let Some(position) = opener {
            let opener = &runs[openers[position]];
            openers.truncate(position);
            for pair in [opener, run] {
                dropped[pair.start..pair.start + pair.len].fill(true);
            }
        } else if run.opens {
            openers.push(index);
        }
    }
    characters
        .into_iter()
        .zip(dropped)
        .filter_map(|(character, dropped)| (!dropped).then_some(character))
        .collect()
}

/// Three or more of the same `-`, `*` or `_`, and nothing else.
fn is_rule(line: &str) -> bool {
    let line = line.trim();
    let mut marks = line.chars();
    marks.next().is_some_and(|mark| {
        matches!(mark, '-' | '*' | '_') && line.len() >= 3 && marks.all(|other| other == mark)
    })
}

/// `[label]: address`, which gives a reference link its address.
fn is_link_definition(line: &str) -> bool {
    line.trim_start()
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
        .is_some_and(|(label, _)| !label.is_empty() && !label.contains(['[', ']']))
}

/// `text` with each `[label](address)` and `[label][reference]` replaced by its label. A `[` that
/// starts no link stays.
fn without_links(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        plain.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let link = after
            .find(']')
            .filter(|&end| !after[..end].contains(['\n', '[']))
            .and_then(|end| Some((&after[..end], after_target(&after[end + 1..])?)));
        match link {
            Some((label, beyond)) => {
                plain.push_str(label);
                rest = beyond;
            }
            None => {
                plain.push('[');
                rest = after;
            }
        }
    }
    plain.push_str(rest);
    plain
}

/// What follows a link's `(address)` or `[reference]` right after its label; `None` when none
/// follows. An address may hold brackets of its own, as Wikipedia's do.
fn after_target(text: &str) -> Option<&str> {
    let (open, close) = match text.chars().next()? {
        '(' => ('(', ')'),
        '[' => ('[', ']'),
        _ => return None,
    };
    let mut depth = 0;
    for (index, character) in text.char_indices() {
        if character == '\n' {
            return None;
        }
        if character == open {
            depth += 1;
        } else if character == close {
            depth -= 1;
            if depth == 0 {
                return Some(&text[index + 1..]);
            }
        }
    }
    None
}

/// `text` without the `\` that keeps a punctuation mark from being read as Markdown.
fn without_escapes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        let escaped = characters.next_if(|next| character == '\\' && next.is_ascii_punctuation());
        plain.push(escaped.unwrap_or(character));
    }
    plain
}

/// `text` with every tag left out whose name, lowercased, `is_tag` takes — and every comment. A `<`
/// that opens no tag — `a < b`, one never closed, or a name `is_tag` refuses — stays.
fn without_tags(text: &str, is_tag: impl Fn(&str) -> bool) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        plain.push_str(&rest[..start]);
        let tag = &rest[start + 1..];
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let opens_tag = match tag.chars().next() {
            Some('!') => true,
            Some(first) => (first.is_ascii_alphabetic() || first == '/') && is_tag(&name),
            None => false,
        };
        let Some(end) = tag.find('>').filter(|_| opens_tag) else {
            plain.push('<');
            rest = tag;
            continue;
        };
        rest = &tag[end + 1..];
        // Providers write a break as `<br>` followed by the line break itself; only one is kept.
        let breaks_line = (name == "br" || name == "p") && !rest.starts_with(['\n', '\r']);
        if breaks_line {
            plain.push('\n');
        }
    }
    plain.push_str(rest);
    plain
}

/// `text` with `&name;`, `&#NNN;` and `&#xHH;` replaced by their characters. An entity this
/// doesn't know, or an `&` that starts none, stays as it is.
fn decode_entities(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        decoded.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        // The longest entity decoded here, `&#x10FFFF;`, has 8 characters between `&` and `;`.
        let character = after
            .find(';')
            .filter(|&end| end <= 8)
            .and_then(|end| Some((entity(&after[..end])?, end)));
        match character {
            Some((character, end)) => {
                decoded.push(character);
                rest = &after[end + 1..];
            }
            None => {
                decoded.push('&');
                rest = after;
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

/// The character an entity's name stands for: a number, or one of the names provider text uses.
fn entity(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse().ok()?,
        };
        return char::from_u32(code).filter(|&character| character != '\0');
    }
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> String {
        plain_text(text).expect("something is left")
    }

    #[test]
    fn tags_are_left_out_and_a_break_becomes_one_line_break() {
        assert_eq!(plain("A <i>dark</i> <b>tale</b>."), "A dark tale.");
        assert_eq!(
            plain("One<br>two<br/>three<BR />four"),
            "One\ntwo\nthree\nfour"
        );
        assert_eq!(plain("One<br>\ntwo<br>\r\nthree"), "One\ntwo\nthree");
        assert_eq!(plain("<p>One</p><p>Two</p>"), "One\n\nTwo");
        assert_eq!(
            plain(r#"See <a href="https://anilist.co/manga/1/">Chapter 83</a>."#),
            "See Chapter 83."
        );
        assert_eq!(plain("Before<!-- a comment -->after"), "Beforeafter");
    }

    #[test]
    fn a_less_than_sign_that_opens_no_tag_stays() {
        assert_eq!(plain("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
        assert_eq!(plain("<3 forever"), "<3 forever");
        assert_eq!(plain("Never closed <b"), "Never closed <b");
    }

    #[test]
    fn entities_are_decoded_once_and_unknown_ones_stay() {
        assert_eq!(
            plain("Tom &amp; Jerry &mdash; &quot;Hi&quot; &#39;x&#039; &#x2014; &hellip;"),
            "Tom & Jerry — \"Hi\" 'x' — …"
        );
        assert_eq!(
            plain("&lt;b&gt;stays text&lt;/b&gt;"),
            "<b>stays text</b>",
            "an escaped tag is text, not markup"
        );
        assert_eq!(plain("&amp;lt;"), "&lt;", "decoded once");
        assert_eq!(plain("Tom & Jerry; R&D"), "Tom & Jerry; R&D");
        assert_eq!(
            plain("&unknown; &#0; &#xFFFFFFFF; &#12a;"),
            "&unknown; &#0; &#xFFFFFFFF; &#12a;"
        );
        assert_eq!(plain("&averyverylongname;"), "&averyverylongname;");
    }

    #[test]
    fn line_ends_are_trimmed_and_empty_lines_never_follow_each_other() {
        assert_eq!(
            plain("\n\n  First  \n\n\n\nSecond<br><br><br>Third\n\n"),
            "First\n\nSecond\n\nThird"
        );
    }

    #[test]
    fn text_with_nothing_left_is_none() {
        for empty in ["", "   ", "<br><br>", "<i> </i>\n\n"] {
            assert_eq!(plain_text(empty), None, "{empty:?}");
        }
    }

    fn markdown(text: &str) -> String {
        markdown_text(text).expect("something is left")
    }

    #[test]
    fn markdown_ends_at_its_first_rule_but_a_heading_underline_only_goes() {
        assert_eq!(
            markdown("A novel.\n\n---\n\nAlso contained in:\n- [Three Novels](https://x)"),
            "A novel."
        );
        assert_eq!(markdown("A novel.\n\n**********\nMore"), "A novel.");
        assert_eq!(
            markdown("Contents\n--------\nA novel.\n\n___\nEditions"),
            "Contents\nA novel."
        );
        assert_eq!(
            markdown("- a list item\n-- two dashes\n\\--first edition jacket"),
            "- a list item\n-- two dashes\n--first edition jacket",
            "none of these is a rule"
        );
        assert_eq!(markdown_text("---\nOnly after a rule"), None);
    }

    #[test]
    fn a_rule_of_underscores_or_stars_right_under_text_still_ends_it() {
        assert_eq!(markdown("Guts.\n___\nWon the prize."), "Guts.");
        assert_eq!(markdown("Guts.\n***\nWon the prize."), "Guts.");
        assert_eq!(
            markdown("Contents\n---\nGuts."),
            "Contents\nGuts.",
            "dashes under text underline it"
        );
    }

    #[test]
    fn the_stars_marking_emphasis_go_and_other_stars_stay() {
        for (text, expected) in [
            ("**Bold** and *italic*.", "Bold and italic."),
            ("***Winner (2023).***", "Winner (2023)."),
            (
                "Easy as\u{a0}*aleph, bet, gimel*,\u{a0}right?",
                "Easy as\u{a0}aleph, bet, gimel,\u{a0}right?",
            ),
            ("“*Quoted*”", "“Quoted”"),
            ("5 * 3 * 2", "5 * 3 * 2"),
            ("a*b*c and 2**3", "a*b*c and 2**3"),
            ("**never closed", "**never closed"),
            ("*one\nline each*", "*one\nline each*"),
            ("****four****", "****four****"),
        ] {
            assert_eq!(markdown(text), expected, "{text:?}");
        }
    }

    #[test]
    fn in_markdown_only_an_html_elements_name_is_a_tag() {
        assert_eq!(
            markdown(
                "The spy codenamed <Twilight> has a <i>new</i> mission.<br>Twice<!-- note -->."
            ),
            "The spy codenamed <Twilight> has a new mission.\nTwice."
        );
        assert_eq!(markdown("<H1>Title</H1>"), "Title");
        assert_eq!(
            plain("The spy codenamed <Twilight> has."),
            "The spy codenamed  has.",
            "HTML text writes a literal `<` as `&lt;`"
        );
    }

    #[test]
    fn mangadexs_berserk_description_reads_as_plain_text() {
        let description = "Guts, known as the Black Swordsman, seeks sanctuary from the demonic forces attracted to him.\n___\nWon the 6th Osamu Tezuka Cultural Prize Excellence Award in 2002.\n\nNote: Following Miura Kentarou's death in 2021, the series has been taken over by Kouji Mori.";

        assert_eq!(
            markdown(description),
            "Guts, known as the Black Swordsman, seeks sanctuary from the demonic forces attracted to him."
        );
    }

    #[test]
    fn a_markdown_link_is_its_text_and_a_definition_line_goes() {
        assert_eq!(
            markdown("See [The Fitzgerald Reader](https://openlibrary.org/works/OL468551W)."),
            "See The Fitzgerald Reader."
        );
        assert_eq!(
            markdown("From [Wikipedia](https://en.wikipedia.org/wiki/Gatsby_(novel)) and [the jacket][1].\n\n[1]: https://example.org/jacket"),
            "From Wikipedia and the jacket."
        );
        assert_eq!(
            markdown("[sic] and [a] [b] stay, and so does [unclosed"),
            "[sic] and [a] [b] stay, and so does [unclosed"
        );
        assert_eq!(
            markdown("A [label\nacross](lines)"),
            "A [label\nacross](lines)"
        );
    }

    #[test]
    fn a_backslash_before_punctuation_goes_and_an_escaped_one_stays() {
        assert_eq!(
            markdown(r"\--first edition jacket \*not bold\* C:\Books a\\b"),
            r"--first edition jacket *not bold* C:\Books a\b"
        );
    }

    #[test]
    fn open_librarys_gatsby_description_reads_as_plain_text() {
        let description = "Here is a novel, glamorous, ironical, compassionate – a marvelous fusion.\r\n\r\nIt is a magical, living book, blended of irony, romance, and mysticism.\r\n\r\n\\--first edition jacket\r\n\r\n----------\r\nAlso contained in:\r\n\r\n- [The Fitzgerald Reader](https://openlibrary.org/works/OL468551W/The_Fitzgerald_Reader)\r\n- [Three Novels of F. Scott Fitzgerald](https://openlibrary.org/works/OL468557W)";

        assert_eq!(
            markdown(description),
            "Here is a novel, glamorous, ironical, compassionate – a marvelous fusion.\n\nIt is a magical, living book, blended of irony, romance, and mysticism.\n\n--first edition jacket"
        );
    }

    #[test]
    fn an_anilist_description_reads_as_plain_text() {
        let description = "His name is Guts, the Black Swordsman.<br>\n<br>\n(Source: Dark Horse)<br>\n<br>\n<i>Notes:<br>\n- <a href=\"https://anilist.co/manga/95821/\">Chapter 83</a> was omitted from Volume 13 due to the author’s request.</i>";

        assert_eq!(
            plain(description),
            "His name is Guts, the Black Swordsman.\n\n(Source: Dark Horse)\n\nNotes:\n- Chapter 83 was omitted from Volume 13 due to the author’s request."
        );
    }
}

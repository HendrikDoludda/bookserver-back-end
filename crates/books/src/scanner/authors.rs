//! A book's authors as its file names them — an EPUB's `dc:creator`s, a ComicInfo.xml's
//! `<Writer>` — tidied for the catalog.

/// A file can name hundreds of contributors; past ten they are no longer a book's authors.
pub(crate) const MOST_AUTHORS: usize = 10;

/// Far longer than a name gets: anything beyond is no name.
pub(crate) const MAX_NAME_CHARS: usize = 200;

/// `names`, as a file wrote them, tidied — whitespace collapsed, blanks and overlong ones left out
/// — each once, at most `MOST_AUTHORS`, joined with ", "; `None` when none is left.
pub fn joined(names: Vec<String>) -> Option<String> {
    let mut kept: Vec<String> = Vec::new();
    for name in names {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > MAX_NAME_CHARS || kept.contains(&name) {
            continue;
        }
        kept.push(name);
        if kept.len() == MOST_AUTHORS {
            break;
        }
    }
    (!kept.is_empty()).then(|| kept.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn names_are_tidied_kept_once_and_joined() {
        assert_eq!(
            joined(names(&[
                " Mike  Mignola ",
                "John\nArcudi",
                "Mike Mignola",
                "",
                "  "
            ]))
            .as_deref(),
            Some("Mike Mignola, John Arcudi")
        );
        assert_eq!(joined(vec![]), None);
        assert_eq!(joined(names(&[" ", "\t"])), None);
    }

    #[test]
    fn at_most_ten_names_of_at_most_200_characters_are_kept() {
        let many: Vec<String> = (1..=12).map(|number| format!("Writer {number}")).collect();
        assert_eq!(
            joined(many.clone()).unwrap(),
            many[..10].join(", "),
            "past ten they are no longer authors"
        );
        let long = "x".repeat(MAX_NAME_CHARS + 1);
        let longest = "y".repeat(MAX_NAME_CHARS);
        assert_eq!(
            joined(vec![long, longest.clone()]).as_deref(),
            Some(longest.as_str())
        );
    }
}

//! The languages video files name their tracks by: a file says `ger`, `deu` or `de`, a subtitle's
//! name may say `German`, and all four are stored as `de`.

/// Each language's two letters, then what else it is called: its three letters, in both of ISO
/// 639-2's forms where they differ, its English name and its own.
const LANGUAGES: &[(&str, &[&str])] = &[
    ("ar", &["ara", "arabic"]),
    ("bg", &["bul", "bulgarian"]),
    ("ca", &["cat", "catalan"]),
    ("cs", &["cze", "ces", "czech"]),
    ("da", &["dan", "danish", "dansk"]),
    ("de", &["ger", "deu", "german", "deutsch"]),
    ("el", &["gre", "ell", "greek"]),
    ("en", &["eng", "english"]),
    ("es", &["spa", "spanish", "español", "castellano"]),
    ("et", &["est", "estonian"]),
    ("fa", &["per", "fas", "persian", "farsi"]),
    ("fi", &["fin", "finnish", "suomi"]),
    ("fr", &["fre", "fra", "french", "français"]),
    ("he", &["heb", "hebrew"]),
    ("hi", &["hin", "hindi"]),
    ("hr", &["hrv", "croatian", "hrvatski"]),
    ("hu", &["hun", "hungarian", "magyar"]),
    ("id", &["ind", "indonesian"]),
    ("is", &["ice", "isl", "icelandic"]),
    ("it", &["ita", "italian", "italiano"]),
    ("ja", &["jpn", "japanese"]),
    ("ko", &["kor", "korean"]),
    ("lt", &["lit", "lithuanian"]),
    ("lv", &["lav", "latvian"]),
    ("ms", &["may", "msa", "malay"]),
    ("nl", &["dut", "nld", "dutch", "nederlands"]),
    ("no", &["nor", "nob", "nb", "norwegian", "norsk"]),
    ("pl", &["pol", "polish", "polski"]),
    ("pt", &["por", "portuguese", "português"]),
    ("ro", &["rum", "ron", "romanian"]),
    ("ru", &["rus", "russian"]),
    ("sk", &["slo", "slk", "slovak"]),
    ("sl", &["slv", "slovenian"]),
    ("sr", &["srp", "serbian"]),
    ("sv", &["swe", "swedish", "svenska"]),
    ("ta", &["tam", "tamil"]),
    ("te", &["tel", "telugu"]),
    ("th", &["tha", "thai"]),
    ("tr", &["tur", "turkish", "türkçe"]),
    ("uk", &["ukr", "ukrainian"]),
    ("vi", &["vie", "vietnamese"]),
    ("zh", &["chi", "zho", "chinese"]),
];

/// The two letters of the language `name` calls, in any case; `None` for no language known here.
pub fn known(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    LANGUAGES
        .iter()
        .find(|(letters, names)| *letters == name || names.contains(&name.as_str()))
        .map(|(letters, _)| *letters)
}

/// The language a track's tag `tag` states: [`known`] by its first part, as `pt-BR` is `pt`, else
/// the tag itself while it can be one; `None` for an undetermined one.
pub fn of_tag(tag: &str) -> Option<String> {
    let tag = tag.trim().to_ascii_lowercase();
    let first = tag.split(['-', '_']).next().unwrap_or_default();
    if let Some(letters) = known(first) {
        return Some(letters.to_string());
    }
    let is_code = (2..=3).contains(&first.len()) && first.bytes().all(|b| b.is_ascii_lowercase());
    (is_code && !matches!(first, "und" | "mis" | "mul" | "zxx")).then(|| first.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_form_of_a_language_is_its_two_letters() {
        for name in ["de", "ger", "DEU", "German", "Deutsch"] {
            assert_eq!(known(name), Some("de"), "{name}");
        }
        for name in ["", "x", "forced", "klingon"] {
            assert_eq!(known(name), None, "{name}");
        }
    }

    #[test]
    fn a_name_means_one_language_only() {
        let mut seen = HashSet::new();
        for (letters, names) in LANGUAGES {
            for name in names.iter().chain([letters]) {
                assert!(seen.insert(*name), "{name} is there twice");
                assert_eq!(*name, name.to_lowercase(), "looked up in lowercase");
            }
        }
    }

    #[test]
    fn a_tag_the_server_does_not_know_is_kept_and_an_undetermined_one_is_none() {
        assert_eq!(of_tag("eng").as_deref(), Some("en"));
        assert_eq!(of_tag("pt-BR").as_deref(), Some("pt"));
        assert_eq!(of_tag("tlh").as_deref(), Some("tlh"));
        for none in ["und", "", "  ", "x", "not a code", "zxx"] {
            assert_eq!(of_tag(none), None, "{none:?}");
        }
    }
}

//! Music's metadata from MusicBrainz: the release an album is matched to, its details and its
//! cover, kept apart from what the album's files state.

use std::fmt;

use serde::{Deserialize, Serialize};

use bookserver_core::providers::contact::Contact;
use metadata_jobs::AlbumPassJobs;
use musicbrainz::MusicBrainz;

pub mod bulk_pass;
pub mod cover_art;
pub mod merge;
pub mod metadata_jobs;
pub mod musicbrainz;

/// Music's metadata as its routes reach it: MusicBrainz, and the bulk pass. Clones share both.
#[derive(Clone)]
pub struct MusicMetadata {
    pub musicbrainz: MusicBrainz,
    pub jobs: AlbumPassJobs,
}

impl MusicMetadata {
    /// MusicBrainz and the Cover Art Archive, naming `contact`; no pass running.
    pub fn new(contact: Contact) -> reqwest::Result<Self> {
        Ok(MusicMetadata {
            musicbrainz: MusicBrainz::new(contact)?,
            jobs: AlbumPassJobs::new(),
        })
    }
}

/// A MusicBrainz id (MBID): 32 lowercase hex digits in groups of 8, 4, 4, 4 and 12. Checked
/// before it becomes part of an address, and again when a kept answer is read back.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ReleaseId(String);

impl TryFrom<String> for ReleaseId {
    type Error = String;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        ReleaseId::parse(&raw).ok_or_else(|| format!("{raw:?} is no MusicBrainz id"))
    }
}

impl From<ReleaseId> for String {
    fn from(id: ReleaseId) -> String {
        id.0
    }
}

impl ReleaseId {
    /// `raw` as an id, its capitals lowered and the space around it trimmed; `None` for anything
    /// else.
    pub fn parse(raw: &str) -> Option<ReleaseId> {
        let id = raw.trim().to_ascii_lowercase();
        let groups: Vec<&str> = id.split('-').collect();
        let lengths: Vec<usize> = groups.iter().map(|group| group.len()).collect();
        let hex = groups
            .iter()
            .all(|group| group.bytes().all(|byte| byte.is_ascii_hexdigit()));
        (lengths == [8, 4, 4, 4, 12] && hex).then_some(ReleaseId(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ReleaseId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_id_is_five_groups_of_hex_digits_lowered_and_trimmed() {
        let id = ReleaseId::parse(" F4D4F2A5-0C7E-4F5E-9F5B-1A2B3C4D5E6F\n").unwrap();

        assert_eq!(id.as_str(), "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e6f");
        assert_eq!(id.to_string(), id.as_str());
        for refused in [
            "",
            "f4d4f2a5-0c7e-4f5e-9f5b",
            "f4d4f2a50c7e4f5e9f5b1a2b3c4d5e6f",
            "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e6g",
            "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e6f-0",
            "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e6",
            "../../release/f4d4f2a5-0c7e-4f5e-9f5b",
            "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e6f?inc=x",
            "f4d4f2a5-0c7e-4f5e-9f5b-1a2b3c4d5e６f",
        ] {
            assert_eq!(ReleaseId::parse(refused), None, "{refused:?}");
        }
    }
}

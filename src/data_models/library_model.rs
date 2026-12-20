//! The bodies of the core's `/libraries` routes.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::present;
use crate::{
    models::{LibraryMetadata, LibraryType, WithId},
    modules::fields_of,
};

/// `POST /api/v1/libraries`.
#[derive(Debug, Deserialize)]
pub struct NewLibrary {
    pub name: String,
    pub library_type: LibraryType,
    pub description: Option<String>,
}

/// The core's fields of `PATCH /api/v1/libraries/{id}`: a field left out stays as it is, and
/// `"description": null` clears the description. The body's other fields are its module's.
#[derive(Debug, Deserialize)]
pub struct LibraryChanges {
    pub name: Option<String>,
    pub library_type: Option<LibraryType>,
    #[serde(default, deserialize_with = "present")]
    pub description: Option<Option<String>>,
    pub is_sensitive: Option<bool>,
}

/// A library as every `/libraries` route answers it: its module's fields, and the core's — `id`,
/// `name`, `library_type`, `description`, `is_sensitive` — written over any of the same name.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub struct LibraryAnswer(pub Map<String, Value>);

impl LibraryAnswer {
    pub fn new(library: &WithId<LibraryMetadata>, mut module_fields: Map<String, Value>) -> Self {
        module_fields.extend(fields_of(library));
        LibraryAnswer(module_fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library_changes(body: Value) -> LibraryChanges {
        serde_json::from_value(body).unwrap()
    }

    #[test]
    fn a_library_change_tells_a_left_out_description_from_a_cleared_one() {
        let left_out = library_changes(serde_json::json!({ "name": "Manga" }));
        assert_eq!(left_out.description, None);
        assert_eq!(left_out.name.as_deref(), Some("Manga"));

        let cleared = library_changes(serde_json::json!({ "description": null }));
        assert_eq!(cleared.description, Some(None));

        let written = library_changes(serde_json::json!({ "description": "Japanese comics" }));
        assert_eq!(
            written.description,
            Some(Some("Japanese comics".to_string()))
        );
    }

    #[test]
    fn a_library_change_reads_the_type_by_its_stored_name_only() {
        let changes = library_changes(serde_json::json!({ "library_type": "comics" }));
        assert_eq!(changes.library_type, Some(LibraryType::Comics));

        let unknown = serde_json::from_value::<LibraryChanges>(
            serde_json::json!({ "library_type": "novels" }),
        );
        assert!(unknown.is_err());
    }

    #[test]
    fn an_answer_is_the_modules_fields_with_the_cores_written_over_any_of_the_same_name() {
        let library = WithId {
            id: 7,
            data: LibraryMetadata {
                name: "Manga".to_string(),
                library_type: LibraryType::Manga,
                description: None,
                is_sensitive: true,
            },
        };
        let module_fields = serde_json::json!({ "id": 99, "name": "Ours", "series_count": 3 });
        let Value::Object(module_fields) = module_fields else {
            unreachable!("an object literal")
        };

        let answer = serde_json::to_value(LibraryAnswer::new(&library, module_fields)).unwrap();

        assert_eq!(
            answer,
            serde_json::json!({
                "id": 7,
                "name": "Manga",
                "library_type": "manga",
                "description": null,
                "is_sensitive": true,
                "series_count": 3,
            })
        );
    }
}

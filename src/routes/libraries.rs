//! The core's libraries: listing them, and creating, changing and deleting one, each answered with
//! its module's part.

use std::{collections::HashMap, sync::Arc};

use rusqlite::{Connection, ToSql};
use serde_json::{Map, Value};

use crate::{
    data_models::library_model::{LibraryAnswer, LibraryChanges, NewLibrary},
    db::Database,
    error_types::{AppErrors, DatabaseError, LibraryError},
    models::{LibraryDatabaseColumns, LibraryMetadata, WithId},
    modules::{read_fields, Modules},
};

/// Room for any real title, while a pasted page of text is still refused.
const MAX_NAME_CHARS: usize = 200;

/// A volume's summary runs to a few paragraphs; a text past this holds something else. A
/// library's, a series' and a book's description are each held to it.
pub(crate) const MAX_DESCRIPTION_CHARS: usize = 10_000;

/// A library's or series' name as it is stored: trimmed, and 1 to 200 characters long.
pub fn checked_name(name: &str) -> Result<String, LibraryError> {
    let name = name.trim();
    if (1..=MAX_NAME_CHARS).contains(&name.chars().count()) {
        Ok(name.to_string())
    } else {
        Err(LibraryError::InvalidName)
    }
}

/// Refuses a library's or a series' description past `MAX_DESCRIPTION_CHARS`.
pub fn checked_description(description: Option<&str>) -> Result<(), LibraryError> {
    match description {
        Some(text) if text.chars().count() > MAX_DESCRIPTION_CHARS => {
            Err(LibraryError::InvalidDescription)
        }
        _ => Ok(()),
    }
}

/// Every library, each answered as `user_id` sees it.
pub async fn list_libraries(
    db: Arc<Database>,
    modules: Modules,
    user_id: i64,
) -> Result<Vec<LibraryAnswer>, AppErrors> {
    db.read(move |conn| {
        let libraries = Database::get_all_entries_with_connection::<LibraryMetadata>(conn)?;
        let mut fields = module_fields(conn, &modules, user_id, &libraries)?;
        Ok(libraries
            .iter()
            .map(|library| {
                LibraryAnswer::new(library, fields.remove(&library.id).unwrap_or_default())
            })
            .collect())
    })
    .await
}

/// Creates a library and answers it; its module's fields keep their columns' defaults.
pub async fn create_library(
    db: Arc<Database>,
    modules: Modules,
    user_id: i64,
    new: NewLibrary,
) -> Result<LibraryAnswer, AppErrors> {
    checked_description(new.description.as_deref())?;
    let library = LibraryMetadata {
        name: checked_name(&new.name)?,
        library_type: new.library_type,
        description: new.description,
        is_sensitive: false,
    };
    db.transact(move |conn| {
        let id = Database::insert_with_connection(conn, &library)?;
        answer(conn, &modules, user_id, id)
    })
    .await
}

/// Applies an admin's changes to a library — the core's fields here, its module's through
/// `Module::change_library` — and answers it as it is now. A body naming no field of either is
/// refused.
pub async fn change_library(
    db: Arc<Database>,
    modules: Modules,
    user_id: i64,
    library_id: i64,
    body: Map<String, Value>,
) -> Result<LibraryAnswer, AppErrors> {
    if body.is_empty() {
        return Err(AppErrors::InvalidRequest);
    }
    let LibraryChanges {
        name,
        library_type,
        description,
        is_sensitive,
    } = read_fields(&body)?;
    let name = name.as_deref().map(checked_name).transpose()?;
    checked_description(description.as_ref().and_then(|text| text.as_deref()))?;

    db.transact(move |conn| {
        // Read first: an unknown id answers 404 instead of quietly changing nothing.
        let stored = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        let type_name = library_type.map(|library_type| library_type.as_str());
        let mut columns = Vec::new();
        let mut values: Vec<&dyn ToSql> = Vec::new();
        if let Some(name) = &name {
            columns.push(LibraryDatabaseColumns::Name);
            values.push(name);
        }
        if let Some(type_name) = &type_name {
            columns.push(LibraryDatabaseColumns::LibraryType);
            values.push(type_name);
        }
        if let Some(description) = &description {
            columns.push(LibraryDatabaseColumns::Description);
            values.push(description);
        }
        if let Some(is_sensitive) = &is_sensitive {
            columns.push(LibraryDatabaseColumns::IsSensitive);
            values.push(is_sensitive);
        }
        let core_named = !columns.is_empty();
        // An UPDATE without a column to set is no statement.
        if core_named {
            Database::update_multiple_values_with_connection::<LibraryMetadata>(
                conn, &columns, &values, library_id,
            )?;
        }
        let library_type = library_type.unwrap_or(stored.library_type);
        let module_named = match modules.owner_of(library_type) {
            Some(module) => module.change_library(conn, library_id, library_type, &body)?,
            None => false,
        };
        if !core_named && !module_named {
            return Err(AppErrors::InvalidRequest);
        }
        answer(conn, &modules, user_id, library_id)
    })
    .await
}

/// Deletes a library; 404 when no library has the id.
pub async fn delete_library(db: Arc<Database>, library_id: i64) -> Result<(), AppErrors> {
    let deleted = db
        .transact(move |conn| {
            Ok(Database::remove_entry_with_connection::<LibraryMetadata>(
                conn, library_id,
            )?)
        })
        .await?;
    if deleted == 0 {
        return Err(DatabaseError::EntryNotFound.into());
    }
    Ok(())
}

/// Each module's part of the answers of `libraries`, by library id: one call to each module, with
/// the libraries of its types.
fn module_fields(
    conn: &Connection,
    modules: &Modules,
    user_id: i64,
    libraries: &[WithId<LibraryMetadata>],
) -> Result<HashMap<i64, Map<String, Value>>, AppErrors> {
    let mut fields = HashMap::new();
    for module in modules.iter() {
        let own: Vec<WithId<LibraryMetadata>> = libraries
            .iter()
            .filter(|library| module.library_types().contains(&library.data.library_type))
            .cloned()
            .collect();
        if !own.is_empty() {
            fields.extend(module.library_fields(conn, user_id, &own)?);
        }
    }
    Ok(fields)
}

/// The library's answer, read as it is now.
fn answer(
    conn: &Connection,
    modules: &Modules,
    user_id: i64,
    library_id: i64,
) -> Result<LibraryAnswer, AppErrors> {
    let library = WithId {
        id: library_id,
        data: Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?,
    };
    let mut fields = module_fields(conn, modules, user_id, std::slice::from_ref(&library))?;
    Ok(LibraryAnswer::new(
        &library,
        fields.remove(&library_id).unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::{
        models::LibraryType,
        modules::{fields_of, Module, ModuleId},
        test_support::{json_object, TempDatabase},
    };

    /// The caller every answer here is for.
    const CALLER: i64 = 7;

    fn new_library(name: &str) -> NewLibrary {
        NewLibrary {
            name: name.to_string(),
            library_type: LibraryType::Comics,
            description: Some("Picked by hand".to_string()),
        }
    }

    async fn create(temp: &TempDatabase, new: NewLibrary) -> Result<LibraryAnswer, AppErrors> {
        create_library(temp.db.clone(), Modules::default(), CALLER, new).await
    }

    async fn change(temp: &TempDatabase, id: i64, body: Value) -> Result<LibraryAnswer, AppErrors> {
        change_library(
            temp.db.clone(),
            Modules::default(),
            CALLER,
            id,
            json_object(body),
        )
        .await
    }

    fn id(answer: &LibraryAnswer) -> i64 {
        answer.0["id"].as_i64().unwrap()
    }

    fn stored(temp: &TempDatabase, id: i64) -> LibraryMetadata {
        temp.db.get_entry::<LibraryMetadata>(id).unwrap()
    }

    #[tokio::test]
    async fn a_new_library_has_its_name_trimmed_and_answers_the_cores_fields() {
        let temp = TempDatabase::open();

        let created = create(&temp, new_library("  Favourites \n")).await.unwrap();

        assert_eq!(
            Value::Object(created.0.clone()),
            serde_json::json!({
                "id": id(&created),
                "name": "Favourites",
                "library_type": "comics",
                "description": "Picked by hand",
                "is_sensitive": false,
            }),
            "no module owns comics here"
        );
        let stored = stored(&temp, id(&created));
        assert_eq!(stored.name, "Favourites");
        assert_eq!(stored.library_type.as_str(), "comics");
        assert!(!stored.is_sensitive, "a new library starts open");
    }

    #[tokio::test]
    async fn a_name_must_have_1_to_200_characters_after_trimming() {
        let temp = TempDatabase::open();
        for refused in ["", "   ", &"x".repeat(201)] {
            let result = create(&temp, new_library(refused)).await;
            assert!(
                matches!(result, Err(AppErrors::Library(LibraryError::InvalidName))),
                "{refused:?}"
            );
        }
        // Characters, not bytes: 200 umlauts are 400 bytes.
        for accepted in ["x".repeat(200), "ü".repeat(200)] {
            assert!(create(&temp, new_library(&accepted)).await.is_ok());
        }
        let libraries = temp.db.get_all_entries::<LibraryMetadata>().unwrap();
        assert_eq!(libraries.len(), 2, "a refused name stores nothing");
    }

    #[tokio::test]
    async fn a_change_touches_only_the_fields_it_names_and_null_clears_the_description() {
        let temp = TempDatabase::open();
        let id = id(&create(&temp, new_library("Manga")).await.unwrap());

        let renamed = change(&temp, id, serde_json::json!({ "name": " Manga & more " }))
            .await
            .unwrap();
        assert_eq!(renamed.0["name"], "Manga & more");
        assert_eq!(renamed.0["library_type"], "comics");
        assert_eq!(renamed.0["description"], "Picked by hand");

        let retyped = change(&temp, id, serde_json::json!({ "library_type": "books" }))
            .await
            .unwrap();
        assert_eq!(retyped.0["library_type"], "books");
        assert_eq!(retyped.0["name"], "Manga & more");

        let described = change(
            &temp,
            id,
            serde_json::json!({ "description": "Japanese comics" }),
        )
        .await
        .unwrap();
        assert_eq!(described.0["description"], "Japanese comics");

        let cleared = change(&temp, id, serde_json::json!({ "description": null }))
            .await
            .unwrap();
        assert_eq!(cleared.0["description"], Value::Null);
        assert_eq!(cleared.0["name"], "Manga & more");
        assert_eq!(stored(&temp, id).description, None);
    }

    #[tokio::test]
    async fn a_library_is_marked_sensitive_and_unmarked_and_nothing_else_changes() {
        let temp = TempDatabase::open();
        let id = id(&create(&temp, new_library("Private")).await.unwrap());
        let mark = |on: bool| change(&temp, id, serde_json::json!({ "is_sensitive": on }));

        let marked = mark(true).await.unwrap();
        assert_eq!(marked.0["is_sensitive"], true);
        assert_eq!(marked.0["name"], "Private", "nothing else changes");
        assert_eq!(marked.0["description"], "Picked by hand");
        assert!(stored(&temp, id).is_sensitive);

        let unmarked = mark(false).await.unwrap();
        assert_eq!(unmarked.0["is_sensitive"], false);
        assert!(!stored(&temp, id).is_sensitive);
    }

    #[tokio::test]
    async fn a_library_is_created_and_retyped_as_manga_and_stored_as_manga() {
        let temp = TempDatabase::open();
        let created = create(
            &temp,
            NewLibrary {
                library_type: LibraryType::Manga,
                ..new_library("Manga")
            },
        )
        .await
        .unwrap();
        let id = id(&created);
        let stored_type = || {
            temp.db
                .setup_new_transaction(move |conn| {
                    Ok(conn
                        .query_row(
                            "SELECT library_type FROM library WHERE id = ?1",
                            [id],
                            |row| row.get::<_, String>(0),
                        )
                        .unwrap())
                })
                .unwrap()
        };

        assert_eq!(created.0["library_type"], "manga");
        assert_eq!(stored_type(), "manga");

        change(&temp, id, serde_json::json!({ "library_type": "comics" }))
            .await
            .unwrap();
        assert_eq!(stored_type(), "comics");
        let retyped = change(&temp, id, serde_json::json!({ "library_type": "manga" }))
            .await
            .unwrap();
        assert_eq!(retyped.0["library_type"], "manga");
        assert_eq!(stored(&temp, id).library_type, LibraryType::Manga);
    }

    #[tokio::test]
    async fn a_change_without_fields_a_bad_name_or_an_unknown_library_is_refused() {
        let temp = TempDatabase::open();
        let id = id(&create(&temp, new_library("Manga")).await.unwrap());

        for nothing in [
            serde_json::json!({}),
            serde_json::json!({ "adult_metadata": true }),
        ] {
            let refused = change(&temp, id, nothing.clone()).await;
            assert!(
                matches!(refused, Err(AppErrors::InvalidRequest)),
                "{nothing}: no module takes it"
            );
        }
        let unreadable = change(&temp, id, serde_json::json!({ "is_sensitive": "yes" })).await;
        assert!(matches!(unreadable, Err(AppErrors::InvalidRequest)));

        let blank = change(&temp, id, serde_json::json!({ "name": " " })).await;
        assert!(matches!(
            blank,
            Err(AppErrors::Library(LibraryError::InvalidName))
        ));

        let unknown = change(&temp, id + 1, serde_json::json!({ "name": "Comics" })).await;
        assert!(matches!(
            unknown,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));

        assert_eq!(
            stored(&temp, id).name,
            "Manga",
            "a refused change changes nothing"
        );
    }

    #[tokio::test]
    async fn a_library_description_past_10_000_characters_is_refused() {
        fn refused<T>(result: Result<T, AppErrors>) -> bool {
            matches!(
                result,
                Err(AppErrors::Library(LibraryError::InvalidDescription))
            )
        }
        let temp = TempDatabase::open();
        let longest = "é".repeat(MAX_DESCRIPTION_CHARS);
        let too_long = "x".repeat(MAX_DESCRIPTION_CHARS + 1);
        let described = |text: &str| NewLibrary {
            description: Some(text.to_string()),
            ..new_library("Favourites")
        };

        assert!(refused(create(&temp, described(&too_long)).await));
        let id = id(&create(&temp, described(&longest)).await.unwrap());
        assert!(refused(
            change(&temp, id, serde_json::json!({ "description": too_long })).await
        ));

        assert_eq!(
            stored(&temp, id).description.as_deref(),
            Some(longest.as_str()),
            "characters are counted, not bytes, and a refused change stores nothing"
        );
    }

    #[tokio::test]
    async fn deleting_a_library_removes_it_and_an_unknown_one_is_not_found() {
        let temp = TempDatabase::open();
        let id = id(&create(&temp, new_library("Manga")).await.unwrap());

        delete_library(temp.db.clone(), id).await.unwrap();
        assert!(temp
            .db
            .get_all_entries::<LibraryMetadata>()
            .unwrap()
            .is_empty());

        let again = delete_library(temp.db.clone(), id).await;
        assert!(matches!(
            again,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
    }

    /// What [`Stub`] adds to a library's answer.
    #[derive(Serialize)]
    struct StubFields {
        stub: i64,
        caller: i64,
        name: &'static str,
    }

    /// What [`Stub`] reads from a change.
    #[derive(Deserialize)]
    struct StubChange {
        stub: Option<String>,
    }

    /// A module that owns comics libraries: it adds `stub` — the library's id —, the caller and a
    /// `name` of its own to each one's answer, takes `stub` in a change, refusing `"refuse"`, and
    /// keeps the library and type each change was handed with.
    #[derive(Default)]
    struct Stub {
        handed: Mutex<Vec<(i64, LibraryType)>>,
    }

    impl Module for Stub {
        fn id(&self) -> ModuleId {
            ModuleId::Music
        }

        fn library_types(&self) -> &'static [LibraryType] {
            &[LibraryType::Comics]
        }

        fn library_fields(
            &self,
            _conn: &Connection,
            user_id: i64,
            libraries: &[WithId<LibraryMetadata>],
        ) -> Result<HashMap<i64, Map<String, Value>>, AppErrors> {
            Ok(libraries
                .iter()
                .map(|library| {
                    let fields = StubFields {
                        stub: library.id,
                        caller: user_id,
                        name: "the stub's",
                    };
                    (library.id, fields_of(&fields))
                })
                .collect())
        }

        fn change_library(
            &self,
            _conn: &Connection,
            library_id: i64,
            library_type: LibraryType,
            body: &Map<String, Value>,
        ) -> Result<bool, AppErrors> {
            let StubChange { stub } = read_fields(body)?;
            self.handed.lock().unwrap().push((library_id, library_type));
            if stub.as_deref() == Some("refuse") {
                return Err(AppErrors::InvalidRequest);
            }
            Ok(stub.is_some())
        }
    }

    fn with_stub() -> (Arc<Stub>, Modules) {
        let stub = Arc::new(Stub::default());
        let modules = Modules::new(vec![Arc::clone(&stub) as Arc<dyn Module>]).unwrap();
        (stub, modules)
    }

    async fn create_with(temp: &TempDatabase, modules: &Modules, new: NewLibrary) -> LibraryAnswer {
        create_library(temp.db.clone(), modules.clone(), CALLER, new)
            .await
            .unwrap()
    }

    async fn change_with(
        temp: &TempDatabase,
        modules: &Modules,
        id: i64,
        body: Value,
    ) -> Result<LibraryAnswer, AppErrors> {
        change_library(
            temp.db.clone(),
            modules.clone(),
            CALLER,
            id,
            json_object(body),
        )
        .await
    }

    #[tokio::test]
    async fn a_modules_fields_join_the_answers_of_its_types_libraries_and_no_others() {
        let temp = TempDatabase::open();
        let (_, modules) = with_stub();
        let comics = create_with(&temp, &modules, new_library("Comics")).await;
        let books = create_with(
            &temp,
            &modules,
            NewLibrary {
                library_type: LibraryType::Books,
                ..new_library("Books")
            },
        )
        .await;

        assert_eq!(comics.0["stub"], id(&comics));
        assert_eq!(comics.0["caller"], CALLER);
        assert_eq!(
            comics.0["name"], "Comics",
            "the core's name, not the stub's"
        );
        assert_eq!(comics.0.len(), 7, "the core's five and the stub's two");
        assert!(books.0.get("stub").is_none(), "{:?}", books.0);

        let listed: Vec<Value> = list_libraries(temp.db.clone(), modules.clone(), CALLER)
            .await
            .unwrap()
            .into_iter()
            .map(|answer| Value::Object(answer.0))
            .collect();
        assert_eq!(
            listed,
            [Value::Object(comics.0), Value::Object(books.0)],
            "listed as created"
        );
    }

    #[tokio::test]
    async fn a_body_only_a_module_names_is_a_change_and_it_is_handed_the_type_after_the_change() {
        let temp = TempDatabase::open();
        let (stub, modules) = with_stub();
        let id = id(&create_with(
            &temp,
            &modules,
            NewLibrary {
                library_type: LibraryType::Books,
                ..new_library("Mixed")
            },
        )
        .await);

        let changed = change_with(&temp, &modules, id, serde_json::json!({ "stub": "on" })).await;
        assert!(
            matches!(changed, Err(AppErrors::InvalidRequest)),
            "a books library is not the stub's: no one takes the field"
        );

        let retyped = change_with(
            &temp,
            &modules,
            id,
            serde_json::json!({ "library_type": "comics", "stub": "on" }),
        )
        .await
        .unwrap();
        assert_eq!(retyped.0["stub"], id);
        let only_stub = change_with(&temp, &modules, id, serde_json::json!({ "stub": "on" })).await;
        assert!(only_stub.is_ok(), "the stub's field alone is a change");

        assert_eq!(
            *stub.handed.lock().unwrap(),
            [(id, LibraryType::Comics), (id, LibraryType::Comics)],
            "handed the type the change gives it, and never a library of another type"
        );
    }

    #[tokio::test]
    async fn a_modules_refusal_undoes_the_cores_part_of_the_change() {
        let temp = TempDatabase::open();
        let (_, modules) = with_stub();
        let id = id(&create_with(&temp, &modules, new_library("Comics")).await);

        let refused = change_with(
            &temp,
            &modules,
            id,
            serde_json::json!({ "name": "Renamed", "is_sensitive": true, "stub": "refuse" }),
        )
        .await;

        assert!(matches!(refused, Err(AppErrors::InvalidRequest)));
        let stored = stored(&temp, id);
        assert_eq!(stored.name, "Comics");
        assert!(!stored.is_sensitive);
    }

    #[tokio::test]
    async fn a_body_neither_the_core_nor_the_module_names_is_refused() {
        let temp = TempDatabase::open();
        let (stub, modules) = with_stub();
        let id = id(&create_with(&temp, &modules, new_library("Comics")).await);

        let refused = change_with(&temp, &modules, id, serde_json::json!({ "other": 1 })).await;

        assert!(matches!(refused, Err(AppErrors::InvalidRequest)));
        assert_eq!(
            *stub.handed.lock().unwrap(),
            [(id, LibraryType::Comics)],
            "asked, and it named nothing"
        );
    }
}

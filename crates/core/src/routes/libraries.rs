//! The core's libraries: listing them, and creating, changing and deleting one, each answered with
//! its module's part.

use std::{collections::HashMap, sync::Arc};

use rusqlite::{Connection, ToSql};
use serde_json::{Map, Value};

use crate::{
    data_models::library_model::{LibraryAnswer, LibraryChanges, NewLibrary},
    database_related_scripts::db_library_access,
    db::Database,
    error_types::{AppErrors, LibraryError},
    models::{
        Directory, DirectoryDatabaseColumns, LibraryDatabaseColumns, LibraryMetadata, LibraryType,
        QuerySeparator, WithId,
    },
    modules::{read_fields, ModuleSwitches, Modules},
};

/// Room for any real title, while a pasted page of text is still refused.
const MAX_NAME_CHARS: usize = 200;

/// A volume's summary runs to a few paragraphs; a text past this holds something else. A
/// library's, a series' and a book's description are each held to it.
pub const MAX_DESCRIPTION_CHARS: usize = 10_000;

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

/// The libraries `user_id` may see, but those of a module switched off, each answered as they see
/// it.
pub async fn list_libraries(
    db: Arc<Database>,
    modules: Modules,
    switches: ModuleSwitches,
    user_id: i64,
) -> Result<Vec<LibraryAnswer>, AppErrors> {
    db.read(move |conn| {
        let mut libraries = Database::get_all_entries_with_connection::<LibraryMetadata>(conn)?;
        libraries
            .retain(|library| !switches.reader_is_off(&modules, Some(library.data.library_type)));
        let visible = db_library_access::visible_libraries(conn, user_id)?;
        libraries.retain(|library| visible.contains(&library.id));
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

/// Creates a library and answers it; its module's fields keep their columns' defaults. 409
/// `module_off` for a type no registered module reads, or one switched off; 400 `invalid_request`
/// for a type with one folder (`LibraryType::has_one_folder`), which is made as its folder is added.
pub async fn create_library(
    db: Arc<Database>,
    modules: Modules,
    switches: ModuleSwitches,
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
    check_read(&modules, &switches, library.library_type)?;
    if library.library_type.has_one_folder() {
        return Err(AppErrors::InvalidRequest);
    }
    db.transact(move |conn| {
        let id = Database::insert_with_connection(conn, &library)?;
        answer(conn, &modules, user_id, id)
    })
    .await
}

/// Applies an admin's changes to a library — the core's fields here, its module's through
/// `Module::change_library` — and answers it as it is now. A body naming no field of either is
/// refused, and so is a new type as [`check_retype`] says.
pub async fn change_library(
    db: Arc<Database>,
    modules: Modules,
    switches: ModuleSwitches,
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
        if let Some(new_type) = library_type.filter(|&new_type| new_type != stored.library_type) {
            check_retype(
                conn,
                &modules,
                &switches,
                library_id,
                stored.library_type,
                new_type,
            )?;
        }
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

/// Deletes a library; 404 when no library has the id. Its directories are left without a library,
/// so 409 `library_has_directories` while one names it and they would go to another module; its own
/// module may refuse too (`Module::leaving_library`).
pub async fn delete_library(
    db: Arc<Database>,
    modules: Modules,
    library_id: i64,
) -> Result<(), AppErrors> {
    db.transact(move |conn| {
        let stored = Database::get_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        if modules.reader_of(Some(stored.library_type)) != modules.reader_of(None)
            && has_directories(conn, library_id)?
        {
            return Err(LibraryError::HasDirectories.into());
        }
        if let Some(module) = modules.owner_of(stored.library_type) {
            module.leaving_library(conn, library_id)?;
        }
        Database::remove_entry_with_connection::<LibraryMetadata>(conn, library_id)?;
        Ok(())
    })
    .await
}

/// 409 `module_off` unless a registered module that is switched on reads libraries of
/// `library_type`.
pub fn check_read(
    modules: &Modules,
    switches: &ModuleSwitches,
    library_type: LibraryType,
) -> Result<(), AppErrors> {
    match modules.owner_of(library_type) {
        Some(owner) if switches.is_on(owner.id()) => Ok(()),
        _ => Err(LibraryError::ModuleOff.into()),
    }
}

/// Refuses retyping a library `from` one type `to` another: 400 `invalid_request` for a type with
/// one folder, which it would not have; 409 `module_off` as [`check_read`]
/// says, and `library_has_directories` when another module would read its directories than reads
/// them now; the module it leaves may refuse too (`Module::leaving_library`).
fn check_retype(
    conn: &Connection,
    modules: &Modules,
    switches: &ModuleSwitches,
    library_id: i64,
    from: LibraryType,
    to: LibraryType,
) -> Result<(), AppErrors> {
    check_read(modules, switches, to)?;
    if to.has_one_folder() {
        return Err(AppErrors::InvalidRequest);
    }
    if modules.reader_of(Some(from)) == modules.reader_of(Some(to)) {
        return Ok(());
    }
    if has_directories(conn, library_id)? {
        return Err(LibraryError::HasDirectories.into());
    }
    match modules.owner_of(from) {
        Some(module) => module.leaving_library(conn, library_id),
        None => Ok(()),
    }
}

/// Whether a directory names the library.
pub(crate) fn has_directories(conn: &Connection, library_id: i64) -> Result<bool, AppErrors> {
    let directory = Database::search_for_single_row_with_connection::<Directory>(
        conn,
        &[DirectoryDatabaseColumns::LibraryId],
        &[&library_id],
        QuerySeparator::And,
    )?;
    Ok(directory.is_some())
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
        error_types::DatabaseError,
        modules::{fields_of, Module, ModuleId},
        test_support::{json_object, reader, TempDatabase},
    };

    /// The caller every answer here is for.
    const CALLER: i64 = 7;

    /// The account of [`CALLER`], a member.
    fn add_caller(temp: &TempDatabase) {
        temp.db
            .setup_new_transaction(|conn| {
                let id = crate::test_support::insert_user(conn, "caller");
                conn.execute("UPDATE users SET id = ?1 WHERE id = ?2", [CALLER, id])
                    .unwrap();
                Ok(())
            })
            .unwrap();
    }

    fn new_library(name: &str) -> NewLibrary {
        NewLibrary {
            name: name.to_string(),
            library_type: LibraryType::Comics,
            description: Some("Picked by hand".to_string()),
        }
    }

    /// The registry most tests here run with: one module that reads books, comics and manga and adds
    /// nothing to their answers.
    fn readers() -> Modules {
        Modules::new(vec![reader(
            ModuleId::Books,
            &[LibraryType::Books, LibraryType::Comics, LibraryType::Manga],
        )])
        .unwrap()
    }

    async fn create(temp: &TempDatabase, new: NewLibrary) -> Result<LibraryAnswer, AppErrors> {
        create_library(
            temp.db.clone(),
            readers(),
            ModuleSwitches::default(),
            CALLER,
            new,
        )
        .await
    }

    async fn change(temp: &TempDatabase, id: i64, body: Value) -> Result<LibraryAnswer, AppErrors> {
        change_library(
            temp.db.clone(),
            readers(),
            ModuleSwitches::default(),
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
            "its module adds nothing here"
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

        delete_library(temp.db.clone(), readers(), id)
            .await
            .unwrap();
        assert!(temp
            .db
            .get_all_entries::<LibraryMetadata>()
            .unwrap()
            .is_empty());

        let again = delete_library(temp.db.clone(), readers(), id).await;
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

    /// A module that owns comics libraries, registered beside one that reads books and manga: it adds `stub` — the library's id —, the caller and a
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
        let modules = Modules::new(vec![
            reader(ModuleId::Books, &[LibraryType::Books, LibraryType::Manga]),
            Arc::clone(&stub) as Arc<dyn Module>,
        ])
        .unwrap();
        (stub, modules)
    }

    async fn create_with(temp: &TempDatabase, modules: &Modules, new: NewLibrary) -> LibraryAnswer {
        create_library(
            temp.db.clone(),
            modules.clone(),
            ModuleSwitches::default(),
            CALLER,
            new,
        )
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
            ModuleSwitches::default(),
            CALLER,
            id,
            json_object(body),
        )
        .await
    }

    #[tokio::test]
    async fn a_modules_fields_join_the_answers_of_its_types_libraries_and_no_others() {
        let temp = TempDatabase::open();
        add_caller(&temp);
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

        let listed: Vec<Value> = list_libraries(
            temp.db.clone(),
            modules.clone(),
            ModuleSwitches::default(),
            CALLER,
        )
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

    /// A library stored with plain SQL, of a type the tests' modules may not read.
    fn insert_library(temp: &TempDatabase, library_type: LibraryType) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Stored', ?1)",
                    [library_type.as_str()],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn insert_directory(temp: &TempDatabase, library_id: i64, path: &str) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO directories (path, library_id) VALUES (?1, ?2)",
                    rusqlite::params![path, library_id],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    fn remove_directory(temp: &TempDatabase, directory_id: i64) {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("DELETE FROM directories WHERE id = ?1", [directory_id])
                    .unwrap();
                Ok(())
            })
            .unwrap()
    }

    fn library_of(temp: &TempDatabase, directory_id: i64) -> Option<i64> {
        temp.db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT library_id FROM directories WHERE id = ?1",
                        [directory_id],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap()
    }

    fn refused_as(result: Result<impl std::fmt::Debug, AppErrors>, expected: LibraryError) {
        match result {
            Err(AppErrors::Library(error)) => assert_eq!(
                std::mem::discriminant(&error),
                std::mem::discriminant(&expected),
                "{error:?}"
            ),
            other => panic!("expected {expected:?}, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_library_of_a_type_no_module_reads_is_neither_created_nor_retyped_into() {
        let temp = TempDatabase::open();
        let modules = Modules::new(vec![reader(ModuleId::Books, &[LibraryType::Books])]).unwrap();
        let typed = |library_type| NewLibrary {
            library_type,
            ..new_library("Typed")
        };

        for library_type in [LibraryType::Comics, LibraryType::Music] {
            let created = create_library(
                temp.db.clone(),
                modules.clone(),
                ModuleSwitches::default(),
                CALLER,
                typed(library_type),
            )
            .await;
            refused_as(created, LibraryError::ModuleOff);
        }
        let none = create_library(
            temp.db.clone(),
            Modules::default(),
            ModuleSwitches::default(),
            CALLER,
            typed(LibraryType::Books),
        );
        refused_as(none.await, LibraryError::ModuleOff);
        assert!(
            temp.db
                .get_all_entries::<LibraryMetadata>()
                .unwrap()
                .is_empty(),
            "a refused library is not stored"
        );

        let id = id(&create_with(&temp, &modules, typed(LibraryType::Books)).await);
        let retyped = change_with(
            &temp,
            &modules,
            id,
            serde_json::json!({ "name": "Renamed", "library_type": "music" }),
        )
        .await;
        refused_as(retyped, LibraryError::ModuleOff);
        let stored = stored(&temp, id);
        assert_eq!(stored.name, "Typed", "a refused change changes nothing");
        assert_eq!(stored.library_type, LibraryType::Books);
    }

    #[tokio::test]
    async fn a_library_of_a_module_switched_off_is_left_out_and_neither_created_nor_retyped_into() {
        let temp = TempDatabase::open();
        add_caller(&temp);
        let (_, modules) = with_stub();
        let comics = id(&create_with(&temp, &modules, new_library("Comics")).await);
        let shelf = id(&create_with(
            &temp,
            &modules,
            NewLibrary {
                library_type: LibraryType::Books,
                ..new_library("Shelf")
            },
        )
        .await);
        let switches = ModuleSwitches::default();
        switches.set(ModuleId::Music, false);
        let listed = |switches: &ModuleSwitches| {
            list_libraries(temp.db.clone(), modules.clone(), switches.clone(), CALLER)
        };
        let change = |id: i64, body: Value| {
            change_library(
                temp.db.clone(),
                modules.clone(),
                switches.clone(),
                CALLER,
                id,
                json_object(body),
            )
        };

        let ids: Vec<i64> = listed(&switches).await.unwrap().iter().map(id).collect();
        assert_eq!(ids, [shelf], "the comics library is left out");
        let created = create_library(
            temp.db.clone(),
            modules.clone(),
            switches.clone(),
            CALLER,
            new_library("More comics"),
        );
        refused_as(created.await, LibraryError::ModuleOff);
        let retyped = change(shelf, serde_json::json!({ "library_type": "comics" }));
        refused_as(retyped.await, LibraryError::ModuleOff);
        assert_eq!(stored(&temp, shelf).library_type, LibraryType::Books);
        let renamed = change(shelf, serde_json::json!({ "name": "Renamed" })).await;
        assert_eq!(renamed.unwrap().0["name"], "Renamed", "books' is still on");

        switches.set(ModuleId::Music, true);
        let ids: Vec<i64> = listed(&switches).await.unwrap().iter().map(id).collect();
        assert_eq!(ids, [comics, shelf], "on again, as before");
    }

    #[tokio::test]
    async fn a_library_no_module_reads_keeps_its_type_through_a_change_that_names_it_again() {
        let temp = TempDatabase::open();
        let id = insert_library(&temp, LibraryType::Music);
        insert_directory(&temp, id, "/media/music");

        let changed = change(
            &temp,
            id,
            serde_json::json!({ "name": "Albums", "library_type": "music" }),
        )
        .await
        .unwrap();

        assert_eq!(changed.0["name"], "Albums");
        assert_eq!(changed.0["library_type"], "music");
    }

    #[tokio::test]
    async fn a_library_with_a_directory_is_retyped_only_into_a_type_its_module_reads() {
        let temp = TempDatabase::open();
        let (_, modules) = with_stub();
        let retype = |id: i64, library_type: &str| {
            change_with(
                &temp,
                &modules,
                id,
                serde_json::json!({ "library_type": library_type }),
            )
        };
        let id = id(&create_with(
            &temp,
            &modules,
            NewLibrary {
                library_type: LibraryType::Books,
                ..new_library("Shelf")
            },
        )
        .await);
        let shelf = insert_directory(&temp, id, "/media/shelf");

        let manga = retype(id, "manga").await.unwrap();
        assert_eq!(manga.0["library_type"], "manga", "one module reads both");

        refused_as(retype(id, "comics").await, LibraryError::HasDirectories);
        assert_eq!(stored(&temp, id).library_type, LibraryType::Manga);

        remove_directory(&temp, shelf);
        let comics = retype(id, "comics").await.unwrap();
        assert_eq!(
            comics.0["library_type"], "comics",
            "no folder changes hands"
        );

        insert_directory(&temp, id, "/media/comics");
        refused_as(retype(id, "books").await, LibraryError::HasDirectories);
        assert_eq!(stored(&temp, id).library_type, LibraryType::Comics);
    }

    #[tokio::test]
    async fn a_library_with_a_directory_is_deleted_only_while_the_module_of_libraryless_ones_reads_it(
    ) {
        let temp = TempDatabase::open();
        let (_, modules) = with_stub();
        let delete = |id: i64| delete_library(temp.db.clone(), modules.clone(), id);
        let comics = id(&create_with(&temp, &modules, new_library("Comics")).await);
        let books = id(&create_with(
            &temp,
            &modules,
            NewLibrary {
                library_type: LibraryType::Books,
                ..new_library("Books")
            },
        )
        .await);
        let documents = insert_library(&temp, LibraryType::Documents);
        let of_comics = insert_directory(&temp, comics, "/media/comics");
        let of_books = insert_directory(&temp, books, "/media/books");
        insert_directory(&temp, documents, "/media/documents");

        refused_as(delete(comics).await, LibraryError::HasDirectories);
        refused_as(delete(documents).await, LibraryError::HasDirectories);
        delete(books).await.unwrap();

        let left: Vec<i64> = temp
            .db
            .get_all_entries::<LibraryMetadata>()
            .unwrap()
            .into_iter()
            .map(|library| library.id)
            .collect();
        assert_eq!(left, [comics, documents]);
        assert_eq!(library_of(&temp, of_books), None, "books reads it on");
        assert_eq!(library_of(&temp, of_comics), Some(comics));

        remove_directory(&temp, of_comics);
        delete(comics).await.unwrap();
    }
}

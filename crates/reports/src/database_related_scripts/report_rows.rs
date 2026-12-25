//! `Report` as the operation traits see it: its table and key, how a row reads and how it is
//! inserted, updated, searched and deleted.

use rusqlite::{params, Connection, Row};

use crate::report_models::{Report, ReportColumns};
use bookserver_core::{
    database_related_scripts::{
        db::logged,
        db_delete::Delete,
        db_from_row::FromRow,
        db_search::Search,
        db_update::Update,
        extract::Extract,
        insert::Insert,
        table::{Keyed, Table},
    },
    error_types::DatabaseError,
};

impl Table for Report {
    const TABLE: &'static str = "reports_documents";
}

impl Keyed for Report {
    const KEY: &'static str = "id";
}

impl FromRow for Report {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            library_id: row.get("library_id")?,
            created_by: row.get("created_by")?,
            title: row.get("title")?,
            revision: row.get("revision")?,
            created_at: row.get("created_at")?,
            updated_at: row.get("updated_at")?,
            history_start: row.get("history_start")?,
            history_bytes: row.get("history_bytes")?,
        })
    }
}

impl Extract for Report {
    const COLUMNS: &'static str = "id, library_id, created_by, title, revision, created_at, \
        updated_at, history_start, history_bytes";
}

impl Insert for Report {
    fn insert(&self, conn: &Connection) -> Result<i64, DatabaseError> {
        let query = "INSERT INTO reports_documents (library_id, created_by, title, revision, \
            created_at, updated_at, history_start, history_bytes) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
        let params = params![
            self.library_id,
            self.created_by,
            self.title,
            self.revision,
            self.created_at,
            self.updated_at,
            self.history_start,
            self.history_bytes
        ];
        conn.execute(query, params).map_err(logged(
            "inserting into",
            "reports_documents",
            DatabaseError::InsertionFailure,
        ))?;
        Ok(conn.last_insert_rowid())
    }
}

impl Update for Report {
    type Column = ReportColumns;
}

impl Search for Report {
    type Column = ReportColumns;
}

impl Delete for Report {
    type Column = ReportColumns;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{insert_reports_library, reports_modules};
    use bookserver_core::{
        db::Database,
        test_support::{assert_tables_and_keys_in, insert_user, keyed, migrated_with},
    };

    #[test]
    fn a_reports_table_exists_and_a_report_reads_back_as_inserted() {
        let conn = migrated_with(&reports_modules());
        assert_tables_and_keys_in(&conn, &[keyed::<Report>()]);
        let report = Report {
            library_id: insert_reports_library(&conn, "Family"),
            created_by: Some(insert_user(&conn, "alice")),
            title: "Trip".to_string(),
            revision: 3,
            created_at: 10,
            updated_at: 20,
            history_start: 1,
            history_bytes: 300,
        };
        let id = Database::insert_with_connection(&conn, &report).unwrap();
        assert_eq!(
            Database::get_entry_with_connection::<Report>(&conn, id).unwrap(),
            report
        );
    }
}

//! The `reading_goals` table — each user's goal per day, week, month and year — and how a
//! `GoalPeriod` and a `GoalKind` are stored. Its key is two columns (user and period), so it gets
//! these dedicated functions instead of the generic `Extract` / `Update` traits.

use rusqlite::{
    params,
    types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, ValueRef},
    Connection, ToSql,
};

use crate::data_models::goal_model::{GoalKind, GoalPeriod, GoalTarget};
use bookserver_core::{database_related_scripts::db::logged, error_types::DatabaseError};

impl ToSql for GoalPeriod {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for GoalPeriod {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        GoalPeriod::from_name(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

impl ToSql for GoalKind {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for GoalKind {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        GoalKind::from_name(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

/// The user's goals, the shortest period first.
pub fn all(
    conn: &Connection,
    user_id: i64,
) -> Result<Vec<(GoalPeriod, GoalTarget)>, DatabaseError> {
    let mut goals: Vec<(GoalPeriod, GoalTarget)> = conn
        .prepare("SELECT period, kind, target FROM reading_goals WHERE user_id = ?1")
        .and_then(|mut statement| {
            statement
                .query_map([user_id], |row| {
                    let goal = GoalTarget {
                        kind: row.get("kind")?,
                        target: row.get("target")?,
                    };
                    Ok((row.get("period")?, goal))
                })?
                .collect()
        })
        .map_err(logged(
            "reading",
            "reading_goals",
            DatabaseError::QueryFailure,
        ))?;
    goals.sort_by_key(|(period, _)| *period);
    Ok(goals)
}

/// Sets the user's goal for the period, replacing an earlier one, of either kind.
pub fn set(
    conn: &Connection,
    user_id: i64,
    period: GoalPeriod,
    goal: GoalTarget,
) -> Result<(), DatabaseError> {
    conn.execute(
        "INSERT INTO reading_goals (user_id, period, kind, target) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (user_id, period) DO UPDATE SET kind = excluded.kind, target = excluded.target",
        params![user_id, period, goal.kind, goal.target],
    )
    .map_err(logged(
        "inserting into",
        "reading_goals",
        DatabaseError::InsertionFailure,
    ))?;
    Ok(())
}

/// Removes the user's goal for the period, if they have one.
pub fn remove(conn: &Connection, user_id: i64, period: GoalPeriod) -> Result<(), DatabaseError> {
    conn.execute(
        "DELETE FROM reading_goals WHERE user_id = ?1 AND period = ?2",
        params![user_id, period],
    )
    .map_err(logged(
        "deleting from",
        "reading_goals",
        DatabaseError::QueryFailure,
    ))?;
    Ok(())
}

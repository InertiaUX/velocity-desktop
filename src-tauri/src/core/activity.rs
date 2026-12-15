use rusqlite::Connection;
use serde::Serialize;

use crate::error::CoreError;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub id: i64,
    pub created_at: String,
    pub kind: String,
    pub message: String,
}

pub fn record(conn: &Connection, kind: &str, message: &str) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO activity_events (kind, message) VALUES (?1, ?2)",
        [kind, message],
    )?;
    Ok(())
}

pub fn list(conn: &Connection, limit: u32) -> Result<Vec<ActivityEvent>, CoreError> {
    let mut stmt = conn.prepare(
        "
        SELECT id, created_at, kind, message
        FROM activity_events
        ORDER BY id DESC
        LIMIT ?1
        ",
    )?;
    let rows = stmt.query_map([limit], |row| {
        Ok(ActivityEvent {
            id: row.get(0)?,
            created_at: row.get(1)?,
            kind: row.get(2)?,
            message: row.get(3)?,
        })
    })?;

    let mut events = Vec::new();
    for row in rows {
        events.push(row?);
    }
    Ok(events)
}

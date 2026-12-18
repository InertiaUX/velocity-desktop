use std::path::Path;

use rusqlite::Connection;

use crate::error::CoreError;

const SCHEMA_VERSION: i32 = 11;

pub fn open(path: &Path) -> Result<Connection, CoreError> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "
        PRAGMA foreign_keys = ON;
        PRAGMA journal_mode = WAL;
        PRAGMA busy_timeout = 5000;
        ",
    )?;
    Ok(conn)
}

pub fn migrate(conn: &Connection) -> Result<(), CoreError> {
    let mut version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        conn.execute_batch(
            "
            BEGIN;
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
            );
            CREATE TABLE IF NOT EXISTS activity_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
                kind TEXT NOT NULL,
                message TEXT NOT NULL
            );
            PRAGMA user_version = 1;
            COMMIT;
            ",
        )?;
        version = 1;
    }
    if version < 2 {
        conn.execute_batch(
            "
            BEGIN;
            CREATE TABLE IF NOT EXISTS consoles (
                id TEXT PRIMARY KEY,
                address TEXT NOT NULL,
                port INTEGER NOT NULL,
                name TEXT NOT NULL,
                source TEXT NOT NULL,
                engine_ok INTEGER NOT NULL DEFAULT 0,
                environment TEXT,
                manager_version TEXT,
                adapter TEXT,
                payload TEXT,
                hardware_verified INTEGER NOT NULL DEFAULT 0,
                last_seen_at TEXT,
                last_beacon_at TEXT,
                last_probe_at TEXT,
                last_error TEXT,
                created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
                UNIQUE(address, port)
            );
            PRAGMA user_version = 2;
            COMMIT;
            ",
        )?;
        version = 2;
    }
    if version < 3 {
        conn.execute_batch(
            "
            BEGIN;
            ALTER TABLE consoles ADD COLUMN kind TEXT NOT NULL DEFAULT 'manager';
            ALTER TABLE consoles ADD COLUMN link_state TEXT NOT NULL DEFAULT 'unlinked';
            ALTER TABLE consoles ADD COLUMN host_id TEXT;
            ALTER TABLE consoles ADD COLUMN host_type TEXT;
            ALTER TABLE consoles ADD COLUMN firmware TEXT;
            ALTER TABLE consoles ADD COLUMN firmware_label TEXT;
            ALTER TABLE consoles ADD COLUMN account_id TEXT;
            ALTER TABLE consoles ADD COLUMN link_method TEXT;
            ALTER TABLE consoles ADD COLUMN standby INTEGER NOT NULL DEFAULT 0;
            ALTER TABLE consoles ADD COLUMN paired_at TEXT;
            PRAGMA user_version = 3;
            COMMIT;
            ",
        )?;
    }
    if version < 4 {
        conn.execute_batch(
            "
            BEGIN;
            ALTER TABLE consoles ADD COLUMN approval_prefix TEXT;
            PRAGMA user_version = 4;
            COMMIT;
            ",
        )?;
        version = 4;
    }
    if version < 5 {
        conn.execute_batch(
            "
            BEGIN;
            ALTER TABLE consoles ADD COLUMN dt_hardware INTEGER;
            ALTER TABLE consoles ADD COLUMN dt_variant INTEGER;
            PRAGMA user_version = 5;
            COMMIT;
            ",
        )?;
        version = 5;
    }
    if version < 6 {
        conn.execute_batch(
            "
            BEGIN;
            CREATE TABLE IF NOT EXISTS save_jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
                operation TEXT NOT NULL,
                save_id TEXT NOT NULL,
                save_name TEXT NOT NULL,
                title_name TEXT NOT NULL,
                route TEXT NOT NULL,
                phase TEXT NOT NULL,
                state TEXT NOT NULL,
                error TEXT,
                summary TEXT
            );
            PRAGMA user_version = 6;
            COMMIT;
            ",
        )?;
    }
    if version < 7 {
        conn.execute_batch(
            "
            BEGIN;
            CREATE TABLE IF NOT EXISTS accounts (
                account_hex TEXT PRIMARY KEY,
                account_decimal TEXT NOT NULL,
                psn TEXT,
                source TEXT NOT NULL,
                console_name TEXT,
                updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
            );
            PRAGMA user_version = 7;
            COMMIT;
            ",
        )?;
    }
    if version < 8 {
        conn.execute_batch(
            "
            BEGIN;
            ALTER TABLE save_jobs ADD COLUMN output_path TEXT;
            PRAGMA user_version = 8;
            COMMIT;
            ",
        )?;
    }
    if version < 9 {
        conn.execute_batch(
            "
            BEGIN;
            ALTER TABLE consoles ADD COLUMN name_custom INTEGER NOT NULL DEFAULT 0;
            PRAGMA user_version = 9;
            COMMIT;
            ",
        )?;
    }
    if version < 10 {
        conn.execute_batch(
            "
            BEGIN;
            CREATE TABLE IF NOT EXISTS community_listings (
                id TEXT PRIMARY KEY,
                release_url TEXT NOT NULL UNIQUE,
                title_id TEXT,
                title_name TEXT NOT NULL,
                save_name TEXT NOT NULL,
                platform TEXT,
                seal TEXT,
                size INTEGER NOT NULL,
                downloads INTEGER NOT NULL DEFAULT 0,
                file_count INTEGER NOT NULL,
                package TEXT NOT NULL,
                listed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
            );
            PRAGMA user_version = 10;
            COMMIT;
            ",
        )?;
    }
    if version < 11 {
        conn.execute_batch(
            "
            BEGIN;
            ALTER TABLE community_listings ADD COLUMN description TEXT;
            PRAGMA user_version = 11;
            COMMIT;
            ",
        )?;
    }
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < SCHEMA_VERSION {
        return Err(CoreError::InvalidSetting(
            "Desktop database schema did not reach the current version.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::activity;
    use crate::core::settings::{self, DesktopSettings};

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("open sqlite");
        migrate(&conn).expect("migrate");
        conn
    }

    #[test]
    fn migrate_is_idempotent() {
        let conn = memory();
        migrate(&conn).expect("second migrate");
        let version: i32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn migrate_upgrades_from_version_1() {
        let conn = Connection::open_in_memory().expect("open sqlite");
        conn.execute_batch(
            "
            CREATE TABLE settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
            );
            CREATE TABLE activity_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
                kind TEXT NOT NULL,
                message TEXT NOT NULL
            );
            PRAGMA user_version = 1;
            ",
        )
        .expect("seed v1");
        migrate(&conn).expect("upgrade");
        let version: i32 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, SCHEMA_VERSION);
        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'consoles'",
                [],
                |row| row.get(0),
            )
            .expect("consoles table");
        assert_eq!(tables, 1);
        let kind: String = conn
            .query_row(
                "SELECT dflt_value FROM pragma_table_info('consoles') WHERE name = 'kind'",
                [],
                |row| row.get(0),
            )
            .expect("kind column");
        assert!(kind.contains("manager"));
    }

    #[test]
    fn settings_round_trip() {
        let conn = memory();
        let expected = std::path::Path::new("/tmp")
            .canonicalize()
            .expect("canonical /tmp")
            .to_string_lossy()
            .into_owned();
        let saved = settings::update(
            &conn,
            DesktopSettings {
                library_path: Some("/tmp".into()),
                backup_path: None,
                ..DesktopSettings::default()
            },
        )
        .expect("save settings");
        assert_eq!(saved.library_path.as_deref(), Some(expected.as_str()));
        assert!(saved.backup_path.is_none());
    }

    #[test]
    fn activity_records_newest_first() {
        let conn = memory();
        activity::record(&conn, "core", "first").expect("record first");
        activity::record(&conn, "settings", "second").expect("record second");
        let events = activity::list(&conn, 10).expect("list");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].message, "second");
        assert_eq!(events[1].message, "first");
    }
}

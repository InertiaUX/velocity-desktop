use std::net::SocketAddrV4;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::net::allowed_address;
use super::paths::{path_to_string, require_existing_dir};
use crate::error::CoreError;

const LIBRARY_PATH: &str = "library_path";
const BACKUP_PATH: &str = "backup_path";
const PAIRING_KEY_HELPER: &str = "pairing_key_helper";
const PAIRING_API_URL: &str = "pairing_api_url";
const PAIRING_API_TOKEN: &str = "pairing_api_token";
const AUTO_UPDATE: &str = "auto_update";
const REPORT_ERRORS: &str = "report_errors";
const PAIRING_HOST_NAME: &str = "pairing_host_name";
const PAYLOAD_PATH: &str = "payload_path";
pub const DEFAULT_PAIRING_API_URL: &str = "https://api.vty.dev";
pub const DEFAULT_PAIRING_HOST_NAME: &str = "Velocity Pairing";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopSettings {
    pub library_path: Option<String>,
    pub backup_path: Option<String>,
    /// Unused by the current pairing path. Kept so an older saved helper
    /// address is not dropped from the local settings store.
    #[serde(default)]
    pub pairing_key_helper: Option<String>,
    #[serde(default)]
    pub pairing_api_url: Option<String>,
    /// When omitted, a settings save leaves the stored choice alone.
    /// Missing storage means auto-update stays on.
    #[serde(default)]
    pub auto_update: Option<bool>,
    /// Error reports contain only fixed diagnostic categories and can be disabled locally.
    #[serde(default)]
    pub report_errors: Option<bool>,
    /// Name this computer shows during Data Transfer search.
    /// When omitted, a settings save leaves the stored name alone.
    #[serde(default)]
    pub pairing_host_name: Option<String>,
    /// Folder of payload files on this computer.
    /// When omitted, a settings save leaves the stored folder alone.
    #[serde(default)]
    pub payload_path: Option<String>,
}

pub fn load(conn: &Connection) -> Result<DesktopSettings, CoreError> {
    clear(conn, PAIRING_API_TOKEN)?;
    Ok(DesktopSettings {
        library_path: get(conn, LIBRARY_PATH)?,
        backup_path: get(conn, BACKUP_PATH)?,
        pairing_key_helper: get(conn, PAIRING_KEY_HELPER)?,
        pairing_api_url: Some(
            get(conn, PAIRING_API_URL)?
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| DEFAULT_PAIRING_API_URL.into()),
        ),
        auto_update: Some(auto_update_enabled(conn)?),
        report_errors: Some(error_reports_enabled(conn)?),
        pairing_host_name: Some(pairing_host_name(conn)?),
        payload_path: get(conn, PAYLOAD_PATH)?,
    })
}

pub fn pairing_host_name(conn: &Connection) -> Result<String, CoreError> {
    Ok(get(conn, PAIRING_HOST_NAME)?
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PAIRING_HOST_NAME.into()))
}

pub fn clean_host_name(input: &str) -> Result<String, CoreError> {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_control()) {
        return Err(CoreError::InvalidSetting(
            "Enter a name for this computer.".into(),
        ));
    }
    Ok(trimmed.chars().take(32).collect())
}

pub fn auto_update_enabled(conn: &Connection) -> Result<bool, CoreError> {
    Ok(get(conn, AUTO_UPDATE)?.as_deref() != Some("0"))
}

pub fn error_reports_enabled(conn: &Connection) -> Result<bool, CoreError> {
    Ok(get(conn, REPORT_ERRORS)?.as_deref() != Some("0"))
}

pub fn pairing_api_url(conn: &Connection) -> Result<String, CoreError> {
    Ok(get(conn, PAIRING_API_URL)?
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PAIRING_API_URL.into()))
}

/// The saved Velocity key helper address, when one is set and still valid.
pub fn pairing_key_helper(conn: &Connection) -> Result<Option<SocketAddrV4>, CoreError> {
    Ok(get(conn, PAIRING_KEY_HELPER)?.and_then(|value| parse_key_helper(&value).ok()))
}

/// Parse a key helper address. Only loopback, private, or link-local IPv4
/// addresses are accepted, so handshake values never leave the local network.
fn parse_key_helper(input: &str) -> Result<SocketAddrV4, CoreError> {
    let addr: SocketAddrV4 = input.trim().parse().map_err(|_| {
        CoreError::InvalidConsole("Enter the key helper as a local IPv4 address and port.".into())
    })?;
    if addr.port() == 0 || !allowed_address(*addr.ip()) {
        return Err(CoreError::InvalidConsole(
            "The key helper must be on a loopback, private, or link-local address.".into(),
        ));
    }
    Ok(addr)
}

pub fn parse_pairing_api_url(input: &str) -> Result<String, CoreError> {
    let value = input.trim().trim_end_matches('/').to_string();
    if value.is_empty() {
        return Ok(DEFAULT_PAIRING_API_URL.into());
    }
    let https = value.starts_with("https://");
    let loopback_http = value.starts_with("http://127.0.0.1")
        || value.starts_with("http://localhost")
        || value.starts_with("http://[::1]");
    if !https && !loopback_http {
        return Err(CoreError::InvalidSetting(
            "The pairing API URL must be HTTPS, or loopback HTTP for a local broker.".into(),
        ));
    }
    if value.contains(' ') || value.len() > 200 {
        return Err(CoreError::InvalidSetting(
            "The pairing API URL is not valid.".into(),
        ));
    }
    Ok(value)
}

pub fn update(conn: &Connection, incoming: DesktopSettings) -> Result<DesktopSettings, CoreError> {
    match incoming.library_path.as_deref() {
        Some(path) if path.trim().is_empty() => clear(conn, LIBRARY_PATH)?,
        Some(path) => set(
            conn,
            LIBRARY_PATH,
            &path_to_string(&require_existing_dir(path)?),
        )?,
        None => {}
    }

    match incoming.backup_path.as_deref() {
        Some(path) if path.trim().is_empty() => clear(conn, BACKUP_PATH)?,
        Some(path) => set(
            conn,
            BACKUP_PATH,
            &path_to_string(&require_existing_dir(path)?),
        )?,
        None => {}
    }

    match incoming.payload_path.as_deref() {
        Some(path) if path.trim().is_empty() => clear(conn, PAYLOAD_PATH)?,
        Some(path) => set(
            conn,
            PAYLOAD_PATH,
            &path_to_string(&require_existing_dir(path)?),
        )?,
        None => {}
    }

    match incoming.pairing_key_helper.as_deref() {
        Some(value) if value.trim().is_empty() => clear(conn, PAIRING_KEY_HELPER)?,
        Some(value) => set(
            conn,
            PAIRING_KEY_HELPER,
            &parse_key_helper(value)?.to_string(),
        )?,
        None => {}
    }

    match incoming.pairing_api_url.as_deref() {
        Some(value) => set(conn, PAIRING_API_URL, &parse_pairing_api_url(value)?)?,
        None => {}
    }

    if let Some(enabled) = incoming.auto_update {
        set(conn, AUTO_UPDATE, if enabled { "1" } else { "0" })?;
    }

    if let Some(enabled) = incoming.report_errors {
        set(conn, REPORT_ERRORS, if enabled { "1" } else { "0" })?;
    }

    if let Some(value) = incoming.pairing_host_name.as_deref() {
        set(conn, PAIRING_HOST_NAME, &clean_host_name(value)?)?;
    }

    load(conn)
}

fn get(conn: &Connection, key: &str) -> Result<Option<String>, CoreError> {
    conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
    .map_err(CoreError::from)
}

fn set(conn: &Connection, key: &str, value: &str) -> Result<(), CoreError> {
    conn.execute(
        "
        INSERT INTO settings (key, value, updated_at)
        VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
        ON CONFLICT(key) DO UPDATE SET
            value = excluded.value,
            updated_at = excluded.updated_at
        ",
        [key, value],
    )?;
    Ok(())
}

fn clear(conn: &Connection, key: &str) -> Result<(), CoreError> {
    conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("open sqlite");
        db::migrate(&conn).expect("migrate");
        conn
    }

    #[test]
    fn load_drops_a_saved_pairing_token() {
        let conn = memory();
        set(&conn, PAIRING_API_TOKEN, "pairing-ui-check").expect("store old token");
        let loaded = load(&conn).expect("reload");
        assert_eq!(
            loaded.pairing_api_url.as_deref(),
            Some(DEFAULT_PAIRING_API_URL)
        );
        assert!(get(&conn, PAIRING_API_TOKEN).expect("read token").is_none());
        let encoded = serde_json::to_string(&loaded).expect("serialize settings");
        assert!(!encoded.contains("pairing-ui-check"));
        assert!(!encoded.contains("pairingApiToken"));
    }

    #[test]
    fn auto_update_stays_on_until_turned_off() {
        let conn = memory();
        let loaded = load(&conn).expect("load");
        assert_eq!(loaded.auto_update, Some(true));
        let mut off = loaded.clone();
        off.auto_update = Some(false);
        let saved = update(&conn, off).expect("save");
        assert_eq!(saved.auto_update, Some(false));
        let mut folder_only = saved.clone();
        folder_only.auto_update = None;
        folder_only.library_path = None;
        let kept = update(&conn, folder_only).expect("keep");
        assert_eq!(kept.auto_update, Some(false));
    }

    #[test]
    fn the_computer_name_defaults_to_velocity_pairing() {
        let conn = memory();
        let loaded = load(&conn).expect("load");
        assert_eq!(
            loaded.pairing_host_name.as_deref(),
            Some(DEFAULT_PAIRING_HOST_NAME)
        );
        let mut named = loaded.clone();
        named.pairing_host_name = Some("Living room".into());
        let saved = update(&conn, named).expect("save");
        assert_eq!(saved.pairing_host_name.as_deref(), Some("Living room"));
        assert!(clean_host_name(" ").is_err());
    }
}

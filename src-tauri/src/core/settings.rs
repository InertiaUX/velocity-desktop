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
pub const DEFAULT_PAIRING_API_URL: &str = "https://api.vty.dev";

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
    /// Write-only. The status reply reports whether a token is saved.
    #[serde(default, skip_serializing)]
    pub pairing_api_token: Option<String>,
    #[serde(default)]
    pub pairing_api_token_set: bool,
}

pub fn load(conn: &Connection) -> Result<DesktopSettings, CoreError> {
    let token = get(conn, PAIRING_API_TOKEN)?;
    Ok(DesktopSettings {
        library_path: get(conn, LIBRARY_PATH)?,
        backup_path: get(conn, BACKUP_PATH)?,
        pairing_key_helper: get(conn, PAIRING_KEY_HELPER)?,
        pairing_api_url: Some(
            get(conn, PAIRING_API_URL)?
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| DEFAULT_PAIRING_API_URL.into()),
        ),
        pairing_api_token: None,
        pairing_api_token_set: token.as_ref().is_some_and(|value| !value.is_empty()),
    })
}

pub fn pairing_api_url(conn: &Connection) -> Result<String, CoreError> {
    Ok(get(conn, PAIRING_API_URL)?
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_PAIRING_API_URL.into()))
}

pub fn pairing_api_token(conn: &Connection) -> Result<Option<String>, CoreError> {
    Ok(get(conn, PAIRING_API_TOKEN)?.filter(|value| !value.is_empty()))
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

fn parse_pairing_api_token(input: &str) -> Result<String, CoreError> {
    let value = input.trim();
    if value.len() < 8 || value.len() >= 80 {
        return Err(CoreError::InvalidSetting(
            "The pairing API token is not valid.".into(),
        ));
    }
    if !value.bytes().all(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_' | b'.' | b'~' | b'+' | b'/')
    }) {
        return Err(CoreError::InvalidSetting(
            "The pairing API token is not valid.".into(),
        ));
    }
    Ok(value.to_string())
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

    match incoming.pairing_api_token.as_deref() {
        Some(value) if value.trim().is_empty() => clear(conn, PAIRING_API_TOKEN)?,
        Some(value) => set(conn, PAIRING_API_TOKEN, &parse_pairing_api_token(value)?)?,
        None => {}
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

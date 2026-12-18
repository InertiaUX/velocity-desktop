use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

use super::net::{ENGINE_FRESH_SECS, console_id, default_name, parse_console_target};
use super::playstation::{
    self, AccountIdentity, PlaystationSighting, account_hint, parse_account_id, playstation_id,
};
use super::probe::{ManagerStatus, probe_manager};
use crate::error::CoreError;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleRecord {
    pub id: String,
    pub address: String,
    pub port: u16,
    pub name: String,
    pub source: String,
    pub kind: String,
    pub link_state: String,
    pub engine_running: bool,
    pub reachable: bool,
    pub environment: Option<String>,
    pub manager_version: Option<String>,
    pub adapter: Option<String>,
    pub payload: Option<String>,
    pub host_id: Option<String>,
    pub host_type: Option<String>,
    pub firmware: Option<String>,
    pub firmware_label: Option<String>,
    pub account_saved: bool,
    pub account_hint: Option<String>,
    pub link_method: Option<String>,
    pub standby: bool,
    pub hardware_verified: bool,
    pub last_seen_at: Option<String>,
    pub last_beacon_at: Option<String>,
    pub last_probe_at: Option<String>,
    pub paired_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub manager_running: bool,
    pub manager_port: Option<u16>,
}

pub fn list(conn: &Connection) -> Result<Vec<ConsoleRecord>, CoreError> {
    let all = list_all(conn)?;
    let playstation_addresses: HashSet<String> = all
        .iter()
        .filter(|console| console.kind == "playstation" && is_visible(console))
        .map(|console| console.address.clone())
        .collect();
    let mut managers = HashMap::new();
    for console in &all {
        if console.kind == "playstation" || !is_visible(console) {
            continue;
        }
        managers.insert(
            console.address.clone(),
            (console.port, console.engine_running),
        );
    }

    Ok(all
        .into_iter()
        .filter(|console| {
            if !is_visible(console) {
                return false;
            }
            console.kind == "playstation" || !playstation_addresses.contains(&console.address)
        })
        .map(|mut console| {
            if console.kind == "playstation"
                && let Some((port, running)) = managers.get(&console.address)
            {
                console.manager_port = Some(*port);
                console.manager_running = *running;
            }
            console
        })
        .collect())
}

pub fn list_all(conn: &Connection) -> Result<Vec<ConsoleRecord>, CoreError> {
    let mut stmt = conn.prepare(
        "
        SELECT id, address, port, name, source, kind, link_state, engine_ok, environment,
               manager_version, adapter, payload, host_id, host_type, firmware, firmware_label,
               account_id, link_method, standby, hardware_verified, last_seen_at, last_beacon_at,
               last_probe_at, paired_at, last_error, created_at,
               CASE
                 WHEN last_probe_at IS NOT NULL
                  AND last_probe_at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1)
                 THEN 1 ELSE 0
               END AS recently_checked,
               CASE
                 WHEN engine_ok = 1
                  AND last_probe_at IS NOT NULL
                  AND last_probe_at >= strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1)
                 THEN 1 ELSE 0
               END AS engine_running
        FROM consoles
        ORDER BY kind DESC, link_state DESC, name COLLATE NOCASE, address
        ",
    )?;
    let freshness = format!("-{ENGINE_FRESH_SECS} seconds");
    let rows = stmt.query_map([freshness], |row| {
        let kind: String = row.get(5)?;
        let recently_checked = row.get::<_, i64>(26)? == 1;
        let engine_running = row.get::<_, i64>(27)? == 1;
        let account_id: Option<String> = row.get(16)?;
        Ok(ConsoleRecord {
            id: row.get(0)?,
            address: row.get(1)?,
            port: row.get::<_, i64>(2)? as u16,
            name: row.get(3)?,
            source: row.get(4)?,
            kind: kind.clone(),
            link_state: row.get(6)?,
            engine_running,
            reachable: if kind == "playstation" {
                recently_checked && row.get::<_, Option<String>>(24)?.is_none()
            } else {
                engine_running
            },
            environment: row.get(8)?,
            manager_version: row.get(9)?,
            adapter: row.get(10)?,
            payload: row.get(11)?,
            host_id: row.get(12)?,
            host_type: row.get(13)?,
            firmware: row.get(14)?,
            firmware_label: row.get(15)?,
            account_saved: account_id.as_ref().is_some_and(|value| !value.is_empty()),
            account_hint: account_id.as_deref().map(account_hint),
            link_method: row.get(17)?,
            standby: row.get::<_, i64>(18)? == 1,
            hardware_verified: row.get::<_, i64>(19)? == 1,
            last_seen_at: row.get(20)?,
            last_beacon_at: row.get(21)?,
            last_probe_at: row.get(22)?,
            paired_at: row.get(23)?,
            last_error: row.get(24)?,
            created_at: row.get(25)?,
            manager_running: false,
            manager_port: None,
        })
    })?;

    let mut consoles = Vec::new();
    for row in rows {
        consoles.push(row?);
    }
    Ok(consoles)
}

pub fn count(conn: &Connection) -> Result<u32, CoreError> {
    Ok(list(conn)?.len() as u32)
}

pub fn any_engine_running(conn: &Connection) -> Result<bool, CoreError> {
    Ok(list_all(conn)?.iter().any(|console| console.engine_running))
}

pub fn prune_placeholders(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "
        DELETE FROM consoles
        WHERE environment = 'host-preview'
           OR address LIKE '127.%'
           OR (last_seen_at IS NULL AND IFNULL(link_state, '') != 'linked')
        ",
        [],
    )?;
    Ok(())
}

fn is_visible(console: &ConsoleRecord) -> bool {
    if console.environment.as_deref() == Some("host-preview") {
        return false;
    }
    if console.address.starts_with("127.") {
        return false;
    }
    console.last_seen_at.is_some() || console.link_state == "linked"
}

pub fn add_manual(
    conn: &Connection,
    address: &str,
    port: Option<u16>,
) -> Result<ConsoleRecord, CoreError> {
    let (ip, port) = parse_console_target(address, port)?;
    let id = console_id(ip, port);
    ensure_row(conn, &id, ip, port, "manual", None)?;
    match probe_manager(ip, port, std::time::Duration::from_millis(1200)) {
        Ok(status) => apply_probe_ok(conn, &id, &status, None)?,
        Err(err) => apply_probe_err(conn, &id, &err.to_string())?,
    }
    get(conn, &id)?
        .ok_or_else(|| CoreError::InvalidConsole("The console could not be saved.".into()))
}

pub fn add_playstation(conn: &Connection, address: &str) -> Result<ConsoleRecord, CoreError> {
    let (ip, _) = parse_console_target(address, None)?;
    match playstation::probe_address(ip)? {
        Some(sighting) => {
            apply_playstation(conn, &sighting, "manual")?;
        }
        None => apply_playstation_miss(conn, ip, "manual")?,
    }
    let id = find_playstation_id(conn, None, ip)?;
    get(conn, &id)?
        .ok_or_else(|| CoreError::InvalidConsole("The PlayStation could not be saved.".into()))
}

pub fn probe_id(conn: &Connection, id: &str) -> Result<ConsoleRecord, CoreError> {
    let current = get(conn, id)?.ok_or_else(|| {
        CoreError::InvalidConsole("That console is not in the local registry.".into())
    })?;
    let ip = current.address.parse::<Ipv4Addr>().map_err(|_| {
        CoreError::InvalidConsole("The saved console address is not a valid IPv4 address.".into())
    })?;
    if current.kind == "playstation" {
        match playstation::probe_address(ip)? {
            Some(sighting) => {
                apply_playstation(conn, &sighting, &current.source)?;
            }
            None => {
                apply_playstation_error(conn, id, "This PlayStation did not answer discovery.")?
            }
        }
    } else {
        match probe_manager(ip, current.port, std::time::Duration::from_millis(1200)) {
            Ok(status) => apply_probe_ok(conn, id, &status, current.payload.as_deref())?,
            Err(err) => apply_probe_err(conn, id, &err.to_string())?,
        }
    }
    get(conn, id)?
        .ok_or_else(|| CoreError::InvalidConsole("The console could not be saved.".into()))
}

pub fn refresh_registered(conn: &Connection) -> Result<Vec<ConsoleRecord>, CoreError> {
    let current = list_all(conn)?;
    for console in current {
        let _ = probe_id(conn, &console.id);
    }
    prune_placeholders(conn)?;
    list(conn)
}

pub fn rename(conn: &Connection, id: &str, name: &str) -> Result<ConsoleRecord, CoreError> {
    let name = clean_name(name)?;
    let changed = conn.execute(
        "UPDATE consoles SET name = ?2, name_custom = 1 WHERE id = ?1",
        rusqlite::params![id, name],
    )?;
    if changed == 0 {
        return Err(CoreError::InvalidConsole(
            "That console is not in the local registry.".into(),
        ));
    }
    get(conn, id)?.ok_or_else(|| {
        CoreError::InvalidConsole("That console is not in the local registry.".into())
    })
}

pub fn clean_name(name: &str) -> Result<String, CoreError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().any(|ch| ch.is_control()) {
        return Err(CoreError::InvalidConsole(
            "Enter a name for this console.".into(),
        ));
    }
    Ok(trimmed.chars().take(32).collect())
}

pub fn forget(conn: &Connection, id: &str) -> Result<(), CoreError> {
    let changed = conn.execute("DELETE FROM consoles WHERE id = ?1", [id])?;
    if changed == 0 {
        return Err(CoreError::InvalidConsole(
            "That console is not in the local registry.".into(),
        ));
    }
    Ok(())
}

pub fn apply_playstation(
    conn: &Connection,
    sighting: &PlaystationSighting,
    source: &str,
) -> Result<String, CoreError> {
    let id = find_playstation_id(conn, sighting.host_id.as_deref(), sighting.address)?;
    let name = sighting
        .host_name
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| sighting.address.to_string());
    drop_address_conflict(conn, &id, sighting.address, sighting.port)?;
    let existing = get(conn, &id)?;
    if existing.is_none() {
        conn.execute(
            "
            INSERT INTO consoles (
                id, address, port, name, source, kind, link_state, environment, host_id, host_type,
                firmware, firmware_label, standby, last_error, last_probe_at, last_seen_at
            )
            VALUES (
                ?1, ?2, ?3, ?4, ?5, 'playstation', 'unlinked', 'stock-ps5', ?6, ?7, ?8, ?9, ?10, NULL,
                strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
            )
            ",
            rusqlite::params![
                id,
                sighting.address.to_string(),
                sighting.port as i64,
                name,
                source,
                sighting.host_id,
                sighting.host_type,
                sighting.firmware,
                sighting.firmware_label,
                if sighting.standby { 1 } else { 0 }
            ],
        )?;
    } else {
        conn.execute(
            "
            UPDATE consoles
            SET address = ?2,
                port = ?3,
                name = CASE WHEN name_custom = 1 THEN name ELSE ?4 END,
                source = CASE WHEN ?5 = 'manual' THEN 'manual' ELSE source END,
                kind = 'playstation',
                environment = 'stock-ps5',
                host_id = COALESCE(?6, host_id),
                host_type = COALESCE(?7, host_type),
                firmware = COALESCE(?8, firmware),
                firmware_label = COALESCE(?9, firmware_label),
                standby = ?10,
                last_error = NULL,
                last_probe_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
                last_seen_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
            WHERE id = ?1
            ",
            rusqlite::params![
                id,
                sighting.address.to_string(),
                sighting.port as i64,
                name,
                source,
                sighting.host_id,
                sighting.host_type,
                sighting.firmware,
                sighting.firmware_label,
                if sighting.standby { 1 } else { 0 }
            ],
        )?;
    }
    Ok(id)
}

pub fn link_playstation(
    conn: &Connection,
    id: &str,
    account_id: Option<&str>,
    usb_path: Option<&str>,
    usb_account: Option<&str>,
) -> Result<ConsoleRecord, CoreError> {
    let current = get(conn, id)?.ok_or_else(|| {
        CoreError::InvalidConsole("That console is not in the local registry.".into())
    })?;
    if current.kind != "playstation" {
        return Err(CoreError::InvalidConsole(
            "Only a found PlayStation can be linked this way.".into(),
        ));
    }
    let (account, method) = resolve_link_account(account_id, usb_path, usb_account)?;
    let prefix = playstation::approval_prefix(&account)?;
    conn.execute(
        "
        UPDATE consoles
        SET link_state = 'linked',
            account_id = ?2,
            link_method = ?3,
            approval_prefix = ?4,
            paired_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
            last_error = NULL
        WHERE id = ?1
        ",
        rusqlite::params![id, account.decimal, method, prefix],
    )?;
    get(conn, id)?
        .ok_or_else(|| CoreError::InvalidConsole("The linked console could not be saved.".into()))
}

/// Link method stored when the identifier came from a Data Transfer session.
pub const LINK_METHOD_DATA_TRANSFER: &str = "data-transfer";

/// Save a pairing identifier read from a Data Transfer session.
///
/// `prefix_hex` is the 32-byte identifier as 64 hex characters. A saved
/// account stays only when its own identifier matches the captured one.
pub fn save_pairing_identifier(
    conn: &Connection,
    id: &str,
    prefix_hex: &str,
) -> Result<ConsoleRecord, CoreError> {
    let current = get(conn, id)?.ok_or_else(|| {
        CoreError::InvalidConsole("That console is not in the local registry.".into())
    })?;
    if current.kind != "playstation" {
        return Err(CoreError::InvalidConsole(
            "Only a found PlayStation can be paired this way.".into(),
        ));
    }
    let prefix = prefix_hex.trim().to_ascii_lowercase();
    if prefix.len() != 64 || !prefix.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(CoreError::InvalidConsole(
            "The pairing identifier is not 32 bytes.".into(),
        ));
    }
    conn.execute(
        "
        UPDATE consoles
        SET link_state = 'linked',
            account_id = CASE WHEN approval_prefix = ?2 THEN account_id ELSE NULL END,
            link_method = ?3,
            approval_prefix = ?2,
            paired_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
            last_error = NULL
        WHERE id = ?1
        ",
        rusqlite::params![id, prefix, LINK_METHOD_DATA_TRANSFER],
    )?;
    get(conn, id)?
        .ok_or_else(|| CoreError::InvalidConsole("The paired console could not be saved.".into()))
}

/// Hardware id and client variant that this console last accepted for Data Transfer.
pub fn dt_profile(conn: &Connection, id: &str) -> Result<Option<(u32, u32)>, CoreError> {
    let row: Option<(Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT dt_hardware, dt_variant FROM consoles WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((Some(hardware), Some(variant))) if hardware >= 0 && variant >= 0 => {
            Some((hardware as u32, variant as u32))
        }
        _ => None,
    })
}

/// Remember the approval hardware id and variant that this console accepted.
pub fn save_dt_profile(
    conn: &Connection,
    id: &str,
    hardware: u32,
    variant: u32,
) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE consoles SET dt_hardware = ?2, dt_variant = ?3 WHERE id = ?1",
        rusqlite::params![id, hardware as i64, variant as i64],
    )?;
    Ok(())
}

/// Read the saved Data Transfer approval prefix for a console, if present.
pub fn approval_prefix(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    let prefix: Option<String> = conn
        .query_row(
            "SELECT approval_prefix FROM consoles WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(prefix.filter(|value| !value.is_empty()))
}

pub fn unpair_playstation(conn: &Connection, id: &str) -> Result<ConsoleRecord, CoreError> {
    let current = get(conn, id)?.ok_or_else(|| {
        CoreError::InvalidConsole("That console is not in the local registry.".into())
    })?;
    if current.kind != "playstation" {
        return Err(CoreError::InvalidConsole(
            "Only a found PlayStation can forget a pairing this way.".into(),
        ));
    }
    conn.execute(
        "
        UPDATE consoles
        SET link_state = 'unlinked',
            account_id = NULL,
            link_method = NULL,
            approval_prefix = NULL,
            paired_at = NULL,
            last_error = NULL
        WHERE id = ?1
        ",
        [id],
    )?;
    get(conn, id)?
        .ok_or_else(|| CoreError::InvalidConsole("The unpaired console could not be saved.".into()))
}

pub struct DiscoveryUpdate<'a> {
    pub ip: Ipv4Addr,
    pub port: u16,
    pub source: &'a str,
    pub payload: Option<&'a str>,
    pub status: Option<&'a ManagerStatus>,
    pub error: Option<&'a str>,
    pub beacon: bool,
}

pub fn apply_discovered(conn: &Connection, update: DiscoveryUpdate<'_>) -> Result<(), CoreError> {
    let id = console_id(update.ip, update.port);
    ensure_row(
        conn,
        &id,
        update.ip,
        update.port,
        update.source,
        update.payload,
    )?;
    if update.beacon {
        conn.execute(
            "
            UPDATE consoles
            SET last_beacon_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
                last_seen_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
                payload = COALESCE(?2, payload)
            WHERE id = ?1
            ",
            rusqlite::params![id, update.payload],
        )?;
    }
    if let Some(status) = update.status {
        apply_probe_ok(conn, &id, status, update.payload)?;
    } else if let Some(error) = update.error {
        apply_probe_err(conn, &id, error)?;
    }
    Ok(())
}

fn resolve_link_account(
    account_id: Option<&str>,
    usb_path: Option<&str>,
    usb_account: Option<&str>,
) -> Result<(AccountIdentity, &'static str), CoreError> {
    if let Some(account_id) = account_id.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok((parse_account_id(account_id)?, "account-id"));
    }
    if let Some(usb_account) = usb_account.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok((parse_account_id(usb_account)?, "usb-backup"));
    }
    if let Some(usb_path) = usb_path.map(str::trim).filter(|value| !value.is_empty()) {
        let found = playstation::find_usb_accounts(usb_path)?;
        if found.len() == 1 {
            return Ok((found[0].clone(), "usb-backup"));
        }
        return Err(CoreError::InvalidConsole(
            "That USB backup has more than one account folder. Choose the account for this console."
                .into(),
        ));
    }
    Err(CoreError::InvalidConsole(
        "Enter the decimal PSN account ID, or choose a PS4 USB backup folder.".into(),
    ))
}

fn apply_playstation_miss(conn: &Connection, ip: Ipv4Addr, source: &str) -> Result<(), CoreError> {
    let id = find_playstation_id(conn, None, ip)?;
    if get(conn, &id)?.is_none() {
        conn.execute(
            "
            INSERT INTO consoles (
                id, address, port, name, source, kind, link_state, environment, last_error,
                last_probe_at
            )
            VALUES (
                ?1, ?2, ?3, ?4, ?5, 'playstation', 'unlinked', 'stock-ps5', ?6,
                strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
            )
            ",
            rusqlite::params![
                id,
                ip.to_string(),
                playstation::DDP_PORT_REMOTE as i64,
                ip.to_string(),
                source,
                "This PlayStation did not answer discovery."
            ],
        )?;
    } else {
        apply_playstation_error(conn, &id, "This PlayStation did not answer discovery.")?;
    }
    Ok(())
}

fn apply_playstation_error(conn: &Connection, id: &str, error: &str) -> Result<(), CoreError> {
    conn.execute(
        "
        UPDATE consoles
        SET last_error = ?2,
            last_probe_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
        WHERE id = ?1
        ",
        rusqlite::params![id, error],
    )?;
    Ok(())
}

fn drop_address_conflict(
    conn: &Connection,
    keep_id: &str,
    ip: Ipv4Addr,
    port: u16,
) -> Result<(), CoreError> {
    conn.execute(
        "
        DELETE FROM consoles
        WHERE kind = 'playstation'
          AND address = ?1
          AND port = ?2
          AND id != ?3
          AND link_state != 'linked'
        ",
        rusqlite::params![ip.to_string(), port as i64, keep_id],
    )?;
    Ok(())
}

fn find_playstation_id(
    conn: &Connection,
    host_id: Option<&str>,
    ip: Ipv4Addr,
) -> Result<String, CoreError> {
    if let Some(host_id) = host_id.filter(|value| !value.is_empty()) {
        let id = playstation_id(Some(host_id), ip);
        let exists: Option<String> = conn
            .query_row(
                "SELECT id FROM consoles WHERE id = ?1 OR (kind = 'playstation' AND host_id = ?2)",
                rusqlite::params![id, host_id.to_ascii_uppercase()],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing) = exists {
            return Ok(existing);
        }
        return Ok(id);
    }
    let existing: Option<String> = conn
        .query_row(
            "SELECT id FROM consoles WHERE kind = 'playstation' AND address = ?1",
            [ip.to_string()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(existing.unwrap_or_else(|| playstation_id(None, ip)))
}

fn ensure_row(
    conn: &Connection,
    id: &str,
    ip: Ipv4Addr,
    port: u16,
    source: &str,
    payload: Option<&str>,
) -> Result<(), CoreError> {
    let existing: Option<String> = conn
        .query_row("SELECT source FROM consoles WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    if existing.is_some() {
        if source == "manual" {
            conn.execute("UPDATE consoles SET source = 'manual' WHERE id = ?1", [id])?;
        }
        return Ok(());
    }
    conn.execute(
        "
        INSERT INTO consoles (id, address, port, name, source, payload, kind, link_state)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'manager', 'unlinked')
        ",
        rusqlite::params![
            id,
            ip.to_string(),
            port as i64,
            default_name(None, ip),
            source,
            payload
        ],
    )?;
    Ok(())
}

fn apply_probe_ok(
    conn: &Connection,
    id: &str,
    status: &ManagerStatus,
    payload: Option<&str>,
) -> Result<(), CoreError> {
    let ip = get(conn, id)?
        .and_then(|console| console.address.parse::<Ipv4Addr>().ok())
        .unwrap_or(Ipv4Addr::UNSPECIFIED);
    conn.execute(
        "
        UPDATE consoles
        SET engine_ok = 1,
            name = CASE WHEN name_custom = 1 THEN name ELSE ?2 END,
            environment = ?3,
            manager_version = ?4,
            adapter = ?5,
            payload = COALESCE(?6, payload),
            hardware_verified = ?7,
            last_error = NULL,
            last_probe_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
            last_seen_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
        WHERE id = ?1
        ",
        rusqlite::params![
            id,
            default_name(Some(&status.environment), ip),
            status.environment,
            status.version,
            status.adapter,
            payload,
            if status.hardware_verified { 1 } else { 0 }
        ],
    )?;
    Ok(())
}

fn apply_probe_err(conn: &Connection, id: &str, error: &str) -> Result<(), CoreError> {
    conn.execute(
        "
        UPDATE consoles
        SET engine_ok = 0,
            last_error = ?2,
            last_probe_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
        WHERE id = ?1
        ",
        rusqlite::params![id, error],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<ConsoleRecord>, CoreError> {
    Ok(list_all(conn)?.into_iter().find(|console| console.id == id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;
    use crate::core::playstation::{DDP_PORT_REMOTE, parse_reply};

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("open sqlite");
        db::migrate(&conn).expect("migrate");
        conn
    }

    fn sighting() -> PlaystationSighting {
        parse_reply(
            b"HTTP/1.1 200 Ok\nhost-id:A1B2C3D4E5F6\nhost-type:PS5\nhost-name:Living Room\nsystem-version:14400005\n",
            Ipv4Addr::new(192, 168, 50, 20),
            DDP_PORT_REMOTE,
        )
        .expect("sighting")
    }

    #[test]
    fn manual_add_saves_unreachable_console() {
        let conn = memory();
        let saved = add_manual(&conn, "192.168.50.20", Some(8888)).expect("add");
        assert_eq!(saved.address, "192.168.50.20");
        assert_eq!(saved.kind, "manager");
        assert!(!saved.engine_running);
        assert_eq!(list_all(&conn).expect("all").len(), 1);
        assert_eq!(count(&conn).expect("count"), 0);
    }

    #[test]
    fn hides_host_preview_and_unanswered_managers() {
        let conn = memory();
        conn.execute(
            "
            INSERT INTO consoles (id, address, port, name, source, kind, environment, last_seen_at)
            VALUES
              ('preview', '127.0.0.1', 8888, 'Host preview', 'scan', 'manager', 'host-preview', '2026-12-14T21:00:00Z'),
              ('stale', '192.168.50.20', 8888, '192.168.50.20', 'manual', 'manager', NULL, NULL)
            ",
            [],
        )
        .expect("seed");
        assert_eq!(list_all(&conn).expect("all").len(), 2);
        assert!(list(&conn).expect("visible").is_empty());
        prune_placeholders(&conn).expect("prune");
        assert!(list_all(&conn).expect("after prune").is_empty());
    }

    #[test]
    fn hides_manager_row_when_the_same_playstation_is_saved() {
        let conn = memory();
        let playstation = apply_playstation(&conn, &sighting(), "ddp").expect("save");
        conn.execute(
            "
            INSERT INTO consoles (
              id, address, port, name, source, kind, environment, engine_ok, last_seen_at, last_probe_at
            )
            VALUES (
              'con-192-168-50-20-8888', '192.168.50.20', 8888, 'PlayStation', 'beacon',
              'manager', 'ps5-unverified', 1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
              strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
            )
            ",
            [],
        )
        .expect("manager");
        let visible = list(&conn).expect("visible");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, playstation);
        assert_eq!(visible[0].kind, "playstation");
        assert!(visible[0].manager_running);
        assert_eq!(visible[0].manager_port, Some(8888));
        assert_eq!(count(&conn).expect("count"), 1);
        assert_eq!(list_all(&conn).expect("all").len(), 2);
    }

    #[test]
    fn a_renamed_console_keeps_its_name_on_the_next_search() {
        let conn = memory();
        let id = apply_playstation(&conn, &sighting(), "ddp").expect("save");
        let renamed = rename(&conn, &id, "Den").expect("rename");
        assert_eq!(renamed.name, "Den");
        apply_playstation(&conn, &sighting(), "ddp").expect("search again");
        let again = get(&conn, &id).expect("load").expect("row");
        assert_eq!(again.name, "Den");
        assert!(clean_name("  ").is_err());
    }

    #[test]
    fn forget_removes_console() {
        let conn = memory();
        let saved = add_manual(&conn, "127.0.0.1", Some(1)).expect("add");
        forget(&conn, &saved.id).expect("forget");
        assert_eq!(count(&conn).expect("count"), 0);
    }

    #[test]
    fn playstation_link_saves_account_without_exposing_it() {
        let conn = memory();
        let id = apply_playstation(&conn, &sighting(), "ddp").expect("save");
        let linked =
            link_playstation(&conn, &id, Some("123456789012345678"), None, None).expect("link");
        assert_eq!(linked.kind, "playstation");
        assert_eq!(linked.link_state, "linked");
        assert!(linked.account_saved);
        assert_eq!(linked.account_hint.as_deref(), Some("Account ending 5678"));
        assert_eq!(linked.name, "Living Room");
        assert!(!linked.hardware_verified);
        let stored: String = conn
            .query_row(
                "SELECT account_id FROM consoles WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .expect("stored account");
        assert_eq!(stored, "123456789012345678");
        let prefix: String = conn
            .query_row(
                "SELECT approval_prefix FROM consoles WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .expect("stored prefix");
        assert_eq!(
            prefix,
            "863fab840f7768ca6fc9ba1bf6444924e4907c18f57fea985e148a307471e984"
        );
        let unpaired = unpair_playstation(&conn, &id).expect("unpair");
        assert_eq!(unpaired.link_state, "unlinked");
        assert!(!unpaired.account_saved);
        assert!(unpaired.account_hint.is_none());
        let cleared: Option<String> = conn
            .query_row(
                "SELECT account_id FROM consoles WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .expect("cleared account");
        assert!(cleared.is_none());
        let cleared_prefix: Option<String> = conn
            .query_row(
                "SELECT approval_prefix FROM consoles WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .expect("cleared prefix");
        assert!(cleared_prefix.is_none());
    }

    #[test]
    fn captured_identifier_links_the_console() {
        let conn = memory();
        let id = apply_playstation(&conn, &sighting(), "ddp").expect("save");
        let matching = "863fab840f7768ca6fc9ba1bf6444924e4907c18f57fea985e148a307471e984";
        let other = "cd2662154e6d76b2b2b92e70c0cac3ccf534f9b74eb5b89819ec509083d00a50";

        assert!(save_pairing_identifier(&conn, &id, "abcd").is_err());

        let saved = save_pairing_identifier(&conn, &id, &matching.to_uppercase()).expect("save");
        assert_eq!(saved.link_state, "linked");
        assert_eq!(
            saved.link_method.as_deref(),
            Some(LINK_METHOD_DATA_TRANSFER)
        );
        assert!(saved.paired_at.is_some());
        assert!(!saved.account_saved);
        assert!(!saved.hardware_verified);

        // A saved account stays only while its identifier matches the capture.
        link_playstation(&conn, &id, Some("123456789012345678"), None, None).expect("link");
        let kept = save_pairing_identifier(&conn, &id, matching).expect("same identifier");
        assert!(kept.account_saved);
        let replaced = save_pairing_identifier(&conn, &id, other).expect("new identifier");
        assert!(!replaced.account_saved);
        let prefix: String = conn
            .query_row(
                "SELECT approval_prefix FROM consoles WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .expect("stored prefix");
        assert_eq!(prefix, other);
    }

    #[test]
    fn playstation_rediscovery_keeps_the_same_host() {
        let conn = memory();
        let first = apply_playstation(&conn, &sighting(), "ddp").expect("first");
        let mut moved = sighting();
        moved.address = Ipv4Addr::new(192, 168, 50, 21);
        let second = apply_playstation(&conn, &moved, "ddp").expect("second");
        assert_eq!(first, second);
        assert_eq!(count(&conn).expect("count"), 1);
        let saved = get(&conn, &first).expect("get").expect("row");
        assert_eq!(saved.address, "192.168.50.21");
    }
}

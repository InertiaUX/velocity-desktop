use std::collections::HashSet;
use std::net::Ipv4Addr;
use std::time::Duration;

use rusqlite::{Connection, params};
use serde::Serialize;

use super::consoles;
use super::net::allowed_address;
use super::playstation::{AccountIdentity, parse_account_id};
use super::probe::probe_manager;
use crate::error::CoreError;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PsnAccount {
    pub account_id: String,
    pub account_hex: String,
    pub psn: Option<String>,
    pub source: String,
    pub console_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ManagerTarget {
    pub name: String,
    pub address: Ipv4Addr,
    pub port: u16,
}

#[derive(Debug, Clone)]
pub struct Incoming {
    identity: AccountIdentity,
    psn: Option<String>,
    source: String,
    console_name: Option<String>,
}

pub fn list(conn: &Connection) -> Result<Vec<PsnAccount>, CoreError> {
    let mut stmt = conn.prepare(
        "
        SELECT account_decimal, account_hex, psn, source, console_name
        FROM accounts
        ORDER BY CASE WHEN psn IS NULL OR psn = '' THEN 1 ELSE 0 END,
                 psn COLLATE NOCASE,
                 account_decimal
        ",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(PsnAccount {
            account_id: row.get(0)?,
            account_hex: row.get(1)?,
            psn: row.get(2)?,
            source: row.get(3)?,
            console_name: row.get(4)?,
        })
    })?;
    let mut accounts = Vec::new();
    for row in rows {
        accounts.push(row?);
    }
    Ok(accounts)
}

pub fn count(conn: &Connection) -> Result<u32, CoreError> {
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM accounts", [], |row| row.get(0))?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

pub fn manager_targets(conn: &Connection) -> Result<Vec<ManagerTarget>, CoreError> {
    let consoles = consoles::list(conn)?;
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for console in consoles {
        if console.environment.as_deref() == Some("host-preview") {
            continue;
        }
        let port = if console.kind == "playstation" {
            if !console.manager_running {
                continue;
            }
            console.manager_port.unwrap_or(0)
        } else if console.engine_running {
            console.port
        } else {
            continue;
        };
        if port == 0 {
            continue;
        }
        let Ok(address) = console.address.parse::<Ipv4Addr>() else {
            continue;
        };
        if !allowed_address(address) || !seen.insert((address, port)) {
            continue;
        }
        if probe_manager(address, port, Duration::from_millis(700)).is_err() {
            continue;
        }
        targets.push(ManagerTarget {
            name: console.name,
            address,
            port,
        });
    }
    Ok(targets)
}

pub fn fetch_manager_accounts(targets: &[ManagerTarget]) -> Vec<Incoming> {
    let Ok(client) = http_client() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for target in targets {
        let url = format!("http://{}:{}/v1/users", target.address, target.port);
        let Ok(response) = client.get(url).send() else {
            continue;
        };
        if !response.status().is_success() {
            continue;
        }
        let Ok(body) = response.text() else {
            continue;
        };
        found.extend(users_from_body(&body, &target.name));
    }
    found
}

pub fn lookup_psn(targets: &[ManagerTarget], psn: &str) -> Result<Option<Incoming>, CoreError> {
    if targets.is_empty() {
        return Err(CoreError::Probe(
            "No Velocity manager is answering. Leave the PlayStation on with Velocity running, then try again."
                .into(),
        ));
    }
    let client = http_client()?;
    let mut answered = false;
    for target in targets {
        let url = format!(
            "http://{}:{}/v1/accounts/lookup",
            target.address, target.port
        );
        let Ok(response) = client
            .post(url)
            .json(&serde_json::json!({ "username": psn }))
            .send()
        else {
            continue;
        };
        answered = true;
        if response.status().as_u16() == 404 {
            continue;
        }
        if !response.status().is_success() {
            continue;
        }
        let Ok(body) = response.text() else {
            continue;
        };
        if let Some(found) = lookup_from_body(&body, psn, &target.name) {
            return Ok(Some(found));
        }
    }
    if !answered {
        return Err(CoreError::Probe(
            "A Velocity manager did not answer. Check for accounts again in a moment.".into(),
        ));
    }
    Ok(None)
}

pub fn check(conn: &Connection, found: &[Incoming]) -> Result<Vec<PsnAccount>, CoreError> {
    for account in found {
        remember(conn, account)?;
    }
    import_linked_consoles(conn)?;
    list(conn)
}

pub fn remember(conn: &Connection, account: &Incoming) -> Result<(), CoreError> {
    conn.execute(
        "
        INSERT INTO accounts (account_hex, account_decimal, psn, source, console_name, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
        ON CONFLICT(account_hex) DO UPDATE SET
            account_decimal = excluded.account_decimal,
            psn = COALESCE(excluded.psn, accounts.psn),
            source = CASE
                WHEN excluded.psn IS NOT NULL THEN excluded.source
                ELSE accounts.source
            END,
            console_name = COALESCE(excluded.console_name, accounts.console_name),
            updated_at = excluded.updated_at
        ",
        params![
            account.identity.hex,
            account.identity.decimal,
            account.psn,
            account.source,
            account.console_name,
        ],
    )?;
    Ok(())
}

pub fn remove(conn: &Connection, account_hex: &str) -> Result<(), CoreError> {
    let hex = account_hex.trim().to_ascii_lowercase();
    if hex.len() != 16 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err(CoreError::InvalidConsole(
            "That account is not saved.".into(),
        ));
    }
    let changed = conn.execute("DELETE FROM accounts WHERE account_hex = ?1", [&hex])?;
    if changed == 0 {
        return Err(CoreError::InvalidConsole(
            "That account is not saved.".into(),
        ));
    }
    Ok(())
}

pub fn account_id_input(input: &str) -> Option<Incoming> {
    let compact: String = input
        .trim()
        .chars()
        .filter(|ch| !ch.is_whitespace() && *ch != '-')
        .collect();
    let hex = compact.len() == 16 && compact.chars().all(|ch| ch.is_ascii_hexdigit());
    let decimal = compact.chars().all(|ch| ch.is_ascii_digit()) && (17..=20).contains(&compact.len());
    if !hex && !decimal {
        return None;
    }
    let identity = parse_account_id(&compact).ok()?;
    Some(Incoming {
        identity,
        psn: None,
        source: "manual".into(),
        console_name: None,
    })
}

pub fn require_psn(input: &str) -> Result<String, CoreError> {
    let name = input.trim();
    if !(3..=16).contains(&name.len())
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        || name.starts_with('-')
        || name.ends_with('-')
    {
        return Err(CoreError::InvalidConsole(
            "Enter a PSN of 3 to 16 letters, numbers, hyphens, or underscores.".into(),
        ));
    }
    Ok(name.to_string())
}

pub const LOOKUP_MISSED: &str = "Velocity could not find that PSN.";

pub fn lookup_public(api_url: &str, psn: &str) -> Result<Option<Incoming>, CoreError> {
    let base = api_url.trim().trim_end_matches('/');
    let allowed = base.starts_with("https://")
        || base.starts_with("http://127.0.0.1")
        || base.starts_with("http://localhost")
        || base.starts_with("http://[::1]");
    if !allowed {
        return Err(CoreError::Probe(LOOKUP_MISSED.into()));
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .https_only(false)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| CoreError::Probe(LOOKUP_MISSED.into()))?;
    let response = client
        .post(format!("{base}/v1/accounts/lookup"))
        .json(&serde_json::json!({ "psn": psn }))
        .send()
        .map_err(|_| CoreError::Probe(LOOKUP_MISSED.into()))?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let body = response
        .text()
        .map_err(|_| CoreError::Probe(LOOKUP_MISSED.into()))?;
    Ok(from_api_body(&body, psn))
}

pub fn from_lookup(psn: &str, account_id: &str, console_name: &str) -> Option<Incoming> {
    let identity = parse_account_id(account_id).ok()?;
    Some(Incoming {
        identity,
        psn: clean_name(psn),
        source: "psn".into(),
        console_name: Some(console_name.to_string()),
    })
}

fn import_linked_consoles(conn: &Connection) -> Result<(), CoreError> {
    let mut stmt = conn.prepare(
        "
        SELECT name, account_id
        FROM consoles
        WHERE account_id IS NOT NULL AND account_id != ''
        ",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (name, account_id) = row?;
        let Ok(identity) = parse_account_id(&account_id) else {
            continue;
        };
        remember(
            conn,
            &Incoming {
                identity,
                psn: None,
                source: "console".into(),
                console_name: Some(name),
            },
        )?;
    }
    Ok(())
}

fn users_from_body(body: &str, console_name: &str) -> Vec<Incoming> {
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(users) = parsed.get("users").and_then(|value| value.as_array()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for user in users {
        let account_id = user
            .get("account_id")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let Ok(identity) = parse_account_id(account_id) else {
            continue;
        };
        let psn = user
            .get("username")
            .and_then(|value| value.as_str())
            .and_then(clean_name);
        found.push(Incoming {
            identity,
            psn,
            source: "manager".into(),
            console_name: Some(console_name.to_string()),
        });
    }
    found
}

fn from_api_body(body: &str, requested: &str) -> Option<Incoming> {
    let parsed: serde_json::Value = serde_json::from_str(body).ok()?;
    let account_id = parsed.get("accountId")?.as_str()?;
    let identity = parse_account_id(account_id).ok()?;
    let returned = parsed
        .get("psn")
        .and_then(|value| value.as_str())
        .unwrap_or(requested);
    Some(Incoming {
        identity,
        psn: clean_name(returned).or_else(|| clean_name(requested)),
        source: "psn".into(),
        console_name: None,
    })
}

fn lookup_from_body(body: &str, psn: &str, console_name: &str) -> Option<Incoming> {
    let parsed: serde_json::Value = serde_json::from_str(body).ok()?;
    let account_id = parsed.get("account_id")?.as_str()?;
    let returned = parsed
        .get("username")
        .and_then(|value| value.as_str())
        .unwrap_or(psn);
    from_lookup(returned, account_id, console_name)
}

fn clean_name(value: &str) -> Option<String> {
    let name = value.trim();
    if name.is_empty() || name.len() > 32 || name.chars().any(|ch| ch.is_control()) {
        return None;
    }
    Some(name.to_string())
}

fn http_client() -> Result<reqwest::blocking::Client, CoreError> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .https_only(false)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| CoreError::Probe("Velocity could not start the account check.".into()))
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
    fn manager_users_keep_the_psn_and_account_id() {
        let conn = memory();
        let body = r#"{"users":[
            {"uid":"1","username":"PlayerOne","account_id":"0123456789abcdef","account_source":"save"},
            {"uid":"2","username":"","account_id":""}
        ]}"#;
        let found = users_from_body(body, "Living Room");
        assert_eq!(found.len(), 1);
        let saved = check(&conn, &found).expect("check");
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].psn.as_deref(), Some("PlayerOne"));
        assert_eq!(saved[0].account_hex, "0123456789abcdef");
        assert_eq!(saved[0].console_name.as_deref(), Some("Living Room"));
        let again = check(&conn, &found).expect("check again");
        assert_eq!(again.len(), 1);
    }

    #[test]
    fn a_later_name_fills_an_account_saved_with_a_console() {
        let conn = memory();
        conn.execute(
            "INSERT INTO consoles (id, address, port, name, source, account_id) VALUES ('ps', '10.0.0.8', 0, 'PS5', 'manual', '123456789012345678')",
            [],
        )
        .expect("console");
        let saved = check(&conn, &[]).expect("import");
        assert_eq!(saved.len(), 1);
        assert!(saved[0].psn.is_none());
        let named = from_lookup("Kayden", &saved[0].account_hex, "PS5").expect("lookup");
        let updated = check(&conn, &[named]).expect("named");
        assert_eq!(updated.len(), 1);
        assert_eq!(updated[0].psn.as_deref(), Some("Kayden"));
        let quiet = check(&conn, &[]).expect("console import again");
        assert_eq!(quiet[0].psn.as_deref(), Some("Kayden"));
    }

    #[test]
    fn psn_input_rejects_a_blank_name_and_accepts_an_account_id() {
        assert!(require_psn("ab").is_err());
        assert_eq!(require_psn("Player_One").expect("psn"), "Player_One");
        let direct = account_id_input("0123456789abcdef").expect("hex");
        assert!(direct.psn.is_none());
        assert_eq!(direct.identity.hex, "0123456789abcdef");
        assert!(account_id_input("PlayerOne").is_none());
    }

    #[test]
    fn api_lookup_stores_the_decimal_and_hex() {
        let body = r#"{"psn":"PlayerOne","accountId":"123456789012345678"}"#;
        let found = from_api_body(body, "playerone").expect("api body");
        let parsed = parse_account_id("123456789012345678").expect("decimal");
        assert_eq!(found.psn.as_deref(), Some("PlayerOne"));
        assert_eq!(found.identity.decimal, parsed.decimal);
        assert_eq!(found.identity.hex, parsed.hex);
        assert_eq!(found.identity.hex.len(), 16);
        assert!(found.console_name.is_none());
        assert!(from_api_body(r#"{"psn":"PlayerOne"}"#, "PlayerOne").is_none());

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut buf);
            let payload = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = std::io::Write::write_all(&mut stream, payload.as_bytes());
        });
        let saved = lookup_public(&format!("http://127.0.0.1:{port}"), "PlayerOne")
            .expect("lookup")
            .expect("account");
        let conn = memory();
        remember(&conn, &saved).expect("remember");
        let listed = list(&conn).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].psn.as_deref(), Some("PlayerOne"));
        assert_eq!(listed[0].account_id, parsed.decimal);
        assert_eq!(listed[0].account_hex, parsed.hex);
        assert!(lookup_public("http://192.168.1.20", "PlayerOne").is_err());
    }

    #[test]
    fn lookup_body_uses_the_returned_psn() {
        let body = r#"{"username":"PlayerOne","account_id":"0123456789abcdef","uid":"1","source":"local-user"}"#;
        let found = lookup_from_body(body, "playerone", "PS5").expect("lookup");
        assert_eq!(found.psn.as_deref(), Some("PlayerOne"));
        assert_eq!(found.source, "psn");
    }
}

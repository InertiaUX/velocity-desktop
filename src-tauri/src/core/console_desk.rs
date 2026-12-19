//! Jailbroken-console workspace for Velocity Desktop.
//!
//! Desktop talks to the same manager the web dashboard uses. The dashboard
//! stays available as a fallback. Hardware success stays unclaimed.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::consoles::{self, ConsoleRecord};
use super::library::LibrarySave;
use super::net::allowed_address;
use super::probe;
use super::settings;
use crate::error::CoreError;

const TIMEOUT: Duration = Duration::from_millis(1200);
const MAX_JSON: usize = 256 * 1024;
const MAX_PAYLOADS: usize = 200;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleWorkspace {
    pub consoles: Vec<WorkspaceConsole>,
    pub payload_path: Option<String>,
    pub payload_files: Vec<PayloadFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceConsole {
    pub id: String,
    pub name: String,
    pub address: String,
    pub port: u16,
    pub answering: bool,
    pub engine_running: bool,
    pub dashboard_available: bool,
    pub manager_version: Option<String>,
    pub firmware_label: Option<String>,
    pub environment: Option<String>,
    pub host_preview: bool,
    pub last_error: Option<String>,
    pub dashboard_url: String,
    pub saves: Vec<LibrarySave>,
    pub usb: Vec<UsbDevice>,
    pub running: Vec<RunningPayload>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsbDevice {
    pub id: String,
    pub label: String,
    pub present: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningPayload {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub running: bool,
    pub supports_velocity: bool,
    pub can_stop: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayloadFile {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub version: Option<String>,
    pub supports_velocity: bool,
}

#[derive(Debug, Deserialize)]
struct ManagerSaves {
    saves: Vec<ManagerSave>,
}

#[derive(Debug, Deserialize)]
struct ManagerSave {
    id: String,
    #[serde(default)]
    platform: Option<String>,
    #[serde(default)]
    title_id: Option<String>,
    #[serde(default)]
    title_name: Option<String>,
    #[serde(default)]
    save_name: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UsbList {
    #[serde(default)]
    devices: Vec<UsbDeviceJson>,
}

#[derive(Debug, Deserialize)]
struct UsbDeviceJson {
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    present: Option<bool>,
}

pub fn workspace(conn: &Connection) -> Result<ConsoleWorkspace, CoreError> {
    let settings = settings::load(conn)?;
    let payload_path = settings.payload_path.clone();
    let payload_files = payload_path
        .as_deref()
        .map(list_payload_files)
        .transpose()?
        .unwrap_or_default();
    let mut consoles = Vec::new();
    for console in workspace_consoles(conn)? {
        consoles.push(fill_workspace(console));
    }
    Ok(ConsoleWorkspace {
        consoles,
        payload_path,
        payload_files,
    })
}

pub fn stop_payload(conn: &Connection, console_id: &str) -> Result<WorkspaceConsole, CoreError> {
    let console = workspace_consoles(conn)?
        .into_iter()
        .find(|item| item.id == console_id)
        .ok_or_else(|| {
            CoreError::InvalidConsole("That console is not in the jailbroken-console workspace.".into())
        })?;
    let ip = parse_ip(&console.address)?;
    request_shutdown(ip, console.port)?;
    Ok(fill_workspace(console))
}

pub fn list_payload_files(folder: &str) -> Result<Vec<PayloadFile>, CoreError> {
    let root = Path::new(folder);
    if !root.is_dir() {
        return Err(CoreError::InvalidPath(
            "Choose a folder that holds payload files.".into(),
        ));
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_payload_name(&name) {
            continue;
        }
        let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        files.push(PayloadFile {
            supports_velocity: supports_velocity(&name),
            version: version_from_name(&name),
            name,
            path: path.to_string_lossy().into_owned(),
            size,
        });
        if files.len() >= MAX_PAYLOADS {
            break;
        }
    }
    files.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Ok(files)
}

fn workspace_consoles(conn: &Connection) -> Result<Vec<ConsoleRecord>, CoreError> {
    let all = consoles::list_all(conn)?;
    let playstations: HashMap<String, ConsoleRecord> = all
        .iter()
        .filter(|console| console.kind == "playstation")
        .map(|console| (console.address.clone(), console.clone()))
        .collect();
    let mut found = Vec::new();
    for mut console in all {
        if console.kind == "playstation" {
            continue;
        }
        if !(console.engine_running || console.environment.as_deref() == Some("host-preview")) {
            continue;
        }
        if let Some(playstation) = playstations.get(&console.address) {
            console.name = playstation.name.clone();
            console.firmware = playstation.firmware.clone();
            console.firmware_label = playstation.firmware_label.clone();
            console.host_id = playstation.host_id.clone();
            console.host_type = playstation.host_type.clone();
        }
        found.push(console);
    }
    found.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Ok(found)
}

fn fill_workspace(console: ConsoleRecord) -> WorkspaceConsole {
    let host_preview = console.environment.as_deref() == Some("host-preview")
        || console.address.starts_with("127.");
    let ip = console.address.parse::<Ipv4Addr>().ok();
    let mut answering = false;
    let mut last_error = console.last_error.clone();
    let mut manager_version = console.manager_version.clone();
    let mut environment = console.environment.clone();
    let mut saves = Vec::new();
    let mut usb = Vec::new();
    if let Some(ip) = ip {
        match probe::probe_manager(ip, console.port, TIMEOUT) {
            Ok(status) => {
                answering = true;
                manager_version = Some(status.version);
                environment = Some(status.environment);
                last_error = None;
                saves = manager_saves(&console, ip);
                usb = manager_usb(ip, console.port);
            }
            Err(err) => {
                last_error = Some(err.to_string());
            }
        }
    }
    let running = running_payloads(answering, manager_version.as_deref(), last_error.as_deref());
    WorkspaceConsole {
        id: console.id,
        name: console.name,
        address: console.address.clone(),
        port: console.port,
        answering,
        engine_running: answering,
        dashboard_available: answering,
        manager_version,
        firmware_label: console
            .firmware_label
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                console
                    .firmware
                    .filter(|value| !value.trim().is_empty())
            }),
        environment,
        host_preview,
        last_error,
        dashboard_url: format!("http://{}:{}/", console.address, console.port),
        saves,
        usb,
        running,
    }
}

fn manager_saves(console: &ConsoleRecord, ip: Ipv4Addr) -> Vec<LibrarySave> {
    let Ok(body) = probe::get_bytes(ip, console.port, "/v1/saves", TIMEOUT, MAX_JSON) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_slice::<ManagerSaves>(&body) else {
        return Vec::new();
    };
    parsed
        .saves
        .into_iter()
        .map(|save| {
            let title_id = save.title_id.filter(|value| !value.is_empty());
            let title_name = save
                .title_name
                .filter(|value| !value.trim().is_empty())
                .or_else(|| title_id.clone())
                .unwrap_or_else(|| save.id.clone());
            LibrarySave {
                id: format!("manager:{}:{}", console.id, save.id),
                title_id,
                title_name,
                save_name: save.save_name.unwrap_or_else(|| save.id.clone()),
                platform: save.platform,
                source: format!("{}:{}", console.address, console.port),
                path: format!("http://{}:{}/", console.address, console.port),
                cover_data_url: None,
                account_id: save.account_id.filter(|value| !value.is_empty()),
                seal: None,
                created_at: None,
                progress_percent: None,
                progress_chapter: None,
                save_description: None,
            }
        })
        .collect()
}

fn manager_usb(ip: Ipv4Addr, port: u16) -> Vec<UsbDevice> {
    let Ok(body) = probe::get_bytes(ip, port, "/v1/usb", TIMEOUT, MAX_JSON) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_slice::<UsbList>(&body) else {
        return Vec::new();
    };
    parsed
        .devices
        .into_iter()
        .map(|device| UsbDevice {
            id: device.id,
            label: device
                .label
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "USB".into()),
            present: device.present.unwrap_or(false),
        })
        .collect()
}

fn running_payloads(
    answering: bool,
    version: Option<&str>,
    last_error: Option<&str>,
) -> Vec<RunningPayload> {
    let mut running = vec![RunningPayload {
        id: "velocity-engine".into(),
        name: "Velocity Engine".into(),
        version: version.map(str::to_string),
        running: answering,
        supports_velocity: true,
        can_stop: answering,
        note: if answering {
            None
        } else {
            last_error.map(str::to_string).or_else(|| {
                Some("Velocity Engine is not answering on this PlayStation.".into())
            })
        },
    }];
    if answering {
        running.push(RunningPayload {
            id: "other-payloads".into(),
            name: "Other payloads".into(),
            version: None,
            running: false,
            supports_velocity: false,
            can_stop: false,
            note: Some(
                "This manager reports Velocity Engine. Other running payloads stay listed here once the console reports them. Stop stays unavailable until a payload supports Velocity.".into(),
            ),
        });
    }
    running
}

fn request_shutdown(ip: Ipv4Addr, port: u16) -> Result<(), CoreError> {
    if !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Only loopback, private, or link-local addresses can be asked to stop.".into(),
        ));
    }
    let addr = SocketAddr::from((ip, port));
    let mut stream = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|_| {
        CoreError::Probe(format!("No Velocity manager answered at {ip}:{port}."))
    })?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let request = format!(
        "POST /v1/shutdown HTTP/1.1\r\nHost: {ip}:{port}\r\nX-Velocity-Confirm: shutdown\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > 16 * 1024 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(_) => break,
        }
    }
    parse_shutdown_response(&raw)
}

fn parse_shutdown_response(raw: &[u8]) -> Result<(), CoreError> {
    let text = String::from_utf8_lossy(raw);
    let status_line = text.lines().next().unwrap_or("");
    if status_line.contains(" 200 ") {
        return Ok(());
    }
    if status_line.contains(" 409 ") {
        return Err(CoreError::Probe(
            "Velocity Engine is busy with a job or a mounted save, so it kept running.".into(),
        ));
    }
    if status_line.contains(" 400 ") {
        return Err(CoreError::Probe(
            "The manager refused the stop request.".into(),
        ));
    }
    Err(CoreError::Probe(
        "Velocity Engine did not stop. The manager did not accept the request.".into(),
    ))
}

fn parse_ip(address: &str) -> Result<Ipv4Addr, CoreError> {
    address.parse().map_err(|_| {
        CoreError::InvalidConsole("That console address is not a local IPv4 address.".into())
    })
}

pub fn is_payload_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".elf") || lower.ends_with(".bin")
}

pub fn supports_velocity(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("velocity-engine") || lower.contains("velocity-savemgr")
}

fn version_from_name(name: &str) -> Option<String> {
    let stem = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(name);
    let mut parts = stem.split(|ch: char| ch == '-' || ch == '_');
    parts.find_map(|part| {
        let bytes = part.as_bytes();
        if bytes.first().is_some_and(|ch| ch.is_ascii_digit()) && part.contains('.') {
            Some(part.to_string())
        } else {
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn velocity_engine_files_support_stop() {
        assert!(is_payload_name("velocity-engine.elf"));
        assert!(supports_velocity("velocity-engine.elf"));
        assert!(supports_velocity("Velocity-SaveMgr.bin"));
        assert!(!supports_velocity("other-payload.elf"));
        assert_eq!(
            version_from_name("velocity-engine-0.3.0.elf").as_deref(),
            Some("0.3.0")
        );
    }

    #[test]
    fn shutdown_accepts_a_stopping_reply() {
        parse_shutdown_response(b"HTTP/1.1 200 OK\r\n\r\n{\"stopping\":true}").expect("stop");
        let busy = parse_shutdown_response(b"HTTP/1.1 409 Conflict\r\n\r\n{}");
        assert!(busy.is_err());
    }

    #[test]
    fn stop_sends_the_velocity_confirm_header() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = vec![0u8; 1024];
            let n = stream.read(&mut buf).expect("read");
            let request = String::from_utf8_lossy(&buf[..n]);
            assert!(request.starts_with("POST /v1/shutdown "));
            assert!(request.contains("X-Velocity-Confirm: shutdown"));
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 17\r\n\r\n{\"stopping\":true}");
        });
        request_shutdown("127.0.0.1".parse().unwrap(), port).expect("shutdown");
        handle.join().expect("server");
    }
}

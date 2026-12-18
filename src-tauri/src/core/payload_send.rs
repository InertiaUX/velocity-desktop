//! Send the latest Velocity Engine payload to a console.
//!
//! The payload loader must already be running. Desktop does not install a
//! loader. A send that sees a new manager instance is not a hardware result.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::console_desk;
use super::consoles::{self, ConsoleRecord};
use super::net::{DEFAULT_HTTP_PORT, allowed_address};
use super::probe;
use super::settings;
use crate::error::CoreError;

const USER_AGENT: &str = "Velocity-Desktop";
const RELEASES_API: &str =
    "https://api.github.com/repos/InertiaUX/velocity-engine/releases/latest";
const ELF_NAME: &str = "velocity-engine.elf";
const SUMS_NAME: &str = "SHA256SUMS";
const RELEASE_META: &str = "release.json";
const LOADER_PORT: u16 = 9021;
const BLOCKING_PORT: u16 = 8082;
const MAX_ELF_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SUMS_BYTES: u64 = 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(800);
const HTTP_TIMEOUT: Duration = Duration::from_millis(1200);
const SEND_TIMEOUT: Duration = Duration::from_secs(8);
const WAIT_TRIES: u32 = 30;
const WAIT_PAUSE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnginePayloadStatus {
    pub latest: Option<EnginePayloadInfo>,
    pub folder: Option<EnginePayloadInfo>,
    pub targets: Vec<EngineSendTarget>,
    pub latest_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnginePayloadInfo {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub version: Option<String>,
    pub source: String,
    pub checked: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSendTarget {
    pub id: String,
    pub name: String,
    pub address: String,
    pub manager_port: Option<u16>,
    pub loader_open: bool,
    pub answering: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineSendResult {
    pub console_id: String,
    pub name: String,
    pub address: String,
    pub manager_port: u16,
    pub instance_id: String,
    pub build_id: Option<String>,
    pub version: Option<String>,
    pub replaced: bool,
    pub payload_name: String,
    pub payload_sha256: String,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    #[serde(default)]
    size: u64,
    browser_download_url: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedRelease {
    tag: String,
    name: String,
    sha256: String,
    size: u64,
}

#[derive(Debug, Deserialize)]
struct EngineStatus {
    product: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    environment: Option<String>,
    #[serde(default)]
    instance_id: Option<String>,
    #[serde(default)]
    build_id: Option<String>,
}

pub fn engine_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("engine")
}

pub fn status(conn: &Connection, data_dir: &Path) -> Result<EnginePayloadStatus, CoreError> {
    let folder = folder_payload(conn)?;
    let (latest, latest_error) = match ensure_latest(data_dir, false) {
        Ok(info) => (Some(info), None),
        Err(err) => (cached_payload(data_dir).ok(), Some(err.to_string())),
    };
    Ok(EnginePayloadStatus {
        latest,
        folder,
        targets: send_targets(conn)?,
        latest_error,
    })
}

pub fn fetch_latest(data_dir: &Path) -> Result<EnginePayloadInfo, CoreError> {
    ensure_latest(data_dir, true)
}

pub fn send(
    conn: &Connection,
    data_dir: &Path,
    console_id: &str,
    source: &str,
) -> Result<EngineSendResult, CoreError> {
    let target = send_targets(conn)?
        .into_iter()
        .find(|item| item.id == console_id)
        .ok_or_else(|| {
            CoreError::InvalidConsole(
                "That PlayStation is not in the local console list.".into(),
            )
        })?;
    let ip = parse_lan_ip(&target.address)?;
    let payload = resolve_payload(conn, data_dir, source)?;
    let ports = wait_ports(conn, &target.address)?;
    let previous = send_to_console(ip, &payload, &ports)?;
    let answered = wait_for_new_instance(ip, &ports, Some(&previous))?;
    Ok(EngineSendResult {
        console_id: target.id,
        name: target.name,
        address: target.address,
        manager_port: answered.port,
        instance_id: answered.instance_id,
        build_id: answered.build_id,
        version: answered.version,
        replaced: answered.replaced,
        payload_name: payload.name,
        payload_sha256: payload.sha256,
    })
}

fn resolve_payload(
    conn: &Connection,
    data_dir: &Path,
    source: &str,
) -> Result<EnginePayloadInfo, CoreError> {
    match source {
        "folder" => folder_payload(conn)?.ok_or_else(|| {
            CoreError::InvalidPath(
                "The payload folder has no velocity-engine file to send.".into(),
            )
        }),
        _ => ensure_latest(data_dir, false),
    }
}

fn folder_payload(conn: &Connection) -> Result<Option<EnginePayloadInfo>, CoreError> {
    let settings = settings::load(conn)?;
    let Some(folder) = settings.payload_path.as_deref() else {
        return Ok(None);
    };
    let Some(path) = newest_engine_file(Path::new(folder))? else {
        return Ok(None);
    };
    payload_info(&path, "folder", None, false)
}

fn newest_engine_file(folder: &Path) -> Result<Option<PathBuf>, CoreError> {
    if !folder.is_dir() {
        return Ok(None);
    }
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_engine_file(&name) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let replace = newest
            .as_ref()
            .map(|(time, current)| modified > *time || (modified == *time && path < *current))
            .unwrap_or(true);
        if replace {
            newest = Some((modified, path));
        }
    }
    Ok(newest.map(|(_, path)| path))
}

fn is_engine_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    console_desk::is_payload_name(&lower)
        && (lower == ELF_NAME
            || lower.starts_with("velocity-engine")
            || lower.starts_with("velocity-savemgr"))
}

fn payload_info(
    path: &Path,
    source: &str,
    version: Option<String>,
    checked: bool,
) -> Result<Option<EnginePayloadInfo>, CoreError> {
    if !path.is_file() {
        return Ok(None);
    }
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| ELF_NAME.into());
    let size = path.metadata()?.len();
    if size == 0 || size > MAX_ELF_BYTES {
        return Err(CoreError::InvalidPath(
            "That Velocity Engine file is empty or larger than this send path allows.".into(),
        ));
    }
    Ok(Some(EnginePayloadInfo {
        name,
        path: path.to_string_lossy().into_owned(),
        size,
        sha256: sha256_file(path)?,
        version,
        source: source.into(),
        checked,
    }))
}

fn cached_payload(data_dir: &Path) -> Result<EnginePayloadInfo, CoreError> {
    let dir = engine_dir(data_dir);
    let elf = dir.join(ELF_NAME);
    let sums = dir.join(SUMS_NAME);
    let meta = read_cached_release(&dir);
    let hash = sha256_file(&elf)?;
    if sums.is_file() {
        let expected = parse_sha256sums(&fs::read_to_string(&sums)?)?;
        if expected != hash {
            return Err(CoreError::InvalidSetting(
                "The cached Velocity Engine file does not match SHA256SUMS.".into(),
            ));
        }
    }
    payload_info(
        &elf,
        "github",
        meta.as_ref().map(|item| item.tag.clone()),
        sums.is_file(),
    )?
    .ok_or_else(|| {
        CoreError::InvalidPath("The cached Velocity Engine file is missing.".into())
    })
}

fn read_cached_release(dir: &Path) -> Option<CachedRelease> {
    let raw = fs::read_to_string(dir.join(RELEASE_META)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn ensure_latest(data_dir: &Path, force: bool) -> Result<EnginePayloadInfo, CoreError> {
    let dir = engine_dir(data_dir);
    fs::create_dir_all(&dir)?;
    let client = http_client(Duration::from_secs(30))?;
    let release = fetch_latest_release(&client)?;
    let elf_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == ELF_NAME)
        .ok_or_else(|| {
            CoreError::InvalidSetting(
                "The latest Velocity Engine release has no velocity-engine.elf file.".into(),
            )
        })?;
    let sums_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == SUMS_NAME)
        .ok_or_else(|| {
            CoreError::InvalidSetting(
                "The latest Velocity Engine release has no SHA256SUMS file.".into(),
            )
        })?;
    if elf_asset.size > MAX_ELF_BYTES {
        return Err(CoreError::InvalidSetting(
            "The latest Velocity Engine file is larger than this send path allows.".into(),
        ));
    }
    let sums = download_text(&client, &sums_asset.browser_download_url, MAX_SUMS_BYTES)?;
    let expected = parse_sha256sums(&sums)?;
    let elf_path = dir.join(ELF_NAME);
    if !force && elf_path.is_file() {
        let current = sha256_file(&elf_path)?;
        if current == expected {
            write_cache_files(&dir, &release, &expected, elf_path.metadata()?.len(), &sums)?;
            return cached_payload(data_dir);
        }
    }
    let tmp = dir.join("velocity-engine.download");
    download_file(
        &client,
        &elf_asset.browser_download_url,
        &tmp,
        MAX_ELF_BYTES,
    )?;
    let actual = sha256_file(&tmp)?;
    if actual != expected {
        let _ = fs::remove_file(&tmp);
        return Err(CoreError::InvalidSetting(
            "The downloaded Velocity Engine file did not match SHA256SUMS.".into(),
        ));
    }
    fs::rename(&tmp, &elf_path)?;
    write_cache_files(
        &dir,
        &release,
        &expected,
        elf_path.metadata()?.len(),
        &sums,
    )?;
    cached_payload(data_dir)
}

fn write_cache_files(
    dir: &Path,
    release: &GithubRelease,
    sha256: &str,
    size: u64,
    sums: &str,
) -> Result<(), CoreError> {
    fs::write(dir.join(SUMS_NAME), sums)?;
    let meta = CachedRelease {
        tag: release.tag_name.clone(),
        name: release
            .name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| format!("velocity-engine {}", release.tag_name)),
        sha256: sha256.into(),
        size,
    };
    let encoded = serde_json::to_vec_pretty(&meta)
        .map_err(|err| CoreError::InvalidSetting(err.to_string()))?;
    fs::write(dir.join(RELEASE_META), encoded)?;
    Ok(())
}

fn fetch_latest_release(client: &reqwest::blocking::Client) -> Result<GithubRelease, CoreError> {
    let response = client
        .get(RELEASES_API)
        .header("Accept", "application/vnd.github+json")
        .send()
        .map_err(|_| CoreError::InvalidSetting("Velocity could not reach GitHub.".into()))?;
    if !response.status().is_success() {
        return Err(CoreError::InvalidSetting(
            "The latest Velocity Engine release could not be read.".into(),
        ));
    }
    response.json().map_err(|_| {
        CoreError::InvalidSetting(
            "GitHub returned a Velocity Engine release Velocity could not read.".into(),
        )
    })
}

fn download_text(
    client: &reqwest::blocking::Client,
    url: &str,
    max_bytes: u64,
) -> Result<String, CoreError> {
    let bytes = download_bytes(client, url, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| {
        CoreError::InvalidSetting("SHA256SUMS from GitHub was not readable text.".into())
    })
}

fn download_file(
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
    max_bytes: u64,
) -> Result<(), CoreError> {
    let bytes = download_bytes(client, url, max_bytes)?;
    fs::write(dest, bytes)?;
    Ok(())
}

fn download_bytes(
    client: &reqwest::blocking::Client,
    url: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, CoreError> {
    if !url.starts_with("https://") {
        return Err(CoreError::InvalidSetting(
            "Velocity Engine downloads stay on HTTPS.".into(),
        ));
    }
    let response = client
        .get(url)
        .send()
        .map_err(|_| CoreError::InvalidSetting("Velocity could not download from GitHub.".into()))?;
    if !response.status().is_success() {
        return Err(CoreError::InvalidSetting(
            "GitHub did not return the Velocity Engine file.".into(),
        ));
    }
    let bytes = response
        .bytes()
        .map_err(|_| CoreError::InvalidSetting("The GitHub download ended early.".into()))?;
    if bytes.len() as u64 > max_bytes {
        return Err(CoreError::InvalidSetting(
            "The GitHub download was larger than expected.".into(),
        ));
    }
    Ok(bytes.to_vec())
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client, CoreError> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .user_agent(USER_AGENT)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(8))
        .build()
        .map_err(|_| CoreError::InvalidSetting("Velocity could not start a GitHub request.".into()))
}

pub fn parse_sha256sums(raw: &str) -> Result<String, CoreError> {
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next_back() else {
            continue;
        };
        let name = name.trim_start_matches('*');
        if name == ELF_NAME && is_sha256(hash) {
            return Ok(hash.to_ascii_lowercase());
        }
    }
    Err(CoreError::InvalidSetting(
        "SHA256SUMS did not list velocity-engine.elf.".into(),
    ))
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn send_targets(conn: &Connection) -> Result<Vec<EngineSendTarget>, CoreError> {
    let all = consoles::list_all(conn)?;
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for console in &all {
        if !sendable(console) || console.kind != "playstation" {
            continue;
        }
        seen.insert(console.address.clone());
        targets.push(target_from_console(conn, console)?);
    }
    for console in &all {
        if !sendable(console) || console.kind == "playstation" {
            continue;
        }
        if seen.contains(&console.address) {
            continue;
        }
        if !(console.engine_running || console.reachable) {
            continue;
        }
        seen.insert(console.address.clone());
        targets.push(target_from_console(conn, console)?);
    }
    targets.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Ok(targets)
}

fn sendable(console: &ConsoleRecord) -> bool {
    if console.environment.as_deref() == Some("host-preview") {
        return false;
    }
    if console.address.starts_with("127.") {
        return false;
    }
    console.last_seen_at.is_some() || console.link_state == "linked"
}

fn target_from_console(
    conn: &Connection,
    console: &ConsoleRecord,
) -> Result<EngineSendTarget, CoreError> {
    let ip = parse_lan_ip(&console.address)?;
    let manager_port = answering_manager_port(conn, &console.address)?;
    Ok(EngineSendTarget {
        id: console.id.clone(),
        name: console.name.clone(),
        address: console.address.clone(),
        manager_port,
        loader_open: port_open(ip, LOADER_PORT),
        answering: manager_port.is_some(),
    })
}

fn answering_manager_port(conn: &Connection, address: &str) -> Result<Option<u16>, CoreError> {
    let ip = parse_lan_ip(address)?;
    for port in wait_ports(conn, address)? {
        if read_engine_status(ip, port).is_ok() {
            return Ok(Some(port));
        }
    }
    Ok(None)
}

fn wait_ports(conn: &Connection, address: &str) -> Result<Vec<u16>, CoreError> {
    let mut ports = Vec::new();
    for console in consoles::list_all(conn)? {
        if console.address != address || console.kind == "playstation" {
            continue;
        }
        if console.environment.as_deref() == Some("host-preview") {
            continue;
        }
        push_port(&mut ports, console.port);
        if let Some(port) = console.manager_port {
            push_port(&mut ports, port);
        }
    }
    push_port(&mut ports, DEFAULT_HTTP_PORT);
    Ok(ports)
}

fn push_port(ports: &mut Vec<u16>, port: u16) {
    if port != 0 && !ports.contains(&port) {
        ports.push(port);
    }
}

fn send_to_console(
    ip: Ipv4Addr,
    payload: &EnginePayloadInfo,
    wait_ports: &[u16],
) -> Result<HashSet<String>, CoreError> {
    refuse_blocked_console(ip)?;
    if !port_open(ip, LOADER_PORT) {
        return Err(CoreError::Probe(format!(
            "The payload loader is not answering on {ip}:{LOADER_PORT}. Start the loader already on that PlayStation, then send again."
        )));
    }
    let previous = current_instances(ip, wait_ports)?;
    send_elf(ip, LOADER_PORT, Path::new(&payload.path))?;
    Ok(previous)
}

fn wait_for_new_instance(
    ip: Ipv4Addr,
    wait_ports: &[u16],
    previous: Option<&HashSet<String>>,
) -> Result<AnsweredManager, CoreError> {
    let previous = match previous {
        Some(value) => value.clone(),
        None => HashSet::new(),
    };
    for _ in 0..WAIT_TRIES {
        for port in wait_ports {
            if let Ok(status) = read_engine_status(ip, *port) {
                if let Some(instance_id) = status.instance_id.filter(|value| !value.is_empty()) {
                    if previous.is_empty() || !previous.contains(&instance_id) {
                        return Ok(AnsweredManager {
                            port: *port,
                            instance_id,
                            build_id: status.build_id,
                            version: status.version,
                            replaced: !previous.is_empty(),
                        });
                    }
                }
            }
        }
        std::thread::sleep(WAIT_PAUSE);
    }
    Err(CoreError::Probe(
        "No new Velocity manager answered after the send. The previous manager may still be the one answering.".into(),
    ))
}

struct AnsweredManager {
    port: u16,
    instance_id: String,
    build_id: Option<String>,
    version: Option<String>,
    replaced: bool,
}

fn current_instances(ip: Ipv4Addr, wait_ports: &[u16]) -> Result<HashSet<String>, CoreError> {
    let mut previous = HashSet::new();
    let mut saw_velocity = false;
    for port in wait_ports {
        if !port_open(ip, *port) {
            continue;
        }
        match read_engine_status(ip, *port) {
            Ok(status) => {
                saw_velocity = true;
                let Some(instance_id) = status.instance_id.filter(|value| !value.is_empty()) else {
                    return Err(CoreError::Probe(format!(
                        "The manager on {ip}:{port} predates replace support. Restart the console, then send again."
                    )));
                };
                previous.insert(instance_id);
            }
            Err(_) if !saw_velocity && *port == DEFAULT_HTTP_PORT => {
                return Err(CoreError::Probe(format!(
                    "Port {port} is open on {ip}, but it is not a Velocity manager. Not sending."
                )));
            }
            Err(_) => {}
        }
    }
    Ok(previous)
}

fn refuse_blocked_console(ip: Ipv4Addr) -> Result<(), CoreError> {
    if ip.is_loopback() || !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Send Velocity Engine to a PlayStation on the local network.".into(),
        ));
    }
    if blocking_port_open(ip) {
        return Err(CoreError::Probe(
            "Port 8082 is answering. Stop that process before sending Velocity.".into(),
        ));
    }
    Ok(())
}

fn blocking_port_open(ip: Ipv4Addr) -> bool {
    if port_open(ip, BLOCKING_PORT) {
        return true;
    }
    http_get(ip, BLOCKING_PORT, "/api/status", HTTP_TIMEOUT, 4096).is_ok()
}

fn send_elf(ip: Ipv4Addr, port: u16, path: &Path) -> Result<(), CoreError> {
    let bytes = fs::read(path)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_ELF_BYTES {
        return Err(CoreError::InvalidPath(
            "That Velocity Engine file is empty or larger than this send path allows.".into(),
        ));
    }
    let addr = SocketAddr::from((ip, port));
    let mut stream = TcpStream::connect_timeout(&addr, SEND_TIMEOUT).map_err(|_| {
        CoreError::Probe(format!("Could not connect to the payload loader at {ip}:{port}."))
    })?;
    stream.set_write_timeout(Some(SEND_TIMEOUT))?;
    stream.set_read_timeout(Some(SEND_TIMEOUT))?;
    stream.write_all(&bytes)?;
    let _ = stream.shutdown(Shutdown::Write);
    let mut buf = [0u8; 64];
    let _ = stream.read(&mut buf);
    Ok(())
}

fn read_engine_status(ip: Ipv4Addr, port: u16) -> Result<EngineStatus, CoreError> {
    let body = probe::get_bytes(ip, port, "/v1/status", HTTP_TIMEOUT, 16 * 1024)?;
    parse_engine_status(&body)
}

fn parse_engine_status(body: &[u8]) -> Result<EngineStatus, CoreError> {
    let status: EngineStatus = serde_json::from_slice(body).map_err(|_| {
        CoreError::Probe("That address did not return a Velocity manager status.".into())
    })?;
    if status.product != "velocity-savemgr" {
        return Err(CoreError::Probe(
            "That address answered, but it is not a Velocity manager.".into(),
        ));
    }
    if status.environment.as_deref() == Some("host-preview") {
        return Err(CoreError::InvalidConsole(
            "Host preview is a development process. Send stays on a PlayStation.".into(),
        ));
    }
    Ok(status)
}

fn http_get(
    ip: Ipv4Addr,
    port: u16,
    path: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, CoreError> {
    let addr = SocketAddr::from((ip, port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {ip}:{port}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 512];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > max_bytes {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(_) => break,
        }
    }
    if raw.is_empty() {
        return Err(CoreError::Probe("No HTTP reply.".into()));
    }
    Ok(raw)
}

fn port_open(ip: Ipv4Addr, port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from((ip, port)), CONNECT_TIMEOUT).is_ok()
}

fn parse_lan_ip(address: &str) -> Result<Ipv4Addr, CoreError> {
    let ip = address.parse::<Ipv4Addr>().map_err(|_| {
        CoreError::InvalidConsole("That console address is not a local IPv4 address.".into())
    })?;
    if ip.is_loopback() || !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Send Velocity Engine to a PlayStation on the local network.".into(),
        ));
    }
    Ok(ip)
}

fn sha256_file(path: &Path) -> Result<String, CoreError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("velocity-engine-send-{stamp}"));
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    #[test]
    fn parses_release_sha256sums() {
        let hash = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let parsed = parse_sha256sums(&format!("{hash}  velocity-engine.elf\n")).expect("sums");
        assert_eq!(parsed, hash);
        assert!(parse_sha256sums("bbbb  other.elf\n").is_err());
    }

    #[test]
    fn newest_engine_file_prefers_later_write() {
        let dir = temp_dir();
        let older = dir.join("velocity-engine-0.3.0.elf");
        let newer = dir.join("velocity-engine.elf");
        fs::write(&older, b"old").expect("old");
        std::thread::sleep(Duration::from_millis(20));
        fs::write(&newer, b"new-engine").expect("new");
        let picked = newest_engine_file(&dir).expect("list").expect("file");
        assert_eq!(picked, newer);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn loopback_is_not_a_send_target() {
        let err = parse_lan_ip("127.0.0.1").expect_err("loopback");
        assert!(err.to_string().contains("local network"));
    }

    #[test]
    fn parses_manager_instance_id() {
        let status = parse_engine_status(
            br#"{"product":"velocity-savemgr","version":"0.4.3","environment":"ps5-unverified","instance_id":"abc","build_id":"20261216-023000"}"#,
        )
        .expect("status");
        assert_eq!(status.instance_id.as_deref(), Some("abc"));
    }

    #[test]
    fn host_preview_status_is_refused() {
        let err = parse_engine_status(
            br#"{"product":"velocity-savemgr","environment":"host-preview","instance_id":"abc"}"#,
        )
        .expect_err("preview");
        assert!(err.to_string().contains("Host preview"));
    }

    #[test]
    fn send_writes_the_elf_bytes() {
        let dir = temp_dir();
        let elf = dir.join("velocity-engine.elf");
        fs::write(&elf, b"ELFTEST").expect("elf");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).expect("read");
            buf
        });
        send_elf("127.0.0.1".parse().unwrap(), port, &elf).expect("send");
        let received = handle.join().expect("server");
        assert_eq!(received, b"ELFTEST");
        let _ = fs::remove_dir_all(dir);
    }
}

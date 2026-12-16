use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;

use super::consoles::{self, ConsoleRecord};
use super::net::allowed_address;
use super::pairing_api::{self, ApiKeyRequest};
use super::pairing_bind;
use super::pairing_dt::{self, KeySource, SessionKeys};
use super::playstation::DDP_VERSION_PS5;
use super::settings;
use crate::error::CoreError;

pub const PAIRING_DISCOVERY_PORT: u16 = 1006;
pub const PAIRING_COMMAND_PORT: u16 = 1004;
pub const PAIRING_HOST_NAME: &str = "Velocity Pairing";
const PAIRING_WAIT: Duration = Duration::from_secs(300);
const HANDSHAKE_WAIT: Duration = Duration::from_secs(8);
const HOST_ID_KEY: &str = "pairing-host-id";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingStatus {
    pub active: bool,
    pub console_id: Option<String>,
    pub console_name: Option<String>,
    pub search_seen: bool,
    pub connected: bool,
    /// True after the Velocity API returned session keys for this connection.
    pub api_ready: bool,
    pub paired: bool,
    pub message: String,
    pub error: Option<String>,
    pub generation: u64,
}

impl Default for PairingStatus {
    fn default() -> Self {
        Self {
            active: false,
            console_id: None,
            console_name: None,
            search_seen: false,
            connected: false,
            api_ready: false,
            paired: false,
            message: "Pairing is not running.".into(),
            error: None,
            generation: 0,
        }
    }
}

struct PairingSession {
    status: Mutex<PairingStatus>,
    /// Console the session pairs, used when a captured identifier is saved.
    console_id: String,
    /// Identifier read from the Data Transfer session, waiting to be saved.
    captured: Mutex<Option<String>>,
    stop: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
    #[cfg_attr(not(test), allow(dead_code))]
    discovery_port: u16,
    #[cfg_attr(not(test), allow(dead_code))]
    command_port: u16,
    generation: u64,
}

pub struct PairingRuntime {
    session: Mutex<Option<Arc<PairingSession>>>,
    generation: AtomicU64,
}

impl PairingRuntime {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    pub fn start(&self, conn: &Connection, console_id: &str) -> Result<PairingStatus, CoreError> {
        let console = consoles::get(conn, console_id)?.ok_or_else(|| {
            CoreError::InvalidConsole("That console is not in the local registry.".into())
        })?;
        let key_source = key_source_for(conn, &console)?;
        self.start_on_ports(
            conn,
            console_id,
            PAIRING_DISCOVERY_PORT,
            PAIRING_COMMAND_PORT,
            PAIRING_WAIT,
            key_source,
        )
    }

    /// Save an identifier the listener read from the Data Transfer session.
    ///
    /// The listener thread has no database handle, so the capture waits in the
    /// session until a caller with one commits it. Returns the saved console
    /// when a capture was committed by this call.
    pub fn commit_pending(&self, conn: &Connection) -> Result<Option<ConsoleRecord>, CoreError> {
        let session = {
            let slot = self.session.lock().map_err(|_| CoreError::Lock)?;
            match slot.as_ref() {
                Some(session) => Arc::clone(session),
                None => return Ok(None),
            }
        };
        let Some(prefix) = session.captured.lock().map_err(|_| CoreError::Lock)?.take() else {
            return Ok(None);
        };
        match consoles::save_pairing_identifier(conn, &session.console_id, &prefix) {
            Ok(saved) => {
                set_status(&session, |status| {
                    status.paired = true;
                    status.active = false;
                    status.error = None;
                    status.message = "Pairing saved from the Data Transfer connection.".into();
                });
                Ok(Some(saved))
            }
            Err(err) => {
                set_status(&session, |status| {
                    status.active = false;
                    status.error = Some(err.to_string());
                    status.message = "The pairing identifier could not be saved.".into();
                });
                Err(err)
            }
        }
    }

    pub fn status(&self) -> Result<PairingStatus, CoreError> {
        let session = self.session.lock().map_err(|_| CoreError::Lock)?;
        match session.as_ref() {
            Some(session) => session
                .status
                .lock()
                .map(|status| status.clone())
                .map_err(|_| CoreError::Lock),
            None => Ok(PairingStatus::default()),
        }
    }

    pub fn cancel(&self, generation: Option<u64>) -> Result<PairingStatus, CoreError> {
        if let Some(generation) = generation {
            let session = self.session.lock().map_err(|_| CoreError::Lock)?;
            match session.as_ref() {
                Some(session) if session.generation != generation => {
                    return session
                        .status
                        .lock()
                        .map(|status| status.clone())
                        .map_err(|_| CoreError::Lock);
                }
                None => return Ok(PairingStatus::default()),
                Some(_) => {}
            }
        }
        self.stop_session()?;
        Ok(PairingStatus {
            message: "Pairing cancelled.".into(),
            ..PairingStatus::default()
        })
    }

    fn start_on_ports(
        &self,
        conn: &Connection,
        console_id: &str,
        discovery_port: u16,
        command_port: u16,
        wait: Duration,
        key_source: Option<Box<dyn KeySource>>,
    ) -> Result<PairingStatus, CoreError> {
        let console = consoles::get(conn, console_id)?.ok_or_else(|| {
            CoreError::InvalidConsole("That console is not in the local registry.".into())
        })?;
        if console.kind != "playstation" {
            return Err(CoreError::InvalidConsole(
                "Pairing is only for a found PlayStation.".into(),
            ));
        }
        let ps5_ip: Ipv4Addr = console.address.parse().map_err(|_| {
            CoreError::InvalidConsole("The saved PlayStation address is not valid.".into())
        })?;
        if !allowed_address(ps5_ip) {
            return Err(CoreError::InvalidConsole(
                "Only loopback, private, or link-local addresses can be paired.".into(),
            ));
        }

        self.stop_session()?;

        let host_id = local_host_id(conn)?;
        let firmware = console
            .firmware
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "00000000".into());
        let bind_ip = local_ipv4_for(ps5_ip)?;
        let (discovery, command) = pairing_bind::bind_pairing_ports(discovery_port, command_port)?;
        command.set_nonblocking(true)?;
        let discovery_port = discovery.local_addr()?.port();
        let command_port = command.local_addr()?.port();

        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let host_name = super::settings::pairing_host_name(conn)?;
        let session = Arc::new(PairingSession {
            discovery_port,
            command_port,
            generation,
            console_id: console.id.clone(),
            captured: Mutex::new(None),
            status: Mutex::new(PairingStatus {
                active: true,
                console_id: Some(console.id.clone()),
                console_name: Some(console.name.clone()),
                search_seen: false,
                connected: false,
                api_ready: false,
                paired: false,
                message: format!(
                    "Waiting for {} to find {host_name} on this computer.",
                    console.name
                ),
                error: None,
                generation,
            }),
            stop: AtomicBool::new(false),
            thread: Mutex::new(None),
        });

        let worker = Arc::clone(&session);
        let listener_name = host_name.clone();
        let handle = thread::spawn(move || {
            run_listener(
                worker,
                discovery,
                command,
                ps5_ip,
                bind_ip,
                host_id,
                firmware,
                command_port,
                wait,
                key_source,
                listener_name,
            );
        });
        *session.thread.lock().map_err(|_| CoreError::Lock)? = Some(handle);
        let status = session
            .status
            .lock()
            .map(|status| status.clone())
            .map_err(|_| CoreError::Lock)?;
        *self.session.lock().map_err(|_| CoreError::Lock)? = Some(session);
        Ok(status)
    }

    #[cfg(test)]
    fn ports(&self) -> Result<(u16, u16), CoreError> {
        let session = self.session.lock().map_err(|_| CoreError::Lock)?;
        let session = session
            .as_ref()
            .ok_or_else(|| CoreError::InvalidConsole("Pairing is not running.".into()))?;
        Ok((session.discovery_port, session.command_port))
    }

    fn stop_session(&self) -> Result<(), CoreError> {
        let session = {
            let mut slot = self.session.lock().map_err(|_| CoreError::Lock)?;
            slot.take()
        };
        if let Some(session) = session {
            session.stop.store(true, Ordering::SeqCst);
            // Drop without joining so cancel stays responsive while the listener
            // is waiting on discovery, handshake, or an API key poll.
            if let Ok(mut thread) = session.thread.lock() {
                drop(thread.take());
            }
        }
        Ok(())
    }
}

fn run_listener(
    session: Arc<PairingSession>,
    discovery: UdpSocket,
    command: TcpListener,
    ps5_ip: Ipv4Addr,
    bind_ip: Ipv4Addr,
    host_id: String,
    firmware: String,
    command_port: u16,
    wait: Duration,
    key_source: Option<Box<dyn KeySource>>,
    host_name: String,
) {
    let deadline = Instant::now() + wait;
    while !session.stop.load(Ordering::SeqCst) && Instant::now() < deadline {
        if let Ok((packet, from)) = recv_udp(&discovery)
            && from.ip() == std::net::IpAddr::V4(ps5_ip)
            && let Some(reply) = discovery_reply_named(
                &packet,
                bind_ip,
                &host_id,
                &firmware,
                command_port,
                &host_name,
            )
        {
            let _ = discovery.send_to(&reply, from);
            let shown = host_name.clone();
            set_status(&session, |status| {
                status.search_seen = true;
                status.message = format!(
                    "The PS5 search reached this computer. Select {shown} on the console."
                );
            });
        }

        match command.accept() {
            Ok((stream, from)) if from.ip() == std::net::IpAddr::V4(ps5_ip) => {
                set_status(&session, |status| {
                    status.connected = true;
                    status.api_ready = false;
                    status.message =
                        "The PS5 connected. Waiting on Velocity. Keep this window open.".into();
                });
                match finish_pairing_handshake(&session, stream, key_source.as_deref()) {
                    Ok(prefix) => {
                        if let Ok(mut captured) = session.captured.lock() {
                            *captured = Some(prefix);
                        }
                        set_status(&session, |status| {
                            status.message =
                                "The PS5 sent its pairing identifier. Saving the pairing.".into();
                        });
                        // The sockets close here. The identifier is saved by
                        // the next status call, which holds the database.
                        return;
                    }
                    Err(err) => {
                        set_status(&session, |status| {
                            status.message =
                                format!("The PS5 connected. Pairing was not saved. {err}");
                        });
                    }
                }
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(err) => {
                set_status(&session, |status| {
                    status.active = false;
                    status.error = Some(err.to_string());
                    status.message = "The pairing network service stopped.".into();
                });
                return;
            }
        }

        thread::sleep(Duration::from_millis(40));
    }

    let timed_out = Instant::now() >= deadline && !session.stop.load(Ordering::SeqCst);
    set_status(&session, |status| {
        status.active = false;
        if timed_out {
            status.message = if status.connected {
                "The PS5 connected. The pairing identifier was not saved.".into()
            } else if status.search_seen {
                "Pairing timed out after the PS5 found this computer. No pairing identifier was saved.".into()
            } else {
                "Pairing timed out. No search from this PS5 reached this computer.".into()
            };
        } else if status.message == "Pairing cancelled." {
            // Keep the cancelled message if stop_session already wrote one later.
        }
    });
}

/// Run the Data Transfer handshake and read the pairing identifier.
///
/// Returns the 32-byte identifier as hex. A TCP connection alone is never a
/// saved pairing: the identifier has to decrypt and authenticate with keys
/// from a Velocity key source.
fn finish_pairing_handshake(
    session: &PairingSession,
    mut stream: TcpStream,
    key_source: Option<&dyn KeySource>,
) -> Result<String, String> {
    let stop = &session.stop;
    stream
        .set_nonblocking(false)
        .map_err(|err| err.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .map_err(|err| err.to_string())?;
    stream
        .set_write_timeout(Some(HANDSHAKE_WAIT))
        .map_err(|err| err.to_string())?;

    let mut server_value = [0u8; pairing_dt::HANDSHAKE_VALUE_SIZE];
    random_bytes(&mut server_value);
    stream
        .write_all(&pairing_dt::server_handshake(&server_value))
        .map_err(|err| format!("Velocity could not start the pairing handshake. {err}"))?;
    let mut client_hello = [0u8; pairing_dt::HANDSHAKE_SIZE];
    pairing_dt::read_exact_until(
        &mut stream,
        &mut client_hello,
        stop,
        Instant::now() + HANDSHAKE_WAIT,
    )?;
    let client_value = pairing_dt::client_value(&client_hello);

    let key_source = key_source.ok_or_else(|| {
        "Velocity could not read the pairing identifier from this console.".to_string()
    })?;

    // Keep reading the PS5 connection while the Velocity API job runs so the
    // power request is not lost if the console sends it before keys return.
    let stash = Arc::new(Mutex::new(Vec::new()));
    let stash_stop = Arc::new(AtomicBool::new(false));
    let stash_thread = match stream.try_clone() {
        Ok(mut peek) => {
            let stash = Arc::clone(&stash);
            let stash_stop = Arc::clone(&stash_stop);
            Some(thread::spawn(move || {
                let _ = peek.set_read_timeout(Some(Duration::from_millis(50)));
                let mut chunk = [0u8; 2048];
                while !stash_stop.load(Ordering::SeqCst) {
                    match peek.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut buf) = stash.lock() {
                                buf.extend_from_slice(&chunk[..n]);
                            }
                        }
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                || err.kind() == std::io::ErrorKind::TimedOut => {}
                        Err(_) => break,
                    }
                }
            }))
        }
        Err(_) => None,
    };

    let keys = match key_source.derive(&client_value, &server_value, stop) {
        Ok(keys) => keys,
        Err(err) => {
            stash_stop.store(true, Ordering::SeqCst);
            if let Some(handle) = stash_thread {
                let _ = handle.join();
            }
            return Err(err);
        }
    };
    stash_stop.store(true, Ordering::SeqCst);
    if let Some(handle) = stash_thread {
        let _ = handle.join();
    }
    set_status(session, |status| {
        status.api_ready = true;
        status.message =
            "Velocity API returned the pairing keys. Reading the identifier from the PS5.".into();
    });

    let stashed = stash
        .lock()
        .map(|buf| buf.clone())
        .unwrap_or_default();
    let mut input = pairing_dt::PrefixedReader::new(stashed, &mut stream);
    let prefix = pairing_dt::capture_pairing_identifier(
        &mut input,
        &keys,
        stop,
        Duration::from_secs(180),
    )?;
    Ok(pairing_dt::prefix_to_hex(&prefix))
}

/// Key source for Data Transfer sessions (pairing capture and backup).
pub fn key_source_for_console(
    conn: &Connection,
    console: &ConsoleRecord,
) -> Result<Option<Box<dyn KeySource>>, CoreError> {
    key_source_for(conn, console)
}

/// Prefer a LAN Velocity key helper, then the Velocity API.
///
/// GarlicTransfer's public pairing flow asks a nearby oracle over TCP after
/// the handshake. A velocity-engine helper on the LAN is that fast hop. The
/// API remains the path when no helper answers.
fn key_source_for(
    conn: &Connection,
    console: &ConsoleRecord,
) -> Result<Option<Box<dyn KeySource>>, CoreError> {
    let mut sources: Vec<Box<dyn KeySource>> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if let Some(addr) = settings::pairing_key_helper(conn)? {
        let key = addr.to_string();
        if seen.insert(key) {
            sources.push(Box::new(pairing_dt::VelocityKeyHelper {
                addr: std::net::SocketAddr::V4(addr),
                timeout: Duration::from_secs(2),
            }));
        }
    }

    for row in consoles::list_all(conn)? {
        if !row.engine_running {
            continue;
        }
        let Ok(ip) = row.address.parse::<Ipv4Addr>() else {
            continue;
        };
        if !allowed_address(ip) {
            continue;
        }
        // Default resident helper port. Probe confirms derive when the helper
        // is up; a short connect failure just falls through to the next source.
        let helper = std::net::SocketAddr::from((ip, 8887));
        let key = helper.to_string();
        if !seen.insert(key) {
            continue;
        }
        // Prefer a helper on the PlayStation being paired, then any other
        // engine on the LAN.
        let helper_source = pairing_dt::VelocityKeyHelper {
            addr: helper,
            timeout: Duration::from_secs(2),
        };
        if row.address == console.address {
            sources.insert(0, Box::new(helper_source));
        } else {
            sources.push(Box::new(helper_source));
        }
    }

    let url = settings::pairing_api_url(conn)?;
    sources.push(Box::new(ApiKeySource {
        request: ApiKeyRequest {
            url,
            address: console.address.clone(),
            host_id: console.host_id.clone(),
        },
    }));

    Ok(Some(Box::new(ChainKeySource { sources })))
}

struct ChainKeySource {
    sources: Vec<Box<dyn KeySource>>,
}

impl KeySource for ChainKeySource {
    fn derive(
        &self,
        client_value: &[u8; 16],
        server_value: &[u8; 16],
        stop: &AtomicBool,
    ) -> Result<SessionKeys, String> {
        let mut last_err = String::from(
            "Velocity could not get session keys yet. Keep this window open, or try again.",
        );
        for source in &self.sources {
            if stop.load(Ordering::SeqCst) {
                return Err("Pairing cancelled.".into());
            }
            match source.derive(client_value, server_value, stop) {
                Ok(keys) => return Ok(keys),
                Err(err) => last_err = err,
            }
        }
        Err(last_err)
    }

    fn label(&self) -> String {
        "Velocity pairing key sources".into()
    }
}

struct ApiKeySource {
    request: ApiKeyRequest,
}

impl KeySource for ApiKeySource {
    fn derive(
        &self,
        client_value: &[u8; 16],
        server_value: &[u8; 16],
        stop: &AtomicBool,
    ) -> Result<SessionKeys, String> {
        pairing_api::derive_via_api(&self.request, client_value, server_value, stop)
    }

    fn label(&self) -> String {
        "Velocity API pairing job".into()
    }
}

fn random_bytes(buf: &mut [u8]) {
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(buf))
        .is_err()
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes();
        for (index, byte) in buf.iter_mut().enumerate() {
            *byte = now[index % now.len()];
        }
    }
}

fn recv_udp(socket: &UdpSocket) -> Result<(Vec<u8>, SocketAddr), std::io::Error> {
    let mut buf = [0u8; 2048];
    let (len, from) = socket.recv_from(&mut buf)?;
    Ok((buf[..len].to_vec(), from))
}

pub fn discovery_reply(
    packet: &[u8],
    bind_ip: Ipv4Addr,
    host_id: &str,
    firmware: &str,
    command_port: u16,
) -> Option<Vec<u8>> {
    discovery_reply_named(
        packet,
        bind_ip,
        host_id,
        firmware,
        command_port,
        PAIRING_HOST_NAME,
    )
}

/// Same Data Transfer discovery reply, with the name the console should show.
pub fn discovery_reply_named(
    packet: &[u8],
    bind_ip: Ipv4Addr,
    host_id: &str,
    firmware: &str,
    command_port: u16,
    host_name: &str,
) -> Option<Vec<u8>> {
    let command = packet.split(|byte| *byte == b' ').next()?;
    let common = format!(
        "HTTP/1.1 200 Ok\nhost-id:{host_id}\nhost-request-port:{command_port}\ndevice-discovery-protocol-version:{DDP_VERSION_PS5}\n"
    );
    if command == b"SRCH" {
        return Some(
            format!(
                "{common}host-type:PS5\nhost-name:{host_name}\nsystem-version:{firmware}\n"
            )
            .into_bytes(),
        );
    }
    if command == b"LAUNCH4" {
        return Some(
            format!(
                "{common}host-network:0\nhost-address:{}\n",
                mapped_address(bind_ip)
            )
            .into_bytes(),
        );
    }
    None
}

pub(crate) fn mapped_address_bytes(ip: Ipv4Addr) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[10] = 0xff;
    bytes[11] = 0xff;
    bytes[12..].copy_from_slice(&ip.octets());
    bytes
}

pub(crate) fn mapped_address(ip: Ipv4Addr) -> String {
    mapped_address_bytes(ip)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

pub(crate) fn local_ipv4_for(ps5_ip: Ipv4Addr) -> Result<Ipv4Addr, CoreError> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.connect((ps5_ip, PAIRING_DISCOVERY_PORT))?;
    match socket.local_addr()? {
        SocketAddr::V4(addr) if !addr.ip().is_unspecified() => Ok(*addr.ip()),
        _ => Err(CoreError::InvalidConsole(
            "This computer has no local IPv4 route to the selected PS5.".into(),
        )),
    }
}

pub(crate) fn local_host_id(conn: &Connection) -> Result<String, CoreError> {
    if let Some(existing) = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [HOST_ID_KEY],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .filter(|value| value.len() == 12 && value.chars().all(|ch| ch.is_ascii_hexdigit()))
    {
        return Ok(existing.to_ascii_uppercase());
    }
    let host_id = random_host_id();
    conn.execute(
        "
        INSERT INTO settings (key, value, updated_at)
        VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
        ON CONFLICT(key) DO UPDATE SET
            value = excluded.value,
            updated_at = excluded.updated_at
        ",
        [HOST_ID_KEY, &host_id],
    )?;
    Ok(host_id)
}

fn random_host_id() -> String {
    let mut bytes = [0u8; 6];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_err()
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes();
        bytes.copy_from_slice(&now[..6]);
    }
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn set_status(session: &PairingSession, update: impl FnOnce(&mut PairingStatus)) {
    if let Ok(mut status) = session.status.lock() {
        update(&mut status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::consoles;
    use crate::core::db;
    use crate::core::playstation::PlaystationSighting;

    fn memory() -> Connection {
        let conn = Connection::open_in_memory().expect("open sqlite");
        db::migrate(&conn).expect("migrate");
        conn
    }

    fn save_console(conn: &Connection) -> String {
        consoles::apply_playstation(
            conn,
            &PlaystationSighting {
                address: Ipv4Addr::LOCALHOST,
                port: 0,
                host_id: Some("A1B2C3D4E5F6".into()),
                host_name: Some("Test PS5".into()),
                host_type: Some("PS5".into()),
                firmware: Some("14400005".into()),
                firmware_label: Some("14.40.00.05".into()),
                host_request_port: Some(1004),
                standby: false,
            },
            "test",
        )
        .expect("save console")
    }

    #[test]
    fn search_reply_advertises_velocity_pairing() {
        let reply = discovery_reply(
            b"SRCH * HTTP/1.1\n",
            Ipv4Addr::new(192, 168, 1, 10),
            "AABBCCDDEEFF",
            "14400005",
            1004,
        )
        .expect("reply");
        let text = String::from_utf8(reply).expect("utf8");
        assert!(text.contains("host-name:Velocity Pairing"));
        assert!(text.contains("host-request-port:1004"));
        assert!(text.contains("host-id:AABBCCDDEEFF"));
        assert!(!text.to_lowercase().contains("account"));
    }

    #[test]
    fn launch_reply_includes_local_address() {
        let reply = discovery_reply(
            b"LAUNCH4 * HTTP/1.1\n",
            Ipv4Addr::new(192, 168, 1, 10),
            "AABBCCDDEEFF",
            "14400005",
            1004,
        )
        .expect("reply");
        let text = String::from_utf8(reply).expect("utf8");
        assert!(text.contains("host-address:00000000000000000000FFFFC0A8010A"));
    }

    #[test]
    fn pairing_api_url_defaults_to_the_velocity_broker() {
        assert_eq!(
            settings::parse_pairing_api_url("").expect("default"),
            settings::DEFAULT_PAIRING_API_URL
        );
        assert!(settings::parse_pairing_api_url("http://192.168.50.10:8790").is_err());
        assert_eq!(
            settings::parse_pairing_api_url("https://api.vty.dev/").expect("https"),
            "https://api.vty.dev"
        );
    }

    #[test]
    fn command_listener_binds_all_interfaces() {
        let listener = pairing_bind::bind_command(0).expect("bind command");
        let addr = listener.local_addr().expect("local addr");
        assert!(addr.ip().is_unspecified());
    }

    #[test]
    fn listener_answers_the_selected_console_and_does_not_mark_paired() {
        let conn = memory();
        let id = save_console(&conn);
        let runtime = PairingRuntime::new();
        let started = runtime
            .start_on_ports(&conn, &id, 0, 0, Duration::from_secs(2), None)
            .expect("start");
        assert!(started.active);
        assert!(!started.paired);

        let (discovery_port, command_port) = runtime.ports().expect("ports");
        let client = UdpSocket::bind(("127.0.0.1", 0)).expect("client");
        client
            .send_to(
                b"SRCH * HTTP/1.1\ndevice-discovery-protocol-version:00030010\n",
                ("127.0.0.1", discovery_port),
            )
            .expect("search");
        client
            .set_read_timeout(Some(Duration::from_millis(800)))
            .expect("timeout");
        let mut buf = [0u8; 1024];
        let (len, _) = client.recv_from(&mut buf).expect("reply");
        let text = String::from_utf8_lossy(&buf[..len]);
        assert!(text.contains("Velocity Pairing"));

        let _stream = TcpStream::connect(("127.0.0.1", command_port)).expect("connect");
        thread::sleep(Duration::from_millis(200));
        let later = runtime.status().expect("later");
        assert!(later.search_seen);
        assert!(later.connected);
        assert!(!later.paired);
        assert_eq!(later.console_id.as_deref(), Some(id.as_str()));
        runtime.cancel(Some(later.generation)).expect("cancel");
        assert!(!runtime.status().expect("idle").active);
    }

    struct FixedKeys(pairing_dt::SessionKeys);

    impl KeySource for FixedKeys {
        fn derive(
            &self,
            _client_value: &[u8; 16],
            _server_value: &[u8; 16],
            stop: &AtomicBool,
        ) -> Result<pairing_dt::SessionKeys, String> {
            if stop.load(Ordering::SeqCst) {
                return Err("Pairing cancelled.".into());
            }
            Ok(self.0.clone())
        }

        fn label(&self) -> String {
            "test keys".into()
        }
    }

    fn session_keys(recv_key: u8) -> pairing_dt::SessionKeys {
        pairing_dt::SessionKeys {
            send_key: [1u8; 16],
            recv_key: [recv_key; 16],
            send_nonce: [3u8; 4],
            recv_nonce: [4u8; 4],
        }
    }

    /// Play the console side: handshake, then the encrypted power request.
    fn send_power_request(command_port: u16, keys: &pairing_dt::SessionKeys, body: &[u8]) {
        let mut stream = TcpStream::connect(("127.0.0.1", command_port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("timeout");
        let mut server_hello = [0u8; pairing_dt::HANDSHAKE_SIZE];
        stream.read_exact(&mut server_hello).expect("server hello");
        stream
            .write_all(&pairing_dt::server_handshake(&[7u8; 16]))
            .expect("client hello");

        let mut header = [0u8; pairing_dt::COMMAND_HEADER_SIZE];
        header[0] = pairing_dt::POWER_CMD;
        header[8..].copy_from_slice(&(body.len() as u64).to_le_bytes());
        let plain: [&[u8]; 3] = [&[], &header, body];
        for (seq, plain) in plain.iter().enumerate() {
            // encode_record already frames the 24-byte header the reader expects.
            let record = pairing_dt::encode_record(keys, seq as u64, plain);
            stream.write_all(&record).expect("record");
        }
        // Hold the socket open long enough for the listener to read it all.
        thread::sleep(Duration::from_millis(300));
    }

    fn wait_for_commit(runtime: &PairingRuntime, conn: &Connection) -> Option<ConsoleRecord> {
        for _ in 0..40 {
            if let Some(saved) = runtime.commit_pending(conn).expect("commit") {
                return Some(saved);
            }
            thread::sleep(Duration::from_millis(50));
        }
        None
    }

    #[test]
    fn captured_identifier_saves_the_pairing() {
        let conn = memory();
        let id = save_console(&conn);
        let keys = session_keys(2);
        let runtime = PairingRuntime::new();
        runtime
            .start_on_ports(
                &conn,
                &id,
                0,
                0,
                Duration::from_secs(5),
                Some(Box::new(FixedKeys(keys.clone()))),
            )
            .expect("start");
        let (_, command_port) = runtime.ports().expect("ports");

        let mut body = vec![0u8; pairing_dt::POWER_BODY_SIZE];
        for (index, byte) in body.iter_mut().enumerate() {
            *byte = index as u8;
        }
        send_power_request(command_port, &keys, &body);

        let saved = wait_for_commit(&runtime, &conn).expect("pairing saved");
        assert_eq!(saved.link_state, "linked");
        assert_eq!(
            saved.link_method.as_deref(),
            Some(consoles::LINK_METHOD_DATA_TRANSFER)
        );
        assert!(!saved.hardware_verified);
        let status = runtime.status().expect("status");
        assert!(status.paired);
        assert!(!status.active);
        let prefix: String = conn
            .query_row(
                "SELECT approval_prefix FROM consoles WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )
            .expect("stored prefix");
        assert_eq!(
            prefix,
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
        );
        // A second commit has nothing left to save.
        assert!(
            runtime
                .commit_pending(&conn)
                .expect("idle commit")
                .is_none()
        );
    }

    #[test]
    fn request_that_does_not_authenticate_is_not_saved() {
        let conn = memory();
        let id = save_console(&conn);
        let runtime = PairingRuntime::new();
        runtime
            .start_on_ports(
                &conn,
                &id,
                0,
                0,
                Duration::from_secs(5),
                Some(Box::new(FixedKeys(session_keys(2)))),
            )
            .expect("start");
        let (_, command_port) = runtime.ports().expect("ports");

        send_power_request(
            command_port,
            &session_keys(9),
            &[0u8; pairing_dt::POWER_BODY_SIZE],
        );

        assert!(wait_for_commit(&runtime, &conn).is_none());
        let status = runtime.status().expect("status");
        assert!(status.connected);
        assert!(!status.paired);
        let linked = consoles::get(&conn, &id).expect("get").expect("console");
        assert_eq!(linked.link_state, "unlinked");
        runtime.cancel(Some(status.generation)).expect("cancel");
    }
}

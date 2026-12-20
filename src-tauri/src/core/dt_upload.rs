//! Velocity-owned Data Transfer upload (restore).
//!
//! Download connects out to the console. Restore is the other direction: the
//! stock PlayStation opens Data Transfer and pulls a backup this computer is
//! serving. Public stages are `0x91` approval, `0xA0` prepare, `0x92` echo,
//! `0xB2` type 1 catalogue, `0xB2` type 2 save entries as GFP5, and `0x94`
//! disconnect. This is clean-room Velocity code.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};
use rusqlite::Connection;

use super::dt_download::{EntryManifest, GFP5_HEADER_SIZE, RootManifest, build_gfp5};
use super::dt_session::{protocol_version_for_firmware, COMMAND_PORT, DATA_PORT};
use super::pairing::{self, discovery_reply_named};
use super::pairing_bind;
use super::pairing_dt::{
    self, BODY_CHUNK_SIZE, COMMAND_HEADER_SIZE, CommandHeader, KeySource, SessionKeys,
    encode_send_record, pack_command_header, parse_command_header, read_wire_record,
};
use super::playstation::DDP_PORT_TRANSFER;
use crate::error::CoreError;

const SERVE_WAIT: Duration = Duration::from_secs(15 * 60);
const IO_SLICE: Duration = Duration::from_millis(200);
const CHUNK: usize = 0x0020_0000;

const CMD_POWER: u8 = 0x91;
const CMD_ECHO: u8 = 0x92;
const CMD_CONSOLE_INFO: u8 = 0x93;
const CMD_DISCONNECT: u8 = 0x94;
const CMD_PREPARE: u8 = 0xa0;
const CMD_SESSION: u8 = 0xa1;
const CMD_ADDRESS: u8 = 0xb0;
const CMD_STEP: u8 = 0xb1;
const CMD_TRANSFER: u8 = 0xb2;
const CMD_DONE: u8 = 0xb3;
const CMD_SETTING: u8 = 0xb4;
const CMD_USER_VALUE: u8 = 0xb5;

const RESULT_UNSUPPORTED: u32 = 2;
const RESULT_POWER_WAIT: u32 = 33;
/// The command channel sends this echo size without a body.
const ECHO_PROBE_SIZE: u64 = 4_000_000;
const SESSION_WINDOW: u32 = 1000;
const SETTING_MAGIC: u32 = 0x3550_5247;
const USER_VALUE_MAGIC: u32 = 0x3552_5547;
const SETTING_ENABLED_KEY: u32 = 0x0202_0000;
const USER_LOGIN_KEY: u32 = 0x101;
const MAX_VALUE_SIZE: u64 = 1 << 20;
const POWER_REQUEST_SIZE: usize = 88;
const CONSOLE_INFO_SIZE: usize = 72;
/// Consoles that report this hardware type pull data over IPv6 link-local.
const HARDWARE_LINK_LOCAL: u32 = 3;

pub struct UploadSockets {
    pub discovery: UdpSocket,
    pub command: TcpListener,
    pub data: TcpListener,
    pub data_v6: Option<TcpListener>,
    pub link_local: Option<[u8; 16]>,
}

struct ReplyContext {
    host_id: [u8; 6],
    ipv4_address: [u8; 16],
    link_local: Option<[u8; 16]>,
    trace: Mutex<Option<File>>,
}

impl ReplyContext {
    fn trace(&self, line: &str) {
        let Ok(mut guard) = self.trace.lock() else { return };
        if let Some(file) = guard.as_mut() {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or_default();
            let _ = writeln!(file, "{stamp} {line}");
        }
    }
}

/// Where each upload records the PS5's commands, so a failed session shows its last step.
pub fn trace_path() -> PathBuf {
    std::env::temp_dir().join("velocity-restore-trace.log")
}

pub enum UploadSource {
    Backup {
        backup_dir: PathBuf,
        selected_entry_ids: Vec<u32>,
    },
    SingleFile {
        files: Vec<PathBuf>,
        title_id: String,
        user_id: String,
        template: PathBuf,
    },
}

pub struct UploadTarget {
    pub ps5_ip: Ipv4Addr,
    pub bind_ip: Ipv4Addr,
    pub host_id: String,
    pub firmware: String,
    pub source: UploadSource,
    pub host_name: String,
}

pub trait UploadProgress: Send {
    fn phase(&mut self, message: &str);
    fn entry(&mut self, entry_id: u32, completed: usize, total: usize);
}

struct UploadFile {
    header: Vec<u8>,
    path: PathBuf,
    size: u64,
}

struct UploadEntry {
    id: u32,
    files: Vec<UploadFile>,
    final_header: Vec<u8>,
}

struct UploadCatalogue {
    metadata: Vec<u8>,
    entries: Vec<UploadEntry>,
    /// PSN login per local user, for the PS5's `0xB5` user lookups.
    logins: HashMap<u32, String>,
}

enum UploadNote {
    Phase(String),
    Sending(u32),
    Sent(u32),
    Finished,
    Failed(String),
}

#[derive(Default)]
struct UploadState {
    sent: HashSet<u32>,
    pending: usize,
    finished: bool,
    failure: Option<String>,
}

impl UploadState {
    fn observe(&mut self, note: UploadNote, total: usize, progress: &mut dyn UploadProgress) {
        match note {
            UploadNote::Phase(message) => progress.phase(&message),
            UploadNote::Sending(id) => {
                self.pending += 1;
                progress.entry(id, self.sent.len(), total);
                progress.phase(&format!("Sending save {id}"));
            }
            UploadNote::Sent(id) => {
                self.pending = self.pending.saturating_sub(1);
                self.sent.insert(id);
                progress.entry(id, self.sent.len(), total);
                progress.phase(&format!("Sent {} of {total} saves. Waiting for the PS5.", self.sent.len()));
            }
            // The PS5 also closes the approval step with 0x94, before it pulls anything.
            UploadNote::Finished if self.sent.is_empty() && self.pending == 0 => {
                progress.phase("The PS5 finished a Data Transfer step. Waiting for it to continue.");
            }
            UploadNote::Finished => self.finished = true,
            UploadNote::Failed(err) => {
                self.failure.get_or_insert(err);
            }
        }
    }

    fn result(self, total: usize, host: &str) -> Result<String, String> {
        if let Some(err) = self.failure {
            return Err(err);
        }
        if !self.finished {
            return Err(format!(
                "The PlayStation did not finish Data Transfer. Select {host} on the console and keep this window open."
            ));
        }
        if self.pending != 0 {
            return Err("The PS5 ended Data Transfer while it was still receiving the save. Note the error code the PS5 shows, then check that the save is encrypted for this console's account before retrying.".into());
        }
        if self.sent.is_empty() {
            return Err("The session closed before any saves were sent. Check Data Transfer on the PS5.".into());
        }
        Ok(format!("Sent {} of {total} saves. Confirm the result on the PS5.", self.sent.len()))
    }
}

/// The IPv6 link-local address on the adapter that carries `bind_ip`.
fn link_local_for(bind_ip: Ipv4Addr) -> Option<(Ipv6Addr, u32)> {
    // if-addrs hides fe80:: addresses, so only use it to find the adapter index.
    let scope = if_addrs::get_if_addrs()
        .ok()
        .and_then(|ifaces| {
            ifaces.into_iter().find_map(|iface| match iface.addr {
                if_addrs::IfAddr::V4(v4) if v4.ip == bind_ip => iface.index,
                _ => None,
            })
        })
        .unwrap_or(0);
    // Routing to all-nodes on that adapter makes the OS pick its link-local source address.
    // Bind wildcard [::]:0 with scope 0 (Windows rejects a non-zero scope on ::).
    let all_nodes = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1);
    for try_scope in [scope, 0] {
        let Ok(socket) = UdpSocket::bind(SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::UNSPECIFIED,
            0,
            0,
            0,
        ))) else {
            continue;
        };
        if socket
            .connect(SocketAddr::V6(SocketAddrV6::new(
                all_nodes,
                DATA_PORT,
                0,
                try_scope,
            )))
            .is_err()
        {
            continue;
        }
        let Ok(SocketAddr::V6(local)) = socket.local_addr() else {
            continue;
        };
        let mut segments = local.ip().segments();
        // macOS can embed the scope in the second segment; it is zero on the wire.
        segments[1..4].fill(0);
        let ip = Ipv6Addr::from(segments);
        if is_link_local(&ip) {
            return Some((ip, try_scope));
        }
    }
    None
}

fn is_link_local(ip: &Ipv6Addr) -> bool {
    ip.segments()[0] & 0xffc0 == 0xfe80
}

fn bind_link_local_data(bind_ip: Ipv4Addr) -> (Option<TcpListener>, Option<[u8; 16]>) {
    let Some((ip, _)) = link_local_for(bind_ip) else {
        return (None, None);
    };
    match bind_ipv6_only(DATA_PORT) {
        Ok(listener) => (Some(listener), Some(ip.octets())),
        Err(_) => (None, None),
    }
}

/// macOS only lets apps open ports below 1024 on the wildcard address, and
/// IPv6-only keeps this listener clear of the IPv4 one on the same port.
fn bind_ipv6_only(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(true)?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, port, 0, 0)).into())?;
    socket.listen(16)?;
    Ok(socket.into())
}

pub fn bind_upload_ports(bind_ip: Ipv4Addr) -> Result<UploadSockets, CoreError> {
    let (discovery, command) =
        pairing_bind::bind_pairing_ports(DDP_PORT_TRANSFER, COMMAND_PORT)?;
    let data = TcpListener::bind(("0.0.0.0", DATA_PORT)).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AddrInUse {
            CoreError::InvalidConsole(
                "Velocity could not open the Data Transfer data port (TCP 1005). Another app is already using it.".into(),
            )
        } else {
            CoreError::InvalidConsole(format!(
                "Velocity could not open the Data Transfer data port (TCP 1005). {err}"
            ))
        }
    })?;
    let (data_v6, link_local) = bind_link_local_data(bind_ip);
    Ok(UploadSockets {
        discovery,
        command,
        data,
        data_v6,
        link_local,
    })
}

/// Serve one backup until the console disconnects the session, the popup
/// closes, or the wait elapses.
pub fn serve_upload(
    sockets: UploadSockets,
    target: UploadTarget,
    key_source: Box<dyn KeySource>,
    stop: Arc<AtomicBool>,
    progress: &mut dyn UploadProgress,
) -> Result<(), String> {
    let catalogue = Arc::new(load_catalogue_for_source(&target.source)?);
    let total = catalogue.entries.len();
    progress.phase("Open Data Transfer on the PS5 and select Velocity. Keep this window open.");
    let _ = sockets.command.set_nonblocking(true);
    let _ = sockets.data.set_nonblocking(true);
    if let Some(listener) = &sockets.data_v6 {
        let _ = listener.set_nonblocking(true);
    }
    let keys = Arc::new(Mutex::new(key_source));
    let (tx, rx) = std::sync::mpsc::channel();
    let version = protocol_version_for_firmware(Some(target.firmware.as_str()));
    let host_id = decode_hex(&target.host_id)
        .and_then(|bytes| <[u8; 6]>::try_from(bytes.as_slice()).ok())
        .ok_or_else(|| "Velocity's Data Transfer host ID is not valid. Pair the console again.".to_string())?;
    let context = Arc::new(ReplyContext {
        host_id,
        ipv4_address: pairing::mapped_address_bytes(target.bind_ip),
        link_local: sockets.link_local,
        trace: Mutex::new(File::create(trace_path()).ok()),
    });
    let start_summary = format!(
        "session start ps5={} bind={} firmware={} version={version} ipv6_data={} entries={total}",
        target.ps5_ip,
        target.bind_ip,
        target.firmware,
        sockets.link_local.map(|bytes| Ipv6Addr::from(bytes).to_string()).unwrap_or_else(|| "none".into()),
    );
    context.trace(&start_summary);
    super::debug_log::info("dt_upload", &start_summary);
    let deadline = Instant::now() + SERVE_WAIT;
    let mut state = UploadState::default();

    while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
        while let Ok(note) = rx.try_recv() {
            state.observe(note, total, progress);
        }
        if state.finished || state.failure.is_some() {
            break;
        }
        answer_search(&sockets.discovery, &target);
        let listeners = [Some((&sockets.command, false)), Some((&sockets.data, true)),
                         sockets.data_v6.as_ref().map(|listener| (listener, true))];
        for (listener, data_channel) in listeners.into_iter().flatten() {
            accept_one(
                listener,
                data_channel,
                &target,
                Arc::clone(&keys),
                Arc::clone(&catalogue),
                Arc::clone(&stop),
                version,
                Arc::clone(&context),
                tx.clone(),
            );
        }
        thread::sleep(Duration::from_millis(40));
    }
    let end_summary = format!(
        "session end sent={} pending={} finished={} failure={:?}",
        state.sent.len(),
        state.pending,
        state.finished,
        state.failure,
    );
    context.trace(&end_summary);
    if state.failure.is_some() || state.pending != 0 || state.sent.is_empty() {
        super::debug_log::warn("dt_upload", &end_summary);
    } else {
        super::debug_log::info("dt_upload", &end_summary);
    }
    let cancelled = stop.swap(true, Ordering::SeqCst);
    while let Ok(note) = rx.try_recv() {
        state.observe(note, total, progress);
    }
    if cancelled {
        return Err("Restore cancelled.".into());
    }
    progress.phase(&state.result(total, &target.host_name)?);
    Ok(())
}

fn answer_search(socket: &UdpSocket, target: &UploadTarget) {
    let mut buf = [0u8; 2048];
    match socket.recv_from(&mut buf) {
        Ok((len, from)) if from.ip() == std::net::IpAddr::V4(target.ps5_ip) => {
            if let Some(reply) = discovery_reply_named(
                &buf[..len],
                target.bind_ip,
                &target.host_id,
                &target.firmware,
                COMMAND_PORT,
                &target.host_name,
            ) {
                let _ = socket.send_to(&reply, from);
            }
        }
        _ => {}
    }
}

fn accept_one(
    listener: &TcpListener,
    data_channel: bool,
    target: &UploadTarget,
    keys: Arc<Mutex<Box<dyn KeySource>>>,
    catalogue: Arc<UploadCatalogue>,
    stop: Arc<AtomicBool>,
    version: u16,
    context: Arc<ReplyContext>,
    tx: std::sync::mpsc::Sender<UploadNote>,
) {
    let (stream, from) = match listener.accept() {
        Ok(pair) => pair,
        Err(_) => return,
    };
    let side = if data_channel { "data" } else { "command" };
    if !peer_is_console(from.ip(), target.ps5_ip) {
        context.trace(&format!("{side}: ignored connection from {}", from.ip()));
        return;
    }
    context.trace(&format!("{side}: connected from {}", from.ip()));
    let _ = tx.send(UploadNote::Phase(
        "The PS5 connected. Waiting on Velocity.".into(),
    ));
    thread::spawn(move || {
        let result = handle_connection(
            stream,
            data_channel,
            keys,
            catalogue,
            stop,
            version,
            Arc::clone(&context),
            tx.clone(),
        );
        match &result {
            Ok(()) => context.trace(&format!("{side}: closed")),
            Err(err) => context.trace(&format!("{side}: error {err}")),
        }
        if let Err(err) = result {
            let message = restore_text(err);
            if message == "Restore cancelled." {
                return;
            }
            if is_fatal_restore_error(&message) {
                let _ = tx.send(UploadNote::Failed(message));
                return;
            }
            let _ = tx.send(UploadNote::Phase(format!(
                "The PlayStation disconnected ({message}). Waiting for it to connect again."
            )));
        }
    });
}

fn handle_connection(
    stream: TcpStream,
    data_channel: bool,
    keys: Arc<Mutex<Box<dyn KeySource>>>,
    catalogue: Arc<UploadCatalogue>,
    stop: Arc<AtomicBool>,
    version: u16,
    context: Arc<ReplyContext>,
    tx: std::sync::mpsc::Sender<UploadNote>,
) -> Result<(), String> {
    let mut channel = SourceChannel::accept(stream, &keys, version, &stop)?;
    let side = if data_channel { "data" } else { "command" };
    context.trace(&format!("{side}: handshake done"));
    let _ = tx.send(UploadNote::Phase(
        "Connected. Sending the backup when the PlayStation asks.".into(),
    ));
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("Restore cancelled.".into());
        }
        let (header, body) = channel.read_command(data_channel, &stop)?;
        context.trace(&format!(
            "{side}: cmd=0x{:02x} sub={} version={} result={} size={} {}",
            header.cmd,
            header.sub,
            header.version,
            header.result,
            header.size,
            describe_request(header.cmd, &body),
        ));
        let step = if data_channel {
            data_step(&header, &body)
        } else {
            command_step(&header, &body)
        };
        let (cmd, sub) = (header.cmd, header.sub);
        match step {
            Step::Reply { result, body: reply, then } => {
                channel.respond(cmd, sub, result, &reply, &stop)?;
                if then == After::Close {
                    return Ok(());
                }
            }
            Step::ConsoleInfo { wait_first } => {
                let info = console_info(&context.host_id, &context.ipv4_address, context.link_local, &body)?;
                if wait_first {
                    channel.respond(cmd, sub, RESULT_POWER_WAIT, &[], &stop)?;
                    let _ = tx.send(UploadNote::Phase("The PS5 asked to pair. Approving.".into()));
                    thread::sleep(Duration::from_secs(1));
                }
                channel.respond(cmd, sub, 0, &info, &stop)?;
            }
            Step::SessionWindow => {
                channel.respond(cmd, sub, 0, &[], &stop)?;
                channel.send_plain(&SESSION_WINDOW.to_le_bytes(), &stop)?;
            }
            Step::StreamEcho => {
                let reply = CommandHeader { cmd, sub, version: channel.version, result: 0, size: header.size };
                channel.send_plain(&pack_command_header(&reply), &stop)?;
                let mut remaining = header.size;
                while remaining > 0 {
                    let chunk = channel.recv_plain(&stop)?;
                    if chunk.len() as u64 > remaining {
                        return Err("The PlayStation sent a Data Transfer echo that was too long.".into());
                    }
                    remaining -= chunk.len() as u64;
                    channel.send_plain(&chunk, &stop)?;
                }
                return Ok(());
            }
            Step::Setting => {
                let (descriptor, value) = setting_reply(&body)?;
                channel.respond(cmd, sub, 0, &[], &stop)?;
                channel.send_plain(&descriptor, &stop)?;
                channel.send_bytes(&value, &stop)?;
            }
            Step::UserValue => {
                let (descriptor, value) = user_value_reply(&body, &catalogue.logins)?;
                channel.respond(cmd, sub, 0, &[], &stop)?;
                channel.send_plain(&descriptor, &stop)?;
                channel.send_bytes(&value, &stop)?;
            }
            Step::Unsupported => {
                let _ = tx.send(UploadNote::Phase(format!(
                    "The PS5 asked for Data Transfer step 0x{cmd:02x}, which Velocity does not support yet."
                )));
                return Ok(());
            }
            Step::Metadata => {
                let _ = tx.send(UploadNote::Phase("Sending the save catalogue.".into()));
                channel.respond(cmd, sub, 0, &catalogue.metadata, &stop)?;
            }
            Step::Entry(entry_id) => {
                let Some(entry) = catalogue.entries.iter().find(|entry| entry.id == entry_id) else {
                    let _ = tx.send(UploadNote::Failed(format!(
                        "Save {entry_id} is absent from this backup. Choose a backup containing that save."
                    )));
                    return Ok(());
                };
                let _ = tx.send(UploadNote::Sending(entry_id));
                let total_bytes: u64 = entry.files.iter().map(|file| file.size).sum();
                context.trace(&format!(
                    "{side}: sending entry {entry_id} files={} bytes={total_bytes}",
                    entry.files.len()
                ));
                let mut sent_bytes = 0u64;
                let started = Instant::now();
                let result = channel
                    .respond(cmd, sub, 0, &[], &stop)
                    .and_then(|_| send_entry(&mut channel, entry, &stop, &mut sent_bytes));
                if let Err(err) = result {
                    context.trace(&format!(
                        "{side}: entry {entry_id} stopped after {sent_bytes}/{total_bytes} bytes in {} ms: {err}",
                        started.elapsed().as_millis()
                    ));
                    let _ = tx.send(UploadNote::Failed(format!(
                        "Could not send save {entry_id}. {err}"
                    )));
                    return Ok(());
                }
                context.trace(&format!(
                    "{side}: entry {entry_id} sent {sent_bytes} bytes in {} ms",
                    started.elapsed().as_millis()
                ));
                let _ = tx.send(UploadNote::Sent(entry_id));
            }
            Step::Finish => {
                channel.respond(cmd, sub, 0, &[], &stop)?;
                let _ = tx.send(UploadNote::Finished);
                return Ok(());
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum After {
    Continue,
    Close,
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Reply { result: u32, body: Vec<u8>, then: After },
    ConsoleInfo { wait_first: bool },
    SessionWindow,
    StreamEcho,
    Setting,
    UserValue,
    Metadata,
    Entry(u32),
    Finish,
    Unsupported,
}

fn empty_reply(then: After) -> Step {
    Step::Reply { result: 0, body: Vec::new(), then }
}

fn command_step(header: &CommandHeader, body: &[u8]) -> Step {
    match header.cmd {
        CMD_POWER => Step::ConsoleInfo { wait_first: true },
        CMD_CONSOLE_INFO => Step::ConsoleInfo { wait_first: false },
        CMD_SESSION => Step::SessionWindow,
        CMD_ECHO => Step::Reply { result: 0, body: body.to_vec(), then: After::Close },
        CMD_DISCONNECT => Step::Finish,
        CMD_DONE => empty_reply(After::Continue),
        CMD_ADDRESS | CMD_STEP | CMD_SETTING => empty_reply(After::Close),
        _ => Step::Reply { result: RESULT_UNSUPPORTED, body: Vec::new(), then: After::Close },
    }
}

fn data_step(header: &CommandHeader, body: &[u8]) -> Step {
    match header.cmd {
        CMD_PREPARE | CMD_STEP => empty_reply(After::Continue),
        CMD_DONE => empty_reply(After::Close),
        CMD_ECHO => Step::StreamEcho,
        CMD_SETTING => Step::Setting,
        CMD_USER_VALUE => Step::UserValue,
        CMD_DISCONNECT => Step::Finish,
        CMD_TRANSFER => match (read_u32(body, 0), read_u32(body, 4)) {
            (Some(1), _) => Step::Metadata,
            (Some(2), Some(entry_id)) => Step::Entry(entry_id),
            _ => Step::Unsupported,
        },
        _ => Step::Unsupported,
    }
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}

fn read_u64(bytes: &[u8], at: usize) -> Option<u64> {
    bytes.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
}

/// A short, secret-free summary of a request for the restore trace.
fn describe_request(cmd: u8, body: &[u8]) -> String {
    match cmd {
        CMD_POWER | CMD_CONSOLE_INFO if body.len() == POWER_REQUEST_SIZE => format!(
            "hardware={} product=0x{:08x} version_a=0x{:08x} version_b=0x{:08x}",
            read_u32(body, 44).unwrap_or_default(),
            read_u32(body, 48).unwrap_or_default(),
            read_u32(body, 76).unwrap_or_default(),
            read_u32(body, 84).unwrap_or_default(),
        ),
        CMD_TRANSFER | CMD_SETTING | CMD_USER_VALUE | CMD_SESSION | CMD_PREPARE | CMD_STEP
        | CMD_DISCONNECT => {
            let words: Vec<String> = body
                .chunks(4)
                .take(6)
                .map(|chunk| chunk.iter().rev().map(|byte| format!("{byte:02x}")).collect())
                .collect();
            format!("body={}", words.join(" "))
        }
        _ => format!("body_len={}", body.len()),
    }
}

/// Velocity's reply to `0x91` and `0x93`: who this computer is and where to pull data from.
fn console_info(
    host_id: &[u8; 6],
    ipv4_address: &[u8; 16],
    link_local: Option<[u8; 16]>,
    request: &[u8],
) -> Result<Vec<u8>, String> {
    if request.len() != POWER_REQUEST_SIZE {
        return Err("The PlayStation sent a malformed Data Transfer pairing request.".into());
    }
    let hardware = read_u32(request, 44).unwrap_or_default();
    let mut info = vec![0u8; CONSOLE_INFO_SIZE];
    info[..6].copy_from_slice(host_id);
    info[6] = 1;
    info[8..16].copy_from_slice(&request[44..52]);
    info[18..20].copy_from_slice(&1u16.to_le_bytes());
    info[20..37].copy_from_slice(&request[56..73]);
    info[32..36].copy_from_slice(&request[76..80]);
    if hardware == HARDWARE_LINK_LOCAL {
        let address = link_local.ok_or(
            "This PS5 pulls saves over IPv6, and this computer's network adapter has no IPv6 link-local address. Turn on IPv6 for the adapter that reaches the PS5.",
        )?;
        info[40..44].copy_from_slice(&request[76..80]);
        info[48..52].copy_from_slice(&1u32.to_le_bytes());
        info[52..56].copy_from_slice(&request[84..88]);
        info[56..72].copy_from_slice(&address);
    } else {
        info[16..18].copy_from_slice(&1u16.to_le_bytes());
        info[40..44].copy_from_slice(&1u32.to_le_bytes());
        info[44..48].copy_from_slice(&request[84..88]);
        info[48..64].copy_from_slice(ipv4_address);
    }
    Ok(info)
}

/// `0xB4` asks for one console setting: a GRP5 descriptor, then the value.
fn setting_reply(body: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (Some(key), Some(size)) = (read_u32(body, 0), read_u64(body, 8)) else {
        return Err("The PlayStation sent a malformed settings request.".into());
    };
    if size > MAX_VALUE_SIZE {
        return Err("The PlayStation asked for a setting that is too large.".into());
    }
    let mut descriptor = Vec::with_capacity(24);
    descriptor.extend_from_slice(&SETTING_MAGIC.to_le_bytes());
    descriptor.extend_from_slice(&body[..4]);
    descriptor.extend_from_slice(&u64::from(body[4]).to_le_bytes());
    descriptor.extend_from_slice(&body[8..16]);
    let value = if key == SETTING_ENABLED_KEY {
        1u32.to_le_bytes().to_vec()
    } else {
        vec![0u8; size as usize]
    };
    Ok((descriptor, value))
}

/// `0xB5` asks for one value from a local user's registry: a GUR5 descriptor, then the value.
fn user_value_reply(body: &[u8], logins: &HashMap<u32, String>) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (Some(user_id), Some(key), Some(kind), Some(size)) =
        (read_u32(body, 0), read_u32(body, 4), read_u32(body, 8), read_u64(body, 16))
    else {
        return Err("The PlayStation sent a malformed user request.".into());
    };
    if size > MAX_VALUE_SIZE {
        return Err("The PlayStation asked for a user value that is too large.".into());
    }
    let mut descriptor = Vec::with_capacity(24);
    descriptor.extend_from_slice(&USER_VALUE_MAGIC.to_le_bytes());
    descriptor.extend_from_slice(&body[..12]);
    descriptor.extend_from_slice(&body[16..24]);
    let mut value = Vec::new();
    if key == USER_LOGIN_KEY && kind == 1 {
        if let Some(login) = logins.get(&user_id).filter(|login| !login.is_empty()) {
            value.extend_from_slice(login.as_bytes());
            value.push(0);
        }
    }
    value.resize(size as usize, 0);
    Ok((descriptor, value))
}

fn read_logins(conn: &Connection) -> HashMap<u32, String> {
    let Ok(mut stmt) = conn.prepare("SELECT user_id, login_id FROM user_info_tbl") else {
        return HashMap::new();
    };
    stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)))
        .map(|rows| {
            rows.flatten()
                .filter_map(|(id, login)| Some((u32::try_from(id).ok()?, login?)))
                .collect()
        })
        .unwrap_or_default()
}

fn peer_is_console(ip: IpAddr, ps5_ip: Ipv4Addr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4 == ps5_ip,
        IpAddr::V6(v6) => v6.to_ipv4_mapped() == Some(ps5_ip) || is_link_local(&v6),
    }
}

fn send_entry(
    channel: &mut SourceChannel,
    entry: &UploadEntry,
    stop: &AtomicBool,
    sent_bytes: &mut u64,
) -> Result<(), String> {
    for file in &entry.files {
        channel.send_bytes(&file.header, stop)?;
        let mut input = File::open(&file.path).map_err(|err| err.to_string())?;
        let mut remaining = file.size;
        let mut buf = vec![0u8; CHUNK];
        while remaining > 0 {
            if stop.load(Ordering::SeqCst) {
                return Err("Restore cancelled.".into());
            }
            let want = remaining.min(CHUNK as u64) as usize;
            input
                .read_exact(&mut buf[..want])
                .map_err(|err| format!("Could not read a backup file. {err}"))?;
            channel.send_bytes(&buf[..want], stop)?;
            remaining -= want as u64;
            *sent_bytes += want as u64;
        }
    }
    channel.send_bytes(&entry.final_header, stop)?;
    Ok(())
}

fn load_catalogue_for_source(source: &UploadSource) -> Result<UploadCatalogue, String> {
    match source {
        UploadSource::Backup {
            backup_dir,
            selected_entry_ids,
        } => load_catalogue(backup_dir, selected_entry_ids),
        UploadSource::SingleFile {
            files,
            title_id,
            user_id,
            template,
        } => load_single_save_catalogue(files, title_id, user_id, template),
    }
}

/// Entry id for a save that did not come from this catalogue. Console
/// catalogues number their own entries far below this.
const OUTSIDE_ENTRY_ID: u32 = 0x10000;

/// Tables whose rows describe what the console is about to receive. Every
/// other table and view in the template stays as the console sent it.
const TRANSFER_ROW_TABLES: [&str; 7] = [
    "user_info_tbl",
    "users_savedata_tbl",
    "dir_entry_info_tbl",
    "app_info_tbl",
    "app_service_ac_tbl",
    "app_service_fgc_tbl",
    "capture_info_tbl",
];

/// Save files to send as one entry: the chosen file, or every file in the
/// chosen folder. Hidden files such as `.DS_Store` are skipped.
pub fn collect_save_files(path: &Path) -> Result<Vec<PathBuf>, String> {
    let canonical = path
        .canonicalize()
        .map_err(|_| "That save could not be found on this computer.".to_string())?;
    let mut files = if canonical.is_dir() {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&canonical).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let kind = entry.file_type().map_err(|err| err.to_string())?;
            if !kind.is_file() {
                return Err("Choose a folder that only holds save files, with no subfolders or links.".into());
            }
            if name.eq_ignore_ascii_case("manifest.json") {
                continue;
            }
            found.push(entry.path());
        }
        found
    } else {
        vec![canonical]
    };
    files.sort();
    if files.is_empty() {
        return Err("That folder has no save files in it.".into());
    }
    let mut names = HashSet::new();
    for file in &files {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| "A save file has a name Velocity cannot send.".to_string())?;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err("Two save files have the same name.".into());
        }
        let size = file.metadata().map_err(|err| err.to_string())?.len();
        if size == 0 {
            return Err(format!("{name} is empty."));
        }
    }
    Ok(files)
}

fn load_single_save_catalogue(
    files: &[PathBuf],
    title_id: &str,
    user_id: &str,
    template: &Path,
) -> Result<UploadCatalogue, String> {
    let title = title_id.trim().to_ascii_uppercase();
    if !sfo_title_id(&title) {
        return Err("Enter a valid PlayStation Title ID (for example PPSA01234 or CUSA00000).".into());
    }
    let uid = user_id.trim().to_ascii_lowercase();
    if uid.len() != 8 || !uid.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Choose the PS5 user this save belongs to.".into());
    }
    let uid_int = i64::from_str_radix(&uid, 16).map_err(|err| err.to_string())?;
    let is_ps5 = !title.starts_with("CUSA");
    let bucket = if is_ps5 {
        "savedata_prospero"
    } else {
        "savedata"
    };
    let dir_path = format!("/user/home/{uid}/{bucket}/{title}/");

    let mut upload_files = Vec::new();
    let mut seen_console_names = HashSet::new();
    let mut total: u64 = 0;
    let mut backup_bytes: u64 = 0;
    for file in files {
        let raw_name = file
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| "A save file has a name Velocity cannot send.".to_string())?;
        let name = console_save_name(raw_name, is_ps5);
        if !seen_console_names.insert(name.clone()) {
            return Err(format!(
                "Two files in that folder map to the same PS5 save slot ({name}). Keep only one copy."
            ));
        }
        let size = file.metadata().map_err(|err| err.to_string())?.len();
        let header = build_gfp5(OUTSIDE_ENTRY_ID, size, &format!("{dir_path}{name}"), false)?;
        total += size;
        if name.starts_with("sdimg_sce_bu_") {
            backup_bytes += size;
        }
        upload_files.push(UploadFile {
            header,
            path: file.clone(),
            size,
        });
    }
    let final_header = build_gfp5(OUTSIDE_ENTRY_ID, 0, "", true)?;

    let temp = std::env::temp_dir().join(format!(
        "velocity-single-save-catalog-{}-{}.db",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let built = (|| -> Result<(Vec<u8>, HashMap<u32, String>), String> {
        std::fs::copy(template, &temp).map_err(|_| {
            "Velocity could not read the save catalogue from your last download.".to_string()
        })?;
        let conn = Connection::open(&temp).map_err(|err| err.to_string())?;
        conn.execute(
            "CREATE TEMP TABLE velocity_user AS SELECT * FROM user_info_tbl WHERE user_id = ?1",
            [uid_int],
        )
        .map_err(|err| err.to_string())?;
        let kept_user: i64 = conn
            .query_row("SELECT COUNT(*) FROM velocity_user", [], |row| row.get(0))
            .map_err(|err| err.to_string())?;
        if kept_user == 0 {
            return Err(format!(
                "User {uid} is not on this PlayStation's save catalogue. Pick a user from your downloads, or download from this PS5 again."
            ));
        }
        conn.execute(
            "CREATE TEMP TABLE velocity_savedata AS SELECT * FROM users_savedata_tbl WHERE user_id = ?1 AND title_id = ?2 LIMIT 1",
            rusqlite::params![uid_int, &title],
        )
        .map_err(|err| err.to_string())?;
        for table in TRANSFER_ROW_TABLES {
            let exists: bool = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get::<_, i64>(0),
                )
                .map(|count| count > 0)
                .map_err(|err| err.to_string())?;
            if exists {
                conn.execute(&format!("DELETE FROM {table}"), [])
                    .map_err(|err| err.to_string())?;
            }
        }
        conn.execute_batch(
            "INSERT INTO user_info_tbl SELECT * FROM velocity_user;
             UPDATE user_info_tbl SET target_owner = 1;
             INSERT INTO users_savedata_tbl SELECT * FROM velocity_savedata;",
        )
        .map_err(|err| err.to_string())?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let updated = conn
            .execute(
                "UPDATE users_savedata_tbl SET size = ?1, bu_size = ?2, already_exists = 0",
                rusqlite::params![total as i64, backup_bytes as i64],
            )
            .map_err(|err| err.to_string())?;
        if updated == 0 {
            conn.execute(
                "INSERT INTO users_savedata_tbl (user_id, title_id, path_to_title_id, size, bu_size, format_type, upload_setting, already_exists, last_modified_time) VALUES (?1, ?2, ?2, ?3, ?4, 1, 1, 0, ?5)",
                rusqlite::params![uid_int, &title, total as i64, backup_bytes as i64, now],
            )
            .map_err(|err| err.to_string())?;
        }
        conn.execute(
            "INSERT INTO dir_entry_info_tbl (id, path, partition, target_type, target_subtype, title_id, content_id, actual_size, transfer_size, required_size, required_zone_size) VALUES (?1, ?2, 1, 3, 0, '', '', ?3, ?3, ?3, 0)",
            rusqlite::params![OUTSIDE_ENTRY_ID as i64, &dir_path, total as i64],
        )
        .map_err(|err| err.to_string())?;
        conn.execute_batch("DROP TABLE velocity_user; DROP TABLE velocity_savedata;")
            .map_err(|err| err.to_string())?;
        let logins = read_logins(&conn);
        drop(conn);
        Ok((std::fs::read(&temp).map_err(|err| err.to_string())?, logins))
    })();
    let _ = std::fs::remove_file(&temp);
    let (metadata, logins) = built?;

    Ok(UploadCatalogue {
        metadata,
        entries: vec![UploadEntry {
            id: OUTSIDE_ENTRY_ID,
            files: upload_files,
            final_header,
        }],
        logins,
    })
}

fn console_save_name(raw: &str, is_ps5: bool) -> String {
    if !is_ps5 {
        return raw.to_string();
    }
    let stripped = raw.strip_prefix("sdimg_").unwrap_or(raw);
    let lower = stripped.to_ascii_lowercase();
    let cut = [
        "-decrypted",
        "-encrypted",
        "-resigned",
        "_decrypted",
        "_encrypted",
        "_resigned",
        ".bin",
        ".sav",
        ".img",
        " (",
    ]
    .iter()
    .filter_map(|marker| lower.find(marker))
    .min()
    .unwrap_or(stripped.len());
    let base = stripped[..cut].trim();
    if base.is_empty() {
        return raw.to_string();
    }
    format!("sdimg_{base}")
}

fn sfo_title_id(title: &str) -> bool {
    title.len() == 9
        && (title.starts_with("PPSA") || title.starts_with("CUSA"))
        && title[4..].chars().all(|c| c.is_ascii_digit())
}

fn load_catalogue(dir: &Path, selected_entry_ids: &[u32]) -> Result<UploadCatalogue, String> {
    let root_path = dir.join("manifest.json");
    let root_bytes = std::fs::read(&root_path).map_err(|_| {
        "This backup is incomplete (missing manifest.json). Use a finished Ready backup, or run Backup again and let it finish before uploading.".to_string()
    })?;
    let root: RootManifest = serde_json::from_slice(&root_bytes)
        .map_err(|_| "That backup manifest could not be read. Run Backup again and let it finish.".to_string())?;
    let metadata_path = dir.join("metadata.db");
    let mut selected = std::collections::HashSet::new();
    selected.extend(selected_entry_ids.iter().copied());
    if selected.is_empty() {
        return Err("Choose at least one save to upload.".into());
    }
    let mut metadata = std::fs::read(&metadata_path).map_err(|_| {
        "This backup is incomplete (missing metadata.db save catalogue). Use a finished Ready backup, or run Backup again and let it finish before uploading.".to_string()
    })?;
    let root_dir = dir.canonicalize().map_err(|err| err.to_string())?;
    let mut entries = Vec::new();
    for entry_id in root.entry_ids {
        if !selected.contains(&entry_id) { continue; }
        let entry_dir = root_dir.join(entry_id.to_string());
        let manifest: EntryManifest = serde_json::from_slice(
            &std::fs::read(entry_dir.join("manifest.json")).map_err(|_| {
                format!("Save {entry_id} in this backup has no manifest.")
            })?,
        )
        .map_err(|_| format!("Save {entry_id} in this backup could not be read."))?;
        let mut files = Vec::new();
        for file in &manifest.files {
            let name = Path::new(&file.path)
                .file_name()
                .ok_or_else(|| format!("Save {entry_id} has a file with no name."))?;
            let path = entry_dir.join(name);
            let canonical = path.canonicalize().map_err(|_| {
                format!("Save {entry_id} is missing a file from its manifest.")
            })?;
            if !canonical.starts_with(&root_dir) {
                return Err("A backup file was outside the backup folder.".into());
            }
            let size = canonical.metadata().map_err(|err| err.to_string())?.len();
            let header = decode_hex(&file.gfp5_header_hex)
                .filter(|header| header.len() == GFP5_HEADER_SIZE)
                .or_else(|| build_gfp5(entry_id, size, &file.path, false).ok());
            let header = header.ok_or_else(|| format!("Save {entry_id} has no transfer header."))?;
            files.push(UploadFile {
                header,
                path: canonical,
                size,
            });
        }
        let final_header = decode_hex(&manifest.final_header_hex)
            .filter(|header| header.len() == GFP5_HEADER_SIZE)
            .or_else(|| build_gfp5(entry_id, 0, "", true).ok())
            .ok_or_else(|| format!("Save {entry_id} has no final transfer header."))?;
        entries.push(UploadEntry {
            id: entry_id,
            files,
            final_header,
        });
    }
    if entries.is_empty() {
        return Err("That backup does not contain any saves.".into());
    }
    if entries.len() != selected.len() {
        return Err("One or more selected saves are missing from this backup.".into());
    }
    // The console lists every entry it can send (apps, captures, settings, saves), but a
    // backup only holds the save folders. The PS5 asks for each listed entry, so any entry
    // we can't serve has to leave the catalogue.
    let keep_ids = entries.iter().map(|entry| entry.id).collect::<Vec<_>>();
    let temp = std::env::temp_dir().join(format!(
        "velocity-upload-catalog-{}-{}.db",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
    ));
    std::fs::copy(&metadata_path, &temp).map_err(|err| err.to_string())?;
    let keep = keep_ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let filtered = (|| -> Result<Vec<u8>, String> {
        let conn = Connection::open(&temp).map_err(|err| err.to_string())?;
        conn.execute(&format!("DELETE FROM dir_entry_info_tbl WHERE id NOT IN ({keep})"), [])
            .map_err(|_| "That backup's save catalogue could not be read. Run Backup again and let it finish.".to_string())?;
        for table in ["app_info_tbl", "app_service_ac_tbl", "app_service_fgc_tbl", "capture_info_tbl"] {
            let exists: bool = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get::<_, i64>(0),
                )
                .map(|count| count > 0)
                .map_err(|err| err.to_string())?;
            if exists {
                conn.execute(&format!("DELETE FROM {table}"), [])
                    .map_err(|err| err.to_string())?;
            }
        }
        drop(conn);
        std::fs::read(&temp).map_err(|err| err.to_string())
    })();
    let _ = std::fs::remove_file(&temp);
    metadata = filtered?;
    let logins = Connection::open_with_flags(&metadata_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map(|conn| read_logins(&conn))
        .unwrap_or_default();
    Ok(UploadCatalogue { metadata, entries, logins })
}

struct SourceChannel {
    stream: TcpStream,
    keys: SessionKeys,
    send_seq: u64,
    recv_seq: u64,
    version: u16,
    primed: bool,
}

fn write_all_until(
    writer: &mut impl Write,
    mut bytes: &[u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<(), String> {
    while !bytes.is_empty() {
        if stop.load(Ordering::SeqCst) {
            return Err("Restore cancelled.".into());
        }
        match writer.write(bytes) {
            Ok(0) => {
                return Err(
                    "Velocity could not send a Data Transfer record. Connection closed.".into(),
                );
            }
            Ok(n) => bytes = &bytes[n..],
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if stop.load(Ordering::SeqCst) {
                    return Err("Restore cancelled.".into());
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Velocity could not send a Data Transfer record. {err}"
                    ));
                }
            }
            Err(err) => {
                return Err(format!(
                    "Velocity could not send a Data Transfer record. {err}"
                ));
            }
        }
    }
    Ok(())
}

impl SourceChannel {
    fn accept(
        mut stream: TcpStream,
        keys: &Mutex<Box<dyn KeySource>>,
        version: u16,
        stop: &AtomicBool,
    ) -> Result<Self, String> {
        stream
            .set_nonblocking(false)
            .and_then(|_| stream.set_read_timeout(Some(IO_SLICE)))
            .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(2))))
            .map_err(|err| err.to_string())?;
        let mut server_value = [0u8; 16];
        fill_random(&mut server_value);
        stream
            .write_all(&pairing_dt::server_handshake(&server_value))
            .map_err(|err| format!("Velocity could not start the Data Transfer handshake. {err}"))?;
        let mut client_hello = [0u8; pairing_dt::HANDSHAKE_SIZE];
        pairing_dt::read_exact_until(
            &mut stream,
            &mut client_hello,
            stop,
            Instant::now() + Duration::from_secs(120),
        )
        .map_err(restore_text)?;
        let client_value = pairing_dt::client_value(&client_hello);
        let source = keys
            .lock()
            .map_err(|_| "Velocity could not use the session keys.".to_string())?;
        let keys = source.derive(&client_value, &server_value, stop)?;
        drop(source);
        Ok(Self {
            stream,
            keys,
            send_seq: 0,
            recv_seq: 0,
            version,
            primed: false,
        })
    }

    fn send_plain(&mut self, plaintext: &[u8], stop: &AtomicBool) -> Result<(), String> {
        if stop.load(Ordering::SeqCst) {
            return Err("Restore cancelled.".into());
        }
        let wire = encode_send_record(&self.keys, self.send_seq, plaintext);
        self.send_seq = self.send_seq.wrapping_add(1);
        write_all_until(
            &mut self.stream,
            &wire,
            stop,
            Instant::now() + Duration::from_secs(30),
        )
    }

    fn send_bytes(&mut self, bytes: &[u8], stop: &AtomicBool) -> Result<(), String> {
        if bytes.is_empty() {
            return self.send_plain(bytes, stop);
        }
        for chunk in bytes.chunks(BODY_CHUNK_SIZE) {
            self.send_plain(chunk, stop)?;
        }
        Ok(())
    }

    fn recv_plain(&mut self, stop: &AtomicBool) -> Result<Vec<u8>, String> {
        let wire = read_wire_record(
            &mut self.stream,
            stop,
            Instant::now() + Duration::from_secs(120),
        )
        .map_err(restore_text)?;
        let plain = match pairing_dt::decode_record(&self.keys, self.recv_seq, &wire) {
            Ok(plain) => plain,
            Err(_) => {
                let swapped = self.keys.swapped_receive_layout();
                let plain = pairing_dt::decode_record(&swapped, self.recv_seq, &wire)?;
                self.keys = swapped;
                plain
            }
        };
        self.recv_seq = self.recv_seq.wrapping_add(1);
        Ok(plain)
    }

    fn read_command(
        &mut self,
        data_channel: bool,
        stop: &AtomicBool,
    ) -> Result<(CommandHeader, Vec<u8>), String> {
        let header_bytes = if !self.primed {
            self.primed = true;
            let first = self.recv_plain(stop)?;
            if first.is_empty() {
                self.recv_plain(stop)?
            } else {
                first
            }
        } else {
            self.recv_plain(stop)?
        };
        self.finish_command(header_bytes, data_channel, stop)
    }

    fn finish_command(
        &mut self,
        header_bytes: Vec<u8>,
        data_channel: bool,
        stop: &AtomicBool,
    ) -> Result<(CommandHeader, Vec<u8>), String> {
        if header_bytes.len() != COMMAND_HEADER_SIZE {
            return Err("The PlayStation sent an unexpected Data Transfer command.".into());
        }
        let header = parse_command_header(&header_bytes)?;
        // The data channel streams its echo after our reply; the command channel's probe has no body.
        if header.cmd == CMD_ECHO && (data_channel || header.size == ECHO_PROBE_SIZE) {
            return Ok((header, Vec::new()));
        }
        if header.size > 8_000_000 {
            return Err("The PlayStation asked for a Data Transfer body that is too large.".into());
        }
        let mut body = Vec::new();
        while (body.len() as u64) < header.size {
            let chunk = self.recv_plain(stop)?;
            if body.len() + chunk.len() > header.size as usize {
                return Err("The PlayStation sent a Data Transfer body that was too long.".into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok((header, body))
    }

    fn respond(
        &mut self,
        cmd: u8,
        sub: u8,
        result: u32,
        body: &[u8],
        stop: &AtomicBool,
    ) -> Result<(), String> {
        let header = CommandHeader {
            cmd,
            sub,
            version: self.version,
            result,
            size: body.len() as u64,
        };
        self.send_plain(&pack_command_header(&header), stop)?;
        if !body.is_empty() {
            self.send_bytes(body, stop)?;
        }
        Ok(())
    }
}

fn restore_text(err: String) -> String {
    if err.contains("Pairing cancelled") || err.contains("Backup cancelled") {
        return "Restore cancelled.".into();
    }
    err.replace("pairing handshake", "Data Transfer connection")
        .replace("pairing connection", "Data Transfer connection")
}

/// Errors that cannot be fixed by waiting for the console to reconnect.
fn is_fatal_restore_error(message: &str) -> bool {
    message.contains("A velocity-engine worker could not derive the pairing keys")
        || message.contains("pairing job finished without session keys")
        || message.contains("pairing job keys were not valid")
        || message.contains("pairing API did not accept the pairing job")
        || message.contains("pairing API pairing reply was not valid")
        || message.contains("could not reach the pairing API")
        || message.contains("could not read the pairing job")
        || message.contains("could not get session keys yet")
        || message.contains("pairing job")
        || message.contains("key helper")
        || message.contains("session keys")
        || message.contains("Velocity API")
        || message.contains("pulls saves over IPv6")
}

fn fill_random(buf: &mut [u8]) {
    if File::open("/dev/urandom")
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

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let cleaned: String = hex.chars().filter(|ch| ch.is_ascii_hexdigit()).collect();
    if cleaned.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    for pair in cleaned.as_bytes().chunks(2) {
        let text = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(text, 16).ok()?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::dt_download::{EntryManifest, FileManifest, RootManifest, build_gfp5};

    #[test]
    fn single_save_keeps_the_console_schema_and_real_user_row() {
        let dir = std::env::temp_dir().join(format!("velocity-single-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("save")).unwrap();
        std::fs::write(dir.join("save/sdimg_SAVEDATASARC0000"), b"slot").unwrap();
        std::fs::write(dir.join("save/sdimg_sce_sdmemory"), b"memory!").unwrap();
        std::fs::write(dir.join("save/.DS_Store"), b"x").unwrap();
        let template = dir.join("template.db");
        let conn = Connection::open(&template).unwrap();
        conn.execute_batch(
            "CREATE TABLE user_info_tbl (user_id INTEGER NOT NULL, user_name TEXT, trophy_sync INTEGER NOT NULL, account_id INTEGER, login_id TEXT, online_id TEXT, avatar TEXT, npenv TEXT NOT NULL, online_user INTEGER NOT NULL, target_owner INTEGER NOT NULL, target_user_id INTEGER NOT NULL, uuid TEXT, savedata_auto_upload INTEGER NOT NULL, savedata_auto_sync INTEGER NOT NULL);
             CREATE TABLE users_savedata_tbl (user_id INTEGER NOT NULL, title_id TEXT NOT NULL, path_to_title_id TEXT NOT NULL, size INTEGER NOT NULL, bu_size INTEGER NOT NULL, format_type INTEGER NOT NULL, upload_setting INTEGER NOT NULL, already_exists INTEGER NOT NULL, last_modified_time INTEGER NOT NULL);
             CREATE TABLE dir_entry_info_tbl (id INTEGER NOT NULL, path TEXT NOT NULL, partition INTEGER NOT NULL, target_type INTEGER NOT NULL, target_subtype INTEGER NOT NULL, title_id TEXT, content_id TEXT, actual_size INTEGER NOT NULL, transfer_size INTEGER NOT NULL, required_size INTEGER NOT NULL, required_zone_size INTEGER NOT NULL, PRIMARY KEY(id));
             CREATE TABLE app_info_tbl (title_id TEXT NOT NULL, title_name TEXT NOT NULL);
             CREATE TABLE device_info_tbl (platform TEXT);
             CREATE VIEW app_names AS SELECT title_id FROM app_info_tbl;
             INSERT INTO device_info_tbl VALUES ('PS5');
             INSERT INTO user_info_tbl VALUES (459120451, 'Owner', 0, 1, 'l', 'o', 'a', 'np', 1, 0, 0, 'u', 1, 1);
             INSERT INTO user_info_tbl VALUES (459120454, 'Other', 0, 2, 'l', 'o', 'a', 'np', 1, 1, 0, 'u', 1, 1);
             INSERT INTO users_savedata_tbl VALUES (459120451, 'PPSA01547', 'PPSA01547', 99, 0, 1, 1, 1, 5);
             INSERT INTO users_savedata_tbl VALUES (459120454, 'PPSA01547', 'PPSA01547', 77, 0, 1, 0, 0, 6);
             INSERT INTO dir_entry_info_tbl VALUES (60, '/user/home/1b5d9f43/savedata_prospero/PPSA01547/', 1, 3, 0, '', '', 99, 99, 99, 0);
             INSERT INTO app_info_tbl VALUES ('PPSA01547', 'Game');",
        )
        .unwrap();
        drop(conn);

        let files = collect_save_files(&dir.join("save")).unwrap();
        assert_eq!(files.len(), 2);
        let loaded = load_single_save_catalogue(&files, "ppsa01547", "1B5D9F43", &template).unwrap();
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].id, OUTSIDE_ENTRY_ID);
        assert_eq!(loaded.entries[0].files.len(), 2);
        let header = &loaded.entries[0].files[0].header;
        let path_end = header[276..].iter().position(|byte| *byte == 0).unwrap();
        assert_eq!(
            std::str::from_utf8(&header[276..276 + path_end]).unwrap(),
            "/user/home/1b5d9f43/savedata_prospero/PPSA01547/sdimg_SAVEDATASARC0000"
        );

        let out = dir.join("out.db");
        std::fs::write(&out, &loaded.metadata).unwrap();
        let conn = Connection::open(&out).unwrap();
        let users: Vec<(i64, i64)> = conn
            .prepare("SELECT user_id, target_owner FROM user_info_tbl")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(users, vec![(459120451, 1)]);
        let saved: (i64, String, i64, i64) = conn
            .query_row(
                "SELECT user_id, title_id, size, already_exists FROM users_savedata_tbl",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(saved, (459120451, "PPSA01547".into(), 11, 0));
        let entry: (i64, String, i64) = conn
            .query_row("SELECT id, path, actual_size FROM dir_entry_info_tbl", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(
            entry,
            (0x10000, "/user/home/1b5d9f43/savedata_prospero/PPSA01547/".into(), 11)
        );
        let apps: i64 = conn.query_row("SELECT COUNT(*) FROM app_info_tbl", [], |row| row.get(0)).unwrap();
        assert_eq!(apps, 0);
        let device: String = conn.query_row("SELECT platform FROM device_info_tbl", [], |row| row.get(0)).unwrap();
        assert_eq!(device, "PS5");
        let views: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'view'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(views, 1);
        let temps: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'velocity_%'", [], |row| row.get(0))
            .unwrap();
        assert_eq!(temps, 0);
        drop(conn);

        let Err(missing) = load_single_save_catalogue(&files, "PPSA01547", "1b5d9f49", &template) else {
            panic!("a user missing from the catalogue must be refused");
        };
        assert!(missing.contains("not on this PlayStation"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct Counts(Vec<usize>);

    impl UploadProgress for Counts {
        fn phase(&mut self, _: &str) {}
        fn entry(&mut self, _: u32, completed: usize, _: usize) {
            self.0.push(completed);
        }
    }

    #[test]
    fn disconnect_without_saves_is_not_success() {
        let mut state = UploadState::default();
        state.observe(UploadNote::Finished, 3, &mut Counts::default());
        assert!(state.result(3, "pc").is_err());
    }

    #[test]
    fn only_unique_completed_writes_count() {
        let mut state = UploadState::default();
        let mut counts = Counts::default();
        for id in [9, 9, 2] {
            state.observe(UploadNote::Sending(id), 3, &mut counts);
            state.observe(UploadNote::Sent(id), 3, &mut counts);
        }
        state.observe(UploadNote::Finished, 3, &mut counts);
        assert_eq!(counts.0, vec![0, 1, 1, 1, 1, 2]);
        assert!(state.result(3, "pc").unwrap().contains("2 of 3"));
    }

    #[test]
    fn interrupted_entry_after_a_complete_one_is_not_success() {
        let mut state = UploadState::default();
        for note in [UploadNote::Sending(1), UploadNote::Sent(1),
                     UploadNote::Sending(2), UploadNote::Finished] {
            state.observe(note, 2, &mut Counts::default());
        }
        assert!(state.result(2, "pc").is_err());
    }

    #[test]
    fn failure_survives_disconnect_and_late_phase() {
        let mut state = UploadState::default();
        for note in [UploadNote::Failed("first".into()), UploadNote::Finished,
                     UploadNote::Phase("waiting".into()), UploadNote::Failed("second".into())] {
            state.observe(note, 1, &mut Counts::default());
        }
        assert_eq!(state.result(1, "pc").unwrap_err(), "first");
    }

    #[test]
    fn plans_catalogue_then_entry_then_disconnect() {
        let header = |cmd| CommandHeader { cmd, sub: 1, version: 0x3e, result: 0, size: 8 };
        let transfer = |kind: u32, id: u32| {
            let mut body = kind.to_le_bytes().to_vec();
            body.extend_from_slice(&id.to_le_bytes());
            body
        };
        assert_eq!(data_step(&header(CMD_TRANSFER), &transfer(1, 1)), Step::Metadata);
        assert_eq!(data_step(&header(CMD_TRANSFER), &transfer(2, 7)), Step::Entry(7));
        assert_eq!(data_step(&header(CMD_ECHO), &[]), Step::StreamEcho);
        assert_eq!(data_step(&header(CMD_SETTING), &[]), Step::Setting);
        assert_eq!(data_step(&header(CMD_USER_VALUE), &[]), Step::UserValue);
        assert_eq!(data_step(&header(CMD_DONE), &[]), empty_reply(After::Close));
        assert_eq!(command_step(&header(CMD_POWER), &[]), Step::ConsoleInfo { wait_first: true });
        assert_eq!(command_step(&header(CMD_SESSION), &[]), Step::SessionWindow);
        assert_eq!(command_step(&header(CMD_DISCONNECT), &[]), Step::Finish);
        assert_eq!(
            command_step(&header(CMD_ECHO), b"ping"),
            Step::Reply { result: 0, body: b"ping".to_vec(), then: After::Close }
        );
        assert!(matches!(
            command_step(&header(0x99), &[]),
            Step::Reply { result: RESULT_UNSUPPORTED, .. }
        ));
    }

    fn power_request(hardware: u32) -> Vec<u8> {
        let mut request = vec![0u8; POWER_REQUEST_SIZE];
        request[44..48].copy_from_slice(&hardware.to_le_bytes());
        request[48..52].copy_from_slice(&0x1234u32.to_le_bytes());
        request[56..73].copy_from_slice(b"np-environment-17");
        request[76..80].copy_from_slice(&0xaaaa_0001u32.to_le_bytes());
        request[84..88].copy_from_slice(&0xbbbb_0002u32.to_le_bytes());
        request
    }

    #[test]
    fn console_info_points_ipv4_consoles_at_the_mapped_address() {
        let host = [1, 2, 3, 4, 5, 6];
        let mapped = pairing::mapped_address_bytes(Ipv4Addr::new(192, 168, 50, 10));
        let info = console_info(&host, &mapped, None, &power_request(1)).unwrap();
        assert_eq!(info.len(), CONSOLE_INFO_SIZE);
        assert_eq!(&info[..7], &[1, 2, 3, 4, 5, 6, 1]);
        assert_eq!(read_u32(&info, 8), Some(1));
        assert_eq!(read_u32(&info, 12), Some(0x1234));
        assert_eq!(&info[16..20], &[1, 0, 1, 0]);
        assert_eq!(&info[20..32], b"np-environme");
        assert_eq!(read_u32(&info, 32), Some(0xaaaa_0001));
        assert_eq!(&info[36..37], b"7");
        assert_eq!(read_u32(&info, 40), Some(1));
        assert_eq!(read_u32(&info, 44), Some(0xbbbb_0002));
        assert_eq!(&info[48..64], &mapped);
    }

    #[test]
    fn console_info_points_hardware_3_at_ipv6_link_local() {
        let host = [1, 2, 3, 4, 5, 6];
        let mapped = [0u8; 16];
        assert!(console_info(&host, &mapped, None, &power_request(3)).unwrap_err().contains("IPv6"));
        let link = "fe80::1c2:3ff:fe04:506".parse::<Ipv6Addr>().unwrap().octets();
        let info = console_info(&host, &mapped, Some(link), &power_request(3)).unwrap();
        assert_eq!(&info[16..20], &[0, 0, 1, 0]);
        assert_eq!(read_u32(&info, 40), Some(0xaaaa_0001));
        assert_eq!(read_u32(&info, 48), Some(1));
        assert_eq!(read_u32(&info, 52), Some(0xbbbb_0002));
        assert_eq!(&info[56..72], &link);
        assert!(console_info(&host, &mapped, Some(link), &[0u8; 10]).is_err());
    }

    #[test]
    fn answers_setting_and_user_lookups() {
        let mut setting = SETTING_ENABLED_KEY.to_le_bytes().to_vec();
        setting.extend_from_slice(&[2, 0, 0, 0]);
        setting.extend_from_slice(&4u64.to_le_bytes());
        let (descriptor, value) = setting_reply(&setting).unwrap();
        assert_eq!(read_u32(&descriptor, 0), Some(SETTING_MAGIC));
        assert_eq!(read_u32(&descriptor, 4), Some(SETTING_ENABLED_KEY));
        assert_eq!(read_u64(&descriptor, 8), Some(2));
        assert_eq!(read_u64(&descriptor, 16), Some(4));
        assert_eq!(value, 1u32.to_le_bytes());
        setting[..4].copy_from_slice(&7u32.to_le_bytes());
        assert_eq!(setting_reply(&setting).unwrap().1, vec![0u8; 4]);

        let mut lookup = 459_120_451u32.to_le_bytes().to_vec();
        lookup.extend_from_slice(&USER_LOGIN_KEY.to_le_bytes());
        lookup.extend_from_slice(&1u32.to_le_bytes());
        lookup.extend_from_slice(&[0xee; 4]);
        lookup.extend_from_slice(&12u64.to_le_bytes());
        let logins = HashMap::from([(459_120_451u32, "me@example".to_string())]);
        let (descriptor, value) = user_value_reply(&lookup, &logins).unwrap();
        assert_eq!(descriptor.len(), 24);
        assert_eq!(read_u32(&descriptor, 0), Some(USER_VALUE_MAGIC));
        assert_eq!(&descriptor[4..16], &lookup[..12]);
        assert_eq!(read_u64(&descriptor, 16), Some(12));
        assert_eq!(value, b"me@example\0\0");
        assert_eq!(user_value_reply(&lookup, &HashMap::new()).unwrap().1, vec![0u8; 12]);
    }

    #[test]
    fn normalizes_ps5_save_slot_names_for_upload() {
        assert_eq!(
            console_save_name("SAVEDATASARC0000-decrypted-encrypted.bin-encrypted (1).bin", true),
            "sdimg_SAVEDATASARC0000"
        );
        assert_eq!(
            console_save_name("sdimg_SAVEDATASARC0000", true),
            "sdimg_SAVEDATASARC0000"
        );
        assert_eq!(
            console_save_name("sdimg_sce_sdmemory", true),
            "sdimg_sce_sdmemory"
        );
        assert_eq!(
            console_save_name("sdimg_SAVEDATASARC0000-resigned.bin", true),
            "sdimg_SAVEDATASARC0000"
        );
        assert_eq!(
            console_save_name("sdimg_SAVEDATASARC0000_encrypted (1)", true),
            "sdimg_SAVEDATASARC0000"
        );
        assert_eq!(
            console_save_name("SAVEDATASARC0000.bin", false),
            "SAVEDATASARC0000.bin"
        );
    }

    #[test]
    fn early_disconnect_keeps_the_session_waiting() {
        let mut state = UploadState::default();
        state.observe(UploadNote::Finished, 1, &mut Counts::default());
        assert!(!state.finished);
        state.observe(UploadNote::Sending(1), 1, &mut Counts::default());
        state.observe(UploadNote::Sent(1), 1, &mut Counts::default());
        state.observe(UploadNote::Finished, 1, &mut Counts::default());
        assert!(state.result(1, "pc").is_ok());
    }

    #[test]
    fn loads_a_backup_catalogue() {
        let dir = std::env::temp_dir().join(format!("velocity-upload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let entry = dir.join("7");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("file.bin"), b"SAVE").unwrap();
        let conn = Connection::open(dir.join("metadata.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE dir_entry_info_tbl (id INTEGER NOT NULL, path TEXT NOT NULL, partition INTEGER NOT NULL, target_type INTEGER NOT NULL, target_subtype INTEGER NOT NULL, title_id TEXT, content_id TEXT, actual_size INTEGER NOT NULL, transfer_size INTEGER NOT NULL, required_size INTEGER NOT NULL, required_zone_size INTEGER NOT NULL, PRIMARY KEY(id));
             CREATE TABLE app_info_tbl (title_id TEXT NOT NULL, title_name TEXT NOT NULL);
             INSERT INTO dir_entry_info_tbl VALUES (2, '/user/app/PPSA01547/', 1, 1, 0, 'PPSA01547', '', 10, 10, 10, 0);
             INSERT INTO dir_entry_info_tbl VALUES (7, '/user/home/1b5d9f43/savedata_prospero/PPSA01547/', 1, 3, 0, '', '', 4, 4, 4, 0);
             INSERT INTO dir_entry_info_tbl VALUES (9, '/user/home/1b5d9f43/savedata_prospero/PPSA00001/', 1, 3, 0, '', '', 4, 4, 4, 0);
             INSERT INTO app_info_tbl VALUES ('PPSA01547', 'Game');",
        )
        .unwrap();
        drop(conn);
        let header = build_gfp5(7, 4, "saves/file.bin", false).unwrap();
        let final_header = build_gfp5(7, 0, "", true).unwrap();
        let manifest = EntryManifest {
            entry_id: 7,
            files: vec![FileManifest {
                path: "saves/file.bin".into(),
                size: 4,
                sha256: "abc".into(),
                gfp5_header_hex: hex_encode(&header),
            }],
            final_header_hex: hex_encode(&final_header),
        };
        std::fs::write(
            entry.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let root = RootManifest {
            console_id: "ps5".into(),
            address: "127.0.0.1".into(),
            created_at: "now".into(),
            entry_ids: vec![7],
            entries: vec![manifest],
        };
        std::fs::write(dir.join("manifest.json"), serde_json::to_vec(&root).unwrap()).unwrap();
        let loaded = load_catalogue(&dir, &[7]).expect("catalogue");
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].files[0].size, 4);
        let out = dir.join("out.db");
        std::fs::write(&out, &loaded.metadata).unwrap();
        let conn = Connection::open(&out).unwrap();
        let ids: Vec<i64> = conn
            .prepare("SELECT id FROM dir_entry_info_tbl ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(ids, vec![7], "apps and saves missing from the backup must not be offered");
        let apps: i64 = conn.query_row("SELECT COUNT(*) FROM app_info_tbl", [], |row| row.get(0)).unwrap();
        assert_eq!(apps, 0);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hex_encode(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

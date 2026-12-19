//! Velocity-owned Data Transfer upload (restore).
//!
//! Download connects out to the console. Restore is the other direction: the
//! stock PlayStation opens Data Transfer and pulls a backup this computer is
//! serving. Public stages are `0x91` approval, `0xA0` prepare, `0x92` echo,
//! `0xB2` type 1 catalogue, `0xB2` type 2 save entries as GFP5, and `0x94`
//! disconnect. This is clean-room Velocity code.

use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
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
const CMD_DISCONNECT: u8 = 0x94;
const CMD_PREPARE: u8 = 0xa0;
const CMD_ADDRESS: u8 = 0xb0;
const CMD_TRANSFER: u8 = 0xb2;

pub struct UploadSockets {
    pub discovery: UdpSocket,
    pub command: TcpListener,
    pub data: TcpListener,
}

pub struct UploadTarget {
    pub ps5_ip: Ipv4Addr,
    pub bind_ip: Ipv4Addr,
    pub host_id: String,
    pub firmware: String,
    pub backup_dir: PathBuf,
    pub host_name: String,
    pub selected_entry_ids: Vec<u32>,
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
}

enum Follow {
    None,
    Metadata,
    Entry(u32),
    Finish,
}

struct PlannedReply {
    body: Vec<u8>,
    follow: Follow,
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
            return Err("The session closed during a save upload. Check the PS5 before retrying.".into());
        }
        if self.sent.is_empty() {
            return Err("The session closed before any saves were sent. Check Data Transfer on the PS5.".into());
        }
        Ok(format!("Sent {} of {total} saves. Confirm the result on the PS5.", self.sent.len()))
    }
}

pub fn bind_upload_ports() -> Result<UploadSockets, CoreError> {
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
    Ok(UploadSockets {
        discovery,
        command,
        data,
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
    let catalogue = Arc::new(load_catalogue(&target.backup_dir, &target.selected_entry_ids)?);
    let total = catalogue.entries.len();
    progress.phase("Open Data Transfer on the PS5 and select Velocity. Keep this window open.");
    let _ = sockets.command.set_nonblocking(true);
    let _ = sockets.data.set_nonblocking(true);
    let keys = Arc::new(Mutex::new(key_source));
    let (tx, rx) = std::sync::mpsc::channel();
    let version = protocol_version_for_firmware(Some(target.firmware.as_str()));
    let address = pairing::mapped_address_bytes(target.bind_ip);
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
        accept_one(
            &sockets.command,
            false,
            &target,
            Arc::clone(&keys),
            Arc::clone(&catalogue),
            Arc::clone(&stop),
            version,
            address,
            tx.clone(),
        );
        accept_one(
            &sockets.data,
            true,
            &target,
            Arc::clone(&keys),
            Arc::clone(&catalogue),
            Arc::clone(&stop),
            version,
            address,
            tx.clone(),
        );
        thread::sleep(Duration::from_millis(40));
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
    address: [u8; 16],
    tx: std::sync::mpsc::Sender<UploadNote>,
) {
    let (stream, from) = match listener.accept() {
        Ok(pair) => pair,
        Err(_) => return,
    };
    if from.ip() != std::net::IpAddr::V4(target.ps5_ip) {
        return;
    }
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
            address,
            tx.clone(),
        );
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
    address: [u8; 16],
    tx: std::sync::mpsc::Sender<UploadNote>,
) -> Result<(), String> {
    let mut channel = SourceChannel::accept(stream, &keys, version, &stop)?;
    let _ = tx.send(UploadNote::Phase(
        "Connected. Sending the backup when the PlayStation asks.".into(),
    ));
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("Restore cancelled.".into());
        }
        let (header, body) = channel.read_command(&stop)?;
        let planned = plan_reply(header.cmd, &body, data_channel, &address);
        match planned.follow {
            Follow::None => {
                channel.respond(header.cmd, header.sub, 0, &planned.body, &stop)?;
            }
            Follow::Metadata => {
                let _ = tx.send(UploadNote::Phase("Sending the save catalogue.".into()));
                channel.respond(header.cmd, header.sub, 0, &catalogue.metadata, &stop)?;
            }
            Follow::Entry(entry_id) => {
                let Some(entry) = catalogue.entries.iter().find(|entry| entry.id == entry_id) else {
                    let _ = tx.send(UploadNote::Failed(format!(
                        "Save {entry_id} is absent from this backup. Choose a backup containing that save."
                    )));
                    return Ok(());
                };
                let _ = tx.send(UploadNote::Sending(entry_id));
                let result = channel
                    .respond(header.cmd, header.sub, 0, &[], &stop)
                    .and_then(|_| send_entry(&mut channel, entry, &stop));
                if let Err(err) = result {
                    let _ = tx.send(UploadNote::Failed(format!(
                        "Could not send save {entry_id}. {err}"
                    )));
                    return Ok(());
                }
                let _ = tx.send(UploadNote::Sent(entry_id));
            }
            Follow::Finish => {
                channel.respond(header.cmd, header.sub, 0, &[], &stop)?;
                let _ = tx.send(UploadNote::Finished);
                return Ok(());
            }
        }
    }
}

fn plan_reply(
    cmd: u8,
    body: &[u8],
    data_channel: bool,
    address: &[u8; 16],
) -> PlannedReply {
    if cmd == CMD_DISCONNECT {
        return PlannedReply {
            body: Vec::new(),
            follow: Follow::Finish,
        };
    }
    if cmd == CMD_ECHO {
        return PlannedReply {
            body: Vec::new(),
            follow: Follow::None,
        };
    }
    if cmd == CMD_ADDRESS {
        return PlannedReply {
            body: address.to_vec(),
            follow: Follow::None,
        };
    }
    if cmd == CMD_TRANSFER && data_channel {
        let kind = body.get(..4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
        let id = body.get(4..8).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
        if kind == Some(1) {
            return PlannedReply {
                body: Vec::new(),
                follow: Follow::Metadata,
            };
        }
        if kind == Some(2) {
            if let Some(entry_id) = id {
                return PlannedReply {
                    body: Vec::new(),
                    follow: Follow::Entry(entry_id),
                };
            }
        }
    }
    let _ = (cmd, CMD_POWER, CMD_PREPARE);
    PlannedReply {
        body: if cmd == CMD_POWER { vec![0u8; 72] } else { Vec::new() },
        follow: Follow::None,
    }
}

fn send_entry(channel: &mut SourceChannel, entry: &UploadEntry, stop: &AtomicBool) -> Result<(), String> {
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
        }
    }
    channel.send_bytes(&entry.final_header, stop)?;
    Ok(())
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
    let manifest_entry_count = root.entry_ids.len();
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
    let keep_ids = entries.iter().map(|entry| entry.id).collect::<Vec<_>>();
    if keep_ids.len() != manifest_entry_count {
        let temp = std::env::temp_dir().join(format!(
            "velocity-upload-catalog-{}-{}.db",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        std::fs::copy(&metadata_path, &temp).map_err(|err| err.to_string())?;
        let keep = keep_ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let filtered = (|| -> Result<Vec<u8>, String> {
            let conn = Connection::open(&temp).map_err(|err| err.to_string())?;
            conn.execute(
                &format!("DELETE FROM dir_entry_info_tbl WHERE target_type = 3 AND id NOT IN ({keep})"),
                [],
            )
            .map_err(|err| err.to_string())?;
            drop(conn);
            std::fs::read(&temp).map_err(|err| err.to_string())
        })();
        let _ = std::fs::remove_file(&temp);
        metadata = filtered?;
    }
    Ok(UploadCatalogue { metadata, entries })
}

struct SourceChannel {
    stream: TcpStream,
    keys: SessionKeys,
    send_seq: u64,
    recv_seq: u64,
    version: u16,
    primed: bool,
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
        self.stream
            .write_all(&wire)
            .map_err(|err| format!("Velocity could not send a Data Transfer record. {err}"))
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
        let plain = pairing_dt::decode_record(&self.keys, self.recv_seq, &wire).or_else(|_| {
            let swapped = self.keys.swapped_receive_layout();
            pairing_dt::decode_record(&swapped, self.recv_seq, &wire)
        })?;
        self.recv_seq = self.recv_seq.wrapping_add(1);
        Ok(plain)
    }

    fn read_command(&mut self, stop: &AtomicBool) -> Result<(CommandHeader, Vec<u8>), String> {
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
        self.finish_command(header_bytes, stop)
    }

    fn finish_command(
        &mut self,
        header_bytes: Vec<u8>,
        stop: &AtomicBool,
    ) -> Result<(CommandHeader, Vec<u8>), String> {
        if header_bytes.len() != COMMAND_HEADER_SIZE {
            return Err("The PlayStation sent an unexpected Data Transfer command.".into());
        }
        let header = parse_command_header(&header_bytes)?;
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
        let address = [0u8; 16];
        let meta = plan_reply(CMD_TRANSFER, &{
            let mut body = [0u8; 8];
            body[..4].copy_from_slice(&1u32.to_le_bytes());
            body[4..].copy_from_slice(&1u32.to_le_bytes());
            body
        }, true, &address);
        assert!(matches!(meta.follow, Follow::Metadata));
        let entry = plan_reply(CMD_TRANSFER, &{
            let mut body = [0u8; 8];
            body[..4].copy_from_slice(&2u32.to_le_bytes());
            body[4..].copy_from_slice(&7u32.to_le_bytes());
            body
        }, true, &address);
        assert!(matches!(entry.follow, Follow::Entry(7)));
        let bye = plan_reply(CMD_DISCONNECT, &[], false, &address);
        assert!(matches!(bye.follow, Follow::Finish));
        let echo = plan_reply(CMD_ECHO, &4_000_000u64.to_le_bytes(), true, &address);
        assert!(matches!(echo.follow, Follow::None));
        assert!(echo.body.is_empty());
    }

    #[test]
    fn loads_a_backup_catalogue() {
        let dir = std::env::temp_dir().join(format!("velocity-upload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let entry = dir.join("7");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("file.bin"), b"SAVE").unwrap();
        std::fs::write(dir.join("metadata.db"), b"catalogue").unwrap();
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
        assert_eq!(loaded.metadata, b"catalogue");
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].files[0].size, 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hex_encode(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

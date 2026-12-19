//! Velocity-owned Data Transfer download.
//!
//! Public stage sequence: `0x91` approval, `0xA0` prepare, `0xB2` metadata,
//! then the saves the user chose, GFP5 receive, `0x94` disconnect. The command
//! channel stays open between selections. Clean-room Velocity code.

use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::activity;
use super::db;
use super::dt_session::{
    COMMAND_PORT, DATA_PORT, DtChannel, firmware_body_value, protocol_version_for_firmware,
};
use super::library;
use super::pairing_dt::{KeySource, POWER_BODY_SIZE, PREFIX_SIZE};
use super::paths;
use super::playstation;
use super::sfo;

pub const CMD_POWER: u8 = 0x91;
pub const CMD_PREPARE: u8 = 0xa0;
pub const CMD_TRANSFER: u8 = 0xb2;
pub const CMD_DISCONNECT: u8 = 0x94;

const RESULT_BUSY: u32 = 0x23;
const RESULT_POWER_WAIT: u32 = 33;
const PREPARE_VALUE: u64 = 11;
const PREPARE_DEADLINE: Duration = Duration::from_secs(120);
const POWER_DEADLINE: Duration = Duration::from_secs(120);
const COMMAND_CONNECT_WAIT: Duration = Duration::from_secs(60);
const DATA_CONNECT_WAIT: Duration = Duration::from_secs(120);

/// GFP5 magic as little-endian `GFP5`.
pub const GFP5_MAGIC: u32 = 0x3550_4647;
pub const GFP5_HEADER_SIZE: usize = 1304;

#[derive(Debug, Clone)]
pub struct DownloadTarget {
    pub address: String,
    pub host_id: Option<String>,
    pub firmware: Option<String>,
    pub approval_prefix_hex: String,
    /// Hardware id to try first. A saved profile replaces the default of 3.
    pub hardware_id: u32,
    /// Client variant that this console accepted before, when one is saved.
    pub saved_variant: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileManifest {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub gfp5_header_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryManifest {
    pub entry_id: u32,
    pub files: Vec<FileManifest>,
    pub final_header_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootManifest {
    pub console_id: String,
    pub address: String,
    pub created_at: String,
    pub entry_ids: Vec<u32>,
    pub entries: Vec<EntryManifest>,
}

#[derive(Debug, Clone)]
pub struct Gfp5Header {
    pub file_id: u32,
    pub size: u64,
    pub is_final: bool,
    pub path: String,
    pub raw: Vec<u8>,
}

pub fn parse_gfp5(raw: &[u8]) -> Result<Gfp5Header, String> {
    if raw.len() != GFP5_HEADER_SIZE {
        return Err("A GFP5 header was the wrong length.".into());
    }
    let magic = u32::from_le_bytes(raw[0..4].try_into().unwrap());
    if magic != GFP5_MAGIC {
        return Err("A GFP5 header had the wrong magic.".into());
    }
    let file_id = u32::from_le_bytes(raw[4..8].try_into().unwrap());
    let size = u64::from_le_bytes(raw[0xf0..0xf8].try_into().unwrap());
    let is_final = raw[274] != 0;
    let path_bytes = &raw[276..1300];
    let end = path_bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(path_bytes.len());
    let path = String::from_utf8_lossy(&path_bytes[..end]).into_owned();
    Ok(Gfp5Header {
        file_id,
        size,
        is_final,
        path,
        raw: raw.to_vec(),
    })
}

pub fn build_gfp5(file_id: u32, size: u64, path: &str, is_final: bool) -> Result<Vec<u8>, String> {
    let path_bytes = path.as_bytes();
    if path_bytes.len() > 1024 {
        return Err("A GFP5 path was too long.".into());
    }
    let mut out = vec![0u8; GFP5_HEADER_SIZE];
    out[0..4].copy_from_slice(&GFP5_MAGIC.to_le_bytes());
    out[4..8].copy_from_slice(&file_id.to_le_bytes());
    out[0x20..0x28].copy_from_slice(&size.to_le_bytes());
    out[0xf0..0xf8].copy_from_slice(&size.to_le_bytes());
    out[0x110..0x112].copy_from_slice(&0x8180u16.to_le_bytes());
    if is_final {
        out[274] = 1;
    }
    out[276..276 + path_bytes.len()].copy_from_slice(path_bytes);
    Ok(out)
}

/// Observed public Data Transfer client fields in the 88-byte `0x91` body.
/// These are interop constants from documented client captures, rewritten as
/// Velocity field names. They are not a copied binary template.
const POWER_BODY_TYPE: u32 = 0x012c;
const POWER_BODY_VARIANT: u32 = 0x0282;
const POWER_BODY_VARIANT_1422: u32 = 0x0284;
const POWER_BODY_FLAG_A: u32 = 0x0001;
const POWER_BODY_NP_TAG: u32 = 0x706e;
const POWER_BODY_FLAG_B: u32 = 0x0001;

/// Build an 88-byte approval body from the stored pairing prefix and console facts.
///
/// Layout Velocity fills: prefix at 0..32, host id at 32..38, type at 40..44,
/// hardware at 44..48, variant at 48..52, flags at 52..56 and 80..84, np tag at
/// 56..60, firmware at 76..80 and 84..88.
pub fn build_power_request_body(
    firmware: u32,
    hardware: u32,
    host_id_hex: Option<&str>,
    prefix: &[u8; PREFIX_SIZE],
) -> [u8; POWER_BODY_SIZE] {
    build_power_request_body_with_variant(
        firmware,
        hardware,
        preferred_power_variant(firmware),
        host_id_hex,
        prefix,
    )
}

fn build_power_request_body_with_variant(
    firmware: u32,
    hardware: u32,
    variant: u32,
    host_id_hex: Option<&str>,
    prefix: &[u8; PREFIX_SIZE],
) -> [u8; POWER_BODY_SIZE] {
    let mut body = [0u8; POWER_BODY_SIZE];
    body[..PREFIX_SIZE].copy_from_slice(prefix);
    if let Some(host) = host_id_hex {
        if let Some(bytes) = hex_decode_exact(host, 6) {
            body[32..38].copy_from_slice(&bytes);
        }
    }
    body[40..44].copy_from_slice(&POWER_BODY_TYPE.to_le_bytes());
    body[44..48].copy_from_slice(&hardware.to_le_bytes());
    body[48..52].copy_from_slice(&variant.to_le_bytes());
    body[52..56].copy_from_slice(&POWER_BODY_FLAG_A.to_le_bytes());
    body[56..60].copy_from_slice(&POWER_BODY_NP_TAG.to_le_bytes());
    body[76..80].copy_from_slice(&firmware.to_le_bytes());
    body[80..84].copy_from_slice(&POWER_BODY_FLAG_B.to_le_bytes());
    body[84..88].copy_from_slice(&firmware.to_le_bytes());
    body
}

fn preferred_power_variant(firmware: u32) -> u32 {
    if (firmware >> 16) == 0x1422 {
        POWER_BODY_VARIANT_1422
    } else {
        POWER_BODY_VARIANT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ApprovalTry {
    hardware: u32,
    variant: u32,
    include_host: bool,
    firmware: u32,
}

fn push_unique(out: &mut Vec<ApprovalTry>, candidate: ApprovalTry) {
    if !out.contains(&candidate) {
        out.push(candidate);
    }
}

/// Approval bodies to try, saved profile first, then other hardware ids,
/// client variants, a missing host id, and a cleared firmware field.
fn approval_tries(preferred_hardware: u32, saved_variant: Option<u32>, firmware: u32) -> Vec<ApprovalTry> {
    let mut out = Vec::new();
    let preferred_variant = preferred_power_variant(firmware);
    if let Some(variant) = saved_variant {
        push_unique(
            &mut out,
            ApprovalTry {
                hardware: preferred_hardware,
                variant,
                include_host: true,
                firmware,
            },
        );
    }
    let mut hardwares = vec![preferred_hardware];
    for value in [1u32, 2, 3, 0, 4] {
        if !hardwares.contains(&value) {
            hardwares.push(value);
        }
    }
    let mut variants = vec![preferred_variant, POWER_BODY_VARIANT, POWER_BODY_VARIANT_1422, 0x0280];
    variants.dedup();
    for hardware in hardwares {
        for variant in &variants {
            push_unique(
                &mut out,
                ApprovalTry {
                    hardware,
                    variant: *variant,
                    include_host: true,
                    firmware,
                },
            );
        }
    }
    for hardware in [preferred_hardware, 1, 2, 3] {
        for variant in [preferred_variant, POWER_BODY_VARIANT, POWER_BODY_VARIANT_1422] {
            push_unique(
                &mut out,
                ApprovalTry {
                    hardware,
                    variant,
                    include_host: false,
                    firmware: 0,
                },
            );
        }
    }
    out
}

fn approval_reject_message(result: u32) -> String {
    let _ = result;
    "The PlayStation rejected the backup approval, is your PS5 up to date?".into()
}

pub fn prefix_from_hex(hex: &str) -> Result<[u8; PREFIX_SIZE], String> {
    let bytes = hex_decode_exact(hex, PREFIX_SIZE)
        .ok_or_else(|| "The saved pairing prefix was not valid.".to_string())?;
    let mut prefix = [0u8; PREFIX_SIZE];
    prefix.copy_from_slice(&bytes);
    Ok(prefix)
}

fn hex_decode_exact(hex: &str, len: usize) -> Option<Vec<u8>> {
    let cleaned: String = hex.chars().filter(|ch| ch.is_ascii_hexdigit()).collect();
    if cleaned.len() != len * 2 {
        return None;
    }
    let mut out = Vec::with_capacity(len);
    for pair in cleaned.as_bytes().chunks(2) {
        let text = std::str::from_utf8(pair).ok()?;
        out.push(u8::from_str_radix(text, 16).ok()?);
    }
    Some(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex_encode(&digest)
}

/// One save the console listed in its catalogue.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveChoice {
    pub id: u32,
    pub title: String,
    pub title_id: Option<String>,
    pub title_name: Option<String>,
    pub owner: String,
    pub size: u64,
    pub downloaded: bool,
}

/// Live copy progress for the save that is arriving now.
#[derive(Debug, Clone)]
pub struct TransferProgress {
    pub file_name: String,
    pub bytes_received: u64,
    pub bytes_total: Option<u64>,
}

/// What the user wants to do with the open download session.
#[derive(Debug, Clone)]
pub enum DownloadPick {
    /// Copy these catalogue ids. Already-copied ids are skipped.
    Entries(Vec<u32>),
    /// Leave the session. The console is disconnected.
    Close,
}

pub trait DownloadProgress: Send {
    fn phase(&mut self, message: &str);
    fn entry(&mut self, entry_id: u32, index: usize, total: usize);
    fn transfer(&mut self, _update: &TransferProgress) {}
    fn approved(&mut self, _hardware_id: u32, _variant: u32) {}
    /// Block until the user is standing at the console.
    fn confirm_ready(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// The console is waiting for the power button. `window` is the time left.
    fn begin_power_window(&mut self, _window: Duration) {}
    fn end_power_window(&mut self) {}
    /// The console is building the list of saves the user can copy.
    fn begin_prepare(&mut self) {}
    /// Block until the user picks saves or closes the session.
    fn choose(&mut self, _choices: &[SaveChoice]) -> Result<DownloadPick, String> {
        Ok(DownloadPick::Close)
    }
}

/// Run backup-all into `output_dir`. Returns the root manifest.
pub fn download_all(
    target: &DownloadTarget,
    console_id: &str,
    output_dir: &Path,
    key_source: &dyn KeySource,
    stop: &AtomicBool,
    progress: &mut dyn DownloadProgress,
    db_path: Option<&Path>,
) -> Result<RootManifest, String> {
    fs::create_dir_all(output_dir).map_err(|err| err.to_string())?;
    let prefix = prefix_from_hex(&target.approval_prefix_hex)?;
    let version = protocol_version_for_firmware(target.firmware.as_deref());
    let firmware = firmware_body_value(target.firmware.as_deref());
    let ip: std::net::Ipv4Addr = target
        .address
        .parse()
        .map_err(|_| "The PlayStation address is not valid.".to_string())?;

    progress.phase("Waking the PlayStation for Data Transfer");
    let _launch = playstation::launch_data_transfer(ip).map_err(|err| err.to_string())?;
    // Public DT clients always use 1004/1005. SRCH can advertise a different
    // host-request-port that is not the Data Transfer command listener.
    let command_addr = SocketAddr::from((ip, COMMAND_PORT));
    let data_addr = SocketAddr::from((ip, DATA_PORT));

    progress.phase("Connecting to the PlayStation");
    let mut command =
        DtChannel::connect_with_retry(command_addr, key_source, version, stop, COMMAND_CONNECT_WAIT)?;
    progress.confirm_ready()?;
    progress.phase("Asking the PS5 to allow the download.");
    let mut approved = false;
    let mut last_reject = None;
    'approval: for candidate in approval_tries(target.hardware_id, target.saved_variant, firmware) {
        if stop.load(Ordering::SeqCst) {
            return Err("Backup cancelled.".into());
        }
        let host = if candidate.include_host {
            target.host_id.as_deref()
        } else {
            None
        };
        let power_body = build_power_request_body_with_variant(
            candidate.firmware,
            candidate.hardware,
            candidate.variant,
            host,
            &prefix,
        );
        let sub = command.request(CMD_POWER, &power_body, stop)?;
        let power_deadline = Instant::now() + POWER_DEADLINE;
        let mut window_open = false;
        loop {
            if stop.load(Ordering::SeqCst) {
                progress.end_power_window();
                return Err("Backup cancelled.".into());
            }
            let reply = command.response(CMD_POWER, sub, stop)?;
            if reply.result == 0 {
                progress.end_power_window();
                progress.approved(candidate.hardware, candidate.variant);
                approved = true;
                break 'approval;
            }
            if reply.result == RESULT_POWER_WAIT {
                if Instant::now() >= power_deadline {
                    progress.end_power_window();
                    return Err("The PS5 did not approve in time. Press the power button until it beeps, then let go, and try the download again.".into());
                }
                if !window_open {
                    progress.begin_power_window(power_deadline.saturating_duration_since(Instant::now()));
                    window_open = true;
                }
                continue;
            }
            progress.end_power_window();
            last_reject = Some(reply.result);
            // 0x17 is a hardware mismatch. 0x16 has also cleared after another
            // hardware id, client variant, host id, or firmware field.
            if reply.result == 0x17 || reply.result == 0x16 {
                progress.phase("The console did not accept that approval request. Trying another.");
                break;
            }
            return Err(approval_reject_message(reply.result));
        }
    }
    if !approved {
        return Err(approval_reject_message(last_reject.unwrap_or(0x16)));
    }

    progress.begin_prepare();
    progress.phase("Opening the save data channel");
    let mut data =
        DtChannel::connect_with_retry(data_addr, key_source, version, stop, DATA_CONNECT_WAIT)?;
    progress.phase("Asking the console to gather save metadata");
    download_metadata(&mut data, output_dir, stop, progress)?;

    let mut choices = list_save_choices(&output_dir.join("metadata.db"))?;
    fill_choice_names(&mut choices, db_path);
    record_users(&output_dir.join("metadata.db"), db_path);
    let copied = copy_chosen_saves(&mut data, output_dir, stop, progress, &mut choices);
    let disconnect = disconnect_command(&mut command);
    let (entries, cancelled) = match copied {
        Ok(copied) => (copied.entries, copied.cancelled),
        Err(err) => {
            let _ = disconnect;
            return Err(err);
        }
    };
    if let Err(err) = disconnect {
        if !entries.is_empty() {
            let _ = write_root_manifest(output_dir, console_id, &target.address, &entries);
        }
        return Err(err);
    }

    if entries.is_empty() {
        let _ = fs::remove_dir_all(output_dir);
        if cancelled {
            return Err("Backup cancelled.".into());
        }
        progress.phase("Download closed. No saves were copied.");
        return Ok(RootManifest {
            console_id: console_id.to_string(),
            address: target.address.clone(),
            created_at: chrono_utc_now(),
            entry_ids: Vec::new(),
            entries,
        });
    }

    write_root_manifest(output_dir, console_id, &target.address, &entries)?;
    if cancelled {
        return Err("Backup cancelled.".into());
    }
    progress.phase("Download finished");
    Ok(RootManifest {
        console_id: console_id.to_string(),
        address: target.address.clone(),
        created_at: chrono_utc_now(),
        entry_ids: entries.iter().map(|entry| entry.entry_id).collect(),
        entries,
    })
}

fn write_root_manifest(
    output_dir: &Path,
    console_id: &str,
    address: &str,
    entries: &[EntryManifest],
) -> Result<(), String> {
    let root = RootManifest {
        console_id: console_id.to_string(),
        address: address.to_string(),
        created_at: chrono_utc_now(),
        entry_ids: entries.iter().map(|entry| entry.entry_id).collect(),
        entries: entries.to_vec(),
    };
    let json = serde_json::to_vec_pretty(&root).map_err(|err| err.to_string())?;
    fs::write(output_dir.join("manifest.json"), json).map_err(|err| err.to_string())
}

struct CopiedSaves {
    entries: Vec<EntryManifest>,
    cancelled: bool,
}

fn copy_chosen_saves(
    data: &mut DtChannel,
    output_dir: &Path,
    stop: &AtomicBool,
    progress: &mut dyn DownloadProgress,
    choices: &mut [SaveChoice],
) -> Result<CopiedSaves, String> {
    let mut entries = Vec::new();
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(CopiedSaves {
                entries,
                cancelled: true,
            });
        }
        let pick = match progress.choose(choices) {
            Ok(pick) => pick,
            Err(err) if err == "Backup cancelled." => {
                return Ok(CopiedSaves {
                    entries,
                    cancelled: true,
                });
            }
            Err(err) => return Err(err),
        };
        let ids = match pick {
            DownloadPick::Close => break,
            DownloadPick::Entries(ids) => fresh_ids(choices, &ids),
        };
        if ids.is_empty() {
            continue;
        }
        let needed = ids
            .iter()
            .filter_map(|entry_id| choices.iter().find(|choice| choice.id == *entry_id))
            .map(|choice| choice.size)
            .sum::<u64>();
        paths::require_download_space(output_dir, needed).map_err(|err| err.to_string())?;
        let total = ids.len();
        for (index, entry_id) in ids.iter().copied().enumerate() {
            if stop.load(Ordering::SeqCst) {
                return Ok(CopiedSaves {
                    entries,
                    cancelled: true,
                });
            }
            progress.entry(entry_id, index + 1, total);
            let choice = choices.iter().find(|choice| choice.id == entry_id);
            if let Some(choice) = choice {
                paths::require_download_space(output_dir, choice.size).map_err(|err| err.to_string())?;
            }
            let title = choice
                .and_then(|choice| choice.title_name.as_deref())
                .or_else(|| choice.map(|choice| choice.title.as_str()))
                .unwrap_or("save");
            let entry_total = choice.map(|choice| choice.size).filter(|size| *size > 0);
            progress.phase(&format!("Downloading {title} ({}/{})", index + 1, total));
            progress.transfer(&TransferProgress {
                file_name: title.to_string(),
                bytes_received: 0,
                bytes_total: entry_total,
            });
            let manifest = download_entry(data, entry_id, output_dir, stop, progress, entry_total)?;
            if let Some(choice) = choices.iter_mut().find(|choice| choice.id == entry_id) {
                choice.downloaded = true;
            }
            entries.push(manifest);
        }
    }
    Ok(CopiedSaves {
        entries,
        cancelled: false,
    })
}

fn disconnect_command(command: &mut DtChannel) -> Result<(), String> {
    // A cancel flag must not block the closing message. The body is tiny.
    let ignore = AtomicBool::new(false);
    let bye = command.request(CMD_DISCONNECT, &0u64.to_le_bytes(), &ignore)?;
    let bye_reply = command.response(CMD_DISCONNECT, bye, &ignore)?;
    if bye_reply.result != 0 {
        return Err(format!(
            "The PlayStation did not accept disconnect (0x{:x}).",
            bye_reply.result
        ));
    }
    Ok(())
}

fn download_metadata(
    data: &mut DtChannel,
    output_dir: &Path,
    stop: &AtomicBool,
    progress: &mut dyn DownloadProgress,
) -> Result<(), String> {
    let prepare_sub = data.request(CMD_PREPARE, &PREPARE_VALUE.to_le_bytes(), stop)?;
    let deadline = Instant::now() + PREPARE_DEADLINE;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("Backup cancelled.".into());
        }
        let reply = data.response(CMD_PREPARE, prepare_sub, stop)?;
        if reply.result == 0 {
            break;
        }
        if reply.result != RESULT_BUSY {
            return Err(format!(
                "The PlayStation could not prepare save metadata (0x{:x}).",
                reply.result
            ));
        }
        if Instant::now() >= deadline {
            return Err("The PlayStation did not finish preparing save metadata.".into());
        }
        progress.phase("Waiting for the console to prepare save metadata");
        std::thread::sleep(Duration::from_millis(250));
    }

    let mut body = [0u8; 8];
    body[..4].copy_from_slice(&1u32.to_le_bytes());
    body[4..].copy_from_slice(&1u32.to_le_bytes());
    let meta_sub = data.request(CMD_TRANSFER, &body, stop)?;
    let meta = data.response(CMD_TRANSFER, meta_sub, stop)?;
    if meta.result != 0 {
        return Err(format!(
            "The PlayStation did not send save metadata (0x{:x}).",
            meta.result
        ));
    }
    fs::write(output_dir.join("metadata.db"), &meta.body).map_err(|err| err.to_string())?;
    Ok(())
}

fn download_entry(
    data: &mut DtChannel,
    entry_id: u32,
    output_dir: &Path,
    stop: &AtomicBool,
    progress: &mut dyn DownloadProgress,
    entry_total: Option<u64>,
) -> Result<EntryManifest, String> {
    let mut body = [0u8; 8];
    body[..4].copy_from_slice(&2u32.to_le_bytes());
    body[4..].copy_from_slice(&entry_id.to_le_bytes());
    let sub = data.request(CMD_TRANSFER, &body, stop)?;
    let reply = data.response(CMD_TRANSFER, sub, stop)?;
    if reply.result != 0 {
        return Err(format!(
            "The PlayStation did not start entry {entry_id} (0x{:x}).",
            reply.result
        ));
    }

    let entry_dir = output_dir.join(entry_id.to_string());
    fs::create_dir_all(&entry_dir).map_err(|err| err.to_string())?;
    let mut files = Vec::new();
    let final_header_hex;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Err("Backup cancelled.".into());
        }
        let raw = data.recv_record(stop)?;
        let header = parse_gfp5(&raw)?;
        if header.file_id != entry_id {
            return Err(format!(
                "GFP5 file id {} did not match entry {entry_id}.",
                header.file_id
            ));
        }
        if header.is_final {
            final_header_hex = hex_encode(&header.raw);
            break;
        }
        let mut remaining = header.size;
        let mut file_bytes = Vec::with_capacity(header.size as usize);
        let file_name = Path::new(&header.path)
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .unwrap_or("payload.bin")
            .to_string();
        while remaining > 0 {
            if stop.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            let chunk = data.recv_record(stop)?;
            if chunk.len() as u64 > remaining {
                return Err("A GFP5 payload chunk was longer than declared.".into());
            }
            remaining -= chunk.len() as u64;
            file_bytes.extend_from_slice(&chunk);
            progress.transfer(&TransferProgress {
                file_name: file_name.clone(),
                bytes_received: files.iter().map(|file: &FileManifest| file.size).sum::<u64>()
                    + file_bytes.len() as u64,
                bytes_total: entry_total,
            });
        }
        let path = entry_dir.join(&file_name);
        fs::write(&path, &file_bytes).map_err(|err| err.to_string())?;
        files.push(FileManifest {
            path: header.path,
            size: file_bytes.len() as u64,
            sha256: sha256_hex(&file_bytes),
            gfp5_header_hex: hex_encode(&header.raw),
        });
    }
    if final_header_hex.is_empty() {
        return Err(format!("Entry {entry_id} ended without a GFP5 final header."));
    }
    let manifest = EntryManifest {
        entry_id,
        files,
        final_header_hex,
    };
    let json = serde_json::to_vec_pretty(&manifest).map_err(|err| err.to_string())?;
    fs::write(entry_dir.join("manifest.json"), json).map_err(|err| err.to_string())?;
    Ok(manifest)
}

pub fn list_save_entry_ids(metadata_db: &Path) -> Result<Vec<u32>, String> {
    Ok(list_save_choices(metadata_db)?
        .into_iter()
        .map(|choice| choice.id)
        .collect())
}

/// Saves from the console catalogue. Folder names are the title IDs the console sent.
pub fn list_save_choices(metadata_db: &Path) -> Result<Vec<SaveChoice>, String> {
    let conn = Connection::open(metadata_db).map_err(|err| err.to_string())?;
    let users = load_user_names(&conn);
    let app_names = load_app_names(&conn);
    let has_title_id = column_exists(&conn, "dir_entry_info_tbl", "title_id");
    let has_transfer = column_exists(&conn, "dir_entry_info_tbl", "transfer_size");
    let has_required = column_exists(&conn, "dir_entry_info_tbl", "required_size");
    let mut columns = String::from("id, path, actual_size");
    if has_title_id {
        columns.push_str(", title_id");
    }
    if has_transfer {
        columns.push_str(", transfer_size");
    }
    if has_required {
        columns.push_str(", required_size");
    }
    let sql = format!(
        "SELECT {columns} FROM dir_entry_info_tbl WHERE target_type = 3 ORDER BY id"
    );
    let mut stmt = conn.prepare(&sql).map_err(|err| err.to_string())?;
    let rows = stmt
        .query_map([], |row| {
            let mut index = 3;
            let title_id = if has_title_id {
                let value = row.get::<_, Option<String>>(index).unwrap_or(None);
                index += 1;
                value
            } else {
                None
            };
            let transfer = if has_transfer {
                let value = row.get::<_, i64>(index).unwrap_or(0);
                index += 1;
                value
            } else {
                0
            };
            let required = if has_required {
                row.get::<_, i64>(index).unwrap_or(0)
            } else {
                0
            };
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2).unwrap_or(0),
                title_id,
                transfer,
                required,
            ))
        })
        .map_err(|err| err.to_string())?;
    let mut choices = Vec::new();
    for row in rows {
        let (id, path, size, stored_id, transfer, required) = row.map_err(|err| err.to_string())?;
        if id < 0 || id > u32::MAX as i64 {
            continue;
        }
        let title = entry_title(&path);
        let title_id = title_id_from(&title, stored_id.as_deref());
        let title_name = title_id
            .as_deref()
            .and_then(|id| app_names.get(&id.to_ascii_uppercase()))
            .cloned();
        choices.push(SaveChoice {
            id: id as u32,
            title,
            title_id,
            title_name,
            owner: owner_label(&path, &users),
            size: catalogue_size(size, transfer, required),
            downloaded: false,
        });
    }
    sort_choices(&mut choices);
    Ok(choices)
}

fn fill_choice_names(choices: &mut [SaveChoice], db_path: Option<&Path>) {
    let conn = db_path.and_then(|path| db::open(path).ok());
    fill_choice_names_with_conn(choices, conn.as_ref());
}

pub fn fill_choice_names_with_conn(choices: &mut [SaveChoice], conn: Option<&Connection>) {
    let mut names = HashMap::new();
    if let Some(conn) = conn {
        if let Ok(saves) = library::list(conn) {
            for save in saves {
                let Some(title_id) =
                    save.title_id.filter(|value| sfo::looks_like_title_id(value))
                else {
                    continue;
                };
                if !library::is_readable_name(&save.title_name)
                    || save.title_name.eq_ignore_ascii_case(&title_id)
                    || sfo::looks_like_title_id(&save.title_name)
                {
                    continue;
                }
                names
                    .entry(title_id.to_ascii_uppercase())
                    .or_insert(save.title_name);
            }
        }
    }
    for choice in choices.iter_mut() {
        if choice.title_name.is_some() {
            continue;
        }
        let Some(title_id) = choice.title_id.as_deref() else {
            continue;
        };
        let key = title_id.to_ascii_uppercase();
        if let Some(name) = names.get(&key) {
            choice.title_name = Some(name.clone());
            continue;
        }
        if let Some(name) = crate::core::title_catalog::lookup_name(title_id) {
            choice.title_name = Some(name.to_string());
        }
    }
    sort_choices(choices);
}

fn sort_choices(choices: &mut [SaveChoice]) {
    choices.sort_by(|left, right| {
        let left_name = left
            .title_name
            .as_deref()
            .unwrap_or(left.title.as_str())
            .to_lowercase();
        let right_name = right
            .title_name
            .as_deref()
            .unwrap_or(right.title.as_str())
            .to_lowercase();
        left_name
            .cmp(&right_name)
            .then(left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then(left.id.cmp(&right.id))
    });
}

fn catalogue_size(actual: i64, transfer: i64, required: i64) -> u64 {
    [actual, transfer, required]
        .into_iter()
        .filter_map(|value| u64::try_from(value).ok())
        .max()
        .unwrap_or(0)
}

fn title_id_from(folder: &str, stored: Option<&str>) -> Option<String> {
    if sfo::looks_like_title_id(folder) {
        return Some(folder.to_string());
    }
    stored
        .map(str::trim)
        .filter(|value| sfo::looks_like_title_id(value))
        .map(str::to_string)
}

fn load_app_names(conn: &Connection) -> HashMap<String, String> {
    let mut names = HashMap::new();
    let mut stmt = match conn.prepare("SELECT title_id, title_name FROM app_info_tbl") {
        Ok(stmt) => stmt,
        Err(_) => return names,
    };
    let rows = match stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) {
        Ok(rows) => rows,
        Err(_) => return names,
    };
    for row in rows.flatten() {
        let title_id = row.0.trim();
        let title_name = row.1.trim();
        if !sfo::looks_like_title_id(title_id)
            || !library::is_readable_name(title_name)
            || title_name.eq_ignore_ascii_case(title_id)
        {
            continue;
        }
        names.insert(title_id.to_ascii_uppercase(), title_name.to_string());
    }
    names
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> bool {
    let mut stmt = match conn.prepare(&format!("PRAGMA table_info({table})")) {
        Ok(stmt) => stmt,
        Err(_) => return false,
    };
    let rows = match stmt.query_map([], |row| row.get::<_, String>(1)) {
        Ok(rows) => rows,
        Err(_) => return false,
    };
    rows.flatten().any(|name| name.eq_ignore_ascii_case(column))
}

/// A local PS5 user from the console catalogue. `user_id` is the 8-digit hex
/// folder name the console uses under `/user/home/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ps5User {
    pub user_id: String,
    pub name: String,
    pub online_id: Option<String>,
}

/// A unique PlayStation Title ID seen in a console catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ps5Title {
    pub title_id: String,
    pub title_name: Option<String>,
}

/// Deduplicates Title IDs from a resolved catalogue choice list.
pub fn list_titles(choices: &[SaveChoice]) -> Vec<Ps5Title> {
    let mut seen: Vec<Ps5Title> = Vec::new();
    for choice in choices {
        let Some(raw_id) = choice.title_id.as_deref() else {
            continue;
        };
        let title_id = raw_id.trim().to_ascii_uppercase();
        if !sfo::looks_like_title_id(&title_id) {
            continue;
        }
        if let Some(existing) = seen.iter_mut().find(|item| item.title_id == title_id) {
            if existing.title_name.is_none() && choice.title_name.is_some() {
                existing.title_name = choice.title_name.clone();
            }
            continue;
        }
        seen.push(Ps5Title {
            title_id,
            title_name: choice.title_name.clone(),
        });
    }
    seen.sort_by(|left, right| {
        let left_label = left
            .title_name
            .as_deref()
            .unwrap_or(&left.title_id)
            .to_ascii_lowercase();
        let right_label = right
            .title_name
            .as_deref()
            .unwrap_or(&right.title_id)
            .to_ascii_lowercase();
        left_label
            .cmp(&right_label)
            .then(left.title_id.cmp(&right.title_id))
    });
    seen
}

/// Local users listed in a downloaded catalogue. Read-only and never fails:
/// a missing or odd table just means no users.
pub fn list_users(metadata_db: &Path) -> Vec<Ps5User> {
    let Ok(conn) = Connection::open(metadata_db) else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT user_id, user_name, online_id FROM user_info_tbl")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |row| {
        let id: i64 = row.get(0)?;
        let name: Option<String> = row.get(1).ok().flatten();
        let online_id: Option<String> = row.get(2).ok().flatten();
        Ok((id, name, online_id))
    }) else {
        return Vec::new();
    };
    let mut users: Vec<Ps5User> = Vec::new();
    for (id, name, online_id) in rows.flatten() {
        if id < 0 {
            continue;
        }
        let user_id = format!("{:08x}", id as u64);
        if users.iter().any(|user| user.user_id == user_id) {
            continue;
        }
        let name = name
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Unnamed user".into());
        let online_id = online_id
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        users.push(Ps5User {
            user_id,
            name,
            online_id,
        });
    }
    users
}

/// Writes the local users from a fresh download to the activity log so the
/// user can match the folder ID to their account later.
fn record_users(metadata_db: &Path, db_path: Option<&Path>) {
    let Some(db_path) = db_path else {
        return;
    };
    let users = list_users(metadata_db);
    let message = if users.is_empty() {
        "Save catalogue received. No local PS5 users were listed in this catalogue.".to_string()
    } else {
        let listed = users
            .iter()
            .map(|user| format!("{} (user ID {})", user.name, user.user_id))
            .collect::<Vec<_>>()
            .join(", ");
        format!("Save catalogue received. Local PS5 users: {listed}.")
    };
    if let Ok(conn) = db::open(db_path) {
        let _ = activity::record(&conn, "backups", &message);
    }
}

fn load_user_names(conn: &Connection) -> HashMap<u64, String> {
    let mut names = HashMap::new();
    let mut stmt = match conn.prepare(
        "SELECT user_id, user_name, login_id, online_id FROM user_info_tbl",
    ) {
        Ok(stmt) => stmt,
        Err(_) => return names,
    };
    let rows = match stmt.query_map([], |row| {
        let id: i64 = row.get(0)?;
        let user_name: Option<String> = row.get(1).ok().flatten();
        let login_id: Option<String> = row.get(2).ok().flatten();
        let online_id: Option<String> = row.get(3).ok().flatten();
        Ok((id, user_name, login_id, online_id))
    }) {
        Ok(rows) => rows,
        Err(_) => return names,
    };
    for row in rows.flatten() {
        if row.0 < 0 {
            continue;
        }
        let label = [row.1, row.2, row.3]
            .into_iter()
            .flatten()
            .find(|value| !value.is_empty());
        if let Some(label) = label {
            names.insert(row.0 as u64, label);
        }
    }
    names
}

fn entry_title(path: &str) -> String {
    path.split('/')
        .filter(|part| !part.is_empty())
        .next_back()
        .unwrap_or("Save")
        .to_string()
}

fn owner_label(path: &str, users: &HashMap<u64, String>) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let id_text = parts
        .windows(2)
        .find(|pair| pair[0].eq_ignore_ascii_case("home"))
        .map(|pair| pair[1]);
    let Some(id_text) = id_text else {
        return "Console".into();
    };
    if let Ok(id) = u64::from_str_radix(id_text, 16) {
        if let Some(name) = users.get(&id) {
            return name.clone();
        }
    }
    id_text.to_string()
}

/// Catalogue ids from `requested` that have not been copied yet, in request order.
pub fn fresh_ids(choices: &[SaveChoice], requested: &[u32]) -> Vec<u32> {
    let mut ids = Vec::new();
    for id in requested {
        if choices
            .iter()
            .any(|choice| choice.id == *id && !choice.downloaded)
            && !ids.contains(id)
        {
            ids.push(*id);
        }
    }
    ids
}

fn chrono_utc_now() -> String {
    // Keep Desktop free of a chrono crate. Format from SystemTime.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Approximate UTC stamp for folder names; precise ISO comes from SQLite elsewhere.
    format!("{secs}")
}

pub fn backup_stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let days = secs / 86400;
    let rem = secs % 86400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm).
    let z = days as i64 + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}{min:02}{sec:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;
    use std::thread;

    use super::super::pairing_dt::{
        self, CommandHeader, SessionKeys, encode_record, pack_command_header, parse_command_header,
    };

    struct FixedKeys(SessionKeys);

    impl KeySource for FixedKeys {
        fn derive(
            &self,
            _client: &[u8; 16],
            _server: &[u8; 16],
            stop: &AtomicBool,
        ) -> Result<SessionKeys, String> {
            if stop.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            Ok(self.0.clone())
        }
        fn label(&self) -> String {
            "test".into()
        }
    }

    struct Recorder {
        transfers: Vec<TransferProgress>,
    }

    impl DownloadProgress for Recorder {
        fn phase(&mut self, _message: &str) {}
        fn entry(&mut self, _entry_id: u32, _index: usize, _total: usize) {}
        fn transfer(&mut self, update: &TransferProgress) {
            self.transfers.push(update.clone());
        }
    }

    fn keys() -> SessionKeys {
        SessionKeys {
            send_key: [1u8; 16],
            recv_key: [2u8; 16],
            send_nonce: [3u8; 4],
            recv_nonce: [4u8; 4],
        }
    }

    #[test]
    fn gfp5_round_trip() {
        let raw = build_gfp5(7, 12, "saves/PPSA00000/file.bin", false).expect("build");
        let parsed = parse_gfp5(&raw).expect("parse");
        assert_eq!(parsed.file_id, 7);
        assert_eq!(parsed.size, 12);
        assert!(!parsed.is_final);
        assert_eq!(parsed.path, "saves/PPSA00000/file.bin");
        let fin = build_gfp5(7, 0, "", true).expect("final");
        assert!(parse_gfp5(&fin).expect("parse final").is_final);
    }

    #[test]
    fn power_body_writes_prefix_and_host() {
        let prefix = [0xabu8; 32];
        let body = build_power_request_body(0x1360_0007, 3, Some("68286C12B3D0"), &prefix);
        assert_eq!(&body[..32], &prefix);
        assert_eq!(&body[32..38], &hex_decode_exact("68286C12B3D0", 6).unwrap());
        assert_eq!(u32::from_le_bytes(body[40..44].try_into().unwrap()), 0x012c);
        assert_eq!(u32::from_le_bytes(body[44..48].try_into().unwrap()), 3);
        assert_eq!(u32::from_le_bytes(body[48..52].try_into().unwrap()), 0x0282);
        assert_eq!(u32::from_le_bytes(body[52..56].try_into().unwrap()), 0x0001);
        assert_eq!(u32::from_le_bytes(body[56..60].try_into().unwrap()), 0x706e);
        assert_eq!(
            u32::from_le_bytes(body[76..80].try_into().unwrap()),
            0x1360_0007
        );
        assert_eq!(u32::from_le_bytes(body[80..84].try_into().unwrap()), 0x0001);
        let body_1422 = build_power_request_body(0x1422_0000, 1, None, &prefix);
        assert_eq!(
            u32::from_le_bytes(body_1422[48..52].try_into().unwrap()),
            0x0284
        );
    }

    #[test]
    fn approval_tries_saved_profile_then_other_hardware() {
        let tries = approval_tries(3, Some(0x0284), 0x1440_0005);
        assert_eq!(tries[0].hardware, 3);
        assert_eq!(tries[0].variant, 0x0284);
        assert!(tries.iter().any(|candidate| candidate.hardware == 1));
        assert!(tries.iter().any(|candidate| candidate.hardware == 0));
        assert!(tries.iter().any(|candidate| candidate.hardware == 4));
        assert!(tries.iter().any(|candidate| !candidate.include_host && candidate.firmware == 0));
        assert!(tries.len() > 8);
    }

    #[test]
    fn lists_save_entries_from_metadata_db() {
        let dir = std::env::temp_dir().join(format!(
            "velocity-dt-meta-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("metadata.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE dir_entry_info_tbl (id INTEGER, path TEXT, actual_size INTEGER, target_type INTEGER);
             INSERT INTO dir_entry_info_tbl VALUES (1, 'a', 10, 1);
             INSERT INTO dir_entry_info_tbl VALUES (4, 'save', 20, 3);
             INSERT INTO dir_entry_info_tbl VALUES (9, 'save2', 30, 3);",
        )
        .unwrap();
        assert_eq!(list_save_entry_ids(&db).unwrap(), vec![4, 9]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_local_users_with_hex_folder_ids() {
        let dir = std::env::temp_dir().join(format!("velocity-dt-users-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("metadata.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE user_info_tbl (user_id INTEGER, user_name TEXT, login_id TEXT, online_id TEXT);
             INSERT INTO user_info_tbl VALUES (287454020, ' Player ', 'login-secret', 'online');
             INSERT INTO user_info_tbl VALUES (287454020, 'Duplicate', '', '');
             INSERT INTO user_info_tbl VALUES (-1, 'Bad', '', '');
             INSERT INTO user_info_tbl VALUES (16, '', '', 'Guest');",
        )
        .unwrap();
        drop(conn);
        let users = list_users(&db);
        assert_eq!(
            users,
            vec![
                Ps5User {
                    user_id: "11223344".into(),
                    name: "Player".into(),
                    online_id: Some("online".into()),
                },
                Ps5User {
                    user_id: "00000010".into(),
                    name: "Unnamed user".into(),
                    online_id: Some("Guest".into()),
                },
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalogue_uses_the_folder_name_and_account() {
        let dir = std::env::temp_dir().join(format!(
            "velocity-dt-choices-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("metadata.db");
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE user_info_tbl (user_id INTEGER, user_name TEXT, login_id TEXT, online_id TEXT);
             INSERT INTO user_info_tbl VALUES (287454020, 'Player', 'login', 'online');
             CREATE TABLE dir_entry_info_tbl (id INTEGER, path TEXT, actual_size INTEGER, target_type INTEGER, title_id TEXT, transfer_size INTEGER, required_size INTEGER);
             INSERT INTO dir_entry_info_tbl VALUES (7, '/user/home/11223344/savedata_prospero/PPSA12345/', 4096, 3, '', 4096, 8192);
             INSERT INTO dir_entry_info_tbl VALUES (9, '/user/home/11223344/savedata_prospero/CUSA00000/', 1024, 3, '', 1024, 1024);
             INSERT INTO dir_entry_info_tbl VALUES (8, '/user/app/package/', 10, 1, '', 10, 10);
             CREATE TABLE app_info_tbl (title_id TEXT, title_name TEXT);
             INSERT INTO app_info_tbl VALUES ('PPSA12345', 'Example Game');",
        )
        .unwrap();
        let choices = list_save_choices(&db).unwrap();
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].id, 9);
        assert_eq!(choices[0].title, "CUSA00000");
        assert_eq!(choices[0].title_id.as_deref(), Some("CUSA00000"));
        assert!(choices[0].title_name.is_none());
        assert_eq!(choices[1].id, 7);
        assert_eq!(choices[1].title, "PPSA12345");
        assert_eq!(choices[1].title_id.as_deref(), Some("PPSA12345"));
        assert_eq!(choices[1].title_name.as_deref(), Some("Example Game"));
        assert_eq!(choices[1].owner, "Player");
        assert_eq!(choices[1].size, 8192);
        assert!(!choices[1].downloaded);
        let picked = fresh_ids(&choices, &[7, 7, 99]);
        assert_eq!(picked, vec![7]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Minimal console-side channel for one port.
    fn serve_channel(
        listener: TcpListener,
        client_keys: SessionKeys,
        handler: impl FnOnce(&mut FakeConsole) + Send + 'static,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut client_hello = [0u8; 64];
            stream.read_exact(&mut client_hello).unwrap();
            let mut server_hello = [0u8; 64];
            server_hello[..16].fill(9);
            stream.write_all(&server_hello).unwrap();
            // Client completion record (encrypted with client send key).
            let server_recv = SessionKeys {
                send_key: client_keys.recv_key,
                recv_key: client_keys.send_key,
                send_nonce: client_keys.recv_nonce,
                recv_nonce: client_keys.send_nonce,
            };
            let mut fake = FakeConsole {
                stream,
                client_keys,
                server_recv,
                send_seq: 0,
                recv_seq: 0,
            };
            let _ = fake.recv_plain(); // seq 0 empty
            handler(&mut fake);
        })
    }

    struct FakeConsole {
        stream: std::net::TcpStream,
        client_keys: SessionKeys,
        server_recv: SessionKeys,
        send_seq: u64,
        recv_seq: u64,
    }

    impl FakeConsole {
        fn recv_plain(&mut self) -> Vec<u8> {
            let wire = pairing_dt::read_wire_record(
                &mut self.stream,
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(3),
            )
            .expect("recv");
            let plain =
                pairing_dt::decode_record(&self.server_recv, self.recv_seq, &wire).expect("dec");
            self.recv_seq += 1;
            plain
        }

        fn send_plain(&mut self, plain: &[u8]) {
            // Client decrypts with recv_key; encrypt using encode_record(client_keys).
            let wire = encode_record(&self.client_keys, self.send_seq, plain);
            self.send_seq += 1;
            self.stream.write_all(&wire).unwrap();
        }

        fn read_request(&mut self) -> (CommandHeader, Vec<u8>) {
            let header = parse_command_header(&self.recv_plain()).unwrap();
            let mut body = Vec::new();
            while (body.len() as u64) < header.size {
                body.extend_from_slice(&self.recv_plain());
            }
            (header, body)
        }

        fn send_response(&mut self, cmd: u8, sub: u8, result: u32, body: &[u8]) {
            let header = CommandHeader {
                cmd,
                sub,
                version: 0x130,
                result,
                size: body.len() as u64,
            };
            self.send_plain(&pack_command_header(&header));
            if !body.is_empty() {
                self.send_plain(body);
            }
        }
    }

    #[test]
    fn loopback_backup_all_writes_manifests() {
        let command_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let data_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let command_port = command_listener.local_addr().unwrap().port();
        let data_port = data_listener.local_addr().unwrap().port();
        // Bind DATA_PORT constant is 1005; for the test we temporarily connect by
        // overriding through a custom flow below instead of download_all's fixed ports.
        let client_keys = keys();
        let meta_bytes = {
            let dir = std::env::temp_dir().join(format!("velocity-dt-seed-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let db = dir.join("seed.db");
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(
                "CREATE TABLE dir_entry_info_tbl (id INTEGER, path TEXT, actual_size INTEGER, target_type INTEGER);
                 INSERT INTO dir_entry_info_tbl VALUES (42, 'save', 4, 3);",
            )
            .unwrap();
            let bytes = fs::read(&db).unwrap();
            let _ = fs::remove_dir_all(&dir);
            bytes
        };

        let command = serve_channel(command_listener, client_keys.clone(), |console| {
            let (header, body) = console.read_request();
            assert_eq!(header.cmd, CMD_POWER);
            assert_eq!(body.len(), POWER_BODY_SIZE);
            console.send_response(CMD_POWER, header.sub, RESULT_POWER_WAIT, &[]);
            console.send_response(CMD_POWER, header.sub, 0, &[0u8; 72]);
            let (bye, _) = console.read_request();
            assert_eq!(bye.cmd, CMD_DISCONNECT);
            console.send_response(CMD_DISCONNECT, bye.sub, 0, &[]);
        });

        let payload = b"SAVE";
        let data = serve_channel(data_listener, client_keys.clone(), move |console| {
            let (prep, body) = console.read_request();
            assert_eq!(prep.cmd, CMD_PREPARE);
            assert_eq!(body, PREPARE_VALUE.to_le_bytes());
            console.send_response(CMD_PREPARE, prep.sub, RESULT_BUSY, &[]);
            console.send_response(CMD_PREPARE, prep.sub, 0, &[]);
            let (meta, body) = console.read_request();
            assert_eq!(meta.cmd, CMD_TRANSFER);
            assert_eq!(&body[..4], &1u32.to_le_bytes());
            console.send_response(CMD_TRANSFER, meta.sub, 0, &meta_bytes);
            let (entry, body) = console.read_request();
            assert_eq!(entry.cmd, CMD_TRANSFER);
            assert_eq!(&body[..4], &2u32.to_le_bytes());
            assert_eq!(&body[4..], &42u32.to_le_bytes());
            console.send_response(CMD_TRANSFER, entry.sub, 0, &[]);
            let header = build_gfp5(42, payload.len() as u64, "saves/file.bin", false).unwrap();
            console.send_plain(&header);
            console.send_plain(payload);
            let fin = build_gfp5(42, 0, "", true).unwrap();
            console.send_plain(&fin);
        });

        // Custom connect using the ephemeral ports.
        let stop = AtomicBool::new(false);
        let out = std::env::temp_dir().join(format!("velocity-dt-out-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        fs::create_dir_all(&out).unwrap();

        let mut progress = Recorder {
            transfers: Vec::new(),
        };
        let source = FixedKeys(client_keys);
        let version = 0x130;
        let mut command_ch = DtChannel::connect(
            format!("127.0.0.1:{command_port}").parse().unwrap(),
            &source,
            version,
            &stop,
        )
        .unwrap();
        let prefix = [0x11u8; 32];
        let power = build_power_request_body(0x1360_0007, 3, Some("68286C12B3D0"), &prefix);
        progress.phase("power");
        let sub = command_ch.request(CMD_POWER, &power, &stop).unwrap();
        let wait = command_ch.response(CMD_POWER, sub, &stop).unwrap();
        assert_eq!(wait.result, RESULT_POWER_WAIT);
        let ok = command_ch.response(CMD_POWER, sub, &stop).unwrap();
        assert_eq!(ok.result, 0);

        let mut data_ch = DtChannel::connect(
            format!("127.0.0.1:{data_port}").parse().unwrap(),
            &source,
            version,
            &stop,
        )
        .unwrap();
        download_metadata(&mut data_ch, &out, &stop, &mut progress).unwrap();
        let ids = list_save_entry_ids(&out.join("metadata.db")).unwrap();
        assert_eq!(ids, vec![42]);
        let entry = download_entry(&mut data_ch, 42, &out, &stop, &mut progress, Some(4)).unwrap();
        assert_eq!(entry.files.len(), 1);
        assert_eq!(entry.files[0].size, 4);
        assert!(!progress.transfers.is_empty());
        assert_eq!(progress.transfers.last().map(|item| item.bytes_received), Some(4));
        assert_eq!(
            progress.transfers.last().and_then(|item| item.bytes_total),
            Some(4)
        );
        assert_eq!(
            progress.transfers.last().map(|item| item.file_name.as_str()),
            Some("file.bin")
        );
        let bye = command_ch
            .request(CMD_DISCONNECT, &0u64.to_le_bytes(), &stop)
            .unwrap();
        assert_eq!(command_ch.response(CMD_DISCONNECT, bye, &stop).unwrap().result, 0);

        command.join().unwrap();
        data.join().unwrap();
        assert!(out.join("42/file.bin").is_file());
        assert!(out.join("42/manifest.json").is_file());
        let _ = fs::remove_dir_all(&out);
    }
}

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::consoles;
use super::playstation;
use super::probe;
use super::settings;
use super::sfo;
use super::title_catalog;
use crate::error::CoreError;

const MAX_DEPTH: usize = 8;
const MAX_ITEMS: usize = 400;
const MAX_COVER_BYTES: u64 = 2 * 1024 * 1024;
const IMAGE_SCAN_BYTES: usize = 64 * 1024;
/// Same floor the worker uses so a tiny file is not called an encrypted image.
const MIN_IMAGE_BYTES: u64 = 2048;
const MAX_ARCHIVE_FILES: usize = 256;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibrarySave {
    pub id: String,
    pub title_id: Option<String>,
    pub title_name: String,
    pub save_name: String,
    pub platform: Option<String>,
    pub source: String,
    pub path: String,
    pub cover_data_url: Option<String>,
    pub account_id: Option<String>,
    /// `encrypted` for a sealed PS4 or PS5 image, `decrypted` for an open save tree.
    pub seal: Option<String>,
    /// File creation time in unix seconds, or the modified time when creation is unavailable.
    pub created_at: Option<i64>,
    pub progress_percent: Option<u8>,
    pub progress_chapter: Option<u8>,
    pub save_description: Option<String>,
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
    has_cover: Option<bool>,
    #[serde(default)]
    account_id: Option<String>,
}

pub fn list(conn: &Connection) -> Result<Vec<LibrarySave>, CoreError> {
    let settings = settings::load(conn)?;
    let mut saves = Vec::new();
    if let Some(path) = settings.library_path.as_deref() {
        scan_folder(Path::new(path), &mut saves)?;
    }
    append_manager_saves(conn, &mut saves)?;
    saves.sort_by(|left, right| {
        left.title_name
            .to_lowercase()
            .cmp(&right.title_name.to_lowercase())
            .then(left.save_name.cmp(&right.save_name))
    });
    Ok(saves)
}

fn scan_folder(root: &Path, saves: &mut Vec<LibrarySave>) -> Result<(), CoreError> {
    if !root.is_dir() {
        return Ok(());
    }
    walk(root, root, 0, saves)
}

fn walk(
    root: &Path,
    dir: &Path,
    depth: usize,
    saves: &mut Vec<LibrarySave>,
) -> Result<(), CoreError> {
    if saves.len() >= MAX_ITEMS || depth > MAX_DEPTH {
        return Ok(());
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(()),
    };
    let mut children = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            children.push(path);
        } else if path.is_file() {
            files.push(path);
        }
    }

    if is_save_tree(dir) {
        saves.push(save_from_tree(root, dir)?);
        return Ok(());
    }

    for file in files {
        if saves.len() >= MAX_ITEMS {
            return Ok(());
        }
        if is_save_image(&file) {
            saves.push(save_from_image(root, &file)?);
        }
    }

    for child in children {
        walk(root, &child, depth + 1, saves)?;
    }
    Ok(())
}

pub(crate) fn is_save_tree(dir: &Path) -> bool {
    find_sfo(dir).is_some() || dir.join("sce_sys").is_dir()
}

pub(crate) fn is_save_image(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".bin") {
        if let Ok(meta) = path.metadata() {
            if meta.len() == 32 || meta.len() == 96 {
                return false;
            }
        }
    }
    name.starts_with("sdimg_")
        || name.ends_with(".bin")
        || name == "ps5image"
        || name.ends_with(".sdimg")
}

fn save_from_tree(root: &Path, dir: &Path) -> Result<LibrarySave, CoreError> {
    let sfo_path = find_sfo(dir);
    let sfo_bytes = sfo_path.as_ref().and_then(|path| fs::read(path).ok());
    let doc = sfo_bytes.as_deref().and_then(sfo::parse);
    let title_id = title_id_from(doc.as_ref(), sfo_bytes.as_deref(), dir);
    let title_name = title_name_from(doc.as_ref(), title_id.as_deref(), dir);
    let save_name = save_name_from(doc.as_ref(), dir);
    let (progress_percent, progress_chapter) = gta_progress(dir, title_id.as_deref(), doc.as_ref());
    let save_description = doc.as_ref()
        .and_then(|doc| doc.get("SUBTITLE").or_else(|| doc.get("DETAIL")))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let cover = cover_from_dir(dir);
    Ok(LibrarySave {
        id: path_id(root, dir),
        platform: platform_from(title_id.as_deref()),
        title_id,
        title_name,
        save_name,
        source: "folder".into(),
        path: dir.to_string_lossy().into_owned(),
        cover_data_url: cover,
        account_id: folder_account_id(dir),
        seal: seal_from_sfo(sfo_bytes.as_deref()),
        created_at: created_at(dir),
        progress_percent,
        progress_chapter,
        save_description,
    })
}

fn save_from_image(root: &Path, file: &Path) -> Result<LibrarySave, CoreError> {
    let bytes = read_prefix(file, IMAGE_SCAN_BYTES).unwrap_or_default();
    let doc = sfo::parse_embedded(&bytes);
    let title_id = title_id_from(doc.as_ref(), Some(&bytes), file);
    let title_name = title_name_from(doc.as_ref(), title_id.as_deref(), file);
    let save_name = image_save_name(file);
    Ok(LibrarySave {
        id: path_id(root, file),
        platform: platform_from(title_id.as_deref()).or_else(|| image_platform(&bytes)),
        title_id,
        title_name,
        save_name,
        source: "folder".into(),
        path: file.to_string_lossy().into_owned(),
        cover_data_url: None,
        account_id: folder_account_id(file),
        seal: seal_from_image(file, &bytes),
        created_at: created_at(file),
        progress_percent: None,
        progress_chapter: None,
        save_description: None,
    })
}

fn gta_progress(dir: &Path, title_id: Option<&str>, doc: Option<&sfo::SfoDocument>) -> (Option<u8>, Option<u8>) {
    if !matches!(title_id, Some("PPSA01547" | "PPSA38500" | "PPSA29660")) {
        return (None, None);
    }
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    let mut percent = None;
    while let Some((folder, depth)) = stack.pop() {
        if depth > 5 || visited > 256 { continue; }
        let Ok(entries) = fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            visited += 1;
            let path = entry.path();
            if path.is_dir() { stack.push((path, depth + 1)); continue; }
            if !path.is_file() { continue; }
            let Ok(mut file) = fs::File::open(path) else { continue };
            let mut header = [0u8; 0x15c];
            if std::io::Read::read_exact(&mut file, &mut header).is_ok() && &header[..4] == b"ASAV" && header[8] == 1 {
                let value = f32::from_le_bytes(header[0x158..0x15c].try_into().unwrap_or([0; 4]));
                if value.is_finite() && (0.0..=100.0).contains(&value) {
                    percent = Some(value.round() as u8);
                    break;
                }
            }
        }
        if percent.is_some() { break; }
    }
    let text = doc.and_then(|doc| doc.get("SUBTITLE").or_else(|| doc.get("DETAIL"))).unwrap_or("");
    let lower = text.to_ascii_lowercase();
    let chapter = lower.find("chapter ").and_then(|index| lower[index + 8..].chars().next()).and_then(|ch| ch.to_digit(10)).filter(|value| (1..=5).contains(value)).map(|value| value as u8);
    (percent, chapter)
}

fn created_at(path: &Path) -> Option<i64> {
    let meta = fs::metadata(path).ok()?;
    let stamp = meta.created().or_else(|_| meta.modified()).ok()?;
    let secs = stamp
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    i64::try_from(secs).ok()
}

fn folder_account_id(path: &Path) -> Option<String> {
    for ancestor in path.ancestors().skip(1).take(4) {
        let Some(name) = ancestor.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if name.len() == 16 && name.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Some(name.to_ascii_lowercase());
        }
    }
    None
}

fn account_id_from_raw(raw: Option<&str>) -> Option<String> {
    let raw = raw.map(str::trim).filter(|value| !value.is_empty())?;
    playstation::parse_account_id(raw).ok().map(|identity| identity.hex)
}

fn title_id_from(
    doc: Option<&sfo::SfoDocument>,
    bytes: Option<&[u8]>,
    path: &Path,
) -> Option<String> {
    if let Some(value) = doc.and_then(|doc| doc.get("TITLE_ID")) {
        if sfo::looks_like_title_id(value) {
            return Some(value.to_string());
        }
    }
    if let Some(raw) = doc.and_then(|doc| doc.raw("PARAMS")) {
        if let Some(found) = sfo::find_title_id(raw) {
            return Some(found);
        }
    }
    if let Some(bytes) = bytes {
        if let Some(found) = sfo::find_title_id(bytes) {
            return Some(found);
        }
    }
    ancestor_title_id(path)
}

fn title_name_from(doc: Option<&sfo::SfoDocument>, title_id: Option<&str>, path: &Path) -> String {
    for key in ["TITLE", "MAINTITLE", "SUBTITLE"] {
        if let Some(value) = doc.and_then(|doc| doc.get(key)) {
            if is_readable_name(value) {
                return title_catalog::display_name(title_id, value);
            }
        }
    }
    if let Some(raw) = doc.and_then(|doc| doc.raw("PARAMS")) {
        if let Some(name) = readable_ascii_name(raw) {
            return title_catalog::display_name(title_id, &name);
        }
    }
    if let Some(name) = title_id.and_then(title_catalog::lookup_name) {
        return name.to_string();
    }
    title_catalog::display_name(
        title_id,
        &title_id
            .map(str::to_string)
            .or_else(|| {
                path.file_name()
                    .map(|value| value.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "Save".into()),
    )
}

fn save_name_from(doc: Option<&sfo::SfoDocument>, dir: &Path) -> String {
    if let Some(value) = doc.and_then(|doc| doc.get("SAVEDATA_DIRECTORY")) {
        if is_readable_name(value) {
            return value.to_string();
        }
    }
    dir.file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "save".into())
}

fn image_save_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "save".into());
    name.strip_prefix("sdimg_")
        .or_else(|| name.strip_prefix("SDIMG_"))
        .unwrap_or(&name)
        .to_string()
}

fn platform_from(title_id: Option<&str>) -> Option<String> {
    let title_id = title_id?;
    if title_id.starts_with("PPSA") {
        Some("ps5".into())
    } else if title_id.starts_with("CUSA") || title_id.starts_with("PCSA") {
        Some("ps4".into())
    } else {
        None
    }
}

fn seal_from_sfo(bytes: Option<&[u8]>) -> Option<String> {
    let bytes = bytes?;
    if bytes.len() >= 4 && bytes.starts_with(b"\x00PSF") {
        Some("decrypted".into())
    } else {
        None
    }
}

fn seal_from_image(path: &Path, bytes: &[u8]) -> Option<String> {
    let len = path.metadata().ok()?.len();
    if len < MIN_IMAGE_BYTES {
        return None;
    }
    match bytes.first().copied() {
        Some(0x01) | Some(0x02) => Some("encrypted".into()),
        _ => None,
    }
}

fn image_platform(bytes: &[u8]) -> Option<String> {
    match bytes.first().copied() {
        Some(0x02) => Some("ps5".into()),
        Some(0x01) => Some("ps4".into()),
        _ => None,
    }
}

fn ancestor_title_id(path: &Path) -> Option<String> {
    for ancestor in path.ancestors().skip(1).take(4) {
        if let Some(name) = ancestor.file_name().and_then(|value| value.to_str()) {
            if sfo::looks_like_title_id(name) {
                return Some(name.to_string());
            }
        }
    }
    None
}

pub(crate) fn find_sfo(dir: &Path) -> Option<PathBuf> {
    for candidate in [
        dir.join("sce_sys").join("param.sfo"),
        dir.join("sce_sys").join("PARAM.SFO"),
        dir.join("PARAM.SFO"),
        dir.join("param.sfo"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn cover_file_from_dir(dir: &Path) -> Option<PathBuf> {
    for candidate in [
        dir.join("sce_sys").join("icon0.png"),
        dir.join("sce_sys").join("ICON0.PNG"),
        dir.join("icon0.png"),
        dir.join("sce_sys").join("icon1.png"),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn cover_from_dir(dir: &Path) -> Option<String> {
    for candidate in [
        dir.join("sce_sys").join("icon0.png"),
        dir.join("sce_sys").join("ICON0.PNG"),
        dir.join("icon0.png"),
        dir.join("sce_sys").join("icon1.png"),
    ] {
        if let Some(url) = cover_data_url(&candidate) {
            return Some(url);
        }
    }
    None
}

pub(crate) fn cover_data_url_from_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_COVER_BYTES {
        return None;
    }
    let mime = image_mime(bytes)?;
    Some(format!("data:{mime};base64,{}", b64(bytes)))
}

fn cover_data_url(path: &Path) -> Option<String> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_COVER_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let mime = image_mime(&bytes)?;
    Some(format!("data:{mime};base64,{}", b64(&bytes)))
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else {
        None
    }
}

pub(crate) fn is_readable_name(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty()
        && value.len() <= 80
        && value.chars().all(|ch| !ch.is_control() && ch != '\u{FFFD}')
}

fn readable_ascii_name(bytes: &[u8]) -> Option<String> {
    let mut current = Vec::new();
    let mut names = Vec::new();
    for byte in bytes {
        if byte.is_ascii_graphic() || *byte == b' ' {
            current.push(*byte);
        } else if current.len() >= 4 {
            names.push(String::from_utf8_lossy(&current).trim().to_string());
            current.clear();
        } else {
            current.clear();
        }
    }
    if current.len() >= 4 {
        names.push(String::from_utf8_lossy(&current).trim().to_string());
    }
    names.into_iter().find(|name| {
        is_readable_name(name)
            && !sfo::looks_like_title_id(name)
            && name.chars().any(|ch| ch.is_ascii_alphabetic())
    })
}

fn path_id(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    format!("folder:{}", rel.to_string_lossy())
}

fn read_prefix(path: &Path, max: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut file = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

fn append_manager_saves(conn: &Connection, saves: &mut Vec<LibrarySave>) -> Result<(), CoreError> {
    for console in consoles::list_all(conn)? {
        if saves.len() >= MAX_ITEMS {
            break;
        }
        if console.kind == "playstation" || !console.engine_running {
            continue;
        }
        if console.environment.as_deref() == Some("host-preview") {
            continue;
        }
        let Ok(ip) = console.address.parse() else {
            continue;
        };
        let Ok(body) = probe::get_bytes(
            ip,
            console.port,
            "/v1/saves",
            Duration::from_millis(1200),
            256 * 1024,
        ) else {
            continue;
        };
        let Ok(parsed) = serde_json::from_slice::<ManagerSaves>(&body) else {
            continue;
        };
        for save in parsed.saves {
            if saves.len() >= MAX_ITEMS {
                break;
            }
            let title_id = save.title_id.filter(|value| !value.is_empty()).or_else(|| {
                save.title_name
                    .clone()
                    .filter(|value| sfo::looks_like_title_id(value))
            });
            let title_name = save
                .title_name
                .filter(|value| is_readable_name(value))
                .or_else(|| title_id.clone())
                .unwrap_or_else(|| save.id.clone());
            let cover = if save.has_cover.unwrap_or(false) {
                manager_cover(ip, console.port, &save.id)
            } else {
                manager_cover(ip, console.port, &save.id)
            };
            saves.push(LibrarySave {
                id: format!("manager:{}:{}", console.id, save.id),
                title_id,
                title_name,
                save_name: save.save_name.unwrap_or_else(|| save.id.clone()),
                platform: save.platform,
                source: format!("{}:{}", console.address, console.port),
                path: format!("http://{}:{}/", console.address, console.port),
                cover_data_url: cover,
                account_id: account_id_from_raw(save.account_id.as_deref()),
                seal: None,
                created_at: None,
                progress_percent: None,
                progress_chapter: None,
                save_description: None,
            });
        }
    }
    Ok(())
}

fn manager_cover(ip: std::net::Ipv4Addr, port: u16, save_id: &str) -> Option<String> {
    for rel in ["sce_sys/icon0.png", "icon0.png", "sce_sys/icon1.png"] {
        let path = format!("/v1/saves/{save_id}/files/{rel}");
        let Ok(bytes) = probe::get_bytes(
            ip,
            port,
            &path,
            Duration::from_millis(800),
            MAX_COVER_BYTES as usize,
        ) else {
            continue;
        };
        if let Some(mime) = image_mime(&bytes) {
            return Some(format!("data:{mime};base64,{}", b64(&bytes)));
        }
    }
    None
}

fn b64(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (a << 16) | (b << 8) | c;
        out.push(TABLE[((triple >> 18) & 63) as usize] as char);
        out.push(TABLE[((triple >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Inspect a dropped file or folder. A nested save is used when the drop
/// holds one PlayStation save. Anything else is rejected.
pub fn inspect_dropped(path: &str) -> Result<LibrarySave, CoreError> {
    let src = Path::new(path)
        .canonicalize()
        .map_err(|_| CoreError::InvalidSetting("That save could not be opened.".into()))?;
    if src.is_file() && is_save_image(&src) {
        let root = src.parent().unwrap_or(src.as_path());
        return save_from_image(root, &src);
    }
    if src.is_dir() && is_save_tree(&src) {
        return save_from_tree(src.parent().unwrap_or(src.as_path()), &src);
    }
    if src.is_dir() {
        let mut found = Vec::new();
        walk(&src, &src, 0, &mut found)?;
        if found.len() == 1 {
            return Ok(found.remove(0));
        }
        if found.len() > 1 {
            return Err(CoreError::InvalidSetting(
                "That folder has more than one save. Choose one save to share.".into(),
            ));
        }
    }
    Err(CoreError::InvalidSetting(
        "That is not a PlayStation save.".into(),
    ))
}

pub fn import_save(conn: &Connection, source: &str) -> Result<String, CoreError> {
    let settings = settings::load(conn)?;
    let Some(library) = settings.library_path.as_deref().filter(|value| !value.is_empty()) else {
        return Err(CoreError::InvalidSetting(
            "Choose a library folder before adding a save.".into(),
        ));
    };
    let root = Path::new(library)
        .canonicalize()
        .map_err(|_| CoreError::InvalidSetting("The library folder could not be opened.".into()))?;
    if !root.is_dir() {
        return Err(CoreError::InvalidSetting(
            "The library folder could not be opened.".into(),
        ));
    }
    let src = Path::new(source)
        .canonicalize()
        .map_err(|_| CoreError::InvalidSetting("That save could not be opened.".into()))?;
    if src == root || root.starts_with(&src) {
        return Err(CoreError::InvalidSetting(
            "Choose a save, not the folder that holds the library.".into(),
        ));
    }
    if src.is_file() && is_zip_file(&src) {
        let parent = if src.starts_with(&root) {
            src.parent().unwrap_or(&root).to_path_buf()
        } else {
            root.clone()
        };
        return import_archive(&src, &parent);
    }
    if src.starts_with(&root) {
        return Ok(src.to_string_lossy().into_owned());
    }
    let dest = unique_destination(&root, &src)?;
    if src.is_dir() {
        copy_tree(&src, &dest, 0).map_err(|_| {
            let _ = fs::remove_dir_all(&dest);
            CoreError::InvalidSetting("That save could not be copied.".into())
        })?;
    } else if src.is_file() {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|_| {
                CoreError::InvalidSetting("The library folder could not be opened.".into())
            })?;
        }
        fs::copy(&src, &dest).map_err(|_| CoreError::InvalidSetting("That save could not be copied.".into()))?;
    } else {
        return Err(CoreError::InvalidSetting("That save could not be opened.".into()));
    }
    Ok(dest.to_string_lossy().into_owned())
}

fn is_zip_file(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        || read_prefix(path, 4).is_some_and(|head| head.starts_with(b"PK\x03\x04"))
}

/// Unpack a zipped save into its own folder under `parent` and return the one
/// save inside it. The folder is removed when the archive is unsafe or holds
/// no save or more than one.
fn import_archive(src: &Path, parent: &Path) -> Result<String, CoreError> {
    let stem = src
        .file_stem()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("save");
    let dest = unique_folder(parent, stem)?;
    fs::create_dir_all(&dest)
        .map_err(|_| CoreError::InvalidSetting("The library folder could not be opened.".into()))?;
    let found = unpack_save_archive(src, &dest).and_then(|()| {
        let mut saves = Vec::new();
        walk(&dest, &dest, 0, &mut saves)?;
        match saves.len() {
            1 => Ok(saves.remove(0).path),
            0 => Err(CoreError::InvalidSetting(
                "That zip does not contain a PlayStation save.".into(),
            )),
            _ => Err(CoreError::InvalidSetting(
                "That zip has more than one save. Choose a zip with one save.".into(),
            )),
        }
    });
    if found.is_err() {
        let _ = fs::remove_dir_all(&dest);
    }
    found
}

fn unpack_save_archive(src: &Path, dest: &Path) -> Result<(), CoreError> {
    let unreadable = || CoreError::InvalidSetting("That zip could not be opened.".into());
    let file = fs::File::open(src).map_err(|_| unreadable())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| unreadable())?;
    if archive.len() > MAX_ARCHIVE_FILES {
        return Err(CoreError::InvalidSetting("That zip has too many files.".into()));
    }
    let mut written: u64 = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|_| unreadable())?;
        if entry.is_symlink() {
            continue;
        }
        let Some(rel) = entry.enclosed_name() else {
            return Err(CoreError::InvalidSetting("That zip has an unsafe file path.".into()));
        };
        // Finder adds resource forks under __MACOSX and .DS_Store files; neither belongs in a save.
        if rel.components().any(|part| {
            let part = part.as_os_str().to_string_lossy();
            part == "__MACOSX" || part == ".DS_Store"
        }) {
            continue;
        }
        let target = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|_| unreadable())?;
            continue;
        }
        if let Some(dir) = target.parent() {
            fs::create_dir_all(dir).map_err(|_| unreadable())?;
        }
        let budget = MAX_ARCHIVE_BYTES.saturating_sub(written);
        let mut out = fs::File::create(&target).map_err(|_| unreadable())?;
        let copied = std::io::copy(&mut (&mut entry).take(budget + 1), &mut out).map_err(|_| unreadable())?;
        if copied > budget {
            return Err(CoreError::InvalidSetting("That zip is too large to add.".into()));
        }
        written += copied;
    }
    Ok(())
}

fn unique_folder(parent: &Path, name: &str) -> Result<PathBuf, CoreError> {
    let direct = parent.join(name);
    if !direct.exists() {
        return Ok(direct);
    }
    for index in 2..100 {
        let candidate = parent.join(format!("{name} {index}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CoreError::InvalidSetting(
        "The library folder already has that save.".into(),
    ))
}

fn unique_destination(root: &Path, source: &Path) -> Result<PathBuf, CoreError> {
    let name = source
        .file_name()
        .ok_or_else(|| CoreError::InvalidSetting("That save could not be opened.".into()))?;
    let direct = root.join(name);
    if !direct.exists() {
        return Ok(direct);
    }
    let stem = source
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("save");
    let ext = source
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    for index in 2..100 {
        let candidate = root.join(format!("{stem} {index}{ext}"));
        if !candidate.exists() {
            return Ok(candidate);
        }
    }
    Err(CoreError::InvalidSetting(
        "The library folder already has that save.".into(),
    ))
}

fn copy_tree(src: &Path, dest: &Path, depth: usize) -> Result<(), std::io::Error> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let child = dest.join(entry.file_name());
        if file_type.is_dir() {
            copy_tree(&path, &child, depth + 1)?;
        } else if file_type.is_file() {
            fs::copy(&path, &child)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db;
    use crate::core::settings::{self, DesktopSettings};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("velocity-library-{stamp}-{n}"));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_sfo(path: &Path) {
        let keys = b"TITLE\0TITLE_ID\0PARAMS\0";
        let title = b"Library Game\0";
        let title_id = b"sd\0";
        let params = b"xxxxPPSA01547yyyyGTA TEST\0";
        let key_off = 20 + 48;
        let data_off = key_off + keys.len() as u32;
        let mut out = vec![0u8; data_off as usize];
        out[..4].copy_from_slice(b"\x00PSF");
        out[8..12].copy_from_slice(&key_off.to_le_bytes());
        out[12..16].copy_from_slice(&data_off.to_le_bytes());
        out[16..20].copy_from_slice(&3u32.to_le_bytes());
        let entries = [
            (0u16, title.len() as u32, 0u32),
            (6u16, title_id.len() as u32, title.len() as u32),
            (
                15u16,
                params.len() as u32,
                (title.len() + title_id.len()) as u32,
            ),
        ];
        for (i, (key_rel, data_len, data_rel)) in entries.iter().enumerate() {
            let idx = 20 + i * 16;
            out[idx..idx + 2].copy_from_slice(&key_rel.to_le_bytes());
            out[idx + 3] = 0x02;
            out[idx + 4..idx + 8].copy_from_slice(&data_len.to_le_bytes());
            out[idx + 8..idx + 12].copy_from_slice(&data_rel.to_le_bytes());
        }
        out[key_off as usize..].copy_from_slice(keys);
        out.extend_from_slice(title);
        out.extend_from_slice(title_id);
        out.extend_from_slice(params);
        fs::create_dir_all(path.parent().expect("parent")).expect("sce_sys");
        fs::write(path, out).expect("write sfo");
    }

    #[test]
    fn scans_tree_for_ppsa_and_cover() {
        let root = temp_dir();
        let save = root.join("slot");
        write_sfo(&save.join("sce_sys").join("param.sfo"));
        fs::write(
            save.join("sce_sys").join("icon0.png"),
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 1, 2, 3],
        )
        .expect("cover");
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(root.to_string_lossy().into_owned()),
                backup_path: None,
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        let saves = list(&conn).expect("list");
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].title_id.as_deref(), Some("PPSA01547"));
        assert_eq!(saves[0].title_name, "Library Game");
        assert_eq!(saves[0].seal.as_deref(), Some("decrypted"));
        assert!(
            saves[0]
                .cover_data_url
                .as_deref()
                .is_some_and(|url| url.starts_with("data:image/png;base64,"))
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn encrypted_image_uses_parent_ppsa_folder() {
        let root = temp_dir();
        let title = root.join("PPSA01547");
        fs::create_dir_all(&title).expect("title dir");
        fs::write(title.join("sdimg_SAVEDATA1"), [0x02, 0, 0, 0, 1, 2, 3, 4]).expect("image");
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(root.to_string_lossy().into_owned()),
                backup_path: None,
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        let saves = list(&conn).expect("list");
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].title_id.as_deref(), Some("PPSA01547"));
        assert_eq!(saves[0].save_name, "SAVEDATA1");
        assert!(saves[0].seal.is_none());
        assert!(saves[0].cover_data_url.is_none());
        assert!(saves[0].account_id.is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn usb_account_folder_is_kept_on_the_save() {
        let root = temp_dir();
        let account = root.join("7DA5D3A13D647329").join("PPSA01547");
        fs::create_dir_all(&account).expect("account dir");
        fs::write(account.join("sdimg_SAVEDATA1"), [0x02, 0, 0, 0, 1, 2, 3, 4]).expect("image");
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(root.to_string_lossy().into_owned()),
                backup_path: None,
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        let saves = list(&conn).expect("list");
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].account_id.as_deref(), Some("7da5d3a13d647329"));
        assert_eq!(
            account_id_from_raw(Some("1")).as_deref(),
            Some("0000000000000001")
        );
        assert!(account_id_from_raw(Some("not-an-id")).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn sealed_image_is_tagged_and_a_zip_is_not() {
        let root = temp_dir();
        let mut ps5 = vec![0x02u8];
        ps5.resize(2048, 0);
        let mut ps4 = vec![0x01u8];
        ps4.resize(2048, 0);
        let mut zip = b"PK\x03\x04".to_vec();
        zip.resize(2048, 0);
        fs::write(root.join("sdimg_SEALED"), &ps5).expect("ps5 image");
        fs::write(root.join("sdimg_PS4"), &ps4).expect("ps4 image");
        fs::write(root.join("sdimg_ARCHIVE.zip"), &zip).expect("zip");
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(root.to_string_lossy().into_owned()),
                backup_path: None,
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        let saves = list(&conn).expect("list");
        let seal = |name: &str| {
            saves
                .iter()
                .find(|save| save.save_name == name)
                .and_then(|save| save.seal.clone())
        };
        assert_eq!(seal("SEALED").as_deref(), Some("encrypted"));
        assert_eq!(seal("PS4").as_deref(), Some("encrypted"));
        assert!(seal("ARCHIVE.zip").is_none());
        assert!(saves
            .iter()
            .find(|save| save.save_name == "SEALED")
            .and_then(|save| save.created_at)
            .is_some());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn import_copies_a_save_into_the_library() {
        let library = temp_dir();
        let outside = temp_dir();
        fs::write(outside.join("sdimg_SLOT"), b"image").expect("source");
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(library.to_string_lossy().into_owned()),
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        let copied = import_save(&conn, outside.join("sdimg_SLOT").to_str().expect("path")).expect("import");
        let root = library.canonicalize().expect("library");
        assert!(Path::new(&copied).starts_with(&root));
        assert_eq!(fs::read(&copied).expect("read"), b"image");
        let again = import_save(&conn, &copied).expect("already in library");
        assert_eq!(again, copied);
        let _ = fs::remove_dir_all(library);
        let _ = fs::remove_dir_all(outside);
    }

    fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(fs::File::create(path).expect("zip file"));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in files {
            zip.start_file(*name, options).expect("start");
            zip.write_all(bytes).expect("write");
        }
        zip.finish().expect("finish");
    }

    fn library_conn(library: &Path) -> Connection {
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        db::migrate(&conn).expect("migrate");
        settings::update(
            &conn,
            DesktopSettings {
                library_path: Some(library.to_string_lossy().into_owned()),
                ..DesktopSettings::default()
            },
        )
        .expect("settings");
        conn
    }

    #[test]
    fn import_unpacks_a_zipped_save_folder() {
        let library = temp_dir();
        let outside = temp_dir();
        let zip_path = outside.join("SAVEDATASARC0000-decrypted.zip");
        write_zip(
            &zip_path,
            &[
                ("SAVEDATASARC0000-decrypted/sce_sys/param.sfo", b"\x00PSF"),
                ("SAVEDATASARC0000-decrypted/SARC0000", b"SAVE"),
                ("SAVEDATASARC0000-decrypted/vty.json", b"{}"),
                ("__MACOSX/SAVEDATASARC0000-decrypted/._SARC0000", b"fork"),
            ],
        );
        fs::create_dir_all(library.join("SAVEDATASARC0000-decrypted")).expect("taken name");
        let conn = library_conn(&library);
        let imported = import_save(&conn, zip_path.to_str().expect("path")).expect("import zip");
        let imported = Path::new(&imported);
        let root = library.canonicalize().expect("library");
        assert!(imported.starts_with(root.join("SAVEDATASARC0000-decrypted 2")));
        assert!(imported.ends_with("SAVEDATASARC0000-decrypted"));
        assert_eq!(fs::read(imported.join("SARC0000")).expect("save"), b"SAVE");
        assert!(imported.join("sce_sys").join("param.sfo").is_file());
        assert!(!root.join("SAVEDATASARC0000-decrypted 2").join("__MACOSX").exists());
        assert!(zip_path.is_file());

        let flat = outside.join("save-tree.zip");
        write_zip(&flat, &[("sce_sys/param.sfo", b"\x00PSF"), ("PS5IMAGE", b"IMG"), ("vty.json", b"{}")]);
        let imported = import_save(&conn, flat.to_str().expect("path")).expect("import flat zip");
        assert_eq!(Path::new(&imported), root.join("save-tree"));
        assert_eq!(fs::read(root.join("save-tree").join("PS5IMAGE")).expect("image"), b"IMG");
        let _ = fs::remove_dir_all(library);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn import_refuses_a_zip_without_one_safe_save() {
        let library = temp_dir();
        let outside = temp_dir();
        let conn = library_conn(&library);

        let empty = outside.join("notes.zip");
        write_zip(&empty, &[("readme.txt", b"hi")]);
        let err = import_save(&conn, empty.to_str().expect("path")).unwrap_err();
        assert!(err.to_string().contains("does not contain"));
        assert!(!library.join("notes").exists());

        let unsafe_zip = outside.join("escape.zip");
        write_zip(&unsafe_zip, &[("../outside.txt", b"x"), ("sce_sys/param.sfo", b"\x00PSF")]);
        let err = import_save(&conn, unsafe_zip.to_str().expect("path")).unwrap_err();
        assert!(err.to_string().contains("unsafe"));
        assert!(!library.join("escape").exists());
        assert!(!library.parent().expect("parent").join("outside.txt").exists());

        let two = outside.join("two.zip");
        write_zip(&two, &[("a/sce_sys/param.sfo", b"\x00PSF"), ("b/sce_sys/param.sfo", b"\x00PSF")]);
        let err = import_save(&conn, two.to_str().expect("path")).unwrap_err();
        assert!(err.to_string().contains("more than one"));
        let _ = fs::remove_dir_all(library);
        let _ = fs::remove_dir_all(outside);
    }
}

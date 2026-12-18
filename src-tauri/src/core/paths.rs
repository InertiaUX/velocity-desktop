use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::error::CoreError;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub modules_dir: PathBuf,
    pub engine_dir: PathBuf,
}

impl AppPaths {
    pub fn from_app(app: &AppHandle) -> Result<Self, CoreError> {
        let data_dir = app
            .path()
            .app_local_data_dir()
            .map_err(|err| CoreError::InvalidPath(err.to_string()))?;
        Ok(Self::from_data_dir(data_dir))
    }

    pub fn from_data_dir(data_dir: PathBuf) -> Self {
        let db_path = data_dir.join("velocity.db");
        let modules_dir = data_dir.join("modules");
        let engine_dir = data_dir.join("engine");
        Self {
            data_dir,
            db_path,
            modules_dir,
            engine_dir,
        }
    }

    pub fn ensure(&self) -> Result<(), CoreError> {
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.modules_dir)?;
        fs::create_dir_all(&self.engine_dir)?;
        Ok(())
    }
}

pub fn require_existing_dir(path: &str) -> Result<PathBuf, CoreError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidPath(
            "Choose a folder before saving this path.".into(),
        ));
    }

    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() {
        return Err(CoreError::InvalidPath(
            "Folder paths must be absolute.".into(),
        ));
    }

    let canonical = candidate.canonicalize().map_err(|_| {
        CoreError::InvalidPath("That folder does not exist or cannot be opened.".into())
    })?;

    if !canonical.is_dir() {
        return Err(CoreError::InvalidPath(
            "The selected path is not a folder.".into(),
        ));
    }

    Ok(canonical)
}

pub fn path_to_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Extra room kept free for manifests and the last writes of a download.
pub const DOWNLOAD_HEADROOM: u64 = 8 * 1024 * 1024;

pub fn available_bytes(path: &Path) -> Result<u64, CoreError> {
    let mut current = path;
    loop {
        if current.exists() {
            return volume_available_bytes(current);
        }
        current = current.parent().ok_or_else(|| {
            CoreError::InvalidPath("Velocity could not find that folder's drive.".into())
        })?;
    }
}

pub fn format_bytes(size: u64) -> String {
    if size < 1024 {
        return format!("{size} B");
    }
    if size < 1024 * 1024 {
        return format!("{:.1} KB", size as f64 / 1024.0);
    }
    if size < 1024 * 1024 * 1024 {
        return format!("{:.1} MB", size as f64 / (1024.0 * 1024.0));
    }
    format!("{:.1} GB", size as f64 / (1024.0 * 1024.0 * 1024.0))
}

pub fn download_space_message(path: &Path, needed: u64, free: u64) -> String {
    format!(
        "The backup folder {} has {} free. These saves need {}. Free up space on that drive, or choose a different backup folder that has enough room.",
        path.display(),
        format_bytes(free),
        format_bytes(needed),
    )
}

pub fn require_download_space(path: &Path, payload: u64) -> Result<(), CoreError> {
    let needed = payload.saturating_add(DOWNLOAD_HEADROOM);
    let free = available_bytes(path)?;
    if free < needed {
        return Err(CoreError::InvalidPath(download_space_message(
            path, needed, free,
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn volume_available_bytes(path: &Path) -> Result<u64, CoreError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let raw = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        CoreError::InvalidPath("That folder path cannot be checked for free space.".into())
    })?;
    let mut buf = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    let rc = unsafe { libc::statvfs(raw.as_ptr(), buf.as_mut_ptr()) };
    if rc != 0 {
        return Err(CoreError::Io(std::io::Error::last_os_error()));
    }
    let buf = unsafe { buf.assume_init() };
    let block = if buf.f_frsize > 0 {
        buf.f_frsize as u64
    } else {
        buf.f_bsize as u64
    };
    Ok(buf.f_bavail as u64 * block)
}

#[cfg(windows)]
fn volume_available_bytes(path: &Path) -> Result<u64, CoreError> {
    use std::os::windows::ffi::OsStrExt;

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut free = 0u64;
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(CoreError::Io(std::io::Error::last_os_error()));
    }
    Ok(free)
}

#[cfg(not(any(unix, windows)))]
fn volume_available_bytes(_path: &Path) -> Result<u64, CoreError> {
    Err(CoreError::InvalidPath(
        "Velocity cannot check free space on this system.".into(),
    ))
}

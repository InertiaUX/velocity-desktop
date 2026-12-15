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
        Self { data_dir, db_path }
    }

    pub fn ensure(&self) -> Result<(), CoreError> {
        fs::create_dir_all(&self.data_dir)?;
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

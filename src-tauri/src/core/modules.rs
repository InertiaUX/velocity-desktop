//! Local Velocity Connect modules.
//!
//! Desktop creates a `modules` folder in app data. A module is copied there
//! only after the manifest hashes match. Developer modules need a third-party
//! confirm before install.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

use super::paths::{self, path_to_string};
use crate::error::CoreError;

pub const COMMUNITY_ID: &str = "community";
const MANIFEST_NAME: &str = "velocity-module.json";
const FIRST_PARTY_AUTHORS: &[&str] = &["InertiaUX", "Velocity", "Inertia Interactive"];
const HOST_PERMISSIONS: &[&str] = &["panel", "storage"];
const MAX_FILES: usize = 32;
const MAX_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleInspect {
    pub path: String,
    pub id: String,
    pub name: String,
    pub module_version: String,
    pub min_desktop: String,
    pub author: String,
    pub summary: String,
    pub permissions: Vec<String>,
    pub third_party: bool,
    pub already_installed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModule {
    pub id: String,
    pub name: String,
    pub module_version: String,
    pub author: String,
    pub summary: String,
    pub permissions: Vec<String>,
    pub third_party: bool,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModulesFolder {
    pub path: String,
    pub modules: Vec<InstalledModule>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format: String,
    version: u32,
    id: String,
    name: String,
    module_version: String,
    min_desktop: String,
    author: String,
    summary: String,
    entry: String,
    permissions: Vec<String>,
    files: Vec<ManifestFile>,
    #[serde(default)]
    hosts: Option<Vec<String>>,
    #[serde(default)]
    secrets: Option<Vec<ManifestSecret>>,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    path: String,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct ManifestSecret {
    id: String,
    label: String,
}

pub fn ensure_folder(modules_dir: &Path) -> Result<(), CoreError> {
    fs::create_dir_all(modules_dir)?;
    Ok(())
}

pub fn folder(modules_dir: &Path) -> Result<ModulesFolder, CoreError> {
    ensure_folder(modules_dir)?;
    Ok(ModulesFolder {
        path: path_to_string(modules_dir),
        modules: list(modules_dir)?,
    })
}

pub fn list(modules_dir: &Path) -> Result<Vec<InstalledModule>, CoreError> {
    ensure_folder(modules_dir)?;
    let mut modules = Vec::new();
    for entry in fs::read_dir(modules_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if let Ok(inspect) = inspect_dir(modules_dir, &path) {
            modules.push(InstalledModule {
                id: inspect.id,
                name: inspect.name,
                module_version: inspect.module_version,
                author: inspect.author,
                summary: inspect.summary,
                permissions: inspect.permissions,
                third_party: inspect.third_party,
                path: inspect.path,
            });
        }
    }
    modules.sort_by(|left, right| left.name.to_lowercase().cmp(&right.name.to_lowercase()));
    Ok(modules)
}

pub fn inspect_folder(modules_dir: &Path, path: &str) -> Result<ModuleInspect, CoreError> {
    let source = paths::require_existing_dir(path)?;
    inspect_dir(modules_dir, &source)
}

pub fn install_folder(
    modules_dir: &Path,
    path: &str,
    accepted_third_party_warning: bool,
) -> Result<InstalledModule, CoreError> {
    let inspect = inspect_folder(modules_dir, path)?;
    if inspect.third_party && !accepted_third_party_warning {
        return Err(CoreError::InvalidSetting(
            "Confirm that this module comes from a third party before installing it.".into(),
        ));
    }
    refuse_unsupported_permissions(&inspect.permissions)?;

    let source = PathBuf::from(&inspect.path);
    let dest = modules_dir.join(&inspect.id);
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::create_dir_all(&dest)?;

    let manifest_src = source.join(MANIFEST_NAME);
    fs::copy(&manifest_src, dest.join(MANIFEST_NAME))?;
    let manifest = read_manifest(&source)?;
    for file in &manifest.files {
        let from = source.join(&file.path);
        let to = dest.join(&file.path);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(&from, &to)?;
        let copied = sha256_file(&to)?;
        if copied != file.sha256.to_ascii_lowercase() {
            let _ = fs::remove_dir_all(&dest);
            return Err(CoreError::InvalidSetting(format!(
                "{} changed while it was being installed.",
                file.path
            )));
        }
    }

    Ok(InstalledModule {
        id: inspect.id,
        name: inspect.name,
        module_version: inspect.module_version,
        author: inspect.author,
        summary: inspect.summary,
        permissions: inspect.permissions,
        third_party: inspect.third_party,
        path: path_to_string(&dest),
    })
}

pub fn is_installed(modules_dir: &Path, id: &str) -> bool {
    if !safe_id(id) {
        return false;
    }
    let path = modules_dir.join(id);
    inspect_dir(modules_dir, &path)
        .map(|inspect| inspect.id == id)
        .unwrap_or(false)
}

pub fn require_installed(modules_dir: &Path, id: &str, message: &str) -> Result<(), CoreError> {
    if is_installed(modules_dir, id) {
        Ok(())
    } else {
        Err(CoreError::InvalidSetting(message.into()))
    }
}

pub fn community_source_dir(app: &AppHandle) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(resource) = app.path().resource_dir() {
        candidates.push(resource.join("modules").join(COMMUNITY_ID));
        candidates.push(resource.join(COMMUNITY_ID));
        candidates.push(resource.join("modules").join(COMMUNITY_ID).join(COMMUNITY_ID));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("modules")
            .join(COMMUNITY_ID),
    );
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("modules").join(COMMUNITY_ID));
            candidates.push(dir.join("../Resources/modules").join(COMMUNITY_ID));
        }
    }
    candidates
        .into_iter()
        .find(|path| path.join(MANIFEST_NAME).is_file())
        .and_then(|path| path.canonicalize().ok().or(Some(path)))
}

pub fn uninstall(modules_dir: &Path, id: &str) -> Result<(), CoreError> {
    if !safe_id(id) {
        return Err(CoreError::InvalidSetting("That module id is not valid.".into()));
    }
    let dest = modules_dir.join(id);
    if !dest.is_dir() {
        return Err(CoreError::InvalidSetting(
            "That module is not installed.".into(),
        ));
    }
    let canonical_root = modules_dir.canonicalize()?;
    let canonical_dest = dest.canonicalize()?;
    if !canonical_dest.starts_with(&canonical_root) {
        return Err(CoreError::InvalidPath(
            "That module folder is outside the Velocity modules folder.".into(),
        ));
    }
    fs::remove_dir_all(canonical_dest)?;
    Ok(())
}

fn inspect_dir(modules_dir: &Path, source: &Path) -> Result<ModuleInspect, CoreError> {
    let manifest = read_manifest(source)?;
    validate_manifest(source, &manifest)?;
    let third_party = !is_first_party(&manifest.author);
    let installed = modules_dir.join(&manifest.id);
    Ok(ModuleInspect {
        path: path_to_string(source),
        id: manifest.id,
        name: manifest.name,
        module_version: manifest.module_version,
        min_desktop: manifest.min_desktop,
        author: manifest.author,
        summary: manifest.summary,
        permissions: manifest.permissions,
        third_party,
        already_installed: installed.is_dir(),
    })
}

fn read_manifest(source: &Path) -> Result<Manifest, CoreError> {
    let path = source.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path).map_err(|_| {
        CoreError::InvalidSetting("That folder does not contain velocity-module.json.".into())
    })?;
    serde_json::from_str(&text).map_err(|_| {
        CoreError::InvalidSetting("velocity-module.json is not a valid module manifest.".into())
    })
}

fn validate_manifest(source: &Path, manifest: &Manifest) -> Result<(), CoreError> {
    if manifest.format != "velocity-module" || manifest.version != 1 {
        return Err(CoreError::InvalidSetting(
            "This folder is not a Velocity Connect module.".into(),
        ));
    }
    if !safe_id(&manifest.id) {
        return Err(CoreError::InvalidSetting("That module id is not valid.".into()));
    }
    if manifest.name.trim().is_empty() || manifest.author.trim().is_empty() {
        return Err(CoreError::InvalidSetting(
            "The module manifest needs a name and author.".into(),
        ));
    }
    if manifest.permissions.is_empty() || !manifest.permissions.iter().any(|item| item == "panel") {
        return Err(CoreError::InvalidSetting(
            "The module manifest must include the panel permission.".into(),
        ));
    }
    if manifest.permissions.iter().any(|item| item == "network")
        && manifest.hosts.as_ref().map(|hosts| hosts.is_empty()).unwrap_or(true)
    {
        return Err(CoreError::InvalidSetting(
            "A network module must list the hosts it can reach.".into(),
        ));
    }
    if manifest.permissions.iter().any(|item| item == "secrets")
        && manifest
            .secrets
            .as_ref()
            .map(|secrets| secrets.is_empty())
            .unwrap_or(true)
    {
        return Err(CoreError::InvalidSetting(
            "A secrets module must list the secret fields it needs.".into(),
        ));
    }
    if let Some(secrets) = &manifest.secrets {
        for secret in secrets {
            if secret.id.trim().is_empty() || secret.label.trim().is_empty() {
                return Err(CoreError::InvalidSetting(
                    "Each secret field needs an id and a label.".into(),
                ));
            }
        }
    }
    if manifest.files.is_empty() || manifest.files.len() > MAX_FILES {
        return Err(CoreError::InvalidSetting(
            "The module file list is missing or too large.".into(),
        ));
    }
    if !safe_relpath(&manifest.entry) {
        return Err(CoreError::InvalidPath(
            "The module entry path is not valid.".into(),
        ));
    }

    let mut total = 0u64;
    let mut saw_entry = false;
    for file in &manifest.files {
        if !safe_relpath(&file.path) {
            return Err(CoreError::InvalidPath(format!(
                "{} is not a valid module file path.",
                file.path
            )));
        }
        if file.path == manifest.entry {
            saw_entry = true;
        }
        let path = source.join(&file.path);
        if !path.is_file() {
            return Err(CoreError::InvalidSetting(format!(
                "{} is missing from the module folder.",
                file.path
            )));
        }
        let digest = sha256_file(&path)?;
        if digest != file.sha256.to_ascii_lowercase() {
            return Err(CoreError::InvalidSetting(format!(
                "{} does not match the listed hash.",
                file.path
            )));
        }
        total = total.saturating_add(path.metadata()?.len());
    }
    if !saw_entry {
        return Err(CoreError::InvalidSetting(
            "The module entry file must be listed in the manifest.".into(),
        ));
    }
    if total > MAX_BYTES {
        return Err(CoreError::InvalidSetting(
            "That module folder is larger than Velocity will install.".into(),
        ));
    }
    Ok(())
}

fn refuse_unsupported_permissions(permissions: &[String]) -> Result<(), CoreError> {
    let unsupported: Vec<&str> = permissions
        .iter()
        .map(String::as_str)
        .filter(|item| !HOST_PERMISSIONS.contains(item))
        .collect();
    if unsupported.is_empty() {
        return Ok(());
    }
    Err(CoreError::InvalidSetting(format!(
        "This Desktop build can install modules that use panel and storage. It cannot install a module that asks for {}.",
        unsupported.join(", ")
    )))
}

fn is_first_party(author: &str) -> bool {
    FIRST_PARTY_AUTHORS
        .iter()
        .any(|name| author.trim().eq_ignore_ascii_case(name))
}

fn safe_id(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    value.len() >= 2
        && value.len() <= 63
        && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

fn safe_relpath(value: &str) -> bool {
    if value.is_empty() || value.starts_with('/') || value.contains('\\') {
        return false;
    }
    Path::new(value)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
}

fn sha256_file(path: &Path) -> Result<String, CoreError> {
    let bytes = fs::read(path)?;
    let digest = Sha256::digest(bytes);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("velocity-modules-{label}-{stamp}-{n}"));
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn write_module(dir: &Path, id: &str, author: &str, body: &str) {
        fs::create_dir_all(dir).expect("module dir");
        fs::write(dir.join("index.html"), body).expect("html");
        fs::write(dir.join("README.md"), "Sample module.\n").expect("readme");
        fs::write(dir.join("LICENSE"), "MIT\n").expect("license");
        let html = sha256_file(&dir.join("index.html")).expect("html hash");
        let readme = sha256_file(&dir.join("README.md")).expect("readme hash");
        let license = sha256_file(&dir.join("LICENSE")).expect("license hash");
        let manifest = format!(
            r#"{{
  "format": "velocity-module",
  "version": 1,
  "id": "{id}",
  "name": "Demo Module",
  "moduleVersion": "0.1.0",
  "minDesktop": "0.2.0",
  "author": "{author}",
  "summary": "A test module.",
  "entry": "index.html",
  "permissions": ["panel", "storage"],
  "files": [
    {{ "path": "index.html", "sha256": "{html}" }},
    {{ "path": "README.md", "sha256": "{readme}" }},
    {{ "path": "LICENSE", "sha256": "{license}" }}
  ]
}}"#
        );
        fs::write(dir.join(MANIFEST_NAME), manifest).expect("manifest");
    }

    #[test]
    fn creates_the_modules_folder() {
        let data = temp_dir("root");
        let modules = data.join("modules");
        ensure_folder(&modules).expect("folder");
        assert!(modules.is_dir());
    }

    #[test]
    fn third_party_install_needs_the_warning() {
        let data = temp_dir("warn");
        let modules = data.join("modules");
        ensure_folder(&modules).expect("folder");
        let source = data.join("author-module");
        write_module(&source, "chat-demo", "Someone Else", "<p>hi</p>");

        let inspect = inspect_folder(&modules, source.to_str().unwrap()).expect("inspect");
        assert!(inspect.third_party);

        let blocked = install_folder(&modules, source.to_str().unwrap(), false);
        assert!(blocked.is_err());
        assert!(!modules.join("chat-demo").exists());

        let installed =
            install_folder(&modules, source.to_str().unwrap(), true).expect("install");
        assert_eq!(installed.id, "chat-demo");
        assert!(modules.join("chat-demo").join("index.html").is_file());
    }

    #[test]
    fn first_party_install_does_not_need_the_third_party_flag() {
        let data = temp_dir("first");
        let modules = data.join("modules");
        ensure_folder(&modules).expect("folder");
        let source = data.join("sample-notes");
        write_module(&source, "sample-notes", "InertiaUX", "<p>notes</p>");
        let installed =
            install_folder(&modules, source.to_str().unwrap(), false).expect("install");
        assert!(!installed.third_party);
    }

    #[test]
    fn rejects_a_hash_mismatch() {
        let data = temp_dir("hash");
        let modules = data.join("modules");
        let source = data.join("broken");
        write_module(&source, "broken-mod", "Someone Else", "<p>ok</p>");
        fs::write(source.join("index.html"), "<p>changed</p>").expect("tamper");
        let result = inspect_folder(&modules, source.to_str().unwrap());
        assert!(result.is_err());
    }

    #[test]
    fn shipped_community_module_inspects() {
        let data = temp_dir("community");
        let modules = data.join("modules");
        ensure_folder(&modules).expect("folder");
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("modules")
            .join("community");
        let inspect = inspect_folder(&modules, source.to_str().unwrap()).expect("inspect");
        assert_eq!(inspect.id, COMMUNITY_ID);
        assert!(!inspect.third_party);
        let installed =
            install_folder(&modules, source.to_str().unwrap(), false).expect("install");
        assert_eq!(installed.id, COMMUNITY_ID);
        assert!(is_installed(&modules, COMMUNITY_ID));
    }

    #[test]
    fn community_is_off_until_the_module_is_installed() {
        let data = temp_dir("off");
        let modules = data.join("modules");
        ensure_folder(&modules).expect("folder");
        assert!(!is_installed(&modules, COMMUNITY_ID));
        let blocked = require_installed(
            &modules,
            COMMUNITY_ID,
            "Install the Community module from Settings.",
        );
        assert!(blocked.is_err());
    }
}

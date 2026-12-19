//! GitHub App device-flow Connect for Community share.
//!
//! Tokens stay in the OS keychain. The public Client ID can ship in Desktop.
//! A client secret never lives on this computer.

use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use keyring::Entry;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

const SERVICE: &str = "com.inertinteractive.velocity.desktop";
const ACCOUNT: &str = "github-connect";
const USER_AGENT: &str = "Velocity-Desktop";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const API: &str = "https://api.github.com";
const SAVES_REPO: &str = "velocity-saves";

/// Public VelocitySaves GitHub App Client ID (ships in Desktop; not a secret).
const DEFAULT_CLIENT_ID: &str = "Iv23li97aifzW1EkcoyS";
/// Public app slug for https://github.com/apps/velocitysaves
const DEFAULT_APP_SLUG: &str = "velocitysaves";

/// Public GitHub App Client ID. Override at compile time with
/// `VELOCITY_GITHUB_APP_CLIENT_ID`.
fn client_id() -> Option<&'static str> {
    option_env!("VELOCITY_GITHUB_APP_CLIENT_ID")
        .filter(|value| !value.is_empty())
        .or(Some(DEFAULT_CLIENT_ID))
}

/// Public GitHub App slug used for the install page. Override with
/// `VELOCITY_GITHUB_APP_SLUG`.
fn app_slug() -> Option<&'static str> {
    option_env!("VELOCITY_GITHUB_APP_SLUG")
        .filter(|value| !value.is_empty())
        .or(Some(DEFAULT_APP_SLUG))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubAccount {
    pub connected: bool,
    pub configured: bool,
    pub username: Option<String>,
    pub install_url: Option<String>,
    pub installed: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubDeviceStart {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
    pub install_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubDeviceStatus {
    pub state: String,
    pub user_code: Option<String>,
    pub verification_uri: Option<String>,
    pub username: Option<String>,
    pub install_url: Option<String>,
    pub installed: Option<bool>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredTokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: Option<u64>,
    username: String,
}

#[derive(Debug, Deserialize)]
struct DeviceCodeReply {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Debug, Deserialize)]
struct TokenReply {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubUser {
    login: String,
}

#[derive(Debug, Deserialize)]
struct InstallationsPage {
    installations: Vec<Installation>,
}

#[derive(Debug, Deserialize)]
struct Installation {
    app_slug: Option<String>,
    account: InstallationAccount,
}

#[derive(Debug, Deserialize)]
struct InstallationAccount {
    login: String,
}

struct PendingDevice {
    device_code: String,
    user_code: String,
    verification_uri: String,
    interval: u64,
    deadline: Instant,
    state: String,
    username: Option<String>,
    installed: Option<bool>,
    error: Option<String>,
}

fn pending() -> &'static Mutex<Option<PendingDevice>> {
    static PENDING: OnceLock<Mutex<Option<PendingDevice>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(None))
}

fn http() -> Result<reqwest::blocking::Client, CoreError> {
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .build()
        .map_err(|_| CoreError::Probe("Velocity could not start a GitHub request.".into()))
}

fn require_client_id() -> Result<&'static str, CoreError> {
    client_id().ok_or_else(|| {
        CoreError::InvalidSetting(
            "GitHub Connect needs a VelocitySaves Client ID."
                .into(),
        )
    })
}

fn install_url() -> Option<String> {
    app_slug().map(|slug| format!("https://github.com/apps/{slug}/installations/new"))
}

fn entry() -> Result<Entry, CoreError> {
    Entry::new(SERVICE, ACCOUNT)
        .map_err(|_| CoreError::Probe("Velocity could not open the OS keychain.".into()))
}

fn token_cache() -> &'static Mutex<Option<Option<StoredTokens>>> {
    static CACHE: OnceLock<Mutex<Option<Option<StoredTokens>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn load_tokens() -> Result<Option<StoredTokens>, CoreError> {
    if let Ok(guard) = token_cache().lock() {
        if let Some(cached) = guard.as_ref() {
            return Ok(cached.clone());
        }
    }
    let loaded = match entry()?.get_password() {
        Ok(value) => serde_json::from_str(&value)
            .map(Some)
            .map_err(|_| CoreError::Probe("The saved GitHub login was not readable.".into()))?,
        Err(keyring::Error::NoEntry) => None,
        Err(_) => {
            return Err(CoreError::Probe(
                "Velocity could not read the GitHub login from the OS keychain.".into(),
            ));
        }
    };
    if let Ok(mut guard) = token_cache().lock() {
        *guard = Some(loaded.clone());
    }
    Ok(loaded)
}

fn save_tokens(tokens: &StoredTokens) -> Result<(), CoreError> {
    let value = serde_json::to_string(tokens)
        .map_err(|_| CoreError::Probe("The GitHub login could not be saved.".into()))?;
    entry()?
        .set_password(&value)
        .map_err(|_| CoreError::Probe("Velocity could not save the GitHub login in the OS keychain.".into()))?;
    if let Ok(mut guard) = token_cache().lock() {
        *guard = Some(Some(tokens.clone()));
    }
    Ok(())
}

fn clear_tokens() -> Result<(), CoreError> {
    match entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {
            if let Ok(mut guard) = token_cache().lock() {
                *guard = Some(None);
            }
            Ok(())
        }
        Err(_) => Err(CoreError::Probe(
            "Velocity could not remove the GitHub login from the OS keychain.".into(),
        )),
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

fn access_token() -> Result<String, CoreError> {
    let Some(mut tokens) = load_tokens()? else {
        return Err(CoreError::InvalidSetting(
            "Connect GitHub in Settings before sharing a save.".into(),
        ));
    };
    let needs_refresh = tokens
        .expires_at
        .map(|expires| now_secs() + 120 >= expires)
        .unwrap_or(false);
    if needs_refresh {
        tokens = refresh_tokens(tokens)?;
    }
    Ok(tokens.access_token)
}

fn refresh_tokens(current: StoredTokens) -> Result<StoredTokens, CoreError> {
    let client_id = require_client_id()?;
    let refresh = current.refresh_token.as_deref().ok_or_else(|| {
        CoreError::InvalidSetting("Connect GitHub again. The saved login has no refresh token.".into())
    })?;
    let client = http()?;
    let reply: TokenReply = client
        .post(TOKEN_URL)
        .header("Accept", "application/json")
        .form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
        ])
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not refresh the Velocity login.".into()))?
        .json()
        .map_err(|_| CoreError::Probe("GitHub returned an unreadable refresh reply.".into()))?;
    if let Some(error) = reply.error {
        let _ = clear_tokens();
        return Err(CoreError::Probe(
            reply
                .error_description
                .unwrap_or_else(|| format!("GitHub refresh failed ({error}).")),
        ));
    }
    let access = reply.access_token.ok_or_else(|| {
        CoreError::Probe("GitHub refresh did not return an access token.".into())
    })?;
    let next = StoredTokens {
        access_token: access,
        refresh_token: reply.refresh_token.or(current.refresh_token),
        expires_at: reply.expires_in.map(|secs| now_secs() + secs),
        username: current.username,
    };
    save_tokens(&next)?;
    Ok(next)
}

fn github_get<T: for<'de> Deserialize<'de>>(token: &str, path: &str) -> Result<T, CoreError> {
    let client = http()?;
    let response = client
        .get(format!("{API}{path}"))
        .header("Accept", "application/vnd.github+json")
        .header("Authorization", format!("Bearer {token}"))
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not be reached.".into()))?;
    if !response.status().is_success() {
        return Err(CoreError::Probe(format!(
            "GitHub returned {} for {path}.",
            response.status().as_u16()
        )));
    }
    response
        .json()
        .map_err(|_| CoreError::Probe("GitHub returned an unreadable reply.".into()))
}

fn app_installed(token: &str, username: &str) -> Result<bool, CoreError> {
    let Some(slug) = app_slug() else {
        return Ok(true);
    };
    let page: InstallationsPage = github_get(token, "/user/installations")?;
    Ok(page.installations.iter().any(|item| {
        item.app_slug.as_deref() == Some(slug)
            && item.account.login.eq_ignore_ascii_case(username)
    }))
}

pub fn account() -> Result<GithubAccount, CoreError> {
    let configured = client_id().is_some();
    let Some(tokens) = load_tokens()? else {
        return Ok(GithubAccount {
            connected: false,
            configured,
            username: None,
            install_url: install_url(),
            installed: None,
        });
    };
    let token = access_token().unwrap_or(tokens.access_token);
    let installed = app_installed(&token, &tokens.username).ok();
    Ok(GithubAccount {
        connected: true,
        configured,
        username: Some(tokens.username),
        install_url: install_url(),
        installed,
    })
}

pub fn start_device_flow() -> Result<GithubDeviceStart, CoreError> {
    let client_id = require_client_id()?;
    let client = http()?;
    let reply: DeviceCodeReply = client
        .post(DEVICE_CODE_URL)
        .header("Accept", "application/json")
        .form(&[("client_id", client_id), ("scope", "offline_access")])
        .send()
        .map_err(|_| CoreError::Probe("GitHub could not start device login.".into()))?
        .json()
        .map_err(|_| CoreError::Probe("GitHub returned an unreadable device login reply.".into()))?;
    let interval = reply.interval.max(5);
    let user_code = reply.user_code;
    let verification_uri = reply.verification_uri;
    let expires_in = reply.expires_in;
    let code = reply.device_code;
    {
        let mut slot = pending().lock().map_err(|_| CoreError::Lock)?;
        *slot = Some(PendingDevice {
            device_code: code.clone(),
            user_code: user_code.clone(),
            verification_uri: verification_uri.clone(),
            interval,
            deadline: Instant::now() + Duration::from_secs(expires_in),
            state: "waiting".into(),
            username: None,
            installed: None,
            error: None,
        });
    }
    thread::spawn(move || poll_device(code, interval));
    Ok(GithubDeviceStart {
        user_code,
        verification_uri,
        expires_in,
        interval,
        install_url: install_url(),
    })
}

fn poll_device(device_code: String, interval: u64) {
    let Ok(client_id) = require_client_id() else {
        return;
    };
    let Ok(client) = http() else {
        return;
    };
    loop {
        let wait = {
            let Ok(slot) = pending().lock() else {
                return;
            };
            let Some(pending) = slot.as_ref() else {
                return;
            };
            if pending.device_code != device_code {
                return;
            }
            if Instant::now() >= pending.deadline {
                break;
            }
            pending.interval
        };
        thread::sleep(Duration::from_secs(wait.max(interval)));
        let reply = match client
            .post(TOKEN_URL)
            .header("Accept", "application/json")
            .form(&[
                ("client_id", client_id),
                ("device_code", device_code.as_str()),
                (
                    "grant_type",
                    "urn:ietf:params:oauth:grant-type:device_code",
                ),
            ])
            .send()
            .and_then(|response| response.json::<TokenReply>())
        {
            Ok(reply) => reply,
            Err(_) => continue,
        };
        if let Some(error) = reply.error.as_deref() {
            match error {
                "authorization_pending" => continue,
                "slow_down" => {
                    if let Ok(mut slot) = pending().lock() {
                        if let Some(pending) = slot.as_mut() {
                            if pending.device_code == device_code {
                                pending.interval = pending.interval.saturating_add(5);
                            }
                        }
                    }
                    continue;
                }
                "expired_token" | "access_denied" => {
                    if let Ok(mut slot) = pending().lock() {
                        if let Some(pending) = slot.as_mut() {
                            if pending.device_code == device_code {
                                pending.state = "failed".into();
                                pending.error = Some(
                                    reply
                                        .error_description
                                        .unwrap_or_else(|| format!("GitHub login failed ({error}).")),
                                );
                            }
                        }
                    }
                    return;
                }
                _ => {
                    if let Ok(mut slot) = pending().lock() {
                        if let Some(pending) = slot.as_mut() {
                            if pending.device_code == device_code {
                                pending.state = "failed".into();
                                pending.error = Some(
                                    reply
                                        .error_description
                                        .unwrap_or_else(|| format!("GitHub login failed ({error}).")),
                                );
                            }
                        }
                    }
                    return;
                }
            }
        }
        let Some(access) = reply.access_token else {
            continue;
        };
        let user: GithubUser = match github_get(&access, "/user") {
            Ok(user) => user,
            Err(err) => {
                if let Ok(mut slot) = pending().lock() {
                    if let Some(pending) = slot.as_mut() {
                        if pending.device_code == device_code {
                            pending.state = "failed".into();
                            pending.error = Some(err.to_string());
                        }
                    }
                }
                return;
            }
        };
        let installed = app_installed(&access, &user.login).ok();
        let tokens = StoredTokens {
            access_token: access,
            refresh_token: reply.refresh_token,
            expires_at: reply.expires_in.map(|secs| now_secs() + secs),
            username: user.login.clone(),
        };
        if let Err(err) = save_tokens(&tokens) {
            if let Ok(mut slot) = pending().lock() {
                if let Some(pending) = slot.as_mut() {
                    if pending.device_code == device_code {
                        pending.state = "failed".into();
                        pending.error = Some(err.to_string());
                    }
                }
            }
            return;
        }
        if let Ok(mut slot) = pending().lock() {
            if let Some(pending) = slot.as_mut() {
                if pending.device_code == device_code {
                    pending.state = if installed == Some(false) {
                        "needs_install".into()
                    } else {
                        "connected".into()
                    };
                    pending.username = Some(user.login);
                    pending.installed = installed;
                    pending.error = None;
                }
            }
        }
        return;
    }
    if let Ok(mut slot) = pending().lock() {
        if let Some(pending) = slot.as_mut() {
            if pending.device_code == device_code && pending.state == "waiting" {
                pending.state = "failed".into();
                pending.error = Some("The GitHub login code expired. Start Connect again.".into());
            }
        }
    }
}

pub fn device_status() -> Result<GithubDeviceStatus, CoreError> {
    let slot = pending().lock().map_err(|_| CoreError::Lock)?;
    let Some(pending) = slot.as_ref() else {
        return Ok(GithubDeviceStatus {
            state: "idle".into(),
            user_code: None,
            verification_uri: None,
            username: None,
            install_url: install_url(),
            installed: None,
            error: None,
        });
    };
    Ok(GithubDeviceStatus {
        state: pending.state.clone(),
        user_code: Some(pending.user_code.clone()),
        verification_uri: Some(pending.verification_uri.clone()),
        username: pending.username.clone(),
        install_url: install_url(),
        installed: pending.installed,
        error: pending.error.clone(),
    })
}

pub fn disconnect() -> Result<GithubAccount, CoreError> {
    clear_tokens()?;
    if let Ok(mut slot) = pending().lock() {
        *slot = None;
    }
    account()
}

pub fn bearer_token() -> Result<String, CoreError> {
    access_token()
}

pub fn username() -> Result<String, CoreError> {
    let tokens = load_tokens()?.ok_or_else(|| {
        CoreError::InvalidSetting("Connect GitHub in Settings before sharing a save.".into())
    })?;
    Ok(tokens.username)
}

pub fn saves_repo_name() -> &'static str {
    SAVES_REPO
}

#[cfg(test)]
mod tests {
    #[test]
    fn saves_repo_is_fixed() {
        assert_eq!(super::saves_repo_name(), "velocity-saves");
    }

    #[test]
    fn load_tokens_uses_memory_cache() {
        let sample = super::StoredTokens {
            access_token: "tok".into(),
            refresh_token: None,
            expires_at: None,
            username: "octocat".into(),
        };
        {
            let mut guard = super::token_cache().lock().unwrap();
            *guard = Some(Some(sample.clone()));
        }
        let loaded = super::load_tokens().expect("cached load").expect("some");
        assert_eq!(loaded.username, "octocat");
        assert_eq!(loaded.access_token, "tok");
        {
            let mut guard = super::token_cache().lock().unwrap();
            *guard = Some(None);
        }
        assert!(super::load_tokens().expect("cached empty").is_none());
        {
            let mut guard = super::token_cache().lock().unwrap();
            *guard = None;
        }
    }
}

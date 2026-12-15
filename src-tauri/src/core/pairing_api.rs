//! Desktop pairing asks the Velocity API for session keys.
//!
//! The API queues a pairing-keys job. A velocity-engine worker for that
//! PlayStation claims the job, derives the keys on the console, and posts
//! the result. Desktop reads that result. It does not open the console
//! helper port for this path.

use std::time::{Duration, Instant};

use serde::Deserialize;

use super::pairing_dt::SessionKeys;

const POLL_WAIT: Duration = Duration::from_secs(25);
const POLL_STEP: Duration = Duration::from_millis(250);

#[derive(Debug, Clone)]
pub struct ApiKeyRequest {
    pub url: String,
    pub token: String,
    pub address: String,
    pub host_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SubmitReply {
    job_id: String,
}

#[derive(Debug, Deserialize)]
struct JobReply {
    state: String,
    result: Option<JobResult>,
}

#[derive(Debug, Deserialize)]
struct JobResult {
    state: Option<String>,
    keys: Option<String>,
}

pub fn derive_via_api(
    request: &ApiKeyRequest,
    client_value: &[u8; 16],
    server_value: &[u8; 16],
) -> Result<SessionKeys, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .https_only(false)
        .build()
        .map_err(|_| "Velocity could not start the pairing API request.".to_string())?;
    let mut body = serde_json::json!({
        "platform": "ps5",
        "operation": "pairing-keys",
        "client_value": hex_encode(client_value),
        "server_value": hex_encode(server_value),
        "address": request.address,
    });
    if let Some(host_id) = request.host_id.as_deref().filter(|value| !value.is_empty()) {
        body["host_id"] = serde_json::Value::String(host_id.to_string());
    }
    let submitted = client
        .post(format!("{}/v1/jobs", request.url.trim_end_matches('/')))
        .bearer_auth(&request.token)
        .json(&body)
        .send()
        .map_err(|_| "Velocity could not reach the pairing API.".to_string())?;
    if submitted.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("The Velocity API rejected the pairing token.".into());
    }
    if !submitted.status().is_success() {
        return Err("The Velocity API did not accept the pairing job.".into());
    }
    let submitted: SubmitReply = submitted
        .json()
        .map_err(|_| "The Velocity API pairing reply was not valid.".to_string())?;
    let deadline = Instant::now() + POLL_WAIT;
    while Instant::now() < deadline {
        let reply = client
            .get(format!(
                "{}/v1/jobs/{}/result",
                request.url.trim_end_matches('/'),
                submitted.job_id
            ))
            .bearer_auth(&request.token)
            .send()
            .map_err(|_| "Velocity could not read the pairing job.".to_string())?;
        if !reply.status().is_success() {
            return Err("The Velocity API did not return the pairing job.".into());
        }
        let job: JobReply = reply
            .json()
            .map_err(|_| "The Velocity API pairing job reply was not valid.".to_string())?;
        if job.state == "completed" {
            let keys = job
                .result
                .as_ref()
                .and_then(|result| result.keys.as_deref())
                .ok_or_else(|| "The pairing job finished without session keys.".to_string())?;
            return keys_from_hex(keys);
        }
        if job.state == "failed" || job.state == "cancelled" {
            return Err("A velocity-engine worker could not derive the pairing keys.".into());
        }
        let _ = job
            .result
            .as_ref()
            .and_then(|result| result.state.as_deref());
        std::thread::sleep(POLL_STEP);
    }
    Err("No velocity-engine worker answered the pairing job in time.".into())
}

pub fn keys_from_hex(hex: &str) -> Result<SessionKeys, String> {
    let bytes =
        hex_decode(hex).ok_or_else(|| "The pairing job keys were not valid.".to_string())?;
    if bytes.len() != 40 {
        return Err("The pairing job keys were not valid.".into());
    }
    let mut send_key = [0u8; 16];
    let mut recv_key = [0u8; 16];
    let mut send_nonce = [0u8; 4];
    let mut recv_nonce = [0u8; 4];
    send_key.copy_from_slice(&bytes[0..16]);
    recv_key.copy_from_slice(&bytes[16..32]);
    send_nonce.copy_from_slice(&bytes[32..36]);
    recv_nonce.copy_from_slice(&bytes[36..40]);
    Ok(SessionKeys {
        send_key,
        recv_key,
        send_nonce,
        recv_nonce,
    })
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_decode(hex: &str) -> Option<Vec<u8>> {
    if hex.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let chars: Vec<char> = hex.chars().collect();
    for pair in chars.chunks(2) {
        let text: String = pair.iter().collect();
        out.push(u8::from_str_radix(&text, 16).ok()?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::keys_from_hex;

    #[test]
    fn parses_session_keys_from_hex() {
        let hex = "00".repeat(16) + &"11".repeat(16) + &"22".repeat(4) + &"33".repeat(4);
        let keys = keys_from_hex(&hex).expect("keys");
        assert_eq!(keys.send_key, [0u8; 16]);
        assert_eq!(keys.recv_key, [0x11; 16]);
        assert_eq!(keys.send_nonce, [0x22; 4]);
        assert_eq!(keys.recv_nonce, [0x33; 4]);
    }

    #[test]
    fn rejects_short_key_hex() {
        assert!(keys_from_hex("abcd").is_err());
    }
}

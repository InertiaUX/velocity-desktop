use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use serde::Deserialize;

use super::net::allowed_address;
use crate::error::CoreError;

const MAX_RESPONSE: usize = 16 * 1024;
const MAX_LIBRARY_RESPONSE: usize = 2 * 1024 * 1024 + 4096;

#[derive(Debug, Clone, Deserialize)]
pub struct ManagerStatus {
    pub product: String,
    pub version: String,
    pub contract: String,
    pub environment: String,
    pub hardware_verified: bool,
    pub adapter: String,
    #[serde(default)]
    pub http_port: Option<u16>,
    #[serde(default)]
    pub discovery_port: Option<u16>,
    #[serde(default)]
    pub key_helper_port: Option<u16>,
    #[serde(default)]
    pub key_helper_listening: bool,
    #[serde(default)]
    pub key_helper_derive: bool,
}

pub fn probe_manager(
    ip: Ipv4Addr,
    port: u16,
    timeout: Duration,
) -> Result<ManagerStatus, CoreError> {
    if !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Only loopback, private, or link-local addresses can be probed.".into(),
        ));
    }

    let addr = SocketAddr::from((ip, port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|_| CoreError::Probe(format!("No Velocity manager answered at {ip}:{port}.")))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let request = format!(
        "GET /v1/status HTTP/1.1\r\nHost: {ip}:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;

    let mut raw = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > MAX_RESPONSE {
                    return Err(CoreError::Probe(
                        "The status response was larger than expected.".into(),
                    ));
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => return Err(err.into()),
        }
    }

    parse_status_response(&raw)
}

pub fn get_bytes(
    ip: Ipv4Addr,
    port: u16,
    path: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Result<Vec<u8>, CoreError> {
    if !allowed_address(ip) {
        return Err(CoreError::InvalidConsole(
            "Only loopback, private, or link-local addresses can be probed.".into(),
        ));
    }
    if !path.starts_with('/') || path.contains("..") {
        return Err(CoreError::Probe("That manager path is not allowed.".into()));
    }
    let cap = max_bytes.min(MAX_LIBRARY_RESPONSE);
    let addr = SocketAddr::from((ip, port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|_| CoreError::Probe(format!("No Velocity manager answered at {ip}:{port}.")))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {ip}:{port}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes())?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if raw.len() + n > cap + 2048 {
                    return Err(CoreError::Probe(
                        "The manager response was larger than expected.".into(),
                    ));
                }
                raw.extend_from_slice(&buf[..n]);
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => return Err(err.into()),
        }
    }
    split_http_body(&raw, cap)
}

fn split_http_body(raw: &[u8], max_bytes: usize) -> Result<Vec<u8>, CoreError> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| CoreError::Probe("That address did not return an HTTP response.".into()))?;
    let header = std::str::from_utf8(&raw[..split]).unwrap_or("");
    let status_line = header.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        return Err(CoreError::Probe(
            "That manager path did not return a successful response.".into(),
        ));
    }
    let body = &raw[split + 4..];
    if body.len() > max_bytes {
        return Err(CoreError::Probe(
            "The manager response was larger than expected.".into(),
        ));
    }
    Ok(body.to_vec())
}

pub fn parse_status_response(raw: &[u8]) -> Result<ManagerStatus, CoreError> {
    let text = String::from_utf8_lossy(raw);
    let (header, body) = text.split_once("\r\n\r\n").ok_or_else(|| {
        CoreError::Probe("That address did not return an HTTP status response.".into())
    })?;
    let status_line = header.lines().next().unwrap_or("");
    if !status_line.contains(" 200 ") {
        return Err(CoreError::Probe(
            "That address did not return a Velocity manager status.".into(),
        ));
    }
    let status: ManagerStatus = serde_json::from_str(body.trim()).map_err(|_| {
        CoreError::Probe("That address did not return a Velocity manager status.".into())
    })?;
    if status.product != "velocity-savemgr" || status.contract != "v1" {
        return Err(CoreError::Probe(
            "That address answered, but it is not a Velocity manager.".into(),
        ));
    }
    if status.http_port == Some(0) || status.discovery_port == Some(0) {
        return Err(CoreError::Probe(
            "That Velocity manager reported an invalid discovery port.".into(),
        ));
    }
    if status.key_helper_listening && status.key_helper_port.unwrap_or(0) == 0 {
        return Err(CoreError::Probe(
            "That Velocity manager reported an invalid key helper port.".into(),
        ));
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn parses_velocity_status() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"product\":\"velocity-savemgr\",\"version\":\"0.3.0\",\"contract\":\"v1\",\"environment\":\"host-preview\",\"hardware_verified\":false,\"adapter\":\"host-fixture\"}";
        let status = parse_status_response(raw).expect("parse");
        assert_eq!(status.environment, "host-preview");
        assert!(!status.hardware_verified);
        assert!(status.http_port.is_none());
        assert!(status.discovery_port.is_none());
        assert!(!status.key_helper_listening);
        assert!(status.key_helper_port.is_none());
    }

    #[test]
    fn parses_key_helper_status() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"product\":\"velocity-savemgr\",\"version\":\"0.3.0\",\"contract\":\"v1\",\"environment\":\"ps5\",\"hardware_verified\":false,\"adapter\":\"ps5\",\"key_helper_port\":8887,\"key_helper_listening\":true,\"key_helper_derive\":false}";
        let status = parse_status_response(raw).expect("parse");
        assert_eq!(status.key_helper_port, Some(8887));
        assert!(status.key_helper_listening);
        assert!(!status.key_helper_derive);
        assert!(!status.hardware_verified);
    }

    #[test]
    fn rejects_other_products() {
        let raw = b"HTTP/1.1 200 OK\r\n\r\n{\"product\":\"other\",\"version\":\"1\",\"contract\":\"v1\",\"environment\":\"x\",\"hardware_verified\":false,\"adapter\":\"x\"}";
        assert!(parse_status_response(raw).is_err());
    }

    #[test]
    fn probes_local_status_server() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let body = "{\"product\":\"velocity-savemgr\",\"version\":\"0.3.0\",\"contract\":\"v1\",\"environment\":\"host-preview\",\"hardware_verified\":false,\"adapter\":\"host-fixture\"}";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });

        let status =
            probe_manager(Ipv4Addr::LOCALHOST, port, Duration::from_millis(800)).expect("probe");
        assert_eq!(status.adapter, "host-fixture");
    }
}

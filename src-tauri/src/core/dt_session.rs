//! Velocity-owned Data Transfer client session.
//!
//! Desktop connects to a PlayStation as a Data Transfer client on the command
//! and data ports, completes the 64-byte handshake, and exchanges encrypted
//! command records. This is clean-room Velocity code. It does not copy
//! GarlicTransfer source.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::pairing_dt::{
    self, BODY_CHUNK_SIZE, COMMAND_HEADER_SIZE, CommandHeader, HANDSHAKE_SIZE,
    HANDSHAKE_VALUE_SIZE, KeySource, SessionKeys, encode_send_record, pack_command_header,
    parse_command_header, read_wire_record,
};

pub const COMMAND_PORT: u16 = 1004;
pub const DATA_PORT: u16 = 1005;

const CONNECT_WAIT: Duration = Duration::from_secs(2);
const HANDSHAKE_WAIT: Duration = Duration::from_secs(10);
const IO_SLICE: Duration = Duration::from_millis(200);
const CONNECT_RETRY_STEP: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct CommandResult {
    pub result: u32,
    pub body: Vec<u8>,
}

/// One encrypted Data Transfer TCP channel (command or data).
pub struct DtChannel {
    stream: TcpStream,
    keys: SessionKeys,
    send_seq: u64,
    recv_seq: u64,
    next_sub: u8,
    version: u16,
}

impl DtChannel {
    /// Connect as client, complete the handshake, and send the empty seq-0 record.
    pub fn connect(
        addr: SocketAddr,
        key_source: &dyn KeySource,
        version: u16,
        stop: &AtomicBool,
    ) -> Result<Self, String> {
        Self::connect_with_retry(addr, key_source, version, stop, CONNECT_WAIT)
    }

    /// Retry TCP connect until the console opens the port or `wait` elapses.
    ///
    /// After LAUNCH4, command port 1004 can take a moment. After approval, data
    /// port 1005 can stay closed while the console shows Preparing.
    pub fn connect_with_retry(
        addr: SocketAddr,
        key_source: &dyn KeySource,
        version: u16,
        stop: &AtomicBool,
        wait: Duration,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + wait;
        let mut last_err = String::from("Connection refused");
        while Instant::now() < deadline {
            if stop.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            match TcpStream::connect_timeout(&addr, CONNECT_WAIT) {
                Ok(stream) => match Self::finish_connect(stream, key_source, version, stop) {
                    Ok(channel) => return Ok(channel),
                    Err(err) if handshake_can_retry(&err) => last_err = err,
                    Err(err) => return Err(err),
                },
                Err(err) => last_err = err.to_string(),
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(CONNECT_RETRY_STEP.min(remaining));
        }
        if handshake_can_retry(&last_err) {
            return Err(
                "The PlayStation did not finish the Data Transfer handshake. Leave it on the home screen and try again."
                    .into(),
            );
        }
        Err(format!(
            "Velocity could not reach the PlayStation Data Transfer port {addr}. {last_err}"
        ))
    }

    fn finish_connect(
        mut stream: TcpStream,
        key_source: &dyn KeySource,
        version: u16,
        stop: &AtomicBool,
    ) -> Result<Self, String> {
        stream
            .set_read_timeout(Some(IO_SLICE))
            .and_then(|_| stream.set_write_timeout(Some(CONNECT_WAIT)))
            .map_err(|err| err.to_string())?;

        let mut client_value = [0u8; HANDSHAKE_VALUE_SIZE];
        random_bytes(&mut client_value);
        let mut client_hello = [0u8; HANDSHAKE_SIZE];
        client_hello[..HANDSHAKE_VALUE_SIZE].copy_from_slice(&client_value);
        stream
            .write_all(&client_hello)
            .map_err(|err| format!("Velocity could not start the Data Transfer handshake. {err}"))?;

        let mut server_hello = [0u8; HANDSHAKE_SIZE];
        pairing_dt::read_exact_until(
            &mut stream,
            &mut server_hello,
            stop,
            Instant::now() + HANDSHAKE_WAIT,
        )
        .map_err(|err| {
            if handshake_can_retry(&err) {
                "The PlayStation did not finish the Data Transfer handshake.".into()
            } else {
                err
            }
        })?;
        let server_value = pairing_dt::client_value(&server_hello);
        let keys = key_source.derive(&client_value, &server_value, stop)?;

        let mut channel = Self {
            stream,
            keys,
            send_seq: 0,
            recv_seq: 0,
            next_sub: 1,
            version,
        };
        channel.send_plain(&[])?;
        Ok(channel)
    }

    fn deadline(&self) -> Instant {
        Instant::now() + Duration::from_secs(120)
    }

    fn send_plain(&mut self, plaintext: &[u8]) -> Result<(), String> {
        let wire = encode_send_record(&self.keys, self.send_seq, plaintext);
        self.send_seq = self.send_seq.wrapping_add(1);
        self.stream
            .write_all(&wire)
            .map_err(|err| format!("Velocity could not send a Data Transfer record. {err}"))
    }

    fn recv_plain(&mut self, external: &AtomicBool) -> Result<Vec<u8>, String> {
        if external.load(Ordering::SeqCst) {
            return Err("Backup cancelled.".into());
        }
        let deadline = self.deadline();
        let wire = read_wire_record(&mut self.stream, external, deadline)?;
        let plain = pairing_dt::decode_record(&self.keys, self.recv_seq, &wire).or_else(|_| {
            let swapped = self.keys.swapped_receive_layout();
            pairing_dt::decode_record(&swapped, self.recv_seq, &wire)
        })?;
        self.recv_seq = self.recv_seq.wrapping_add(1);
        Ok(plain)
    }

    /// Send a command header plus chunked body. Returns the sub id.
    pub fn request(&mut self, cmd: u8, body: &[u8], external: &AtomicBool) -> Result<u8, String> {
        if external.load(Ordering::SeqCst) {
            return Err("Backup cancelled.".into());
        }
        let sub = self.next_sub;
        self.next_sub = self.next_sub.wrapping_add(1);
        if self.next_sub == 0 {
            self.next_sub = 1;
        }
        let header = CommandHeader {
            cmd,
            sub,
            version: self.version,
            result: 0,
            size: body.len() as u64,
        };
        self.send_plain(&pack_command_header(&header))?;
        let mut offset = 0;
        while offset < body.len() {
            if external.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            let end = (offset + BODY_CHUNK_SIZE).min(body.len());
            self.send_plain(&body[offset..end])?;
            offset = end;
        }
        Ok(sub)
    }

    /// Read one command response for `cmd`/`sub`.
    pub fn response(
        &mut self,
        cmd: u8,
        sub: u8,
        external: &AtomicBool,
    ) -> Result<CommandResult, String> {
        let header_bytes = self.recv_plain(external)?;
        if header_bytes.len() != COMMAND_HEADER_SIZE {
            return Err("The PlayStation sent an unexpected Data Transfer response header.".into());
        }
        let header = parse_command_header(&header_bytes)?;
        if header.cmd != cmd || header.sub != sub {
            return Err(format!(
                "The PlayStation response did not match command 0x{cmd:02x}/{sub}."
            ));
        }
        let mut body = Vec::with_capacity(header.size as usize);
        while (body.len() as u64) < header.size {
            if external.load(Ordering::SeqCst) {
                return Err("Backup cancelled.".into());
            }
            let chunk = self.recv_plain(external)?;
            if body.len() + chunk.len() > header.size as usize {
                return Err("The PlayStation response body was longer than declared.".into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(CommandResult {
            result: header.result,
            body,
        })
    }

    /// Read the next decrypted record without interpreting a command header.
    pub fn recv_record(&mut self, external: &AtomicBool) -> Result<Vec<u8>, String> {
        self.recv_plain(external)
    }
}

fn handshake_can_retry(err: &str) -> bool {
    err.contains("pairing handshake")
        || err.contains("closed the pairing")
        || err.contains("Data Transfer handshake")
        || err.contains("could not start the Data Transfer handshake")
}

fn random_bytes(buf: &mut [u8]) {
    if std::fs::File::open("/dev/urandom")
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

/// Map a saved firmware string such as `13600007` to a command-header version.
pub fn protocol_version_for_firmware(firmware: Option<&str>) -> u16 {
    let raw = firmware
        .and_then(|value| u32::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok())
        .unwrap_or(0x1300_0000);
    let major = (raw >> 24) & 0xff;
    if major >= 0x14 { 0x140 } else { 0x130 }
}

/// Parse a firmware string into the u32 body value used in approval requests.
pub fn firmware_body_value(firmware: Option<&str>) -> u32 {
    firmware
        .and_then(|value| u32::from_str_radix(value.trim().trim_start_matches("0x"), 16).ok())
        .unwrap_or(0x1300_0000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfinished_hello_can_be_tried_again() {
        assert!(handshake_can_retry(
            "The PS5 did not finish the pairing handshake."
        ));
        assert!(handshake_can_retry(
            "The PlayStation did not finish the Data Transfer handshake."
        ));
        assert!(!handshake_can_retry(
            "Velocity could not find a key source for this backup."
        ));
    }

    #[test]
    fn protocol_version_picks_14_family() {
        assert_eq!(protocol_version_for_firmware(Some("13600007")), 0x130);
        assert_eq!(protocol_version_for_firmware(Some("14400005")), 0x140);
    }

    #[test]
    fn command_header_round_trips_result() {
        let header = CommandHeader {
            cmd: 0xa0,
            sub: 3,
            version: 0x130,
            result: 0x23,
            size: 11,
        };
        let packed = pack_command_header(&header);
        let parsed = parse_command_header(&packed).expect("parse");
        assert_eq!(parsed, header);
    }
}

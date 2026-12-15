//! Velocity-owned Data Transfer pairing capture.
//!
//! This module reads the one encrypted request a PS5 sends during a Data
//! Transfer menu pairing and keeps its 32-byte identifier. It is clean-room
//! Velocity code. It does not copy GarlicTransfer source, does not use a
//! GarlicSaves or HTOS oracle, and does not embed any upstream PSK constant.
//!
//! The wire facts it relies on are public protocol facts: a 64-byte
//! authenticated handshake (16-byte value plus padding each way), an
//! AES-128-GCM record layer, a 16-byte little-endian command header, and an
//! 88-byte `0x91` power request whose first 32 bytes are the SHA-256 account
//! identifier. The session keys come from a Velocity key source. Deriving
//! those keys on an IPv4 channel needs a Velocity-owned console worker.
//! Desktop asks the Velocity API for that job. Until a recorded console run
//! exists, this path stays unverified and Velocity does not claim Data
//! Transfer success.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Size of the SHA-256 account identifier kept from the power request.
pub const PREFIX_SIZE: usize = 32;
/// Data Transfer power request command id.
pub const POWER_CMD: u8 = 0x91;
/// Observed power request body length.
pub const POWER_BODY_SIZE: usize = 88;
/// Length of the authenticated handshake frame, each way.
pub const HANDSHAKE_SIZE: usize = 64;
/// Length of the random value inside a handshake frame.
pub const HANDSHAKE_VALUE_SIZE: usize = 16;
/// Length of the little-endian command header.
pub const COMMAND_HEADER_SIZE: usize = 16;
/// Record header length. The header is three little-endian u64 values and is
/// also the GCM associated data for that record.
pub const RECORD_HEADER_SIZE: usize = 24;
/// Fixed first field of every record header.
const RECORD_VERSION: u64 = 8;
/// Largest encrypted payload Velocity accepts in one record.
const MAX_RECORD_SIZE: usize = 0x0040_0000;

/// Session keys for one Data Transfer channel, from the listener's view.
///
/// Velocity only decrypts what the PS5 sends, so only the receive key and
/// nonce prefix are used here. The send fields are carried for completeness
/// and a future response path.
#[derive(Debug, Clone)]
pub struct SessionKeys {
    #[allow(dead_code)]
    pub send_key: [u8; 16],
    pub recv_key: [u8; 16],
    #[allow(dead_code)]
    pub send_nonce: [u8; 4],
    pub recv_nonce: [u8; 4],
}

impl SessionKeys {
    /// Build keys from a 40-byte helper blob as `send || recv || send_nonce || recv_nonce`.
    pub fn from_helper_blob(bytes: &[u8; 40]) -> Self {
        let mut send_key = [0u8; 16];
        let mut recv_key = [0u8; 16];
        let mut send_nonce = [0u8; 4];
        let mut recv_nonce = [0u8; 4];
        send_key.copy_from_slice(&bytes[0..16]);
        recv_key.copy_from_slice(&bytes[16..32]);
        send_nonce.copy_from_slice(&bytes[32..36]);
        recv_nonce.copy_from_slice(&bytes[36..40]);
        Self {
            send_key,
            recv_key,
            send_nonce,
            recv_nonce,
        }
    }

    /// Swap send/recv halves. Public GarlicTransfer pairing reads the first
    /// 16 key bytes and the nonce at offset 32 as the PC receive material.
    pub fn swapped_receive_layout(&self) -> Self {
        Self {
            send_key: self.recv_key,
            recv_key: self.send_key,
            send_nonce: self.recv_nonce,
            recv_nonce: self.send_nonce,
        }
    }
}

/// A source of Data Transfer session keys for one connection.
///
/// The console side of this contract is a Velocity-owned key helper. Velocity
/// does not call GarlicSaves, HTOS, or a GarlicTransfer oracle.
pub trait KeySource: Send {
    /// Derive the listener's session keys from the handshake values.
    ///
    /// `stop` becomes true when the pairing popup closes. Long waits, such as
    /// a Velocity API poll, should return once that flag is set.
    fn derive(
        &self,
        client_value: &[u8; 16],
        server_value: &[u8; 16],
        stop: &AtomicBool,
    ) -> Result<SessionKeys, String>;
    /// A short label for status text and logs.
    fn label(&self) -> String;
}

/// Build the 64-byte server handshake frame: a random value plus zero padding.
pub fn server_handshake(value: &[u8; 16]) -> [u8; HANDSHAKE_SIZE] {
    let mut frame = [0u8; HANDSHAKE_SIZE];
    frame[..HANDSHAKE_VALUE_SIZE].copy_from_slice(value);
    frame
}

/// Take the client's 16-byte value from a 64-byte client handshake frame.
pub fn client_value(frame: &[u8; HANDSHAKE_SIZE]) -> [u8; 16] {
    let mut value = [0u8; 16];
    value.copy_from_slice(&frame[..HANDSHAKE_VALUE_SIZE]);
    value
}

/// Parsed Data Transfer command header.
///
/// Wire layout is little-endian `cmd u8`, `sub u8`, `version u16`, `result u32`,
/// `body_size u64`. Requests send `result = 0`. Responses put the command result
/// in that same field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandHeader {
    pub cmd: u8,
    pub sub: u8,
    pub version: u16,
    pub result: u32,
    pub size: u64,
}

/// Parse the 16-byte little-endian command header.
pub fn parse_command_header(bytes: &[u8]) -> Result<CommandHeader, String> {
    if bytes.len() != COMMAND_HEADER_SIZE {
        return Err("The Data Transfer command header was the wrong length.".into());
    }
    Ok(CommandHeader {
        cmd: bytes[0],
        sub: bytes[1],
        version: u16::from_le_bytes([bytes[2], bytes[3]]),
        result: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        size: u64::from_le_bytes([
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ]),
    })
}

/// Pack a 16-byte command header.
pub fn pack_command_header(header: &CommandHeader) -> [u8; COMMAND_HEADER_SIZE] {
    let mut bytes = [0u8; COMMAND_HEADER_SIZE];
    bytes[0] = header.cmd;
    bytes[1] = header.sub;
    bytes[2..4].copy_from_slice(&header.version.to_le_bytes());
    bytes[4..8].copy_from_slice(&header.result.to_le_bytes());
    bytes[8..16].copy_from_slice(&header.size.to_le_bytes());
    bytes
}

/// Build the 12-byte GCM nonce for one record: a 4-byte prefix and a
/// little-endian 64-bit record sequence.
fn record_nonce(prefix: &[u8; 4], seq: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[..4].copy_from_slice(prefix);
    nonce[4..].copy_from_slice(&seq.to_le_bytes());
    nonce
}

/// Build the 24-byte record header: the fixed version, the sequence, and the
/// padded payload length, each a little-endian u64. The header is also the
/// record's GCM associated data.
fn record_header(seq: u64, padded_len: u64) -> [u8; RECORD_HEADER_SIZE] {
    let mut header = [0u8; RECORD_HEADER_SIZE];
    header[..8].copy_from_slice(&RECORD_VERSION.to_le_bytes());
    header[8..16].copy_from_slice(&seq.to_le_bytes());
    header[16..24].copy_from_slice(&padded_len.to_le_bytes());
    header
}

/// Pad a record payload to a 16-byte multiple. The last byte is the count of
/// bytes added, which is always between 1 and 16, so the length is unambiguous.
fn pad(plaintext: &[u8]) -> Vec<u8> {
    let count = 16 - plaintext.len() % 16;
    let mut padded = Vec::with_capacity(plaintext.len() + count);
    padded.extend_from_slice(plaintext);
    padded.resize(plaintext.len() + count - 1, 0);
    padded.push(count as u8);
    padded
}

/// Reverse [`pad`], rejecting a payload whose trailing count is out of range.
fn unpad(padded: &[u8]) -> Result<Vec<u8>, String> {
    let count = *padded
        .last()
        .ok_or_else(|| "A Data Transfer record was empty.".to_string())? as usize;
    if !(1..=16).contains(&count) || count > padded.len() {
        return Err("A Data Transfer record had invalid padding.".into());
    }
    Ok(padded[..padded.len() - count].to_vec())
}

/// Decrypt one full wire record (24-byte header, then ciphertext and tag) at
/// the given sequence number, returning the unpadded payload.
pub fn decode_record(keys: &SessionKeys, seq: u64, wire: &[u8]) -> Result<Vec<u8>, String> {
    if wire.len() < RECORD_HEADER_SIZE + gcm::TAG_SIZE {
        return Err("A Data Transfer record was too short.".into());
    }
    let header = &wire[..RECORD_HEADER_SIZE];
    let version = u64::from_le_bytes(header[..8].try_into().unwrap());
    let wire_seq = u64::from_le_bytes(header[8..16].try_into().unwrap());
    let size = u64::from_le_bytes(header[16..24].try_into().unwrap()) as usize;
    if version != RECORD_VERSION || wire_seq != seq {
        return Err("A Data Transfer record header was out of order.".into());
    }
    if size + gcm::TAG_SIZE != wire.len() - RECORD_HEADER_SIZE {
        return Err("A Data Transfer record had a mismatched length.".into());
    }
    let nonce = record_nonce(&keys.recv_nonce, seq);
    let padded = gcm::decrypt(&keys.recv_key, &nonce, header, &wire[RECORD_HEADER_SIZE..])
        .ok_or_else(|| "A Data Transfer record did not authenticate.".to_string())?;
    unpad(&padded)
}

/// Encrypt one full wire record with the receive key.
///
/// Pairing tests and listener-side fixtures use this. Client sends use
/// [`encode_send_record`].
pub fn encode_record(keys: &SessionKeys, seq: u64, plaintext: &[u8]) -> Vec<u8> {
    encode_record_with(keys.recv_key, keys.recv_nonce, seq, plaintext)
}

/// Encrypt one full wire record with the send key for an outbound client frame.
pub fn encode_send_record(keys: &SessionKeys, seq: u64, plaintext: &[u8]) -> Vec<u8> {
    encode_record_with(keys.send_key, keys.send_nonce, seq, plaintext)
}

fn encode_record_with(key: [u8; 16], nonce_prefix: [u8; 4], seq: u64, plaintext: &[u8]) -> Vec<u8> {
    let padded = pad(plaintext);
    let header = record_header(seq, padded.len() as u64);
    let nonce = record_nonce(&nonce_prefix, seq);
    let encrypted = gcm::encrypt(&key, &nonce, &header, &padded);
    let mut wire = Vec::with_capacity(RECORD_HEADER_SIZE + encrypted.len());
    wire.extend_from_slice(&header);
    wire.extend_from_slice(&encrypted);
    wire
}

/// Largest plaintext body chunk sent in one encrypted record after the header.
pub const BODY_CHUNK_SIZE: usize = 0x0020_0000;

/// Read one full wire record from the stream.
pub fn read_wire_record<R: Read>(
    stream: &mut R,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    read_record(stream, stop, deadline)
}

/// Decode the pairing identifier from a sequence of record ciphertexts.
///
/// Record 0 is the empty completion record, record 1 is the command header,
/// and the rest carry the power request body. The identifier is the first
/// [`PREFIX_SIZE`] bytes of that body.
pub fn decode_pairing_identifier(
    keys: &SessionKeys,
    records: &[Vec<u8>],
) -> Result<[u8; PREFIX_SIZE], String> {
    let mut records = records.iter().enumerate();

    let (_, completion) = records
        .next()
        .ok_or_else(|| "The PS5 sent no Data Transfer records.".to_string())?;
    if !decode_record(keys, 0, completion)?.is_empty() {
        return Err("The Data Transfer handshake did not complete as expected.".into());
    }

    let (_, header_record) = records
        .next()
        .ok_or_else(|| "The PS5 sent no Data Transfer command header.".to_string())?;
    let header = parse_command_header(&decode_record(keys, 1, header_record)?)?;
    if header.cmd != POWER_CMD || header.size != POWER_BODY_SIZE as u64 {
        return Err("The PS5 did not send an 88-byte Data Transfer power request.".into());
    }

    let mut body = Vec::with_capacity(POWER_BODY_SIZE);
    for (seq, record) in records {
        if body.len() >= POWER_BODY_SIZE {
            return Err("The Data Transfer power request was longer than expected.".into());
        }
        body.extend_from_slice(&decode_record(keys, seq as u64, record)?);
    }
    if body.len() != POWER_BODY_SIZE {
        return Err("The Data Transfer power request was incomplete.".into());
    }

    let mut prefix = [0u8; PREFIX_SIZE];
    prefix.copy_from_slice(&body[..PREFIX_SIZE]);
    Ok(prefix)
}

/// Render an identifier as lowercase hex, matching the account approval prefix.
pub fn prefix_to_hex(prefix: &[u8; PREFIX_SIZE]) -> String {
    prefix.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Bytes already read from the PS5, followed by the live TCP stream.
pub struct PrefixedReader<'a, R: Read> {
    prefix: std::io::Cursor<Vec<u8>>,
    inner: &'a mut R,
}

impl<'a, R: Read> PrefixedReader<'a, R> {
    pub fn new(prefix: Vec<u8>, inner: &'a mut R) -> Self {
        Self {
            prefix: std::io::Cursor::new(prefix),
            inner,
        }
    }
}

impl<R: Read> Read for PrefixedReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let from_prefix = self.prefix.read(buf)?;
        if from_prefix > 0 {
            return Ok(from_prefix);
        }
        self.inner.read(buf)
    }
}

/// Read one full wire record from the stream: the 24-byte header, then the
/// `size + 16` bytes of ciphertext and tag the header declares.
fn read_record<R: Read>(
    stream: &mut R,
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let mut header = [0u8; RECORD_HEADER_SIZE];
    read_exact_until(stream, &mut header, stop, deadline)?;
    let size = u64::from_le_bytes(header[16..24].try_into().unwrap()) as usize;
    if size > MAX_RECORD_SIZE {
        return Err("A Data Transfer record was larger than allowed.".into());
    }
    let mut wire = vec![0u8; RECORD_HEADER_SIZE + size + gcm::TAG_SIZE];
    wire[..RECORD_HEADER_SIZE].copy_from_slice(&header);
    read_exact_until(stream, &mut wire[RECORD_HEADER_SIZE..], stop, deadline)?;
    Ok(wire)
}

/// Read and decode the pairing identifier from a connected Data Transfer
/// stream, using keys from the given source.
pub fn capture_pairing_identifier<R: Read>(
    stream: &mut R,
    keys: &SessionKeys,
    stop: &AtomicBool,
    wait: Duration,
) -> Result<[u8; PREFIX_SIZE], String> {
    const MAX_RECORDS: usize = 8;
    let deadline = Instant::now() + wait;
    let mut records = Vec::new();
    // Completion, header, then the body records.
    while records.len() < MAX_RECORDS {
        if stop.load(Ordering::SeqCst) {
            return Err("Pairing cancelled.".into());
        }
        match read_record(stream, stop, deadline) {
            Ok(record) => records.push(record),
            Err(err) if err == CLOSED_MESSAGE => break,
            Err(err) => return Err(err),
        }
        if let Ok(prefix) = decode_pairing_identifier(keys, &records) {
            return Ok(prefix);
        }
        let swapped = keys.swapped_receive_layout();
        if let Ok(prefix) = decode_pairing_identifier(&swapped, &records) {
            return Ok(prefix);
        }
    }
    match decode_pairing_identifier(keys, &records) {
        Ok(prefix) => Ok(prefix),
        Err(first) => {
            let swapped = keys.swapped_receive_layout();
            decode_pairing_identifier(&swapped, &records).map_err(|_| first)
        }
    }
}

const CLOSED_MESSAGE: &str = "The PS5 closed the pairing connection.";

/// Read exactly `buf.len()` bytes, honoring a stop flag and a deadline.
///
/// The stream must already use short read timeouts so a cancel can interrupt.
pub(crate) fn read_exact_until<R: Read>(
    stream: &mut R,
    buf: &mut [u8],
    stop: &AtomicBool,
    deadline: Instant,
) -> Result<(), String> {
    let mut filled = 0;
    while filled < buf.len() {
        if stop.load(Ordering::SeqCst) {
            return Err("Pairing cancelled.".into());
        }
        if Instant::now() >= deadline {
            return Err("The PS5 did not finish the pairing handshake.".into());
        }
        match stream.read(&mut buf[filled..]) {
            Ok(0) => return Err(CLOSED_MESSAGE.into()),
            Ok(n) => filled += n,
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut => {}
            Err(err) => {
                return Err(format!(
                    "The PS5 did not finish the pairing handshake. {err}"
                ));
            }
        }
    }
    Ok(())
}

/// A Velocity key helper reached over the local network.
///
/// The console side is a Velocity-owned key helper the user runs on a
/// jailbroken PS5. The request frame is `b"VLCY"`, a version byte, and the two
/// 16-byte handshake values. A success response is `b"VLCY"`, a zero status
/// byte, then `send_key`, `recv_key`, `send_nonce`, and `recv_nonce`. This is
/// a Velocity contract, not a GarlicTransfer or GarlicSaves protocol.
pub struct VelocityKeyHelper {
    pub addr: SocketAddr,
    pub timeout: Duration,
}

const KEY_HELPER_MAGIC: &[u8; 4] = b"VLCY";
const KEY_HELPER_VERSION: u8 = 1;

impl KeySource for VelocityKeyHelper {
    fn derive(
        &self,
        client_value: &[u8; 16],
        server_value: &[u8; 16],
        stop: &AtomicBool,
    ) -> Result<SessionKeys, String> {
        if stop.load(Ordering::SeqCst) {
            return Err("Pairing cancelled.".into());
        }
        let mut stream = TcpStream::connect_timeout(&self.addr, self.timeout)
            .map_err(|err| format!("Velocity could not reach the key helper. {err}"))?;
        stream
            .set_read_timeout(Some(self.timeout))
            .and_then(|_| stream.set_write_timeout(Some(self.timeout)))
            .map_err(|err| err.to_string())?;

        let mut request = Vec::with_capacity(4 + 1 + 32);
        request.extend_from_slice(KEY_HELPER_MAGIC);
        request.push(KEY_HELPER_VERSION);
        request.extend_from_slice(client_value);
        request.extend_from_slice(server_value);
        stream
            .write_all(&request)
            .map_err(|err| format!("Velocity could not ask the key helper. {err}"))?;

        let mut response = [0u8; 4 + 1 + 16 + 16 + 4 + 4];
        stream
            .read_exact(&mut response)
            .map_err(|err| format!("The key helper did not answer. {err}"))?;
        if &response[..4] != KEY_HELPER_MAGIC {
            return Err("The key helper answer was not a Velocity reply.".into());
        }
        if response[4] != 0 {
            return Err("The key helper could not derive session keys.".into());
        }
        let mut blob = [0u8; 40];
        blob.copy_from_slice(&response[5..45]);
        Ok(SessionKeys::from_helper_blob(&blob))
    }

    fn label(&self) -> String {
        format!("Velocity key helper at {}", self.addr)
    }
}

/// Clean-room AES-128 block cipher and AES-GCM, Velocity-owned.
mod gcm {
    pub const TAG_SIZE: usize = 16;

    const SBOX: [u8; 256] = [
        0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab,
        0x76, 0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4,
        0x72, 0xc0, 0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71,
        0xd8, 0x31, 0x15, 0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2,
        0xeb, 0x27, 0xb2, 0x75, 0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6,
        0xb3, 0x29, 0xe3, 0x2f, 0x84, 0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb,
        0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf, 0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45,
        0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8, 0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5,
        0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2, 0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44,
        0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73, 0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a,
        0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb, 0xe0, 0x32, 0x3a, 0x0a, 0x49,
        0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79, 0xe7, 0xc8, 0x37, 0x6d,
        0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08, 0xba, 0x78, 0x25,
        0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a, 0x70, 0x3e,
        0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e, 0xe1,
        0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
        0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb,
        0x16,
    ];
    const RCON: [u8; 10] = [0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];

    fn xtime(value: u8) -> u8 {
        let shifted = value << 1;
        if value & 0x80 != 0 {
            shifted ^ 0x1b
        } else {
            shifted
        }
    }

    fn key_schedule(key: &[u8; 16]) -> [[u8; 16]; 11] {
        let mut words = [[0u8; 4]; 44];
        for i in 0..4 {
            words[i] = [key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]];
        }
        for i in 4..44 {
            let mut temp = words[i - 1];
            if i % 4 == 0 {
                temp = [temp[1], temp[2], temp[3], temp[0]];
                for byte in temp.iter_mut() {
                    *byte = SBOX[*byte as usize];
                }
                temp[0] ^= RCON[i / 4 - 1];
            }
            for j in 0..4 {
                words[i][j] = words[i - 4][j] ^ temp[j];
            }
        }
        let mut round_keys = [[0u8; 16]; 11];
        for round in 0..11 {
            for word in 0..4 {
                for byte in 0..4 {
                    round_keys[round][4 * word + byte] = words[4 * round + word][byte];
                }
            }
        }
        round_keys
    }

    fn add_round_key(state: &mut [u8; 16], round_key: &[u8; 16]) {
        for i in 0..16 {
            state[i] ^= round_key[i];
        }
    }

    fn sub_bytes(state: &mut [u8; 16]) {
        for byte in state.iter_mut() {
            *byte = SBOX[*byte as usize];
        }
    }

    fn shift_rows(state: &mut [u8; 16]) {
        let original = *state;
        for row in 1..4 {
            for col in 0..4 {
                state[row + 4 * col] = original[row + 4 * ((col + row) % 4)];
            }
        }
    }

    fn mix_columns(state: &mut [u8; 16]) {
        for col in 0..4 {
            let base = 4 * col;
            let a0 = state[base];
            let a1 = state[base + 1];
            let a2 = state[base + 2];
            let a3 = state[base + 3];
            state[base] = xtime(a0) ^ (xtime(a1) ^ a1) ^ a2 ^ a3;
            state[base + 1] = a0 ^ xtime(a1) ^ (xtime(a2) ^ a2) ^ a3;
            state[base + 2] = a0 ^ a1 ^ xtime(a2) ^ (xtime(a3) ^ a3);
            state[base + 3] = (xtime(a0) ^ a0) ^ a1 ^ a2 ^ xtime(a3);
        }
    }

    pub fn encrypt_block(round_keys: &[[u8; 16]; 11], block: &[u8; 16]) -> [u8; 16] {
        let mut state = *block;
        add_round_key(&mut state, &round_keys[0]);
        for round_key in &round_keys[1..10] {
            sub_bytes(&mut state);
            shift_rows(&mut state);
            mix_columns(&mut state);
            add_round_key(&mut state, round_key);
        }
        sub_bytes(&mut state);
        shift_rows(&mut state);
        add_round_key(&mut state, &round_keys[10]);
        state
    }

    fn ghash_mul(x: &mut [u8; 16], h: &[u8; 16]) {
        let mut z = [0u8; 16];
        let mut v = *h;
        for byte in *x {
            for bit in 0..8 {
                if byte & (0x80 >> bit) != 0 {
                    for j in 0..16 {
                        z[j] ^= v[j];
                    }
                }
                let lsb = v[15] & 1;
                // Shift v right by one bit.
                for j in (1..16).rev() {
                    v[j] = (v[j] >> 1) | ((v[j - 1] & 1) << 7);
                }
                v[0] >>= 1;
                if lsb != 0 {
                    v[0] ^= 0xe1;
                }
            }
        }
        *x = z;
    }

    fn ghash(h: &[u8; 16], aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
        let mut y = [0u8; 16];
        let mut feed = |data: &[u8]| {
            for chunk in data.chunks(16) {
                for (i, byte) in chunk.iter().enumerate() {
                    y[i] ^= byte;
                }
                ghash_mul(&mut y, h);
            }
        };
        feed(aad);
        feed(ciphertext);
        let mut lengths = [0u8; 16];
        lengths[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
        lengths[8..].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
        for i in 0..16 {
            y[i] ^= lengths[i];
        }
        ghash_mul(&mut y, h);
        y
    }

    fn inc32(counter: &mut [u8; 16]) {
        let mut value = u32::from_be_bytes([counter[12], counter[13], counter[14], counter[15]]);
        value = value.wrapping_add(1);
        counter[12..].copy_from_slice(&value.to_be_bytes());
    }

    fn gctr(round_keys: &[[u8; 16]; 11], icb: &[u8; 16], input: &[u8]) -> Vec<u8> {
        let mut output = Vec::with_capacity(input.len());
        let mut counter = *icb;
        for chunk in input.chunks(16) {
            let keystream = encrypt_block(round_keys, &counter);
            for (i, byte) in chunk.iter().enumerate() {
                output.push(byte ^ keystream[i]);
            }
            inc32(&mut counter);
        }
        output
    }

    fn j0(h: &[u8; 16], nonce: &[u8]) -> [u8; 16] {
        if nonce.len() == 12 {
            let mut block = [0u8; 16];
            block[..12].copy_from_slice(nonce);
            block[15] = 1;
            block
        } else {
            ghash(h, &[], nonce)
        }
    }

    fn tag(
        round_keys: &[[u8; 16]; 11],
        h: &[u8; 16],
        nonce: &[u8],
        aad: &[u8],
        ct: &[u8],
    ) -> [u8; 16] {
        let s = ghash(h, aad, ct);
        let first = encrypt_block(round_keys, &j0(h, nonce));
        let mut out = [0u8; 16];
        for i in 0..16 {
            out[i] = s[i] ^ first[i];
        }
        out
    }

    pub fn encrypt(key: &[u8; 16], nonce: &[u8], aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let round_keys = key_schedule(key);
        let h = encrypt_block(&round_keys, &[0u8; 16]);
        let mut icb = j0(&h, nonce);
        inc32(&mut icb);
        let ciphertext = gctr(&round_keys, &icb, plaintext);
        let auth = tag(&round_keys, &h, nonce, aad, &ciphertext);
        let mut out = ciphertext;
        out.extend_from_slice(&auth);
        out
    }

    pub fn decrypt(key: &[u8; 16], nonce: &[u8], aad: &[u8], ct_and_tag: &[u8]) -> Option<Vec<u8>> {
        if ct_and_tag.len() < TAG_SIZE {
            return None;
        }
        let split = ct_and_tag.len() - TAG_SIZE;
        let ciphertext = &ct_and_tag[..split];
        let received = &ct_and_tag[split..];
        let round_keys = key_schedule(key);
        let h = encrypt_block(&round_keys, &[0u8; 16]);
        let expected = tag(&round_keys, &h, nonce, aad, ciphertext);
        let mut diff = 0u8;
        for i in 0..TAG_SIZE {
            diff |= expected[i] ^ received[i];
        }
        if diff != 0 {
            return None;
        }
        let mut icb = j0(&h, nonce);
        inc32(&mut icb);
        Some(gctr(&round_keys, &icb, ciphertext))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn hex(input: &str) -> Vec<u8> {
            (0..input.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&input[i..i + 2], 16).unwrap())
                .collect()
        }

        #[test]
        fn aes128_fips_vector() {
            let key = hex("000102030405060708090a0b0c0d0e0f");
            let plain = hex("00112233445566778899aabbccddeeff");
            let mut key_arr = [0u8; 16];
            key_arr.copy_from_slice(&key);
            let mut block = [0u8; 16];
            block.copy_from_slice(&plain);
            let round_keys = key_schedule(&key_arr);
            let out = encrypt_block(&round_keys, &block);
            assert_eq!(out.to_vec(), hex("69c4e0d86a7b0430d8cdb78070b4c55a"));
        }

        #[test]
        fn gcm_nist_case_from_spec() {
            // NIST GCM test case 4 (96-bit IV, with AAD).
            let key = hex("feffe9928665731c6d6a8f9467308308");
            let nonce = hex("cafebabefacedbaddecaf888");
            let aad = hex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
            let plain = hex(
                "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            );
            let mut key_arr = [0u8; 16];
            key_arr.copy_from_slice(&key);
            let out = encrypt(&key_arr, &nonce, &aad, &plain);
            let split = out.len() - TAG_SIZE;
            assert_eq!(
                out[..split].to_vec(),
                hex(
                    "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091"
                ),
            );
            assert_eq!(
                out[split..].to_vec(),
                hex("5bc94fbc3221a5db94fae95ae7121a47"),
            );
            let back = decrypt(&key_arr, &nonce, &aad, &out).expect("decrypt");
            assert_eq!(back, plain);
        }

        #[test]
        fn decrypt_rejects_tampered_tag() {
            let key = [7u8; 16];
            let nonce = [9u8; 12];
            let mut sealed = encrypt(&key, &nonce, &[], b"velocity");
            let last = sealed.len() - 1;
            sealed[last] ^= 0x01;
            assert!(decrypt(&key, &nonce, &[], &sealed).is_none());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_keys() -> SessionKeys {
        SessionKeys {
            send_key: [1u8; 16],
            recv_key: [2u8; 16],
            send_nonce: [3u8; 4],
            recv_nonce: [4u8; 4],
        }
    }

    #[test]
    fn handshake_frames_round_trip() {
        let value = [9u8; 16];
        let frame = server_handshake(&value);
        assert_eq!(frame.len(), HANDSHAKE_SIZE);
        assert_eq!(&frame[..16], &value);
        assert!(frame[16..].iter().all(|byte| *byte == 0));
        assert_eq!(client_value(&frame), value);
    }

    #[test]
    fn command_header_parses_power_request() {
        let mut bytes = [0u8; COMMAND_HEADER_SIZE];
        bytes[0] = POWER_CMD;
        bytes[8..].copy_from_slice(&(POWER_BODY_SIZE as u64).to_le_bytes());
        let header = parse_command_header(&bytes).expect("header");
        assert_eq!(header.cmd, POWER_CMD);
        assert_eq!(header.size, POWER_BODY_SIZE as u64);
    }

    #[test]
    fn record_framing_matches_documented_layout() {
        let keys = test_keys();

        // The empty completion record pads to 16 bytes.
        let completion = encode_record(&keys, 0, &[]);
        assert_eq!(completion.len(), RECORD_HEADER_SIZE + 16 + gcm::TAG_SIZE);
        assert_eq!(&completion[..8], &RECORD_VERSION.to_le_bytes());
        assert_eq!(&completion[8..16], &0u64.to_le_bytes());
        assert_eq!(&completion[16..24], &16u64.to_le_bytes());

        // The nonce uses a little-endian sequence after the 4-byte prefix.
        let seq = 0x0102u64;
        let nonce = record_nonce(&keys.recv_nonce, seq);
        assert_eq!(&nonce[..4], &keys.recv_nonce);
        assert_eq!(&nonce[4..], &seq.to_le_bytes());

        // An 88-byte body pads to 96 bytes (count of 8).
        let body = vec![0u8; POWER_BODY_SIZE];
        let record = encode_record(&keys, 2, &body);
        assert_eq!(&record[16..24], &96u64.to_le_bytes());
        assert_eq!(decode_record(&keys, 2, &record).expect("decode"), body);

        // The header is the associated data: flipping it fails authentication.
        let mut tampered = record.clone();
        tampered[8] ^= 0x01;
        assert!(decode_record(&keys, 2, &tampered).is_err());
    }

    #[test]
    fn padding_round_trips_every_length() {
        for len in 0..40usize {
            let message = vec![0xabu8; len];
            let padded = pad(&message);
            assert_eq!(padded.len() % 16, 0);
            assert!(padded.len() > len);
            assert_eq!(unpad(&padded).expect("unpad"), message);
        }
    }

    #[test]
    fn decode_recovers_identifier() {
        let keys = test_keys();
        let mut body = vec![0u8; POWER_BODY_SIZE];
        for (i, byte) in body.iter_mut().enumerate() {
            *byte = i as u8;
        }
        let mut header = [0u8; COMMAND_HEADER_SIZE];
        header[0] = POWER_CMD;
        header[8..].copy_from_slice(&(POWER_BODY_SIZE as u64).to_le_bytes());

        let records = vec![
            encode_record(&keys, 0, &[]),
            encode_record(&keys, 1, &header),
            encode_record(&keys, 2, &body),
        ];
        let prefix = decode_pairing_identifier(&keys, &records).expect("identifier");
        assert_eq!(&prefix[..], &body[..PREFIX_SIZE]);

        let hex = prefix_to_hex(&prefix);
        assert_eq!(hex.len(), PREFIX_SIZE * 2);
        assert!(hex.starts_with("000102"));
    }

    #[test]
    fn decode_rejects_wrong_command() {
        let keys = test_keys();
        let mut header = [0u8; COMMAND_HEADER_SIZE];
        header[0] = 0x10;
        header[8..].copy_from_slice(&(POWER_BODY_SIZE as u64).to_le_bytes());
        let records = vec![
            encode_record(&keys, 0, &[]),
            encode_record(&keys, 1, &header),
        ];
        assert!(decode_pairing_identifier(&keys, &records).is_err());
    }

    #[test]
    fn decode_rejects_nonempty_completion() {
        let keys = test_keys();
        let records = vec![encode_record(&keys, 0, b"not empty")];
        assert!(decode_pairing_identifier(&keys, &records).is_err());
    }
}

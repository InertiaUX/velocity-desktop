const MAX_KEYS: usize = 64;
const MAX_VALUE: usize = 4096;

#[derive(Debug, Clone, Default)]
pub struct SfoDocument {
    pub values: Vec<(String, String)>,
    pub raw: Vec<(String, Vec<u8>)>,
}

impl SfoDocument {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    pub fn raw(&self, key: &str) -> Option<&[u8]> {
        self.raw
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_slice())
    }
}

pub fn parse(bytes: &[u8]) -> Option<SfoDocument> {
    if bytes.len() < 20 || &bytes[..4] != b"\x00PSF" {
        return None;
    }
    let key_table_off = rd32(bytes, 8)? as usize;
    let data_table_off = rd32(bytes, 12)? as usize;
    let entries = rd32(bytes, 16)? as usize;
    if entries > MAX_KEYS || key_table_off < 20 || data_table_off < key_table_off {
        return None;
    }
    if 20 + entries * 16 > bytes.len()
        || key_table_off > bytes.len()
        || data_table_off > bytes.len()
    {
        return None;
    }

    let mut doc = SfoDocument::default();
    for i in 0..entries {
        let idx = 20 + i * 16;
        let key_rel = rd16(bytes, idx)? as usize;
        let dtype = *bytes.get(idx + 3)?;
        let data_len = rd32(bytes, idx + 4)? as usize;
        let data_rel = rd32(bytes, idx + 8)? as usize;
        let key_abs = key_table_off.checked_add(key_rel)?;
        if key_abs >= bytes.len() {
            continue;
        }
        let key = read_cstr(&bytes[key_abs..])?;
        if key.is_empty() || key.len() > 32 {
            continue;
        }
        let data_abs = data_table_off.checked_add(data_rel)?;
        if data_len == 0 || data_abs >= bytes.len() || data_abs + data_len > bytes.len() {
            continue;
        }
        let raw = bytes[data_abs..data_abs + data_len.min(MAX_VALUE)].to_vec();
        let value = match dtype {
            0x00 | 0x02 | 0x04 => decode_text(&raw),
            0x03 if data_len >= 4 => rd32(bytes, data_abs)?.to_string(),
            _ => continue,
        };
        doc.values.push((key.clone(), value));
        doc.raw.push((key, raw));
        if doc.values.len() >= MAX_KEYS {
            break;
        }
    }
    Some(doc)
}

pub fn parse_embedded(bytes: &[u8]) -> Option<SfoDocument> {
    if bytes.len() < 20 {
        return None;
    }
    for i in 0..=bytes.len() - 20 {
        if &bytes[i..i + 4] == b"\x00PSF" {
            if let Some(doc) = parse(&bytes[i..]) {
                return Some(doc);
            }
        }
    }
    None
}

/// Write a 16-character account id into an open PARAM.SFO.
///
/// The field is 8 little-endian bytes. The hex string is stored reversed by
/// byte, which is how a PlayStation save records ACCOUNT_ID.
pub fn patch_account_id(bytes: &mut [u8], account_id: &str) -> Result<(), String> {
    let raw = account_bytes(account_id)?;
    let field = find_field(bytes, "ACCOUNT_ID")?;
    if field.format == 0x0004 && field.capacity >= 8 {
        bytes[field.data..field.data + field.capacity].fill(0);
        bytes[field.data..field.data + 8].copy_from_slice(&raw);
        if field.data_len < 8 {
            write_u32(bytes, field.index + 4, 8);
        }
        return Ok(());
    }
    patch_text_field(bytes, "ACCOUNT_ID", account_id)
}

pub fn account_id_present(bytes: &[u8]) -> bool {
    let Ok(field) = find_field(bytes, "ACCOUNT_ID") else {
        return false;
    };
    bytes
        .get(field.data..field.data + field.capacity.min(field.data_len.max(1)))
        .is_some_and(|raw| raw.iter().any(|byte| *byte != 0))
}

/// Clear ACCOUNT_ID so a shared save does not keep the uploader's account.
pub fn clear_account_id(bytes: &mut [u8]) -> Result<(), String> {
    let field = match find_field(bytes, "ACCOUNT_ID") {
        Ok(field) => field,
        Err(_) => return Ok(()),
    };
    bytes[field.data..field.data + field.capacity].fill(0);
    if field.data_len != 0 {
        write_u32(bytes, field.index + 4, 0);
    }
    Ok(())
}

pub fn patch_text(bytes: &mut [u8], key: &str, value: &str) -> Result<(), String> {
    patch_text_field(bytes, key, value)
}

struct Field {
    index: usize,
    format: u16,
    data_len: usize,
    capacity: usize,
    data: usize,
}

fn find_field(bytes: &[u8], key: &str) -> Result<Field, String> {
    if bytes.len() < 20 || &bytes[..4] != b"\x00PSF" {
        return Err("PARAM.SFO is not a PlayStation save file.".into());
    }
    let key_table = read_u32(bytes, 8)? as usize;
    let data_table = read_u32(bytes, 12)? as usize;
    let entries = read_u32(bytes, 16)? as usize;
    if entries > MAX_KEYS || 20 + entries * 16 > bytes.len() {
        return Err("PARAM.SFO could not be read.".into());
    }
    for i in 0..entries {
        let index = 20 + i * 16;
        let key_rel = read_u16(bytes, index)? as usize;
        let key_at = key_table.saturating_add(key_rel);
        if key_at >= bytes.len() {
            continue;
        }
        let found = read_cstr(&bytes[key_at..]).unwrap_or_default();
        if found != key {
            continue;
        }
        let data_len = read_u32(bytes, index + 4)? as usize;
        let max_len = read_u32(bytes, index + 8)? as usize;
        let data_rel = read_u32(bytes, index + 12)? as usize;
        let capacity = max_len.max(data_len);
        let data = data_table.saturating_add(data_rel);
        if capacity == 0 || data.saturating_add(capacity) > bytes.len() {
            return Err("PARAM.SFO could not be read.".into());
        }
        return Ok(Field {
            index,
            format: read_u16(bytes, index + 2)?,
            data_len,
            capacity,
            data,
        });
    }
    Err(format!("PARAM.SFO has no {key}."))
}

fn patch_text_field(bytes: &mut [u8], key: &str, value: &str) -> Result<(), String> {
    let field = find_field(bytes, key)?;
    if field.format != 0x0204 && field.format != 0x0004 {
        return Err(format!("PARAM.SFO could not update {key}."));
    }
    let text = value.as_bytes();
    if text.len() + 1 > field.capacity {
        return Err(format!("{key} does not fit in this save."));
    }
    bytes[field.data..field.data + field.capacity].fill(0);
    bytes[field.data..field.data + text.len()].copy_from_slice(text);
    if text.len() + 1 > field.data_len {
        write_u32(bytes, field.index + 4, (text.len() + 1) as u32);
    }
    Ok(())
}

fn account_bytes(account_id: &str) -> Result<[u8; 8], String> {
    let account_id = account_id.trim();
    if account_id.len() != 16 || !account_id.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("Enter the account ID for re-sign.".into());
    }
    let mut raw = [0u8; 8];
    let chars: Vec<char> = account_id.chars().collect();
    for i in 0..8 {
        let hi = hex_nibble(chars[(7 - i) * 2])?;
        let lo = hex_nibble(chars[(7 - i) * 2 + 1])?;
        raw[i] = (hi << 4) | lo;
    }
    Ok(raw)
}

fn hex_nibble(ch: char) -> Result<u8, String> {
    ch.to_digit(16)
        .map(|value| value as u8)
        .ok_or_else(|| "Enter the account ID for re-sign.".into())
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    rd32(bytes, offset).ok_or_else(|| "PARAM.SFO could not be read.".into())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    rd16(bytes, offset).ok_or_else(|| "PARAM.SFO could not be read.".into())
}

fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
    if let Some(slot) = bytes.get_mut(offset..offset + 4) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

pub fn looks_like_title_id(value: &str) -> bool {
    let value = value.trim();
    let prefix = value.get(..4).unwrap_or("");
    matches!(prefix, "PPSA" | "CUSA" | "PCSA")
        && value.len() >= 8
        && value.len() <= 16
        && value.chars().all(|ch| ch.is_ascii_alphanumeric())
}

pub fn find_title_id(bytes: &[u8]) -> Option<String> {
    find_prefixed_id(bytes, b"PPSA")
        .or_else(|| find_prefixed_id(bytes, b"CUSA"))
        .or_else(|| find_prefixed_id(bytes, b"PCSA"))
}

fn find_prefixed_id(bytes: &[u8], prefix: &[u8]) -> Option<String> {
    if bytes.len() < prefix.len() + 5 {
        return None;
    }
    for i in 0..=bytes.len() - (prefix.len() + 5) {
        if &bytes[i..i + prefix.len()] != prefix {
            continue;
        }
        let rest = &bytes[i + prefix.len()..];
        if rest.len() < 5 || !rest[..5].iter().all(u8::is_ascii_digit) {
            continue;
        }
        // A title ID is the 4-letter prefix and exactly 5 digits, such as
        // PPSA01547. Stop there instead of swallowing trailing characters.
        let id = String::from_utf8_lossy(&bytes[i..i + prefix.len() + 5]).into_owned();
        if looks_like_title_id(&id) {
            return Some(id);
        }
    }
    None
}

fn decode_text(raw: &[u8]) -> String {
    let trimmed = raw.split(|byte| *byte == 0).next().unwrap_or(&[]);
    String::from_utf8_lossy(trimmed).trim().to_string()
}

fn read_cstr(bytes: &[u8]) -> Option<String> {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    if end == 0 || end > 32 {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

fn rd32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

fn rd16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes(slice.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_sfo(title_id: &str, title: &str) -> Vec<u8> {
        let keys = b"TITLE\0TITLE_ID\0";
        let mut data = Vec::new();
        data.extend_from_slice(title.as_bytes());
        data.push(0);
        let title_len = data.len() as u32;
        data.extend_from_slice(title_id.as_bytes());
        data.push(0);
        let title_id_len = (data.len() as u32) - title_len;
        let key_off = 20 + 32;
        let data_off = key_off + keys.len() as u32;
        let mut out = vec![0u8; data_off as usize];
        out[..4].copy_from_slice(b"\x00PSF");
        out[4..8].copy_from_slice(&0x00000101u32.to_le_bytes());
        out[8..12].copy_from_slice(&key_off.to_le_bytes());
        out[12..16].copy_from_slice(&data_off.to_le_bytes());
        out[16..20].copy_from_slice(&2u32.to_le_bytes());
        out[20..22].copy_from_slice(&0u16.to_le_bytes());
        out[23] = 0x02;
        out[24..28].copy_from_slice(&title_len.to_le_bytes());
        out[28..32].copy_from_slice(&0u32.to_le_bytes());
        out[36..38].copy_from_slice(&6u16.to_le_bytes());
        out[39] = 0x02;
        out[40..44].copy_from_slice(&title_id_len.to_le_bytes());
        out[44..48].copy_from_slice(&title_len.to_le_bytes());
        out[key_off as usize..].copy_from_slice(keys);
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn parses_title_id_and_title() {
        let bytes = sample_sfo("PPSA01547", "Example Game");
        let doc = parse(&bytes).expect("sfo");
        assert_eq!(doc.get("TITLE_ID"), Some("PPSA01547"));
        assert_eq!(doc.get("TITLE"), Some("Example Game"));
        assert!(looks_like_title_id("PPSA01547"));
        assert!(!looks_like_title_id("sd"));
    }

    #[test]
    fn patches_an_account_id_as_eight_bytes() {
        let mut bytes = sony_sfo("ACCOUNT_ID", &[0u8; 8], 0x0004);
        patch_account_id(&mut bytes, "0123456789abcdef").expect("patch");
        let field = find_field(&bytes, "ACCOUNT_ID").expect("field");
        assert_eq!(&bytes[field.data..field.data + 8], &[0xef, 0xcd, 0xab, 0x89, 0x67, 0x45, 0x23, 0x01]);
        assert!(account_id_present(&bytes));
        clear_account_id(&mut bytes).expect("clear");
        assert!(!account_id_present(&bytes));
        assert!(bytes[field.data..field.data + 8].iter().all(|byte| *byte == 0));
    }

    fn sony_sfo(key: &str, value: &[u8], format: u16) -> Vec<u8> {
        let mut keys = key.as_bytes().to_vec();
        keys.push(0);
        let key_off = 20 + 16;
        let data_off = key_off + keys.len();
        let mut out = vec![0u8; data_off + value.len()];
        out[..4].copy_from_slice(b"\x00PSF");
        out[8..12].copy_from_slice(&(key_off as u32).to_le_bytes());
        out[12..16].copy_from_slice(&(data_off as u32).to_le_bytes());
        out[16..20].copy_from_slice(&1u32.to_le_bytes());
        out[22..24].copy_from_slice(&format.to_le_bytes());
        out[24..28].copy_from_slice(&(value.len() as u32).to_le_bytes());
        out[28..32].copy_from_slice(&(value.len() as u32).to_le_bytes());
        out[key_off..key_off + keys.len()].copy_from_slice(&keys);
        out[data_off..].copy_from_slice(value);
        out
    }

    #[test]
    fn finds_title_id_inside_params_blob() {
        assert_eq!(
            find_title_id(b"xxxxPPSA01547yyyy").as_deref(),
            Some("PPSA01547")
        );
        assert!(find_title_id(b"sd").is_none());
    }
}

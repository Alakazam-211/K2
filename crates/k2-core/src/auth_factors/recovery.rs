//! Recovery codes: the one-time codes a person keeps for when their
//! authenticator is gone. Pure: making, reading and digesting codes.
//!
//! A code is 10 characters from a 32-character alphabet (50 bits), shown as
//! `xxxxx-xxxxx`. The alphabet leaves out `i`, `l`, `o` and `u`; when a
//! person types one, `i`/`l` read as `1` and `o` as `0`.
//!
//! At rest a code is `HMAC-SHA256(recovery key, tag ‖ subject ‖ code)`, hex.
//! The key is in the vault, so a copy of the database can't be searched
//! for codes offline (50 bits under a plain hash would fall to a GPU), and
//! the subject in the input means one person's code never matches
//! another's row.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::Subject;

/// Codes made at a time.
pub const CODES_PER_SET: usize = 10;
/// Characters in a code (without the dash).
pub const CODE_CHARS: usize = 10;
/// The alphabet (Crockford's base32, lower case).
pub const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
/// Bytes in the vault-held recovery key.
pub const KEY_BYTES: usize = 32;
/// Domain tag in every digest input.
const DIGEST_TAG: &[u8] = b"auth-factors/recovery/v1";

/// A fresh set of codes, displayed form (`xxxxx-xxxxx`).
pub fn generate() -> Result<Vec<Zeroizing<String>>, String> {
    let mut out = Vec::with_capacity(CODES_PER_SET);
    for _ in 0..CODES_PER_SET {
        let mut raw = Zeroizing::new([0u8; CODE_CHARS]);
        getrandom::getrandom(&mut raw[..]).map_err(|e| format!("random: {e}"))?;
        let mut s = Zeroizing::new(String::with_capacity(CODE_CHARS + 1));
        for (i, b) in raw.iter().enumerate() {
            if i == CODE_CHARS / 2 {
                s.push('-');
            }
            // 256 is a multiple of 32: the low five bits are uniform.
            s.push(ALPHABET[(b & 31) as usize] as char);
        }
        out.push(s);
    }
    Ok(out)
}

/// A typed code in its stored form: lower case, dashes and spaces
/// dropped, `i`/`l` → `1`, `o` → `0`. `None` unless exactly
/// [`CODE_CHARS`] alphabet characters remain.
pub fn normalize(code: &str) -> Option<Zeroizing<String>> {
    let mut s = Zeroizing::new(String::with_capacity(CODE_CHARS));
    for ch in code.chars() {
        if ch == '-' || ch.is_ascii_whitespace() {
            continue;
        }
        let c = match ch.to_ascii_lowercase() {
            'i' | 'l' => '1',
            'o' => '0',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return None;
        }
        s.push(c);
        if s.len() > CODE_CHARS {
            return None;
        }
    }
    (s.len() == CODE_CHARS).then_some(s)
}

/// Domain tag of a key's id.
const KEY_ID_TAG: &[u8] = b"auth-factors/recovery/key-id/v1";

/// The id of a recovery key: its fingerprint, 16 hex characters
/// (`HMAC-SHA256(key, tag)`, first 8 bytes). Stored with every digest, so a
/// code made under another key is told apart from a wrong code.
pub fn key_id(key: &[u8]) -> String {
    let mut mac = match <Hmac<Sha256> as Mac>::new_from_slice(key) {
        Ok(m) => m,
        Err(_) => unreachable!("HMAC accepts any key length"),
    };
    mac.update(KEY_ID_TAG);
    mac.finalize().into_bytes()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// The stored digest of a normalized code for `subject`.
pub fn digest(key: &[u8], subject: &Subject, normalized: &str) -> String {
    let mut mac = match <Hmac<Sha256> as Mac>::new_from_slice(key) {
        Ok(m) => m,
        Err(_) => unreachable!("HMAC accepts any key length"),
    };
    mac.update(DIGEST_TAG);
    mac.update(&[0]);
    mac.update(&subject.digest_input());
    mac.update(&[0]);
    mac.update(normalized.as_bytes());
    mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

//! The handover's one message shape (PRD 6.5, M8).
//!
//! ```text
//! u32 (big-endian)  header length
//! header            JSON object, no secrets; its "secrets" array lists
//!                   each secret that follows: tag, len, service, account
//!                   (and the origin a sign-in is bound to)
//! for each secret:  u8 tag, u32 (big-endian) length, the raw bytes
//! ```
//!
//! Secrets are read straight into one [`SecretBuf`] at the sizes the header
//! declared, and written straight from where they are held. The header is
//! the only JSON; no secret ever passes through a JSON string, a
//! `serde_json::Value` or base64. Every message on the socket, both ways,
//! is a frame (a frame with no secrets is just a header).

use std::io::{Read, Write};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::secret_buf::{SecretBuf, MAX_CAPACITY};

/// The largest header.
pub const MAX_HEADER: usize = 64 * 1024;
/// The largest single secret.
pub const MAX_SECRET: usize = 64 * 1024;
/// The most secrets in one frame.
pub const MAX_SECRETS: usize = 4096;

/// What each secret is (the tag byte before it).
pub mod tag {
    pub const VAULT_KEK: u8 = 1;
    pub const VAULT_KEK_NEXT: u8 = 2;
    pub const VAULT_ANCHOR: u8 = 3;
    pub const CONNECT_ACCOUNT: u8 = 4;
    pub const HOST_TOKEN: u8 = 5;
    pub const HOST_PASSWORD: u8 = 6;
    pub const VOICE_DEVICE: u8 = 7;
    /// The one-time retire secret (PRD 6.5, v2.1 V1).
    pub const RETIRE_SECRET: u8 = 8;

    /// Every tag this version knows.
    pub const ALL: [u8; 8] = [VAULT_KEK, VAULT_KEK_NEXT, VAULT_ANCHOR, CONNECT_ACCOUNT, HOST_TOKEN, HOST_PASSWORD, VOICE_DEVICE, RETIRE_SECRET];
}

/// One secret's line in the header: what it is, never what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretEntry {
    pub tag: u8,
    pub len: u32,
    /// The keychain service it was read from (K2's name).
    pub service: String,
    /// Its account.
    pub account: String,
    /// For a server sign-in: the exact origin (`https://host:port`) it was
    /// saved for. It may only ever be sent there (PRD 8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// Why a frame was refused.
#[derive(Debug)]
pub enum FrameError {
    Io(std::io::Error),
    Bad(String),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::Io(e) => write!(f, "{e}"),
            FrameError::Bad(s) => f.write_str(s),
        }
    }
}

impl From<std::io::Error> for FrameError {
    fn from(e: std::io::Error) -> Self {
        FrameError::Io(e)
    }
}

fn bad<T>(s: impl Into<String>) -> Result<T, FrameError> {
    Err(FrameError::Bad(s.into()))
}

/// A frame read off the socket.
#[derive(Debug)]
pub struct Frame {
    /// The header, without its `secrets` array.
    pub header: serde_json::Map<String, serde_json::Value>,
    /// Each secret's line and where its bytes are in [`Frame::secrets`].
    pub entries: Vec<(SecretEntry, Range<usize>)>,
    /// All the secrets' bytes.
    pub secrets: SecretBuf,
}

impl Frame {
    /// A string field of the header.
    pub fn str_field(&self, key: &str) -> Option<&str> {
        self.header.get(key).and_then(|v| v.as_str())
    }

    /// The bytes of entry `i`.
    pub fn secret(&self, i: usize) -> &[u8] {
        self.secrets.get(self.entries[i].1.clone())
    }
}

fn read_u32(r: &mut impl Read) -> Result<u32, FrameError> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

/// Read one frame.
pub fn read_frame(r: &mut impl Read) -> Result<Frame, FrameError> {
    let hlen = read_u32(r)? as usize;
    if hlen == 0 || hlen > MAX_HEADER {
        return bad(format!("a header of {hlen} bytes"));
    }
    let mut hbytes = vec![0u8; hlen];
    r.read_exact(&mut hbytes)?;
    let value: serde_json::Value = serde_json::from_slice(&hbytes).map_err(|e| FrameError::Bad(format!("the header isn't JSON ({e})")))?;
    let serde_json::Value::Object(mut header) = value else {
        return bad("the header isn't a JSON object");
    };
    let list = header.remove("secrets").unwrap_or(serde_json::Value::Array(Vec::new()));
    let list: Vec<SecretEntry> = serde_json::from_value(list).map_err(|e| FrameError::Bad(format!("the header's secrets list is malformed ({e})")))?;
    if list.len() > MAX_SECRETS {
        return bad(format!("{} secrets, more than {MAX_SECRETS}", list.len()));
    }
    let mut total = 0usize;
    for e in &list {
        if !tag::ALL.contains(&e.tag) {
            return bad(format!("an unknown secret tag {}", e.tag));
        }
        if e.len as usize > MAX_SECRET {
            return bad(format!("a secret of {} bytes", e.len));
        }
        total += e.len as usize;
    }
    if total > MAX_CAPACITY {
        return bad(format!("{total} secret bytes"));
    }
    let mut secrets = SecretBuf::with_capacity(total)?;
    let mut entries = Vec::with_capacity(list.len());
    for e in list {
        let mut t = [0u8; 1];
        r.read_exact(&mut t)?;
        if t[0] != e.tag {
            return bad(format!("secret tag {} where the header said {}", t[0], e.tag));
        }
        let len = read_u32(r)?;
        if len != e.len {
            return bad(format!("a secret of {len} bytes where the header said {}", e.len));
        }
        let range = secrets.read_exact_from(r, len as usize)?;
        entries.push((e, range));
    }
    Ok(Frame { header, entries, secrets })
}

/// Write one frame: `header` (an object with no `secrets` key) and each
/// secret's line and bytes. The lines' `len` are set from the bytes.
pub fn write_frame(w: &mut impl Write, header: serde_json::Value, items: &[(SecretEntry, &[u8])]) -> Result<(), FrameError> {
    let serde_json::Value::Object(mut map) = header else {
        return bad("a header must be a JSON object");
    };
    if map.contains_key("secrets") {
        return bad("the header's secrets list is the frame's own");
    }
    if items.len() > MAX_SECRETS {
        return bad("too many secrets");
    }
    let mut lines = Vec::with_capacity(items.len());
    for (e, bytes) in items {
        if !tag::ALL.contains(&e.tag) || bytes.len() > MAX_SECRET {
            return bad("a secret this frame can't carry");
        }
        let mut e = e.clone();
        e.len = bytes.len() as u32;
        lines.push(e);
    }
    map.insert("secrets".into(), serde_json::to_value(&lines).map_err(|e| FrameError::Bad(e.to_string()))?);
    let hbytes = serde_json::to_vec(&serde_json::Value::Object(map)).map_err(|e| FrameError::Bad(e.to_string()))?;
    if hbytes.len() > MAX_HEADER {
        return bad("the header is too large");
    }
    w.write_all(&(hbytes.len() as u32).to_be_bytes())?;
    w.write_all(&hbytes)?;
    for (e, bytes) in items {
        w.write_all(&[e.tag])?;
        w.write_all(&(bytes.len() as u32).to_be_bytes())?;
        w.write_all(bytes)?;
    }
    w.flush()?;
    Ok(())
}

/// A frame with no secrets.
pub fn write_header(w: &mut impl Write, header: serde_json::Value) -> Result<(), FrameError> {
    write_frame(w, header, &[])
}

/// A secret's line (its `len` is filled in when written).
pub fn entry(tag: u8, service: &str, account: &str, origin: Option<&str>) -> SecretEntry {
    SecretEntry { tag, len: 0, service: service.to_string(), account: account.to_string(), origin: origin.map(str::to_string) }
}

#[cfg(test)]
#[path = "frame_tests.rs"]
mod tests;

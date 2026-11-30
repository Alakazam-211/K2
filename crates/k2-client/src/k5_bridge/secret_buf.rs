//! One locked buffer for the handover's secrets (PRD 6.5, M8).
//!
//! Every secret K2 hands over lives in exactly one place in K2's memory:
//! this buffer, allocated once at its full size, locked into RAM (`mlock`,
//! so it is never written to swap) and wiped when dropped. Secrets are
//! read into it straight from their source (a keychain read, a pipe, a
//! socket) and written out of it straight to the socket, as byte ranges:
//! never a `String`, never a `serde_json::Value`, never base64.

use std::io::Read;
use std::ops::Range;

use zeroize::Zeroize;

/// The most one buffer holds (all of a handover's secrets together).
pub const MAX_CAPACITY: usize = 1 << 20;

/// A fixed-size, locked, wiped-on-drop byte buffer.
pub struct SecretBuf {
    buf: Box<[u8]>,
    len: usize,
    locked: bool,
}

impl std::fmt::Debug for SecretBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretBuf({} of {} bytes, locked: {})", self.len, self.buf.len(), self.locked)
    }
}

impl SecretBuf {
    /// A buffer of `capacity` bytes, locked into memory. On Unix a failed
    /// `mlock` is an error: the caller hands over nothing.
    pub fn with_capacity(capacity: usize) -> std::io::Result<SecretBuf> {
        if capacity > MAX_CAPACITY {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "more secret bytes than a handover holds"));
        }
        let buf = vec![0u8; capacity.max(1)].into_boxed_slice();
        // Only Unix locks the pages (and so changes `locked` below).
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut out = SecretBuf { buf, len: 0, locked: false };
        #[cfg(unix)]
        {
            // SAFETY: the pointer and length are this live allocation's.
            let rc = unsafe { libc::mlock(out.buf.as_ptr().cast(), out.buf.len()) };
            if rc != 0 {
                return Err(std::io::Error::last_os_error());
            }
            out.locked = true;
        }
        Ok(out)
    }

    /// Whether the pages are locked into memory.
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Bytes used.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Room left.
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.len
    }

    /// Copy `bytes` in; the range they landed at.
    pub fn push(&mut self, bytes: &[u8]) -> std::io::Result<Range<usize>> {
        let at = self.reserve(bytes.len())?;
        self.buf[at.clone()].copy_from_slice(bytes);
        Ok(at)
    }

    /// Read exactly `n` bytes from `r` straight into the buffer.
    pub fn read_exact_from(&mut self, r: &mut impl Read, n: usize) -> std::io::Result<Range<usize>> {
        let at = self.reserve(n)?;
        if let Err(e) = r.read_exact(&mut self.buf[at.clone()]) {
            self.buf[at.clone()].zeroize();
            self.len = at.start;
            return Err(e);
        }
        Ok(at)
    }

    /// Read everything `r` gives (up to the room left) into the buffer.
    /// More than the room left is an error.
    pub fn read_to_end_from(&mut self, r: &mut impl Read) -> std::io::Result<Range<usize>> {
        let start = self.len;
        loop {
            if self.len == self.buf.len() {
                let mut probe = [0u8; 1];
                return match r.read(&mut probe)? {
                    0 => Ok(start..self.len),
                    _ => {
                        probe.zeroize();
                        self.buf[start..self.len].zeroize();
                        self.len = start;
                        Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "a secret larger than its room"))
                    }
                };
            }
            let n = match r.read(&mut self.buf[self.len..]) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    self.buf[start..self.len].zeroize();
                    self.len = start;
                    return Err(e);
                }
            };
            if n == 0 {
                return Ok(start..self.len);
            }
            self.len += n;
        }
    }

    /// Drop trailing bytes of `range` equal to `b` (a newline a tool
    /// printed after a value); the shorter range.
    pub fn trim_end(&self, range: Range<usize>, b: u8) -> Range<usize> {
        let mut end = range.end;
        while end > range.start && self.buf[end - 1] == b {
            end -= 1;
        }
        range.start..end
    }

    fn reserve(&mut self, n: usize) -> std::io::Result<Range<usize>> {
        if n > self.remaining() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "no room for a secret"));
        }
        let at = self.len..self.len + n;
        self.len += n;
        Ok(at)
    }

    /// The bytes at `range`.
    pub fn get(&self, range: Range<usize>) -> &[u8] {
        &self.buf[range]
    }

    /// Wipe everything now (also done on drop).
    pub fn wipe(&mut self) {
        self.buf.zeroize();
        self.len = 0;
    }
}

impl Drop for SecretBuf {
    fn drop(&mut self) {
        self.buf.zeroize();
        #[cfg(unix)]
        if self.locked {
            // SAFETY: the same allocation that was locked.
            unsafe {
                libc::munlock(self.buf.as_ptr().cast(), self.buf.len());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_reads_and_wipes() {
        let mut b = SecretBuf::with_capacity(16).expect("lock 16 bytes");
        #[cfg(unix)]
        assert!(b.is_locked());
        let a = b.push(b"abc").unwrap();
        let c = b.read_exact_from(&mut &b"defg"[..], 4).unwrap();
        assert_eq!(b.get(a), b"abc");
        assert_eq!(b.get(c.clone()), b"defg");
        assert!(b.push(&[0u8; 10]).is_err(), "no room");
        let t = b.read_to_end_from(&mut &b"xy\n\n"[..]).unwrap();
        assert_eq!(b.get(b.trim_end(t, b'\n')), b"xy");
        b.wipe();
        assert!(b.is_empty());
        assert_eq!(b.get(c), &[0u8; 4]);
    }

    #[test]
    fn a_short_read_leaves_nothing_behind() {
        let mut b = SecretBuf::with_capacity(8).unwrap();
        assert!(b.read_exact_from(&mut &b"abc"[..], 5).is_err());
        assert_eq!(b.len(), 0);
        let mut big = &[7u8; 20][..];
        assert!(b.read_to_end_from(&mut big).is_err());
        assert_eq!(b.len(), 0);
        assert_eq!(b.get(0..8), &[0u8; 8], "the partial read was wiped");
    }

    #[test]
    fn capacity_is_capped() {
        assert!(SecretBuf::with_capacity(MAX_CAPACITY + 1).is_err());
    }
}

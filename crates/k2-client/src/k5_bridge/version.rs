//! Versions and the lowest K5 that K2 serves (PRD 6.4, v2.1 V5).
//!
//! The rule:
//! - a version is `MAJOR.MINOR.PATCH`, then an optional pre-release
//!   (`-rc.2`) and optional build metadata (`+…`), as in SemVer 2.0;
//! - parts compare as numbers; a pre-release sorts below its release, and
//!   pre-releases compare by their dot-separated parts (numeric parts as
//!   numbers, below any text part; more parts sort higher when the rest is
//!   equal);
//! - build metadata is ignored;
//! - a version that doesn't parse fails every check (no leading `v`, no
//!   empty part, no leading zero in a number, nothing but `[0-9A-Za-z-]`).
//!
//! The floor: K2 0.46.20 serves only a K5 handover helper whose signed
//! `CFBundleVersion` is at least `max(0.47.0, the highest minReceiver it has
//! accepted)`. 0.47.0 is built in. A `minReceiver` from a verified
//! successor block can raise the stored floor and never lower it, so a
//! replayed older block or an edited file can't take it down.

use std::cmp::Ordering;

/// The built-in floor: the first K5. Never lowered.
pub const BUILTIN_RECEIVER_FLOOR: &str = "0.47.0";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ident {
    Num(u64),
    Text(String),
}

/// A parsed version (build metadata dropped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<Ident>,
}

fn number(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

fn ident_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

impl Version {
    /// Parse by the rule above; `None` when it doesn't parse.
    pub fn parse(s: &str) -> Option<Version> {
        let (rest, build) = match s.split_once('+') {
            Some((r, b)) => (r, Some(b)),
            None => (s, None),
        };
        if let Some(b) = build {
            if !b.split('.').all(ident_ok) {
                return None;
            }
        }
        let (core, pre) = match rest.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (rest, None),
        };
        let mut nums = core.split('.');
        let major = number(nums.next()?)?;
        let minor = number(nums.next()?)?;
        let patch = number(nums.next()?)?;
        if nums.next().is_some() {
            return None;
        }
        let mut idents = Vec::new();
        if let Some(p) = pre {
            for part in p.split('.') {
                if !ident_ok(part) {
                    return None;
                }
                if part.bytes().all(|b| b.is_ascii_digit()) {
                    idents.push(Ident::Num(number(part)?));
                } else {
                    idents.push(Ident::Text(part.to_string()));
                }
            }
        }
        Some(Version { major, minor, patch, pre: idents })
    }

    /// Whether this is a pre-release (`-rc.2`).
    pub fn is_pre_release(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (i, p) in self.pre.iter().enumerate() {
            f.write_str(if i == 0 { "-" } else { "." })?;
            match p {
                Ident::Num(n) => write!(f, "{n}")?,
                Ident::Text(t) => f.write_str(t)?,
            }
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let o = match (a, b) {
                            (Ident::Num(x), Ident::Num(y)) => x.cmp(y),
                            (Ident::Num(_), Ident::Text(_)) => Ordering::Less,
                            (Ident::Text(_), Ident::Num(_)) => Ordering::Greater,
                            (Ident::Text(x), Ident::Text(y)) => x.as_bytes().cmp(y.as_bytes()),
                        };
                        if o != Ordering::Equal {
                            return o;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The built-in floor, parsed.
pub fn builtin_floor() -> Version {
    Version::parse(BUILTIN_RECEIVER_FLOOR).expect("the built-in floor parses")
}

/// Where the accepted floor is kept. On a Mac it is an item K2's daemon
/// created (`mac::keychain`), so another program can't edit it without a
/// prompt; tests use memory.
pub trait FloorStore {
    /// The stored floor, if any.
    fn load(&self) -> Result<Option<String>, String>;
    /// Replace the stored floor.
    fn store(&self, version: &str) -> Result<(), String>;
}

/// The floor now: `max(built-in, stored)`. A stored value that doesn't
/// parse is an error (the caller serves nothing), never "no floor".
pub fn current_floor(store: &dyn FloorStore) -> Result<Version, String> {
    let builtin = builtin_floor();
    match store.load()? {
        None => Ok(builtin),
        Some(s) => {
            let v = Version::parse(&s).ok_or_else(|| format!("the stored K5 floor {s:?} doesn't parse"))?;
            Ok(if v > builtin { v } else { builtin })
        }
    }
}

/// A verified successor block named `min_receiver`: raise the stored floor
/// when it is higher, never lower it. Returns the floor afterwards. A
/// `min_receiver` that doesn't parse changes nothing (it is not a floor).
pub fn accept_min_receiver(store: &dyn FloorStore, min_receiver: &str) -> Result<Version, String> {
    let now = current_floor(store)?;
    match Version::parse(min_receiver) {
        Some(v) if v > now => {
            store.store(&v.to_string())?;
            Ok(v)
        }
        _ => Ok(now),
    }
}

/// Whether a peer's signed version meets `floor`. A version that doesn't
/// parse fails.
pub fn meets_floor(peer_version: &str, floor: &Version) -> bool {
    Version::parse(peer_version).is_some_and(|v| v >= *floor)
}

/// A floor kept in memory (tests).
#[derive(Default)]
pub struct MemFloor(pub std::sync::Mutex<Option<String>>);

impl FloorStore for MemFloor {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|_| "poisoned")?.clone())
    }
    fn store(&self, version: &str) -> Result<(), String> {
        *self.0.lock().map_err(|_| "poisoned")? = Some(version.to_string());
        Ok(())
    }
}

#[cfg(test)]
#[path = "version_tests.rs"]
mod tests;

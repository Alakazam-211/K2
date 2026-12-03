//! Who is on the other end: the code-signature rules both ends hold each
//! other to (PRD 6.3, 6.4, 6.6, 11.3; M2, v2.1 Q15).
//!
//! The facts come from the kernel's audit token for the connected process
//! (`LOCAL_PEERTOKEN`, never `LOCAL_PEERPID`), through Security.framework
//! (`mac::code`). This file holds only the rules over those facts, so they
//! run in tests on any system with made-up facts.
//!
//! Three identities, each with its own rules:
//! - **K5's handover helper** (`dev.k5.app.handover`), the only peer that
//!   may `receive`: Developer ID, the hardened-runtime flags CS_VALID,
//!   CS_HARD, CS_KILL and CS_RUNTIME, never CS_DEBUGGED, none of the
//!   loosening entitlements, a signed version at or above the floor read
//!   from the same code that is running (cdhash match), brand mark `k5`,
//!   not translocated, inside the K5.app the app checked, same user.
//! - **K2's app** (`dev.k2.app`), the only peer that may send `app-set`:
//!   Developer ID, CS_VALID and CS_RUNTIME, not debugged, no
//!   `get-task-allow`, brand mark `k2`, same user.
//! - **K5's daemon** (`dev.k5.app.daemon`), the only peer K5's takeover
//!   engine answers "go" on its takeover socket (PRD 11.3; since the 12-02
//!   ruling no lock is passed): Developer ID, CS_VALID and CS_RUNTIME, not
//!   debugged, no `get-task-allow` (it keeps `disable-library-validation`,
//!   tolerated on that side only), brand mark `k5`, same user.
//! - **K2's daemon as the handover's sender** (`dev.k2.app.daemon`, what
//!   K5's helper holds the socket's listener to, v2.1 Q15): K2's daemon's
//!   rules, plus a signed version at or above the bridge (0.46.20) read
//!   from the same code that is running (cdhash match). It keeps
//!   `disable-library-validation` (it loads plugins), tolerated there only.
//! - **K5's app** (`dev.k5.app`, the engine's host), as K5's daemon holds
//!   the takeover socket's listener to before it moves the home: Developer
//!   ID, CS_VALID and CS_RUNTIME, not debugged, no `get-task-allow`, brand
//!   mark `k5`, same user.
//!
//! There is no other path: no development certificate, no team-only
//! requirement, no environment variable that names another identity.

use std::path::{Path, PathBuf};

use super::version::{meets_floor, Version};

/// Our Apple team.
pub const TEAM_ID: &str = "36B8R93HXV";

/// K5's handover helper, the only receiver.
pub const RECEIVER_ID: &str = "dev.k5.app.handover";
/// The helper's bundle inside K5.app.
pub const RECEIVER_BUNDLE: &str = "K5 Handover.app";
/// K5's daemon, the only peer K5's takeover engine answers "go".
pub const K5_DAEMON_ID: &str = "dev.k5.app.daemon";
/// K5's app (the takeover engine runs in it).
pub const K5_APP_ID: &str = "dev.k5.app";
/// K2's app, the only sender of `app-set`.
pub const K2_APP_ID: &str = "dev.k2.app";
/// K2's daemon (what K5's helper holds K2 to).
pub const K2_DAEMON_ID: &str = "dev.k2.app.daemon";

/// The brand marks (`k2_brand::mark`).
pub const K5_MARK: &str = "k5";
pub const K2_MARK: &str = "k2";

/// The code requirement for `identifier`: a Developer ID certificate of
/// our team (the Developer ID intermediate and leaf; an Apple Development
/// or Mac App Store certificate of our team fails).
pub fn developer_id_requirement(identifier: &str) -> String {
    format!(
        "anchor apple generic \
         and certificate 1[field.1.2.840.113635.100.6.2.6] exists \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] exists \
         and certificate leaf[subject.OU] = \"{TEAM_ID}\" \
         and identifier \"{identifier}\""
    )
}

/// K5's app (a keychain reader K5's handover helper names).
pub const K5_APP_ID: &str = "dev.k5.app";

/// The designated requirement `codesign` gives a Developer ID program of
/// our team named `identifier` (what a keychain access list stores for
/// it). Compared after the system compiles and prints it again.
pub fn designated_requirement(identifier: &str) -> String {
    format!(
        "identifier \"{identifier}\" \
         and anchor apple generic \
         and certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ \
         and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ \
         and certificate leaf[subject.OU] = \"{TEAM_ID}\""
    )
}

/// Code-signing status flags (`<kern/cs_blobs.h>`), as the dynamic signing
/// information reports them for a running process.
pub mod cs {
    pub const VALID: u32 = 0x0000_0001;
    pub const GET_TASK_ALLOW: u32 = 0x0000_0004;
    pub const HARD: u32 = 0x0000_0100;
    pub const KILL: u32 = 0x0000_0200;
    pub const RUNTIME: u32 = 0x0001_0000;
    pub const DEBUGGED: u32 = 0x1000_0000;
}

/// Entitlements that loosen a process; none may be on a receiver.
pub const LOOSENING_ENTITLEMENTS: [&str; 4] = [
    "com.apple.security.get-task-allow",
    "com.apple.security.cs.allow-dyld-environment-variables",
    "com.apple.security.cs.disable-library-validation",
    "com.apple.security.cs.allow-unsigned-executable-memory",
];
/// The one a daemon (K2's, K5's) keeps: it loads plugins.
pub const DISABLE_LIBRARY_VALIDATION: &str = "com.apple.security.cs.disable-library-validation";

/// What the system says about the process on the other end.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PeerFacts {
    /// Its user id (from the audit token).
    pub uid: u32,
    /// `SecCodeCheckValidity` (strict) passed against
    /// [`developer_id_requirement`] for the identity asked about.
    pub satisfies_requirement: bool,
    /// The signing identifier.
    pub identifier: Option<String>,
    /// The running process's code-signing status flags.
    pub cs_status: u32,
    /// Entitlement keys set to true in its signature.
    pub entitlements: Vec<String>,
    /// `CFBundleVersion` from the signed `Info.plist` of the static code
    /// taken from the running code (the running architecture's slice).
    pub signed_version: Option<String>,
    /// The running process's cdhash.
    pub running_cdhash: Option<Vec<u8>>,
    /// The cdhash of the static code the version was read from.
    pub static_cdhash: Option<Vec<u8>>,
    /// The brand mark in its main executable.
    pub brand_mark: Option<String>,
    /// Its main executable's path.
    pub executable: Option<PathBuf>,
    /// Whether it runs from an App Translocation copy.
    pub translocated: bool,
}

/// Who a peer must be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Identity {
    /// K5's handover helper, at or above `floor`, inside `k5_app` (the
    /// K5.app that passed the app's download checks).
    Receiver { floor: Version, k5_app: PathBuf },
    /// K2's own app.
    K2App,
    /// K5's daemon (the takeover socket's client).
    K5Daemon,
    /// K5's app, as K5's daemon holds the takeover socket's listener to.
    K5App,
    /// K2's daemon, as K2's app holds the socket's listener to before it
    /// sends its items.
    K2Daemon,
    /// K2's daemon at or above `floor` (the bridge, 0.46.20), as K5's
    /// handover helper holds the socket's listener to before it asks for
    /// anything (PRD 6.4, v2.1 Q15).
    K2Bridge { floor: Version },
}

impl Identity {
    /// The signing identifier this identity's requirement names.
    pub fn identifier(&self) -> &'static str {
        match self {
            Identity::Receiver { .. } => RECEIVER_ID,
            Identity::K2App => K2_APP_ID,
            Identity::K5Daemon => K5_DAEMON_ID,
            Identity::K2Daemon | Identity::K2Bridge { .. } => K2_DAEMON_ID,
            Identity::K5App => K5_APP_ID,
        }
    }

    /// The full code requirement.
    pub fn requirement(&self) -> String {
        developer_id_requirement(self.identifier())
    }
}

/// A refused peer: a short code for the audit line and the screen, and
/// what failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub detail: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

fn refuse(code: &'static str, detail: impl Into<String>) -> Result<(), Refusal> {
    Err(Refusal { code, detail: detail.into() })
}

/// The executable a receiver must be: inside `<k5_app>/Contents/Helpers/
/// K5 Handover.app/Contents/MacOS/`.
fn inside_receiver_bundle(exe: &Path, k5_app: &Path) -> bool {
    let macos = k5_app.join("Contents").join("Helpers").join(RECEIVER_BUNDLE).join("Contents").join("MacOS");
    exe.parent() == Some(macos.as_path())
}

/// Hold `facts` to `who`'s rules. `own_uid` is this process's user.
pub fn check(who: &Identity, facts: &PeerFacts, own_uid: u32) -> Result<(), Refusal> {
    if facts.uid != own_uid {
        return refuse("peer-check:uid", format!("the peer runs as uid {}, not {own_uid}", facts.uid));
    }
    if !facts.satisfies_requirement {
        return refuse("peer-check:requirement", format!("the peer isn't Developer ID code of team {TEAM_ID} named {}", who.identifier()));
    }
    if facts.identifier.as_deref() != Some(who.identifier()) {
        return refuse("peer-check:identifier", format!("the peer is {:?}, not {}", facts.identifier, who.identifier()));
    }
    let s = facts.cs_status;
    if s & cs::VALID == 0 {
        return refuse("peer-check:flags", "the peer's signature isn't valid now (CS_VALID is off)");
    }
    if s & cs::RUNTIME == 0 {
        return refuse("peer-check:flags", "the peer doesn't run with the hardened runtime");
    }
    if s & cs::DEBUGGED != 0 {
        return refuse("peer-check:flags", "a debugger is attached to the peer");
    }
    if s & cs::GET_TASK_ALLOW != 0 {
        return refuse("peer-check:flags", "the peer allows other processes to attach (get-task-allow)");
    }
    let has = |k: &str| facts.entitlements.iter().any(|e| e == k);
    let mark_ok = |want: &str| facts.brand_mark.as_deref() == Some(want);
    match who {
        Identity::Receiver { floor, k5_app } => {
            if s & cs::HARD == 0 || s & cs::KILL == 0 {
                return refuse("peer-check:flags", "the helper isn't signed with the hard and kill options");
            }
            if let Some(e) = LOOSENING_ENTITLEMENTS.iter().find(|e| has(e)) {
                return refuse("peer-check:entitlement", format!("the helper carries {e}"));
            }
            let Some(version) = facts.signed_version.as_deref() else {
                return refuse("k5-too-old", "the helper's signed version can't be read");
            };
            if !meets_floor(version, floor) {
                return refuse("k5-too-old", format!("the helper is {version}, below {floor}"));
            }
            match (&facts.running_cdhash, &facts.static_cdhash) {
                (Some(a), Some(b)) if !a.is_empty() && a == b => {}
                _ => return refuse("peer-check:cdhash", "the running helper isn't the code its version was read from"),
            }
            if !mark_ok(K5_MARK) {
                return refuse("peer-check:brand", format!("the helper's brand mark is {:?}, not {K5_MARK}", facts.brand_mark));
            }
            if facts.translocated {
                return refuse("peer-check:translocated", "the helper runs from a translocated copy");
            }
            match &facts.executable {
                Some(exe) if inside_receiver_bundle(exe, k5_app) => {}
                other => return refuse("peer-check:path", format!("the helper at {other:?} isn't inside {}", k5_app.display())),
            }
        }
        Identity::K2App | Identity::K5App => {
            if has(LOOSENING_ENTITLEMENTS[0]) {
                return refuse("peer-check:entitlement", "the app carries get-task-allow");
            }
            let want = if *who == Identity::K5App { K5_MARK } else { K2_MARK };
            if !mark_ok(want) {
                return refuse("peer-check:brand", format!("the app's brand mark is {:?}, not {want}", facts.brand_mark));
            }
        }
        Identity::K2Bridge { floor } => {
            if has(LOOSENING_ENTITLEMENTS[0]) {
                return refuse("peer-check:entitlement", "K2's daemon carries get-task-allow");
            }
            let Some(version) = facts.signed_version.as_deref() else {
                return refuse("k2-too-old", "K2's daemon's signed version can't be read");
            };
            if !meets_floor(version, floor) {
                return refuse("k2-too-old", format!("K2's daemon is {version}, below {floor}"));
            }
            match (&facts.running_cdhash, &facts.static_cdhash) {
                (Some(a), Some(b)) if !a.is_empty() && a == b => {}
                _ => return refuse("peer-check:cdhash", "the running K2 daemon isn't the code its version was read from"),
            }
            if !mark_ok(K2_MARK) {
                return refuse("peer-check:brand", format!("K2's daemon's brand mark is {:?}, not {K2_MARK}", facts.brand_mark));
            }
        }
        Identity::K5Daemon | Identity::K2Daemon => {
            if has(LOOSENING_ENTITLEMENTS[0]) {
                return refuse("peer-check:entitlement", "the daemon carries get-task-allow");
            }
            let want = if *who == Identity::K5Daemon { K5_MARK } else { K2_MARK };
            if !mark_ok(want) {
                return refuse("peer-check:brand", format!("the daemon's brand mark is {:?}, not {want}", facts.brand_mark));
            }
        }
    }
    Ok(())
}

/// The peer on one connection, captured when it connected.
pub trait CapturedPeer: Send {
    /// The facts, checking the signature against `who`'s requirement.
    fn facts(&mut self, who: &Identity) -> Result<PeerFacts, String>;
    /// Check the same code's validity again, right before writing to it.
    fn recheck(&self, who: &Identity) -> Result<(), String>;
    /// Whether the exact process captured (its pid and pid version) still
    /// runs. K5's handover helper writes the vault key only once the K2
    /// daemon it received from is gone (PRD 6.9 step 6). An inspector that
    /// can't tell answers `Ok(true)`: still running, so nothing is written.
    fn running(&self) -> Result<bool, String> {
        Ok(true)
    }
}

/// Captures the peer of a connected socket (its audit token).
pub trait PeerInspector: Send + Sync {
    #[cfg(unix)]
    fn capture(&self, stream: &std::os::unix::net::UnixStream) -> Result<Box<dyn CapturedPeer>, String>;
}

/// Static checks on a program on disk (the marker's owner).
pub trait CodeCheck {
    /// Whether the program at `path` satisfies `requirement` now.
    fn satisfies(&self, path: &Path, requirement: &str) -> Result<bool, String>;
}

/// The brand id a binary's mark names, read as bytes, never run (after the
/// K5 takeover lane's reader, L2): the mark's one reader,
/// `k2_brand::mark::find_mark_in`, on the bytes the caller read. A mark is
/// the whole block (two different marks give none; the prefix alone, as a
/// string in other data, doesn't count); anything else gives `None`.
pub fn brand_mark_in(bytes: &[u8]) -> Option<String> {
    k2_brand::mark::find_mark_in(bytes)
}

#[cfg(test)]
#[path = "peer_tests.rs"]
mod tests;

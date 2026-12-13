//! K5's daemon's part in the takeover (PRD 6.9 steps 7, 9 and 11; 11.3 as
//! ruled 2026-12-02). Brand k5 only.
//!
//! - [`before_move`]: at boot, before L4's home move. With no pending flag
//!   there is no takeover and the move runs as L4 built it. With K5's
//!   pending flag, the daemon checks in on the engine's takeover socket
//!   (in K5's journal folder, found from the user record exactly as K2
//!   finds it), holds the listener to K5's app, and moves the home only on
//!   the engine's "go". No lock is received: the move takes `daemon.lock`
//!   itself to prove no daemon runs, closes it, and renames (a K2 daemon
//!   that slipped in makes it refuse). A pending switch without the go,
//!   or a go whose move didn't land ([`after_go`]), stops the daemon: K5
//!   never runs on `~/.k2` for any window, and never makes a fresh `~/.k5`
//!   (D4).
//! - [`K5Marker`]: the commit, once the daemon answers ready: the marker
//!   (`takeover_marker::write_marker`), then the `k5-handover` audit entry,
//!   then the pending flag removed and the handoff file `committed`.
//! - [`undo_home_main`]: `k5-daemon --k5-home-undo`, the engine's undo of
//!   the home move (L4's rollback through this binary's stores).

use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_core::home_move::{HomeMarker, MoveRecord};
use k2_core::k5_bridge::pending::{pending_in, Pending};

/// How long the daemon waits for the engine's answer.
pub const ASK_WAIT: Duration = Duration::from_secs(30);

/// What the boot does about the home move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// No takeover is pending: L4's move as built.
    NoTakeover,
    /// The engine said go: move.
    Go,
    /// Don't move at this start (boot on the home as it is); why.
    Hold(String),
    /// A switch is pending and the engine didn't say go (no engine: a
    /// kill, crash or reboot; a refusal; another program's flag): K5's
    /// daemon exits and never opens K2's home (the Steward's M2). The
    /// app's launch recovery finishes or undoes the switch.
    Stop(String),
}

/// The decision over explicit inputs: the user record's home, this app's
/// bundle id, and how to ask the engine (tests pass a fake).
pub fn decide(real_home: Option<&Path>, own_app_id: &str, ask: &dyn Fn(&Path) -> Result<(), String>) -> Gate {
    let Some(home) = real_home else { return Gate::NoTakeover };
    let pending = pending_in(home);
    // Committed already: a flag left after the commit is a leftover (the
    // engine removes it); the home is K5's. N3 (round 2): only a marker
    // that reads as one or the move journal at done count, and a stat
    // error on either stops the boot while a switch is pending (never
    // NoTakeover). With no flag the error is moot (pending_in already
    // counts a flag it can't look at as up).
    match committed_for_boot(home) {
        Ok(true) => return Gate::NoTakeover,
        Ok(false) => {}
        Err(e) if pending.is_pending() => return Gate::Stop(e),
        Err(_) => {}
    }
    match pending {
        // F4 (12-03): K5 never moves K2's home without K2's switch. A real
        // ~/.k2 with no pending flag is K2's: no move, ever, at this start.
        // A server kept K2's home in place (home_choice::Kept): never moved.
        Pending::No if k2_core::k5_bridge::home_choice::decide(home) == k2_core::k5_bridge::home_choice::HomeChoice::Kept => {
            Gate::Hold("this server keeps K2's home in place: K5 never moves it".into())
        }
        Pending::No if k2_core::k5_bridge::home_choice::decide(home) != k2_core::k5_bridge::home_choice::HomeChoice::K2Name => {
            Gate::Hold("K2's home is here and no switch is pending: K5 never moves it without K2's switch".into())
        }
        // The folder an earlier K5 left at ~/.k2 on a computer with no K2:
        // no home, and nothing to move. It stays as it is (never renamed,
        // never deleted) and K5 runs on its own ~/.k5.
        Pending::No if k2_core::k5_bridge::home_choice::k2_home_is_k5s_leftover(home) => {
            Gate::Hold(format!("~/.k2 holds only what an earlier {p} left there: it stays as it is, and {p}'s home is ~/.k5", p = k2_core::brand::PRODUCT_NAME))
        }
        Pending::No => Gate::NoTakeover,
        Pending::Yes { record: Some(r), .. } if r.by.as_deref() == Some(own_app_id) => {
            let Some(dir) = k2_core::k5_bridge::handoff::journal_dir(home) else {
                return Gate::Stop("no journal folder on this system".into());
            };
            match ask(&dir.join(k2_core::k5_bridge::lock_handoff::SOCKET_NAME)) {
                Ok(()) => Gate::Go,
                Err(e) => Gate::Stop(e),
            }
        }
        Pending::Yes { path, why, .. } => Gate::Stop(format!(
            "a pending flag that isn't this app's is at {} ({}); K2's Restore decides it",
            path.display(),
            why.unwrap_or_else(|| "another program's".into())
        )),
    }
}

/// After the engine's go, the move must have landed: K5 never runs on
/// `~/.k2` for any window. `Some(why)` stops the daemon (exit 77, out of
/// its supervisor) when the move refused (a K2 daemon slipped in, both
/// homes real, no room), failed, didn't run, linked elsewhere, or left
/// anything at `~/.k2` but a link into this home's own `~/.k5`. The
/// engine's wait for the marker then ends and it undoes; a killed engine
/// leaves it to the app's launch recovery.
pub fn after_go(real_home: Option<&Path>, moved: &Result<k2_core::home_rewrite::BootMove, String>) -> Option<String> {
    use k2_core::home_rewrite::BootMove;
    match moved {
        Err(e) => return Some(format!("the home move failed ({e})")),
        Ok(BootMove::Refused(r)) => return Some(format!("the home move refused ({r})")),
        Ok(BootMove::LinkedElsewhere { target }) => return Some(format!("~/.k2 links to {}, not ~/.k5", target.display())),
        Ok(BootMove::NotThisBuild) => return Some("the home move didn't run".into()),
        Ok(BootMove::Moved { .. } | BootMove::AlreadyMoved { .. }) => {}
    }
    let Some(home) = real_home else { return Some("the user record names no home".into()) };
    let k2 = home.join(k2_core::paths::HOME_DIR_NAME);
    match std::fs::symlink_metadata(&k2) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Ok(m) if m.file_type().is_symlink() && k2_core::k5_bridge::home_choice::k2_links_to_k5(home) => None,
        Ok(_) => Some(format!("{} is still K2's home after the move", k2.display())),
        Err(e) => Some(format!("{} can't be read after the move ({e})", k2.display())),
    }
}

/// N3 (round 2): what the boot counts as K5's commit, in K5's home: a
/// marker that reads as one (`read_marker_at`), or L4's move journal at
/// `done`. `Err`: either can't be looked at or read (a stat error, an
/// unreadable marker or journal): the boot stops.
pub fn committed_for_boot(real_home: &Path) -> Result<bool, String> {
    let k5 = k2_core::paths::k5_home_in(real_home);
    let marker = k5.join(k2_core::takeover_marker::MARKER_FILE);
    match std::fs::symlink_metadata(&marker) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("can't look at {}: {e}", marker.display())),
        Ok(_) => match k2_core::takeover_marker::read_marker_at(&marker) {
            Ok(Some(_)) => return Ok(true),
            Ok(None) => {}
            Err(e) => return Err(format!("{} can't be read as K5's marker: {e}", marker.display())),
        },
    }
    match k2_core::home_move::read_record(&k5) {
        Ok(Some(r)) => Ok(r.phase == k2_core::home_move::Phase::Done),
        Ok(None) => Ok(false),
        Err(e) => Err(format!("the move journal in {} can't be read: {e}", k5.display())),
    }
}

/// [`decide`] for this process.
pub fn before_move() -> Gate {
    let home = k2_core::k5_bridge::real_home::real_user_home();
    decide(home.as_deref(), k2_core::brand::ids::APP, &ask_engine)
}

fn own_uid() -> u32 {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }
}

#[cfg(target_os = "macos")]
fn ask_engine(path: &Path) -> Result<(), String> {
    use k2_core::k5_bridge::peer::{check, Identity, PeerInspector, Refusal};
    let uid = own_uid();
    let rule = move |stream: &std::os::unix::net::UnixStream| -> Result<(), Refusal> {
        let mut peer = k2_core::k5_bridge::mac::code::MacInspector.capture(stream).map_err(|e| Refusal { code: "peer-check:capture", detail: e })?;
        let who = Identity::K5App;
        let facts = peer.facts(&who).map_err(|e| Refusal { code: "peer-check:read", detail: e })?;
        check(&who, &facts, uid)?;
        peer.recheck(&who).map_err(|e| Refusal { code: "peer-check:recheck", detail: e })
    };
    k2_core::k5_bridge::lock_handoff::ask_engine(path, uid, &rule, ASK_WAIT)
}

/// Linux: no code signature; the listener must run as this user (PRD 15:
/// no new exposure).
#[cfg(target_os = "linux")]
fn ask_engine(path: &Path) -> Result<(), String> {
    use k2_core::k5_bridge::peer::Refusal;
    let uid = own_uid();
    let rule = move |stream: &std::os::unix::net::UnixStream| -> Result<(), Refusal> {
        let (peer_uid, _) = k2_core::k5_bridge::lock_handoff::linux_peer(stream).map_err(|e| Refusal { code: "peer-check:capture", detail: e })?;
        if peer_uid == uid { Ok(()) } else { Err(Refusal { code: "peer-check:uid", detail: format!("uid {peer_uid}") }) }
    };
    k2_core::k5_bridge::lock_handoff::ask_engine(path, uid, &rule, ASK_WAIT)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn ask_engine(_path: &Path) -> Result<(), String> {
    Err("the takeover runs on macOS and Linux only".into())
}

/// The commit (PRD 6.9 step 11): L4's `finish` calls it once the daemon
/// answers ready from `rewritten`.
pub struct K5Marker;

fn owner() -> (&'static str, String) {
    if cfg!(target_os = "macos") {
        ("macos-app", k2_core::brand::ids::APP.to_string())
    } else {
        ("systemd-user", format!("{}-daemon.service", k2_core::brand::machine::UNIT_PREFIX))
    }
}

/// K5's daemon reads what the handover wrote for it (the vault key items,
/// the K2 Connect sign-in) before the commit, interaction off (receiver
/// round 2: the helper checks only access lists). Only in a takeover (the
/// pending flag is there). An item it can't read writes no marker: the
/// move stays uncommitted, the engine's wait ends and it undoes.
pub fn reads_before_commit(real_home: &Path, kc: &dyn k2_core::k5_bridge::keychain::Keychain, names: &k2_core::k5_bridge::receive::K5Names) -> std::io::Result<()> {
    if !flag_maybe_there(real_home) {
        return Ok(());
    }
    use k2_core::takeover::reads::{daemon_services, read_all};
    match read_all(kc, &daemon_services(names)) {
        Ok(_) => Ok(()),
        Err(e) => Err(std::io::Error::other(format!("no commit: K5's daemon can't read what the handover wrote for it: {e}"))),
    }
}

/// Whether the pending flag in `real_home` may be there: `false` only when
/// it isn't (NotFound). Any other error looking at it counts as there
/// (N2, round 2: fail closed, the takeover's gate and reads apply).
pub fn flag_maybe_there(real_home: &Path) -> bool {
    match std::fs::symlink_metadata(real_home.join(k2_core::k5_bridge::pending::PENDING_FILE)) {
        Ok(_) => true,
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// The commit marker, written once (`write_marker_once`: never replaced,
/// whatever this call's facts). `Ok(false)`: one was there, kept.
pub fn write_commit_marker(real_home: &Path, record: &MoveRecord) -> std::io::Result<bool> {
    let exe = std::env::current_exe()?;
    let owner_binary = std::fs::canonicalize(&exe).unwrap_or(exe);
    let (kind, id) = owner();
    k2_core::takeover_marker::write_marker_once(
        real_home,
        &k2_core::takeover_marker::MarkerRecord {
            owner_binary,
            owner_kind: kind.to_string(),
            owner_id: id,
            moved_from: record.from.clone(),
            moved_at: record.updated_ms / 1000,
            by_version: env!("CARGO_PKG_VERSION").to_string(),
        },
    )
}

/// The commit, over explicit inputs (`journal_dir`: K5's journal folder).
/// - Committed already (a crash between the marker and `done`, then this
///   boot's resume): the marker stays exactly as written (its bytes are
///   the commit id the re-key and the retires key on): `Ok(false)`.
/// - No takeover (no pending flag in `real_home`): L4's marker as built.
/// - A takeover: K5's daemon reads its handed-over items first (Mac), then
///   writes the marker only under the engine's `commit.lock` and only if
///   the engine's undo hasn't begun (`commit_gate`, the Steward's M1): a
///   veto writes nothing and the engine undoes.
pub fn commit(real_home: &Path, journal_dir: Option<&Path>, record: &MoveRecord) -> std::io::Result<bool> {
    if std::fs::symlink_metadata(real_home.join(k2_core::takeover_marker::MARKER_FILE)).is_ok() {
        return Ok(false);
    }
    // N2 (round 2): only a flag that isn't there skips the gate; a flag
    // this daemon can't look at counts as a takeover.
    if !flag_maybe_there(real_home) {
        return write_commit_marker(real_home, record);
    }
    #[cfg(target_os = "macos")]
    reads_before_commit(real_home, &k2_core::k5_bridge::mac::keychain::MacKeychain, &k2_core::k5_bridge::receive::K5Names::this_build())?;
    let dir = journal_dir.ok_or_else(|| std::io::Error::other("no commit: K5's journal folder can't be named"))?;
    k2_core::takeover::commit_gate::commit_if_allowed(dir, || write_commit_marker(real_home, record))
}

/// `--k5-home-undo` refuses once K5 has committed (the Steward's M1): the
/// receiver's `committed_in` (anything at the marker's name, or the import
/// record `stored`), or L4's move journal at `done` in either home (an
/// unreadable one counts: fail closed).
pub fn undo_refusal(user_home: &Path) -> Option<String> {
    if k2_core::k5_bridge::receive::committed_in(user_home) {
        return Some("K5 has committed (the marker, or the import record stored): the home move is not undone".into());
    }
    for home in [k2_core::paths::k5_home_in(user_home), user_home.join(k2_core::paths::HOME_DIR_NAME)] {
        match k2_core::home_move::read_record(&home) {
            Ok(Some(r)) if r.phase == k2_core::home_move::Phase::Done => {
                return Some(format!("K5 has committed (the move journal in {} is done): the home move is not undone", home.display()));
            }
            Ok(_) => {}
            Err(e) => return Some(format!("the move journal in {} can't be read ({e}): the home move is not undone", home.display())),
        }
    }
    None
}

impl HomeMarker for K5Marker {
    fn write_moved(&self, real_home: &Path, record: &MoveRecord) -> std::io::Result<()> {
        let journal = k2_core::k5_bridge::real_home::real_user_home().and_then(|h| k2_core::k5_bridge::handoff::journal_dir(&h));
        commit(real_home, journal.as_deref(), record)?;
        // Committed. What follows can't undo it (and runs again safely on a
        // resume); each failure is logged and the engine removes a leftover
        // flag.
        after_commit(real_home);
        Ok(())
    }

    fn remove(&self, real_home: &Path) -> std::io::Result<()> {
        k2_core::takeover_marker::remove_marker(real_home)
    }
}

/// After the marker: the audit entry (every OS, S1), the pending flag
/// removed, the handoff file `committed`. Only for a takeover (a flag).
pub fn after_commit(real_home: &Path) {
    let flag = real_home.join(k2_core::k5_bridge::pending::PENDING_FILE);
    if std::fs::symlink_metadata(&flag).is_err() {
        return;
    }
    // On a Mac the commit's audit line is written with the import record's
    // `stored` (`k5_after_commit`, right after this); elsewhere there is no
    // import record, so it is written here (S1: on every OS).
    if !cfg!(target_os = "macos") {
        match crate::vault::get() {
            Ok(v) => {
                if let Err(e) = v.audit_note("k5-handover", &k2_vault::policy::Actor::System("k5-handover".into()), "committed") {
                    eprintln!("[k5-takeover] couldn't write k5-handover to the vault audit: {}", e.hint);
                }
            }
            Err(_) => eprintln!("[k5-takeover] k5-handover committed; the vault is closed, so it isn't in its audit"),
        }
    }
    if let Err(e) = std::fs::remove_file(&flag) {
        eprintln!("[k5-takeover] the pending flag {} stays after the commit: {e}", flag.display());
    }
    if let Some(home) = k2_core::k5_bridge::real_home::real_user_home() {
        if let Some(dir) = k2_core::k5_bridge::handoff::journal_dir(&home) {
            if let Err(e) = k2_core::k5_bridge::handoff::write_state(&dir, k2_core::k5_bridge::handoff::State::Committed, None) {
                eprintln!("[k5-takeover] the handoff file: {e}");
            }
        }
    }
}

/// `k5-daemon --k5-home-undo`: L4's rollback (the marker, the stored
/// paths through this binary's stores, the folder). A `planned` journal a
/// stopped move left in `~/.k2` is kept as rolled back (D4). Refused while
/// a daemon holds the home. Exit 0: undone, or nothing to undo.
pub const UNDO_HOME_ARG: &str = "--k5-home-undo";

pub fn undo_home_main() -> i32 {
    use k2_core::home_move::HomeNames;
    let names = k2_core::home_move::BrandHomeNames;
    if !names.moves_home() {
        eprintln!("{UNDO_HOME_ARG}: this build moves no home; nothing to undo");
        return 0;
    }
    let Some(user_home): Option<PathBuf> = k2_core::k5_bridge::real_home::real_user_home() else {
        eprintln!("{UNDO_HOME_ARG}: no user record for this account");
        return 1;
    };
    if let Some(why) = undo_refusal(&user_home) {
        eprintln!("{UNDO_HOME_ARG}: {why}");
        return 1;
    }
    match k2_core::home_rewrite::rollback_home_move(
        &user_home,
        &names,
        &k2_core::home_move::SystemEnv,
        &[&crate::docs::home_move::DocsStore],
        &K5Marker,
    ) {
        Ok((report, back)) => {
            eprintln!("{UNDO_HOME_ARG}: home back at {} ({report:?})", back.home.display());
            0
        }
        Err(e) if e.contains("nothing to undo") || e.contains("no home move to undo") => {
            eprintln!("{UNDO_HOME_ARG}: {e}");
            0
        }
        Err(e) => {
            eprintln!("{UNDO_HOME_ARG}: {e}");
            1
        }
    }
}

/// `k5-daemon --k5-vault-sweep`: the takeover undo's delete of K5's vault
/// items (`dev.k5.vault`, every account), run by K5's app through this
/// binary (0.47.3). The handover helper writes them trusting K5's daemon
/// only, owner entry included (`write_exact_pinned`), so only this program
/// may delete them: K5's app got errSecInvalidOwnerEdit (-25244) and the
/// key stayed, blocking K2's Restore (12-09). Refused once K5 has
/// committed (the receiver's `committed_in`, read here). Exit 0: none left.
pub const VAULT_SWEEP_ARG: &str = k2_core::takeover::VAULT_SWEEP_ARG;

#[cfg(target_os = "macos")]
pub fn vault_sweep_main() -> i32 {
    let Some(user_home) = k2_core::k5_bridge::real_home::real_user_home() else {
        eprintln!("{VAULT_SWEEP_ARG}: no user record for this account");
        return 1;
    };
    let kc = k2_core::k5_bridge::mac::keychain::MacKeychain;
    match vault_sweep(&user_home, &kc, k2_core::brand::ids::KEYCHAIN_VAULT, own_uid()) {
        Ok(gone) => {
            eprintln!("{VAULT_SWEEP_ARG}: {} item(s) of {} deleted; none left", gone.len(), k2_core::brand::ids::KEYCHAIN_VAULT);
            0
        }
        Err(e) => {
            eprintln!("{VAULT_SWEEP_ARG}: {e}");
            1
        }
    }
}

/// [`vault_sweep_main`] over an explicit home, keychain and user id.
pub fn vault_sweep(user_home: &Path, kc: &dyn k2_core::k5_bridge::keychain::Keychain, vault: &str, uid: u32) -> Result<Vec<String>, String> {
    if let Some(why) = vault_sweep_refusal(user_home, uid) {
        return Err(format!("{why}; nothing was deleted"));
    }
    k2_core::k5_bridge::receive::delete_k5_vault_items(kc, vault)
}

/// Why the vault sweep must not run (the Steward, 12-09): only while K5's
/// takeover is being undone. A K5 that never switched (a fresh install, or
/// K5 on its own ~/.k5 beside an idle K2) holds its LIVE vault key under
/// the same names, and any program of this user can start this binary.
/// So, all of:
/// - K5's takeover progress record in its journal folder, and the commit
///   veto (`undo-begun`) beside it: the engine's undo is running;
/// - [`undo_refusal`]'s facts: no commit marker or stored import record,
///   no move journal at `done` in either home;
/// - the handoff file doesn't say `committed` (or can't be read);
/// - `~/.k5` is not a home: missing, or a real folder holding nothing
///   (the home move's undo renamed it back first).
pub fn vault_sweep_refusal(user_home: &Path, uid: u32) -> Option<String> {
    use k2_core::k5_bridge::handoff::{self, Handoff, State};
    let Some(dir) = handoff::journal_dir(user_home) else { return Some("no journal folder on this system".into()) };
    let is_file = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file());
    if !is_file(&dir.join(k2_core::takeover::plan::JOURNAL_FILE)) {
        return Some("no K5 takeover is in progress (no progress record): K5's vault items are its own".into());
    }
    if !is_file(&dir.join(k2_core::takeover::commit_gate::VETO_FILE)) {
        return Some("no undo of K5's takeover has begun (no commit veto)".into());
    }
    if let Some(why) = undo_refusal(user_home) {
        return Some(why);
    }
    match handoff::read(user_home, uid) {
        Handoff::Present { state: State::Committed, .. } => return Some("the handoff file says committed".into()),
        Handoff::Unreadable(e) => return Some(format!("the handoff file can't be read ({e})")),
        Handoff::Absent | Handoff::Present { .. } => {}
    }
    let k5 = k2_core::paths::k5_home_in(user_home);
    match std::fs::symlink_metadata(&k5) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() && k2_core::home_move::is_unused_leftover(&k5) => None,
        Ok(_) => Some(format!("{} holds a home (or isn't a plain folder)", k5.display())),
        Err(e) => Some(format!("can't look at {} ({e})", k5.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault_items() -> k2_core::k5_bridge::keychain::MemKeychain {
        let kc = k2_core::k5_bridge::keychain::MemKeychain::new();
        for a in k2_core::k5_bridge::receive::VAULT_WRITE_ORDER {
            kc.put_own("v", a, b"x");
        }
        kc.put_own("other", "kek", b"y");
        kc
    }

    /// The journal folder (0700, as the engine makes it) with K5's progress
    /// record, and the commit veto when `veto`.
    fn undo_running(h: &Path, veto: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = k2_core::k5_bridge::handoff::journal_dir(h).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(dir.join(k2_core::takeover::plan::JOURNAL_FILE), b"{}").unwrap();
        if veto {
            std::fs::write(dir.join(k2_core::takeover::commit_gate::VETO_FILE), b"").unwrap();
        }
        dir
    }

    fn refused(h: &Path, kc: &k2_core::k5_bridge::keychain::MemKeychain, what: &str, why: &str) {
        let e = vault_sweep(h, kc, "v", own_uid()).expect_err(what);
        assert!(e.contains(why) && e.contains("nothing was deleted"), "{what}: {e}");
        assert_eq!(kc.len(), 5, "{what}: every item intact");
    }

    /// The Steward's MUST (12-09): the sweep runs only while K5's takeover
    /// is being undone. A fresh K5 (no progress record) keeps its live
    /// vault key; so does one with no undo begun, a commit, a move journal
    /// at `done` in either home, a handoff file saying committed, or a
    /// `~/.k5` that holds a home.
    #[test]
    fn the_vault_sweep_refuses_unless_an_undo_of_the_takeover_runs() {
        use k2_core::home_move::{write_record, MoveRecord, Phase};
        let kc = vault_items();
        // A fresh K5 on its own ~/.k5 (nothing of a takeover).
        let h = home();
        std::fs::create_dir_all(k2_core::paths::k5_home_in(&h)).unwrap();
        std::fs::write(k2_core::paths::k5_home_in(&h).join("k2.db"), b"live").unwrap();
        refused(&h, &kc, "fresh K5", "no K5 takeover is in progress");
        std::fs::remove_dir_all(k2_core::paths::k5_home_in(&h)).unwrap();
        // A progress record but no undo.
        let dir = undo_running(&h, false);
        refused(&h, &kc, "no veto", "no undo of K5's takeover has begun");
        undo_running(&h, true);
        // A commit marker.
        let k5 = k2_core::paths::k5_home_in(&h);
        std::fs::create_dir_all(&k5).unwrap();
        std::fs::write(k5.join(k2_core::takeover_marker::MARKER_FILE), b"{}").unwrap();
        refused(&h, &kc, "marker", "K5 has committed");
        std::fs::remove_dir_all(&k5).unwrap();
        // A move journal at done, in either home.
        for home_dir in [k5.clone(), h.join(".k2")] {
            std::fs::create_dir_all(&home_dir).unwrap();
            let rec = MoveRecord { schema: 1, phase: Phase::Done, from: h.join(".k2"), to: k5.clone(), by: "t".into(), started_ms: 1, updated_ms: 1, fresh: false };
            write_record(&home_dir, &rec).unwrap();
            refused(&h, &kc, "move journal done", "is done");
            std::fs::remove_file(k2_core::home_move::journal_path(&home_dir)).unwrap();
        }
        std::fs::remove_dir_all(&k5).unwrap();
        // The handoff file says committed.
        k2_core::k5_bridge::handoff::write_state(&dir, k2_core::k5_bridge::handoff::State::Committed, None).unwrap();
        refused(&h, &kc, "handoff committed", "the handoff file says committed");
        k2_core::k5_bridge::handoff::write_state(&dir, k2_core::k5_bridge::handoff::State::Serving, None).unwrap();
        // ~/.k5 holds a home (a database with bytes in it).
        std::fs::create_dir_all(&k5).unwrap();
        std::fs::write(k5.join("k2.db"), b"live").unwrap();
        refused(&h, &kc, "~/.k5 a home", "holds a home");
        std::fs::remove_dir_all(&k5).unwrap();
        // The undo is running and nothing of K5's is live: every vault item goes.
        let mut gone = vault_sweep(&h, &kc, "v", own_uid()).unwrap();
        gone.sort();
        assert_eq!(gone, vec!["anchor", "k2-retire", "kek", "kek.next"]);
        assert_eq!(kc.len(), 1);
        assert!(kc.has("other", "kek"), "another service's item stays");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::remove_dir_all(&h).unwrap();
    }

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(d.join(".k2")).unwrap();
        // Something of K2's (an empty ~/.k2 is no K2 to K5). Not a database:
        // the move's path rewrite opens those.
        std::fs::write(d.join(".k2/k2-was-here.txt"), b"k2's").unwrap();
        d
    }

    /// The folder 0.47.0 to 0.47.4 left on a Mac with no K2 (its lock file,
    /// and on Linux two logs) is never moved into ~/.k5 as if it were K2's
    /// home; with no ~/.k2 at all the fresh layout is made as before.
    #[test]
    fn a_leftover_k2_folder_is_never_moved() {
        let h = home();
        std::fs::remove_file(h.join(".k2/k2-was-here.txt")).unwrap();
        std::fs::write(h.join(".k2/.cli-install.lock"), b"").unwrap();
        let ask = |_: &Path| -> Result<(), String> { panic!("nothing to ask") };
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Hold(w) if w.contains(&format!("an earlier {} left", k2_core::brand::PRODUCT_NAME))), "held");
        std::fs::write(h.join(".k2/k2.db"), b"db").unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Hold(w) if w.contains("K2's home is here")), "K2's home: held as before");
        std::fs::remove_dir_all(h.join(".k2")).unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::NoTakeover), "no K2: the fresh layout");
        std::fs::remove_dir_all(&h).unwrap();
    }

    fn flag(home: &Path, by: &str) {
        std::fs::write(
            home.join(".k2").join(k2_core::k5_bridge::pending::PENDING_FILE),
            format!(r#"{{"marker":"k5-takeover-pending","v":1,"startedAt":1,"by":"{by}","journal":"/x"}}"#),
        )
        .unwrap();
    }

    /// Receiver round 2 and its bite: in a takeover K5's daemon reads its
    /// handed-over items before the marker; one it can't read refuses the
    /// commit (no marker written). Outside a takeover nothing is read.
    #[test]
    fn the_daemon_reads_its_items_before_the_commit() {
        use k2_core::k5_bridge::keychain::{KcError, Keychain, MemKeychain};
        use k2_core::k5_bridge::receive::K5Names;
        use k2_core::k5_bridge::secret_buf::SecretBuf;
        struct Asks(MemKeychain);
        impl Keychain for Asks {
            fn read_into(&self, s: &str, a: &str, b: &mut SecretBuf) -> Result<bool, KcError> {
                if (s, a) == ("v", "kek") {
                    return Err(KcError::new("keychain-would-prompt", "errSecInteractionNotAllowed"));
                }
                self.0.read_into(s, a, b)
            }
            fn accounts(&self, s: &str) -> Result<Vec<String>, KcError> {
                self.0.accounts(s)
            }
            fn delete(&self, s: &str, a: &str) -> Result<bool, KcError> {
                self.0.delete(s, a)
            }
            fn put_checked(&self, s: &str, a: &str, d: &[u8]) -> Result<(), KcError> {
                self.0.put_checked(s, a, d)
            }
            fn access_is_ours(&self, s: &str, a: &str) -> Result<bool, KcError> {
                self.0.access_is_ours(s, a)
            }
        }
        let names = K5Names { vault: "v".into(), connect: "c".into(), host_token: "ht".into(), host_password: "hp".into(), voice: "vo".into() };
        let items = || {
            let kc = MemKeychain::new();
            kc.put_own("v", "kek", b"k");
            kc.put_own("c", "session", b"t");
            kc
        };
        // The moved home (the flag moved with it).
        let h = home();
        let moved = h.join(".k2");
        let asks = Asks(items());
        reads_before_commit(&moved, &asks, &names).expect("no takeover: nothing read");
        flag(&h, "dev.k5.app");
        reads_before_commit(&moved, &items(), &names).expect("both readable");
        let e = reads_before_commit(&moved, &asks, &names).unwrap_err().to_string();
        assert!(e.starts_with("no commit: K5's daemon can't read what the handover wrote for it: v/kek"), "{e}");
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The Steward (receiver review): the commit marker is written exactly
    /// once. Through L4's own `finish`: the commit, then a crash before
    /// `done` (the journal back at `rewritten`, a later time in it), the
    /// next boot's finish, and again: the bytes never change. The bite
    /// (`scripts/test/k5-takeover-bites.sh`) puts the replacing writer back.
    #[test]
    fn the_commit_marker_is_written_once_across_resumes() {
        use k2_core::home_move::{finish, read_record, write_record, MoveRecord, Phase};
        let h = home();
        let k5 = h.join(".k5");
        std::fs::create_dir_all(&k5).unwrap();
        let rec = MoveRecord { schema: 1, phase: Phase::Rewritten, from: h.join(".k2"), to: k5.clone(), by: "K5 0.47.0".into(), started_ms: 1_000, updated_ms: 1_795_000_000_000, fresh: false };
        write_record(&k5, &rec).unwrap();
        assert!(finish(&k5, &K5Marker).unwrap(), "the commit");
        let marker = k5.join(k2_core::takeover_marker::MARKER_FILE);
        let first = std::fs::read(&marker).unwrap();
        for later in [1_795_000_600_000u64, 1_796_000_000_000] {
            // A crash after the marker, before `done`: the resume finds
            // `rewritten` again, with another time in the journal.
            let mut r = read_record(&k5).unwrap().unwrap();
            r.phase = Phase::Rewritten;
            r.updated_ms = later;
            write_record(&k5, &r).unwrap();
            finish(&k5, &K5Marker).unwrap();
            assert_eq!(read_record(&k5).unwrap().unwrap().phase, Phase::Done, "the resume finishes");
            assert_eq!(std::fs::read(&marker).unwrap(), first, "the commit id never changes");
        }
        assert!(!write_commit_marker(&k5, &rec).unwrap(), "a direct second write keeps it too");
        assert_eq!(std::fs::read(&marker).unwrap(), first);
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The engine runs this binary with the argument this module answers.
    #[test]
    fn the_engine_and_the_daemon_spell_the_undo_alike() {
        assert_eq!(UNDO_HOME_ARG, k2_core::takeover::UNDO_HOME_ARG);
    }

    /// F4 and its bite: no pending flag beside a real ~/.k2 (K2 idle, K5
    /// from the website) never moves it, and the engine is never asked.
    /// Taking the real-folder rule away makes this fail.
    #[test]
    fn f4_no_flag_no_move_of_k2s_home() {
        let h = home();
        let ask = |_: &Path| -> Result<(), String> { panic!("asked with no flag") };
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Hold(w) if w.contains("never moves")));
        // "Start fresh" chosen: still never K2's home.
        k2_core::k5_bridge::home_choice::choose_fresh(&h, own_uid()).unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Hold(_)));
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// A server's kept home is never moved: the gate holds (the engine is
    /// never asked), and the boot checks the kept home before it asks the
    /// gate at all, so a gate reading another home (the user record's,
    /// when `HOME` differs) can't let the move run on it.
    #[test]
    fn a_servers_kept_home_is_never_moved() {
        let h = home();
        let ask = |_: &Path| -> Result<(), String> { panic!("asked on a kept home") };
        k2_core::k5_bridge::home_choice::keep_k2_home(&h, own_uid()).unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Hold(w) if w.contains("keeps K2's home in place")));
        std::fs::remove_dir_all(&h).unwrap();
        let main = include_str!("daemon_main.rs");
        let body = &main[main.find("fn k5_move_names()").expect("k5_move_names")..];
        let kept = body.find("if kept_home_here()").expect("the kept-home check");
        let gate = body.find("crate::k5_takeover::before_move()").expect("the gate");
        assert!(kept < gate, "the kept-home check comes before the gate");
    }

    /// No K2 home at all (a fresh machine) or one already moved: L4 as built.
    #[test]
    fn no_k2_home_no_question() {
        let h = std::env::temp_dir().join(format!("k5-gate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&h).unwrap();
        let ask = |_: &Path| -> Result<(), String> { panic!("asked with no flag") };
        assert_eq!(decide(Some(&h), "dev.k5.app", &ask), Gate::NoTakeover);
        std::fs::create_dir_all(h.join(".k5")).unwrap();
        std::os::unix::fs::symlink(h.join(".k5"), h.join(".k2")).unwrap();
        assert_eq!(decide(Some(&h), "dev.k5.app", &ask), Gate::NoTakeover);
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The daemon's boot stops (exit 77, nothing made) beside an idle K2
    /// home until the person chooses: the check sits before the home
    /// migration and the move in `async_main`.
    #[test]
    fn f4_the_boot_checks_the_choice_before_anything_touches_a_home() {
        let main = include_str!("daemon_main.rs");
        let body = &main[main.find("async fn async_main()").unwrap()..];
        let check = body.find("home_choice::HomeChoice::Undecided").expect("the choice check");
        let migrate = body.find("migrate_home_dir()").expect("the home migration");
        let mv = body.find("k2_core::home_rewrite::at_boot(").expect("the move");
        assert!(check < migrate && check < mv);
    }

    /// K5's flag: move only on the engine's go, asked at the socket in the
    /// journal folder found from the user-record home (never `~/.k5`).
    #[test]
    fn k5s_flag_moves_only_on_go() {
        let h = home();
        flag(&h, "dev.k5.app");
        let want = k2_core::k5_bridge::handoff::journal_dir(&h).unwrap().join("takeover.sock");
        let asked = std::cell::RefCell::new(None);
        let go = |p: &Path| -> Result<(), String> {
            *asked.borrow_mut() = Some(p.to_path_buf());
            Ok(())
        };
        assert_eq!(decide(Some(&h), "dev.k5.app", &go), Gate::Go);
        assert_eq!(asked.borrow().as_deref(), Some(want.as_path()));
        assert!(!want.starts_with(h.join(".k5")));
        let no = |_: &Path| -> Result<(), String> { Err("the takeover engine said no (peer-check:identifier)".into()) };
        assert!(matches!(decide(Some(&h), "dev.k5.app", &no), Gate::Stop(w) if w.contains("said no")));
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// A flag that isn't this app's (or doesn't parse) holds the move;
    /// the engine isn't asked.
    #[test]
    fn another_programs_flag_holds() {
        let h = home();
        flag(&h, "dev.k5.preview.app");
        let ask = |_: &Path| -> Result<(), String> { panic!("asked for another app's flag") };
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Stop(_)));
        std::fs::write(h.join(".k2").join(k2_core::k5_bridge::pending::PENDING_FILE), b"garbage").unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &ask), Gate::Stop(_)));
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The Steward's M2: a switch pending with no engine to say go (a kill,
    /// crash or reboot; a refusal) stops the daemon; it never boots on K2's
    /// home. The boot exits on Stop before the move and anything else.
    #[test]
    fn m2_a_pending_switch_without_the_engines_go_stops_the_daemon() {
        let h = home();
        flag(&h, "dev.k5.app");
        let gone = |_: &Path| -> Result<(), String> { Err("no takeover socket (the engine isn't running)".into()) };
        assert!(matches!(decide(Some(&h), "dev.k5.app", &gone), Gate::Stop(w) if w.contains("isn't running")));
        // Committed already: a leftover flag is no switch in progress.
        std::fs::create_dir_all(h.join(".k5")).unwrap();
        write_test_marker(&h);
        let ask = |_: &Path| -> Result<(), String> { panic!("asked after the commit") };
        assert_eq!(decide(Some(&h), "dev.k5.app", &ask), Gate::NoTakeover);
        std::fs::remove_dir_all(&h).unwrap();
        let main = include_str!("daemon_main.rs");
        let stop = main.find("crate::k5_takeover::Gate::Stop(why) =>").expect("the boot handles Stop");
        let arm = &main[stop..stop + 600];
        assert!(arm.contains("std::process::exit(crate::k5_home::stop_for_good())"), "Stop exits: {arm}");
    }

    /// The Steward's M1 on the real file layer: once the engine's undo
    /// began (its veto under commit.lock), K5's daemon writes no marker;
    /// a new run's clear lets the commit through. The bite
    /// (`scripts/test/k5-takeover-bites.sh`) writes past the gate.
    #[cfg(target_os = "linux")]
    #[test]
    fn m1_no_commit_once_the_undo_began() {
        use k2_core::home_move::{MoveRecord, Phase};
        let h = home();
        let k5 = h.join(".k5");
        let journal = h.join("journal");
        std::fs::create_dir_all(&k5).unwrap();
        std::fs::create_dir_all(&journal).unwrap();
        std::fs::write(k5.join(k2_core::k5_bridge::pending::PENDING_FILE), b"{}").unwrap();
        let rec = MoveRecord { schema: 1, phase: Phase::Rewritten, from: h.join(".k2"), to: k5.clone(), by: "K5 0.47.0".into(), started_ms: 1, updated_ms: 1_795_000_000_000, fresh: false };
        k2_core::takeover::commit_gate::veto(&journal).unwrap();
        let e = commit(&k5, Some(&journal), &rec).unwrap_err();
        assert!(e.to_string().contains("being undone"), "{e}");
        assert!(!k5.join(k2_core::takeover_marker::MARKER_FILE).exists(), "no marker after the veto");
        assert!(commit(&k5, None, &rec).is_err(), "a takeover with no journal folder never commits");
        k2_core::takeover::commit_gate::clear(&journal).unwrap();
        assert!(commit(&k5, Some(&journal), &rec).unwrap());
        assert!(k5.join(k2_core::takeover_marker::MARKER_FILE).exists());
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The Steward's M1: `--k5-home-undo` refuses after the commit (the
    /// marker, the import record stored, the move journal done or
    /// unreadable in either home).
    #[test]
    fn m1_the_home_undo_refuses_after_the_commit() {
        use k2_core::home_move::{write_record, MoveRecord, Phase};
        let h = home();
        let k5 = h.join(".k5");
        std::fs::create_dir_all(&k5).unwrap();
        assert_eq!(undo_refusal(&h), None, "nothing committed: undo");
        let marker = k5.join(k2_core::takeover_marker::MARKER_FILE);
        std::fs::write(&marker, b"not even json").unwrap();
        assert!(undo_refusal(&h).is_some_and(|w| w.contains("committed")));
        std::fs::remove_file(&marker).unwrap();
        let mut rec = MoveRecord { schema: 1, phase: Phase::Rewritten, from: h.join(".k2"), to: k5.clone(), by: "K5 0.47.0".into(), started_ms: 1, updated_ms: 2, fresh: false };
        write_record(&k5, &rec).unwrap();
        assert_eq!(undo_refusal(&h), None, "rewritten, not committed: undo");
        rec.phase = Phase::Done;
        write_record(&k5, &rec).unwrap();
        assert!(undo_refusal(&h).is_some_and(|w| w.contains("done")));
        std::fs::write(k2_core::home_move::journal_path(&k5), b"{garbage").unwrap();
        assert!(undo_refusal(&h).is_some_and(|w| w.contains("can't be read")), "fails closed");
        std::fs::remove_dir_all(&h).unwrap();
    }

    fn boot_move(user: &Path) -> Result<k2_core::home_rewrite::BootMove, String> {
        use k2_core::home_rewrite::{at_boot_in, Boot, NoCrash};
        let names = k2_core::home_move::FixedHomeNames { moves: true, new: ".k5".into(), old: ".k2".into() };
        at_boot_in(user, &names, &k2_core::home_move::SystemEnv, "K5 test", &Boot { extra: &[], before_rewrite: &|_| {}, cp: &NoCrash })
    }

    /// The coordinator's ruling (12-03): after the engine's go, a move that
    /// doesn't land stops K5's daemon; it never runs on `~/.k2`. On the real
    /// file layer: a K2 daemon that slipped in (holding `~/.k2/daemon.lock`)
    /// and both homes real make the move refuse, and each stops; the move
    /// that lands (`~/.k2` a link into `~/.k5`) goes on.
    #[test]
    fn a_go_whose_move_refuses_stops_the_daemon() {
        use std::os::unix::io::AsRawFd;
        // A K2 daemon slipped in between the go and the move.
        let h = home();
        let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(h.join(".k2").join("daemon.lock")).unwrap();
        // SAFETY: a plain flock on a file this test owns.
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
        let moved = boot_move(&h);
        assert!(matches!(moved, Ok(k2_core::home_rewrite::BootMove::Refused(k2_core::home_move::Refusal::DaemonRunning { .. }))), "{moved:?}");
        assert!(after_go(Some(&h), &moved).is_some_and(|w| w.contains("refused")));
        assert!(std::fs::symlink_metadata(h.join(".k2")).unwrap().is_dir(), "nothing moved");
        drop(lock);
        // Both homes real (an empty ~/.k5 is a leftover the move sets
        // aside, D4: this one holds a home's content).
        std::fs::create_dir_all(h.join(".k5")).unwrap();
        std::fs::write(h.join(".k5").join("notes.txt"), b"K5's own").unwrap();
        let moved = boot_move(&h);
        assert!(matches!(moved, Ok(k2_core::home_rewrite::BootMove::Refused(k2_core::home_move::Refusal::BothReal { .. }))), "{moved:?}");
        assert!(after_go(Some(&h), &moved).is_some());
        std::fs::remove_dir_all(&h).unwrap();
        // The move lands: go on.
        let h = home();
        std::fs::write(h.join(".k2").join("notes.txt"), b"notes").unwrap();
        let moved = boot_move(&h);
        assert!(matches!(moved, Ok(k2_core::home_rewrite::BootMove::Moved { .. })), "{moved:?}");
        assert_eq!(after_go(Some(&h), &moved), None);
        assert!(std::fs::symlink_metadata(h.join(".k2")).unwrap().file_type().is_symlink());
        // A failure, no run, no user record: stop.
        assert!(after_go(Some(&h), &Err("the disk went away".into())).is_some_and(|w| w.contains("failed")));
        assert!(after_go(Some(&h), &Ok(k2_core::home_rewrite::BootMove::NotThisBuild)).is_some());
        assert!(after_go(None, &moved).is_some());
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The same ruling on the facts: a move reported as done while
    /// `~/.k2` is a real folder, or a link anywhere but this home's own
    /// `~/.k5`, stops the daemon; no `~/.k2` at all is K5's.
    #[test]
    fn a_go_stops_unless_k2_is_the_moves_link() {
        let h = home();
        let k5 = h.join(".k5");
        std::fs::create_dir_all(&k5).unwrap();
        let done = Ok(k2_core::home_rewrite::BootMove::AlreadyMoved { home: k5.clone(), report: None });
        assert!(after_go(Some(&h), &done).is_some_and(|w| w.contains("still K2's home")), "a real ~/.k2");
        std::fs::remove_dir_all(h.join(".k2")).unwrap();
        assert_eq!(after_go(Some(&h), &done), None, "no ~/.k2");
        let elsewhere = h.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, h.join(".k2")).unwrap();
        assert!(after_go(Some(&h), &done).is_some(), "a link elsewhere");
        std::fs::remove_file(h.join(".k2")).unwrap();
        std::os::unix::fs::symlink(&k5, h.join(".k2")).unwrap();
        assert_eq!(after_go(Some(&h), &done), None, "the move's link");
        let linked = Ok(k2_core::home_rewrite::BootMove::LinkedElsewhere { target: elsewhere.clone() });
        assert!(after_go(Some(&h), &linked).is_some());
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The boot wires it: after the move, a go whose move didn't land exits
    /// out of the supervisor before the home migration or anything opens
    /// a home.
    #[test]
    fn the_boot_stops_after_a_go_whose_move_didnt_land() {
        let main = include_str!("daemon_main.rs");
        let body = &main[main.find("async fn async_main()").unwrap()..];
        let mv = body.find("k2_core::home_rewrite::at_boot(").expect("the move");
        let check = body.find("crate::k5_takeover::after_go(").expect("the check after the go");
        let migrate = body.find("migrate_home_dir()").expect("the home migration");
        assert!(mv < check && check < migrate);
        let arm = &body[check..check + 500];
        assert!(arm.contains("std::process::exit(crate::k5_home::stop_for_good())"), "{arm}");
        assert!(body[..check].contains("if k5_went {"), "only after the engine's go");
    }

    /// A real commit marker in `h/.k5`, as K5's daemon writes it.
    fn write_test_marker(h: &Path) {
        let rec = k2_core::takeover_marker::MarkerRecord {
            owner_binary: "/Applications/K5.app/Contents/MacOS/k5-daemon".into(),
            owner_kind: "macos-app".into(),
            owner_id: "dev.k5.app".into(),
            moved_from: h.join(".k2"),
            moved_at: 1_800_000_000,
            by_version: "0.47.0".into(),
        };
        assert!(k2_core::takeover_marker::write_marker_once(&h.join(".k5"), &rec).unwrap());
    }

    /// N3 (round 2): with a switch pending, the boot counts as committed
    /// only a marker that reads as one or the move journal at done; a
    /// marker or journal it can't read, or a stat error under `~/.k5`,
    /// stops the boot (never NoTakeover).
    #[test]
    fn n3_only_a_readable_commit_counts_and_a_stat_error_stops() {
        use std::os::unix::fs::PermissionsExt;
        let h = home();
        flag(&h, "dev.k5.app");
        let k5 = h.join(".k5");
        std::fs::create_dir_all(&k5).unwrap();
        let gone = |_: &Path| -> Result<(), String> { Err("no takeover socket (the engine isn't running)".into()) };
        let marker = k5.join(k2_core::takeover_marker::MARKER_FILE);
        std::fs::write(&marker, b"{}").unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &gone), Gate::Stop(w) if w.contains("can't be read as K5's marker")), "anything at the name is no commit here");
        std::fs::remove_file(&marker).unwrap();
        write_test_marker(&h);
        assert_eq!(decide(Some(&h), "dev.k5.app", &gone), Gate::NoTakeover, "a readable marker");
        std::fs::remove_file(&marker).unwrap();
        let mut rec = k2_core::home_move::MoveRecord { schema: 1, phase: k2_core::home_move::Phase::Rewritten, from: h.join(".k2"), to: k5.clone(), by: "K5 0.47.0".into(), started_ms: 1, updated_ms: 2, fresh: false };
        k2_core::home_move::write_record(&k5, &rec).unwrap();
        assert!(matches!(decide(Some(&h), "dev.k5.app", &gone), Gate::Stop(w) if w.contains("isn't running")), "rewritten is no commit");
        rec.phase = k2_core::home_move::Phase::Done;
        k2_core::home_move::write_record(&k5, &rec).unwrap();
        assert_eq!(decide(Some(&h), "dev.k5.app", &gone), Gate::NoTakeover, "the journal at done");
        std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = decide(Some(&h), "dev.k5.app", &gone);
        std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&h).unwrap();
        assert!(matches!(&unreadable, Gate::Stop(w) if w.contains("can't look at")), "a stat error stops (not root): {unreadable:?}");
    }

    /// N2 (round 2): only a pending flag that isn't there skips the commit
    /// gate. One the daemon can't look at counts as a takeover: the gate
    /// applies, and with no journal folder there is no commit.
    #[test]
    fn n2_a_flag_that_cant_be_looked_at_is_a_takeover() {
        use std::os::unix::fs::PermissionsExt;
        let h = home();
        let k2 = h.join(".k2");
        assert!(!flag_maybe_there(&k2), "no flag");
        flag(&h, "dev.k5.app");
        assert!(flag_maybe_there(&k2), "a flag");
        std::fs::remove_file(k2.join(k2_core::k5_bridge::pending::PENDING_FILE)).unwrap();
        std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = flag_maybe_there(&k2);
        #[cfg(target_os = "linux")]
        let committed = {
            let rec = k2_core::home_move::MoveRecord { schema: 1, phase: k2_core::home_move::Phase::Rewritten, from: k2.clone(), to: h.join(".k5"), by: "K5 0.47.0".into(), started_ms: 1, updated_ms: 2, fresh: false };
            commit(&k2, None, &rec)
        };
        std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&h).unwrap();
        assert!(unreadable, "a stat error counts as a flag (not root)");
        #[cfg(target_os = "linux")]
        assert!(matches!(&committed, Err(e) if e.to_string().contains("journal folder")), "the gate applies: {committed:?}");
    }
}

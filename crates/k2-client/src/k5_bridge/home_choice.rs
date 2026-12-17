//! Which home a K5 build uses (the coordinator's F4 decision, 12-03): K5
//! never moves K2's home without K2's switch (the pending flag and the
//! engine's "go"). So on a computer where K2's `~/.k2` is a real folder:
//!
//! - **a switch is pending** (K2 armed it and K5's engine wrote the flag):
//!   `~/.k2`, which K5's daemon moves at its boot on the engine's "go";
//! - **the person chose "Start fresh"** (a file in K5's journal folder):
//!   K5 runs on its own `~/.k5` and K2's home stays K2's, untouched;
//! - **neither yet** (K5 downloaded from the website): undecided. K5's
//!   first screen offers "Switch from K2" (which opens K2's switch, the
//!   signed path) or "Start fresh"; K5's daemon starts nothing until then.
//! - **this server kept K2's home** (a file in K5's journal folder that
//!   only K5's daemon writes, and only on a server, [`super::server_home`]):
//!   K5 runs on `~/.k2` in place. Nothing moves and no link is made: the
//!   upgrade of a server changes nothing. A server has no
//!   desktop app to show the first screen, so undecided would leave it
//!   stopped for good. The decision stays for every later start.
//!
//! Anywhere else (`~/.k2` a link into `~/.k5` after a move, or no K2 at
//! all) the home is reached through `~/.k2` as built.
//!
//! Every K5 process (app, daemon, command line) resolves the home through
//! [`crate::paths::k2_home`], which asks this module in a brand-k5 build,
//! so they always agree. A K2 or partner build never asks.

use std::path::{Path, PathBuf};

/// The "Start fresh" choice's file, in K5's journal folder.
pub const START_FRESH_FILE: &str = "start-fresh.json";

/// The server's "keep K2's home in place" decision, in K5's journal folder
/// (written by K5's daemon at its first start on a server, [`keep_k2_home`]).
pub const KEEP_K2_HOME_FILE: &str = "keep-k2-home.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeChoice {
    /// `~/.k2`: K5's own after a move (a link), a fresh machine, or K2's
    /// home while a switch is pending.
    K2Name,
    /// `~/.k5`, beside an untouched K2 home.
    Fresh,
    /// K2's home is here and nothing is chosen: K5 starts no daemon.
    Undecided,
    /// A server kept K2's home: `~/.k2` in place, never moved or linked.
    Kept,
}

/// The files K5 itself (0.47.0 to 0.47.4) left in a `~/.k2` it made by
/// mistake on a computer that never had K2, and whether each is always
/// empty: the link heal's lock, and on Linux the two log files K5's package
/// unit had systemd open there before the daemon ran. A fixed list: a name
/// joins it only when an earlier K5 wrote that file there before its first
/// screen.
pub const K5_LEFT_IN_K2_HOME: &[(&str, bool)] = &[(".cli-install.lock", true), ("daemon.stdout.log", false), ("daemon.stderr.log", false)];

/// `~/.k2` is a real folder that holds nothing but what K5 left there
/// ([`K5_LEFT_IN_K2_HOME`], each a plain file), or nothing at all:
/// there is no K2 here. Any other entry, an entry that can't be read, a
/// folder that can't be listed or a link means K2's home, which stays
/// protected. Only ever looked at: K5 never deletes the folder.
pub fn k2_home_is_k5s_leftover(user_home: &Path) -> bool {
    if !k2_is_real_folder(user_home) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(user_home.join(crate::paths::HOME_DIR_NAME)) else { return false };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let Some((_, empty)) = K5_LEFT_IN_K2_HOME.iter().find(|(n, _)| name == std::ffi::OsStr::new(n)) else { return false };
        if !std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.is_file() && (m.len() == 0 || !empty)) {
            return false;
        }
    }
    true
}

fn k2_is_real_folder(user_home: &Path) -> bool {
    std::fs::symlink_metadata(user_home.join(crate::paths::HOME_DIR_NAME)).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// The choice's file for `user_home`.
pub fn start_fresh_path(user_home: &Path) -> Option<PathBuf> {
    super::handoff::journal_dir(user_home).map(|d| d.join(START_FRESH_FILE))
}

/// Whether the person chose "Start fresh".
pub fn fresh_chosen(user_home: &Path) -> bool {
    start_fresh_path(user_home).is_some_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}

/// The server's decision file for `user_home`.
pub fn keep_path(user_home: &Path) -> Option<PathBuf> {
    super::handoff::journal_dir(user_home).map(|d| d.join(KEEP_K2_HOME_FILE))
}

/// Whether this server kept K2's home (the decision file is a plain file).
pub fn keep_recorded(user_home: &Path) -> bool {
    keep_path(user_home).is_some_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
}

/// K2's home is here to be kept in place: `~/.k2` is a real folder (not
/// one K5 left behind, [`k2_home_is_k5s_leftover`]), or a
/// link (K2's home on another disk) that leads to a folder and isn't a
/// move's link into `~/.k5`. A file, a dangling link or nothing at the
/// name is no home to keep.
pub fn k2_home_to_keep(user_home: &Path) -> bool {
    let k2 = user_home.join(crate::paths::HOME_DIR_NAME);
    match std::fs::symlink_metadata(&k2) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => !k2_home_is_k5s_leftover(user_home),
        Ok(m) if m.file_type().is_symlink() => std::fs::metadata(&k2).is_ok_and(|t| t.is_dir()) && !k2_links_to_k5(user_home),
        _ => false,
    }
}

/// This K5's data was made by K5, in its own `~/.k5`, and never was K2's: a
/// computer with no K2, or "Start fresh". The same answer before and after
/// the `~/.k2` link a fresh K5 makes, so whatever is named by it keeps its
/// name from one start to the next (`runtime_dir::home_leaf`). K2's home
/// moved here by the switch says so itself: the move's journal (not a
/// fresh one) or K5's takeover marker. One that can't be read counts as
/// moved.
#[cfg(k2_bridge_receive)]
pub fn home_is_k5s_from_the_start(user_home: &Path) -> bool {
    let own = crate::paths::k5_home_in(user_home);
    if home_in(user_home) != own && !k2_links_to_k5(user_home) {
        return false;
    }
    match crate::home_move::read_record(&own) {
        Ok(Some(rec)) => rec.fresh,
        Ok(None) => matches!(std::fs::symlink_metadata(own.join(crate::takeover_marker::MARKER_FILE)), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
        Err(_) => false,
    }
}

/// `~/.k2` is a link that a move left: its target is this home's own
/// `~/.k5` (compared canonically). The Steward's M3: any other link (K2's
/// home on another disk, say) is K2's, never K5's. N1 (round 2): `~/.k5`
/// must be a real folder; a `~/.k5` that is itself a link (it could
/// resolve to K2's home) is never K5's.
pub fn k2_links_to_k5(user_home: &Path) -> bool {
    links_into_k5(&user_home.join(crate::paths::HOME_DIR_NAME), user_home)
}

/// [`k2_links_to_k5`] for an explicit link path (the engine's guard names
/// K2's home itself).
pub fn links_into_k5(link: &Path, user_home: &Path) -> bool {
    let k5 = crate::paths::k5_home_in(user_home);
    if !std::fs::symlink_metadata(&k5).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    match (std::fs::canonicalize(link), std::fs::canonicalize(&k5)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The rule over the facts in `user_home`.
pub fn decide(user_home: &Path) -> HomeChoice {
    if !k2_is_real_folder(user_home) {
        return match std::fs::symlink_metadata(user_home.join(crate::paths::HOME_DIR_NAME)) {
            // No K2 here at all.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => HomeChoice::K2Name,
            // A move's link into ~/.k5: K5's home.
            Ok(m) if m.file_type().is_symlink() && k2_links_to_k5(user_home) => HomeChoice::K2Name,
            // Any other link, anything else at the name, or unreadable:
            // K2's (or unknown), never taken over without K2's switch. A
            // "Start fresh" choice still gives K5 its own ~/.k5.
            _ if fresh_chosen(user_home) => HomeChoice::Fresh,
            // A server that kept K2's home on another disk (a link that
            // leads to a folder): used in place, through the link.
            _ if keep_recorded(user_home) && k2_home_to_keep(user_home) => HomeChoice::Kept,
            _ => HomeChoice::Undecided,
        };
    }
    if super::pending::pending_in(user_home).is_pending() {
        return HomeChoice::K2Name;
    }
    if fresh_chosen(user_home) {
        return HomeChoice::Fresh;
    }
    if keep_recorded(user_home) {
        return HomeChoice::Kept;
    }
    if k2_home_is_k5s_leftover(user_home) {
        // No K2 here at all, as with no folder.
        return HomeChoice::K2Name;
    }
    HomeChoice::Undecided
}

/// The home a brand-k5 process uses in `user_home`: `~/.k5` when fresh or
/// undecided (nothing of K2's is ever opened then) and when there is no
/// `~/.k2` at all, or only the folder an earlier K5 left (no K2 here: a
/// writer must never make a real `~/.k2`, which would turn the next start
/// into "undecided"); else `~/.k2` (K2's
/// home with K5's pending flag, the link a finished move left, or the home
/// a server kept in place).
pub fn home_in(user_home: &Path) -> PathBuf {
    match decide(user_home) {
        HomeChoice::K2Name
            if std::fs::symlink_metadata(user_home.join(crate::paths::HOME_DIR_NAME)).is_ok() && !k2_home_is_k5s_leftover(user_home) =>
        {
            user_home.join(crate::paths::HOME_DIR_NAME)
        }
        HomeChoice::Kept => user_home.join(crate::paths::HOME_DIR_NAME),
        HomeChoice::K2Name | HomeChoice::Fresh | HomeChoice::Undecided => crate::paths::k5_home_in(user_home),
    }
}

/// The line a command line says, and exits 77 with, while a switch to K5
/// is still pending in this home (the app's "Finishing the switch" state).
pub const HELD_PENDING_LINE: &str = "Finishing the switch to K5. Open K5 again.";

/// The line a command line says, and exits 77 with, while K2's home is
/// here and the person hasn't chosen "Switch from K2" or "Start fresh".
pub const HELD_UNDECIDED_LINE: &str =
    "K2 is on this computer and K5 isn't set up yet: open K5 and choose Switch from K2 or Start fresh. On a server: run the move to K5 again, as root (<release folder>/k5-cli-linux-<arch> daemon install --from-k2 <release folder>).";

/// Whether a command line must hold in `user_home` (the Steward, 12-04),
/// and its one line: a switch to K5 still pending here
/// ([`HELD_PENDING_LINE`]), or K2's home here with nothing chosen
/// ([`HELD_UNDECIDED_LINE`]). The k5 command says it instead of handing a
/// line to its shell CLI, so the shell writes nothing under `~/.k2` or
/// `~/.k5`; brand k5's shell CLI, run as a script, says the same
/// (`cli/src/prelude.sh`, the k5-bridge section's stand-in).
pub fn command_line_hold_in(user_home: &Path) -> Option<&'static str> {
    if super::pending::pending_in(user_home).is_pending() {
        return Some(HELD_PENDING_LINE);
    }
    (decide(user_home) == HomeChoice::Undecided).then_some(HELD_UNDECIDED_LINE)
}

/// Whether K5 must write nothing to any home in `user_home` yet (the
/// coordinator's ruling (a), 12-03): K2's home is here and the person
/// hasn't picked "Switch from K2" or "Start fresh". Until then the app's
/// home writers keep their state in memory ([`hold`]) or refuse, so `~/.k5`
/// stays absent and a later switch never finds two real homes.
pub fn writes_held_in(user_home: &Path) -> bool {
    decide(user_home) == HomeChoice::Undecided
}

/// [`writes_held_in`] for this process's home (as `paths::k2_home`
/// resolves it: the same user home every K5 process uses), or a switch the
/// launch's recovery didn't finish ([`hold_unfinished_switch`]).
pub fn writes_held() -> bool {
    match crate::paths::home_dir() {
        Some(h) => writes_held_with(switch_unfinished(), &h),
        None => switch_unfinished(),
    }
}

/// [`writes_held`] over explicit inputs: `unfinished`, the launch's hold.
pub fn writes_held_with(unfinished: bool, user_home: &Path) -> bool {
    unfinished || (crate::paths::home_override().is_none() && writes_held_in(user_home))
}

static SWITCH_UNFINISHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The Steward's round-2 fix 2: the launch's recovery didn't finish (or a
/// switch is still pending). For the rest of this process K5's app writes
/// nothing to any home and starts no daemon; its window says "Finishing
/// the switch to K5. Open K5 again." The next launch recovers again.
pub fn hold_unfinished_switch(why: &str) {
    eprintln!("[k5-takeover] holding K5's home: {why}");
    SWITCH_UNFINISHED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether [`hold_unfinished_switch`] holds this process.
pub fn switch_unfinished() -> bool {
    SWITCH_UNFINISHED.load(std::sync::atomic::Ordering::SeqCst)
}

static HELD: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// Keep `text` for the home file `name` in memory (the app's server list,
/// say) while writes are held. The last one per name wins.
pub fn hold(name: &str, text: String) {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    held.retain(|(n, _)| n != name);
    held.push((name.to_string(), text));
}

/// What [`hold`] keeps for `name`.
pub fn held(name: &str) -> Option<String> {
    HELD.lock().unwrap_or_else(|p| p.into_inner()).iter().find(|(n, _)| n == name).map(|(_, t)| t.clone())
}

/// After the person's choice: write what was held into `home` (0600, a
/// temp file renamed over the name) and forget it. Each file's name only,
/// no folders.
#[cfg(unix)]
pub fn flush_held_into(home: &Path) -> Result<Vec<String>, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let items: Vec<(String, String)> = std::mem::take(&mut *HELD.lock().unwrap_or_else(|p| p.into_inner()));
    if items.is_empty() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(home).map_err(|e| format!("make {}: {e}", home.display()))?;
    let mut done = Vec::new();
    for (name, text) in items {
        if name.contains('/') || name.starts_with('.') {
            return Err(format!("{name} isn't a plain file name"));
        }
        let tmp = home.join(format!(".{name}.held.tmp"));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        f.write_all(text.as_bytes()).and_then(|()| f.sync_all()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, home.join(&name)).map_err(|e| e.to_string())?;
        done.push(name);
    }
    Ok(done)
}

/// Record the server's decision to keep K2's home in place (K5's daemon,
/// at its first start on a server, only while the home is undecided and
/// [`super::server_home`] says this computer is a server): K5's journal
/// folder made private, the file written 0600 (a temp file renamed over
/// the name). Nothing in `~/.k2` or `~/.k5` is written, moved or linked.
/// Refused when there is no K2 home to keep ([`k2_home_to_keep`]) or the
/// home isn't undecided.
#[cfg(unix)]
pub fn keep_k2_home(user_home: &Path, uid: u32) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let now = decide(user_home);
    if now != HomeChoice::Undecided {
        return Err(format!("the home isn't undecided ({now:?}): nothing to keep"));
    }
    if !k2_home_to_keep(user_home) {
        return Err(format!("{} is no K2 home to keep", user_home.join(crate::paths::HOME_DIR_NAME).display()));
    }
    let dir = super::handoff::ensure_journal_dir(user_home, uid)?;
    let path = dir.join(KEEP_K2_HOME_FILE);
    let tmp = dir.join(format!(".{KEEP_K2_HOME_FILE}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    f.write_all(b"{\"v\":1,\"why\":\"server\"}").and_then(|()| f.sync_all()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename to {}: {e}", path.display()))?;
    if let Ok(d) = std::fs::File::open(&dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Record "Start fresh" (the first screen's button): K5's journal folder
/// made private, the file written 0600.
#[cfg(unix)]
pub fn choose_fresh(user_home: &Path, uid: u32) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = super::handoff::ensure_journal_dir(user_home, uid)?;
    let path = dir.join(START_FRESH_FILE);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&path)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    use std::io::Write;
    f.write_all(b"{\"v\":1}").map_err(|e| e.to_string())
}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> PathBuf {
        let d = std::env::temp_dir().join(format!("k5-choice-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    /// K2's own home in `h`: the folder with its database.
    fn k2_home_made(h: &Path) {
        std::fs::create_dir_all(h.join(".k2")).unwrap();
        std::fs::write(h.join(".k2/k2.db"), b"k2's").unwrap();
    }

    /// F4: an idle K2 home with no switch pending is never K5's: undecided,
    /// and the home K5 resolves is its own `~/.k5` (nothing of K2's).
    #[test]
    fn an_idle_k2_home_is_never_k5s_without_the_switch() {
        let h = home();
        k2_home_made(&h);
        assert_eq!(decide(&h), HomeChoice::Undecided);
        assert_eq!(home_in(&h), h.join(".k5"));
        // The pending flag (K2's switch): K2's home, for the move.
        std::fs::write(h.join(".k2").join(super::super::pending::PENDING_FILE), b"{}").unwrap();
        assert_eq!(decide(&h), HomeChoice::K2Name);
        assert_eq!(home_in(&h), h.join(".k2"));
        std::fs::remove_file(h.join(".k2").join(super::super::pending::PENDING_FILE)).unwrap();
        // "Start fresh": K5's own home; K2's stays K2's.
        choose_fresh(&h, uid()).unwrap();
        assert_eq!(decide(&h), HomeChoice::Fresh);
        assert_eq!(home_in(&h), h.join(".k5"));
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// Ruling (a): the first screen's state (the server list, say) is held
    /// in memory, `~/.k5` stays absent through the first screen, and only
    /// "Start fresh" writes it, into `~/.k5`. K2's home is never written.
    /// The bite for a fresh machine (no K2 ever): a writer resolves the
    /// home, makes it and resolves again (the server list's write does);
    /// both are `~/.k5`, no real `~/.k2` appears and nothing turns
    /// "undecided" (which would hold K5's own daemon at its next start).
    #[test]
    fn with_no_k2_a_writer_never_makes_a_k2_home() {
        let h = home();
        let first = home_in(&h);
        std::fs::create_dir_all(&first).unwrap();
        std::fs::write(first.join("connect-hosts.json"), b"[]").unwrap();
        assert_eq!(home_in(&h), first, "the same home on the second resolve");
        assert_eq!(first, h.join(".k5"));
        assert!(std::fs::symlink_metadata(h.join(".k2")).is_err(), "no ~/.k2 made");
        assert_eq!(decide(&h), HomeChoice::K2Name);
        assert!(!writes_held_in(&h), "nothing held: no K2 here");
        std::fs::remove_dir_all(&h).unwrap();
    }

    #[test]
    fn a_first_screen_leaves_no_k5_home_until_the_choice() {
        let h = home();
        k2_home_made(&h);
        std::fs::write(h.join(".k2/connect-hosts.json"), b"[\"k2's\"]").unwrap();
        assert!(writes_held_in(&h));
        // The app's server list while the first screen shows.
        hold("connect-hosts.json", "[{\"id\":\"a\"}]".into());
        hold("connect-hosts.json", "[{\"id\":\"b\"}]".into());
        assert_eq!(held("connect-hosts.json").as_deref(), Some("[{\"id\":\"b\"}]"));
        assert!(std::fs::symlink_metadata(h.join(".k5")).is_err(), "no ~/.k5 through the first screen");
        // "Start fresh": the held list lands in ~/.k5 only.
        choose_fresh(&h, uid()).unwrap();
        assert!(!writes_held_in(&h));
        assert_eq!(flush_held_into(&home_in(&h)).unwrap(), vec!["connect-hosts.json".to_string()]);
        assert_eq!(std::fs::read_to_string(h.join(".k5/connect-hosts.json")).unwrap(), "[{\"id\":\"b\"}]");
        assert_eq!(std::fs::read(h.join(".k2/connect-hosts.json")).unwrap(), b"[\"k2's\"]", "K2's untouched");
        assert!(held("connect-hosts.json").is_none());
        assert!(flush_held_into(&h.join("x")).unwrap().is_empty());
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// After a move (`~/.k2` a link into `~/.k5`) or on a fresh machine,
    /// the home is reached through `~/.k2` as built.
    #[test]
    fn a_moved_home_or_no_k2_resolves_as_built() {
        let h = home();
        assert_eq!(decide(&h), HomeChoice::K2Name, "no K2");
        assert_eq!(home_in(&h), h.join(".k5"), "no K2: K5's own home, never a new ~/.k2");
        std::fs::create_dir_all(h.join(".k5")).unwrap();
        std::os::unix::fs::symlink(h.join(".k5"), h.join(".k2")).unwrap();
        assert_eq!(decide(&h), HomeChoice::K2Name, "moved");
        assert_eq!(home_in(&h), h.join(".k2"));
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// K5 0.47.0 to 0.47.4 left a `~/.k2` with only its lock file on a
    /// computer that never had K2. That is no K2: K5 runs on its own
    /// `~/.k5`, nothing holds, and the folder stays as it is. Anything else
    /// in it (an unknown file, a database, a folder or a link at the lock's
    /// name, a lock that holds something), or a folder that can't be
    /// listed, is K2's home: undecided and protected.
    #[test]
    fn only_k5s_own_leftover_is_no_k2() {
        use std::os::unix::fs::PermissionsExt;
        type Make = fn(&Path);
        let lock = |d: &Path| std::fs::write(d.join(".cli-install.lock"), b"").unwrap();
        let leftover: [(&str, Make); 3] = [
            ("empty", |_| {}),
            ("the lock only", |d| std::fs::write(d.join(".cli-install.lock"), b"").unwrap()),
            ("the lock and the Linux unit's logs", |d| {
                std::fs::write(d.join(".cli-install.lock"), b"").unwrap();
                std::fs::write(d.join("daemon.stdout.log"), b"").unwrap();
                std::fs::write(d.join("daemon.stderr.log"), b"a line").unwrap();
            }),
        ];
        for (what, make) in leftover {
            let h = home();
            let k2 = h.join(".k2");
            std::fs::create_dir_all(&k2).unwrap();
            make(&k2);
            assert!(k2_home_is_k5s_leftover(&h), "{what}");
            assert_eq!(decide(&h), HomeChoice::K2Name, "{what}: no K2 here");
            assert_eq!(home_in(&h), h.join(".k5"), "{what}: K5's own home");
            assert!(!writes_held_in(&h) && command_line_hold_in(&h).is_none(), "{what}: nothing holds");
            assert!(!k2_home_to_keep(&h) && keep_k2_home(&h, uid()).is_err(), "{what}: no K2 home for a server to keep");
            // The next start decides the same with ~/.k5 in use.
            std::fs::create_dir_all(h.join(".k5")).unwrap();
            assert_eq!((decide(&h), home_in(&h)), (HomeChoice::K2Name, h.join(".k5")), "{what}");
            assert!(k2.is_dir(), "{what}: never deleted");
            std::fs::remove_dir_all(&h).unwrap();
        }
        let k2s: [(&str, Make); 7] = [
            ("the lock and an unknown file", |d| std::fs::write(d.join("note.txt"), b"").unwrap()),
            ("the lock and a database", |d| std::fs::write(d.join("k2.db"), b"db").unwrap()),
            ("the lock and K2's old database", |d| std::fs::write(d.join("k2so.db"), b"db").unwrap()),
            ("the lock and a folder", |d| std::fs::create_dir(d.join("bin")).unwrap()),
            ("a lock that holds something", |d| std::fs::write(d.join(".cli-install.lock"), b"x").unwrap()),
            ("a folder at the lock's name", |d| {
                std::fs::remove_file(d.join(".cli-install.lock")).unwrap();
                std::fs::create_dir(d.join(".cli-install.lock")).unwrap();
            }),
            ("a link at the lock's name", |d| {
                std::fs::remove_file(d.join(".cli-install.lock")).unwrap();
                std::os::unix::fs::symlink("/dev/null", d.join(".cli-install.lock")).unwrap();
            }),
        ];
        for (what, make) in k2s {
            let h = home();
            let k2 = h.join(".k2");
            std::fs::create_dir_all(&k2).unwrap();
            lock(&k2);
            make(&k2);
            assert!(!k2_home_is_k5s_leftover(&h), "{what}");
            assert_eq!(decide(&h), HomeChoice::Undecided, "{what}: K2's home");
            assert!(writes_held_in(&h) && k2_home_to_keep(&h), "{what}: protected");
            std::fs::remove_dir_all(&h).unwrap();
        }
        // K2's own home holds all three of those names as it runs: with
        // anything else beside them, whatever it is, it stays K2's. So does
        // a link or a folder at one of the log names.
        let three = |d: &Path| {
            lock(d);
            std::fs::write(d.join("daemon.stdout.log"), b"a line").unwrap();
            std::fs::write(d.join("daemon.stderr.log"), b"a line").unwrap();
        };
        let beside: [(&str, Make); 8] = [
            ("a database", |d| std::fs::write(d.join("k2.db"), b"db").unwrap()),
            ("an empty file", |d| std::fs::write(d.join("x"), b"").unwrap()),
            ("a hidden file", |d| std::fs::write(d.join(".x"), b"").unwrap()),
            ("a rotated log", |d| std::fs::write(d.join("daemon.stderr.log.1"), b"").unwrap()),
            ("settings", |d| std::fs::write(d.join("settings.json"), b"{}").unwrap()),
            ("an empty folder", |d| std::fs::create_dir(d.join("run")).unwrap()),
            ("a link at a log's name", |d| {
                std::fs::remove_file(d.join("daemon.stdout.log")).unwrap();
                std::os::unix::fs::symlink(d.join("daemon.stderr.log"), d.join("daemon.stdout.log")).unwrap();
            }),
            ("a folder at a log's name", |d| {
                std::fs::remove_file(d.join("daemon.stdout.log")).unwrap();
                std::fs::create_dir(d.join("daemon.stdout.log")).unwrap();
            }),
        ];
        for (what, make) in beside {
            let h = home();
            let k2 = h.join(".k2");
            std::fs::create_dir_all(&k2).unwrap();
            three(&k2);
            assert!(k2_home_is_k5s_leftover(&h), "the three alone");
            make(&k2);
            assert!(!k2_home_is_k5s_leftover(&h), "the three and {what}");
            assert_eq!(decide(&h), HomeChoice::Undecided, "the three and {what}: K2's home");
            assert!(writes_held_in(&h) && k2_home_to_keep(&h), "the three and {what}: protected");
            std::fs::remove_dir_all(&h).unwrap();
        }
        // A folder with no read permission. Whether it can still be listed
        // is this process's (root, or a capability a job runner grants):
        // tried, and each outcome asserted. Can't list: never K5's leftover,
        // and K2's switch flag in it can't be looked at either, which counts
        // as a switch pending (the flag check fails closed): K2's name, and
        // K5's daemon stops there without the takeover engine's go. Lists
        // anyway: the lock alone, as any readable folder with only it.
        {
            let h = home();
            let k2 = h.join(".k2");
            std::fs::create_dir_all(&k2).unwrap();
            lock(&k2);
            std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read_dir(&k2).is_err() {
                assert!(!k2_home_is_k5s_leftover(&h), "unreadable: never K5's leftover");
                assert!(super::super::pending::pending_in(&h).is_pending(), "unreadable: the flag can't be looked at");
                assert_eq!(decide(&h), HomeChoice::K2Name, "unreadable: a switch counts as pending");
                assert_eq!(home_in(&h), k2, "and never K5's own home");
            } else {
                assert!(k2_home_is_k5s_leftover(&h), "listed anyway: only the lock");
                assert_eq!(decide(&h), HomeChoice::K2Name, "listed anyway: no K2");
            }
            std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::remove_dir_all(&h).unwrap();
        }
        // A link to a folder with only the lock: K2's home on another disk.
        let h = home();
        std::fs::create_dir_all(h.join("disk")).unwrap();
        lock(&h.join("disk"));
        std::os::unix::fs::symlink(h.join("disk"), h.join(".k2")).unwrap();
        assert!(!k2_home_is_k5s_leftover(&h));
        assert_eq!(decide(&h), HomeChoice::Undecided, "a link");
        std::fs::remove_dir_all(&h).unwrap();
        // A switch K2 armed in it: the pending flag is one entry more.
        let h = home();
        std::fs::create_dir_all(h.join(".k2")).unwrap();
        lock(&h.join(".k2"));
        std::fs::write(h.join(".k2").join(super::super::pending::PENDING_FILE), b"{}").unwrap();
        assert_eq!((decide(&h), home_in(&h)), (HomeChoice::K2Name, h.join(".k2")), "a pending switch");
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// The Steward's M3 and its bite: K2's home on another disk (`~/.k2` a
    /// link that isn't to this home's `~/.k5`) is K2's: undecided, never
    /// opened by K5 (and Start fresh gives K5 its own `~/.k5`). Only a link
    /// whose canonical target is `~/.k5` counts as K5's, a relative one too.
    #[test]
    fn m3_only_a_link_into_k5_is_k5s() {
        let h = home();
        let disk = h.join("Volumes-External-K2");
        std::fs::create_dir_all(&disk).unwrap();
        std::fs::write(disk.join("k2.db"), b"db").unwrap();
        std::os::unix::fs::symlink(&disk, h.join(".k2")).unwrap();
        assert_eq!(decide(&h), HomeChoice::Undecided, "K2's home on another disk");
        assert!(writes_held_in(&h));
        assert_eq!(home_in(&h), h.join(".k5"), "never through K2's link");
        // A ~/.k5 beside it doesn't make the other link K5's.
        std::fs::create_dir_all(h.join(".k5")).unwrap();
        assert_eq!(decide(&h), HomeChoice::Undecided);
        // A dangling link, or a file at the name: not K5's either.
        std::fs::remove_file(h.join(".k2")).unwrap();
        std::os::unix::fs::symlink(h.join("gone"), h.join(".k2")).unwrap();
        assert_eq!(decide(&h), HomeChoice::Undecided);
        std::fs::remove_file(h.join(".k2")).unwrap();
        std::fs::write(h.join(".k2"), b"x").unwrap();
        assert_eq!(decide(&h), HomeChoice::Undecided);
        // The link a move leaves, relative or absolute: K5's.
        std::fs::remove_file(h.join(".k2")).unwrap();
        std::os::unix::fs::symlink(".k5", h.join(".k2")).unwrap();
        assert_eq!(decide(&h), HomeChoice::K2Name);
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// A server's decision (K5's daemon wrote it): K2's home in place, at
    /// `~/.k2`, never `~/.k5`; nothing held and no command line holds; it
    /// stays for later starts. K2's home on another disk (a link to a
    /// folder) is kept through the link. No K2 home to keep (nothing, a
    /// file, a dangling link, a move's link), or a home that isn't
    /// undecided: the decision is refused and nothing is written.
    #[test]
    fn a_server_keeps_k2s_home_in_place() {
        let h = home();
        k2_home_made(&h);
        std::fs::write(h.join(".k2/k2.db"), b"k2's").unwrap();
        assert_eq!(decide(&h), HomeChoice::Undecided);
        keep_k2_home(&h, uid()).unwrap();
        assert_eq!(decide(&h), HomeChoice::Kept);
        assert_eq!(home_in(&h), h.join(".k2"));
        assert_eq!(command_line_hold_in(&h), None);
        assert!(!writes_held_in(&h));
        assert!(std::fs::symlink_metadata(h.join(".k5")).is_err(), "no ~/.k5");
        assert!(std::fs::symlink_metadata(h.join(".k2")).unwrap().is_dir(), "~/.k2 is still the real folder");
        assert_eq!(std::fs::read(h.join(".k2/k2.db")).unwrap(), b"k2's");
        use std::os::unix::fs::PermissionsExt;
        let p = keep_path(&h).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(keep_k2_home(&h, uid()).is_err(), "a second decision: the home isn't undecided any more");
        // A switch K2 armed still wins (the move), as before.
        std::fs::write(h.join(".k2").join(super::super::pending::PENDING_FILE), b"{}").unwrap();
        assert_eq!(decide(&h), HomeChoice::K2Name);
        std::fs::remove_dir_all(&h).unwrap();

        // K2's home on another disk: kept through the link.
        let h = home();
        std::fs::create_dir_all(h.join("disk")).unwrap();
        std::os::unix::fs::symlink(h.join("disk"), h.join(".k2")).unwrap();
        keep_k2_home(&h, uid()).unwrap();
        assert_eq!(decide(&h), HomeChoice::Kept);
        assert_eq!(home_in(&h), h.join(".k2"));
        // The link turned dangling: no home to keep, undecided again.
        std::fs::remove_dir_all(h.join("disk")).unwrap();
        assert_eq!(decide(&h), HomeChoice::Undecided);
        std::fs::remove_dir_all(&h).unwrap();

        // Nothing to keep: no decision written.
        for make in [
            (|_h: &Path| {}) as fn(&Path),
            |h| std::fs::write(h.join(".k2"), b"x").unwrap(),
            |h| std::os::unix::fs::symlink(h.join("gone"), h.join(".k2")).unwrap(),
            |h| {
                std::fs::create_dir_all(h.join(".k5")).unwrap();
                std::os::unix::fs::symlink(".k5", h.join(".k2")).unwrap();
            },
        ] {
            let h = home();
            make(&h);
            assert!(keep_k2_home(&h, uid()).is_err());
            assert!(!keep_recorded(&h));
            std::fs::remove_dir_all(&h).unwrap();
        }

        // "Start fresh" chosen before: not undecided, never kept.
        let h = home();
        k2_home_made(&h);
        choose_fresh(&h, uid()).unwrap();
        assert!(keep_k2_home(&h, uid()).is_err());
        assert_eq!(decide(&h), HomeChoice::Fresh);
        std::fs::remove_dir_all(&h).unwrap();
    }

    /// A command line holds on K2's undecided home and on a pending
    /// switch, with the line for each; never on a fresh machine, after
    /// "Start fresh" or after a move. A pending flag holds wherever it is.
    #[test]
    fn a_command_line_holds_on_an_undecided_home_and_a_pending_switch() {
        let pending = super::super::pending::PENDING_FILE;
        let h = home();
        assert_eq!(command_line_hold_in(&h), None, "no K2: a fresh machine");
        k2_home_made(&h);
        assert_eq!(command_line_hold_in(&h), Some(HELD_UNDECIDED_LINE));
        std::fs::write(h.join(".k2").join(pending), b"{}").unwrap();
        assert_eq!(command_line_hold_in(&h), Some(HELD_PENDING_LINE));
        std::fs::remove_file(h.join(".k2").join(pending)).unwrap();
        choose_fresh(&h, uid()).unwrap();
        assert_eq!(command_line_hold_in(&h), None, "Start fresh");
        std::fs::remove_dir_all(&h).unwrap();

        let h = home();
        std::fs::create_dir_all(h.join(".k5")).unwrap();
        std::os::unix::fs::symlink(h.join(".k5"), h.join(".k2")).unwrap();
        assert_eq!(command_line_hold_in(&h), None, "moved");
        std::fs::write(h.join(".k5").join(pending), b"{}").unwrap();
        assert_eq!(command_line_hold_in(&h), Some(HELD_PENDING_LINE), "a flag in ~/.k5");
        std::fs::remove_dir_all(&h).unwrap();
    }
}

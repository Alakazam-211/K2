//! `k5 daemon install --from-k2 <release folder>` and
//! `k5 daemon install --back-to-k2 <backup folder>`: the owner's move of a
//! headless Linux server from K2 ([`SERVER_FROM`] or newer) to K5 in place,
//! and back (0.47.3; open again in 0.47.6, with the commands and the
//! user-unit refusal).
//!
//! K5's daemon already knows what to do on a server
//! (`k5_bridge::server_home`, `home_choice::keep_k2_home`,
//! `daemon_main::server_keeps_home`): it keeps K2's `~/.k2` as its home, in
//! place, records that once (`keep-k2-home.json` in K5's journal folder)
//! and never moves or links anything. What was missing is the swap itself:
//! `install-daemon.sh` refuses 0.47.0 and up, plain `k5 daemon install`
//! refuses to replace another product's daemon (E4, the Steward's rule,
//! [`super::install::taken_lines`]), and K2 0.46.20 never offers K5 on a
//! headless box. This is that swap, explicit and owner-run:
//!
//! 1. Every file comes from one local release folder the owner filled; the
//!    move contacts no network. The daemon and the k5 program are checked
//!    in this process with the update keys
//!    (`k2_release_keys::verify_updater_sig_with`: prehashed, the signed
//!    comment naming this file and version; no minisign is run), plus the
//!    sha256 of the very bytes checked and K5's brand mark; the root helper
//!    with the root-helper keys (`k2_root_proto::sig::verify_signed_build`:
//!    ELF, one build marker equal to the comment), protocol 3 or newer, no
//!    TEST-KEYS build, and its sha256. Those bytes, held in memory, are what
//!    is installed.
//! 2. The server is checked: the system unit (`k2-daemon.service`) runs
//!    K2's daemon as a normal user, K2 at or above [`SERVER_FROM`] answers
//!    its `/boot-status`, nothing of K5 is there yet (a
//!    half-moved server is refused and pointed at its backup), and the
//!    computer is a server by K5's own rule (`server_home::facts_in`).
//!    Every disk the move writes to must have room ([`space`]).
//! 3. A backup is taken before anything changes ([`backup`]): the binaries, the unit and
//!    its drop-ins, the root helper and `daemon.toml` (root only), and a
//!    checked copy of each database under `~/.k2` ([`stores`]), read as the
//!    daemon user and root's from then on.
//! 4. The swap, in order: the exit-77 drop-in (only when missing), a
//!    reload, the root helper, the k5 program, the daemon, the commands
//!    (`k5` and `k2` on PATH run K5's CLI: [`commands`]). The unit keeps
//!    its name and `User=` and is restarted (never stopped).
//! 5. The move waits for K5's `/boot-status` (ready, this brand, this
//!    version) and confirms the home was kept: the decision file is there,
//!    `~/.k2` is the same folder, and there is no `~/.k5`.
//!
//! `--back-to-k2` puts every file the backup saved back as it was, whatever
//! daemon is at ExecStart (a move can stop between any two steps), takes
//! the move's drop-in off, restarts and waits for K2.
//!
//! **Who reads, writes and runs what** (the Steward, 0.47.3).
//! - Every write under the daemon user's home goes through `runuser -u
//!   <user> --` (the binaries at a `~/.local/bin` ExecStart); so do the
//!   reads of the binaries there and of `~/.k2`'s databases (`find`,
//!   `head`, `sqlite3 -init /dev/null`). Root itself reads only
//!   `~/.k2/daemon.port` there, one component at a time without following
//!   a link, and only a regular file; and looks at names (`stat`).
//! - Root writes root's places (the drop-in folder, the root helper, the
//!   backup) only where every folder up to `/` is root's alone, staged
//!   beside the target and renamed over it, never through a link. A binary
//!   outside the home whose folders aren't all root's is written by the
//!   daemon user.
//! - Every program is found in [`FIXED_PATH`] only, by its real path, which
//!   with every folder above it must be root's alone; it runs with an empty
//!   environment but that PATH and `LC_ALL=C`, argv only, stdin from
//!   /dev/null, in a session of its own. This program itself must sit in a
//!   root-only folder, never the ExecStart folder. Nothing in the ExecStart
//!   folder is ever run as root.
//!
//! Debug builds only: `K2_TEST_MOVE_ROOT` (an absolute folder) stands in
//! for `/` for the fixed paths (`/etc/systemd/system`,
//! `/usr/local/libexec`, `/etc/k2-root-helper`, `/var/backups`, `/proc`
//! and the server facts), takes programs from the test's PATH, runs without
//! root (no `runuser`: the test is the daemon user) and also trusts the
//! root-helper TEST key, so `tests/linux/k5_server_move_e2e.sh` plays a
//! server in a temp folder. Release builds have none of it (cfg, not an
//! env check), and `scripts/lib/check-k5-cli.py` refuses a k5 binary that
//! carries the stand-in's name or the TEST key.

use super::install::{exec_path, field, not_own, top_version, version_lt, AtTarget};
use crate::exit::Exit;
use crate::families::get;
use crate::families::setup::jstr;
use crate::out;
use crate::out::json::Value;
use crate::out::pylib::json::loads;
use k2_client::brand::{BRAND_ID, CLI_NAME as CLI, PRODUCT_NAME as PRODUCT};
use k2_client::k5_bridge::{home_choice, server_home};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The product a server moves from, as the lines name it.
pub const FROM_NAME: &str = "K2";
/// The brand mark that product's programs carry.
pub const FROM_MARK: &str = "k2";
/// The unit K2's server provisioning writes (`provision-k2-server.sh`).
pub const DEFAULT_UNIT: &str = "k2-daemon.service";
/// The unit name's prefix K5's server rule takes as "K2's server unit"
/// (`server_home::system_unit_from_cgroup`: `<unit prefix>-daemon*`).
pub const UNIT_STEM: &str = "k2-daemon";
/// The first K5 that keeps a server's home in place (`server_home` landed
/// in 0.47.0): an older daemon would hold beside K2's home for good.
pub const FIRST_KEEPING_VERSION: &str = "0.47.0";
/// Where the backups go, under the root.
pub const BACKUP_BASE: &str = "var/backups/k2-to-k5";
/// The drop-in this move adds when the unit lacks the exit-77 line.
pub const EXIT77_DROPIN: &str = "k5-exit-77.conf";
/// The backup's record.
pub const MOVE_JSON: &str = "move.json";
/// The root helper's place (relative to `/`): `k2_root_proto::paths::HELPER_PATH`.
pub const HELPER_REL: &str = "usr/local/libexec/k2-root-helper";
/// The root helper's caller file (relative to `/`).
pub const DAEMON_TOML_REL: &str = "etc/k2-root-helper/daemon.toml";
/// The test stand-in for `/` (debug builds only: a release build has no
/// such name, `scripts/lib/check-k5-cli.py` checks).
#[cfg(debug_assertions)]
pub const TEST_ROOT_ENV: &str = "K2_TEST_MOVE_ROOT";
/// How long the move waits for the daemon by default (seconds).
pub const DEFAULT_WAIT: u64 = 300;
/// The release's manifest in the folder.
pub const MANIFEST: &str = "daemon-latest.json";

/// Whether `--from-k2` moves a server in this release. Held in 0.47.5
/// (the owner's decision, 12-15: it left `k2` frozen at K2's script and
/// refused user units without saying what to do); open from 0.47.6, with
/// [`commands`] and [`user_units`]. Held, `--from-k2` refuses before it
/// reads or changes anything, `--dry-run` included; `--back-to-k2` is
/// never held. The same in every brand.
/// (`tests/linux/k5_server_move_e2e.sh` reads this line.)
pub const FROM_K2_OPEN: bool = true;

/// The oldest K2 the server move starts from. Not the desktop bridge
/// (`brand/k2-bridge-version.txt`, 0.46.21 since 0.46.20's Mac switch check
/// needed Xcode): a server keeps `~/.k2` in place, so the move reads
/// nothing the bridge added (no successor note, no takeover marker, no
/// handover). 0.46.18 to 0.46.21 have the same ptyd protocol (1), the
/// same `daemon.toml`, `/boot-status` with `productName`. K5's later
/// migrations add tables, nullable or defaulted columns, indexes, triggers
/// on its own new tables and a seed row, and remove or rename nothing an
/// older K2 reads; the older runners skip names they don't know, so a K2
/// put back by `--back-to-k2` runs on them, as 0.46.21 does (reviewed
/// against v0.46.18 and v0.46.19). A K2 before 0.46.18 updates first.
/// (`tests/linux/k5_server_move_e2e.sh` reads this line.)
pub const SERVER_FROM: &str = "0.46.18";

/// The backup, and what a failed one leaves (nothing).
mod backup;
/// `--from-k2`'s commands: `k5` and `k2` on PATH after the move.
mod commands;
/// A K2 run by a systemd user unit: refused, with the next step.
mod user_units;
/// The App engine of the release, staged for the new daemon.
mod engine;
/// `--back-to-k2`: the kernel checks unloaded before an older root helper.
mod kernel_checks;
/// The backup keeps the tunnel certificate and key from before the move.
mod tunnel_files;
/// The skin gateways: stopped before the restart, back from the new binary.
mod gateways;
/// Ctrl-C, a closed terminal and a kill while the move writes.
mod interrupt;
/// What the move has done so far, on disk.
mod progress;
/// The backup's record, and whose each part of the server is now.
mod record;
/// A move that stopped after the daemon was in place, finished.
mod resume;
/// Free disk space, checked before anything is written.
mod space;
/// The databases under K2's home.
mod stores;

/// The refusal while `--from-k2` is held ([`FROM_K2_OPEN`]).
pub fn held_lines() -> Vec<String> {
    vec![
        format!("Moving a Linux server to {PRODUCT} with --from-k2 comes in 0.47.6."),
        format!("Until then the server keeps working as it is, and {PRODUCT} apps connect to it."),
        "Nothing was changed.".to_string(),
    ]
}

/// `Some(the refusal)` when the words ask for `--from-k2` (not its help)
/// while it is held: [`run`] answers this before anything else.
pub fn held(rest: &[&str]) -> Option<Vec<String>> {
    let help = rest.iter().any(|w| matches!(*w, "-h" | "--help"));
    (!FROM_K2_OPEN && !help && rest.contains(&"--from-k2")).then(held_lines)
}

/// The usage, for agents and people (`k5 daemon install --from-k2 --help`).
/// While `--from-k2` is held, the page starts with the refusal's words.
pub fn help() -> String {
    let held_note = if FROM_K2_OPEN {
        String::new()
    } else {
        let l = held_lines();
        format!(
            "{}
{}
  In this release --from-k2 refuses and changes nothing, --dry-run too.
  --back-to-k2 works as below, for a server moved by an earlier release.

",
            l[0], l[1]
        )
    };
    format!(
        "{held_note}Usage: {CLI} daemon install --from-k2 <release folder> [--unit <name>]
                          [--backup-dir <dir> | --backup-done <path>]
                          [--wait <seconds>] [--dry-run]
       {CLI} daemon install --back-to-k2 <backup folder> [--wait <seconds>] [--dry-run]

  Move a headless Linux server from K2 ({SERVER_FROM} or newer) to {PRODUCT}, in place,
  and back. Run it as root on the server, with {PRODUCT}'s own {CLI} program
  (k5-cli-linux-<arch> from the release folder), from a folder only root can
  write (under /root): a program run as root never runs from a folder anyone
  else may change.

  Why a flag of daemon install: it installs {PRODUCT}'s daemon where K2's systemd
  unit runs it, with the same signature checks as daemon install. Plain
  daemon install still refuses to replace another product's daemon, so this
  happens only when --from-k2 asks for it.

  The release folder holds, for this computer's <arch> (x86_64 or aarch64):
    daemon-latest.json                  (the version, the daemon's sha256)
    k2-daemon-linux-<arch>       + .sig2
    k5-cli-linux-<arch>          + .sig2 + .sha256
    k2-root-helper-linux-<arch>  + .sig  + .sha256
    k2-app-engine-linux-<arch>   + .sig  (optional: the App engine, for a
                                        server that runs Apps in containers)
  The move reads only that folder: it contacts no network. Without the App
  engine in it, {PRODUCT} downloads that after the move.

  What --from-k2 does, in order. Nothing changes until every check passes:
    1. Checks the files: the daemon and the {CLI} program signed by an update
       key for exactly that file and version, their sha256, and {PRODUCT}'s
       brand mark in both; the root helper signed by a root-helper key, its
       build marker equal to the signed comment, its sha256; the App engine,
       when it is there, the same way.
    2. Checks the server, and says which fact failed: the system unit runs
       K2's daemon as a normal user (User=), from <dir>/k2-daemon (a daemon
       run by a systemd user unit, install-daemon.sh's, is refused with what
       to do); K2 {SERVER_FROM} or newer answers on its /boot-status; no user unit
       competes (enabled or running: a stale file is left, said and recorded);
       /usr/local/bin is root's alone; ~/.k2 is a real folder and
       there is no ~/.k5; nothing of {PRODUCT} is there yet
       (a half-moved server is pointed at its backup); and this is a server by
       {PRODUCT}'s rule (no K2 or {PRODUCT} desktop app, no display, K2's server
       unit or no display manager). Each disk the move writes to must have
       room for all of it, with space left for the running server: too little
       is refused, with both numbers and what to free.
    3. Backs up, to /var/backups/k2-to-k5/<time>/ (root only): the daemon and
       {CLI} binaries, the unit and its drop-ins, the root helper, daemon.toml,
       the commands it changes, and move.json (where each came from, with its
       sha256); and a copy of every database under ~/.k2 (four folders
       deep) in <backup>/db/, read as the daemon user: a sqlite .backup that
       passes integrity_check, or, for Threads and live documents (*.redb),
       a copy whose every page's checksum matches;
       and the tunnel certificate and key in <backup>/tunnel/.
       --backup-done <path> names a backup of ~/.k2 you made instead (needed
       without sqlite3). A backup that fails is deleted (only the folder this
       run made), and nothing has changed.
    4. Adds RestartPreventExitStatus=77 as a drop-in if the unit lacks it,
       replaces the root helper, then the {CLI} program and the daemon at the
       unit's ExecStart path (as the daemon user under its home). The unit
       keeps its name and User=. No user unit is written.
       Then the commands: /usr/local/bin/{CLI} becomes {PRODUCT}'s CLI (root's
       when a root helper is installed, else owned as the old k2 was),
       /usr/local/bin/k2 a link to {CLI}, and a copy of the CLI the daemon user owns
       at ~/.local/bin/k2 or ~/.local/bin/{CLI} a link to /usr/local/bin/{CLI}
       (as the daemon user). Each is saved in the backup first.
       The App engine, where {PRODUCT} installs it from at its first start; Apps
       run on the current one until then.
    5. Stops each skin gateway (k2-daemon --skin-gateway, a --skin site's
       helper that outlives restarts), restarts the unit (never stops it),
       waits for /boot-status: ready, {PRODUCT}, the release's version, and
       checks each gateway runs again from the new daemon.
    6. Confirms {PRODUCT} kept the home: keep-k2-home.json in
       ~/.local/state/dev.k5.app/, ~/.k2 the same folder (nothing moved or
       linked), no ~/.k5.

  Cut off partway (a power cut, a kill), run the same command again: it does
  what isn't done yet, or names the --back-to-k2 command to run first.

  --back-to-k2 <backup folder> undoes it, from any point a move stopped at:
  checks every saved file against move.json, puts back each one that differs
  (unit and drop-ins, root helper, {CLI} program, daemon, the k2 and {CLI}
  commands) and says so, takes the exit-77 drop-in off if the move added it,
  restarts, waits for K2's version, and checks every file is as the backup
  has it. Nothing moved, so this is a binary swap: the daemon put back
  ignores keep-k2-home.json and runs on a database {PRODUCT} changed ({PRODUCT}'s
  migrations remove nothing it reads). The database copies stay in
  <backup>/db/: they don't hold what {PRODUCT} wrote after the move.
  Short of disk space it changes nothing and says what to free. If it stops
  partway, it says what state the server is in and what to run next.

  --unit         the K2 daemon's system unit (default {DEFAULT_UNIT})
  --backup-dir   where the backup goes (default /var/backups/k2-to-k5/<time>)
  --backup-done  your own backup of ~/.k2 (a path that exists); skips the
                 database copies
  --wait         seconds to wait for the daemon to answer (default {DEFAULT_WAIT})
  --dry-run      check everything and print the plan; change nothing

  Exit: 0 done (or already done), 1 refused or failed (the lines say why,
  and after a change, the exact command that goes back), 2 usage.
  More: {CLI} study server-move
"
    )
}

/// `--from-k2`'s words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FromOpts {
    pub dir: String,
    pub unit: String,
    pub backup_dir: Option<String>,
    pub backup_done: Option<String>,
    pub wait: u64,
    pub dry_run: bool,
}

/// `--back-to-k2`'s words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackOpts {
    pub dir: String,
    pub wait: u64,
    pub dry_run: bool,
}

/// A path the owner typed, as an absolute one: a relative path is taken from
/// the folder the owner runs the move in, once, here. Everything after this
/// works with the absolute path (the programs the move runs start in `/`).
pub fn absolute_path(p: &str) -> Step<String> {
    match std::path::absolute(p).map(|a| a.into_os_string().into_string()) {
        Ok(Ok(a)) => Ok(a),
        Ok(Err(_)) => Err(vec![format!("{p}: the folder the move is run from has an odd name. Give the absolute path. Nothing was changed.")]),
        Err(e) => Err(vec![format!("{p}: can't make it an absolute path ({e}). Give the absolute path. Nothing was changed.")]),
    }
}

impl FromOpts {
    /// These words with every path absolute.
    fn resolved(&self) -> Step<FromOpts> {
        let opt = |p: &Option<String>| p.as_deref().map(absolute_path).transpose();
        Ok(FromOpts { dir: absolute_path(&self.dir)?, backup_dir: opt(&self.backup_dir)?, backup_done: opt(&self.backup_done)?, ..self.clone() })
    }
}

impl BackOpts {
    /// These words with the path absolute.
    fn resolved(&self) -> Step<BackOpts> {
        Ok(BackOpts { dir: absolute_path(&self.dir)?, ..self.clone() })
    }
}

/// What the words after `install` ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Words {
    From(FromOpts),
    Back(BackOpts),
    Help,
    /// A usage error: the line, exit 2.
    Usage(String),
}

/// Whether the words after `install` ask for a move (either flag, anywhere).
pub fn asks(rest: &[&str]) -> bool {
    rest.iter().any(|w| matches!(*w, "--from-k2" | "--back-to-k2"))
}

/// Reads the words after `install` (one of them is `--from-k2` or
/// `--back-to-k2`).
pub fn parse(rest: &[&str]) -> Words {
    if rest.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return Words::Help;
    }
    let (mut from, mut back, mut unit, mut bdir, mut bdone, mut wait) = (None, None, None, None, None, None);
    let mut dry = false;
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i];
        match w {
            "--from-k2" | "--back-to-k2" | "--unit" | "--backup-dir" | "--backup-done" | "--wait" => {
                let Some(v) = rest.get(i + 1).filter(|v| !v.is_empty() && !v.starts_with("--")) else {
                    return Words::Usage(format!("Error: {w} takes a value"));
                };
                let slot = match w {
                    "--from-k2" => &mut from,
                    "--back-to-k2" => &mut back,
                    "--unit" => &mut unit,
                    "--backup-dir" => &mut bdir,
                    "--backup-done" => &mut bdone,
                    _ => &mut wait,
                };
                if slot.is_some() {
                    return Words::Usage(format!("Error: {w} is given twice"));
                }
                *slot = Some(v.to_string());
                i += 2;
            }
            "--dry-run" => {
                dry = true;
                i += 1;
            }
            _ => {
                return Words::Usage(format!(
                    "{CLI} daemon install: {w} doesn't go with --from-k2 or --back-to-k2 (see {CLI} daemon install --from-k2 --help)"
                ))
            }
        }
    }
    let wait = match wait {
        None => DEFAULT_WAIT,
        Some(t) => match t.parse::<u64>() {
            Ok(n) if (1..=3600).contains(&n) => n,
            _ => return Words::Usage(format!("Error: --wait takes seconds, 1 to 3600 (got {t})")),
        },
    };
    match (from, back) {
        (Some(_), Some(_)) => Words::Usage("Error: --from-k2 and --back-to-k2 are two different moves: give one".into()),
        (Some(dir), None) => {
            if bdir.is_some() && bdone.is_some() {
                return Words::Usage("Error: --backup-dir and --backup-done: give one (--backup-done means you made the backup)".into());
            }
            let unit = unit.unwrap_or_else(|| DEFAULT_UNIT.to_string());
            let unit = if unit.ends_with(".service") { unit } else { format!("{unit}.service") };
            Words::From(FromOpts { dir, unit, backup_dir: bdir, backup_done: bdone, wait, dry_run: dry })
        }
        (None, Some(dir)) => {
            for (flag, v) in [("--unit", &unit), ("--backup-dir", &bdir), ("--backup-done", &bdone)] {
                if v.is_some() {
                    return Words::Usage(format!("Error: {flag} goes with --from-k2; --back-to-k2 reads everything from the backup's move.json"));
                }
            }
            Words::Back(BackOpts { dir, wait, dry_run: dry })
        }
        (None, None) => Words::Help,
    }
}

/// `k5 daemon install --from-k2 …` / `--back-to-k2 …`: the words after
/// `install`.
pub fn run(rest: &[&str]) -> Exit {
    if let Some(lines) = held(rest) {
        return finish(Err(lines));
    }
    match parse(rest) {
        Words::Help => match out::stdout_line(help().trim_end_matches('\n')) {
            Ok(()) => Exit::Ok,
            Err(e) => out::after_stdout_error(&e),
        },
        Words::Usage(line) => {
            out::stderr_line(&line);
            Exit::Usage
        }
        Words::From(o) => finish(o.resolved().and_then(|o| from_k2(&o))),
        Words::Back(o) => finish(o.resolved().and_then(|o| back_to_k2(&o))),
    }
}

/// A refusal or failure: its lines, exit 1.
type Step<T> = Result<T, Vec<String>>;

fn finish(r: Step<()>) -> Exit {
    match r {
        Ok(()) => Exit::Ok,
        Err(lines) => {
            for l in &lines {
                out::stderr_line(l);
            }
            Exit::Error
        }
    }
}

fn say(line: &str) {
    // A broken stdout must not stop a move halfway: its lines are a report.
    let _ = out::stdout_line(line);
}

// ── Refusals (each a pure function; the tests hold every one) ───────────

/// The move needs root (it writes the unit's drop-in, the root helper and
/// the backup, and runs commands as the daemon user).
pub fn not_root_lines() -> Vec<String> {
    vec![
        format!("{CLI} daemon install --from-k2 runs as root: it writes the unit's drop-in folder, the root helper and a root-only backup, and runs the daemon user's steps with runuser."),
        format!("Run it again with sudo (sudo {} daemon install --from-k2 <release folder>). Nothing was changed.", prog()),
    ]
}

/// Off Linux: K5 reaches a Mac or a Windows computer only as the desktop
/// app, whose first screen asks.
pub fn not_linux_lines() -> Vec<String> {
    vec![
        "--from-k2 moves a Linux server. A Mac or a Windows computer moves to K5 through K2's Upgrade to K5 button.".to_string(),
        "Nothing was changed.".to_string(),
    ]
}

/// The unit's name must be one K5's server rule counts as K2's server unit.
pub fn check_unit_name(unit: &str) -> Step<()> {
    let body = unit.strip_suffix(".service").unwrap_or("");
    let ok = body.starts_with(UNIT_STEM)
        && !unit.contains('@')
        && unit.len() <= 64
        && body.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if ok {
        Ok(())
    } else {
        Err(vec![
            format!("--unit {unit}: the move takes K2's server unit, {UNIT_STEM}*.service (not a template, plain characters)."),
            format!("{PRODUCT}'s daemon keeps a server's home only under that name (or with no display manager). Nothing was changed."),
        ])
    }
}

/// The unit must be loaded, run K2's daemon as a normal user, and be
/// running now.
pub fn check_unit_state(unit: &str, load: &str, user: &str, active: &str, pid: &str) -> Step<()> {
    if load != "loaded" {
        return Err(vec![
            format!("There is no system unit {unit} on this computer (LoadState={load})."),
            "The move takes a K2 server set up with a systemd system unit (provision-k2-server.sh). For another unit name: --unit <name>. Nothing was changed.".to_string(),
        ]);
    }
    if user.is_empty() || user == "root" || user == "0" {
        return Err(vec![
            format!("The system unit {unit} runs its daemon as root (User={user}), not as a normal user."),
            "K2's server layout runs it as its own user (User=k2), with the K2 home in that user's home. The move doesn't change a unit's user. Nothing was changed.".to_string(),
        ]);
    }
    if active != "active" || pid.is_empty() || pid == "0" {
        return Err(vec![
            format!("K2's daemon isn't running under {unit} (ActiveState={active}, MainPID={pid})."),
            format!("Start it (systemctl start {unit}), check it answers (k2 daemon status), and run the move again: it reads the running daemon's version first. Nothing was changed."),
        ]);
    }
    Ok(())
}

/// The daemon user's name, as the move passes it to `runuser`.
pub fn check_user_name(user: &str) -> Step<()> {
    let b = user.as_bytes();
    let ok = !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_lowercase() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(vec![format!("The unit's User={user} isn't a plain user name. Nothing was changed.")])
    }
}

/// The unit's ExecStart must be K2's daemon binary by its file name, at an
/// absolute path.
pub fn check_exec(exec: &str) -> Step<()> {
    let ok = exec.starts_with('/') && Path::new(exec).file_name().is_some_and(|n| n == "k2-daemon");
    if ok {
        Ok(())
    } else {
        Err(vec![
            format!("The unit's ExecStart= runs {exec}, not <dir>/k2-daemon."),
            format!("{PRODUCT}'s daemon looks for its helpers beside k2-daemon; the move replaces only that name. Nothing was changed."),
        ])
    }
}

/// The unit's `HOME` (when it sets one) must be the user record's home: K5's
/// daemon decides its home from the first, the move checks the second.
pub fn check_home(unit_home: Option<&str>, passwd_home: &str) -> Step<()> {
    match unit_home {
        Some(h) if h.trim_end_matches('/') != passwd_home.trim_end_matches('/') => Err(vec![
            format!("The unit sets HOME={h}, but the user's home is {passwd_home}."),
            format!("{PRODUCT}'s daemon decides where its home is from both; make them the same first. Nothing was changed."),
        ]),
        _ => Ok(()),
    }
}

/// A user unit for the daemon beside the system unit: two supervisors.
pub fn competing_unit_lines(path: &str, unit: &str) -> Vec<String> {
    vec![
        format!("A user unit for the daemon is here too ({path}), beside the system unit {unit}."),
        "Two supervisors would start two daemons on one home. Disable and remove the user unit (the system unit is the server's), then run the move again. Nothing was changed.".to_string(),
    ]
}

/// The server rule (`server_home`): refused with the fact that decided it.
pub fn check_server(facts: &server_home::ServerFacts) -> Step<()> {
    if facts.is_server() {
        return Ok(());
    }
    let why = if !facts.linux {
        "this isn't Linux".to_string()
    } else if let Some(p) = &facts.desktop_app {
        format!("a K2 or {PRODUCT} desktop app is installed ({})", p.display())
    } else if let Some(d) = facts.display {
        format!("{d} is set in the daemon's environment")
    } else if let Some(p) = &facts.display_manager {
        format!("a display manager is enabled ({}) and the daemon isn't run by K2's server unit", p.display())
    } else {
        "the facts say desktop".to_string()
    };
    Err(vec![
        format!("This computer isn't a server by {PRODUCT}'s rule: {why}."),
        format!("({})", facts.describe()),
        format!("On a desktop {PRODUCT}'s daemon waits for the app's first screen (Switch from K2, or Start fresh), so the move would leave the daemon stopped. Use K2's Upgrade to {PRODUCT} there. Nothing was changed."),
    ])
}

/// The running daemon: K2 at or above `min_from` ([`SERVER_FROM`]), not
/// already this product.
pub fn check_running(product: &str, version: &str, min_from: &str) -> Step<()> {
    if product == PRODUCT {
        return Err(vec![format!("The running daemon is already {PRODUCT} {version}. Nothing to move; {CLI} update keeps it current.")]);
    }
    if version.is_empty() || version_lt(version, min_from) {
        let v = if version.is_empty() { "<unknown>" } else { version };
        return Err(vec![
            format!("The running daemon is K2 {v}; the move starts from K2 {min_from} or newer."),
            format!("Update K2 first. {} Then run the move again. Nothing was changed.", update_k2_line()),
        ]);
    }
    Ok(())
}

/// How a K2 server gets the last K2 (K2's own `k2 update` downloads
/// nothing: it shows the newest version and its page).
pub fn update_k2_line() -> String {
    format!("In the {FROM_NAME} app, connected to this server: Settings, General, Check for updates, Upgrade server, then Install & restart. Or on the server, with {FROM_NAME}'s own installer (install-daemon.sh): {CLI} study server-move has the commands under UPDATE {FROM_NAME}.")
}

/// What sits at ExecStart must be K2's daemon (mark `k2`, or none for the
/// K2s before the marks), never another product's.
/// `back`: the command that goes back (this program, the newest backup).
pub fn check_old_daemon(exec: &str, at: &AtTarget, back: &str) -> Step<()> {
    match at {
        AtTarget::Foreign(found) if found == "k2" || found == "none" => Ok(()),
        AtTarget::Foreign(found) => Err(vec![format!("{exec} is another product's daemon (brand mark: {found}), not K2's. The move replaces only K2's. Nothing was changed.")]),
        AtTarget::Own => Err(vec![
            format!("{exec} is already {PRODUCT}'s daemon, but the unit still runs K2's."),
            format!("A move stopped before its restart. Go back first ({back}), then run the move again. Nothing was changed."),
        ]),
        AtTarget::Absent => Err(vec![format!("There is no daemon at the unit's ExecStart ({exec}). Nothing was changed.")]),
        AtTarget::Unreadable(e) => Err(vec![format!("Couldn't read {exec} to check whose daemon it is: {e}. Nothing was changed.")]),
    }
}

/// The release's version: a K5 that keeps a server's home.
pub fn check_release_version(mver: &str) -> Step<()> {
    if mver.is_empty() || version_lt(mver, FIRST_KEEPING_VERSION) {
        let v = if mver.is_empty() { "<none>" } else { mver };
        return Err(vec![
            format!("{MANIFEST} says version {v}: not a {PRODUCT} release that keeps a server's home ({FIRST_KEEPING_VERSION} or newer)."),
            format!("Download {PRODUCT}'s release files into the folder ({CLI} study server-move). Nothing was changed."),
        ]);
    }
    Ok(())
}

/// K2's home here: a real `~/.k2` K5 can keep, nothing chosen otherwise,
/// and no `~/.k5`.
pub fn check_homes(k2_home: &Path, keepable: bool, choice: home_choice::HomeChoice, k5_there: bool, k5_home: &Path) -> Step<()> {
    if !keepable {
        return Err(vec![format!(
            "{} isn't a K2 home {PRODUCT} can keep in place (not a folder, a dangling link, or a link into ~/.k5). Nothing was changed.",
            k2_home.display()
        )]);
    }
    if k5_there {
        return Err(vec![
            format!("{} exists: this user already has a {PRODUCT} home of its own.", k5_home.display()),
            format!("The move keeps {} in place and must leave no ~/.k5 beside it. Move ~/.k5 away (or remove it) first. Nothing was changed.", k2_home.display()),
        ]);
    }
    match choice {
        home_choice::HomeChoice::Undecided | home_choice::HomeChoice::Kept => Ok(()),
        other => Err(vec![format!("{PRODUCT}'s home rule reads {other:?} for this user, not K2's home to keep. Nothing was changed.")]),
    }
}

/// Whether `systemctl show -p RestartPreventExitStatus`'s value holds 77.
pub fn has_exit_77(value: &str) -> bool {
    value.split_whitespace().any(|t| t == "77")
}

/// The drop-in that adds the exit-77 line.
pub fn exit77_dropin_text() -> String {
    format!(
        "# Written by {CLI} daemon install --from-k2: exit 77 means {PRODUCT}'s daemon stopped\n# for good (it waits for a person); systemd must not restart it.\n[Service]\nRestartPreventExitStatus=77\n"
    )
}

/// A path the move passes inside a sqlite3 dot command or keeps in its
/// record: printable, no quote, no backslash.
pub fn plain_path(p: &str) -> bool {
    !p.is_empty() && p.bytes().all(|b| (0x20..0x7f).contains(&b) && b != b'\'' && b != b'"' && b != b'\\')
}

/// `<time>` of a backup folder: UTC, `YYYYMMDDTHHMMSSZ`.
pub fn stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// `systemctl show`'s `Key=Value` lines.
pub fn show_map(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim().to_string(), v.to_string())).collect()
}

fn show_get<'a>(m: &'a [(String, String)], k: &str) -> &'a str {
    m.iter().rev().find(|(key, _)| key == k).map(|(_, v)| v.as_str()).unwrap_or("")
}

/// `Environment=`'s assignments (space separated, double quotes group).
pub fn env_assignments(value: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut words = Vec::new();
    for c in value.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    for w in words {
        if let Some((k, v)) = w.split_once('=') {
            out.push((k.to_string(), v.to_string()));
        }
    }
    out
}

/// The first whitespace word of a `.sha256` file.
pub fn sha_word(text: &str) -> &str {
    text.split_whitespace().next().unwrap_or("")
}

// ── The machine ─────────────────────────────────────────────────────────

/// The only `PATH` the move looks programs up in, and the only one any
/// program it runs gets (the Steward, 0.47.3): never the caller's.
pub const FIXED_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

/// The oldest root-helper protocol the move installs (install-root-helper.sh's
/// MIN_PROTOCOL: the first that updates itself).
pub const HELPER_MIN_PROTOCOL: u32 = 3;

/// Where and how the move runs.
struct Ctx {
    /// `/`, or the test stand-in.
    root: PathBuf,
    /// A debug build under the test stand-in.
    test: bool,
    /// This process's uid: root (0) on a real box.
    me: u32,
    /// [`FIXED_PATH`], or (test stand-in) the test's own.
    path: String,
}

impl Ctx {
    fn new() -> Ctx {
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        #[cfg(debug_assertions)]
        if let Some(r) = std::env::var_os(TEST_ROOT_ENV) {
            let r = PathBuf::from(r);
            assert!(r.is_absolute(), "{TEST_ROOT_ENV} must be an absolute folder: {}", r.display());
            let path = std::env::var("PATH").unwrap_or_else(|_| FIXED_PATH.to_string());
            return Ctx { root: r, test: true, me, path };
        }
        Ctx { root: PathBuf::from("/"), test: false, me, path: FIXED_PATH.to_string() }
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.root.join(rel.trim_start_matches('/'))
    }

    /// The root-helper keys this build trusts. A debug build under the test
    /// stand-in also trusts the TEST key; a release build has no such code.
    fn helper_keys(&self) -> Vec<k2_root_proto::keys::TrustedKey> {
        #[allow(unused_mut)]
        let mut keys = k2_root_proto::keys::RELEASE_KEYS.to_vec();
        #[cfg(debug_assertions)]
        if self.test {
            keys.push(k2_root_proto::keys::TEST_KEY);
        }
        keys
    }

    /// The update keys this build trusts (daemon install's), plus, debug
    /// builds under the test stand-in only, the TEST key.
    fn update_keys(&self) -> Vec<k2_release_keys::TrustedKey> {
        #[allow(unused_mut)]
        let mut keys = k2_release_keys::UPDATER_KEYS.to_vec();
        #[cfg(debug_assertions)]
        if self.test {
            let t = k2_root_proto::keys::TEST_KEY;
            keys.push(k2_release_keys::TrustedKey { role: t.role, key_id: t.key_id, public_key_b64: t.public_key_b64 });
        }
        keys
    }

    /// A program by name, from [`FIXED_PATH`] only, as its real path, which
    /// with every folder above it must be root's alone (anything the move
    /// runs as root comes from there). The test stand-in: the test's PATH,
    /// unchecked.
    fn tool(&self, name: &str) -> Result<PathBuf, String> {
        for dir in self.path.split(':').filter(|d| d.starts_with('/')) {
            let p = Path::new(dir).join(name);
            let Ok(m) = std::fs::metadata(&p) else { continue };
            if !m.is_file() || m.permissions().mode() & 0o111 == 0 {
                continue;
            }
            if self.test {
                return Ok(p);
            }
            let real = std::fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            root_chain(&real, Path::new("/"), 0).map_err(|e| format!("{name} ({}): {e}", real.display()))?;
            return Ok(real);
        }
        Err(format!("{name} isn't installed (looked in {})", self.path))
    }
}

/// `p` and every folder above it, up to and including `stop` (or `/`):
/// not a link, owned by `uid`, writable by no group or other.
pub fn root_chain(p: &Path, stop: &Path, uid: u32) -> Result<(), String> {
    let mut at = Some(p);
    while let Some(a) = at {
        let m = std::fs::symlink_metadata(a).map_err(|e| format!("{}: {e}", a.display()))?;
        if m.file_type().is_symlink() || m.uid() != uid || m.mode() & 0o022 != 0 {
            return Err(format!(
                "{} isn't root's alone (a link, owner uid {}, or mode {:o})",
                a.display(),
                m.uid(),
                m.mode() & 0o7777
            ));
        }
        if a == stop {
            break;
        }
        at = a.parent();
    }
    Ok(())
}

/// This program, as the move's lines name it (the exact command to run).
fn prog() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "./k5-cli-linux-<arch>".to_string())
}

/// The daemon user.
#[derive(Debug, Clone)]
struct User {
    name: String,
    uid: u32,
    gid: u32,
    home: PathBuf,
}

/// A command's result.
struct Ran {
    ok: bool,
    out: Vec<u8>,
    err: String,
}

impl Ran {
    fn failed(err: String) -> Ran {
        Ran { ok: false, out: Vec::new(), err }
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).trim_end_matches('\n').to_string()
    }
    fn why(&self) -> String {
        let e = self.err.trim();
        if e.is_empty() {
            "it failed".to_string()
        } else {
            e.lines().last().unwrap_or(e).to_string()
        }
    }
}

/// Runs `exe` (an absolute path) with `args` as argv, never a shell: an
/// empty environment but [`Ctx::path`] and `LC_ALL=C`, stdin from
/// /dev/null, in a session of its own (no controlling terminal: nothing it
/// or a `runuser` child does can push keys into the owner's terminal), in
/// the folder `/`: the owner runs the move from a folder only root can
/// enter (/root/k5-<version>), and a program run as the daemon user must be
/// able to enter the folder it starts in (`find` fails when it can't).
fn exec(ctx: &Ctx, exe: &Path, args: &[&str]) -> Ran {
    exec_into(ctx, exe, args, Stdio::piped())
}

/// [`exec`], its stdout to `out` (a file takes it whole; [`Ran::out`] is
/// empty then).
fn exec_into(ctx: &Ctx, exe: &Path, args: &[&str], out: Stdio) -> Ran {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(exe);
    c.args(args).env_clear().env("PATH", &ctx.path).env("LC_ALL", "C").stdin(Stdio::null()).stdout(out).stderr(Stdio::piped()).current_dir("/");
    // SAFETY: setsid is async-signal-safe, takes no arguments and touches no
    // memory of this process.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match c.output() {
        Ok(o) => Ran { ok: o.status.success(), out: o.stdout, err: String::from_utf8_lossy(&o.stderr).into_owned() },
        Err(e) => Ran::failed(format!("{}: {e}", exe.display())),
    }
}

/// A program from [`Ctx::tool`], run as root.
fn run_root(ctx: &Ctx, name: &str, args: &[&str]) -> Ran {
    match ctx.tool(name) {
        Ok(exe) => exec(ctx, &exe, args),
        Err(e) => Ran::failed(e),
    }
}

/// A program from [`Ctx::tool`], run as the daemon user: `runuser -u
/// <user> -- <absolute path> args…`. Under the test stand-in (not root)
/// the test is the daemon user, so as is.
fn as_user(ctx: &Ctx, user: &User, name: &str, args: &[&str]) -> Ran {
    as_user_to(ctx, user, name, args, Stdio::piped())
}

/// [`as_user`], its stdout into `out`: a file root opened, which the daemon
/// user writes only through this one program.
fn as_user_into(ctx: &Ctx, user: &User, name: &str, args: &[&str], out: std::fs::File) -> Ran {
    as_user_to(ctx, user, name, args, Stdio::from(out))
}

fn as_user_to(ctx: &Ctx, user: &User, name: &str, args: &[&str], out: Stdio) -> Ran {
    let exe = match ctx.tool(name) {
        Ok(p) => p,
        Err(e) => return Ran::failed(e),
    };
    if ctx.test && ctx.me != 0 {
        return exec_into(ctx, &exe, args, out);
    }
    let exe_s = exe.to_string_lossy().into_owned();
    let mut all = vec!["-u", user.name.as_str(), "--", exe_s.as_str()];
    all.extend_from_slice(args);
    match ctx.tool("runuser") {
        Ok(r) => exec_into(ctx, &r, &all, out),
        Err(e) => Ran::failed(e),
    }
}

fn systemctl(ctx: &Ctx, args: &[&str]) -> Ran {
    run_root(ctx, "systemctl", args)
}

/// sha256, hex, of bytes already in hand (never a second read).
pub fn sha_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Reads a regular file of root's own without following a link at its name.
fn read_plain(p: &Path) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut v = Vec::new();
    f.read_to_end(&mut v)?;
    Ok(v)
}

/// Root reads `rel` (plain names) below `base` (the daemon user's home):
/// each component opened with O_NOFOLLOW from the one before (a link
/// anywhere below `base` is refused), the last without blocking, and only
/// a regular file is read (a FIFO or a device at the name is refused at
/// once). At most `max` bytes.
pub fn read_below(base: &Path, rel: &[&str], max: u64) -> Result<Vec<u8>, String> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let shown = || format!("{}/{}", base.display(), rel.join("/"));
    let cbase = CString::new(base.as_os_str().as_bytes()).map_err(|_| format!("{}: a NUL in the path", base.display()))?;
    // SAFETY: a NUL-terminated path; the descriptor is owned right after.
    let fd = unsafe { libc::open(cbase.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(format!("{}: {}", base.display(), std::io::Error::last_os_error()));
    }
    // SAFETY: fd was just opened and nothing else owns it.
    let mut cur = unsafe { OwnedFd::from_raw_fd(fd) };
    for (i, name) in rel.iter().enumerate() {
        if name.is_empty() || name.contains('/') || *name == ".." || *name == "." {
            return Err(format!("{}: not a plain name ({name:?})", shown()));
        }
        let last = i + 1 == rel.len();
        let cn = CString::new(*name).map_err(|_| format!("{}: a NUL in the name", shown()))?;
        let kind = if last { libc::O_NONBLOCK | libc::O_NOCTTY } else { libc::O_DIRECTORY };
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | kind;
        // SAFETY: a valid directory descriptor and a NUL-terminated name.
        let f = unsafe { libc::openat(cur.as_raw_fd(), cn.as_ptr(), flags) };
        if f < 0 {
            return Err(format!("{}: {}", shown(), std::io::Error::last_os_error()));
        }
        // SAFETY: f was just opened and nothing else owns it.
        cur = unsafe { OwnedFd::from_raw_fd(f) };
    }
    let file = std::fs::File::from(cur);
    let m = file.metadata().map_err(|e| format!("{}: {e}", shown()))?;
    if !m.is_file() {
        return Err(format!("{}: not a regular file", shown()));
    }
    let mut v = Vec::new();
    file.take(max).read_to_end(&mut v).map_err(|e| format!("{}: {e}", shown()))?;
    Ok(v)
}

/// Writes a new file (never through a link, never over one), `mode`.
fn write_new(p: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(p)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
}

/// Root replaces a file in root's own folder: staged beside it, renamed over.
fn root_replace(dst: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let (Some(dir), Some(name)) = (dst.parent(), dst.file_name()) else {
        return Err(format!("{}: no folder", dst.display()));
    };
    std::fs::create_dir_all(dir).map_err(|e| format!("make {}: {e}", dir.display()))?;
    let stage = dir.join(format!(".{}.k5-move", name.to_string_lossy()));
    let _ = std::fs::remove_file(&stage);
    write_new(&stage, bytes, mode).map_err(|e| format!("write {}: {e}", stage.display()))?;
    std::fs::rename(&stage, dst).map_err(|e| {
        let _ = std::fs::remove_file(&stage);
        format!("rename to {}: {e}", dst.display())
    })?;
    sync_folder(dir);
    Ok(())
}

/// The folder's own entries reach the disk: a rename in it holds through a
/// power cut (the file's bytes were synced before the rename).
fn sync_folder(dir: &Path) {
    if let Ok(f) = std::fs::File::open(dir) {
        let _ = f.sync_all();
    }
}

/// A place root may make folders in: every existing folder above it, up to
/// `/` (the test stand-in: up to it), is a real folder owned by root (this
/// process) that no one else may write.
fn root_place(ctx: &Ctx, p: &Path) -> Result<(), String> {
    let mut at = p.parent();
    while let Some(a) = at {
        match std::fs::symlink_metadata(a) {
            Ok(_) => return root_chain(a, &ctx.root, ctx.me).map_err(|e| format!("{e}: it must be a folder owned by root that no one else may write")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => at = a.parent(),
            Err(e) => return Err(format!("{}: {e}", a.display())),
        }
    }
    Err("no existing folder above it".to_string())
}

/// Who writes a binary's place. Anywhere under the daemon user's home: the
/// daemon user, always. Elsewhere: root only when the folder and every
/// folder above it are root's alone (and the file, if there, is root's and
/// no link); otherwise the daemon user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    User,
    Root,
}

fn writer_for(ctx: &Ctx, user: &User, dst: &Path) -> Result<Writer, String> {
    let dir = dst.parent().ok_or_else(|| format!("{}: no folder", dst.display()))?;
    if let Ok(m) = std::fs::symlink_metadata(dst) {
        if m.file_type().is_symlink() {
            return Err(format!("{} is a link; the move replaces only a plain file", dst.display()));
        }
        if !m.is_file() {
            return Err(format!("{} isn't a regular file", dst.display()));
        }
    }
    if dst.starts_with(&user.home) {
        return Ok(Writer::User);
    }
    let root_file = std::fs::symlink_metadata(dst).map(|m| m.uid() == ctx.me).unwrap_or(true);
    if root_file && root_chain(dir, &ctx.root, ctx.me).is_ok() {
        return Ok(Writer::Root);
    }
    Ok(Writer::User)
}

/// The bytes at a binary's place, read by whoever writes it (the daemon
/// user's through runuser): `None` when nothing is there.
fn read_place(ctx: &Ctx, user: &User, w: Writer, p: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", p.display())),
        Ok(m) if !m.is_file() => return Err(format!("{} isn't a regular file", p.display())),
        Ok(_) => {}
    }
    match w {
        Writer::Root => read_plain(p).map(Some).map_err(|e| format!("{}: {e}", p.display())),
        Writer::User => {
            let ps = p.to_string_lossy().into_owned();
            let r = as_user(ctx, user, "cat", &["--", ps.as_str()]);
            if r.ok {
                Ok(Some(r.out))
            } else {
                Err(format!("read {ps} as {}: {}", user.name, r.why()))
            }
        }
    }
}

/// Whose daemon `bytes` are, for this brand.
fn whose(bytes: &Option<Vec<u8>>) -> AtTarget {
    match bytes {
        None => AtTarget::Absent,
        Some(b) => match not_own(BRAND_ID, b) {
            None => AtTarget::Own,
            Some(f) => AtTarget::Foreign(f),
        },
    }
}

/// Puts exactly `bytes` (the bytes already checked, never re-read) at
/// `dst`, 0755, as `w`. The daemon user's copy goes through a root-owned
/// file in `stage_dir` (root's, readable by the daemon user, writable by no
/// one else).
fn put_binary(ctx: &Ctx, user: &User, w: Writer, stage_dir: &Path, bytes: &[u8], dst: &Path) -> Result<(), String> {
    match w {
        Writer::Root => root_replace(dst, bytes, 0o755),
        Writer::User => put_as_user(ctx, user, stage_dir, bytes, dst, "0755"),
    }
}

/// The daemon user puts `bytes` at `dst`, `mode`: copied from a root-owned
/// file in `stage_dir` beside `dst`, synced, then renamed over it, so a power
/// cut leaves the old file or the new one, whole.
fn put_as_user(ctx: &Ctx, user: &User, stage_dir: &Path, bytes: &[u8], dst: &Path, mode: &str) -> Result<(), String> {
    let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let src = stage_dir.join(format!("{name}.for-user"));
    let _ = std::fs::remove_file(&src);
    write_new(&src, bytes, 0o644).map_err(|e| {
        let _ = std::fs::remove_file(&src);
        format!("write {}: {e}", src.display())
    })?;
    let src_s = src.to_string_lossy().into_owned();
    let dst_s = dst.to_string_lossy().into_owned();
    let new = format!("{dst_s}.k5-move");
    for (tool, args) in [("cp", vec!["--", src_s.as_str(), new.as_str()]), ("chmod", vec![mode, "--", new.as_str()]), ("sync", vec!["--", new.as_str()]), ("mv", vec!["-f", "--", new.as_str(), dst_s.as_str()])] {
        let r = as_user(ctx, user, tool, &args);
        if !r.ok {
            let _ = as_user(ctx, user, "rm", &["-f", "--", new.as_str()]);
            let _ = std::fs::remove_file(&src);
            return Err(format!("{tool} {} as {}: {}", args.join(" "), user.name, r.why()));
        }
    }
    let _ = std::fs::remove_file(&src);
    Ok(())
}

/// Removes the file at a binary's place, as `w` (the daemon user's through
/// runuser `rm -f --`).
fn remove_place(ctx: &Ctx, user: &User, w: Writer, p: &Path) -> Result<(), String> {
    match w {
        Writer::Root => std::fs::remove_file(p).map_err(|e| format!("remove {}: {e}", p.display())),
        Writer::User => {
            let ps = p.to_string_lossy().into_owned();
            let r = as_user(ctx, user, "rm", &["-f", "--", ps.as_str()]);
            if r.ok {
                Ok(())
            } else {
                Err(format!("rm -f -- {ps} as {}: {}", user.name, r.why()))
            }
        }
    }
}

/// Where the scratch folder goes: /tmp (the test stand-in: the test's own).
fn scratch_base(ctx: &Ctx) -> PathBuf {
    let own = if ctx.test { std::env::var_os("TMPDIR").filter(|t| !t.is_empty()) } else { None };
    own.map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// A private scratch folder, removed when this goes.
struct Scratch(PathBuf);

impl Scratch {
    fn new(ctx: &Ctx) -> Result<Scratch, String> {
        let base = scratch_base(ctx);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        let p = base.join(format!("k5-move-{}-{nanos}", std::process::id()));
        std::fs::DirBuilder::new().mode(0o700).create(&p).map_err(|e| format!("make {}: {e}", p.display()))?;
        Ok(Scratch(p))
    }

    /// Lets the daemon user read the staged copies (never write).
    fn open_to_user(&self) -> Result<(), String> {
        std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", self.0.display()))
    }
}

/// Removes the scratch folders of moves that were cut off (their program no
/// longer runs): each holds a copy of a program.
fn sweep_scratch(ctx: &Ctx) {
    let Ok(dir) = std::fs::read_dir(scratch_base(ctx)) else { return };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix("k5-move-").and_then(|r| r.split_once('-')).filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).and_then(|(p, _)| p.parse::<i32>().ok()) else { continue };
        let own = std::fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir() && m.uid() == ctx.me);
        // SAFETY: signal 0 only asks whether the process is there.
        if own && pid > 0 && unsafe { libc::kill(pid, 0) } != 0 {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn getent_user(ctx: &Ctx, name: &str) -> Step<User> {
    let r = run_root(ctx, "getent", &["passwd", name]);
    let line = r.text();
    let f: Vec<&str> = line.split(':').collect();
    if !r.ok || f.len() < 7 || f[0] != name {
        return Err(vec![format!("The unit's user {name} isn't in the user database (getent passwd {name}). Nothing was changed.")]);
    }
    let (Ok(uid), Ok(gid)) = (f[2].parse::<u32>(), f[3].parse::<u32>()) else {
        return Err(vec![format!("getent passwd {name} gave no uid/gid. Nothing was changed.")]);
    };
    if uid == 0 {
        return Err(vec![format!("The unit's user {name} has uid 0. The move takes a normal daemon user. Nothing was changed.")]);
    }
    let home = PathBuf::from(f[5]);
    if !home.is_absolute() || !plain_path(f[5]) || f[5] == "/" {
        return Err(vec![format!("{name}'s home ({}) isn't a plain absolute path. Nothing was changed.", f[5])]);
    }
    Ok(User { name: name.to_string(), uid, gid, home })
}

/// The unit's facts.
#[derive(Debug, Clone)]
struct Unit {
    name: String,
    user: String,
    pid: String,
    fragment: String,
    dropins: Vec<String>,
    exit77: bool,
    env: Vec<(String, String)>,
    exec: String,
}

/// Whether systemd has the system unit `name` (LoadState=loaded).
fn unit_loaded(ctx: &Ctx, name: &str) -> bool {
    let r = systemctl(ctx, &["show", name, "-p", "LoadState"]);
    r.ok && show_get(&show_map(&r.text()), "LoadState") == "loaded"
}

/// The unit's facts. `running`: the daemon must be running now (the move
/// reads it first); the move back takes a stopped unit too (K5 held with
/// exit 77, or a failed start: exactly what it repairs).
fn read_unit(ctx: &Ctx, name: &str, home_hint: &str, running: bool) -> Step<Unit> {
    let r = systemctl(
        ctx,
        &["show", name, "-p", "LoadState", "-p", "FragmentPath", "-p", "DropInPaths", "-p", "User", "-p", "MainPID", "-p", "ActiveState", "-p", "RestartPreventExitStatus", "-p", "Environment"],
    );
    if !r.ok {
        return Err(vec![format!("systemctl show {name} failed: {}. Nothing was changed.", r.why())]);
    }
    let m = show_map(&r.text());
    let (active, pid) = if running { (show_get(&m, "ActiveState"), show_get(&m, "MainPID")) } else { ("active", "1") };
    check_unit_state(name, show_get(&m, "LoadState"), show_get(&m, "User"), active, pid)?;
    let cat = systemctl(ctx, &["cat", name]);
    if !cat.ok {
        return Err(vec![format!("systemctl cat {name} failed: {}. Nothing was changed.", cat.why())]);
    }
    let Some(exec) = exec_path(&cat.text(), home_hint) else {
        return Err(vec![format!("Couldn't read the ExecStart= binary of {name} (systemctl cat {name}). Nothing was changed.")]);
    };
    Ok(Unit {
        name: name.to_string(),
        user: show_get(&m, "User").to_string(),
        pid: show_get(&m, "MainPID").to_string(),
        fragment: show_get(&m, "FragmentPath").to_string(),
        dropins: show_get(&m, "DropInPaths").split_whitespace().map(str::to_string).collect(),
        exit77: has_exit_77(show_get(&m, "RestartPreventExitStatus")),
        env: env_assignments(show_get(&m, "Environment")),
        exec,
    })
}

/// Where the HTTP head ends and the body starts in `buf`, the status code
/// and the Content-Length; `None` until the head is complete.
pub fn http_head(buf: &[u8]) -> Option<Result<(usize, Option<usize>), String>> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
    let mut first = head.lines().next().unwrap_or("").split_whitespace();
    let (proto, code) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    if !proto.starts_with("http/1.") || code != "200" {
        return Some(Err(format!("answered {proto} {code}")));
    }
    let cl = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok());
    Some(Ok((end + 4, cl)))
}

/// `GET <path>` from this computer's daemon (127.0.0.1, no proxy, no
/// program run): the body. Connect 2 s, the whole answer 5 s, 1 MiB.
fn http_get_local(port: u16, path: &str) -> Result<Vec<u8>, String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(4)));
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").as_bytes()).map_err(|e| format!("127.0.0.1:{port}: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        if let Some(Ok((body, Some(cl)))) = http_head(&buf) {
            if buf.len() >= body + cl {
                return Ok(buf[body..body + cl].to_vec());
            }
        }
        if buf.len() > 1 << 20 || Instant::now() > deadline {
            return Err(format!("127.0.0.1:{port}{path}: too long or too slow"));
        }
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(format!("127.0.0.1:{port}{path}: {e}")),
        }
    }
    match http_head(&buf) {
        Some(Ok((body, _))) => Ok(buf[body..].to_vec()),
        Some(Err(e)) => Err(format!("127.0.0.1:{port}{path} {e}")),
        None => Err(format!("127.0.0.1:{port}{path}: no HTTP answer")),
    }
}

/// The daemon's `/boot-status` on this computer: `(version, productName,
/// cliName, phase)`, or why not. The port comes from `~/.k2/daemon.port`,
/// read by [`read_below`] (no link, no FIFO).
fn boot_status(home: &Path) -> Result<(String, String, String, String), String> {
    let raw = read_below(home, &[k2_client::paths::HOME_DIR_NAME, "daemon.port"], 16)?;
    let port_s = String::from_utf8_lossy(&raw).trim().to_string();
    let port: u16 = port_s.parse().ok().filter(|p| *p != 0).ok_or_else(|| format!("~/.k2/daemon.port holds no port ({port_s:?})"))?;
    let body = http_get_local(port, "/boot-status")?;
    let text = String::from_utf8_lossy(&body).into_owned();
    let v = loads(&text).map_err(|_| "/boot-status didn't answer JSON".to_string())?;
    let Value::Object(pairs) = &v else {
        return Err("/boot-status didn't answer an object".to_string());
    };
    let s = |k: &str| match get(pairs, k) {
        Some(Value::Str(t)) => t.as_str().unwrap_or("").to_string(),
        _ => String::new(),
    };
    Ok((s("version"), s("productName"), s("cliName"), s("phase")))
}

fn linux_arch() -> Step<String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64".into()),
        "aarch64" => Ok("aarch64".into()),
        m => Err(vec![format!("Unsupported CPU arch for the move: {m} (x86_64 or aarch64). Nothing was changed.")]),
    }
}

/// The checked release, its bytes in memory (installed exactly as checked).
struct Release {
    version: String,
    daemon: Vec<u8>,
    k5cli: Vec<u8>,
    helper: Vec<u8>,
    helper_protocol: u32,
    /// The App engine, when the folder holds it.
    engine: Option<engine::Engine>,
}

/// `<dir>/<name>`: a plain file (no link), read once.
fn take(dir: &Path, name: &str) -> Step<Vec<u8>> {
    let src = dir.join(name);
    read_plain(&src).map_err(|e| vec![format!("The release folder has no usable {name} ({}: {e}). Nothing was changed.", src.display())])
}

/// A root helper's version from its build marker (read, never run): a K2
/// one is older than [`FIRST_KEEPING_VERSION`], a K5 one (a half-done
/// move's) is not.
fn helper_version(bytes: &[u8]) -> Option<String> {
    let m = k2_root_proto::version::find_markers(bytes).ok()?;
    // The whole version, a release candidate's -rc.N too (the half-moved
    // line names the build as its marker does).
    Some(m.first()?.version.to_string())
}

fn check_release(ctx: &Ctx, dir: &str, arch: &str) -> Step<Release> {
    let d = Path::new(dir);
    if !d.is_absolute() || !d.is_dir() {
        return Err(vec![format!("--from-k2 {dir}: not a folder. Nothing was changed.")]);
    }
    let platform = format!("linux-{arch}");
    let manifest = take(d, MANIFEST)?;
    let mver = top_version(&manifest);
    check_release_version(&mver)?;
    let want_sha = field(&manifest, &platform, "sha256");
    if want_sha.is_empty() {
        return Err(vec![format!("{MANIFEST} has no sha256 for {platform}. Nothing was changed.")]);
    }
    let keys = ctx.update_keys();
    // The daemon and the k5 program: the update keys (verified in this
    // process, no minisign run), the sha256 of the very bytes checked.
    let mut out: Vec<Vec<u8>> = Vec::new();
    for (asset, sha_from) in [(format!("k2-daemon-{platform}"), Some(want_sha.clone())), (format!("k5-cli-{platform}"), None)] {
        let bytes = take(d, &asset)?;
        let sig = String::from_utf8_lossy(&take(d, &format!("{asset}.sig2"))?).into_owned();
        if let Err(why) = k2_release_keys::verify_updater_sig_with(&keys, &bytes, &sig, &asset, &mver) {
            return Err(vec![format!("MINISIGN VERIFICATION FAILED for {asset}: {why} (not signed by a {PRODUCT} update key for {asset} v{mver}). Nothing was changed.")]);
        }
        let want = match sha_from {
            Some(s) => s,
            None => sha_word(&String::from_utf8_lossy(&take(d, &format!("{asset}.sha256"))?)).to_string(),
        };
        let got = sha_hex(&bytes);
        if want.is_empty() || got != want {
            return Err(vec![format!("SHA256 MISMATCH for {asset}: expected {want}, got {got}. Nothing was changed.")]);
        }
        if let Some(found) = not_own(BRAND_ID, &bytes) {
            return Err(vec![format!("{asset} is another product's (brand mark: {found}), not {PRODUCT}'s. Nothing was changed.")]);
        }
        out.push(bytes);
    }
    let k5cli = out.pop().unwrap_or_default();
    let daemon = out.pop().unwrap_or_default();

    // The root helper: the root-helper keys, its marker, its sha256, and
    // install-root-helper.sh's refusals (protocol, TEST-KEYS builds).
    let ha = k2_root_proto::sig::asset_name(arch);
    let helper = take(d, &ha)?;
    let sig_text = String::from_utf8_lossy(&take(d, &format!("{ha}.sig"))?).into_owned();
    let vb = k2_root_proto::sig::verify_signed_build(&helper, &sig_text, &ctx.helper_keys(), arch)
        .map_err(|why| vec![format!("ROOT HELPER NOT VERIFIED ({ha}): {why}. Nothing was changed.")])?;
    if k2_root_proto::version::Semver::parse(&mver) != Some(vb.version) {
        return Err(vec![format!("{ha} is v{}, but the release is v{mver}: they must match. Nothing was changed.", vb.version)]);
    }
    if vb.protocol < HELPER_MIN_PROTOCOL {
        return Err(vec![format!("{ha} speaks protocol {} (below {HELPER_MIN_PROTOCOL}). Nothing was changed.", vb.protocol)]);
    }
    if !ctx.test && helper.windows(32).any(|w| w == b"K2_ROOT_HELPER_TEST_KEYS_ENABLED") {
        return Err(vec![format!("{ha} is a TEST-KEYS build (it trusts the public test key): never on a real server. Nothing was changed.")]);
    }
    let want = sha_word(&String::from_utf8_lossy(&take(d, &format!("{ha}.sha256"))?)).to_string();
    let got = sha_hex(&helper);
    if want.is_empty() || got != want {
        return Err(vec![format!("SHA256 MISMATCH for {ha}: expected {want}, got {got}. Nothing was changed.")]);
    }
    let engine = engine::in_folder(ctx, d, arch, &mver)?;
    Ok(Release { version: mver, daemon, k5cli, helper, helper_protocol: vb.protocol, engine })
}

/// The backup's record, as JSON text.
#[allow(clippy::too_many_arguments)]
fn move_json(
    unit: &Unit,
    user: &User,
    k2_version: &str,
    k5_version: &str,
    saved: &[(String, String, String)],
    added_dropin: Option<&str>,
    dbs: &[String],
    backup_done: Option<&str>,
    commands: &str,
) -> String {
    let files: Vec<String> = saved
        .iter()
        .map(|(what, from, sha)| format!("{{\"what\":{},\"from\":{},\"sha256\":{}}}", jstr(what), jstr(from), jstr(sha)))
        .collect();
    let dbl: Vec<String> = dbs.iter().map(|d| jstr(d)).collect();
    let opt = |o: Option<&str>| o.map(jstr).unwrap_or_else(|| "null".into());
    format!(
        "{{\"v\":1,\"unit\":{},\"user\":{},\"uid\":{},\"home\":{},\"exec\":{},\"fragment\":{},\"k2Version\":{},\"k5Version\":{},\"addedDropIn\":{},\"backupDone\":{},\"files\":[{}],\"databases\":[{}],\"commands\":{}}}\n",
        jstr(&unit.name),
        jstr(&user.name),
        user.uid,
        jstr(&user.home.to_string_lossy()),
        jstr(&unit.exec),
        jstr(&unit.fragment),
        jstr(k2_version),
        jstr(k5_version),
        opt(added_dropin),
        opt(backup_done),
        files.join(","),
        dbl.join(","),
        commands,
    )
}

/// `systemctl show`'s state of the unit's main process: `(ActiveState,
/// ExecMainStatus)`.
fn main_state(ctx: &Ctx, unit: &str) -> (String, String) {
    let r = systemctl(ctx, &["show", unit, "-p", "ActiveState", "-p", "ExecMainStatus"]);
    let m = show_map(&r.text());
    (show_get(&m, "ActiveState").to_string(), show_get(&m, "ExecMainStatus").to_string())
}

/// Waits for `/boot-status` to say ready at `version`. `want_k5`: this
/// build's product and command (the move); else any other product's (the
/// move back: K2's).
fn wait_ready(ctx: &Ctx, unit: &str, home: &Path, want_k5: bool, version: &str, secs: u64) -> Result<(), String> {
    let product = if want_k5 { PRODUCT } else { "K2" };
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let (active, status) = main_state(ctx, unit);
        if matches!(active.as_str(), "inactive" | "failed") && status == "77" {
            return Err(format!("the daemon stopped for good (exit 77: it held instead of starting; journalctl -u {unit} -n 80 says why)"));
        }
        interrupt::check().map_err(|e| format!("{e} while it waited for the daemon, which goes on starting"))?;
        let last = match boot_status(home) {
            Ok((v, p, c, ph)) if v == version && ph == "ready" && (if want_k5 { p == PRODUCT && c == CLI } else { p != PRODUCT }) => return Ok(()),
            Ok((v, p, _, ph)) => format!("{p} {v}, phase {ph}"),
            Err(e) => e,
        };
        if Instant::now() >= deadline {
            return Err(format!("no ready {product} {version} after {secs} s (last: {last})"));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn dev_ino(p: &Path) -> Option<(u64, u64)> {
    std::fs::symlink_metadata(p).ok().filter(|m| m.is_dir()).map(|m| (m.dev(), m.ino()))
}

fn back_hint(backup: &Path) -> String {
    format!("To go back to K2: sudo {} daemon install --back-to-k2 {}", prog(), backup.display())
}

/// The command that runs this very move again.
fn from_again(o: &FromOpts) -> String {
    let unit = if o.unit == DEFAULT_UNIT { String::new() } else { format!(" --unit {}", o.unit) };
    format!("sudo {} daemon install --from-k2 {}{unit}", prog(), o.dir)
}

/// The newest backup folder this move made (it holds a move.json): the one
/// a half-moved server's lines point at. One whose saved commands aren't
/// K2's (made on a half-moved server) comes after every one that is of a
/// whole K2.
fn newest_backup(ctx: &Ctx) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(ctx.at(BACKUP_BASE)).ok()?.flatten().map(|e| e.path()).filter(|p| p.join(MOVE_JSON).is_file()).collect();
    v.sort();
    v.iter().rev().find(|p| record::read(ctx, p).is_ok_and(|r| r.is_whole_k2())).cloned().or_else(|| v.pop())
}

/// The backup the last move recorded, else the newest one; of a whole K2
/// when there is one.
fn good_backup(ctx: &Ctx) -> Option<PathBuf> {
    progress::read(ctx).map(|p| p.backup).filter(|b| record::read(ctx, b).is_ok_and(|r| r.is_whole_k2())).or_else(|| newest_backup(ctx))
}

/// This program, run as root, must sit where only root writes: its real
/// path and every folder above it root's alone (never the unit's ExecStart
/// folder, never a folder the daemon user or an admin's login may write).
fn check_self(ctx: &Ctx, exec_dir: Option<&Path>) -> Step<()> {
    if ctx.test {
        return Ok(());
    }
    let exe = std::env::current_exe().and_then(std::fs::canonicalize).map_err(|e| vec![format!("Can't find this program's own path: {e}. Nothing was changed.")])?;
    let same_dir = exec_dir.is_some_and(|d| std::fs::canonicalize(d).ok().as_deref() == exe.parent());
    if let Err(why) = root_chain(&exe, Path::new("/"), 0) {
        return Err(self_lines(&exe, &why));
    }
    if same_dir {
        return Err(self_lines(&exe, "it is the unit's ExecStart folder"));
    }
    Ok(())
}

/// The refusal when this program runs from a place root shouldn't run
/// programs from.
pub fn self_lines(exe: &Path, why: &str) -> Vec<String> {
    vec![
        format!("This program runs as root from {}, but {why}.", exe.display()),
        "A program run as root must sit in a folder only root can write. Put the release folder under /root (sudo cp -r <folder> /root/) and run the program from there. Nothing was changed.".to_string(),
    ]
}

/// Lines when a server looks half-moved (K5's root helper, k5 program or
/// the move's drop-in beside K2's daemon).
pub fn half_moved_lines(reasons: &[String], backup: Option<&Path>) -> Vec<String> {
    let mut l = vec!["This server looks half-moved: a move from K2 stopped partway.".to_string()];
    l.extend(reasons.iter().map(|r| format!("  {r}")));
    match backup {
        Some(b) => l.push(format!("Go back first, then move again: sudo {} daemon install --back-to-k2 {}", prog(), b.display())),
        None => l.push(format!("Go back first with the backup that move printed: sudo {} daemon install --back-to-k2 <backup folder>", prog())),
    }
    l.push("Nothing was changed (this run backs up only a whole K2).".to_string());
    l
}

// ── --from-k2 ───────────────────────────────────────────────────────────

fn from_k2(o: &FromOpts) -> Step<()> {
    let ctx = Ctx::new();
    if !cfg!(target_os = "linux") {
        return Err(not_linux_lines());
    }
    if ctx.me != 0 && !ctx.test {
        return Err(not_root_lines());
    }
    check_self(&ctx, None)?;
    check_unit_name(&o.unit)?;
    let arch = linux_arch()?;

    // 1. The release folder.
    say(&format!("Checking the release folder {} ...", o.dir));
    let mut rel = check_release(&ctx, &o.dir, &arch)?;
    say(&format!("  {PRODUCT} {}: the daemon and the {CLI} program verified (update key, sha256, brand mark {BRAND_ID}); the root helper verified (root-helper key, marker, protocol {}, sha256)", rel.version, rel.helper_protocol));

    // 2. The server.
    say(&format!("Checking the server ({}) ...", o.unit));
    if !unit_loaded(&ctx, &o.unit) {
        let found = user_units::find(&ctx);
        if !found.is_empty() {
            return Err(user_units::lines(&found, &o.unit));
        }
    }
    let probe = read_unit(&ctx, &o.unit, "", false)?;
    check_user_name(&probe.user)?;
    let user = getent_user(&ctx, &probe.user)?;
    let unit = match read_unit(&ctx, &o.unit, &user.home.to_string_lossy(), true) {
        Ok(u) => u,
        // Not running: a refusal, except on a server where a move stopped
        // after its daemon was in place (finished below).
        Err(why) => match read_unit(&ctx, &o.unit, &user.home.to_string_lossy(), false) {
            Ok(u) if resume::daemon_is_ours(&ctx, &user, &u) && resume::find(&ctx, &user, &u).is_some() => u,
            _ => return Err(why),
        },
    };
    check_exec(&unit.exec)?;
    let exec = PathBuf::from(&unit.exec);
    check_self(&ctx, exec.parent())?;
    let unit_home = unit.env.iter().rev().find(|(k, _)| k == "HOME").map(|(_, v)| v.as_str());
    check_home(unit_home, &user.home.to_string_lossy())?;
    // A user unit for the daemon beside the system unit competes only when
    // it is enabled or running; a stale file (an old install's) stays where
    // it is, is recorded in move.json, and is said.
    let mut ignored_units: Vec<String> = Vec::new();
    for stem in user_units::UNIT_NAMES {
        let p = user.home.join(".config/systemd/user").join(stem);
        if std::fs::symlink_metadata(&p).is_ok() {
            match user_units::state(&ctx, &user.home, Some(user.uid), &p) {
                user_units::UnitState::Live(why) => return Err(competing_unit_lines(&format!("{}, {why}", p.display()), &unit.name)),
                user_units::UnitState::Stale => ignored_units.push(p.to_string_lossy().into_owned()),
            }
        }
    }
    for p in &ignored_units {
        say(&format!("  Ignored {p}: a user unit file that is neither enabled nor running (left where it is; recorded in {MOVE_JSON})."));
    }
    let k5cli_path = exec.with_file_name("k5-cli");
    let w_daemon = writer_for(&ctx, &user, &exec).map_err(|e| vec![format!("The daemon's place: {e}. Nothing was changed.")])?;
    let w_k5 = writer_for(&ctx, &user, &k5cli_path).map_err(|e| vec![format!("The {CLI} program's place: {e}. Nothing was changed.")])?;
    // The bytes at ExecStart, read once (as the daemon user there): checked
    // here and backed up as they are, never read again.
    let old_daemon = read_place(&ctx, &user, w_daemon, &exec).map_err(|e| vec![format!("{e}. Nothing was changed.")])?;
    let at = whose(&old_daemon);
    let k2_home = user.home.join(k2_client::paths::HOME_DIR_NAME);
    let k5_home = k2_client::paths::k5_home_in(&user.home);
    if at == AtTarget::Own {
        // A move that stopped after the daemon was in place: finish it.
        if let Some(s) = resume::find(&ctx, &user, &unit) {
            let again = from_again(o);
            return resume::finish(
                &resume::Finish { ctx: &ctx, user: &user, unit: &unit, rel: &rel, daemon: old_daemon.as_deref().unwrap_or_default(), k2_home: &k2_home, k5_home: &k5_home, arch: &arch, again: &again, wait: o.wait, dry_run: o.dry_run },
                &s,
            );
        }
        // Already moved? Only when the running daemon says so.
        if let Ok((v, p, _, ph)) = boot_status(&user.home) {
            if p == PRODUCT && v == rel.version {
                let loose = resume::unfinished_without_backup(&ctx, &user, &k5_home);
                if !loose.is_empty() {
                    let mut l = vec![format!("This server runs {PRODUCT} {v}, but its move isn't finished:")];
                    l.extend(loose.iter().map(|x| format!("  {x}")));
                    l.push(format!("No backup of that move was found in {} (a folder with a {MOVE_JSON}), so this run can't finish it or undo it. Nothing was changed.", ctx.at(BACKUP_BASE).display()));
                    l.push(format!("With the backup folder at hand: sudo {} daemon install --back-to-k2 <backup folder>, then move again.", prog()));
                    return Err(l);
                }
                if ph != "ready" {
                    say(&format!("{PRODUCT} {v} is starting ({ph}); waiting for it ..."));
                    wait_ready(&ctx, &unit.name, &user.home, true, &rel.version, o.wait).map_err(|e| vec![format!("The move is done, but {e}."), format!("Its log: journalctl -u {} -n 80", unit.name), back_hint(&good_backup(&ctx).unwrap_or_else(|| PathBuf::from("<its backup folder>")))])?;
                }
                say(&format!("This server already runs {PRODUCT} {v} from {} (moved before). Nothing to do.", unit.exec));
                return Ok(());
            }
            if p == PRODUCT {
                check_running(&p, &v, SERVER_FROM)?;
            }
        }
    }
    // Asked of a running K2 only: a stopped unit has no cgroup to tell it by,
    // and a server a move stopped on was one when the move began.
    let cgroup = std::fs::read_to_string(ctx.at(&format!("proc/{}/cgroup", unit.pid))).unwrap_or_default();
    let env = unit.env.clone();
    let var = move |k: &str| env.iter().rev().find(|(n, _)| n == k).map(|(_, v)| OsString::from(v));
    let facts = server_home::facts_in(true, &ctx.root, &user.home, &var, &cgroup);
    check_server(&facts)?;
    let back_cmd = format!(
        "sudo {} daemon install --back-to-k2 {}",
        prog(),
        newest_backup(&ctx).map(|b| b.display().to_string()).unwrap_or_else(|| "<its backup folder>".to_string())
    );
    check_old_daemon(&unit.exec, &at, &back_cmd)?;
    let old_k5 = read_place(&ctx, &user, w_k5, &k5cli_path).map_err(|e| vec![format!("{e}. Nothing was changed.")])?;
    let helper_path = ctx.at(HELPER_REL);
    let helper_now = std::fs::symlink_metadata(&helper_path);
    let old_helper = match &helper_now {
        Ok(m) if m.is_file() => Some(read_plain(&helper_path).map_err(|e| vec![format!("read {}: {e}. Nothing was changed.", helper_path.display())])?),
        _ => None,
    };
    let dropin_dir = ctx.at(&format!("etc/systemd/system/{}.d", unit.name));
    // A half-moved server (a move stopped partway): never backed up as K2.
    let mut half = Vec::new();
    if let Some(v) = old_helper.as_deref().and_then(helper_version) {
        if !version_lt(&v, FIRST_KEEPING_VERSION) {
            half.push(format!("the root helper at {} is v{v}, a {PRODUCT} build", helper_path.display()));
        }
    }
    if whose(&old_k5) == AtTarget::Own {
        half.push(format!("{} is {PRODUCT}'s {CLI} program", k5cli_path.display()));
    }
    if std::fs::symlink_metadata(dropin_dir.join(EXIT77_DROPIN)).is_ok() {
        half.push(format!("{} (the move's drop-in) is there", dropin_dir.join(EXIT77_DROPIN).display()));
    }
    // Each command is looked at for what it is: {PRODUCT}'s is never saved
    // as K2's (a move back that stopped before it, then a move forward).
    for p in commands::ours_now(&ctx, &user) {
        half.push(format!("{} is {PRODUCT}'s {CLI} command (a move back stopped before it)", p.display()));
    }
    if !half.is_empty() {
        let backup = good_backup(&ctx);
        return Err(half_moved_lines(&half, backup.as_deref()));
    }
    let (k2v, k2p, _, _) = boot_status(&user.home).map_err(|e| {
        vec![
            format!("K2's daemon doesn't answer its /boot-status: {e}."),
            format!("Check it (systemctl status {}; k2 daemon status as {}) and run the move again: the move reads its version first. Nothing was changed.", unit.name, user.name),
        ]
    })?;
    check_running(&k2p, &k2v, SERVER_FROM)?;
    let k5_there = std::fs::symlink_metadata(&k5_home).is_ok();
    check_homes(&k2_home, home_choice::k2_home_to_keep(&user.home), home_choice::decide(&user.home), k5_there, &k5_home)?;
    let cmds = commands::plan(&ctx, &user, &rel.version, &k5cli_path, helper_now.is_ok())?;
    // The skin gateways now, for the plan; scanned again for move.json
    // (after the database copies) and again right before they are stopped.
    let gws = gateways::find(&unit.exec, user.uid);
    let k2_id = dev_ino(&k2_home);
    let helper_action = match &helper_now {
        Ok(m) if m.file_type().is_symlink() => "left alone (a link: your package manager owns it)",
        Ok(m) if m.is_file() => "replaced",
        Ok(_) => return Err(vec![format!("{} isn't a file. Nothing was changed.", helper_path.display())]),
        Err(_) => "not installed here (none was): run install-root-helper.sh after the move if you want it",
    };
    if old_helper.is_some() {
        root_chain(helper_path.parent().unwrap_or(ctx.root.as_path()), &ctx.root, ctx.me).map_err(|e| vec![format!("The root helper's folder: {e}. Nothing was changed.")])?;
    }
    let add_dropin = !unit.exit77;
    if add_dropin {
        root_place(&ctx, &dropin_dir.join(EXIT77_DROPIN)).map_err(|e| vec![format!("The drop-in folder {}: {e}. Nothing was changed.", dropin_dir.display())])?;
    }
    if let Some(p) = &o.backup_done {
        if !Path::new(p).is_absolute() || std::fs::symlink_metadata(p).is_err() {
            return Err(vec![format!("--backup-done {p}: no such path (give the absolute path of your backup of ~/.k2). Nothing was changed.")]);
        }
    } else if ctx.tool("sqlite3").is_err() {
        return Err(vec![
            "sqlite3 is needed to back up the databases under ~/.k2 (sqlite .backup with integrity_check), but it was not found.".into(),
            "Install it (Debian: apt-get install sqlite3), or back up ~/.k2 yourself and pass --backup-done <path>. Nothing was changed.".into(),
        ]);
    }
    let backup = match &o.backup_dir {
        Some(b) => PathBuf::from(b),
        None => {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            ctx.at(BACKUP_BASE).join(stamp(secs))
        }
    };
    let backup_s = backup.to_string_lossy().into_owned();
    if !backup.is_absolute() || !plain_path(&backup_s) {
        return Err(vec![format!("--backup-dir {backup_s}: give a plain absolute path. Nothing was changed.")]);
    }
    if std::fs::symlink_metadata(&backup).is_ok() {
        return Err(vec![format!("{backup_s} already exists; the move makes a new backup folder. Nothing was changed.")]);
    }
    root_place(&ctx, &backup).map_err(|e| vec![format!("The backup folder {backup_s}: {e}. Nothing was changed.")])?;
    say(&format!("  {}: K2 {k2v} running as {} from {}; a server ({})", unit.name, user.name, unit.exec, facts.describe()));

    for p in backup::unfinished(&ctx) {
        say(&format!("  {} ({} MB): an unfinished backup an earlier run left when it was cut off. Nothing uses it; to delete it: sudo rm -rf {}", p.display(), space::mb_up(space::folder_bytes(&p)), p.display()));
    }

    // The databases to copy (none when the owner made the backup), and the
    // size of all of them: the new daemon may write them out once more.
    let found = stores::find(&ctx, &user, &k2_home);
    let db_bytes = found.as_ref().map_or(0, |f| f.iter().map(|d| d.bytes).sum::<u64>());
    let dbs = if o.backup_done.is_some() { Vec::new() } else { found? };
    let app_engine = engine::plan(engine::installed(&ctx), rel.engine.take());
    let engine_line = app_engine.line(&arch, &rel.version);

    // Room on every disk the move writes to, before anything is written; the
    // dry run says the same.
    let len = |b: &Option<Vec<u8>>| b.as_ref().map_or(0, |b| b.len() as u64);
    let programs = (rel.daemon.len() + rel.k5cli.len()) as u64;
    // The folder the backup goes in: its own name has the time in it.
    let backups = backup.parent().unwrap_or(&backup);
    let needs = [
        space::need(backups, len(&old_daemon) + len(&old_k5) + len(&old_helper) + cmds.saved_bytes() + space::SMALL_FILES, &format!("for the backup's copies of {FROM_NAME}'s programs")),
        space::need(backups, if o.backup_done.is_some() { 0 } else { db_bytes }, "for the backup's copies of the databases"),
        space::need(&scratch_base(&ctx), (rel.daemon.len().max(rel.k5cli.len()) as u64).max(app_engine.len()), &format!("for a passing copy of {PRODUCT}'s programs")),
        space::need(exec.parent().unwrap_or(&user.home), programs, &format!("for {PRODUCT}'s programs ({FROM_NAME}'s stay on disk until the restart)")),
        space::need(&helper_path, if old_helper.is_some() { rel.helper.len() as u64 } else { 0 }, "for the root helper"),
        space::need(&ctx.at(commands::SYS_BIN_REL), cmds.script.len() as u64, &format!("for the {CLI} command")),
        space::need(&k2_home, app_engine.len(), "for the App engine, until it is installed"),
        space::need(&ctx.at(engine::ENGINE_REL), app_engine.len(), "for the App engine"),
        space::need(&k2_home, db_bytes + space::FIRST_START, &format!("for {PRODUCT}'s first start")),
    ];
    let disks = space::group(&needs, &k2_home, space::KEEP_HOME, &|p| space::disk_of(&ctx, p)).map_err(|e| vec![format!("Couldn't read the free disk space: {e}. Nothing was changed.")])?;
    if let Some(short) = space::short_lines(&disks) {
        let mut l = vec!["There isn't enough free disk space for the move. Nothing was changed.".to_string()];
        l.extend(short);
        l.push("What you can free:".to_string());
        l.extend(space::what_to_free(&ctx, None, o.backup_dir.is_none()));
        l.push("Then run the move again.".to_string());
        return Err(l);
    }

    if o.dry_run {
        say(&format!("{CLI} daemon install --from-k2 \u{2014} DRY RUN (nothing written)"));
        say(&format!("  release:        {PRODUCT} {} for linux-{arch} from {}", rel.version, o.dir));
        say(&format!("  unit:           {} (kept: name and User={}), restarted, never stopped", unit.name, user.name));
        say(&format!("  exit 77:        {}", if add_dropin { format!("added as {}/{EXIT77_DROPIN}", dropin_dir.display()) } else { "already in the unit".to_string() }));
        say(&format!("  daemon:         {} ({})", unit.exec, if w_daemon == Writer::User { format!("written as {}", user.name) } else { "written as root".to_string() }));
        say(&format!("  {CLI} program:  {}", k5cli_path.display()));
        say(&format!("  root helper:    {} v{} protocol {}: {helper_action}", helper_path.display(), rel.version, rel.helper_protocol));
        for (i, l) in cmds.lines(&user).iter().enumerate() {
            say(&format!("  {}{l}", if i == 0 { "commands:       " } else { "                " }));
        }
        if !engine_line.is_empty() {
            say(&format!("  App engine:     {engine_line}"));
        }
        for g in &gws {
            say(&format!("  skin gateway:   App {} (pid {}, {}): stopped before the restart, started again by {PRODUCT} from its own binary", g.app, g.pid, g.listen));
        }
        say(&format!("  backup:         {backup_s} (root only)"));
        match &o.backup_done {
            Some(p) => say(&format!("  databases:      your backup at {p} (no copies made)")),
            None => say(&format!("  databases:      {} under {} (a checked copy of each, read as {}): {}", dbs.len(), k2_home.display(), user.name, dbs.iter().map(|d| d.rel.as_str()).collect::<Vec<_>>().join(", "))),
        }
        for (i, l) in space::ok_lines(&disks).iter().enumerate() {
            say(&format!("  {}{l}", if i == 0 { "disk space:     " } else { "                " }));
        }
        say(&format!("  then:           wait for {PRODUCT} {} on /boot-status, check keep-k2-home.json, ~/.k2 in place, no ~/.k5", rel.version));
        return Ok(());
    }

    // 3. The backup: every file it makes is this run's own, and is deleted
    // when it fails (backup::take).
    interrupt::hold();
    sweep_scratch(&ctx);
    say(&format!("Backing up to {backup_s} ..."));
    let added = add_dropin.then(|| dropin_dir.join(EXIT77_DROPIN).to_string_lossy().into_owned());
    let gws_recorded = backup::take(&backup::Job {
        ctx: &ctx,
        user: &user,
        unit: &unit,
        k2_home: &k2_home,
        backup: &backup,
        old_daemon: old_daemon.as_deref(),
        k5cli_path: &k5cli_path,
        old_k5: old_k5.as_deref(),
        helper_path: &helper_path,
        old_helper: old_helper.as_deref(),
        cmds: &cmds,
        dbs: &dbs,
        k2_version: &k2v,
        k5_version: &rel.version,
        added_dropin: added.as_deref(),
        backup_done: o.backup_done.as_deref(),
        ignored_units: &ignored_units,
    })?;

    // 4. The swap. From here on a failure prints the command that goes back,
    // and a cut (power, kill) after any step leaves a server that works:
    //   1. the exit-77 drop-in, the root helper (it serves K2's daemon too),
    //      the k5 command (a new name: nothing on K2 runs it), the App engine
    //      in its waiting folder: K2 runs, and starts again, as before;
    //   2. the k5 program, the daemon: K2 still runs; a restart of the
    //      computer starts K5, and K2's k2 works with it;
    //   3. the gateways stopped, the restart: K5 runs, with K2's k2;
    //   4. the k2 links, last: k2 is never K5's while K2 is what runs.
    // Run again, the move finishes what is missing (resume), or before step 2
    // names the command that goes back. The move back puts k2 back before it
    // takes k5 away, for the same reason.
    let hint = back_hint(&backup);
    let failed = |what: String| {
        let mut l = vec![format!("THE MOVE DID NOT FINISH: {what}")];
        l.extend(record::read(&ctx, &backup).map(|r| r.state_lines(&ctx, &user)).unwrap_or_default());
        if resume::daemon_is_ours(&ctx, &user, &unit) {
            l.push(format!("To finish it, run it again: {}", from_again(o)));
        }
        l.push(hint.clone());
        l
    };
    let mut done = progress::Progress::begin(&ctx, &backup, &rel.version);
    if let Some(p) = &added {
        root_replace(Path::new(p), exit77_dropin_text().as_bytes(), 0o644).map_err(failed)?;
        let r = systemctl(&ctx, &["daemon-reload"]);
        if !r.ok {
            return Err(failed(format!("systemctl daemon-reload: {}", r.why())));
        }
        say(&format!("Added {p} (RestartPreventExitStatus=77)."));
        done.did(&ctx, progress::DROP_IN);
    }
    if old_helper.is_some() {
        root_replace(&helper_path, &rel.helper, 0o755).map_err(failed)?;
        say(&format!("Root helper: v{} installed at {}.", rel.version, helper_path.display()));
        done.did(&ctx, progress::HELPER);
    } else {
        say(&format!("Root helper: {helper_action}."));
    }
    commands::apply(&ctx, &user, &cmds, commands::When::BeforeRestart).map_err(failed)?;
    done.did(&ctx, progress::COMMAND);
    let scratch = Scratch::new(&ctx).map_err(failed)?;
    scratch.open_to_user().map_err(failed)?;
    // The App engine, where the new daemon's first start finds it. Not
    // worth stopping for: without it the new daemon downloads it.
    if let engine::Plan::Stage(e) = &app_engine {
        match engine::stage(&ctx, &user, &scratch.0, &k2_home, &rel.version, &arch, e) {
            Ok(_) => say(&format!("App engine: {engine_line}.")),
            Err(why) => say(&format!("App engine: couldn't put it where {PRODUCT} looks ({why}). {}.", engine::Plan::Download.line(&arch, &rel.version))),
        }
    } else if !engine_line.is_empty() {
        say(&format!("App engine: {engine_line}."));
    }
    put_binary(&ctx, &user, w_k5, &scratch.0, &rel.k5cli, &k5cli_path).map_err(failed)?;
    done.did(&ctx, progress::PROGRAM);
    put_binary(&ctx, &user, w_daemon, &scratch.0, &rel.daemon, &exec).map_err(failed)?;
    done.did(&ctx, progress::DAEMON);
    say(&format!("Installed {PRODUCT} {} at {} (and {}).", rel.version, unit.exec, k5cli_path.display()));

    // Scanned again here: a gateway started (or one ended) while the
    // databases were copied and the binaries put in place.
    let gws_stop = gateways::find(&unit.exec, user.uid);
    for g in gws_stop.iter().filter(|g| !gws_recorded.iter().any(|r| r.pid == g.pid)) {
        say(&format!("The skin gateway for App {} (pid {}) started after {MOVE_JSON} was written: stopped too.", g.app, g.pid));
    }
    let gw_apps: Vec<String> = gws_stop.iter().map(|g| g.app.clone()).collect();
    for l in gateways::stop(&ctx, &user, &unit.exec, &gws_stop).map_err(failed)? {
        say(&l);
    }

    // 5. Restart, never stop; wait.
    say(&format!("Restarting {} ...", unit.name));
    let r = systemctl(&ctx, &["restart", unit.name.as_str()]);
    if !r.ok {
        return Err(failed(format!("systemctl restart {}: {}", unit.name, r.why())));
    }
    done.did(&ctx, progress::RESTART);
    wait_ready(&ctx, &unit.name, &user.home, true, &rel.version, o.wait).map_err(failed)?;
    say(&format!("  {PRODUCT} {} is ready on /boot-status.", rel.version));
    commands::apply(&ctx, &user, &cmds, commands::When::AfterRestart).map_err(failed)?;
    for l in cmds.lines(&user) {
        say(&format!("Commands: {l}"));
    }
    done.did(&ctx, progress::COMMANDS);

    // 6. The home was kept.
    let keep = home_choice::keep_path(&user.home).unwrap_or_default();
    let kept = home_choice::keep_recorded(&user.home);
    let same = k2_id.is_some() && dev_ino(&k2_home) == k2_id && !std::fs::symlink_metadata(&k2_home).map(|m| m.file_type().is_symlink()).unwrap_or(true);
    let no_k5 = std::fs::symlink_metadata(&k5_home).is_err();
    let marked = matches!(read_place(&ctx, &user, w_daemon, &exec).map(|b| whose(&b)), Ok(AtTarget::Own));
    let gw_back = gateways::wait_back(&unit.exec, user.uid, &gw_apps, 120);
    if let Ok(lines) = &gw_back {
        for l in lines {
            say(&format!("  {l}"));
        }
    }
    if !(kept && same && no_k5 && marked && gw_back.is_ok()) {
        let mut l = vec!["THE MOVE DID NOT CHECK OUT after the restart:".to_string()];
        if !kept {
            l.push(format!("  {} wasn't written", keep.display()));
        }
        if !same {
            l.push(format!("  {} isn't the same folder it was", k2_home.display()));
        }
        if !no_k5 {
            l.push(format!("  {} exists", k5_home.display()));
        }
        if !marked {
            l.push(format!("  {} isn't {PRODUCT}'s daemon", unit.exec));
        }
        if let Err(e) = &gw_back {
            l.push(format!("  {e} (journalctl -u {} -n 80; {CLI} publish list)", unit.name));
        }
        l.push(hint);
        return Err(l);
    }
    done.finished(&ctx);
    say("");
    say(&format!("Moved: {} runs {PRODUCT} {} (was K2 {k2v}).", unit.name, rel.version));
    say(&format!("  Home kept in place: {} (recorded in {}); no ~/.k5.", k2_home.display(), keep.display()));
    say(&format!("  Commands: {CLI} and k2 run {PRODUCT}'s CLI ({}).", ctx.at(commands::SYS_BIN_REL).join(CLI).display()));
    say(&format!("  Backup: {backup_s}"));
    say(&format!("  {hint}"));
    Ok(())
}

// ── --back-to-k2 ────────────────────────────────────────────────────────

/// One saved file from move.json, with its bytes (read once, hashed in
/// hand).
#[derive(Debug, Clone)]
struct Saved {
    what: String,
    from: String,
    bytes: Vec<u8>,
}

fn str_field(pairs: &[(crate::out::json::Text, Value)], k: &str) -> Option<String> {
    match get(pairs, k) {
        Some(Value::Str(t)) => t.as_str().map(str::to_string),
        _ => None,
    }
}

/// What the move back does to one saved file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fix {
    /// It differs from the backup (or is gone): put the backup's bytes back.
    Restore,
    /// It is as the backup has it.
    Same,
}

fn back_to_k2(o: &BackOpts) -> Step<()> {
    let ctx = Ctx::new();
    if !cfg!(target_os = "linux") {
        return Err(not_linux_lines());
    }
    if ctx.me != 0 && !ctx.test {
        return Err(not_root_lines());
    }
    check_self(&ctx, None)?;
    let backup = PathBuf::from(&o.dir);
    if !backup.is_absolute() {
        return Err(vec![format!("--back-to-k2 {}: give the backup folder's absolute path. Nothing was changed.", o.dir)]);
    }
    let rec = record::read(&ctx, &backup)?;
    if !rec.is_whole_k2() {
        let mut l = vec![format!("{} isn't a backup of a whole {FROM_NAME}: it was made while the commands were {PRODUCT}'s already. Nothing was changed.", backup.display())];
        l.extend(newest_backup(&ctx).filter(|b| *b != backup).map(|b| format!("Go back with the one from before: sudo {} daemon install --back-to-k2 {}", prog(), b.display())));
        return Err(l);
    }
    let (unit_name, user_name, exec_s, k2v, k5v) = (rec.unit.as_str(), rec.user.as_str(), rec.exec.as_str(), rec.k2_version.as_str(), rec.k5_version.as_str());

    let user = getent_user(&ctx, user_name)?;
    let unit = read_unit(&ctx, unit_name, &user.home.to_string_lossy(), false)?;
    if unit.user != user_name || unit.exec != exec_s {
        return Err(vec![format!(
            "The unit {unit_name} now runs {} as {}, not {exec_s} as {user_name} as the backup recorded. Nothing was changed.",
            unit.exec, unit.user
        )]);
    }
    let exec = PathBuf::from(exec_s);
    check_self(&ctx, exec.parent())?;
    let w_daemon = writer_for(&ctx, &user, &exec).map_err(|e| vec![format!("The daemon's place: {e}. Nothing was changed.")])?;
    let now_daemon = read_place(&ctx, &user, w_daemon, &exec).map_err(|e| vec![format!("{e}. Nothing was changed.")])?;
    match whose(&now_daemon) {
        AtTarget::Own | AtTarget::Absent => {}
        AtTarget::Foreign(f) if f == "k2" || f == "none" => {}
        other => return Err(vec![format!("{exec_s} is another product's daemon ({other:?}): not this move's. Nothing was changed.")]),
    }

    // The plan: every saved file, whatever daemon is at ExecStart now (a
    // move can stop after the root-side files and before the daemon).
    let mut plan: Vec<(Saved, Writer, Fix)> = Vec::new();
    for s in &rec.saved {
        let dst = PathBuf::from(&s.from);
        let (w, now) = match s.what.as_str() {
            "k2-daemon" => (w_daemon, now_daemon.clone()),
            "k5-cli" => {
                let w = writer_for(&ctx, &user, &dst).map_err(|e| vec![format!("{e}. Nothing was changed.")])?;
                (w, read_place(&ctx, &user, w, &dst).map_err(|e| vec![format!("{e}. Nothing was changed.")])?)
            }
            _ => (Writer::Root, read_plain(&dst).ok()),
        };
        if w == Writer::Root && !matches!(s.what.as_str(), "k2-daemon" | "k5-cli") {
            root_place(&ctx, &dst).map_err(|e| vec![format!("{}: {e}. Nothing was changed.", dst.display())])?;
        }
        let fix = if now.as_deref() == Some(s.bytes.as_slice()) { Fix::Same } else { Fix::Restore };
        plan.push((s.clone(), w, fix));
    }
    let drop_added = rec.added_dropin.as_deref().filter(|a| std::fs::symlink_metadata(a).is_ok()).map(str::to_string);
    if let Some(a) = &drop_added {
        root_place(&ctx, Path::new(a)).map_err(|e| vec![format!("{a}: {e}. Nothing was changed.")])?;
    }
    // A k5 program the move put where there was none (a K2 installed before
    // 0.46.17 has none): K5's is taken away, never left behind.
    let k5_path = exec.with_file_name("k5-cli");
    let stray_k5 = if rec.saved.iter().any(|s| s.what == "k5-cli") {
        None
    } else {
        let w = writer_for(&ctx, &user, &k5_path).map_err(|e| vec![format!("{e}. Nothing was changed.")])?;
        let now = read_place(&ctx, &user, w, &k5_path).map_err(|e| vec![format!("{e}. Nothing was changed.")])?;
        (whose(&now) == AtTarget::Own).then_some(w)
    };
    // The commands the move changed (none in a backup from before 0.47.6):
    // each that isn't as the backup has it.
    let cmd_todo: Vec<&commands::Back> = rec.commands.iter().filter(|b| !commands::is_back(&ctx, &user, b)).collect();
    for b in &cmd_todo {
        if b.by == Writer::Root {
            root_place(&ctx, &b.path).map_err(|e| vec![format!("{}: {e}. Nothing was changed.", b.path.display())])?;
        }
    }
    let todo = plan.iter().filter(|(_, _, f)| *f == Fix::Restore).count() + usize::from(drop_added.is_some()) + usize::from(stray_k5.is_some()) + cmd_todo.len();
    let k2_answers = matches!(boot_status(&user.home), Ok((v, p, _, ph)) if v == k2v && p != PRODUCT && ph == "ready");
    if todo == 0 && k2_answers {
        say(&format!("{unit_name} already runs K2 {k2v} from {exec_s}, and every file the backup saved is as it has it. Nothing to do."));
        if !o.dry_run {
            progress::forget(&ctx);
        }
        return Ok(());
    }

    // Room for every file that goes back, on each disk, before anything is
    // written; the dry run says the same.
    let restored = |what: &str| plan.iter().find(|(s, _, f)| s.what == what && *f == Fix::Restore).map_or(0, |(s, _, _)| s.bytes.len() as u64);
    let cmd_bytes: u64 = cmd_todo.iter().map(|b| if let commands::Was::File { bytes, .. } = &b.was { bytes.len() as u64 } else { 0 }).sum();
    let needs = [
        space::need(&scratch_base(&ctx), restored("k2-daemon").max(restored("k5-cli")), &format!("for a passing copy of {FROM_NAME}'s programs")),
        space::need(exec.parent().unwrap_or(&user.home), restored("k2-daemon") + restored("k5-cli"), &format!("for {FROM_NAME}'s programs ({PRODUCT}'s stay on disk until the restart)")),
        space::need(&ctx.at(HELPER_REL), restored("k2-root-helper"), "for the root helper"),
        space::need(&ctx.at(commands::SYS_BIN_REL), cmd_bytes, "for the commands"),
    ];
    let disks = space::group(&needs, &user.home.join(k2_client::paths::HOME_DIR_NAME), space::KEEP_OTHER, &|p| space::disk_of(&ctx, p)).map_err(|e| vec![format!("Couldn't read the free disk space: {e}. Nothing was changed.")])?;
    let again = format!("sudo {} daemon install --back-to-k2 {}", prog(), backup.display());
    if let Some(short) = space::short_lines(&disks) {
        let mut l = vec!["There isn't enough free disk space to go back. Nothing was changed.".to_string()];
        l.extend(short);
        l.extend(rec.state_lines(&ctx, &user));
        l.push("What you can free:".to_string());
        l.extend(space::what_to_free(&ctx, Some(&backup), false));
        l.push(format!("Then run this again: {again}"));
        return Err(l);
    }

    if o.dry_run {
        say(&format!("{CLI} daemon install --back-to-k2 \u{2014} DRY RUN (nothing written)"));
        say(&format!("  backup:   {} ({MOVE_JSON}: K2 {k2v} \u{2192} {PRODUCT} {k5v})", backup.display()));
        for (s, _, fix) in &plan {
            match fix {
                Fix::Restore => say(&format!("  restore:  {} \u{2190} {}", s.from, s.what)),
                Fix::Same => say(&format!("  as saved: {}", s.from)),
            }
        }
        if let Some(a) = &drop_added {
            say(&format!("  remove:   {a} (the move added it)"));
        }
        if stray_k5.is_some() {
            say(&format!("  remove:   {} ({PRODUCT}'s {CLI} program; there was none before the move)", k5_path.display()));
        }
        for b in &cmd_todo {
            say(&format!("  command:  {} (as before the move)", b.path.display()));
        }
        for l in space::ok_lines(&disks) {
            say(&format!("  space:    {l}"));
        }
        say(&format!("  then:     restart {unit_name}, wait for K2 {k2v} on /boot-status"));
        return Ok(());
    }

    let todo = BackPlan { ctx: &ctx, user: &user, backup: &backup, rec: &rec, plan: &plan, drop_added: drop_added.as_deref(), k5_path: &k5_path, stray_k5, cmd_todo: &cmd_todo, wait: o.wait };
    put_back(&todo).map_err(|why| back_stopped_lines(why, rec.state_lines(&ctx, &user), space::what_to_free(&ctx, Some(&backup), false), &again))
}

/// A move back that stopped partway: why, the state of the server, and the
/// command that goes on from there.
fn back_stopped_lines(why: Vec<String>, state: Vec<String>, to_free: Vec<String>, again: &str) -> Vec<String> {
    let full = why.iter().any(|l| space::says_full(l));
    let mut why = why.into_iter();
    let mut l = vec![format!("THE MOVE BACK DID NOT FINISH: {}", why.next().unwrap_or_default())];
    l.extend(why);
    l.extend(state);
    if full {
        l.push("The disk is full. What you can free:".to_string());
        l.extend(to_free);
    }
    l.push(format!("{}un this again; it goes on from here: {again}", if full { "Then r" } else { "R" }));
    l
}

/// What the move back has to put back, checked by [`back_to_k2`].
struct BackPlan<'a> {
    ctx: &'a Ctx,
    user: &'a User,
    backup: &'a Path,
    rec: &'a record::Record,
    plan: &'a [(Saved, Writer, Fix)],
    drop_added: Option<&'a str>,
    k5_path: &'a Path,
    /// This product's k5 program where K2 had none: who takes it away.
    stray_k5: Option<Writer>,
    cmd_todo: &'a [&'a commands::Back],
    wait: u64,
}

/// The move back's changes, in order, then the restart and the checks.
fn put_back(t: &BackPlan) -> Step<()> {
    let BackPlan { ctx, user, backup, rec, plan, drop_added, k5_path, stray_k5, cmd_todo, wait } = *t;
    let (unit_name, exec_s, k2v) = (rec.unit.as_str(), rec.exec.as_str(), rec.k2_version.as_str());

    // Root's side first (unit, drop-ins, daemon.toml, the move's drop-in,
    // reload, root helper), then the k5 program, then the daemon.
    interrupt::hold();
    sweep_scratch(ctx);
    commands::sweep(ctx);
    let scratch = Scratch::new(ctx).map_err(|e| vec![e])?;
    scratch.open_to_user().map_err(|e| vec![e])?;
    let mut unit_changed = false;
    let order = |what: &str| match what {
        "k2-root-helper" => 1,
        "k5-cli" => 2,
        "k2-daemon" => 3,
        _ => 0,
    };
    let mut steps: Vec<&(Saved, Writer, Fix)> = plan.iter().collect();
    steps.sort_by_key(|(s, _, _)| order(&s.what));
    let mut reloaded = false;
    for (s, w, fix) in steps {
        if order(&s.what) >= 1 && !reloaded {
            if let Some(a) = drop_added {
                std::fs::remove_file(a).map_err(|e| vec![format!("remove {a}: {e}")])?;
                unit_changed = true;
                say(&format!("Removed {a} (the move's drop-in)."));
            }
            if unit_changed {
                let r = systemctl(ctx, &["daemon-reload"]);
                if !r.ok {
                    return Err(vec![format!("systemctl daemon-reload: {}", r.why())]);
                }
            }
            reloaded = true;
        }
        let dst = PathBuf::from(&s.from);
        if *fix == Fix::Same {
            say(&format!("As saved: {}.", s.from));
            continue;
        }
        match s.what.as_str() {
            "k2-daemon" | "k5-cli" => put_binary(ctx, user, *w, &scratch.0, &s.bytes, &dst).map_err(|e| vec![e])?,
            "k2-root-helper" => {
                // The kernel checks first, when the helper going back
                // doesn't know them (kernel_checks).
                if kernel_checks::unload_first(read_plain(&dst).ok().as_deref(), &s.bytes) {
                    say(&kernel_checks::unload(ctx, &dst));
                }
                root_replace(&dst, &s.bytes, 0o755).map_err(|e| vec![e])?
            }
            _ => {
                root_replace(&dst, &s.bytes, 0o644).map_err(|e| vec![e])?;
                unit_changed = true;
            }
        }
        say(&format!("Restored {} from the backup.", s.from));
    }
    if let Some(w) = stray_k5 {
        remove_place(ctx, user, w, k5_path).map_err(|e| vec![e])?;
        say(&format!("Removed {} ({PRODUCT}'s {CLI} program; there was none before the move).", k5_path.display()));
    }
    // Backwards: the links that run `k2` go back first, the k5 command they
    // ran is taken away last, so there is a working k2 at every moment.
    let mut cmd_left: Vec<&Path> = Vec::new();
    for b in cmd_todo.iter().rev() {
        let (line, back) = commands::restore(ctx, user, &scratch.0, b, k5_path).map_err(|e| vec![e])?;
        say(&line);
        if !back {
            cmd_left.push(&b.path);
        }
    }
    // Every command put back is as the backup has it, checked now: K2's
    // own boot may refresh its CLI after the restart.
    for b in &rec.commands {
        if !cmd_left.contains(&b.path.as_path()) && !commands::is_back(ctx, user, b) {
            return Err(vec![format!("The command {} isn't as the backup has it after putting it back. Run the move back again.", b.path.display())]);
        }
    }
    if !reloaded {
        if let Some(a) = drop_added {
            std::fs::remove_file(a).map_err(|e| vec![format!("remove {a}: {e}")])?;
            unit_changed = true;
            say(&format!("Removed {a} (the move's drop-in)."));
        }
        if unit_changed {
            let r = systemctl(ctx, &["daemon-reload"]);
            if !r.ok {
                return Err(vec![format!("systemctl daemon-reload: {}", r.why())]);
            }
        }
    }
    // The skin gateways running now (K5's, or K2's old ones after a move that
    // stopped early): stopped, so K2 starts them again from its own binary.
    // Only these are waited for after the restart: an App move.json
    // recorded whose gateway doesn't run now was stopped or removed since
    // the move, and K2 has none to start.
    let gws_now = gateways::find(exec_s, user.uid);
    for l in gateways::stop(ctx, user, exec_s, &gws_now).map_err(|e| vec![e])? {
        say(&l);
    }
    let gw_apps: Vec<String> = gws_now.iter().map(|g| g.app.clone()).collect();
    say(&format!("Restarting {unit_name} ..."));
    let r = systemctl(ctx, &["restart", unit_name]);
    if !r.ok {
        return Err(vec![format!("systemctl restart {unit_name}: {}", r.why())]);
    }
    wait_ready(ctx, unit_name, &user.home, false, k2v, wait).map_err(|e| vec![format!("K2 didn't come back: {e}"), format!("Its log: journalctl -u {unit_name} -n 80")])?;
    let gw_lines = gateways::wait_back(exec_s, user.uid, &gw_apps, 120).map_err(|e| vec![format!("{unit_name} runs {k2v} again, but {e}."), format!("Its log: journalctl -u {unit_name} -n 80")])?;
    for l in gw_lines {
        say(&format!("  {l}"));
    }
    for l in gateways::not_waited(&rec.gateways, &gw_apps, &gateways::find(exec_s, user.uid), exec_s) {
        say(&format!("  {l}"));
    }
    // Every saved file is as the backup has it now.
    for (s, w, _) in plan {
        let dst = PathBuf::from(&s.from);
        let now = match s.what.as_str() {
            "k2-daemon" | "k5-cli" => read_place(ctx, user, *w, &dst).ok().flatten(),
            _ => read_plain(&dst).ok(),
        };
        if now.as_deref() != Some(s.bytes.as_slice()) {
            return Err(vec![format!("K2 {k2v} runs, but {} isn't as the backup has it. Run the move back again.", s.from)]);
        }
    }
    if stray_k5.is_some() && std::fs::symlink_metadata(k5_path).is_ok() {
        return Err(vec![format!("K2 {k2v} runs, but {} is still there. Run the move back again.", k5_path.display())]);
    }
    progress::forget(ctx);
    say("");
    say(&format!("Back on K2 {k2v}: {unit_name} runs {exec_s}; every file the backup saved is as it has it."));
    if backup.join("db").is_dir() {
        say(&format!("  The database copies from before the move are in {}/db (root's). They aren't needed: {FROM_NAME} runs on the databases as they are.", backup.display()));
        say(&format!("  Putting them back loses everything since the move, and agents then get no secret files until the owner confirms in Settings \u{2192} Vault: {CLI} study server-move (PUTTING THE DATABASES BACK)."));
    }
    say("  ~/.k2 was never moved; keep-k2-home.json stays (K2 ignores it; a later move finds the decision made).");
    if backup.join(tunnel_files::DIR).is_dir() {
        say(&format!("  The tunnel certificate and key from before the move are in {}/{} (root's).", backup.display(), tunnel_files::DIR));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &[&str]) -> Words {
        parse(s)
    }

    #[test]
    fn the_words_parse_and_refuse_strays() {
        let Words::From(f) = w(&["--from-k2", "/srv/k5"]) else { panic!("from") };
        assert_eq!(f, FromOpts { dir: "/srv/k5".into(), unit: DEFAULT_UNIT.into(), backup_dir: None, backup_done: None, wait: DEFAULT_WAIT, dry_run: false });
        let Words::From(f) = w(&["--dry-run", "--from-k2", "/r", "--unit", "k2-daemon-std", "--wait", "30"]) else { panic!("from 2") };
        assert_eq!((f.unit.as_str(), f.wait, f.dry_run), ("k2-daemon-std.service", 30, true));
        let Words::Back(b) = w(&["--back-to-k2", "/var/backups/k2-to-k5/x"]) else { panic!("back") };
        assert_eq!(b.dir, "/var/backups/k2-to-k5/x");
        assert_eq!(w(&["--from-k2", "/r", "--help"]), Words::Help);
        assert_eq!(w(&["-h", "--back-to-k2"]), Words::Help);
        for bad in [
            &["--from-k2"][..],
            &["--from-k2", "--dry-run"],
            &["--from-k2", "/a", "--from-k2", "/b"],
            &["--from-k2", "/a", "--back-to-k2", "/b"],
            &["--from-k2", "/a", "--version", "0.47.2"],
            &["--from-k2", "/a", "--bin-dir", "/x"],
            &["--from-k2", "/a", "--backup-dir", "/b", "--backup-done", "/c"],
            &["--from-k2", "/a", "--wait", "0"],
            &["--from-k2", "/a", "--wait", "soon"],
            &["--back-to-k2", "/b", "--unit", "k2-daemon"],
            &["--back-to-k2", "/b", "--backup-done", "/c"],
        ] {
            assert!(matches!(w(bad), Words::Usage(_)), "{bad:?} must be a usage error: {:?}", w(bad));
        }
        assert!(asks(&["--version", "1", "--from-k2", "/x"]));
        assert!(asks(&["--back-to-k2"]));
        assert!(!asks(&["--version", "0.47.2", "--dry-run"]));
    }

    /// A relative path is the owner's folder's: it reaches the move as an
    /// absolute one, and an absolute one as it was typed.
    #[test]
    fn a_relative_path_is_taken_from_the_owners_folder() {
        let here = std::env::current_dir().expect("a folder");
        let at = |r: &str| here.join(r).to_string_lossy().into_owned();
        assert_eq!(absolute_path("k5-0.47.6"), Ok(at("k5-0.47.6")));
        assert_eq!(absolute_path("./k5-0.47.6"), Ok(at("k5-0.47.6")));
        assert_eq!(absolute_path("/root/k5-0.47.6"), Ok("/root/k5-0.47.6".to_string()));
        let Words::From(f) = w(&["--from-k2", "rel", "--backup-dir", "b"]) else { panic!("from") };
        let f = f.resolved().expect("resolved");
        assert_eq!((f.dir, f.backup_dir, f.backup_done), (at("rel"), Some(at("b")), None));
        let Words::From(f) = w(&["--from-k2", "/r", "--backup-done", "mine"]) else { panic!("from 2") };
        assert_eq!(f.resolved().expect("resolved").backup_done, Some(at("mine")));
        let Words::Back(b) = w(&["--back-to-k2", "backup"]) else { panic!("back") };
        assert_eq!(b.resolved().expect("resolved").dir, at("backup"));
    }

    /// Every program the move runs starts in `/`, whatever folder the owner
    /// is in (the daemon user can't enter root's).
    #[test]
    fn every_program_starts_in_the_root_folder() {
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: PathBuf::from("/"), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: me, home: PathBuf::from("/home/k2") };
        assert_ne!(std::env::current_dir().expect("a folder"), Path::new("/"), "the test runs in the crate's folder");
        let root = run_root(&ctx, "pwd", &[]);
        assert_eq!((root.ok, root.text().as_str()), (true, "/"), "run as root: {}", root.err);
        if me != 0 {
            let r = as_user(&ctx, &user, "pwd", &[]);
            assert_eq!((r.ok, r.text().as_str()), (true, "/"), "run as the daemon user: {}", r.err);
        }
    }

    /// 0.47.6 opens `--from-k2` (0.47.5 held it): nothing is held, the help
    /// carries no hold, and `--back-to-k2` still reaches its own checks.
    #[test]
    fn from_k2_is_open_and_back_to_k2_still_checks() {
        assert!(std::hint::black_box(FROM_K2_OPEN), "0.47.6 opens --from-k2");
        let held_line = &held_lines()[0];
        for words in [&["--from-k2", "/r"][..], &["--from-k2", "/r", "--dry-run"], &["--back-to-k2", "/b"], &["--from-k2"]] {
            assert_eq!(held(words), None, "{words:?} is held");
        }
        assert!(!help().contains(held_line.as_str()), "the help still names the hold:\n{}", help());
        assert!(help().starts_with("Usage: "), "{}", help());
        // The words still parse to the move; its own checks answer (not
        // root, or off Linux, or a relative folder): never the hold.
        let Words::From(f) = parse(&["--from-k2", "not/absolute", "--dry-run"]) else { panic!("from") };
        let e = from_k2(&f).expect_err("not root (or off Linux)");
        assert!(!e.iter().any(|x| x.contains("comes in 0.47.6")), "--from-k2 met the hold: {e:?}");
        let Words::Back(b) = parse(&["--back-to-k2", "not/absolute", "--dry-run"]) else { panic!("back") };
        let e = back_to_k2(&b).expect_err("a relative folder (or not root) is refused");
        assert!(e.iter().any(|x| x.contains("Nothing was changed")), "its own refusal: {e:?}");
    }

    #[test]
    fn the_help_names_both_moves_the_files_and_the_backup() {
        let h = help();
        for want in ["--from-k2 <release folder>", "--back-to-k2 <backup folder>", "k5-cli-linux-<arch>", ".sig2", "k2-root-helper-linux-<arch>", "/var/backups/k2-to-k5/<time>/", "integrity_check", "RestartPreventExitStatus=77", "never stops it", "keep-k2-home.json", "no ~/.k5", "--backup-done", "--dry-run", "study server-move", "contacts no network", "/usr/local/bin/k2 a link to", "systemd user unit", "the commands it changes"] {
            assert!(h.contains(want), "help lacks {want:?}:\n{h}");
        }
        assert!(h.lines().all(|l| l.chars().count() <= 84), "a help line is too long:\n{h}");
    }

    /// The floor is [`SERVER_FROM`]: the help, the study page and the server
    /// guide name it and no other K2 0.46.x.
    #[test]
    fn every_text_of_the_move_names_the_server_floor() {
        let bridge = SERVER_FROM;
        let help = help();
        let study = include_str!("../../../../../cli/text/study/server-move.txt");
        let guide = include_str!("../../../../../docs/k5-server-move.md");
        for (name, text) in [("help", help.as_str()), ("study page", study), ("docs/k5-server-move.md", guide)] {
            assert!(text.contains(&format!("{bridge} or newer")), "{name} doesn't name the floor {bridge}");
            // The last K2 is named once more, only as the version its installer
            // is asked for.
            let last = format!("--version {}", k2_client::takeover_marker::bridge_version());
            let rest = text.replace(bridge, "").replace(&last, "");
            assert!(!rest.contains("0.46."), "{name} names a K2 0.46.x other than the bridge {bridge}");
            assert!(!text.contains("k2 update` as the") && !text.contains("k2 update brings"), "{name} says K2's update command installs something");
        }
    }

    /// What the two say about Sew and published sites is the same, word for
    /// word (the page spells the command as every page does).
    #[test]
    fn the_guide_and_the_page_say_the_same_of_sew() {
        let study = include_str!("../../../../../cli/text/study/server-move.txt").replace("k2 hostchat", "k5 hostchat");
        let guide = include_str!("../../../../../docs/k5-server-move.md");
        let words = |t: &str| -> Vec<String> {
            let t = &t[t.find("- The move doesn't upgrade Sew").expect("Sew's part")..];
            let end = "ends with \"done\":false";
            t[..t.find(end).expect("its end") + end.len()].split_whitespace().map(str::to_string).collect()
        };
        let guide = words(guide);
        assert_eq!(guide, words(&study));
        assert!(guide.join(" ").contains("k5 hostchat rollback --accept-data-loss The owner confirms with their password."));
    }

    /// The script that puts the database copies back is the same in the guide
    /// and the study page (the real-K2 test runs it).
    #[test]
    fn the_guide_and_the_page_have_one_restore_script() {
        let study = include_str!("../../../../../cli/text/study/server-move.txt");
        let guide = include_str!("../../../../../docs/k5-server-move.md");
        let from = |t: &str, indent: &str| -> String {
            let t = &t[t.find("# restore-k2-db.sh <").expect("the script")..];
            let t = &t[..t.find("echo \"Done. What was there before is in $A\"").expect("its end")].trim_end();
            t.lines().map(|l| format!("{}\n", l.strip_prefix(indent).unwrap_or(l))).collect()
        };
        let script = from(guide, "");
        assert_eq!(script, from(study, "    "));
        for want in ["-wal -shm -journal", "tr % /", "k2-threads.redb", "systemctl stop", "integrity_check", "-init /dev/null", "[ \"$r\" = ok ] || exit 1", "id -u", "databaseOrder"] {
            assert!(script.contains(want), "the script lacks {want:?}");
        }
        for t in [study, guide] {
            assert!(t.contains("Settings \u{2192} Vault"), "the vault's confirm isn't said");
        }
        // Everything that can refuse does so before the daemon is stopped.
        let stop = script.find("systemctl stop").expect("stop");
        for check in ["id -u", "command -v sqlite3", "getent passwd", "\"user\\\":", "databaseOrder", "$m=k5", "isn't a plain file"] {
            assert!(script.find(check).unwrap_or_else(|| panic!("no {check:?}")) < stop, "{check} after the stop");
        }
    }

    /// The commands that bring a K2 server the last K2, the same in the
    /// guide and the study page: K2's own feed (never a K5 release) and its
    /// installer, as root for the daemon user, then a restart.
    #[test]
    fn the_guide_and_the_page_say_how_to_update_k2() {
        let study = include_str!("../../../../../cli/text/study/server-move.txt");
        let guide = include_str!("../../../../../docs/k5-server-move.md");
        for (name, text) in [("study page", study), ("docs/k5-server-move.md", guide)] {
            for want in [
                "apt-get install -y minisign",
                "curl -fsSLO https://github.com/Alakazam-211/K2/releases/download/k2-feed/install-daemon.sh",
                format!("sh install-daemon.sh --user \"k2\" --version {} --no-service", k2_client::takeover_marker::bridge_version()).as_str(),
                "systemctl restart k2-daemon.service",
            ] {
                assert!(text.contains(want), "{name} lacks {want:?}");
            }
        }
        assert!(study.contains("\nUPDATE K2"), "the refusal names this part of the page");
    }

    #[test]
    fn root_and_linux_are_required() {
        assert!(not_root_lines().join(" ").contains("runs as root"));
        assert!(not_root_lines().join(" ").contains("Nothing was changed."));
        assert!(not_linux_lines().join(" ").contains("Upgrade to K5"));
    }

    /// The default unit is one K5's server rule takes as K2's server unit.
    #[test]
    fn the_unit_must_be_k2s_server_unit() {
        assert!(check_unit_name(DEFAULT_UNIT).is_ok());
        assert!(check_unit_name("k2-daemon-std.service").is_ok());
        let cg = format!("0::/system.slice/{DEFAULT_UNIT}\n");
        assert_eq!(server_home::system_unit_from_cgroup(&cg).as_deref(), Some(DEFAULT_UNIT));
        for bad in ["sshd.service", "k2-daemon@x.service", "k2-daemon", "k5-daemon.service", "k2-daemon;rm.service", "k2-node.service"] {
            let e = check_unit_name(bad).expect_err(bad);
            assert!(e[0].contains(bad), "{e:?}");
        }
    }

    #[test]
    fn the_unit_must_be_loaded_run_as_a_user_and_running() {
        assert!(check_unit_state("k2-daemon.service", "loaded", "k2", "active", "4242").is_ok());
        let e = check_unit_state("k2-daemon.service", "not-found", "", "inactive", "0").unwrap_err();
        assert!(e[0].contains("no system unit") && e[0].contains("LoadState=not-found"), "{e:?}");
        for u in ["", "root", "0"] {
            let e = check_unit_state("k2-daemon.service", "loaded", u, "active", "1").unwrap_err();
            assert!(e[0].contains("as root"), "{u:?}: {e:?}");
        }
        for (a, p) in [("inactive", "0"), ("failed", "0"), ("active", ""), ("activating", "9")] {
            let e = check_unit_state("k2-daemon.service", "loaded", "k2", a, p).unwrap_err();
            assert!(e[0].contains("isn't running"), "{a} {p}: {e:?}");
            assert!(e[1].contains("systemctl start k2-daemon.service"), "{e:?}");
        }
        assert!(check_user_name("k2").is_ok());
        assert!(check_user_name("_svc-1").is_ok());
        for bad in ["", "K2", "k2;id", "1k2", "a b", &"x".repeat(33)] {
            assert!(check_user_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn execstart_must_be_k2_daemon_and_home_must_agree() {
        assert!(check_exec("/home/k2/.local/bin/k2-daemon").is_ok());
        assert!(check_exec("/usr/local/bin/k2-daemon").is_ok());
        for bad in ["k2-daemon", "/usr/bin/k2", "/opt/k2/k2-daemon.sh", "/home/k2/.local/bin/k5-daemon"] {
            assert!(check_exec(bad).unwrap_err()[0].contains(bad), "{bad}");
        }
        assert!(check_home(None, "/home/k2").is_ok());
        assert!(check_home(Some("/home/k2/"), "/home/k2").is_ok());
        let e = check_home(Some("/srv/k2"), "/home/k2").unwrap_err();
        assert!(e[0].contains("HOME=/srv/k2") && e[0].contains("/home/k2"), "{e:?}");
        let c = competing_unit_lines("/home/k2/.config/systemd/user/k2-daemon.service", "k2-daemon.service");
        assert!(c[0].contains("user unit") && c[1].contains("Two supervisors"), "{c:?}");
    }

    fn facts(f: impl FnOnce(&mut server_home::ServerFacts)) -> server_home::ServerFacts {
        let mut s = server_home::ServerFacts { linux: true, desktop_app: None, display: None, display_manager: None, system_unit: Some(DEFAULT_UNIT.into()) };
        f(&mut s);
        s
    }

    /// The server rule refuses with the fact that decided it.
    #[test]
    fn a_desktop_is_refused_and_says_which_fact() {
        assert!(check_server(&facts(|_| {})).is_ok());
        assert!(check_server(&facts(|f| {
            f.system_unit = None;
        }))
        .is_ok());
        let cases: Vec<(server_home::ServerFacts, &str)> = vec![
            (facts(|f| f.linux = false), "isn't Linux"),
            (facts(|f| f.desktop_app = Some(PathBuf::from("/usr/bin/k5-app"))), "/usr/bin/k5-app"),
            (facts(|f| f.display = Some("DISPLAY")), "DISPLAY is set"),
            (
                facts(|f| {
                    f.system_unit = None;
                    f.display_manager = Some(PathBuf::from("/etc/X11/default-display-manager"));
                }),
                "/etc/X11/default-display-manager",
            ),
        ];
        for (f, want) in cases {
            let e = check_server(&f).expect_err(want);
            assert!(e[0].contains(want), "{want}: {e:?}");
            assert!(e[2].contains("Nothing was changed."), "{e:?}");
        }
    }

    /// The floor is [`SERVER_FROM`], not the desktop bridge: every K2 the
    /// hosted servers run from it up to the bridge moves; an older one, a
    /// version that isn't one, and K5 itself are refused.
    #[test]
    fn the_running_daemon_must_be_k2_at_or_above_the_server_floor() {
        let bridge = k2_client::takeover_marker::bridge_version();
        assert!(!version_lt(bridge, SERVER_FROM), "the floor {SERVER_FROM} is above the bridge {bridge}");
        assert_eq!(SERVER_FROM, "0.46.18");
        for v in ["0.46.18", "0.46.19", "0.46.20", "0.46.21", bridge, "0.46.22"] {
            assert!(check_running("K2", v, SERVER_FROM).is_ok(), "K2 {v} must move");
        }
        for old in ["0.46.17", "0.46.14", "0.45.9", "", "junk"] {
            let e = check_running("K2", old, SERVER_FROM).unwrap_err();
            assert!(e[0].contains("the move starts from K2 0.46.18 or newer"), "{old}: {e:?}");
            assert!(e[1].contains("Update K2 first") && e[1].contains("Nothing was changed."), "{old}: {e:?}");
            // Both ways that work are named, and never K2's command that
            // only shows the newest version.
            assert!(e[1].contains("Upgrade server") && e[1].contains("install-daemon.sh") && e[1].contains("UPDATE K2"), "{old}: {e:?}");
            assert!(!e.join(" ").contains("k2 update"), "{old}: {e:?}");
        }
        let e = check_running(PRODUCT, "0.47.2", SERVER_FROM).unwrap_err();
        assert!(e[0].contains("already"), "{e:?}");
    }

    #[test]
    fn only_k2s_daemon_is_replaced() {
        let x = "/home/k2/.local/bin/k2-daemon";
        assert!(check_old_daemon(x, &AtTarget::Foreign("k2".into()), "sudo k5-cli daemon install --back-to-k2 /b").is_ok());
        assert!(check_old_daemon(x, &AtTarget::Foreign("none".into()), "sudo k5-cli daemon install --back-to-k2 /b").is_ok());
        assert!(check_old_daemon(x, &AtTarget::Foreign("xy".into()), "sudo k5-cli daemon install --back-to-k2 /b").unwrap_err()[0].contains("brand mark: xy"));
        assert!(check_old_daemon(x, &AtTarget::Own, "sudo k5-cli daemon install --back-to-k2 /b").unwrap_err()[1].contains("Go back first (sudo k5-cli daemon install --back-to-k2 /b), then run the move again"));
        assert!(check_old_daemon(x, &AtTarget::Absent, "sudo k5-cli daemon install --back-to-k2 /b").unwrap_err()[0].contains("no daemon"));
        assert!(check_old_daemon(x, &AtTarget::Unreadable("denied".into()), "sudo k5-cli daemon install --back-to-k2 /b").unwrap_err()[0].contains("denied"));
    }

    #[test]
    fn the_release_must_be_a_k5_that_keeps_a_servers_home() {
        assert!(check_release_version("0.47.0").is_ok());
        assert!(check_release_version("0.47.3").is_ok());
        for bad in ["0.46.20", "", "0.47"] {
            assert!(check_release_version(bad).unwrap_err()[0].contains(FIRST_KEEPING_VERSION), "{bad}");
        }
    }

    #[test]
    fn the_release_may_be_a_k5_release_candidate_but_never_k2s() {
        assert!(check_release_version("0.47.5-rc.4").is_ok());
        assert!(check_release_version("0.47.5-rc.10").is_ok());
        assert!(check_release_version("0.47.1-rc.1").is_ok());
        for bad in ["0.46.21-rc.1", "0.47.0-rc.1", "0.47.5-rc.", "0.47.5-rc.4+x"] {
            assert!(check_release_version(bad).unwrap_err()[0].contains(FIRST_KEEPING_VERSION), "{bad}");
        }
    }

    #[test]
    fn the_homes_must_be_k2s_to_keep_with_no_k5() {
        use k2_client::k5_bridge::home_choice::HomeChoice::*;
        let (k2, k5) = (Path::new("/home/k2/.k2"), Path::new("/home/k2/.k5"));
        assert!(check_homes(k2, true, Undecided, false, k5).is_ok());
        assert!(check_homes(k2, true, Kept, false, k5).is_ok());
        assert!(check_homes(k2, false, Undecided, false, k5).unwrap_err()[0].contains("can keep"));
        assert!(check_homes(k2, true, Undecided, true, k5).unwrap_err()[0].contains("/home/k2/.k5 exists"));
        assert!(check_homes(k2, true, Fresh, false, k5).is_err());
        assert!(check_homes(k2, true, K2Name, false, k5).is_err());
    }

    #[test]
    fn small_readers() {
        assert!(has_exit_77("77"));
        assert!(has_exit_77("1 77 SIGTERM"));
        assert!(!has_exit_77(""));
        assert!(!has_exit_77("177"));
        assert!(exit77_dropin_text().contains("\n[Service]\nRestartPreventExitStatus=77\n"));
        assert_eq!(stamp(0), "19700101T000000Z");
        assert_eq!(stamp(1_795_000_000), "20261118T110640Z");
        assert_eq!(stamp(1_796_774_400), "20261209T000000Z");
        let m = show_map("LoadState=loaded\nUser=k2\nEnvironment=HOME=/home/k2 \"X=a b\" K2_API=1\n");
        assert_eq!(show_get(&m, "User"), "k2");
        let env = env_assignments(show_get(&m, "Environment"));
        assert_eq!(env, vec![("HOME".into(), "/home/k2".into()), ("X".into(), "a b".into()), ("K2_API".into(), "1".into())]);
        assert_eq!(sha_word("abc  k5-cli-linux-x86_64\n"), "abc");
        assert!(plain_path("/var/backups/k2-to-k5/20261209T000000Z"));
        for bad in ["", "/a'b", "/a\nb", "/a\\b", "/a\"b"] {
            assert!(!plain_path(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_record_is_json_the_move_back_reads() {
        let unit = Unit {
            name: DEFAULT_UNIT.into(),
            user: "k2".into(),
            pid: "1".into(),
            fragment: "/etc/systemd/system/k2-daemon.service".into(),
            dropins: vec![],
            exit77: true,
            env: vec![],
            exec: "/home/k2/.local/bin/k2-daemon".into(),
        };
        let user = User { name: "k2".into(), uid: 1001, gid: 1001, home: PathBuf::from("/home/k2") };
        let saved = vec![("k2-daemon".to_string(), unit.exec.clone(), "ab".to_string())];
        let j = move_json(&unit, &user, "0.46.20", "0.47.3", &saved, Some("/etc/systemd/system/k2-daemon.service.d/k5-exit-77.conf"), &["k2.db".into()], None, "[{\"path\":\"/usr/local/bin/k2\",\"by\":\"root\",\"now\":\"link\",\"nowTarget\":\"k5\",\"was\":\"absent\"}]");
        let Value::Object(p) = loads(&j).expect("json") else { panic!("object") };
        assert_eq!(str_field(&p, "unit").as_deref(), Some(DEFAULT_UNIT));
        assert_eq!(str_field(&p, "k2Version").as_deref(), Some("0.46.20"));
        assert_eq!(str_field(&p, "addedDropIn").as_deref(), Some("/etc/systemd/system/k2-daemon.service.d/k5-exit-77.conf"));
        assert!(matches!(get(&p, "backupDone"), Some(Value::Null)));
        let Some(Value::Array(files)) = get(&p, "files") else { panic!("files") };
        assert_eq!(files.len(), 1);
        let backs = commands::read_back(get(&p, "commands"), Path::new("/nonexistent")).expect("commands");
        assert_eq!(backs.len(), 1);
        assert_eq!((backs[0].path.as_path(), backs[0].by, &backs[0].was), (Path::new("/usr/local/bin/k2"), Writer::Root, &commands::Was::Absent));
        assert_eq!(backs[0].left, commands::Left::Link(PathBuf::from("k5")));
    }

    /// The backup folder goes only where root alone may write: never under
    /// a folder anyone else (the daemon user) may write, never through a link.
    #[test]
    fn the_backup_goes_only_under_roots_own_folders() {
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let d = std::env::temp_dir().join(format!("k5-move-place-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("scratch");
        let set = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).expect("chmod");
        set(&d, 0o755);
        // The chain is checked up to the stand-in for / (here the scratch).
        let ctx = Ctx { root: d.clone(), test: true, me, path: FIXED_PATH.into() };
        let safe = d.join("safe");
        std::fs::create_dir(&safe).expect("safe");
        set(&safe, 0o755);
        assert_eq!(root_place(&ctx, &safe.join("a/b/c")), Ok(()), "made below a folder only root writes");
        let open = d.join("open");
        std::fs::create_dir(&open).expect("open");
        set(&open, 0o777);
        let e = root_place(&ctx, &open.join("b")).expect_err("a folder others may write");
        assert!(e.contains("no one else may write"), "{e}");
        set(&open, 0o775);
        assert!(root_place(&ctx, &open.join("b")).is_err(), "group-writable");
        let link = d.join("link");
        std::os::unix::fs::symlink(&safe, &link).expect("link");
        assert!(root_place(&ctx, &link.join("b")).is_err(), "through a link");
        let other = Ctx { root: d.clone(), test: true, me: me.wrapping_add(1), path: FIXED_PATH.into() };
        // Every folder up to the stand-in counts, not only the nearest one.
        let deep = safe.join("x");
        std::fs::create_dir(&deep).expect("deep");
        set(&deep, 0o755);
        set(&safe, 0o777);
        assert!(root_place(&ctx, &deep.join("b")).is_err(), "an open folder two levels up");
        set(&safe, 0o755);
        assert!(root_place(&other, &safe.join("b")).is_err(), "a folder someone else owns");
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    /// Root's one read under the daemon user's home (daemon.port): no link
    /// at any component, and a FIFO or other non-file is refused at once
    /// (it used to hang the move).
    #[test]
    fn roots_read_below_the_home_takes_only_a_regular_file_and_no_link() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let d = std::env::temp_dir().join(format!("k5-move-below-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join(".k2")).expect("scratch");
        std::fs::write(d.join(".k2/daemon.port"), b"20100\n").expect("port");
        assert_eq!(read_below(&d, &[".k2", "daemon.port"], 16).expect("a plain file"), b"20100\n");
        assert_eq!(read_below(&d, &[".k2", "daemon.port"], 3).expect("capped"), b"201");
        // A FIFO: refused, and at once (the open doesn't block).
        std::fs::remove_file(d.join(".k2/daemon.port")).expect("remove");
        let fifo = CString::new(d.join(".k2/daemon.port").as_os_str().as_bytes()).expect("path");
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0, "mkfifo");
        let t = Instant::now();
        let e = read_below(&d, &[".k2", "daemon.port"], 16).expect_err("a FIFO");
        assert!(e.contains("not a regular file"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(2), "it waited on the FIFO");
        // A link at the last component, and at a folder on the way.
        std::fs::remove_file(d.join(".k2/daemon.port")).expect("remove");
        std::fs::write(d.join("elsewhere"), b"1").expect("elsewhere");
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join(".k2/daemon.port")).expect("link");
        assert!(read_below(&d, &[".k2", "daemon.port"], 16).is_err(), "a link at the name");
        std::fs::rename(d.join(".k2"), d.join("real")).expect("rename");
        std::os::unix::fs::symlink(d.join("real"), d.join(".k2")).expect("dir link");
        std::fs::write(d.join("real/plain"), b"7").expect("plain");
        assert_eq!(read_below(&d, &["real", "plain"], 16).expect("no link"), b"7");
        assert!(read_below(&d, &[".k2", "plain"], 16).is_err(), "a link on the way");
        assert!(read_below(&d, &["..", "x"], 16).is_err(), "no ..");
        std::fs::remove_dir_all(&d).expect("clean up");
    }

    /// A root helper's version, read from its build marker, is the whole
    /// version: a release candidate keeps its -rc.N.
    #[test]
    fn a_root_helpers_version_keeps_its_release_candidate() {
        let marker = |v: &str| format!("\x7fELF..K2_ROOT_HELPER_BUILD v={v} proto=26 arch=x86_64;..").into_bytes();
        assert_eq!(helper_version(&marker("0.47.5-rc.6")).as_deref(), Some("0.47.5-rc.6"));
        assert_eq!(helper_version(&marker("0.47.6")).as_deref(), Some("0.47.6"));
        assert_eq!(helper_version(b"old root helper 0.46.18\n"), None);
    }

    #[test]
    fn the_http_head_is_read_strictly() {
        assert_eq!(http_head(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n"), None, "not complete");
        let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        assert_eq!(http_head(ok), Some(Ok((ok.len() - 2, Some(2)))));
        let no_len = b"HTTP/1.0 200 OK\r\nServer: x\r\n\r\nbody";
        assert_eq!(http_head(no_len), Some(Ok((no_len.len() - 4, None))));
        assert!(matches!(http_head(b"HTTP/1.1 404 Not Found\r\n\r\n"), Some(Err(_))));
        assert!(matches!(http_head(b"SSH-2.0-x\r\n\r\n"), Some(Err(_))));
    }

    #[test]
    fn hashes_and_chains_and_lines() {
        assert_eq!(sha_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let d = std::env::temp_dir().join(format!("k5-move-chain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a")).expect("scratch");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::set_permissions(d.join("a"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert_eq!(root_chain(&d.join("a"), &d, me), Ok(()));
        assert!(root_chain(&d.join("a"), &d, me.wrapping_add(1)).is_err(), "another owner");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o775)).expect("chmod");
        assert!(root_chain(&d.join("a"), &d, me).is_err(), "a group-writable folder above");
        std::fs::remove_dir_all(&d).expect("clean up");
        let h = half_moved_lines(&["the root helper at /usr/local/libexec/k2-root-helper is v0.47.2, a K5 build".into()], Some(Path::new("/var/backups/k2-to-k5/X")));
        assert!(h[0].contains("half-moved") && h[1].contains("v0.47.2"), "{h:?}");
        assert!(h[2].contains("--back-to-k2 /var/backups/k2-to-k5/X"), "{h:?}");
        assert!(h[3].contains("Nothing was changed"), "{h:?}");
        let s = self_lines(Path::new("/home/admin/k5/k5-cli-linux-x86_64"), "/home/admin/k5 isn't root's alone");
        assert!(s[0].contains("/home/admin/k5/k5-cli-linux-x86_64") && s[1].contains("/root"), "{s:?}");
        assert_eq!(FIXED_PATH, "/usr/sbin:/usr/bin:/sbin:/bin");
    }

    /// Refusals come before any write: every check in from_k2 runs before
    /// the backup folder is made, and the swap only after move.json.
    #[test]
    fn every_check_comes_before_the_first_write() {
        let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/daemon/move_k2.rs")).expect("read");
        let body = &src[src.find("fn from_k2(").expect("from_k2")..src.find("fn back_to_k2(").expect("back")];
        let at = |n: &str| body.find(n).unwrap_or_else(|| panic!("no {n:?}"));
        let first_write = at("backup::take(");
        for check in ["check_self(&ctx, None)", "check_self(&ctx, exec.parent())", "check_release(", "check_unit_name(", "user_units::lines(", "check_server(", "check_running(", "check_old_daemon(", "half_moved_lines(", "check_homes(", "commands::plan(", "space::short_lines(", "check_exec(", "check_home(", "competing_unit_lines(", "writer_for(&ctx, &user, &exec)", "root_place(&ctx, &backup)", "if o.dry_run {"] {
            assert!(at(check) < first_write, "{check} after the first write");
        }
        // The backup writes move.json last, and from_k2 changes the server
        // only after it.
        let taken = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/families/daemon/move_k2/backup.rs")).expect("read");
        let taken = &taken[taken.find("fn write_all(").expect("write_all")..taken.find("#[cfg(test)]").expect("tests")];
        let last = taken.find("root_replace(&backup.join(MOVE_JSON)").expect("move.json");
        for before in [".create(backup)", "commands::save(", "stores::copy_all(", "tunnel_files::save("] {
            assert!(taken.find(before).unwrap_or_else(|| panic!("no {before:?}")) < last, "{before} after move.json");
        }
        assert!(!taken[last..].contains("copy_all(") && !taken[last + 10..].contains("write_new("), "something is written after move.json");
        let record = first_write;
        // Each step is written down after it, never before.
        for (step, after) in [("progress::HELPER", "root_replace(&helper_path, &rel.helper"), ("progress::DAEMON", "put_binary(&ctx, &user, w_daemon"), ("progress::COMMANDS", "commands::When::AfterRestart"), ("progress::COMMAND)", "commands::When::BeforeRestart"), ("progress::RESTART", "systemctl(&ctx, &[\"restart\""), ("done.finished(", "wait_ready(")] {
            assert!(at(after) < at(step), "{step} is written down before it is done");
        }
        assert!(first_write < at("progress::Progress::begin("), "a move is on record before its backup is");
        // k2 runs this product's CLI only once this product's daemon runs;
        // the move back takes k5 away only after k2 is K2's again.
        assert!(at("commands::When::BeforeRestart") < at("put_binary(&ctx, &user, w_daemon"));
        assert!(at("wait_ready(&ctx, &unit.name, &user.home, true, &rel.version, o.wait).map_err(failed)") < at("commands::When::AfterRestart"), "the k2 links change before the restart");
        assert!(src.contains("for b in cmd_todo.iter().rev() {"), "the move back's commands go in the move's order");
        for change in ["root_replace(Path::new(p), exit77_dropin_text()", "root_replace(&helper_path, &rel.helper", "put_binary(&ctx, &user, w_daemon", "commands::apply(", "gateways::stop(", "systemctl(&ctx, &[\"restart\""] {
            assert!(record < at(change), "{change} before move.json");
        }
        assert!(!body.contains("\"stop\""), "the move never stops the unit");
        // The gateways stopped are a scan made after the swap, right before
        // the stop: none started meanwhile is missed, no ended pid kept.
        let stop = at("gateways::stop(");
        let scan = body[..stop].rfind("gateways::find(").expect("a scan before the stop");
        assert!(at("put_binary(&ctx, &user, w_daemon") < scan, "the gateways stopped were scanned before the swap");
        // The move back: the kernel checks come off before an older root
        // helper goes in, and the commands are checked before the restart.
        let back = &src[src.find("fn back_to_k2(").expect("back")..src.find("#[cfg(test)]\nmod tests").expect("tests")];
        let at = |n: &str| back.find(n).unwrap_or_else(|| panic!("no {n:?} in back_to_k2"));
        assert!(at("kernel_checks::unload(") < at("root_replace(&dst, &s.bytes, 0o755)"), "unload after the helper is replaced");
        assert!(at("isn't as the backup has it after putting it back") < at("systemctl(ctx, &[\"restart\", unit_name])"), "the commands checked after the restart");
    }
}

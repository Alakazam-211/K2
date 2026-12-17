//! The daemon's boot sequence and process-level helpers (moved out of
//! `src/main.rs` in 0.45.1, quiet-gate PRD §5.5).
//!
//! `main.rs` used to re-declare all ~140 modules privately, so the crate
//! compiled every module twice (lib + bin) and `cargo test -p k2-daemon`
//! ran the ~2,400 unit tests twice. The binary now links this library and
//! calls [`run`]; there is one module graph and one copy of every static.

use std::fs;
#[cfg(unix)]
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use tokio::net::TcpListener;
use tokio::sync::broadcast;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::log_debug;

use crate::events::{DaemonBroadcastSink, WireEvent, EVENT_CHANNEL_CAP};
// The boot code names sibling modules unqualified (`boot_status::…`,
// `mail::…`), as it did when it was the crate root.
use crate::*;

#[cfg(test)]
mod early_cli_tests {
    use super::early_cli_dispatch;

    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("k2-daemon".to_string())
            .chain(args.iter().map(|s| (*s).to_string()))
            .collect()
    }

    #[test]
    fn version_long_exits_zero_without_booting() {
        assert_eq!(early_cli_dispatch(&argv(&["--version"])), Some(0));
    }

    #[test]
    fn version_short_exits_zero() {
        assert_eq!(early_cli_dispatch(&argv(&["-V"])), Some(0));
    }

    #[test]
    fn help_exits_zero() {
        assert_eq!(early_cli_dispatch(&argv(&["--help"])), Some(0));
        assert_eq!(early_cli_dispatch(&argv(&["-h"])), Some(0));
    }

    #[test]
    fn version_with_trailing_garbage_still_short_circuits() {
        // The historical trap was `k2-daemon --version` booting; trailing
        // junk must not re-enable a full boot either.
        assert_eq!(early_cli_dispatch(&argv(&["--version", "extra"])), Some(0));
    }

    #[test]
    fn bare_argv_continues_to_boot() {
        assert_eq!(early_cli_dispatch(&argv(&[])), None);
    }
}

/// The daemon entry point (`src/main.rs` calls only this).
pub fn run() {
    // ── Early CLI short-circuit (MUST be absolute first) ────────────
    //
    // Live-fire footgun (scout 2026-08, a customer box before that): any probe of
    // `k2-daemon --version` used to fall through into a FULL daemon boot
    // — second process, second port claim (ephemeral fallback), second
    // frpc, and worst of all DUPLICATE claude --resume peers on the same
    // workspace trees (Mode-1 MIXED reset / Mode-2 foreign commits).
    // Tribal knowledge was "do not run --version"; the code must make it
    // safe. See wiki Ops - Tunnel Port-Desync and Resilience.
    //
    // Also short-circuit --help. Real boot never sees these args.
    //
    // `k2 vault run`'s helper goes first, on the raw argv: everything after
    // its `--` is another program's arguments, which may be "--skin-gateway"
    // or "--version", or not UTF-8 (`std::env::args` panics on that).
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // A command line this build doesn't take is refused before anything
    // else, and before any home is read (crate::daemon_argv): an unknown
    // argument once booted a real daemon (a K5 daemon given brand k2's
    // --k5-person-check took over the person's ~/.k2).
    if let Err(usage) = crate::daemon_argv::check(&raw_args) {
        eprintln!("{usage}");
        std::process::exit(crate::daemon_argv::EXIT_USAGE);
    }
    // The switch to K5 (K2 0.46.20, PRD 11.2): before anything else, a
    // pending switch stops this daemon (77), whatever the arguments or the
    // environment say; then the vault retire mode; then K5's marker.
    #[cfg(k2_bridge_serve)]
    crate::k5_handover::boot::first(&raw_args);
    // K5's takeover undo of the home move (PRD 6.9 step 9's undo): the
    // engine runs this binary with it after stopping K5's daemon. Before the
    // boot's move lock: the rollback takes the move lock itself.
    #[cfg(all(unix, k2_bridge_receive))]
    if raw_args.get(1).is_some_and(|a| a == crate::k5_takeover::UNDO_HOME_ARG) {
        std::process::exit(crate::k5_takeover::undo_home_main());
    }
    // The undo's delete of K5's vault items (only this program may delete
    // them); it reads no home and takes no lock.
    #[cfg(all(target_os = "macos", k2_bridge_receive))]
    if raw_args.get(1).is_some_and(|a| a == crate::k5_takeover::VAULT_SWEEP_ARG) {
        std::process::exit(crate::k5_takeover::vault_sweep_main());
    }
    // A K5 build has no first check; it takes the move lock here instead.
    #[cfg(k2_bridge_receive)]
    crate::boot_move_lock::take_or_exit(&raw_args);
    if raw_args.get(1).is_some_and(|a| a == crate::vault::run::ARG) {
        release_boot_move_lock();
        std::process::exit(crate::vault::run::run_from_args(&raw_args));
    }
    // Agent Isolation M1: the exec helper an isolated terminal starts
    // through (join the agent's cgroup, apply its fence, exec the program).
    // Same rule as the vault helper: raw argv, before anything else.
    if raw_args.get(1).is_some_and(|a| a == k2_core::agent_fence::ARG) {
        release_boot_move_lock();
        std::process::exit(k2_core::agent_fence::run_from_args(&raw_args));
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().skip(1).any(|a| a == "--skin-gateway") {
        release_boot_move_lock();
        std::process::exit(skin_gateway::run_from_args(&args));
    }
    if let Some(code) = early_cli_dispatch(&args) {
        std::process::exit(code);
    }
    #[cfg(windows)]
    quiet_error_boxes();
    // Windows: launchd's KeepAlive (see keep_alive): supervise the daemon
    // instead of being it.
    #[cfg(windows)]
    if args.iter().skip(1).any(|a| a == crate::keep_alive::ARG) {
        release_boot_move_lock();
        std::process::exit(crate::keep_alive::run());
    }

    // Runtime stage H: before any thread or child exists, keep systemd's
    // NOTIFY_SOCKET for a hand-off (and drop it from the environment every
    // child inherits) and record the executable path.
    crate::handoff::capture_process_context();
    // The service manager's daemon.stderr.log / daemon.stdout.log rotate at
    // 50 MB, 3 kept (stderr_log); a no-op when stderr is not that file.
    crate::stderr_log::start();

    // Real daemon path — boot the multi-thread tokio runtime and
    // run the async main body.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build tokio runtime");
    rt.block_on(async_main());
    // Handed off to a successor: stop every task of the main runtime (all
    // loops, every daemon-served connection) without waiting on them, then
    // pump the App splices the splice runtime still owns until they close.
    if crate::handoff::handed_off() {
        rt.shutdown_background();
        crate::handoff::drain_then_exit();
    } else {
        // A stop: blocking work still running (a handler waiting on the
        // database, a child that never answers) gets a short grace, then
        // the process exits anyway. Dropping the runtime would wait for
        // it forever, and the daemon would never quit.
        crate::daemon_stop::finish_runtime(rt, crate::daemon_stop::RUNTIME_DRAIN_LIMIT);
    }
    // Windows: say why this daemon ended, for the keep-alive supervisor
    // (quit: 0; anything else: start me again).
    #[cfg(windows)]
    std::process::exit(crate::daemon_stop::windows_exit_code());
}

/// Windows: no modal "unable to start correctly (0xc0000142)" or
/// "missing DLL / no disk" box from the daemon or anything it starts. The
/// error mode is inherited, so a helper that fails to load (a powercfg or
/// a CLI shim under a stressed desktop) ends with its exit code, which K2
/// already reads, instead of a dialog on the person's screen. Crash boxes
/// (`SEM_NOGPFAULTERRORBOX`) are left as they are.
#[cfg(windows)]
fn quiet_error_boxes() {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOOPENFILEERRORBOX: u32 = 0x8000;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    // SAFETY: plain flag setter; it returns the previous mode, which is
    // OR-ed back in so nothing already set is dropped.
    unsafe {
        let old = SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX);
        SetErrorMode(old | SEM_FAILCRITICALERRORS | SEM_NOOPENFILEERRORBOX);
    }
}

#[cfg(all(test, windows))]
mod quiet_error_box_tests {
    #[test]
    fn the_error_mode_holds_and_a_child_inherits_it() {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetErrorMode() -> u32;
            fn SetErrorMode(mode: u32) -> u32;
        }
        const NAME: &str = "daemon_main::quiet_error_box_tests::the_error_mode_holds_and_a_child_inherits_it";
        // Child mode: report the mode this process started with. (A native
        // child: PowerShell's runtime sets these bits itself.)
        if let Ok(out) = std::env::var("QUIET_ERROR_PROBE_OUT") {
            // SAFETY: a plain getter.
            std::fs::write(out, unsafe { GetErrorMode() }.to_string()).expect("write the probe result");
            return;
        }
        let child_mode = || -> u32 {
            let out = std::env::temp_dir().join(format!("k2-error-mode-{}.txt", std::process::id()));
            let st = k2_core::bg_proc::command(std::env::current_exe().unwrap())
                .args([NAME, "--exact", "--test-threads=1"])
                .env("QUIET_ERROR_PROBE_OUT", &out)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .expect("re-run this test as the child");
            assert!(st.success(), "{st:?}");
            let v = std::fs::read_to_string(&out).expect("probe result");
            let _ = std::fs::remove_file(&out);
            v.trim().parse().unwrap_or_else(|e| panic!("{e}: {v}"))
        };
        // SAFETY: plain getter / setter of this test process's own mode.
        unsafe { SetErrorMode(0) };
        assert_eq!(child_mode() & 0x8001, 0, "a child of a default-mode parent has the boxes on");
        super::quiet_error_boxes();
        // SAFETY: a plain getter.
        let mode = unsafe { GetErrorMode() };
        assert_eq!(mode & 0x8001, 0x8001, "{mode:#x}");
        // A child starts with the same mode (no CREATE_DEFAULT_ERROR_MODE).
        assert_eq!(child_mode() & 0x8001, 0x8001, "the child inherits the quiet mode");
    }
}

/// Pure early-arg dispatch. Returns `Some(exit_code)` when the process
/// should exit without booting; `None` to continue into the daemon.
///
/// Accepts both GNU long form and short form so shell scripts and
/// `binary --version` (the historical trap) are safe.
/// Whether this start becomes one of the helpers `run` dispatches instead
/// of the daemon: the vault-run helper, the agent-exec helper, the skin
/// gateway, and (Windows) the keep-alive supervisor. A helper never takes
/// the home's move lock (`boot_move_lock`) nor says anything about it: its
/// output is its child's, or a protocol. The same conditions as the
/// dispatch in `run` (raw argv here; a vault-run child's arguments after its
/// `--` never count, since `--vault-run` is decided first). Only a build
/// with the bridge has the move lock.
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
pub(crate) fn runs_as_helper(raw_args: &[std::ffi::OsString]) -> bool {
    let first = raw_args.get(1);
    first.is_some_and(|a| a == crate::vault::run::ARG)
        || first.is_some_and(|a| a == k2_core::agent_fence::ARG)
        || raw_args.iter().skip(1).any(|a| a == "--skin-gateway")
        || (cfg!(windows) && raw_args.iter().skip(1).any(|a| a == crate::keep_alive::ARG))
}

/// What a start asks only to print (`--version` / `-V`, `--help` / `-h`,
/// as any token after the program name). The one reading of it: the early
/// dispatch below prints and exits on it, and the boot's move lock
/// (`boot_move_lock::only_prints`) takes no lock for it, so the two can't
/// drift apart. A token that isn't UTF-8 is never one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrintOnly {
    Version,
    Help,
}

/// See [`PrintOnly`]; `args[0]` is the program.
pub(crate) fn print_only<S: AsRef<std::ffi::OsStr>>(args: &[S]) -> Option<PrintOnly> {
    // Skip argv[0]. Any remaining token that is a version/help flag
    // short-circuits — we don't require it to be the only arg (so
    // `k2-daemon --version --garbage` still prints version, never boots).
    for a in args.iter().skip(1) {
        match a.as_ref().to_str() {
            Some("--version" | "-V") => return Some(PrintOnly::Version),
            Some("--help" | "-h") => return Some(PrintOnly::Help),
            _ => {}
        }
    }
    None
}

fn early_cli_dispatch(args: &[String]) -> Option<i32> {
    match print_only(args)? {
        PrintOnly::Version => {
            // Same string systemctl / release notes use.
            println!("k2-daemon {}", env!("CARGO_PKG_VERSION"));
            Some(0)
        }
        PrintOnly::Help => {
            print_daemon_help();
            Some(0)
        }
    }
}

fn print_daemon_help() {
    println!(
        "k2-daemon {} — {} persistent-agent daemon\n\n\
         Usage:\n\
           k2-daemon                 Boot the daemon (normally via systemd/launchd)\n\
           k2-daemon --version | -V  Print version and exit (does NOT boot)\n\
           k2-daemon --help | -h     Show this help and exit\n\
           k2-daemon --keep-alive    Windows: run the daemon and start it again after a crash or restart\n\
           k2-daemon --skin-gateway --listen 127.0.0.1:N --upstream http://127.0.0.1:DAEMON [--root DIR]\n\
                                     Internal: official skin site helper (published kind=skin)\n\n\
         Every mode this build takes (any other argument is refused, exit 2):\n\
         {}\n\
         Do not run a second bare `k2-daemon` next to the supervised service —\n\
         a singleton lock refuses a concurrent boot (see ~/.k2/daemon.lock).",
        env!("CARGO_PKG_VERSION"),
        PRODUCT_NAME,
        crate::daemon_argv::help_lines().trim_end()
    );
}

/// Let go of the move lock this process took at boot
/// (`crate::boot_move_lock`): once `daemon.lock` is held, or before this
/// process becomes a helper or the supervisor instead of the daemon.
fn release_boot_move_lock() {
    #[cfg(any(k2_bridge_serve, k2_bridge_receive))]
    crate::boot_move_lock::release();
}

/// The home move's names for this boot (brand k5), and whether K5's
/// takeover engine said go (`k5_takeover::before_move`, PRD 11.3). A
/// pending switch without the engine's go stops the daemon here; after a
/// go, the boot checks the move landed (`k5_takeover::after_go`).
#[cfg(k2_bridge_receive)]
fn k5_move_names() -> (k2_core::home_move::FixedHomeNames, bool) {
    use k2_core::home_move::HomeNames;
    let brand = k2_core::home_move::BrandHomeNames;
    #[cfg(unix)]
    let mut went = false;
    #[cfg(not(unix))]
    let went = false;
    // A server's kept home (`server_keeps_home`) is never moved, whichever
    // home the takeover gate below reads: this daemon's home is ~/.k2 in
    // place for good.
    #[cfg(all(unix, k2_bridge_receive))]
    if kept_home_here() {
        k2_core::log_debug!("[daemon/boot] this server keeps K2's home in place: no K5 home move");
        return (k2_core::home_move::FixedHomeNames { moves: false, new: brand.new_name().to_string(), old: brand.old_name().to_string() }, false);
    }
    #[cfg(unix)]
    let moves = brand.moves_home()
        && match crate::k5_takeover::before_move() {
            crate::k5_takeover::Gate::Hold(why) => {
                eprintln!("[daemon/boot] K5 home move held at this start: {why} (this daemon goes on with the home as it is)");
                false
            }
            // The Steward's M2: a switch is pending and the engine didn't
            // say go. Never boot on K2's home with a switch half done: exit
            // out of the supervisor; K5's app recovers at its next launch.
            crate::k5_takeover::Gate::Stop(why) => {
                eprintln!("[daemon/boot] a switch from K2 is pending and K5's takeover engine didn't say go ({why}): starting nothing; K5's app finishes or undoes the switch at its next launch");
                release_boot_move_lock();
                std::process::exit(crate::k5_home::stop_for_good());
            }
            crate::k5_takeover::Gate::Go => {
                k2_core::log_debug!("[daemon/boot] K5's takeover engine said go: moving the home");
                went = true;
                true
            }
            crate::k5_takeover::Gate::NoTakeover => true,
        };
    #[cfg(not(unix))]
    let moves = brand.moves_home();
    (k2_core::home_move::FixedHomeNames { moves, new: brand.new_name().to_string(), old: brand.old_name().to_string() }, went)
}

/// Whether this daemon's home is a server's kept ~/.k2
/// (`home_choice::HomeChoice::Kept`, at the home `paths::k2_home` reads).
#[cfg(all(unix, k2_bridge_receive))]
fn kept_home_here() -> bool {
    k2_core::paths::home_override().is_none()
        && k2_core::paths::home_dir().is_some_and(|h| k2_core::k5_bridge::home_choice::decide(&h) == k2_core::k5_bridge::home_choice::HomeChoice::Kept)
}

/// On a server (`k5_bridge::server_home`: Linux, no desktop app of K2 or
/// K5, no display, and K2's server unit or no display manager), beside
/// K2's undecided home: record "keep K2's home in place" and boot on
/// ~/.k2 (`Ok`). Anywhere else, or when the decision can't be written,
/// `Err(why)`: the boot holds as before (exit 77), and the caller logs one
/// line with `why` ([`server_hold_line`]). Nothing in ~/.k2 or ~/.k5 is
/// written, moved or linked here.
#[cfg(all(unix, k2_bridge_receive))]
fn server_keeps_home(home: &std::path::Path) -> Result<(), String> {
    use k2_core::k5_bridge::{home_choice, server_home};
    let facts = server_home::facts_here(home);
    if let Some(why) = facts.why_not_server() {
        return Err(format!("this is not a server ({why})"));
    }
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    match home_choice::keep_k2_home(home, uid) {
        Ok(()) if home_choice::decide(home) == home_choice::HomeChoice::Kept => {
            eprintln!("[daemon/boot] a server ({}): K5 keeps K2's home {} in place (recorded; nothing moved)", facts.describe(), k2_core::paths::k2_home_in(home).display());
            Ok(())
        }
        Ok(()) => Err("this is a server, but the decision to keep K2's home didn't read back".to_string()),
        Err(e) => Err(format!("this is a server, but keeping K2's home couldn't be recorded ({e})")),
    }
}

/// The one line the daemon logs when it holds beside K2's undecided home
/// and exits 77 (0.47.3): what is waiting, why it didn't keep K2's home
/// (`why`, from `server_keeps_home`: which desktop app file, display
/// variable or display manager made this a desktop), and what happens next.
#[cfg(any(test, all(unix, k2_bridge_receive)))]
pub(crate) fn server_hold_line(why: &str) -> String {
    format!(
        "[daemon/boot] K2's home is here and nothing is chosen yet (Switch from K2, or Start fresh), and {why}: starting nothing, exit 77 (stopped for good; the desktop app's first screen asks, then starts the daemon again)"
    )
}

/// The commit's marker writer (brand k5; PRD 6.9 step 11).
#[cfg(k2_bridge_receive)]
fn k5_commit_marker() -> &'static dyn k2_core::home_move::HomeMarker {
    #[cfg(unix)]
    {
        &crate::k5_takeover::K5Marker
    }
    #[cfg(not(unix))]
    {
        &k2_core::home_move::NoMarker
    }
}

/// Process-held exclusive flock on `~/.k2/daemon.lock`. Dropped only
/// when the process exits — that is the singleton guarantee.
static DAEMON_SINGLETON_LOCK: std::sync::Mutex<Option<std::fs::File>> = std::sync::Mutex::new(None);

fn keep_singleton_lock(file: std::fs::File) {
    *DAEMON_SINGLETON_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(file);
}

/// Runtime stage H: after a hand-off the successor holds the lock (the
/// same open file description). Close OUR copy, or a successor that dies
/// later would leave the lock held by this draining process and block the
/// supervisor's fresh daemon for the whole drain.
#[cfg(unix)]
pub(crate) fn release_singleton_lock() {
    drop(
        DAEMON_SINGLETON_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take(),
    );
}

/// Acquire an exclusive non-blocking flock so a second daemon instance
/// cannot boot (and therefore cannot mint a second port/token, spawn a
/// second frpc, or double-resume agent sessions on the same trees).
///
/// Escape hatch: `K2_ALLOW_MULTI_DAEMON=1` (dev/tests only).
///
/// Windows takes std's exclusive LockFileEx lock on the same file (there
/// is no flock); a second daemon is refused the same way.
/// How a refused second boot's error starts (the Windows keep-alive
/// supervisor reads it as "wait", not "crashed").
#[cfg_attr(not(windows), allow(dead_code))]
const ALREADY_RUNNING: &str = "another k2-daemon is already running";

fn acquire_daemon_singleton(
    k2_dir: &std::path::Path,
    inherited: Option<std::fs::File>,
) -> Result<(), String> {
    // Runtime stage H: the predecessor handed its lock over (the same open
    // file description, so the flock is already ours). Re-assert it and
    // record our pid.
    if let Some(file) = inherited {
        #[cfg(unix)]
        {
            use std::io::{Seek, SeekFrom, Write};
            use std::os::unix::io::AsRawFd;
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc != 0 {
                return Err(format!(
                    "the handed-over daemon.lock is not lockable: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let mut f = &file;
            let _ = f.seek(SeekFrom::Start(0));
            let _ = f.set_len(0);
            let _ = writeln!(f, "{}", std::process::id());
            let _ = f.flush();
        }
        keep_singleton_lock(file);
        let _ = k2_dir;
        return Ok(());
    }
    if std::env::var_os("K2_ALLOW_MULTI_DAEMON").is_some() {
        eprintln!(
            "[daemon] WARN: K2_ALLOW_MULTI_DAEMON set — singleton lock skipped \
             (second instance can corrupt workspace trees)"
        );
        return Ok(());
    }

    let lock_path = k2_dir.join("daemon.lock");
    // D6: made 0600 (an older build's 0644 file is tightened), never
    // through a link at its name, not inherited by the daemon's children.
    let file = k2_core::home_move::open_daemon_lock(&lock_path).map_err(|e| format!("open {}: {e}", lock_path.display()))?;

    #[cfg(unix)]
    {
        use std::io::{Read, Seek, SeekFrom, Write};
        use std::os::unix::io::AsRawFd;

        let fd = file.as_raw_fd();
        // LOCK_EX | LOCK_NB — fail immediately if another live daemon holds it.
        let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            // Best-effort: report the PID written by the holder.
            let mut holder = String::new();
            {
                let mut f = &file;
                let _ = f.seek(SeekFrom::Start(0));
                let _ = f.read_to_string(&mut holder);
            }
            let holder = holder.trim();
            let who = if holder.is_empty() {
                "unknown pid".to_string()
            } else {
                format!("pid {holder}")
            };
            return Err(format!(
                "another k2-daemon is already running ({who}; lock {}). \
                 Refusing to boot a second instance — dual daemons double-resume \
                 agent sessions and corrupt git trees. \
                 Use `systemctl status k2-daemon` / `launchctl print gui/$UID/{label}`. \
                 Override only with K2_ALLOW_MULTI_DAEMON=1 (unsafe).",
                lock_path.display(),
                label = k2_core::brand::ids::LAUNCHD_DAEMON,
            ));
        }

        // Record our PID for the next contender's error message.
        // Truncate then write; flock is still held on this fd.
        let mut f = &file;
        let _ = f.seek(SeekFrom::Start(0));
        let _ = f.set_len(0);
        let _ = writeln!(f, "{}", std::process::id());
        let _ = f.flush();
    }

    #[cfg(windows)]
    {
        // Exclusive LockFileEx over the whole file: a second daemon is
        // refused. Windows locks are mandatory, so a contender can't read
        // the holder's pid through the lock: it reports the lock path.
        use std::io::{Seek, SeekFrom, Write};
        match file.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(format!(
                    "{ALREADY_RUNNING} (lock {}). \
                     Refusing to boot a second instance — dual daemons double-resume \
                     agent sessions and corrupt git trees. \
                     Quit {PRODUCT_NAME} from the tray first. \
                     Override only with K2_ALLOW_MULTI_DAEMON=1 (unsafe).",
                    lock_path.display()
                ));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("lock {}: {e}", lock_path.display()));
            }
        }
        let mut f = &file;
        let _ = f.seek(SeekFrom::Start(0));
        let _ = f.set_len(0);
        let _ = writeln!(f, "{}", std::process::id());
        let _ = f.flush();
    }

    // Keep the File (and thus the flock) alive for process lifetime.
    keep_singleton_lock(file);
    Ok(())
}

/// The singleton lock's fd, for a hand-off (`None` under
/// `K2_ALLOW_MULTI_DAEMON`, or on Windows).
#[cfg(unix)]
pub(crate) fn singleton_lock_fd() -> Option<std::os::unix::io::RawFd> {
    use std::os::unix::io::AsRawFd;
    DAEMON_SINGLETON_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map(|f| f.as_raw_fd())
}

async fn async_main() {
    k2_core::__scaffolding_marker();
    // Std-thread wakes run in this runtime (`serve_cell`); install extracted-crate hosts early.
    crate::rt::install(tokio::runtime::Handle::current());
    crate::docs_host::ensure_installed();
    crate::sql::init_host();
    crate::desktop_host::install();
    // k2-ptyd P84: hand an embedded ptyd (Linux release builds) to k2-core (no-op otherwise).
    crate::ptyd_status::register_embedded();

    // F4 (12-03): K5 beside an idle K2 home, before the person chose
    // "Switch from K2" or "Start fresh", starts nothing: no move, no home of
    // its own yet. Out of its supervisor, exit 77; the app's first screen
    // asks, and starts the daemon again after the choice.
    //
    // A server (upgrading a server changes nothing) has
    // no app to ask: there K5 keeps K2's ~/.k2 as its home, in place, and
    // records it once, under the boot's move lock (`server_keeps_home`).
    #[cfg(all(unix, k2_bridge_receive))]
    if k2_core::paths::home_override().is_none() {
        if let Some(home) = k2_core::paths::home_dir() {
            if k2_core::k5_bridge::home_choice::decide(&home) == k2_core::k5_bridge::home_choice::HomeChoice::Undecided {
                if let Err(why) = server_keeps_home(&home) {
                    eprintln!("{}", server_hold_line(&why));
                    release_boot_move_lock();
                    std::process::exit(crate::k5_home::stop_for_good());
                }
            }
        }
    }
    // 0.40.0 rebrand — one-time ~/.k2so → ~/.k2 home migration. MUST
    // run before db::shared(), the port claim, or anything else that
    // touches the home dir; the app's boot path runs the same call, so
    // whichever process boots first performs the move and the other
    // finds the migrated layout (+ compat symlink for old tooling).
    //
    // K5's home move (debut rows I3/I4): compiled only into a build that
    // receives the switch (brand k5); no other brand has the call. Before the K2SO
    // move, the DB, the port claim and the singleton lock: under the old
    // home's daemon.lock it renames ~/.k2 to ~/.k5, leaves the link,
    // rewrites stored paths (docs.redb through the docs code), then lets
    // the lock go. Outside a takeover a refusal (a daemon running, both
    // homes real, no room) changes nothing and boots on the home as it is.
    // After the takeover engine's go, K5 never runs on ~/.k2 for any
    // window: a move that refused, failed or left ~/.k2 anything but a link
    // into ~/.k5 stops the daemon (`k5_takeover::after_go`); the engine's
    // wait for the marker ends and it undoes, or the app's launch recovery.
    #[cfg(k2_bridge_receive)]
    let (k5_names, k5_went) = k5_move_names();
    #[cfg(k2_bridge_receive)]
    let k5_moved = k2_core::home_rewrite::at_boot(
        &k5_names,
        &format!("{} {}", k2_core::brand::PRODUCT_NAME, env!("CARGO_PKG_VERSION")),
        &k2_core::home_rewrite::Boot {
            extra: &[&crate::docs::home_move::DocsStore],
            // The workspace move (row I5, lane L5:
            // `run_move_workspaces_to_k5`) belongs here, between the home
            // move and the rewrite, so its workspaces are rewritten in the
            // same pass. Until then the rewrite finds workspaces moved
            // later at the next boot (it re-runs while the home link lives).
            before_rewrite: &|_home: &std::path::Path| {},
            cp: &k2_core::home_rewrite::NoCrash,
        },
    );
    #[cfg(all(unix, k2_bridge_receive))]
    if k5_went {
        let user_home = k2_core::k5_bridge::real_home::real_user_home();
        if let Some(why) = crate::k5_takeover::after_go(user_home.as_deref(), &k5_moved) {
            eprintln!("[daemon/boot] K5's takeover engine said go, but {why}: starting nothing; the engine undoes the switch, or K5's app at its next launch");
            release_boot_move_lock();
            std::process::exit(crate::k5_home::stop_for_good());
        }
    }
    #[cfg(all(not(unix), k2_bridge_receive))]
    let _ = k5_went;
    #[cfg(k2_bridge_receive)]
    match k5_moved {
        Ok(k2_core::home_rewrite::BootMove::NotThisBuild) => {}
        Ok(outcome) => k2_core::log_debug!("[daemon/boot] K5 home move: {outcome:?}"),
        // The error says where the home is (moved or not); see home_move.
        Err(e) => eprintln!("[daemon/boot] K5 home move FAILED: {e} (this daemon goes on with {})", k2_core::paths::k2_home().display()),
    }
    match k2_core::migration_home::migrate_home_dir() {
        Ok(outcome) => k2_core::log_debug!("[daemon/boot] home migration: {outcome:?}"),
        Err(e) => eprintln!("[daemon/boot] home migration FAILED: {e} — continuing on legacy layout"),
    }

    // 0.45.1 — owner-only K2 home. Before this, ~/.k2 was 0755 and
    // k2so.db / skin.db -wal / -shm were 0644, readable by every OS user
    // on the machine. Tighten BEFORE the DB opens. Explicit modes, not a
    // process umask: the umask would leak into every agent PTY and into
    // workspace files the daemon writes. Unix only; no-op on Windows.
    {
        let report = k2_core::private_home::tighten_home();
        if let Some(home) = k2_core::paths::home_dir() {
            if let Some(line) = report.log_line(&k2_core::paths::home_in_use(&home)) {
                k2_core::log_debug!("{line}");
            }
        }
    }

    // 0.40.43 — LINUX SELF-UPDATE: the boot half of the in-process binary
    // swap (see update_routes::verify_pending_update). Runs EARLY, before
    // any risky init, so a new binary that crash-loops still counts its
    // attempts and gets rolled back to the known-good backup. On the happy
    // path it just confirms the new version and clears the marker.
    #[cfg(target_os = "linux")]
    if crate::update_routes::verify_pending_update(env!("CARGO_PKG_VERSION")) {
        eprintln!(
            "[daemon/boot] update failed to take — restored the previous binary; \
             exiting so the supervisor restarts it"
        );
        std::process::exit(0);
    }
    // 0.46.3 — an update job that crossed this restart: settle it (done or
    // failed, from the version actually running) and serve it again on its
    // job id, so a remote client's `update/status` poll gets the verdict
    // instead of a 404. Every OS (bundled-app, macOS helper, Linux swap).
    crate::update_routes::reconcile_persisted_job(env!("CARGO_PKG_VERSION"));
    // 0.46.3 — the cheap "is there an update?" signal (`latestKnown`): a
    // plain thread that waits a few minutes, then refreshes at most once a
    // day. Never on the boot path; skips air-gap. First, an rc build's beta default.
    crate::update_routes::boot();
    // Sync the persisted federation master switch into the process so a daemon
    // that boots with it already ON has the /cli/federation/* surface live
    // immediately (the K2 Connect toggle persists it; env-var force-on still
    // wins in federation::enabled()).
    k2_core::federation::set_enabled(k2_core::app_settings::load().federation_enabled);
    k2_core::compute::set_enabled(k2_core::app_settings::load().compute_preview);
    crate::usage_store::boot_switch();
    // Antigravity usage (research-antigravity-usage-v1): limits on by
    // default, token history off by default.
    crate::subscription_usage::agy::set_enabled(k2_core::app_settings::load().usage_antigravity_limits);
    k2_core::token_usage::agy::set_enabled(k2_core::app_settings::load().usage_antigravity_tokens);
    // Agent names in Activity Monitor (owner switch, off by default).
    k2_core::terminal::agent_process_name::set_enabled(k2_core::app_settings::load().agent_process_names);
    // CI on compute (0.46.10, dark): its own preview on top of compute's.
    k2_core::compute::set_ci_enabled(k2_core::app_settings::load().ci_preview);
    // Voice rooms previews (dark by default; K2_VOICE_ROOMS / K2_VOICE_TUNNEL
    // force them on).
    k2_core::board_preview::set_enabled(k2_core::app_settings::load().board_file_preview);
    // The Org Chart: the switch, the owner's zone and the night times.
    k2_core::org_chart::sync_from_settings(&k2_core::app_settings::load());
    crate::board_file::held::sweep_if_due();
    k2_core::voice_preview::set_enabled(k2_core::app_settings::load().voice_rooms_preview);
    {
        let st = k2_core::app_settings::load();
        k2_core::home_chat::set_enabled(st.home_chat);
        k2_core::home_chat::set_push_enabled(st.home_chat_push);
        k2_core::home_chat::set_push_previews(st.home_chat_push_previews);
    }
    k2_core::voice_rooms::set_tunnel_enabled(k2_core::app_settings::load().voice_tunnel_preview);
    k2_core::compute::set_placement_policy(crate::settings_routes::placement_policy_of(&k2_core::app_settings::load().compute_placement));
    // Permission cards: on by default from 0.46.11. An existing server's
    // settings file gets the one-time pass first (on unless a person turned
    // it off), then the persisted switch is synced, so a daemon that boots
    // with it on serves the family at once (K2_PERMISSION_CARDS=1 still
    // forces it on). The owner's notice waits for the database (below).
    // Must run before migrate_legacy_apps_switch, whose save writes the
    // whole struct.
    // Card tiers (prd-permission-card-tiers-v1 §3.2, PT-A11): after the
    // 0.46.11 pass and the admin sync, the 0.46.20 "on by default" pass,
    // then read `cardTiers` and `generalCards`.
    let (permission_cards_default, tiers_boot) = crate::card_tiers::boot_sequence();
    // The k5 program on by default (brand k5, 0.47.0): a settings file K2
    // wrote (`k5CliBeta: false`) is moved over once, a person's switch
    // back to the script kept. Before the commands are linked (below).
    // Brand k2: nothing.
    let _ = crate::cli_beta_routes::boot_default();
    // Agent templates (prd-agent-templates-v1 AT6): the loader checks each
    // template's `suggest` against the V1 action catalog, which lives here.
    crate::hire_routes::install_template_action_check();
    crate::hire_permissions::install();
    // Garden access lists (prd-garden-access-v1; always on from 0.46.3,
    // No switch). On in this process from here; the
    // one-time upgrade pass runs after the database is up (below).
    k2_core::zen::garden_access::set_switch(true);
    // Garden History: the daily 2-year sweep (G29a), headless.
    crate::garden_access::spawn_sweep();
    // K5 Admin Agent: the owner's daily summary of each admin agent's
    // changes (off while the server switch is off), headless.
    crate::admin_agent::notice::spawn_digest();
    // Machines you can use (Settings → Cores → Compute): a node machine tells K2
    // Connect it offers compute and applies one-click enroll offers.
    crate::compute_advertise::spawn();
    // 0313: ended jobs' plans trimmed to a summary (7 days after the end)
    // and spent env values dropped, in small batches off the request path.
    k2_core::compute::trim::spawn();
    // Lane secrets (0.46.10 C3b, V25): the controller reads this server's
    // own seats, lanes, rosters and consents (C1/C3a's tables). Installed
    // always; `lane_secrets::seat_book()` answers "no seats" while the CI
    // preview (`ciPreview`) is off.
    k2_core::compute::lane_secrets::set_seat_book(Some(std::sync::Arc::new(k2_core::compute::lane_secrets::TrustSeats)));
    // Node admin: offline alerts and request expiry, headless (60 s).
    crate::compute_admin::spawn_watch();
    // 0.46.3 (Apps on for real): a settings file from 0.46.2 or older gets
    // `apps` once (a stored appsPreview false read as unset → on; an earlier
    // preview opt-in carries over as the process engine).
    match k2_core::app_settings::migrate_legacy_apps_switch() {
        Ok(true) => k2_core::log_debug!("[apps] settings: appsPreview migrated to apps (Apps (beta) on)"),
        Ok(false) => {}
        Err(e) => k2_core::log_debug!("[apps] settings: appsPreview migration failed: {e}"),
    }
    {
        let s = k2_core::app_settings::load();
        k2_core::deploy::set_enabled(s.apps);
        k2_core::deploy::set_process_engine(s.apps_process_engine);
        k2_core::deploy::set_auto_prepare(s.apps_auto_prepare);
        k2_core::deploy::set_engine_heal(s.apps_engine_heal);
    }
    // S17 / AR18: in a delegated unit (box prep's cores slice), agent
    // sessions get their own memory budget beside the daemon.
    k2_core::agents_leaf::init();
    // Agent Isolation M1: per-agent cgroups under the leaf (or why not),
    // and the exec helper isolated sessions start through (this binary).
    if let Ok(exe) = std::env::current_exe() {
        k2_core::agent_cgroup::set_exec_helper(exe);
    }
    k2_core::agent_cgroup::init();
    // M1b: root-owned agent cgroups when the root helper places them.
    crate::agent_isolation::register_root_placement();
    crate::agent_isolation::sweep_agent_reads();
    // The vault's secrets root exists before any spawn, so a fenced
    // session's view leaves it out from the first one (secrets-view review).
    if crate::vault::spawn::secrets_root().is_none() {
        k2_core::log_debug!("[vault] no secrets root on this box yet");
    }
    // App box prep: the nft table and io.cost don't survive a reboot.
    // Re-apply on a prepared box (Linux, preview on, helper protocol 6).
    crate::apps::box_prep::spawn_boot_reapply();
    // 0.46.3: with the owner's appsAutoPrepare on and their root helper
    // installed, K2 prepares the box for walled Apps by itself (after every
    // update = every boot; ~3 min in, then daily). Linux only.
    crate::apps::auto_prepare::spawn();
    // 0.46.16: "Get this server ready for Apps": the upgrade trigger, the
    // paid-plan listener and the owner's scheduled restart (Linux).
    crate::apps::ready_offer::spawn();
    // 0.40.43 (1c): same deal for the public /v1 API switch — a daemon that
    // boots with the Settings toggle already ON must serve /v1 immediately.
    // misc_routes::api_enabled() reads this mirror per request; the K2_API
    // env flag remains a force-on override (a hosted box's systemd drop-in unchanged).
    k2_core::app_settings::set_api_enabled(k2_core::app_settings::load().api_enabled);
    let settings = k2_core::app_settings::load();
    k2_core::airgap::set_setting_enabled(settings.airgap);
    k2_core::listen::set_setting_lan(settings.listen_lan);
    // Postal (Beta, prd-postal-in-k2-v1 S3): the owner's switch, default off.
    k2_core::postal::set_enabled(settings.postal_enabled);
    // Its keys live in the vault (whichever vault opens below).
    crate::vault::postal::install();

    // 0.40.0 — retire com.k2so.* LaunchAgents (idempotent; the app's
    // boot runs the same sweep — whichever boots first wins). A swept
    // plist means that agent WAS enabled, so eagerly re-ensure its
    // dev.k2.* successor here instead of waiting for the next settings
    // interaction.
    let swept = k2_core::migration_launchd::migrate_launchd_labels();
    if swept.contains(&"com.k2so.agent-heartbeat") {
        match k2_core::heartbeats::install::apply_wake_scheduler() {
            Ok(msg) => k2_core::log_debug!("[daemon/boot] wake scheduler re-ensured under {}: {msg}", k2_core::brand::ids::LAUNCHD_HEARTBEAT),
            Err(e) => eprintln!("[daemon/boot] wake scheduler re-ensure failed: {e}"),
        }
    }
    if swept.contains(&"com.k2so.claude-auth-refresh") {
        let r = crate::claude_auth_host::handle_install_scheduler();
        k2_core::log_debug!("[daemon/boot] claude-auth scheduler re-ensured under {}: {}", k2_core::brand::ids::LAUNCHD_CLAUDE_AUTH, r.status);
    }
    // 0.40.2 — proactively migrate a pre-rename K2 Connect session
    // (com.k2so.connect.account → dev.k2.connect.account) at boot, so a
    // signed-in user stays signed in without first opening the K2 Connect
    // settings page (which used to be the only thing that triggered the
    // lazy copy-on-read). Idempotent + best-effort.
    if k2_core::tunnel::lease::migrate_account_keychain() {
        k2_core::log_debug!("[daemon/boot] {} account session migrated forward to {}", k2_core::brand::LOGIN_NAME, k2_core::brand::ids::KEYCHAIN_CONNECT_ACCOUNT);
    }

    // 0.37.9 — raise RLIMIT_NOFILE so the daemon can hold enough fds
    // for many concurrent PTYs / WS sockets / file watchers. launchd
    // gives the daemon a 256/1024 soft limit by default, which gets
    // saturated quickly with 10+ terminal sessions (each takes 2+
    // fds for the PTY pair plus WS sockets per attached client).
    // No-op when already at the kernel hard limit.
    #[cfg(unix)]
    k2_core::raise_nofile_limit();

    // launchd hands us a sparse PATH; enrich from the user's login shell
    // BEFORE anything else, so child posix_spawn calls (alacritty's
    // tty::new for v2 sessions, plus any Command::new in handlers) can
    // resolve user-installed tools like `claude`, `cursor-agent`,
    // homebrew binaries, etc. See docs in k2_core::enrich_path_from_login_shell.
    #[cfg(unix)]
    k2_core::enrich_path_from_login_shell();

    // Install a rustls CryptoProvider before any TLS use. Rustls 0.23
    // refuses to auto-pick when more than one provider is compiled in
    // and panics on first TLS use unless one is installed. Mirrors the
    // same call in src-tauri/src/lib.rs.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    log_debug!("[daemon] {}", BANNER);

    let k2_dir = match k2_core::paths::k2_home_opt() {
        Some(h) => h,
        None => {
            log_debug!("[daemon] FATAL: cannot determine home directory");
            std::process::exit(2);
        }
    };
    if let Err(e) = fs::create_dir_all(&k2_dir) {
        log_debug!("[daemon] FATAL: create ~/.k2: {e}");
        std::process::exit(2);
    }

    // Singleton: refuse a second live daemon on this home (the
    // `--version`-boots-daemon class of accident). Must run BEFORE
    // port claim / token write / session spawn so a rogue never
    // overwrites daemon.port or double-resumes agent PTYs.
    // Runtime stage H: a successor started by a hand-off receives the
    // predecessor's singleton lock and listening sockets HERE, just before
    // it would take the lock itself (so the two daemons never both own the
    // tree, and the sockets never close).
    let inherited_lock = match crate::handoff::successor_receive() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[daemon] FATAL: hand-off from the previous daemon failed: {e}");
            std::process::exit(1);
        }
    };
    // Stage B (0.46.6): a hand-off successor must not rename the DB — the
    // predecessor keeps its connection open (query_only) while it drains.
    let handed_off = inherited_lock.is_some();
    if let Err(e) = acquire_daemon_singleton(&k2_dir, inherited_lock) {
        eprintln!("[daemon] FATAL: {e}");
        // Windows: the keep-alive supervisor waits on another daemon
        // instead of starting this one again at once.
        #[cfg(windows)]
        if e.starts_with(ALREADY_RUNNING) {
            std::process::exit(crate::keep_alive::EXIT_ALREADY_RUNNING);
        }
        std::process::exit(1);
    }
    // daemon.lock is ours: a home move may run again (it finds this daemon
    // by daemon.lock now).
    release_boot_move_lock();

    // K2 Cloud S2: consume-once ~/.k2/seed-users.json — golden-image /
    // cloud-init user provisioning without HTTP and without a password
    // ever being echoed. Runs as soon as the config dir exists, before
    // (and independent of) the listeners; instant no-op when absent.
    // The module reads then DELETES the file in every outcome (even a
    // parse failure) so plaintext passwords never linger on disk.
    let _ = seed_users::consume_seed_file();

    // Open (or create) ~/.k2/k2.db and populate k2_core's process-wide
    // shared connection. Every migrated hook handler (e.g.
    // handle_hook_complete) reads via db::shared(), so this has to run
    // before any route accepts traffic.
    //
    // Stage B (0.46.6): first, under the singleton lock and before any
    // open, `k2so.db` becomes `k2.db` (+ a `k2so.db -> k2.db` link and
    // `db-renamed.json`); a stale stub `k2.db` is quarantined, never
    // deleted. Deferred after a hand-off or with K2_ALLOW_MULTI_DAEMON
    // (another daemon may hold the file); refused when both files hold
    // workspaces (k2_core::db::home_switch).
    let switch_opts = k2_core::db::home_switch::SwitchOpts {
        defer: if handed_off {
            Some("hand-off successor: the previous daemon still holds the database open".into())
        } else if std::env::var_os("K2_ALLOW_MULTI_DAEMON").is_some() {
            Some("K2_ALLOW_MULTI_DAEMON is set: another daemon may hold the database open".into())
        } else {
            None
        },
        by: format!("k2-daemon {}", env!("CARGO_PKG_VERSION")),
    };
    match k2_core::db::init_home_database(&switch_opts) {
        Ok((_, Some(report))) => {
            // Both files hold workspaces (refused): ask the owner once, on
            // a Thread card or a ticket, once the rest of boot is up.
            if matches!(report.outcome, k2_core::db::home_switch::Outcome::Blocked { .. }) {
                let _ = std::thread::Builder::new().name("db-home-card".into()).spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(20));
                    crate::db_home_routes::after_boot(&report);
                });
            }
        }
        Ok((_, None)) => {}
        Err(e) => {
            log_debug!("[daemon] FATAL: db::init_database: {e}");
            // A floor migration this build does not know: a newer build owns
            // the database. Stop for good, as for a home K5 owns (exit 77,
            // out of the supervisor), not a restart every two seconds.
            if e.to_string().contains(k2_core::db::FLOOR_REFUSED) {
                eprintln!("[daemon/boot] {e}");
                std::process::exit(crate::k5_home::stop_for_good());
            }
            std::process::exit(2);
        }
    }
    // B4: agents whose sessions lived through the restart in root-owned
    // old cgroups get their scopes now, each by its fence (read from the
    // database just opened).
    crate::agent_isolation::adopt_after_db();
    // 0.46.11: the Get started list and Kessel at first run start on for a
    // brand-new server only (no settings file and migration 0290's "not in
    // use" rule; see `app_settings::apply_new_server_defaults`). Right after
    // the database opens, before anything can make a project or a login. A
    // database error counts as in use, so nothing turns on.
    {
        let in_use = || {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::first_run::server_in_use(&conn).unwrap_or(true)
        };
        match k2_core::app_settings::apply_new_server_defaults(&in_use) {
            Ok(k2_core::app_settings::NewServerDefaults::TurnedOn) => {
                log_debug!("[daemon] new server: Get started list and Kessel at first run on")
            }
            Ok(_) => {}
            Err(e) => log_debug!("ERROR [daemon] new-server defaults: {e}"),
        }
    }
    // Folder trust (prd-security-sweep-0464-v1 SS10): the card presenter,
    // before anything can spawn a harness.
    crate::folder_trust::install();
    // What the previous daemon had trusted, read before the boot sweep or
    // any spawn can hold a folder and take its grants off: the watcher
    // leaves sessions that survived the restart in such a folder running
    // until the owner decides (it never grants anything).
    let trusted_before = k2_core::cli_folder_trust::gate::remember_trust_at_boot();
    if trusted_before > 0 {
        log_debug!("[folder-trust] {trusted_before} folder(s) were trusted when {PRODUCT_NAME} started");
    }
    // 0.46.3 box usage (prd-app-resources-disk-guard-v1 A1/A4/A5): the
    // scanner, the 60 s disk watch with its notices, and the daily Seed
    // sweep. Own threads (never the ticker), headless, every platform;
    // mode `off` = no notices, no sweep. MUST run after `init_database`:
    // the scanner reads `db::shared()` at once.
    crate::apps::disk_watch::spawn();
    // SOC 2 report card B-6: the update job that came back `done` above
    // (`reconcile_persisted_job`) gets its verification row's `applied_at`;
    // on a Mac app install the first start on a new version checks the
    // app's signature on its own thread. MUST run after `init_database`.
    crate::update_verifications::after_db_open();

    // A held Sew session ends with its K2 login: every logout, revoke,
    // re-pair, removal, disable, password set and role change drops it at
    // once. Before anything below can end a login.
    crate::chat_pass::held_sessions::install_logins_ended_hook();

    // Viewer role removal (prd-remove-viewer-role-v1.md RV3): rewrite any
    // stored `"role":"viewer"` account as a DISABLED Member flagged
    // `was_viewer`, bump its token epoch, and audit it. Loading already
    // folds such rows to disabled (fail closed), so a failure here only
    // costs the audit line + the on-disk rewrite; log it and keep booting.
    // MUST run after `init_database`: the users-roster refresh it triggers
    // reads `db::shared()` (which panics before init).
    match k2_core::connect_users::migrate_removed_viewers() {
        Ok(names) if names.is_empty() => {}
        Ok(names) => log_debug!(
            "[daemon/users] Viewer role removed: disabled {} former viewer account(s): {}",
            names.len(),
            names.join(", ")
        ),
        Err(e) => log_debug!("[daemon/users] ERROR: viewer-role migration: {e}"),
    }
    // 0.46.0 person names: move the old ownerDisplayName onto the owner's
    // linked account once (flag `ownerDisplayNameCarried`). Nothing linked
    // yet → retried after `POST /cli/owner/accounts`. After init_database
    // for the same roster-refresh reason as above.
    match k2_core::person_name::carry_over_owner_display_name() {
        Ok(outcome) => log_debug!("[daemon/users] ownerDisplayName carry-over: {outcome:?}"),
        Err(e) => log_debug!("[daemon/users] ERROR: ownerDisplayName carry-over: {e}"),
    }
    // Sew S28 rev 134 (K7): every Connect account gets its stable,
    // never-reused id (`k2:connect:<id>`). Any later store write and the
    // pass mint also backfill, so a failure here only logs.
    match k2_core::connect_users::backfill_user_ids() {
        Ok(0) => {}
        Ok(n) => log_debug!("[daemon/users] gave {n} Connect account(s) a stable id"),
        Err(e) => log_debug!("[daemon/users] ERROR: Connect account id backfill: {e}"),
    }
    // 0.46.20, once (a marker): typed sign-in names in the existing
    // auth-audit lines that match no current or former account become
    // unknown_username (a password pasted into the username box), and one
    // declared `auth-audit-rewrite` line says so. A failure only logs; the
    // marker isn't written, so the next start tries again.
    match k2_core::auth_audit_scrub::scrub_once() {
        Ok(Some(done)) if done.rewritten > 0 => log_debug!(
            "[daemon/users] auth-audit: {} typed name(s) that match no account recorded as unknown_username ({})",
            done.rewritten,
            done.files.join(", ")
        ),
        Ok(_) => {}
        Err(e) => log_debug!("[daemon/users] ERROR: auth-audit scrub: {e}"),
    }
    // 0.46.6: a login with a name K2 keeps for itself (made before the
    // rule) acts as nobody; say so where the owner looks (k2 users list).
    if let Ok(reserved) = k2_core::connect_users::reserved_name_users() {
        if let Some(line) = k2_core::connect_users::reserved_name_doctor_line(&reserved) {
            log_debug!("[daemon/users] {line}");
        }
    }

    // k2-ptyd S3 B0 (prd-k2-ptyd-v1 §7.9): the agent sessions that
    // survived the restart in k2-ptyd. Connects to an EXISTING ptyd only
    // (never launches one) and lists; every boot sweep below that assumes
    // "no terminal survives a restart" keeps these. No ptyd: one stat,
    // nothing logged, today's boot.
    crate::ptyd_adopt::b0();

    // K2 vault (prd-k2-vault-v1 §5.1, VS14): open ~/.k2/vault/vault.db
    // here — the serve path, after the single-instance lock, before any
    // route serves — and bind ~/.k2/vault.sock (the person channel, VS2).
    // A vault that can't open leaves the daemon running; status says why.
    crate::vault::boot(&k2_dir);
    // The stored names list, now that the vault holds the tunnel token:
    // the jobs and routes that start at set_ready() read the box's names
    // before the relay refresh runs. A token the vault can't read yet
    // loads nothing here; the next load (the tunnel listeners' bring-up,
    // the relay refresh) reads the list once the token reads.
    k2_core::tunnel::names::ensure_loaded();
    crate::vault::human::serve(&k2_dir);
    #[cfg(target_os = "linux")]
    crate::owner_reset_door::serve(&k2_dir);
    // Clone slice A × B (CL18): a pending imported Thread settling onto
    // the clone's pin posts the clone's deferred "Leave blank" cards.
    crate::clone_vault::install_settle_listener();

    // P5.3: clear stale heartbeat leases left behind by a daemon that
    // crashed mid-spawn. Without this, a row's `in_flight_started_at`
    // would stay set forever under `concurrency_policy='forbid'` and
    // the heartbeat would never fire again. River + Oban use the same
    // boot-sweep pattern. Threshold matches the largest reasonable
    // active_deadline_secs (5 min) — anything older than that is
    // definitely an abandoned lease, not an in-progress spawn.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::db::schema::AgentHeartbeat::sweep_stale_leases(&conn, 300) {
            Ok(0) => {}
            Ok(n) => log_debug!("[daemon] swept {} stale heartbeat lease(s) from prior crash", n),
            Err(e) => log_debug!("[daemon] WARN: sweep_stale_leases: {e}"),
        }
    }

    // S5 (prd-heartbeat-firing-v1 HB33/HB35): relabel old
    // `wakeup_missing` auto-disables whose WAKEUP.md is just empty
    // (they stay disabled), and flag every enabled row whose schedule
    // can never fire (Reggie's `frequency: list`) with `schedule_error`.
    // Nothing is enabled, disabled, rewritten or deleted.
    match k2_core::heartbeats::boot_reconcile() {
        Ok(r) => {
            if !r.relabelled.is_empty() {
                log_debug!(
                    "[daemon] heartbeat: relabelled {} empty-WAKEUP auto-disable(s) as wakeup_empty: {}",
                    r.relabelled.len(),
                    r.relabelled.join(", ")
                );
            }
            if !r.flagged.is_empty() {
                log_debug!(
                    "[daemon] heartbeat: flagged {} invalid schedule(s): {}",
                    r.flagged.len(),
                    r.flagged.join(", ")
                );
            }
        }
        Err(e) => log_debug!("[daemon] WARN: heartbeat boot reconcile: {e}"),
    }

    // Heartbeat audit retention (reliability overhaul): prune
    // `heartbeat_fires` rows older than 90 days. The pruner existed
    // since the audit table did but had zero callers — combined with
    // the now-retired per-tick not_due rows (1,440/heartbeat/day) the
    // table grew unboundedly and real fires drowned in no-op rows.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(90)).to_rfc3339();
        match k2_core::db::schema::HeartbeatFire::prune_before(&conn, &cutoff) {
            Ok(0) => {}
            Ok(n) => log_debug!(
                "[daemon] pruned {} heartbeat audit row(s) older than 90 days",
                n
            ),
            Err(e) => log_debug!("[daemon] WARN: heartbeat_fires prune: {e}"),
        }
        // 0278: finished reminders are kept on the same 90-day clock.
        match k2_core::heartbeats::reminders::prune_retired(&conn, chrono::Utc::now()) {
            Ok(0) => {}
            Ok(n) => log_debug!("[daemon] pruned {n} finished reminder row(s) older than 90 days"),
            Err(e) => log_debug!("[daemon] WARN: reminder prune: {e}"),
        }
    }

    // 0036: clear `active_terminal_id` for any heartbeat whose pointed-at
    // PTY died with the daemon. After a daemon restart, `v2_session_map`
    // is empty until rehydrated, so any non-NULL `active_terminal_id` is
    // by definition pointing at a corpse. Lazy cleanup on read also
    // catches stragglers, but doing the sweep on boot keeps the column
    // honest from the start. Companion of `heartbeat-active-session`
    // PRD's PtyExited observer.
    //
    // k2-ptyd S3 (P79): except a terminal that survived in k2-ptyd (B0's
    // running set) — B1 adopts it under the same session id, so its stamp
    // stays and heartbeat smart-launch keeps branch 2a (no duplicate).
    {
        let survived = crate::ptyd_adopt::running_sids();
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::db::schema::AgentHeartbeat::list_with_active_terminal(&conn) {
            Ok(rows) => {
                let mut cleared = 0usize;
                for (_pid, _name, term_id) in &rows {
                    if survived.contains(term_id) {
                        continue;
                    }
                    // No other PTY exists yet at this point in boot, so
                    // every other row is stale — null it.
                    if let Ok(n) = k2_core::db::schema::AgentHeartbeat::clear_active_terminal_id_by_terminal(&conn, term_id) {
                        cleared += n;
                    }
                }
                if cleared > 0 {
                    log_debug!(
                        "[daemon] swept {} stale active_terminal_id(s) from prior daemon",
                        cleared
                    );
                }
            }
            Err(e) => log_debug!("[daemon] WARN: list_with_active_terminal: {e}"),
        }
    }

    // prd-daemon-activity-and-thread-working-v1 DA30: no PTY survived the
    // restart, so a `running` / `permission` session lock left by a missed
    // Stop (or any `active_terminal_id`) points at a corpse. Release them
    // before any heartbeat tick or boot-sweep spawn; new rows start
    // unconfirmed and never write until real evidence arrives.
    // k2-ptyd S3 (P35): sessions that survived in k2-ptyd keep theirs.
    {
        let survived = crate::ptyd_adopt::running_sids();
        let db = k2_core::db::shared();
        let conn = db.lock();
        let n = activity_store::boot_reset_status_keeping(&conn, &survived);
        if n > 0 {
            log_debug!("[daemon] released {n} stale session lock(s) from prior daemon");
        }
    }

    // P5.6: legacy heartbeat-projects.txt has been retired in favor
    // of `/cli/heartbeat/active-projects`. If it's still on disk from
    // a pre-P5 install (or if the user only ever runs the daemon
    // headlessly without Tauri's `k2_agents_install_heartbeat`),
    // delete it so heartbeat.sh can't be tempted to read stale data
    // even if a stray pre-P5 script is still around.
    let legacy_projects_file = k2_dir.join("heartbeat-projects.txt");
    if legacy_projects_file.exists() {
        match fs::remove_file(&legacy_projects_file) {
            Ok(_) => log_debug!("[daemon] removed legacy heartbeat-projects.txt"),
            Err(e) => log_debug!("[daemon] WARN: remove heartbeat-projects.txt: {e}"),
        }
    }

    // ── 0.39.5: bind the listener BEFORE the first-boot migrations ──
    //
    // Pre-0.39.5 the migration sweep ran HERE, before the port was
    // bound. During a 0.38.x → 0.39.x auto-update that left the new
    // daemon unreachable for the entire (multi-second, 64-workspace)
    // migration window, while the OUTGOING old daemon was still bound
    // to the stable port and still answered /ping with 200. The
    // renderer's ConnectionGate took that false-positive "healthy"
    // ping, mounted the app, and its store fetches landed in the gap
    // where the old daemon had been killed and the new one was still
    // migrating → blank window ("appears to have crashed").
    //
    // We now bind first, spawn the accept loop, and advertise
    // phase=migrating via /boot-status so the renderer can SEE us
    // booting and read our version. The migrations run just below, and
    // the dispatcher 503s every real route until `boot_status::set_ready()`
    // — so route handlers STILL only ever observe fully-migrated state.
    // The pre-0.39.5 "handlers see migrated state" invariant is
    // preserved; it's enforced by the readiness gate now instead of by
    // ordering. See boot_status.rs + release-notes-0.39.5.md.

    // Phase 2.5 follow-up: prefer the port stored in `~/.k2so/daemon.port`
    // from the previous boot so the renderer's `daemon_ws_url` cache + the
    // CLI's port-file readers don't get stale-port traffic on daemon
    // restart. Algorithm + tests in `k2_core::port_claim`.
    let daemon_port_path = k2_dir.join("daemon.port");
    let bind_ip = k2_core::listen::bind_ip();
    let lan = k2_core::listen::lan_requested();
    let inherited_main = crate::handoff::take_inherited(crate::handoff::Role::Main).and_then(|l| {
        let port = l.local_addr().ok()?.port();
        Some(k2_core::port_claim::ClaimedPort {
            listener: l,
            port,
            reused: true,
        })
    });
    // k2-ptyd P50: the previous daemon left its main listener with ptyd, so
    // the port never closed and connections made during the restart wait
    // in its backlog. Take it back before claiming a port.
    let claimed = match inherited_main
        .or_else(crate::ptyd_adopt::take_main_listener)
        .or_else(|| k2_core::port_claim::claim_port_on(&daemon_port_path, bind_ip))
    {
        Some(c) => c,
        None => {
            log_debug!("[daemon] FATAL: failed to bind any HTTP port on {bind_ip}");
            std::process::exit(2);
        }
    };
    let port = claimed.port;
    publish_runtime::set_loopback_port(port);
    // 0.46.3: the splice guard refuses proxy targets and splices that
    // would land on this listener. Registered for the process life.
    std::mem::forget(crate::splice_guard::register_daemon_port(port));
    k2_core::listen::set_lan_bound(lan);
    if claimed.reused {
        log_debug!(
            "[daemon] reused previously-published port {} (stable across restarts)",
            port
        );
    } else {
        log_debug!(
            "[daemon] bound new ephemeral port {} (no prior port or port taken)",
            port
        );
        log_debug!(
            "[daemon] WARN: sticky daemon.port was not reused — saved Add Server URLs may go stale"
        );
    }
    // k2-ptyd P50: when ptyd is in play, it keeps a copy of the main
    // listener so a restart never closes the port.
    crate::ptyd_adopt::hold_main_listener(&claimed.listener);
    // The std listener has to be set non-blocking before tokio can adopt it.
    if let Err(e) = claimed.listener.set_nonblocking(true) {
        log_debug!("[daemon] FATAL: set_nonblocking on claimed listener: {e}");
        std::process::exit(2);
    }
    let listener = match TcpListener::from_std(claimed.listener) {
        Ok(l) => Arc::new(l),
        Err(e) => {
            log_debug!("[daemon] FATAL: tokio adopt claimed listener: {e}");
            std::process::exit(2);
        }
    };
    crate::handoff::register(crate::handoff::Role::Main, &listener);

    let token = generate_token();

    // Daemon-specific port/token files (read by Tauri's daemon_client
    // for its internal HTTP client and by `k2 daemon status`). These
    // have existed since 0.33.0 and are intentionally separate from
    // heartbeat.port to avoid clashes while the Tauri agent_hooks
    // listener coexisted.
    if let Err(e) = write_restricted(&k2_dir.join("daemon.port"), port.to_string().as_bytes()) {
        log_debug!("[daemon] WARN: write daemon.port: {e}");
    }
    if let Err(e) = write_restricted(&k2_dir.join("daemon.token"), token.as_bytes()) {
        log_debug!("[daemon] WARN: write daemon.token: {e}");
    }

    // H7: eager claim of heartbeat.port + heartbeat.token. Before
    // Phase 4, Tauri's agent_hooks HTTP server was the primary owner
    // of these files; the daemon only took over via the 2-second-
    // delayed `run_heartbeat_port_watchdog` when Tauri wasn't
    // running. H7 flips that around: the daemon owns heartbeat.port
    // unconditionally at startup, and Tauri stops binding its own
    // listener. The CLI (`cli/k2`) + every launchd hook script
    // read these files to discover the sole HTTP server.
    if let Err(e) = write_restricted(&k2_dir.join("heartbeat.port"), port.to_string().as_bytes()) {
        log_debug!("[daemon] WARN: write heartbeat.port: {e}");
    }
    if let Err(e) = write_restricted(&k2_dir.join("heartbeat.token"), token.as_bytes()) {
        log_debug!("[daemon] WARN: write heartbeat.token: {e}");
    }

    // Publish port + token into the shared static so the rest of core
    // (terminal, etc.) can inject them into spawned child-process envs.
    k2_core::hook_config::set_port(port);
    k2_core::hook_config::set_token(token.clone());
    // Agent Isolation M2 (stage 1, log-only): the agents table names the
    // daemon's own port, known from here, and the daemon unit's cgroup as it
    // is on this start. Applied only while agent scopes are placed (the
    // layout check above, in register_root_placement); off with the reason
    // otherwise. It drops nothing, so nothing waits on it (its own thread).
    crate::agent_isolation_nft::spawn_at_boot();

    // 0.40.34 — stage the browser-open shim (~/.k2/bin/k2-open; plus an
    // `xdg-open` copy on Linux only). Embedded in the binary
    // (include_str!) and written 0755 when missing/outdated (version-
    // line compare), so an upgrade rolls it forward. The PTY env block
    // (k2_core::terminal::daemon_pty) prepends ~/.k2/bin to child PATH
    // and sets BROWSER to it, so `xdg-open <url>` / $BROWSER inside a
    // K2 session surfaces the URL in the CONNECTED app (`open_url`
    // event) instead of launching a browser on this machine. Failure is
    // non-fatal: the env block gates on the staged file existing.
    match k2_core::open_shim::stage() {
        Ok(paths) => log_debug!(
            "[daemon] browser-open shim staged: {}",
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Err(e) => log_debug!("[daemon] WARN: stage browser-open shim: {e}"),
    }
    // 0.47.1 agent sudo: the sudo shim beside it (`~/.k2/bin/sudo`, first
    // on a K2 session's PATH). In a K2 session `sudo` goes to `k2 sudo`
    // (the agent's fence decides, at that moment); elsewhere it runs the
    // real sudo. Non-fatal.
    match k2_core::sudo_shim::stage() {
        Ok(Some(p)) => log_debug!("[daemon] sudo shim staged: {}", p.display()),
        Ok(None) => {}
        Err(e) => log_debug!("[daemon] WARN: stage sudo shim: {e}"),
    }

    // 0.40.41 — self-stage the `k2` CLI on headless Linux servers. macOS
    // keeps the app-managed symlink; on Linux the CLI otherwise only
    // arrives via the provision/migration step, which a client-box migration
    // skipped (internal migration-runbook lesson L-cli). Linux-only, never
    // clobbers a symlink, non-fatal.
    // What the commands run (the owner's k5 switch), read once: the stage
    // and its PATH line below go by the same answer. Only Linux stages.
    let cli_choice = if cfg!(target_os = "linux") {
        k2_core::cli_stage::current_choice()
    } else {
        k2_core::cli_install::Choice::Script { note: None }
    };
    let staged_cli = match k2_core::cli_stage::stage_cli_for(&cli_choice) {
        Ok(Some(path)) => {
            log_debug!("[daemon] {CLI_NAME} CLI staged: {}", path.display());
            Some(path)
        }
        Ok(None) => None,
        Err(e) => {
            log_debug!("[daemon] WARN: stage {CLI_NAME} CLI: {e}");
            None
        }
    };

    // 0.46.11 — `k2` in the person's own Terminal, no admin, no Settings
    // trip. macOS: link ~/.local/bin/k2 at this bundle's CLI (and
    // /usr/local/bin/k2 when writable) and add one marked PATH block to
    // the shell's startup file when new windows wouldn't find it. Linux:
    // the PATH block when the copy above went to ~/.local/bin. Off the
    // boot path: it probes the login shell. The app runs the same heal as
    // a backstop (k2_client::cli_install).
    #[cfg(unix)]
    std::thread::spawn(move || {
        if let Some(staged) = staged_cli.as_deref() {
            match k2_core::cli_install::boot_path_for_staged_as(staged, &cli_choice) {
                Some(Ok(k2_core::cli_install::PathOutcome::BlockAdded { file })) => {
                    log_debug!("[daemon] {CLI_NAME} CLI: added the {PRODUCT_NAME} PATH line to {}", file.display())
                }
                Some(Ok(k2_core::cli_install::PathOutcome::Skipped { reason })) => {
                    log_debug!("[daemon] {CLI_NAME} CLI: PATH line not added: {reason}")
                }
                Some(Err(e)) => log_debug!("[daemon] WARN: {CLI_NAME} CLI PATH line: {e}"),
                _ => {}
            }
        }
        let Ok(exe) = std::env::current_exe() else { return };
        match k2_core::cli_install::boot_heal(&exe) {
            Some(Ok(report)) => {
                for line in report.log_lines() {
                    log_debug!("[daemon] {CLI_NAME} CLI: {line}");
                }
            }
            Some(Err(e)) => log_debug!("[daemon] WARN: {CLI_NAME} CLI heal: {e}"),
            None => {}
        }
        // With the owner's k5 switch on, what agents are taught follows what
        // the links run after this boot (an update can bring or drop the k5
        // program). Off: nothing to change, nothing read.
        if k2_core::app_settings::k5_cli_beta() {
            let n = k2_core::workspace::skill_regen::sync_cli_name_teaching_everywhere();
            log_debug!("[daemon] k5 CLI: agents' command is {} in {n} workspace(s)", k2_core::agent_cli::name());
        }
    });
    #[cfg(not(unix))]
    let _ = (staged_cli, cli_choice);

    if lan {
        log_debug!(
            "[daemon] listening on 0.0.0.0:{} (LAN) — daemon.{{port,token}} + heartbeat.{{port,token}} published to {}",
            port,
            k2_dir.display()
        );
    } else {
        log_debug!(
            "[daemon] listening on 127.0.0.1:{} — daemon.{{port,token}} + heartbeat.{{port,token}} published to {}",
            port,
            k2_dir.display()
        );
    }

    // Event broadcast channel: the daemon's AgentHookEventSink publishes
    // here; each /events subscriber takes its own Receiver.
    let (event_tx, _) = broadcast::channel::<WireEvent>(EVENT_CHANNEL_CAP);
    let event_tx = Arc::new(event_tx);
    k2_core::agent_hooks::set_sink(Box::new(DaemonBroadcastSink::new((*event_tx).clone())));

    // Graceful-shutdown channel. launchd sends SIGTERM on system shutdown
    // or `launchctl unload`; Ctrl+C is the local-dev path. Both land on
    // the same broadcast so in-flight handlers get a chance to flush.
    // `main_shutdown_rx` is subscribed BEFORE the blocking migration
    // sweep so a Ctrl+C during migration is buffered and observed when
    // async_main awaits it below. The outer `shutdown_tx` stays owned by
    // async_main for its whole lifetime so receivers never see `Closed`.
    //
    // #651: created BEFORE `state` so a clone can ride into `DaemonState`,
    // letting `POST /cli/daemon/restart` trigger the SAME graceful teardown
    // (supervisor-agnostic restart) the SIGINT handler uses.
    let (shutdown_tx, _shutdown_rx) = broadcast::channel::<()>(1);
    let mut main_shutdown_rx = shutdown_tx.subscribe();
    // 0.46.16: the Apps setup card's "Restart now" / "Tonight at 3 am" use
    // the same graceful restart as `POST /cli/daemon/restart`.
    crate::apps::ready_offer::install_restarter(shutdown_tx.clone());

    // SOC 2 report card B-8: the wall-clock start time `/boot-status`
    // shows (`startedAt`), captured once, beside `started_at` below.
    let _ = boot_status::started_at();
    let state = DaemonState {
        token: Arc::new(token.clone()),
        started_at: Instant::now(),
        port,
        event_tx: event_tx.clone(),
        shutdown_tx: Some(shutdown_tx.clone()),
        login_limiter: Arc::new(login_throttle::LoginLimiter::new()),
    };
    {
        let shutdown_tx_for_signal = shutdown_tx.clone();
        tokio::spawn(async move {
            // 0.40.48: SIGTERM is now actually handled. The comment above
            // always said launchd/systemd SIGTERM lands on this broadcast,
            // but only ctrl_c (SIGINT) was ever registered — so supervisor
            // stops took the default disposition (immediate kill), skipped
            // graceful teardown, and ORPHANED the frpc child, which kept
            // the frps subdomain registration pointed at a dead daemon
            // until the next boot's reap (PRD 0.40.48-connection-resilience
            // §13.4). Both signals now feed the same shutdown broadcast.
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                match signal(SignalKind::terminate()) {
                    Ok(mut sigterm) => {
                        tokio::select! {
                            _ = tokio::signal::ctrl_c() => {
                                log_debug!("[daemon] Ctrl+C received, shutting down");
                            }
                            _ = sigterm.recv() => {
                                log_debug!("[daemon] SIGTERM received, shutting down");
                            }
                        }
                        let _ = shutdown_tx_for_signal.send(());
                    }
                    Err(e) => {
                        // Registration failing is unheard-of; degrade to the
                        // old SIGINT-only behavior rather than dying here.
                        log_debug!("[daemon] SIGTERM handler unavailable ({e}); SIGINT only");
                        if tokio::signal::ctrl_c().await.is_ok() {
                            log_debug!("[daemon] Ctrl+C received, shutting down");
                            let _ = shutdown_tx_for_signal.send(());
                        }
                    }
                }
            }
            #[cfg(not(unix))]
            {
                if tokio::signal::ctrl_c().await.is_ok() {
                    log_debug!("[daemon] Ctrl+C received, shutting down");
                    let _ = shutdown_tx_for_signal.send(());
                }
            }
        });
    }

    // Runtime stage H: SIGUSR2 = hand off to a fresh copy of the binary at
    // the boot path (the drop-in's `ExecReload=` sends it, so
    // `systemctl reload k2-daemon` is a no-downtime restart).
    #[cfg(unix)]
    {
        let shutdown_tx = shutdown_tx.clone();
        tokio::spawn(async move {
            use tokio::signal::unix::{signal, SignalKind};
            let Ok(mut usr2) = signal(SignalKind::user_defined2()) else {
                return;
            };
            while usr2.recv().await.is_some() {
                let Some(exe) = crate::handoff::boot_exe() else {
                    log_debug!("[daemon/handoff] SIGUSR2 ignored: executable path unknown");
                    continue;
                };
                match crate::handoff::start(exe, Some(shutdown_tx.clone())) {
                    Ok(()) => log_debug!("[daemon/handoff] SIGUSR2: hand-off started"),
                    // A unit that couldn't stop a successor gracefully:
                    // `reload` becomes a graceful restart (Restart=always
                    // brings the binary at the unit's path back; k2-ptyd
                    // keeps the agents for it to adopt).
                    Err(e) if crate::handoff::plain_restart_instead() => {
                        log_debug!("[daemon/handoff] SIGUSR2: {e}; restarting");
                        let _ = shutdown_tx.send(());
                    }
                    Err(e) => log_debug!("[daemon/handoff] SIGUSR2: hand-off refused: {e}"),
                }
            }
        });
    }

    // 0.39.5: spawn the accept loop NOW, while phase = migrating. The
    // dispatcher serves /ping, /health and /boot-status (so the renderer
    // can see us booting, read our version, and render migration
    // progress) and returns 503 for every real route until set_ready()
    // runs below. It's its own tokio task so the synchronous,
    // multi-second migration sweep on this thread can't starve it — the
    // runtime is multi-threaded.
    boot_status::set_migrating("Starting up…");
    let mut boot_clock = crate::boot_phases::BootClock::start();
    // Now, not on the first connection: building it needs descriptors, and
    // failing to panics the accept loop that asked.
    let _ = crate::handoff::splice_handle();
    {
        let state = state.clone();
        let shutdown_tx = shutdown_tx.clone();
        tokio::spawn(async move {
            let mut shutdown_rx = shutdown_tx.subscribe();
            let mut backoff = k2_core::accept_backoff::AcceptBackoff::new("[daemon]");
            loop {
                tokio::select! {
                    res = listener.accept() => {
                        match res {
                            Ok((stream, addr)) => {
                                backoff.on_accept();
                                let st = state.clone();
                                let mut shutdown = shutdown_tx.subscribe();
                                // PRD connect-login-edge-only I4: the MAIN
                                // listener classifies by peer — loopback vs
                                // LAN. Tunnel bytes never arrive here (they
                                // land on `tunnel_ingress_listener`).
                                let ingress = routes::dispatcher::Ingress::from_peer(addr);
                                tokio::spawn(async move {
                                    tokio::select! {
                                        _ = routes::dispatcher::dispatch(stream, st, ingress) => {}
                                        _ = shutdown.recv() => {}
                                    }
                                });
                            }
                            Err(e) => match backoff.on_error(&e) {
                                Some(pause) => tokio::time::sleep(pause).await,
                                None => log_debug!("[daemon] accept error: {e}"),
                            },
                        }
                    }
                    _ = shutdown_rx.recv() => {
                        log_debug!("[daemon] accept loop exiting");
                        break;
                    }
                    _ = crate::handoff::quiesced() => {
                        log_debug!("[daemon] accept loop stopped for the hand-off");
                        break;
                    }
                }
            }
        });
    }

    // Runtime stage H: a successor serves the handed-over tunnel sockets
    // right away (the predecessor stopped accepting on them; the kernel
    // queues connections meanwhile). App splices don't touch the DB, and
    // daemon routes answer 503 until boot is ready.
    let mut tunnel_listeners_up = false;
    if crate::handoff::booted_from_handoff() {
        bring_up_tunnel_listeners(&state, port).await;
        crate::handoff::drop_untaken();
        tunnel_listeners_up = true;
    }

    // ── First-boot migrations (now AFTER bind; gated by the 503 above) ──
    // Route handlers never observe partial state: the dispatcher returns
    // 503 for every non-liveness route until set_ready() at the end of boot.
    boot_status::set_detail("Getting things ready…");

    // 0.46.4: boot never waits on Finder. The migrations below send
    // leftovers to the Trash; inside this scope that goes through a
    // non-Finder Trash with a bounded wait, and a path whose trash doesn't
    // answer stays in place (never deleted) and is trashed in the
    // background after `set_ready()`. Before this a Mac with no GUI session
    // (headless, before login, or waiting on Finder automation consent)
    // hung the work→inbox migration's osascript child forever, so
    // `/boot-status` stayed `migrating` and every route answered 503.
    // Synchronous only: no `.await` while the scope is held.
    let boot_trash = k2_core::safe_delete::BootTrashScope::enter();

    boot_clock.phase("hand-off listeners and trash scope");
    // 0.37.0 workspace–agent unification migration. Per-workspace,
    // sentinel-gated, idempotent. See
    // `.k2so/prds/workspace-agent-unification.md` and
    // `k2_core::migrations::unification_0_37_0`.
    run_workspace_unification_sweep();
    boot_clock.phase("workspace unification sweep");

    // Phase 2 Unit 7b — boot-time per-workspace legacy migrations +
    // SKILL.md refresh. Each helper is idempotent: archive_orphan
    // returns immediately when there are no orphans, the heartbeat
    // migrators no-op once rows exist, ensure_all_skills_up_to_date
    // is checksum-gated. Pre-Phase-2 these ran from Tauri's setup
    // hook in `src-tauri/src/lib.rs`; relocating to the daemon means
    // they fire on `launchctl bootstrap` boots even when Tauri is
    // closed, and on remote daemons that have no Tauri at all.

    // 0.40.4 cutover — rename every registered workspace's legacy `.k2so/`
    // dot-dir to `.k2/` and re-point its harness fan-out symlinks. Runs
    // FIRST so every subsequent boot sweep (unification, slug repair, skill
    // regen) sees the `.k2/` layout. Idempotent; skips workspaces that
    // already have `.k2/`.
    run_migrate_k2so_dot_dirs();
    boot_clock.phase("k2so dot dirs");

    run_workspace_legacy_migrations_sweep();
    boot_clock.phase("legacy migrations sweep");

    let deferred_boot_trash = boot_trash.finish();
    if !deferred_boot_trash.is_empty() {
        log_debug!(
            "[daemon/migrations] the Trash did not answer during boot: {} path(s) left in place, trashed in the background after ready",
            deferred_boot_trash.len()
        );
    }

    // GH#25 (0.39.44) self-heal — migrate session dirs an EARLIER K2SO
    // build wrote under the OLD (underscore/literal-path-preserving) Claude
    // slug into the correct NEW-encoder slug dir. Before 0.39.44 the encoder
    // preserved `_`/mid-`.` and didn't canonicalize symlinks, so a prior
    // clone could unpack sessions into the wrong slug dir that the corrected
    // encoder (and Claude) never reads. This moves/merges them to the right
    // dir. Runs BEFORE the #23 repair below so the migrated files get their
    // embedded cwd repaired in the SAME boot. Idempotent + non-fatal.
    run_migrate_legacy_slug_dirs();
    boot_clock.phase("legacy slug dirs");

    // GH#23 (0.39.40) self-heal — repair workspaces Clone-to'd on
    // 0.39.38/0.39.39 before the unpack-time embedded-path rewrite landed.
    // Those clones left every session `.jsonl`'s embedded `cwd` pointing at
    // the SOURCE machine's path, so Claude `/resume` showed zero sessions
    // on the destination. This rewrites the stale source path (read from
    // the file's own embedded cwd) → the registered project path. Fast
    // (mismatch check reads one line per slug dir), idempotent (no-op once
    // they match), and fully non-fatal. Runs every boot — cheap on clean
    // installs, self-correcting for affected ones.
    run_repair_cloned_session_paths();
    boot_clock.phase("cloned session paths");

    // 0.46.0 (a clone carries its Threads, CL5): a clone's imported main
    // Thread that waited for a pinned Chat settles onto the pin once one
    // is known (also settled on resolve and on every pin write). Cheap
    // (indexed on pending rows) and non-fatal.
    run_settle_imported_threads();
    boot_clock.phase("imported threads");

    // 0.39.0 K2 Connect prep: `legacy_agent_types_v1` migration moved
    // from `src-tauri/src/lib.rs` (where it ran only on Tauri startup).
    // Headless daemons / K2 Connect now pick up the pre-0.34 pod-
    // vocabulary frontmatter rewrite without Tauri ever booting. Gated
    // by the `code_migrations` table so it's a one-shot pass per DB.
    run_legacy_agent_types_v1_migration();
    boot_clock.phase("agent types migration");

    // 0.39.0 sidebar polish — auto-pin every workspace that was in
    // agent mode pre-0.39.0, so the retirement of the auto-promote-to-
    // top behavior doesn't make users think their agents disappeared.
    // Gated by `code_migrations` so it's a one-shot pass per DB.
    run_auto_pin_existing_agents_migration();
    boot_clock.phase("auto pin agents");

    // 0.39.1 correction — the 0.39.0 ship of the above migration had
    // an over-broad filter that pinned manager/coordinator/pod
    // workspaces too. This corrective migration unpins those for
    // users who already ran the buggy version. Gated by its own
    // `code_migrations` ID so it runs once per DB; no-op for fresh
    // 0.39.1 installs (where the corrected filter pinned only
    // agent + custom from the start).
    run_correct_auto_pin_filter_migration();
    boot_clock.phase("auto pin filter");

    // W0 (0.46.0) security heal — agent-backed public wiki chat is
    // disabled. Every boot: any workspace still opted in is switched off,
    // the skip-permissions the old toggle wrote is reverted, leftover
    // daemon-held chat keys are revoked, each change is auth-audited.
    // Idempotent (a clean DB does nothing). See `wiki_routes`.
    {
        let healed = crate::wiki_routes::boot_heal_public_chat();
        if !healed.workspaces.is_empty() || !healed.keys_revoked.is_empty() {
            log_debug!(
                "[daemon/boot] wiki public chat heal: {} workspace(s) turned off ({} skip-permissions reverted), {} chat key(s) revoked",
                healed.workspaces.len(),
                healed
                    .workspaces
                    .iter()
                    .filter(|h| h.skip_permissions_reverted)
                    .count(),
                healed.keys_revoked.len(),
            );
        }
    }

    boot_clock.phase("wiki public chat heal");
    // Canonical-agents feature — harness fan-out is OFF by default and is
    // applied ONLY by the per-workspace, user-confirmed checkbox. This
    // migration is now NEUTERED (no-op): it used to bulk-opt every
    // existing agent-mode workspace into fan-out, a retroactive fleet-wide
    // application the product owner forbids. We still call it so the
    // `code_migrations` sentinel is recorded (and never re-runs), but it
    // applies nothing. There is NO auto-apply on new agents either — the
    // former global "default for new agents" flag was removed entirely;
    // turning a workspace into an agent does nothing to its fan-out marker.
    run_enable_fanout_for_enabled_agents_migration();
    boot_clock.phase("fan-out migration");

    // 0.46.16: "Let this agent hire agents" back on for the
    // workspaces from before 0299 that a person hasn't set since (migration
    // 0319's candidates against the Access Audit). Once per DB.
    run_agents_hire_restore_migration();
    boot_clock.phase("hire switch restore");

    // Phase 2 Unit 4 — workspace_layouts one-shot migration moved
    // from `src-tauri/src/lib.rs::migrate_workspace_layouts_to_db`.
    // Reads `~/.k2so/settings.json#workspaceLayouts`, inserts each
    // pre-existing layout into the `workspace_layouts` table, then
    // strips the key from settings.json. Idempotent on the second
    // boot (the key is gone). Running daemon-side means a remote
    // daemon (K2 Connect) picks it up without Tauri being present.
    k2_core::db_ops::migrate_workspace_layouts_to_db();
    boot_clock.phase("layouts to database");

    // 0.34.0 Phase 3.1 — register the daemon-side InjectProvider +
    // WakeProvider so awareness::egress can actually reach live
    // sessions. Before this, signals to live targets landed in the
    // bus + activity_feed but never in the target's PTY.
    providers::register_all();
    crate::session_origin::register_write_check();
    boot_clock.phase("providers");

    // 0.45.1 (quiet-gate PRD §6.1): a crashed cell or a killed daemon can
    // leave `inet k2sandbox_<uid>` egress tables behind, and an old-style
    // table blackholed every refused localhost connection on the host.
    // No cell is live yet at boot, so delete every table whose uid owns no
    // process. Only sandbox builds running as root (the only ones that can
    // install these tables) touch nft at all.
    #[cfg(all(target_os = "linux", feature = "sandbox-microvm"))]
    if unsafe { libc::geteuid() } == 0 {
        match cell_egress::sweep_stale_tables() {
            Ok(removed) if !removed.is_empty() => {
                log_debug!("[sandbox] boot: removed stale egress tables for uids {removed:?}")
            }
            Ok(_) => {}
            Err(e) => log_debug!("[sandbox] boot: stale egress-table sweep failed: {e}"),
        }
    }

    // Phase 2 Unit 3 — daemon-side terminal event sink. Wires
    // `k2_core::terminal::TerminalManager`'s event emissions onto
    // the daemon's broadcast channel as `WireEvent` frames named
    // `terminal:{title,bell,exit,grid}:<id>`. Tauri's
    // `daemon_events.rs` re-emits them via `AppHandle::emit` so the
    // renderer's existing `listen('terminal:grid:<id>')` subscribers
    // keep working. Must run BEFORE any `/cli/terminal/create`
    // request can land, which means before `start_listener` accepts
    // its first connection (we register synchronously here).
    terminal_event_sink::register((*event_tx).clone());

    // The old ngrok Companion server is gone. Its settings block can hold
    // a live ngrok token and an old password hash: drop it from
    // settings.json once, so it stops riding along in settings reads.
    match k2_core::app_settings::scrub_legacy_companion_block() {
        Ok(true) => log_debug!("[daemon] settings: removed the old Companion block (ngrok token, password hash)"),
        Ok(false) => {}
        Err(e) => log_debug!("[daemon] settings: removing the old Companion block failed: {e}"),
    }

    boot_clock.phase("sandbox tables, event sink and settings scrub");
    // Phase 3.1 F3 — boot-time pending-live replay. Previous
    // 0.37.5 migration: legacy `<sanitized_pid>_<agent>/` queue dirs
    // (pre-0.37.5 keying) merged into bare `<sanitized_pid>/`. MUST
    // run BEFORE boot_sweep so the in-memory `pending_state` counter
    // is built from the post-migration shape. Idempotent.
    pending_live::migrate_legacy_dirs_to_bare_pid();
    boot_clock.phase("pending-live folders");

    // 0.38.0 — heal corrupt `workspace_layouts.layout_json` rows
    // written by pre-0.38.0 builds whose mount-time sync:tabs-request
    // broadcast race appended duplicate tab entries that all pointed
    // at the same daemon paneGroup. Gated by a code_migrations marker
    // so it's a one-shot pass. See `workspace_layouts_dedup` for
    // signature derivation and unit tests.
    workspace_layouts_dedup::run_once();
    boot_clock.phase("layouts dedup");

    // 0.38.0 — migrate `version: 1` layouts to v2 (metadata-only for
    // daemon-backed tabs). Independent code_migrations marker
    // (`0.38.0-layout-v2-emit`) so the dedup and the v2 emit can be
    // re-run independently in future versions. Renderer also performs
    // the same migration on read (`tabs.ts::migrateLayoutToV2`).
    workspace_layouts_dedup::run_v2_emit_once();
    boot_clock.phase("layouts v2 emit");

    // Workspace Resources — one-shot INSERT OR IGNORE of every
    // isPinnedFile file-viewer path from workspace_layouts
    // (prd-workspace-resources-v1 R8). Never unpins tabs.
    workspace_resources_migrate::run_once();
    boot_clock.phase("workspace resources");

    // 0.45.1 — fork tabs (`--resume <id> --fork-session`) opened before
    // this build claimed the source workspace's conversation id. Give
    // each its own pane key and split its Thread rows out (TR20).
    // One-shot, gated by a code_migrations marker; logs each re-key.
    k2_core::fork_tab_repair::run_once();
    boot_clock.phase("fork tab repair");

    // A8 H2 — one-shot: agents the old `k2 agent hire` named "AGENT.md" /
    // "ROLE.md" (both name stores) go back to their folder name.
    agent_name_repair_migrate::run_once();
    boot_clock.phase("agent name repair");

    // daemon-run may have queued signals for offline agents that
    // never got injected (daemon crashed before the session came
    // online). The sweep leaves them on disk for the next spawn's
    // drain, deletes a second file for one signal id and drops any
    // older than an hour; it writes nothing, so a boot never
    // multiplies or re-dates the queue.
    for (agent, kept) in pending_live::boot_sweep() {
        log_debug!(
            "[daemon/boot] {kept} pending-live signals queued for agent {agent} (will deliver on next spawn)"
        );
    }

    boot_clock.phase("pending-live replay");
    // Phase 3.2 G1 — harness watchdog. Tails session_map + the
    // session registry, logs + emits watchdog SemanticEvent frames
    // when sessions go idle past configured thresholds, and
    // escalates to Ctrl-C / SIGKILL. Config is read from env vars
    // (K5_WATCHDOG_*, the old K2SO_WATCHDOG_* names still read); set
    // K5_WATCHDOG_DISABLED=1 to turn it off entirely. See `watchdog::config_from_env` for the
    // defaults.
    let _watchdog_handle = watchdog::spawn(watchdog::config_from_env());

    // K2 Mail S1 — Stalwart sidecar health cadence. No-op unless the
    // daemon is a Linux box (mail_supported); then a single detached
    // thread checks systemd state + the authed mgmt-API ping every
    // 60 s (skipping while an enable runs / nothing is installed),
    // persists transitions onto `mail_server.status`, and raises the
    // standard `mail:server-state-changed` event on failures.
    // 0.45.4: FIRST finish or roll back a `k2 hostmail upgrade` the last
    // daemon process died in (Stalwart must never be left stopped). It
    // claims the upgrade flag + enable latch before returning, so the
    // health loop and the reconciles below stay out until it is done.
    mail::upgrade::spawn_boot_recovery();
    mail::supervisor::spawn_health_loop();
    // Boxes enabled before the IMAP listener template (0.40.147) have
    // no imap :143 / imaps :993. Linux-only detached thread: waits for
    // the Stalwart admin API, creates ONLY the missing IMAP listeners
    // (create-only set, never listeners_apply), restarts Stalwart once
    // after a create. Logs and carries on on any failure.
    mail::imap_listeners::spawn_startup_reconcile();
    // Calendars S2: when the owner's DAV policy (k2 hostmail calendar
    // enable|disable) has accounts left over (backfilledAt unset), finish
    // them once. Linux-only detached thread; per-account permissions only
    // — never a Stalwart restart or hostmail disable/enable (CAL39).
    mail::dav::spawn_startup_backfill();
    // 0.46.6: lock Sieve writes on every K2 mailbox, turn enotify off,
    // record then remove leftover user Sieve scripts (kept: exactly `k2`
    // and `k2-forward`). Linux-only detached thread; idempotent.
    mail::sieve_lockdown::spawn_startup_reconcile();
    // 0.46.6: Email Notifications' delivery webhook on the local mail
    // server (one K2 x:WebHook, rewritten only when the daemon port, the
    // events or the key moved; removed with the box switch off).
    // Linux-only detached thread; idempotent.
    crate::email_notify::webhook::spawn_startup_reconcile();
    // 0.46.7: hosted mail forwards (prd-hostmail-external-forwarding-v1).
    // Writes every mailbox's Sieve forward block from `mail_forwards`
    // (importing same-box forwards that predate the rows), then hourly;
    // pauses outside forwards under air-gap / receive-only. Linux-only
    // detached thread; idempotent.
    mail::forward_sync::spawn_background();
    // K2-issuer boxes (mail host attached + a K2-planted mail cert): make
    // sure Stalwart's own ACME is Manual for the mail host's Domain. One
    // registry write, no restart; never flips back. Linux-only thread.
    mail::cert_owner::spawn_startup_reconcile();
    // 0.45.1 field fixes: lock the mail cert names (+ one guarded ACME
    // retry), repair the 3 spam rules a Stalwart without `bit_and` (before
    // 0.16.23) can't parse and move the rules pin with the installed
    // version, mx route → v4Only once (PTR + SPF are IPv4-only, so it
    // stays on 0.16.25), DANE off below 0.16.20 and put back from 0.16.20
    // (0.16.23+ also fixes the DNSSEC race); one ReloadSettings.
    // Registry only (restart only if the reload is refused). Linux thread.
    mail::defaults::spawn_startup_reconcile();
    sql::start_health_loop();
    // A K2-run Postgres (sew-db, the k2 db clusters) still running after
    // its package was upgraded: on boot and every 15 min; a notice to
    // the owner, never a restart. Linux only.
    crate::pg_stale::spawn();
    // Sew on K2 (S29 K12): the 60 s Sew health cadence, after first
    // finishing or rolling back an upgrade the last daemon died in. Linux
    // only; nothing runs while no Sew is installed.
    crate::sew::supervisor::spawn_background();
    // Voice rooms 0.46.8 (S9a/S9b): the media-path loop (it arms frpc-voice
    // exactly while voice runs the tunnel tier with the preview on, and tells
    // Sew and the voice BFF when the lane is down, §6.6 M11).
    crate::sew::media_path::spawn();
    boot_clock.phase("watchdog, mail, sql and sew start");

    // Files-drawer multi-writer live refresh — recursive watcher over
    // every registered project root. Agent shell writes and other
    // clients' FS mutations land as SessionEvent::FsChanged so every
    // thin client (local multi-window + K2 Connect) can refresh its
    // FileTree. DB is ready above; projects_list() is live.
    fs_live::start();
    charter_compose_watch::start();
    // Live docs (Markdown multiplayer v1, K1): the multiplayer cores'
    // switches from settings.json, then open ~/.k2/docs.redb and start the
    // session manager ONLY if a core is on (MC-6: every core off, the
    // default, opens nothing). Off the boot path: the open waits up to 5 s
    // for a handing-off predecessor to let go of the file.
    crate::docs::cores::boot();
    // 0.46.5 S0, once per install: a widget's version now covers its
    // manifest, so every hash changes; carry each signature to the new hash
    // (and rewrite old-shape saved copies) before anything reads them.
    if let Some(r) = k2_core::zen::version_carry::boot() {
        log_debug!(
            "[daemon/zen] widget version carry: {} version(s), {} signature(s) carried, {} with a changed manifest",
            r.versions.len(),
            r.carried(),
            r.differing().len()
        );
    }
    // Zen Mode (Z12/Z61): watch `~/.k2/zen/` only when this computer has
    // set Zen up; otherwise the first `page/ensure` starts it.
    zen_watch::start_at_boot();
    boot_clock.phase("file watchers, docs and zen");

    // heartbeat.port watchdog — see `run_heartbeat_port_watchdog` docs.
    // The daemon takes over `~/.k2so/heartbeat.port` whenever Tauri
    // isn't writing to it, so the CLI and launchd-triggered heartbeat
    // script always find a reachable server.
    {
        let k2_dir = k2_dir.clone();
        let token = token.clone();
        tokio::spawn(async move {
            run_heartbeat_port_watchdog(k2_dir, port, token).await;
        });
    }

    // Everything a route handler depends on is now in place — open the
    // gate. The dispatcher stops 503ing real routes, and the renderer's
    // /boot-status poll flips to phase=ready, mounts the app against the
    // correctly-paired daemon, and stops showing "Getting things ready…".
    // S2: the activity store consumes the hook plane and runs its timers
    // (row deadlines, 10 s liveness sweep) before any route can take a hook.
    activity_store::spawn();
    // One line when the owner turned the Codex per-tab passport check off.
    crate::session_token::log_switch_at_boot();
    // S4: rows go out as `activity_changed` (+ seq) and the compat events.
    activity_events::spawn();
    // S6: Thread turns follow the store and the transcripts.
    thread_activity::spawn();
    // workbench-v1 B7: a changed-files card on a worktree agent's Thread per turn.
    turn_changes::spawn();
    // 0.46.18: an agent told it's out of usage gets one "working again" line.
    crate::llm_out_notice::spawn_resume();
    // Thread cards past their time frame turn `expired` (0.45.5).
    overlay_routes::spawn_card_expiry();
    // Signed approvals past their answer_by turn `expired`.
    crate::approve::expiry::spawn();
    // A Thread that moves on Codex/Hermes adoption (pane key -> provider
    // id) tells its live views to follow, and its open turn moves too.
    overlay_ws::install_move_listener();
    // thread-read-v1: every known person starts fully read (the owner was
    // seen by migration 0190; Connect users are seen here, once).
    crate::read_routes::boot();
    boot_clock.phase("activity, overlay and read state");
    // Garden access (0.46.3): an install's first boot runs the upgrade pass
    // (grandfathered editors with "added automatically at upgrade" History
    // lines) before any route answers, so nobody sees empty lists first.
    if crate::garden_access::boot() {
        log_debug!("[daemon] Garden access: the one-time upgrade pass ran");
    }
    // Permission cards (0.46.11): the owner's one notice, when the boot
    // pass above turned the switch on.
    if crate::permission_default::notify(permission_cards_default) {
        log_debug!("[daemon] Permission cards: on by default; the owner was told");
    }
    // Card tiers (0.46.20): the owner's one notice, when the boot pass above turned them on.
    if crate::card_tiers::notify(tiers_boot.default_pass) {
        log_debug!("[daemon] Card tiers: on by default; the owner was told");
    }
    crate::notice_dedup::boot(); // 0.47.2: once, close exact duplicate owner notices (keeps the newest)
    // The card answer record's anchors into the vault (prd-permission-card-tiers-v1 §7.2).
    crate::card_tiers::start_anchors();

    // k2-ptyd S3 B1 (prd-k2-ptyd-v1 §7.9, P29): adopt the agent sessions
    // that survived the restart — after the event bus, the terminal sink
    // and the activity store, before `ready`, so the heartbeat monitor's
    // boot overdue fire and every reattaching client see them. Bounded to
    // 10 s (the rest are retried in the background). No-op without ptyd.
    crate::ptyd_adopt::b1();
    // Fenced terminals' scopes left from before this start (a crash freed
    // their terminals): emptied before the first new spawn.
    crate::agent_isolation::sweep_terminal_scopes_at_boot();
    // The kernel checks: the default (on where the server supports them and
    // an agent's folder fence is on, unless the owner turned them off), then
    // the root helper's record is followed before the first fenced placement,
    // and the running sessions' hook sockets are listed again; then the 60 s
    // check.
    crate::agent_isolation_kernel::boot();
    crate::agent_isolation_kernel::spawn_tick();
    boot_clock.phase("garden access, permission default, ptyd adopt");

    // Mobile dev: register the device lanes before `ready`, so the first
    // `/boot-status` a client reads as ready already lists `mobile-sim-v1`
    // where a lane can run (`sim_routes::start` below runs later in boot).
    // Cheap: no probe runs here.
    crate::sim_routes::register_lanes();
    boot_clock.phase("sim lanes");

    // Postal (Beta): the network loop, once the DB and vault are up; it
    // idles while the switch is off.
    crate::postal_net::start();
    // SOC 2 report card (B-4): the compliance engine and its scheduler. Off
    // by default: nothing starts and nothing is written until the Owner
    // turns compliance on (`POST /cli/compliance/settings`).
    crate::compliance_routes::boot();
    boot_status::set_ready();
    boot_clock.ready();
    // K5's home move (dark, the k5 brand only): the "runs K5 now" marker
    // comes LAST, once this daemon answers ready and no update is pending.
    // The marker is lane L3's (`takeover_marker::write_marker`); NoMarker
    // until it lands. Compiled only into a build that receives the switch.
    #[cfg(k2_bridge_receive)]
    match k2_core::home_move::finish_after_ready(&k2_core::home_move::BrandHomeNames, k5_commit_marker()) {
        Ok(true) => log_debug!("[daemon] K5 home move finished: marker written"),
        Ok(false) => {}
        Err(e) => log_debug!("ERROR [daemon] K5 home move marker: {e} (the next boot tries again)"),
    }
    // After K5's commit (handover PRD 6.9 steps 11-14): the import record
    // to stored, the vault's re-key, K2's retire modes. Every start until
    // each is done; nothing waits for it.
    #[cfg(all(k2_bridge_receive, target_os = "macos"))]
    crate::k5_after_commit::spawn();
    // R1 slice 10: the k5 CLI's usage counts reach their table every 60 s
    // (and at shutdown, below). The first pass loads the stored totals.
    crate::cli_usage::spawn_flush_loop();
    if let Err(e) = crate::rt::spawn("boot-after-ready", after_ready_workspace_pass) {
        log_debug!("[daemon] the after-ready workspace pass did not start: {e}");
    }
    log_debug!("[daemon] boot complete — phase=ready");
    // 0.46.9: Thread and project chat deliveries a restart left queued go
    // back on their agents' lanes (the journal, migration 0267). After
    // `ready` and the session adoption above, so a wake can spawn and the
    // agents that survived get their lines in the order they were sent.
    let _replayed = delivery_journal::replay_on_boot();
    // 0.46.4: the boot migrations' leftovers whose trash timed out, now off
    // the boot path (background thread, no Finder, never deleted).
    let _deferred_trash = k2_core::safe_delete::trash_later(deferred_boot_trash);
    // Speed pass P6: the unread summary's per-doc facts for Thread lines
    // written before this build (one background thread, after `ready`;
    // counts are exact before it finishes, only slower).
    k2_core::overlay::spawn_doc_meta_backfill();
    // ticket-thread-v1 (0.46.17): tickets filed before this build move
    // their messages into their Thread (`ticket:<id>`), resumable, one
    // background thread; then the daily sweep of ticket conversations whose
    // ticket is gone. Old tickets read their old rows meanwhile.
    k2_core::feedback_thread::spawn_backfill_and_sweep();
    // project-chat-thread-v1: projects from before this build move their
    // chat into their Thread (`project:<id>`), resumable, one background
    // thread; then the reconcile after a rollback and the daily sweep of
    // project conversations whose project is gone. Unmoved projects read
    // their old rows meanwhile.
    k2_core::project_chat_thread::spawn_backfill_and_sweep();
    // P44: adopted sessions' cell sockets accept only from here on.
    crate::ptyd_adopt::serve_adopted_cells();

    // prd-daemon-activity-and-thread-working-v1 DA7: the daemon installs
    // the agent CLI hooks itself (headless boxes too): one pass on the
    // blocking pool now that boot is ready, then every 10 minutes.
    let _hook_install_handle = hook_install::spawn();

    // Token ledger: full transcript scan on a 15-minute timer, plus a
    // per-workspace idle scan. Headless — the renderer does not read
    // provider JSONL. Does not walk every transcript tree on idle.
    token_usage_scan::spawn();

    // Heartbeat S6: Keep awake (Off / While agents are working / Always)
    // runs here so it holds with no client attached.
    power::keep_awake::spawn();

    // Certificates K2's own ACME issuer made (`k2 domain` names, every
    // role): one detached thread, first scan ~5 min after boot, then
    // hourly; renews inside 30 days of expiry with per-name backoff.
    // Skips under air-gap. Never Stalwart's or Caddy's own certificates.
    domains::renew::spawn();

    // 0.46.6: custom App names (prd-app-custom-domains-v1 §6): the TXT +
    // DNS re-checks (waiting every 10 min, served names daily) and the
    // first certificate of a proven name. Nothing under air-gap.
    crate::apps::custom_domain_flow::spawn_loop();
    // 0.46.9: one-click suite App installs (prd-one-click-suite-apps-v1
    // R41): every running or waiting install job resumes at its step and
    // moves on with no client attached.
    crate::apps::catalog_job::spawn_driver();
    // 0.46.8 (Path B): the custom-name table both terminators serve, built
    // now (so the tunnel's first frpc render below already carries this
    // box's Path B names) and every 30 s after, front443 or not; and K2's
    // relay addresses, which are never a visitor (PB-6).
    crate::apps::custom_names::spawn_refresh();
    crate::relay_addrs::spawn_refresh();

    // Hosted-mail backup B1: the churn observer (Linux, hostmail installed
    // only). One detached thread, first tick ~10 min after boot, then
    // hourly; lists the Stalwart store once a day. Never stops Stalwart,
    // never copies data, never sudo.
    mail::backup::spawn_observer();

    // Root helper auto-heal (prd-k2-root-helper-v1 §8.2): Linux only, one
    // detached thread ~2 min after boot (= after every hop). Fetches the
    // signed helper for THIS daemon version and installs it through
    // `helper self-update`; rollback on a bad answer; backoff on 404 /
    // offline; skips under air-gap and package-owned helpers. Shares the
    // hosted-mail busy latch. Never blocks boot.
    crate::root_helper::heal::spawn_auto_heal();

    // 0.46.19: a claimed hosted server whose hosted-claim marker is still
    // here (an older root helper at the claim) retries its removal at
    // every start; the auto-heal retries again once it updates the helper.
    // One detached thread; never blocks boot.
    crate::first_owner_claim::spawn_kept_marker_retry();

    // prd-app-runtime-update-continuity-v1 R4: the App engine heal. Linux,
    // engine installed, Apps on, `appsEngineHeal` (default on): installs the
    // k2-app-engine that matches THIS daemon (staged by the updater or the
    // installer, else the release) through the root helper's existing
    // `apps install-engine` verb, at once (Apps wait on the engine; the
    // supervisor kicks pending restarts when it lands, R43). Never blocks
    // boot.
    crate::apps::engine_heal::spawn();

    // Runtime stage H: converge the unit's hand-off drop-in (KillMode=
    // process, NotifyAccess=main, ExecReload=SIGUSR2, OOMPolicy=continue) —
    // through the root helper on a system unit, directly on a user unit.
    // Background, never blocks boot; K2_HANDOFF_DROPIN=off opts out.
    crate::handoff_setup::ensure_on_boot();

    // akri 2026-10-24: a runtime dir under /run/user/<uid> or /dev/shm
    // with no linger is deleted by systemd-logind when the user's last
    // login session ends (frpc.toml, agents' secret files). One WARN with
    // the fix; the unit's RuntimeDirectory=k2 (above drop-in) avoids it
    // from the next unit start.
    crate::vault::spawn::warn_logind_risk_at_boot();

    // prd-dns-pending-and-cutover-safety-v1 P1: re-check `pending_ns`
    // custom domains with k2.dev by itself (one read-only GET per tick,
    // 1 min → daily by age), so a zone k2.dev flipped active opens record
    // writes without `k2 domain refresh`. Parks while nothing is pending;
    // attach/refresh wake it. Skips under air-gap / unpaired.
    domains::pending_watch::spawn();

    // P19 + SS9: after ready (never blocks the gate), finish the 0.46.3
    // upgrade marks (one owner summary), then re-assert only decisions
    // that grant (never a card in bulk, never a grant for an undecided
    // risky folder). Worktree cwds not in projects.path are covered by the
    // spawn gate. Then follow folders with live AI sessions for changes
    // (U0: Claude reloads hooks mid-session).
    tokio::spawn(async move {
        let _ = tokio::task::spawn_blocking(|| {
            crate::folder_trust::boot_pass();
            crate::folder_trust_watch::start();
        })
        .await;
    });

    // 0.46.11: a K5 room's transcript is ready → a note to the agents the
    // room sends transcripts to (opt-in per room). Idle (one skin.db read a
    // minute) while no room sends any.
    tokio::spawn(crate::voice::transcripts::run_notifier());

    // Session-archive daily sweep (session_archive.rs): protects agent
    // transcripts from provider reaping (~30d) by copying aged sessions
    // into `.k2/session-archive/`. First pass ~2 min after boot (off the
    // hot path), then every 24h. spawn_blocking: it's pure filesystem
    // walking + copies, potentially GBs on the first pass.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        loop {
            let _ = tokio::task::spawn_blocking(k2_core::session_archive::run_daily_sweep).await;
            tokio::time::sleep(std::time::Duration::from_secs(24 * 3600)).await;
        }
    });

    // App guest uploads (`POST /cli/fs/upload-chunk` with a `k2skn_`
    // pass): delete temp parts nobody finished. Each live part has a
    // marker in `~/.k2/upload-parts/`; a part untouched for
    // `ABANDONED_PART_TTL` (7 days) is removed. First pass ~5 min after
    // boot, then hourly. Only ever deletes guest part files.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        loop {
            let swept = tokio::task::spawn_blocking(|| {
                k2_core::fs_guest_upload::sweep_abandoned(
                    &k2_core::fs_guest_upload::ledger_dir(),
                    k2_core::fs_guest_upload::ABANDONED_PART_TTL,
                    std::time::SystemTime::now(),
                )
            })
            .await;
            match swept {
                Ok(Ok(r)) if r.removed > 0 => {
                    log_debug!("[fs/upload-chunk] swept {} abandoned guest upload part(s)", r.removed)
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log_debug!("[fs/upload-chunk] WARN: abandoned-part sweep: {e}"),
                Err(e) => log_debug!("[fs/upload-chunk] WARN: abandoned-part sweep join: {e}"),
            }
            // 0.46.9: resumable upload sessions and download grants past
            // their expiry (an expired session's part goes with it).
            let expired = tokio::task::spawn_blocking(|| {
                k2_core::fs_transfer::sweep_expired(
                    &k2_core::fs_transfer::uploads_dir(),
                    &k2_core::fs_transfer::downloads_dir(),
                    &k2_core::fs_guest_upload::ledger_dir(),
                    k2_core::fs_transfer::now_secs(),
                )
            })
            .await;
            match expired {
                Ok(Ok(r)) if r.uploads + r.downloads > 0 => {
                    log_debug!("[fs/transfer] swept {} upload session(s), {} download grant(s)", r.uploads, r.downloads)
                }
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log_debug!("[fs/transfer] WARN: expiry sweep: {e}"),
                Err(e) => log_debug!("[fs/transfer] WARN: expiry sweep join: {e}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    // prd-app-phone-pairing-v1 (V5): the link files of every pairing App,
    // from skin.db into memory, before any App connection is served.
    if let Err(e) = tokio::task::spawn_blocking(crate::app_pairing::refresh_all_links).await {
        log_debug!("[app-pairing] WARN: boot snapshot join: {e}");
    }

    // 0.46.20, once per session store: phones paired from the owner token
    // before the pairing check existed. The owner's own linked logins'
    // phones keep working; the owner gets one notice listing every such
    // phone (Keep / remove). Before any phone's request is served.
    if let Err(e) = tokio::task::spawn_blocking(crate::connect_device_routes::review_at_boot).await {
        log_debug!("[pairing] WARN: phone review join: {e}");
    }

    // Email Notifications (prd-email-notifications-core-v1 §5.2, E5, E22):
    // scheduled sends every 15 s; sender-mailbox sweep, log retention,
    // idempotency keys and retired addresses hourly. Headless.
    crate::email_notify::sweep::spawn();

    // prd-custom-app-push-v1 CP6: push devices whose pass or device
    // sign-in expired without a revoke. First pass ~6 min after boot,
    // then hourly.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(360)).await;
        loop {
            if let Err(e) = tokio::task::spawn_blocking(crate::app_push::sweep).await {
                log_debug!("[app-push] WARN: sweep join: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    // 0.46.9: account deletion requests whose grace period ended complete,
    // and client log bundles past their App's retention go. First pass
    // ~7 min after boot, then hourly. Headless.
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(420)).await;
        loop {
            match tokio::task::spawn_blocking(crate::app_account_deletion::sweep).await {
                Ok(n) if n > 0 => log_debug!("[account-deletion] {n} request(s) completed at the end of their grace period"),
                Ok(_) => {}
                Err(e) => log_debug!("[account-deletion] WARN: sweep join: {e}"),
            }
            if let Err(e) = tokio::task::spawn_blocking(crate::app_client_logs::sweep).await {
                log_debug!("[client-logs] WARN: sweep join: {e}");
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });

    // app-user-profile §3.7 (0.46.5): write the sessions' remembered
    // last-used times to skin.db and drop the rows of ended sessions,
    // every 5 minutes (a pass resolve never writes).
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
            match tokio::task::spawn_blocking(k2_core::skin::profile::flush_last_seen).await {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => log_debug!("[app-profile] WARN: last-seen flush: {e}"),
                Err(e) => log_debug!("[app-profile] WARN: last-seen flush join: {e}"),
            }
        }
    });

    // task #672 — canonical daemon-owned Active reaper. A single
    // long-lived task that owns the grace-reap of dormant workspace
    // chat PTYs, keyed on the canonical Active set (replaces the
    // per-client renderer sweeps). Its first pass is the boot
    // reconciliation that arms timers for already-aged survivors
    // (#663 boot-survivor gap, daemon-side). Spawned after the
    // readiness gate opens so it operates against fully-migrated state.
    let _active_reaper_handle = active_reaper::spawn();

    // Claude and Codex subscription windows. Headless — no webview — and
    // not hung off the heartbeat monitor.
    let _subscription_usage_handle = subscription_usage::spawn();
    // LLM login wallet: import each tool's live login as the active
    // "Default" entry when nothing is active, then keep idle logins warm
    // (never the active one, never under air-gap).
    // Saved logins (prd-llm-logins-in-vault-v1): the vault sealer and the
    // storage switch go in before the wallet's boot import.
    llm_accounts_runtime::install_storage();
    llm_accounts_runtime::spawn();
    // Auto-rotate (opt-in, per person): presses Next by itself when the
    // live subscription reaches 99% of its limit. Headless.
    crate::llm_auto_next::spawn();
    // App users' personal wallets (0.46.3): re-seal idle slots, keep them
    // warm, and the lifecycle (dormant after App access is lost, deleted
    // 30 days later). Headless: runs with no client attached.
    crate::person_wallet_runtime::spawn_loop();
    // First run without git (0.46.4): once git runs (Apple's command line
    // tools finished installing, or a package landed), do the git steps
    // Add workspace left waiting. Headless: no client needed.
    crate::git_tools_routes::spawn_loop();

    // Published services: boot reattach/respawn of desired=running
    // rows. Own process group / Job Object — stop_tunnel / Active
    // reaper must not reap them (they are not in v2_session_map).
    let _publish_runtime_handle = publish_runtime::spawn();

    // App runtime stage 1 (prd-k2-app-runtime-v1), after the DB is open:
    // in preview, re-adopt running Apps and open their front ports.
    // S14: App gateway links dispatch with this state (installed before
    // the supervisor re-adopts guarded Apps and re-opens their links).
    crate::apps::gateway::install(state.clone());
    if k2_core::deploy::enabled() {
        crate::apps::supervisor::ensure_started();
        // F4: Apps whose workspace was removed before 0.46.3 are parked
        // (never deleted) and the owner hears once. After the supervisor
        // re-adopted them, so a running orphan is drained and stopped.
        let parked = crate::apps::ownership::sweep_orphans();
        if !parked.is_empty() {
            k2_core::log_debug!("[apps] parked {} orphaned App(s): {}", parked.len(), parked.join(", "));
        }
        // 0.46.5 (prd-app-handoff-v1 §4.9): the handover undo-window sweep
        // (boot recovery runs first in the re-host wave's thread, §4.8).
        crate::apps::handover::spawn_sweeper();
    }
    // S9 (AR23): Garden widget versions write deploy_audit rows.
    k2_core::deploy::widget_events::install_db_sink();
    // App ids are box-wide (§8.4): name published labels that can't become
    // App ids (reserved words, a label several workspaces use).
    crate::apps::routes::log_upgrade_notices();
    // prd-agent-app-permissions-v1 Q4: tell the owner once which agents
    // kept "Build and run Apps" from the old switch (0197's review list).
    // First, once: 0197's cap → core backfill put two agent-reaching caps
    // in a core (slice B); rows still as 0197 wrote them are re-derived.
    let fixed = crate::apps::cores::fix_backfill_once();
    if !fixed.is_empty() {
        k2_core::log_debug!("[apps] 0197 cores backfill corrected for {} workspace(s)", fixed.len());
    }
    if let Some(id) = crate::apps::access::review_note_once() {
        k2_core::log_debug!("[apps] access review note filed: {id}");
    }

    // K2 Connect #4 — daemon-canonical connect-session reaper. A single
    // long-lived task that evicts EXPIRED persisted login sessions from
    // `connect-sessions.json`, independent of any client (GH#22 lesson: a
    // headless daemon must still reap; never key expiry on a renderer).
    // `validate_session` already rejects+deletes expired/revoked records on
    // every call — this is the hygiene backstop for sessions never
    // presented again after expiry. First pass runs at boot.
    let _session_reaper_handle = session_reaper::spawn();
    // Sew chat-pass keys (S28 §7.3): daemon-owned rotation tick, headless-
    // safe. Maintains an existing keyring only; never creates one.
    let _chat_keys_maint_handle = crate::chat_pass::maint::spawn();

    // Idle-reaper for API-created sandbox cells: tears a cell down once it's
    // been idle past its per-request `timeout_secs` (default 180). Replaces the
    // guest-init `sleep 86400` observability hack. No-op until a cell registers.
    let _sandbox_reaper_handle = sandbox_reaper::spawn();

    // Heartbeat reliability monitor: boot-time overdue scan (misses
    // catch up on restart without waiting for — or depending on — the
    // launchd tick), wall-clock-jump detection (immediate re-evaluation
    // on wake-from-sleep), and tick-transport self-heal (reinstall a
    // silently-missing dev.k2.heartbeat agent). Spawned after the
    // readiness gate so the scan runs against fully-migrated state.
    let _heartbeat_monitor_handle = heartbeat_monitor::spawn();

    // `k2 job` (prd-vault-gaps-v1 item 5): runs a previous daemon left
    // running are `interrupted` and their passports revoked; then the
    // daemon's own scheduler loop runs due jobs, headless or not.
    crate::jobs::boot();
    let _jobs_handle = crate::jobs::spawn_loop();
    // App cron and the daily base backups of archiving named clusters
    // (prd-app-supabase-compat-v1 §11): headless, like the jobs loop.
    crate::apps::cron::spawn_loop();
    crate::sql::pitr::spawn_loop();

    // `k2 ci` (0.46.10, C6a): the CI watch/reap loop, headless (it idles
    // while compute is off).
    let _ci_handle = crate::ci_engine::spawn_loop();

    // Garden v3 data sources (prd-garden-v3-external-data-cards-v1): the
    // poller runs on its own threads, with no window open. Gaps from the
    // restart are marked first [GV57].
    crate::sources::start();

    // Garden data (contract-garden-data-v1): idle close, audit counts and
    // the hourly tombstone reaper / orphan pass. The store opens lazily.
    crate::garden_data::start();
    // Local Grok Bots (0.45.7): idle unless Show is on.
    crate::grokbots_watch::start();
    // Mobile dev (prd-mobile-dev-v1, 0.46.6): probe the device lanes
    // (registered before `ready`), re-adopt recorded devices, and the idle
    // / data reaper. Headless like the rest.
    crate::sim_routes::start();

    // Heartbeat S3 wait pass (HB18/HB22): fills every row's stored
    // next_fire_at + wait_reason at boot, then runs the overdue
    // watchdog every 60 s. Its own task — it must keep reporting even
    // when the tick it watches has stopped.
    let _heartbeat_wait_handle = heartbeat_wait::spawn();
    // Room-scope R9 (0.46.1): grant/role/guest writes emit room_members_changed.
    crate::apps::surfaces::install_listener();

    // Federation outbox drain (audit finding #5 — the retry loop the durable
    // outbox promised). Sweeps queued cross-server messages to reachable
    // peers with per-peer exponential backoff; its FIRST pass is the boot
    // trigger for messages queued before a restart. No-op every tick while
    // federation is off or every queue is empty.
    let _federation_drain_handle = federation_drain::spawn();

    // Send feedback to K2 (prd-k2-product-feedback-v1 PF16): `sending`
    // rows go back to `queued`, then a 60 s sweep. Nothing leaves while
    // air-gap is on, sending is off, or there is no K2 Connect pairing.
    let _product_feedback_drain_handle = product_feedback_drain::spawn();
    // The makers' news (docs/product-feedback-replies-v1.md): pulled, never
    // pushed, naming only this server's own reports; daily while it follows
    // one, on demand and after a send or an answer, at most 8 an hour, under
    // the drain's holds. Answers to the makers go from the same loop.
    let _product_feedback_replies_handle = product_feedback_replies::spawn();

    // Sew S31 delivery hub: one poller per agent workspace with chat
    // access types its Sew deliveries into its terminal (`via = chat`).
    // Idle while Sew chat is off (always on a Mac); kicked by chat grant
    // and access changes.
    let _sew_hub_handle = crate::sew_chat::hub::spawn();

    // Voice rooms (preview): the SW-3 occupancy follower. Headless; idle
    // (holds nothing, sends nothing) while voice_rooms_preview is off.
    let _voice_occupancy_handle = crate::voice::occupancy::spawn();
    // The voice BFF's held Sew sessions: renewed before they expire, so a
    // login keeps one lineage (one e2ee device on a phone). Idle while
    // voice rooms and Home chat are both off.
    let _voice_sessions_handle = crate::voice::bff::spawn_keeper();

    // People and channels on Home: the held person sessions and their
    // followers. Idle (holds nothing) while the homeChat switch is off.
    crate::home_chat::follower::spawn();
    // homes-people-group-v1: channels Sew makes arrive in their people's
    // People group (the ledger hands them over once Sew answers).
    crate::home_chat::arrivals::install();
    // S14: phone pushes for DM call rings (idle while Home chat is off).
    crate::home_chat::call_push::spawn();
    // HC-25: DM and channel pushes for App users, on the App's own push
    // path (idle while K2_APP_CHAT_PUSH is off or Sew isn't set up).
    crate::app_push::chat::spawn();

    // Remote desktop (D6): the routes and the stream talk to the real
    // K2 Screen (k2-deskd); a switch left on starts it again.
    crate::desktop::managed::boot();
    // Virtual desktops (Linux): take back those left running; never starts one.
    crate::desktop::virtual_desktop::boot();

    // Sew S27 grant hook: delivers `tool_outbox` rows (written in the same
    // skin.db transaction as each chat grant change) to Sew's mgmt socket,
    // and runs the reconcile sweep. Its FIRST pass is the boot pass, so
    // rows queued before a restart deliver now. Idle while no tool target
    // is enabled (macOS boxes never enable Sew).
    let _tool_hook_worker_handle = tool_hook_worker::spawn();

    // 0.45.2: federation has its own identity key. Load it once at boot so
    // the one-time copy from tunnel-key.pem happens before anything else
    // could replace the tunnel key (same fingerprint, no peer re-pairs).
    match k2_core::federation::identity::load_or_create_with_source() {
        Ok((_, k2_core::federation::identity::IdentitySource::Existing)) => {}
        Ok((_, source)) => k2_core::log_debug!(
            "[federation] identity key created at {} ({source:?})",
            k2_core::federation::identity::identity_path().display()
        ),
        Err(e) => k2_core::log_debug!("[federation] WARN: identity key unavailable: {e}"),
    }

    // 0.45.2: tell paired peers when this box's address changes (signed
    // address notices). Its first pass is the boot check: a change made
    // while the daemon was down is announced now, and pending notices from
    // before a restart are retried.
    let _federation_address_handle = federation_address::spawn();

    // 0.46.19: tell paired peers when a workspace's handle or display name
    // changes, so their saved connections follow it. The first pass is the
    // boot check (the first ever only records the names).
    let _federation_rename_handle = federation_rename::spawn();

    // K2 Mail S2 (prd-email-server-v1 §6.3) — the mail-domain DNS
    // verification poller: pending/broken domains re-check every ~5
    // minutes (propagation retries never fail-fast, pre-mortem #4),
    // Verified domains re-verify DAILY; a Verified→broken regression
    // raises the standard `mail:domain-status-changed` event. No-op
    // every tick while no mail domains exist (one indexed SELECT).
    let _mail_dns_verify_handle = mail::dns_verify::spawn();

    // Agent-scheduled outbound flusher (mail_outbound status=scheduled).
    let _mail_scheduled_flusher_handle = mail::schedule::spawn_scheduled_flusher();
    // 0.46.11: agents hear about mail on the inboxes someone chose.
    mail::watch::spawn();

    // K2 Mail S8 (prd-email-server-v1 §9) — the nightly deliverability
    // doctor: a server-level `k2 mail doctor` run re-taken daily while
    // (and ONLY while) the mail server is `running`, persisted through
    // the same S6 run machinery the route uses, so the direct-send gate
    // + Settings card always hold a fresh grade and a regression (new
    // blocklist hit, expiring cert, blocked :25) surfaces within a day
    // instead of at send time. `None` off Linux (mail unsupported);
    // one cheap SELECT per tick otherwise (K2_MAIL_DOCTOR_TICK_SECS
    // overrides the hourly sweep for tests).
    let _mail_doctor_nightly_handle = mail::doctor::spawn_nightly();

    // K2 Connect E2E (PRD `k2-connect-e2e-encryption.md` §4 Option A) —
    // when `K2_E2E` is on, stand up a SECOND listener that terminates TLS
    // itself for `<sub>.k2.dev` and splices the decrypted stream to the
    // cleartext HTTP listener above, so the relay carries only ciphertext.
    // MUST run BEFORE `maybe_autostart_tunnel` so the HTTPS port is
    // published when the connector renders frpc's `localPort`. As of 0.40.6+
    // E2E is ON by default, so this is the common path. Fully fault-isolated:
    // any failure is logged and swallowed so it can never take the daemon
    // down. First register the on-demand bring-up hook so a tunnel started
    // AFTER boot (e.g. once the user picks a subdomain) can stand the HTTPS
    // listener up on connect rather than erroring on a never-published port.
    // PRD connect-login-edge-only I1/I3: install the state the tunnel-
    // ingress listener dispatches with and register its ensure-hook BEFORE
    // the TLS listener / tunnel autostart can demand it. Bring it up
    // eagerly too (fault-isolated: a bind failure is logged; the TLS
    // splice and the connector re-try on demand and fail loud, never
    // falling back to the main listener).
    if !tunnel_listeners_up {
        bring_up_tunnel_listeners(&state, port).await;
    }

    // K2 Connect — re-launch the frpc tunnel on boot when the user opted
    // in (tunnel.json `auto_start: true`) AND the config is connectable.
    // Runs AFTER the readiness gate so frpc proxies a fully-booted daemon.
    // Detached + fully fault-isolated: it can never block or crash boot
    // (see `maybe_autostart_tunnel`).
    maybe_autostart_tunnel(port);

    // Skin front door — re-apply Caddy if the operator already persisted a
    // mode. Fault-isolated (missing caddy is a log, never a boot crash).
    // Hydra sidecar is independent (H2: Caddy apply is not Hydra start).
    let _ = tokio::task::spawn_blocking(move || {
        k2_core::skin_door::maybe_apply_on_boot(port);
        // front443: Caddy's routes now come from the Caddy this daemon runs.
        crate::front443::skin_settled();
    });
    let _ = tokio::task::spawn_blocking(skin_hydra::maybe_apply_on_boot);

    // Keep the process alive until shutdown; the accept loop runs as its
    // own task (spawned above). A Ctrl+C during the migration sweep was
    // buffered on `main_shutdown_rx`, so this returns promptly then too.
    let _ = main_shutdown_rx.recv().await;

    // Live docs (MI14): close every session and let go of docs.redb on a
    // normal stop too (a hand-off already did this in quiesce; a second
    // call is a no-op). Every change is durable before it was acked.
    // Every shutdown step is bounded (`daemon_stop::bounded_step`): one
    // stuck on the database or a child that never answers is logged and
    // left behind, and the daemon still quits.
    use crate::daemon_stop::{bounded_step, SHUTDOWN_STEP_LIMIT};
    // R1 slice 10: the k5 CLI's usage counts still in memory.
    if let Some(Err(e)) = bounded_step("cli usage flush", SHUTDOWN_STEP_LIMIT, crate::cli_usage::flush).await {
        log_debug!("[daemon] shutdown: the CLI usage counts were not written: {e}");
    }
    let _ = bounded_step("live docs release", SHUTDOWN_STEP_LIMIT, || crate::docs::release("daemon stop")).await;

    // 0.40.48: release the tunnel BEFORE exiting. frpc is our child; if we
    // exit without stopping it, it is orphaned and keeps the frps
    // subdomain registration alive — forwarding to THIS process's (dead,
    // ephemeral) port — until the NEXT boot's reap_stray_frpc(). During
    // that window remote clients are routed to nothing. A clean stop
    // closes frpc's control connection so frps reaps the registration
    // immediately and a restarting daemon (SIGTERM, `/cli/daemon/restart`,
    // self-update swap — all of which feed this same broadcast) can
    // re-register without colliding with a stale holder (PRD
    // 0.40.48-connection-resilience §13.4). `stop_tunnel` kills+waits the
    // child synchronously, so run it on the blocking pool; "not running"
    // is a normal outcome, logged and ignored.
    // Published-service pids are NOT in the frpc `pkill -f` pattern and
    // must not be reaped here (boot respawn honors desired=running).
    //
    // Runtime stage H: after a hand-off (or a failed one past quiesce) frpc
    // and Caddy belong to the successor / the next daemon, which adopts
    // them — never stop them here.
    // k2-ptyd S3 (§7.6): a stop ends the agents, a restart keeps them
    // running in ptyd for the next daemon. No-op when ptyd was never used.
    // After a hand-off, quiesce already detached them.
    if !k2_core::handoff_state::draining() {
        let _ = bounded_step("agent sessions (ptyd)", SHUTDOWN_STEP_LIMIT, crate::daemon_stop::on_shutdown).await;
    }
    if k2_core::handoff_state::draining() {
        log_debug!("[daemon] handed off: leaving frpc and Caddy to the successor");
        log_debug!("[daemon] async_main exiting");
        return;
    }
    match bounded_step("tunnel stop", SHUTDOWN_STEP_LIMIT, || k2_core::tunnel::stop_tunnel("daemon shutdown")).await {
        Some(Ok(())) => log_debug!("[daemon] tunnel released for shutdown"),
        Some(Err(e)) => log_debug!("[daemon] tunnel stop on shutdown: {e}"),
        None => {}
    }
    if bounded_step("skin Caddy stop", SHUTDOWN_STEP_LIMIT, k2_core::skin_door::stop_caddy).await.is_some() {
        log_debug!("[daemon] skin Caddy stopped for shutdown");
    }

    log_debug!("[daemon] async_main exiting");
}

/// The tunnel-ingress listener and the E2E TLS listener (with the routing
/// map persisted by the last refresh, so nested Apps route at once).
async fn bring_up_tunnel_listeners(state: &DaemonState, port: u16) {
    // 0.46.7: TCP_NODELAY on the tunnel sockets, with its off switch read
    // once here (before any tunnel socket exists) and logged.
    log_debug!("{}", tunnel_tls_listener::init_nodelay_switch());
    // front443: the box :443 socket (systemd's LISTEN_FDS, or the previous
    // daemon's on a hand-off) — taken before `drop_untaken` closes it.
    // No socket = no front; never fails boot.
    crate::front443::start().await;
    // 0.46.8 (PB-8): the box :80 socket, the same way.
    crate::front443::http80::start().await;
    // Before the TLS listener accepts: nested App hosts route from the
    // first connection (runtime stage H).
    // The gate's hooks first: the persisted map must not route a label that
    // was public before 0.46.7 until that label has its `public` row.
    let tunnel_cfg = k2_core::tunnel::config::load();
    crate::site_gate::start(tunnel_cfg.as_ref().ok().map(|c| c.subdomain.as_str()));
    if let Ok(cfg) = tunnel_cfg {
        if let Some(n) = k2_core::tunnel::subdomains::load_persisted(&cfg.subdomain) {
            log_debug!("[daemon/e2e] restored the persisted routing map ({n} nested target(s))");
        }
    }
    tunnel_ingress_listener::install_state(state.clone());
    tunnel_ingress_listener::register_ensure_hook();
    match tunnel_ingress_listener::ensure_port().await {
        Ok(p) => log_debug!("[daemon/tunnel-ingress] tunnel-ingress listener active on port {p}"),
        Err(e) => log_debug!(
            "[daemon/tunnel-ingress] listener did not start (tunnel traffic will be refused \
             until it can bind): {e}"
        ),
    }
    tunnel_tls_listener::register_ensure_hook();
    // The stored names list before the TLS listener and the zone renewer
    // read a name (the relay refresh comes later): a box that kept its names
    // in our other zone serves them from the first connection.
    k2_core::tunnel::names::ensure_loaded();
    // Multi-zone A3: zone certificates (idle unless the names switch is on).
    crate::tunnel_zone_renewer::start();
    if k2_core::airgap::enabled() {
        let host = k2_core::hosts::cert_broker_host();
        log_debug!("[daemon/e2e] air-gap is on (K2_AIRGAP=1) — skipping E2E TLS listener (no {host})");
    } else {
        let bring_up = async move {
            match tunnel_tls_listener::maybe_spawn(port).await {
                Ok(Some(https_port)) => {
                    log_debug!("[daemon/e2e] E2E HTTPS listener active on port {https_port}")
                }
                Ok(None) => { /* E2E off or no subdomain — the common case, no log noise */ }
                Err(e) => log_debug!(
                    "[daemon/e2e] E2E listener did not start (the tunnel start \
                     brings it up on demand and the auto-start retries; daemon unaffected): {e}"
                ),
            }
        };
        if crate::handoff::booted_from_handoff() {
            // The handed-over TLS socket must be taken before
            // `drop_untaken` closes it: wait (a valid cert starts at once).
            bring_up.await;
        } else {
            // 0.46.2: with no usable cert the broker call can take minutes
            // (`CERT_ISSUE_TIMEOUT`); boot does not wait for it. A tunnel
            // start meanwhile waits on the same serialized ensure.
            tokio::spawn(bring_up);
        }
    }
}

/// K2 Connect tunnel first-boot autostart: when the user opted in
/// (`~/.k2so/tunnel.json` `auto_start: true`) and the stored config is
/// connectable (token + server present), re-launch the `frpc` tunnel for
/// the saved subdomain so the daemon is reachable at `<sub>.k2.dev`
/// after a restart without the user reopening Settings.
///
/// Fault isolation contract — this MUST NOT block or crash boot:
///   * The actual work runs on a detached `tokio::spawn` task, so the
///     boot path returns immediately.
///   * The blocking `frpc` spawn runs inside `spawn_blocking` so it never
///     stalls a runtime worker.
///   * Every failure mode (load error, frpc-not-installed, spawn error,
///     join error) is logged at info/warn and swallowed — never panics.
///     A failed start is retried on a capped backoff (15 s … 5 m) until the
///     tunnel runs or the owner disables it ([`crate::tunnel_autostart`]).
///   * A missing / non-`auto_start` / non-connectable config is a silent
///     no-op (the common case).
fn maybe_autostart_tunnel(daemon_port: u16) {
    tokio::spawn(async move {
        // PRD tunnel-disable-unpair §2B — offline-release replay: a
        // Release that couldn't reach the control plane queued its
        // upstream revocation in the tombstone; retry it once per boot
        // (best-effort, logged; the portal force-release is the backstop).
        // Blocking HTTP → worker pool; failures never touch boot.
        tokio::task::spawn_blocking(|| {
            if k2_core::airgap::enabled() {
                log_debug!(
                    "[daemon/tunnel] air-gap is on (K2_AIRGAP=1) — skipping unpaired.json replay_pending"
                );
                return;
            }
            match k2_core::tunnel::unpair::replay_pending() {
                Ok(k2_core::tunnel::unpair::ReplayOutcome::Reported) => log_debug!(
                    "[daemon/tunnel] queued release revocation replayed upstream"
                ),
                Ok(k2_core::tunnel::unpair::ReplayOutcome::Dropped(why)) => log_debug!(
                    "[daemon/tunnel] queued release revocation DROPPED (never sent again): {why}"
                ),
                Ok(k2_core::tunnel::unpair::ReplayOutcome::Nothing) => { /* the common case */ }
                Err(e) => log_debug!(
                    "[daemon/tunnel] queued release revocation replay failed (will retry next boot): {e}"
                ),
            }
        });

        // 0.45.7 relay list: one refresh from k2.dev BEFORE the auto-start
        // (so frpc dials a current list — a device that only knew one
        // relay learns the others), then the daemon-owned loop (every
        // `refresh_s`, after relay switches and token changes). Runs with
        // or without a client; refresh_once skips air-gap, disabled,
        // released and unpaired configs itself. Blocking HTTP (≤10 s) →
        // worker pool; a failure keeps the old list and never touches boot.
        crate::tunnel_autostart::install_names_hooks(daemon_port);
        // GitHub #91: frps can list the proxy while nothing reaches the
        // public name; the probe fetches it and restarts frpc when silent.
        crate::tunnel_public_probe::spawn();
        match tokio::task::spawn_blocking(k2_core::tunnel::relay_list::start_daemon_refresher)
            .await
        {
            Ok(k2_core::tunnel::relay_list::RefreshOutcome::Failed(e)) => log_debug!(
                "[daemon/tunnel] relay list boot refresh failed (keeping the old list): {e}"
            ),
            Ok(_) => {}
            Err(e) => log_debug!("[daemon/tunnel] relay list boot refresh join error: {e}"),
        }

        // Cheap read of the opt-in flag off the boot path. A vault-held
        // token that can't be read yet (locked / unavailable right after
        // boot or a wake) is a soft failure (0.45.7): log once, re-read on
        // a backoff until it reads, and never clear or rewrite anything.
        let mut wait = std::time::Duration::from_secs(15);
        let mut logged_unreadable = false;
        let cfg = loop {
            let cfg = match k2_core::tunnel::config::load() {
                Ok(c) => c,
                Err(e) => {
                    log_debug!("[daemon/tunnel] auto-start: skipped (load tunnel.json failed: {e})");
                    return;
                }
            };
            if !cfg.auto_start || !cfg.enabled {
                break cfg;
            }
            let Some(e) = cfg.token_read_error.as_deref() else { break cfg };
            if !logged_unreadable {
                log_debug!(
                    "[daemon/tunnel] auto-start waiting: the tunnel token could not be read from \
                     the {PRODUCT_NAME} vault ({e}); retrying (the stored token is kept)"
                );
                logged_unreadable = true;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(std::time::Duration::from_secs(300));
        };
        if logged_unreadable {
            log_debug!("[daemon/tunnel] auto-start: the tunnel token reads from the {PRODUCT_NAME} vault again");
        }
        if !cfg.auto_start {
            return; // not opted in — the common case, no log noise
        }
        // PRD tunnel-disable-unpair §2A — the persisted PAUSE outranks the
        // auto-start opt-in. `start_tunnel` would refuse anyway (the gate
        // re-reads the flag at the spawn site); this early return just
        // logs the honest reason instead of a generic start error.
        if !cfg.enabled {
            log_debug!(
                "[daemon/tunnel] auto-start skipped: tunnel is disabled (persisted) — \
                 turn it on again with `{CLI_NAME} tunnel enable` or Settings → Network → Server handle"
            );
            return;
        }
        if !cfg.is_connectable() {
            log_debug!(
                "[daemon/tunnel] auto-start enabled but config not connectable (missing token/server) — skipping"
            );
            return;
        }

        log_debug!("[daemon/tunnel] auto-start: launching frpc tunnel on daemon port {daemon_port}");
        // frpc spawn blocks; `start_with_retry` isolates it on the blocking
        // pool so it can't stall a runtime worker. `start_tunnel(None, …)`
        // uses the saved subdomain from tunnel.json. 0.46.2: a failed start
        // (cert broker, network, frps) is retried on a capped backoff until
        // the tunnel runs or the owner disables it — before, "will retry"
        // was logged and nothing retried (rosita.k2.dev, 2026-10-19).
        crate::tunnel_autostart::start_with_retry(daemon_port).await;
    });
}

/// Re-claim `~/.k2so/heartbeat.port` if something else has stomped it.
///
/// As of Phase 4 H7 the daemon is the **sole** writer of this file:
/// it's written eagerly during `main()` startup (alongside
/// daemon.port/daemon.token). Before H7 the Tauri agent_hooks server
/// owned it, and this watchdog existed to fill the gap when Tauri
/// wasn't running.
///
/// Post-H7 the watchdog is a pure safety net — its job is to restore
/// the file if an external process deletes it (disk cleanup, a stale
/// Tauri build that didn't get the H7 patch, user `rm`). Every
/// `INTERVAL_SECS` seconds it:
///
/// 1. Reads `heartbeat.port`. Missing? → re-write own port + token.
/// 2. Parses the port, tries a TCP connect to 127.0.0.1:<that_port>.
///    - Connect succeeds → a server holds the port (should be us;
///      if something else took it, we can't take back without
///      restarting). Leave alone.
///    - Connect fails → stale file, we've lost the bind for some
///      reason. Re-claim.
///
/// The 2-second startup delay avoids redundant writes with the eager
/// startup write path — we've already staked our claim before any
/// other process could.
async fn run_heartbeat_port_watchdog(
    k2_dir: PathBuf,
    own_port: u16,
    own_token: String,
) {
    use tokio::net::TcpStream as TokioTcpStream;
    use tokio::time::{sleep, timeout, Duration};

    // Startup delay lets Tauri's own port-write land first if both
    // came up at roughly the same moment — avoids a write race where
    // the daemon's first-pass write beats Tauri's by milliseconds.
    sleep(Duration::from_secs(2)).await;

    const INTERVAL_SECS: u64 = 30;
    const CONNECT_TIMEOUT_MS: u64 = 500;
    let port_path = k2_dir.join("heartbeat.port");
    let token_path = k2_dir.join("heartbeat.token");

    loop {
        let claim = match fs::read_to_string(&port_path) {
            Ok(contents) => match contents.trim().parse::<u16>() {
                Ok(current) => {
                    // Is someone actually listening there?
                    let conn = timeout(
                        Duration::from_millis(CONNECT_TIMEOUT_MS),
                        TokioTcpStream::connect(("127.0.0.1", current)),
                    )
                    .await;
                    match conn {
                        Ok(Ok(_)) => false, // live server holds the port
                        _ => true,          // stale
                    }
                }
                Err(_) => true, // malformed — claim
            },
            Err(_) => true, // missing — claim
        };

        if claim {
            if let Err(e) = write_restricted(&port_path, own_port.to_string().as_bytes()) {
                log_debug!("[daemon/watchdog] write heartbeat.port: {e}");
            } else {
                log_debug!(
                    "[daemon/watchdog] claimed heartbeat.port -> {} (previous writer was gone)",
                    own_port
                );
            }
            if let Err(e) = write_restricted(&token_path, own_token.as_bytes()) {
                log_debug!("[daemon/watchdog] write heartbeat.token: {e}");
            }
        }

        sleep(Duration::from_secs(INTERVAL_SECS)).await;
    }
}


/// Boot-time sweep that runs the 0.37.0 workspace–agent unification
/// migration once per registered workspace. Idempotent — workspaces
/// that already carry the sentinel `.k2so/.unification-0.37.0-done`
/// no-op in milliseconds. The migration archives originals to
/// `.k2so/migration/legacy/` before mutating anything, so worst-case
/// recovery is a manual restore from there.
///
/// Failures are logged and skipped — a single bad workspace must not
/// keep the daemon from booting and serving healthy ones.
fn run_workspace_unification_sweep() {
    use k2_core::migrations::unification_0_37_0 as unification;

    let Some(plan) = sweep_plan(SWEEP_UNIFICATION, "1".into(), "daemon/unification") else { return };
    let projects = &plan.owed;
    if projects.is_empty() {
        return;
    }

    let total = projects.len();
    let mut swept: Vec<String> = Vec::new();
    let mut migrated = 0usize;
    let mut already_done = 0usize;
    let mut errors = 0usize;
    for project in projects {
        if !std::path::Path::new(&project.path).exists() {
            // Workspace path no longer on disk (deleted folder, ejected
            // drive). Don't fail the sweep on this; it is owed next boot.
            continue;
        }
        note_sweep_pass();
        match unification::run_unification(&project.path, &project.agent_mode) {
            Ok(outcome) if outcome.already_done => {
                already_done += 1;
                swept.push(project.path.clone());
            }
            Ok(outcome) => {
                migrated += 1;
                swept.push(project.path.clone());
                log_debug!(
                    "[daemon/unification] migrated {} ({}): primary={:?} templates={} archived={} merged={} conflicts={}",
                    project.name,
                    project.path,
                    outcome.primary_migrated,
                    outcome.templates_migrated.len(),
                    outcome.legacy_archived.len(),
                    outcome.work_items_merged,
                    outcome.conflicts.len(),
                );
            }
            Err(e) => {
                errors += 1;
                log_debug!(
                    "[daemon/unification] FAILED for {} ({}): {e}",
                    project.name,
                    project.path,
                );
            }
        }
    }
    log_debug!(
        "[daemon/unification] swept {total} workspace(s): migrated={migrated} already_done={already_done} errors={errors}",
    );

    // (Pre-0.39.0d: `rewrite_legacy_heartbeat_wakeup_paths()` ran
    // here to rewrite pre-0.37.0 `wakeup_path` rows in
    // `workspace_heartbeats` to the post-unification layout. Removed
    // in 0.39.0d now that the 0.37.0+ version floor is established —
    // any workspace upgrading from pre-0.37.0 must first pass
    // through a 0.37.x build to pick up this one-time migration.)

    // Migrate heartbeat WAKEUP.md files written to the wrong
    // location. Between the unification migration shipping (which
    // moves heartbeats to .k2so/heartbeats/) and the heartbeat
    // write-path fix landing, K2's heartbeat scaffolding code
    // wrote new WAKEUP.md files to .k2so/agent/heartbeats/<sched>/
    // (because agent_dir's layout-aware probe correctly resolved
    // to .k2so/agent/ post-migration, but the heartbeat code was
    // still constructing path = agent_dir + "heartbeats" instead
    // of the workspace-level .k2so/heartbeats/). DB rows correctly
    // point at .k2so/heartbeats/, so any file at the agent-relative
    // path is "orphaned" — the runtime can't find it on a fire.
    // Sweep moves them into place once at boot.
    migrate_orphaned_agent_heartbeats(projects);
    plan.done(&swept);

    // (Pre-0.39.0d: `archive_legacy_unification_dirs()` ran here to
    // sweep pre-0.37.0 `.k2so/agents/` + `.k2so/agent/heartbeats/`
    // dirs into `.k2so/.archive/0.37.0-unification/`. Removed in
    // 0.39.0d now that the 0.37.0+ version floor is established —
    // workspaces still on the legacy layout must first upgrade
    // through a 0.37.x build to pick up the one-time migration.)

    // 0.37.5: re-key any legacy `<pid>:<agent>` v2_session_map
    // entries to bare `<pid>` so post-upgrade lookups under the new
    // canonical shape land. Defensive — no-op on cold boot since
    // the map starts empty; meaningful when the daemon binary is
    // upgraded without a restart and old in-memory entries linger.
    // MUST run before any later canonical-key lookup so post-upgrade
    // lookups under the new canonical shape land.
    crate::v2_session_map::migrate_legacy_keys_to_bare_pid();

    // Need-clock Active: this is a no-op (does not spawn the bot-mode
    // fleet). Canonical chats stay dead until a need (activate, msg,
    // heartbeat fire, /cli/mode, explicit ensure-canonical).
    crate::canonical_session::boot_sweep_ensure_canonical_sessions();
}

/// 0.39.0 sidebar polish — daemon-side runner for
/// `auto_pin_existing_agents_0_39_0`.
///
/// Pre-0.39.0 the sidebar auto-promoted every agent-mode workspace
/// into a dedicated "Agents & Pinned" section above the user's
/// manually-pinned workspaces. 0.39.0 retired that auto-promotion —
/// agent-mode workspaces now flow through the same Pinned / focus
/// group / ungrouped sections as any other workspace.
///
/// Without this migration, users upgrading from <0.39.0 would see
/// every workspace that previously appeared in the Agents section
/// vanish from the top of their nav on first 0.39.0 launch. The
/// workspaces themselves are unchanged — they just move from the
/// auto-promoted section to wherever the user's focus group / pinned
/// state placed them. To avoid the surprise, this one-shot migration
/// flips `pinned = 1` for any workspace currently in an agent mode
/// (agent / custom / manager / coordinator / pod) that isn't already
/// pinned. Existing pins are untouched; users can unpin via the
/// existing UI affordance if they don't want agent-mode workspaces
/// in their Pinned section.
///
/// Future workspaces switched into agent mode (post-migration) do
/// NOT auto-pin — they flow through the normal sections like any
/// other workspace. The auto-promote behavior is permanently gone;
/// this migration is just the one-shot bridge.
///
/// Errors are swallowed (logged via `log_debug!`) — a SQL failure
/// here must not stop the daemon from booting.
fn run_auto_pin_existing_agents_migration() {
    use k2_core::migrations::auto_pin_existing_agents_0_39_0 as mig;

    let db_arc = k2_core::db::shared();
    let conn = db_arc.lock();

    if k2_core::db::has_code_migration_applied(&conn, mig::MIGRATION_ID) {
        return;
    }

    let outcome = match mig::run(&conn) {
        Ok(o) => o,
        Err(e) => {
            log_debug!(
                "[daemon/migrations] auto_pin_existing_agents_0_39_0 failed: {e}; will retry on next boot"
            );
            return;
        }
    };

    k2_core::db::mark_code_migration_applied(
        &conn,
        mig::MIGRATION_ID,
        Some(&format!("pinned {} agent-mode workspaces", outcome.pinned_count)),
    );
    log_debug!(
        "[daemon/migrations] auto_pin_existing_agents_0_39_0: pinned {} agent-mode workspaces; future boots will skip",
        outcome.pinned_count
    );
}

/// 0.39.1 corrective — daemon-side runner for
/// `correct_auto_pin_filter_0_39_1`.
///
/// 0.39.0 shipped with [`auto_pin_existing_agents_0_39_0`] using an
/// over-broad filter that pinned `manager` / `coordinator` / `pod`
/// workspaces in addition to the correct `agent` + `custom`. The
/// pre-0.39.0 sidebar only auto-promoted `agent` + `custom` — the
/// manager family never appeared in the auto-promoted Agents section.
/// This corrective migration unpins the over-pinned manager-family
/// workspaces for users who already ran the buggy 0.39.0 version.
///
/// Gated by its own `code_migrations` ID; one-shot per DB. No-op for
/// fresh 0.39.1 installs where the 0.39.0 migration's corrected
/// filter pinned only agent + custom from the start.
///
/// Errors swallowed (logged via `log_debug!`) — boot must not fail.
fn run_correct_auto_pin_filter_migration() {
    use k2_core::migrations::correct_auto_pin_filter_0_39_1 as mig;

    let db_arc = k2_core::db::shared();
    let conn = db_arc.lock();

    if k2_core::db::has_code_migration_applied(&conn, mig::MIGRATION_ID) {
        return;
    }

    let outcome = match mig::run(&conn) {
        Ok(o) => o,
        Err(e) => {
            log_debug!(
                "[daemon/migrations] correct_auto_pin_filter_0_39_1 failed: {e}; will retry on next boot"
            );
            return;
        }
    };

    k2_core::db::mark_code_migration_applied(
        &conn,
        mig::MIGRATION_ID,
        Some(&format!(
            "unpinned {} over-pinned manager-family workspaces",
            outcome.unpinned_count
        )),
    );
    log_debug!(
        "[daemon/migrations] correct_auto_pin_filter_0_39_1: unpinned {} workspaces",
        outcome.unpinned_count
    );
}

/// Canonical-agents feature — daemon-side runner for
/// `enable_fanout_for_enabled_agents_v1`.
///
/// **Neutered.** `mig::run` is now a no-op (see its module docs): harness
/// fan-out is never applied retroactively in bulk. This runner still
/// records the `code_migrations` sentinel so the (now empty) migration
/// won't be reconsidered on every boot, but it writes no markers. The
/// DB rows are still snapshotted only to keep the call shape identical;
/// the no-op `run` ignores them.
fn run_enable_fanout_for_enabled_agents_migration() {
    use k2_core::migrations::enable_fanout_for_enabled_agents_v1 as mig;

    let needs_run = {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        !k2_core::db::has_code_migration_applied(&conn, mig::MIGRATION_ID)
    };
    if !needs_run {
        return;
    }

    // Snapshot (path, agent_mode) rows; drop the lock before touching
    // the filesystem markers.
    let rows: Vec<(String, String)> = {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        k2_core::db::schema::Project::list(&conn)
            .map(|rows| rows.into_iter().map(|p| (p.path, p.agent_mode)).collect())
            .unwrap_or_default()
    };

    let outcome = mig::run(
        rows.iter()
            .map(|(p, m)| (p.as_str(), m.as_str())),
    );

    {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        k2_core::db::mark_code_migration_applied(
            &conn,
            mig::MIGRATION_ID,
            Some("neutered no-op: harness fan-out is never applied retroactively in bulk"),
        );
    }
    log_debug!(
        "[daemon/migrations] enable_fanout_for_enabled_agents_v1: neutered (applied {} — always 0); sentinel recorded, future boots will skip",
        outcome.enabled_count
    );
}

/// 0.46.16 — daemon-side runner for migration 0319's second half,
/// [`k2_core::migrations::agents_hire_restore_0319`]: "Let this agent hire
/// agents" back on for the workspaces from before 0299 that a person
/// hasn't set since. The Access Audit (where a person's
/// `agent-access-set … agents_hire=` lines live) is read first, without
/// the DB lock; an unreadable audit leaves everything undecided for the
/// next boot rather than guessing. Each workspace turned on gets its own
/// Access Audit line. Gated by `code_migrations`: once per DB.
pub(crate) fn run_agents_hire_restore_migration() {
    use k2_core::migrations::agents_hire_restore_0319 as mig;

    let needs_run = {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        !k2_core::db::has_code_migration_applied(&conn, mig::MIGRATION_ID)
    };
    if !needs_run {
        return;
    }
    let lines = match k2_core::auth_audit::read_all() {
        Ok(l) => l,
        Err(e) => {
            log_debug!("[daemon/migrations] {}: the Access Audit can't be read ({e}); will retry on next boot", mig::MIGRATION_ID);
            return;
        }
    };
    let explicit = mig::explicit_hire_sets(&lines);
    let outcome = {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        match mig::run(&conn, &explicit) {
            Ok(o) => {
                k2_core::db::mark_code_migration_applied(
                    &conn,
                    mig::MIGRATION_ID,
                    Some(&format!("restored {}, kept off {}, unchanged {}", o.restored.len(), o.kept_off.len(), o.unchanged)),
                );
                o
            }
            Err(e) => {
                log_debug!("[daemon/migrations] {} failed: {e}; will retry on next boot", mig::MIGRATION_ID);
                return;
            }
        }
    };
    for (_, address) in &outcome.restored {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            mig::AUDIT_EVENT,
            "k2",
            format!("{address} agents_hire=true (had it before 0.46.12)"),
            "boot",
            "-",
            "daemon",
        ));
    }
    log_debug!(
        "[daemon/migrations] {}: hiring back on for {} workspace(s), {} left off (a person set it), {} unchanged; future boots will skip",
        mig::MIGRATION_ID,
        outcome.restored.len(),
        outcome.kept_off.len(),
        outcome.unchanged
    );
}

/// GH#25 (0.39.44) — daemon-side runner for the legacy-slug migration
/// ([`k2_core::clone::migrate_legacy_slug_dirs`]).
///
/// Before 0.39.44, `claude_project_hash` preserved `_` and mid-component
/// `.` and didn't canonicalize symlinks, so a Clone-to unpack on an
/// affected workspace path wrote sessions into the WRONG slug dir — one the
/// corrected encoder (and Claude itself) never reads. This moves/merges
/// those stale dirs into the correct new-encoder slug dir. Non-fatal,
/// idempotent, cheap on clean installs (per-project `is_dir()` check on the
/// legacy slug, only for paths whose two encodings diverge). Runs every
/// boot, immediately BEFORE the #23 embedded-cwd repair so migrated files
/// are also cwd-rewritten in the same boot.
/// 0.40.4 cutover — rename every registered workspace's legacy `.k2so/`
/// dot-dir to `.k2/` and re-point the harness fan-out symlinks that
/// targeted it (see [`k2_core::workspace::dot_dir_migration`]). Idempotent:
/// a workspace that already has `.k2/` is skipped untouched, so this is
/// safe to run every boot and also converts any `.k2so/` workspace a user
/// clones/adds after this release.
fn run_migrate_k2so_dot_dirs() {
    let Some(plan) = sweep_plan(SWEEP_DOT_DIR, "1".into(), "daemon/dotdir") else { return };
    let project_paths: Vec<String> = plan.owed.iter().map(|p| p.path.clone()).collect();
    let mut swept: Vec<String> = Vec::new();

    let mut renamed = 0usize;
    let mut symlinks = 0usize;
    for path in &project_paths {
        let root = std::path::Path::new(path);
        // Skip the daemon's RELATIVE pseudo-projects (`_broadcast`,
        // `_orphan`) — they're not real on-disk workspaces, and resolving a
        // relative path against the daemon's cwd could touch an unrelated dir.
        if !root.is_absolute() || !root.exists() {
            continue;
        }
        note_sweep_pass();
        let outcome =
            k2_core::workspace::dot_dir_migration::migrate_workspace_dot_dir(root);
        // A `.k2so` + `.k2` conflict is left for the owner; it is owed again.
        let conflict = outcome.skipped.as_deref().is_some_and(|r| r.starts_with("both"));
        if outcome.renamed {
            renamed += 1;
            symlinks += outcome.symlinks_repointed;
            log_debug!(
                "[daemon/dotdir] {} : .k2so -> .k2 ({} symlink(s) re-pointed)",
                path,
                outcome.symlinks_repointed,
            );
        } else if let Some(reason) = outcome.skipped {
            // Only the conflict case is worth a warning; "no legacy" is the
            // common already-migrated path and stays quiet.
            if reason.starts_with("both") {
                log_debug!("[daemon/dotdir] WARN: {} : {}", path, reason);
            }
        }
        if !conflict {
            swept.push(path.clone());
        }
        // Tempfile hygiene (reap atomic-write tempfiles a hard kill left
        // under `.k2/`) still runs for every workspace every boot, after
        // ready: `after_ready_workspace_pass`.
    }
    plan.done(&swept);
    if renamed > 0 {
        log_debug!(
            "[daemon/dotdir] 0.40.4 cutover: renamed {renamed} workspace(s) \
             .k2so -> .k2 ({symlinks} symlink(s) re-pointed)"
        );
    }
}

fn run_migrate_legacy_slug_dirs() {
    let home = match k2_core::paths::home_dir() {
        Some(h) => h,
        None => {
            log_debug!("[daemon/gh25] WARN: no home dir — skipping legacy-slug migration");
            return;
        }
    };

    let Some(plan) = sweep_plan(SWEEP_LEGACY_SLUG, "1".into(), "daemon/gh25") else { return };
    // Real workspaces only: the audit sentinels (`_orphan`, `_broadcast`) have
    // a bare token for a path.
    let project_paths: Vec<String> =
        plan.owed.iter().map(|p| p.path.clone()).filter(|p| std::path::Path::new(p).is_absolute()).collect();
    if project_paths.is_empty() {
        return;
    }
    project_paths.iter().for_each(|_| note_sweep_pass());

    let report = k2_core::clone::migrate_legacy_slug_dirs(&home, &project_paths);
    plan.done(&project_paths);
    if report.migrated.is_empty() {
        return;
    }
    log_debug!(
        "[daemon/gh25] migrated {} workspace(s) ({} session file(s)) from legacy slug dirs",
        report.migrated.len(),
        report.total_files_moved(),
    );
    for m in &report.migrated {
        log_debug!(
            "[daemon/gh25]   {} : {} file(s) moved ({} -> {})",
            m.project_path,
            m.files_moved,
            m.legacy_slug,
            m.new_slug,
        );
    }
}

/// GH#23 (0.39.40) — daemon-side runner for the Clone-to embedded-path
/// self-heal ([`k2_core::clone::repair_cloned_session_paths`]).
///
/// Workspaces migrated via Clone-to on 0.39.38/0.39.39 got their session
/// `.jsonl` files into the right recomputed slug dir but kept every
/// embedded `cwd` pointing at the SOURCE machine's absolute path. Claude
/// `/resume` filters sessions by matching that embedded `cwd` against the
/// process cwd, so the picker came up empty on the destination. This
/// derives the stale source path PER-MACHINE from each slug dir's own
/// embedded cwd and rewrites it to the registered project path (the
/// authoritative dest on THIS machine).
///
/// NOT code_migrations-gated: it's a cheap, idempotent reconciliation —
/// the mismatch check reads only the first line per slug dir and
/// short-circuits when the embedded cwd already matches, so a clean boot
/// does no work. Running every boot also self-corrects any workspace
/// cloned on an affected build that lands here later. Non-fatal: a parse/
/// read error on one file skips it; nothing here can abort boot.
fn run_repair_cloned_session_paths() {
    let home = match k2_core::paths::home_dir() {
        Some(h) => h,
        None => {
            log_debug!("[daemon/gh23] WARN: no home dir — skipping clone session-path repair");
            return;
        }
    };

    let Some(plan) = sweep_plan(SWEEP_CLONE_PATHS, "1".into(), "daemon/gh23") else { return };
    let project_paths: Vec<String> =
        plan.owed.iter().map(|p| p.path.clone()).filter(|p| std::path::Path::new(p).is_absolute()).collect();
    if project_paths.is_empty() {
        return;
    }
    project_paths.iter().for_each(|_| note_sweep_pass());

    let report = k2_core::clone::repair_cloned_session_paths(&home, &project_paths);
    plan.done(&project_paths);
    if report.repaired.is_empty() {
        return;
    }
    log_debug!(
        "[daemon/gh23] repaired {} workspace(s) ({} session file(s)) with stale Clone-to embedded cwd",
        report.repaired.len(),
        report.total_files_rewritten(),
    );
    for r in &report.repaired {
        log_debug!(
            "[daemon/gh23]   {} : {} file(s) rewritten ({} -> {})",
            r.project_path,
            r.files_rewritten,
            r.stale_source_path,
            r.project_path,
        );
    }
}

/// Boot sweep for pending Thread imports (`overlay::transfer::settle_all_pending`).
fn run_settle_imported_threads() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    match k2_core::overlay::transfer::settle_all_pending(&conn) {
        Ok(done) if done.is_empty() => {}
        Ok(done) => log_debug!("[daemon/clone-threads] settled {} pending imported Thread(s)", done.len()),
        Err(e) => log_debug!("[daemon/clone-threads] WARN: settle pending imports: {e}"),
    }
    drop(conn);
    // Leave-blank cards kept for clones that have a Thread of their own by
    // now (pinned without a pending import, e.g. "Bring the Thread" off).
    let posted = crate::clone_vault::sweep_deferred_cards();
    if posted > 0 {
        log_debug!("[daemon/clone-vault] posted {posted} deferred leave-blank card(s)");
    }
}

/// 0.39.0 K2 Connect prep — daemon-side runner for the
/// `legacy_agent_types_v1` AGENT.md frontmatter rewrite.
///
/// Pre-0.34 (pod vocabulary era) workspaces store agent type strings
/// as `type: pod-member` / `type: pod-leader` / `pod_leader: true`.
/// This migration walks every registered project's `.k2so/agents/<n>/`
/// dirs and rewrites those tokens to the post-0.34 vocabulary
/// (`agent-template` / `manager`). Gated by the `code_migrations`
/// table so it's a one-shot pass per local DB.
///
/// Previously lived in `src-tauri/src/lib.rs::setup` and ran only
/// when the Tauri app launched. Moving it daemon-side closes the
/// K2 Connect gap: a remote daemon serving headless workspaces now
/// rewrites legacy frontmatter on its own first boot, so type-aware
/// surfaces don't render stale labels until someone happens to
/// launch K2SO.app.
///
/// Errors are swallowed (logged via `log_debug!`) — a single bad
/// workspace must not stop the daemon from booting.
fn run_legacy_agent_types_v1_migration() {
    use k2_core::migrations::legacy_agent_types_v1 as mig;

    // DB gating: only run when the marker hasn't landed yet.
    let needs_run = {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        !k2_core::db::has_code_migration_applied(&conn, mig::MIGRATION_ID)
    };
    if !needs_run {
        return;
    }

    // Snapshot project paths (drops the lock before we start touching
    // the filesystem — the per-file rewrites can be slow if a
    // workspace has hundreds of agent dirs).
    let project_paths: Vec<String> = {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        k2_core::db::schema::Project::list(&conn)
            .map(|rows| rows.into_iter().map(|p| p.path).collect())
            .unwrap_or_default()
    };

    let outcome = mig::run(project_paths.iter().map(std::path::PathBuf::from));

    // Mark applied unconditionally — matches the pre-move Tauri
    // behavior. A partial failure mid-sweep means the per-file write
    // errors got logged at debug level and we move on. Bumping the
    // migration ID is the escape hatch for "force a re-run."
    {
        let db_arc = k2_core::db::shared();
        let conn = db_arc.lock();
        k2_core::db::mark_code_migration_applied(
            &conn,
            mig::MIGRATION_ID,
            Some(&format!("rewrote {} AGENT.md files", outcome.rewritten_count)),
        );
    }
    log_debug!(
        "[daemon/migrations] legacy_agent_types_v1: rewrote {} AGENT.md files; future boots will skip this scan",
        outcome.rewritten_count
    );
}

/// Phase 2 Unit 7b — daemon-side replacement for the per-workspace
/// migration loop that previously lived in `src-tauri/src/lib.rs::setup`.
/// Walks every registered project and runs:
///
///   1. `migrate_filenames_to_uppercase`  — agent.md → AGENT.md, etc.
///   2. `detect_interrupted_regen`        — surface stale .regen-in-flight markers.
///   3. `harvest_per_agent_claude_md_files` — archive pre-0.32.7 per-agent CLAUDE.md.
///   4. `migrate_or_scaffold_lead_heartbeat` — manager workspaces get a triage row.
///   5. `ensure_workspace_wakeups`        — scaffold missing wakeup files.
///   6. `promote_legacy_heartbeat`        — single-slot → multi-heartbeat table.
///   7. `repair_mismigrated_heartbeats`   — fix wakeup_path pointing at wrong agent.
///   8. `archive_orphan_top_tier_agents`  — sweep orphan agent dirs.
///   9. `ensure_all_skills_up_to_date`    — universal SKILL.md refresh.
///  10. `migrate_work_to_inbox`           — 0.39.0f Phase 2.1b: relocate
///      `.k2so/work/{inbox,active,done}/*.md` → `.k2so/inbox/{,active,done}/*.md`
///      then send `.k2so/work/` to the macOS Recycle Bin. Marker-gated so
///      re-running is a no-op.
///  11. `consolidate_skills_v1`           — 0.39.0g Phase 2.5b: collapse
///      `.k2so/agents/<x>/` + `.k2so/agent-templates/<x>/` + bare-md
///      `.k2so/skills/<x>.md` into a single home at
///      `.k2so/skills/<x>/SKILL.md`. Collision priority: instance >
///      template > layer; template suffix `-template01..N` on conflict.
///      Renames legacy AGENT.md → SKILL.md, migrates per-skill heartbeats
///      to the workspace-level `.k2so/heartbeats/` with skill-name prefix,
///      sends both source roots to the macOS Recycle Bin. Marker-gated.
///      Runs AFTER work→inbox so this boot still sees the legacy skill
///      layout in the sweeps above (they exit early if missing anyway,
///      but the ordering keeps the per-boot semantics predictable).
///
/// Every helper is idempotent and gated on its own sentinel / row check;
/// the sweep is cheap on a clean boot (no work to do) and resilient if a
/// single workspace explodes — a failure on one path doesn't stop the
/// daemon from booting and serving the rest.
fn run_workspace_legacy_migrations_sweep() {
    // Phase 2.5d: agents::workspace.rs was split into four canonical
    // homes. Pull in the migration helpers + the skill_regen entry
    // point under short aliases that mirror the pre-split call sites
    // below. (Renamed from skill_writer in 0.39.0.)
    use k2_core::workspace::migrations as workspace;
    // The template upgrade and the charter check follow K2's own version, so
    // a K2 update sweeps every workspace again.
    let version = format!("1+{}", env!("CARGO_PKG_VERSION"));
    let Some(plan) = sweep_plan(SWEEP_WORKSPACE_LEGACY, version, "daemon/migrations") else { return };
    let projects = &plan.owed;
    if projects.is_empty() {
        return;
    }
    let total = projects.len();
    let mut swept: Vec<String> = Vec::new();
    let mut work_to_inbox_runs = 0usize;
    let mut skills_consolidation_runs = 0usize;
    for project in projects {
        // Skip the audit-bucket sentinel rows seeded by
        // `db::seed_audit_sentinels`. Their "path" is a bare token,
        // not a real filesystem path; the migration helpers would
        // happily scaffold `<cwd>/_orphan/.k2so/...` and the file
        // watcher would loop.
        if project.id == "_orphan" || project.id == "_broadcast" {
            continue;
        }
        let project_path = std::path::Path::new(&project.path);
        if !project_path.exists() {
            continue;
        }
        note_sweep_pass();
        swept.push(project.path.clone());

        workspace::migrate_filenames_to_uppercase(&project.path);
        workspace::detect_interrupted_regen(&project.path);
        // 0.39.x: self-heal the pre-0.39.x `create()` bug that scaffolded
        // brand-new agents into the legacy `.k2so/agents/<name>/` folder
        // instead of canonical `.k2so/agent/`. Idempotent — no-op once
        // canonical AGENT.md exists. Runs before the heartbeat/skill
        // steps below so they resolve the canonical agent dir.
        if k2_core::workspace::agent::repoint_stray_legacy_agent(&project.path) {
            log_debug!(
                "[daemon/migrations] repoint_stray_legacy_agent({}): moved legacy .k2so/agents/<name>/ → canonical .k2so/agent/",
                project.path,
            );
        }
        // Authored persona AGENT.md → ROLE.md. After repoint so a just-moved
        // stray AGENT.md is renamed in the same boot. Never touches cwd leftover.
        if k2_core::workspace::agent::heal_persona_role_md(&project.path) {
            log_debug!(
                "[daemon/migrations] heal_persona_role_md({}): .k2/agent/AGENT.md → ROLE.md",
                project.path,
            );
        }
        workspace::harvest_per_agent_claude_md_files(&project.path);
        workspace::migrate_or_scaffold_lead_heartbeat(&project.path);
        workspace::ensure_workspace_wakeups(&project.path);
        workspace::promote_legacy_heartbeat(&project.path);
        workspace::repair_mismigrated_heartbeats(&project.path);
        let _ = workspace::archive_orphan_top_tier_agents(&project.path);
        // prd-agent-templates-v1 §4 (T5): a built-in template newer than the
        // agent's lock upgrades with K2 (files the agent never touched are
        // replaced; changed ones get `.proposed`); every template's stacked
        // packs follow the same checksum rule (AT10). Library templates
        // upgrade only on request.
        match k2_core::hire::template::upgrade_at_start(&project.path) {
            Ok(Some(r)) if r.changed || r.from != r.to => log_debug!(
                "[daemon/migrations] agent template {} {}→{} on {} (changed={})",
                r.id,
                r.from,
                r.to,
                project.path,
                r.changed
            ),
            Ok(_) => {}
            Err(e) => log_debug!("[daemon/migrations] agent template upgrade on {}: {}", project.path, e),
        }
        // `ensure_all_skills_up_to_date` runs after ready, for every
        // workspace: `after_ready_workspace_pass`.
        // GH #40: say so loudly when the regen above could not leave the
        // agent a readable charter (foreign dangling link, write failure).
        for p in k2_core::workspace::onboarding::root_charter_problems(&project.path) {
            log_debug!(
                "[charter-health] {}: {} {}{}",
                project.path,
                p.file,
                p.problem,
                p.target.map(|t| format!(" → {t}")).unwrap_or_default(),
            );
        }

        // 0.39.0f Phase 2.1b: relocate .k2so/work → .k2so/inbox. Marker
        // file (`.k2so/.work-to-inbox-migration-v1-done`) gates re-runs;
        // first-boot per upgraded workspace is the only path that does
        // real work. Per-file errors are logged but don't halt the sweep
        // — the report's `errors` vec carries them for debugging.
        let report = k2_core::inbox::migrate_work_to_inbox(project_path);
        if !report.already_migrated {
            work_to_inbox_runs += 1;
            log_debug!(
                "[daemon/migrations] migrate_work_to_inbox({}): top={} active={} done={} trashed_root={} errors={}",
                project.path,
                report.moved_top_level,
                report.moved_active,
                report.moved_done,
                report.trashed_work_root,
                report.errors.len(),
            );
            for err in &report.errors {
                log_debug!("[daemon/migrations]   work→inbox err: {err}");
            }
        }

        // 0.39.0g Phase 2.5b: collapse the three legacy skill folders
        // into `.k2so/skills/<x>/SKILL.md`. Marker-gated; first boot
        // per workspace is the only path that does real work. Per-step
        // errors are logged but never abort the sweep.
        let skill_outcome = k2_core::skills::consolidation::consolidate_skills_v1(
            project_path,
        );
        if !skill_outcome.already_migrated {
            skills_consolidation_runs += 1;
            log_debug!(
                "[daemon/migrations] consolidate_skills_v1({}): bare={} inst={} tmpl={} suffixed={} agent_md_renamed={} agent_md_discarded={} hb={} trashed_agents={} trashed_templates={} errors={}",
                project.path,
                skill_outcome.bare_md_normalized,
                skill_outcome.instances_moved,
                skill_outcome.templates_moved,
                skill_outcome.templates_suffixed,
                skill_outcome.agent_md_renamed,
                skill_outcome.agent_md_discarded,
                skill_outcome.heartbeats_migrated,
                skill_outcome.trashed_agents,
                skill_outcome.trashed_agent_templates,
                skill_outcome.errors.len(),
            );
            for err in &skill_outcome.errors {
                log_debug!("[daemon/migrations]   skills-consolidation err: {err}");
            }
        }
    }
    plan.done(&swept);
    log_debug!(
        "[daemon/migrations] swept {total} workspace(s) for legacy heartbeat + SKILL migrations; work→inbox ran on {work_to_inbox_runs}; skills-consolidation ran on {skills_consolidation_runs}"
    );
}

// ── Boot sweep marks (speed pass P7) ────────────────────────────────

const SWEEP_UNIFICATION: &str = "unification";
const SWEEP_DOT_DIR: &str = "k2so-dot-dir";
const SWEEP_LEGACY_SLUG: &str = "legacy-slug-dirs";
const SWEEP_CLONE_PATHS: &str = "clone-session-paths";
const SWEEP_WORKSPACE_LEGACY: &str = "workspace-legacy";

/// A boot sweep's work for this boot: the registered workspaces it has not
/// covered at its version ([`k2_core::boot_sweeps`]).
struct SweepPlan {
    sweep: &'static str,
    version: String,
    registered: Vec<String>,
    owed: Vec<k2_core::db::schema::Project>,
}

impl SweepPlan {
    /// Record the paths this boot covered.
    fn done(&self, swept: &[String]) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = k2_core::boot_sweeps::record(&conn, self.sweep, &self.version, swept, &self.registered) {
            log_debug!("[daemon/boot-sweep] WARN: {}: recording what was swept: {e}", self.sweep);
        }
    }
}

fn sweep_plan(sweep: &'static str, version: String, tag: &str) -> Option<SweepPlan> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let projects = match k2_core::db::schema::Project::list(&conn) {
        Ok(rows) => rows,
        Err(e) => {
            log_debug!("[{tag}] WARN: list projects: {e}");
            return None;
        }
    };
    let registered: Vec<String> = projects.iter().map(|p| p.path.clone()).collect();
    let owed: std::collections::HashSet<String> =
        k2_core::boot_sweeps::pending(&conn, sweep, &version, &registered).into_iter().collect();
    // The audit sentinels (`_orphan`, `_broadcast`) are never swept, so they
    // are never owed either.
    let owed = projects
        .into_iter()
        .filter(|p| owed.contains(&p.path) && !k2_core::db::AUDIT_SENTINEL_IDS.contains(&p.id.as_str()))
        .collect();
    Some(SweepPlan { sweep, version, registered, owed })
}

thread_local! {
    /// Workspaces the boot sweeps on this thread worked on (tests count them).
    static SWEEP_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn note_sweep_pass() {
    SWEEP_PASSES.with(|c| c.set(c.get() + 1));
}

/// Per-workspace boot sweep passes on this thread so far.
pub fn boot_sweep_passes() -> usize {
    SWEEP_PASSES.with(|c| c.get())
}

/// After ready, for every workspace on every boot: refresh its SKILL.md and
/// reap atomic-write tempfiles a hard kill left under `.k2/`. Both ran in the
/// boot sweeps before ready; neither is something a route waits for.
pub fn after_ready_workspace_pass() {
    let paths: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::db::schema::Project::list(&conn) {
            Ok(rows) => rows.into_iter().map(|p| p.path).collect(),
            Err(e) => {
                log_debug!("[daemon/after-ready] WARN: list projects: {e}");
                return;
            }
        }
    };
    let t0 = Instant::now();
    let mut temps_swept = 0usize;
    let mut refreshed = 0usize;
    for path in &paths {
        let root = std::path::Path::new(path);
        if !root.is_absolute() || !root.exists() {
            continue;
        }
        temps_swept += k2_core::workspace::dot_dir_migration::ensure_dot_dir_hygiene(root);
        k2_core::workspace::skill_regen::ensure_all_skills_up_to_date(path);
        refreshed += 1;
    }
    log_debug!(
        "[daemon/after-ready] refreshed skills on {refreshed} workspace(s), swept {temps_swept} orphaned tempfile(s) in {}ms",
        t0.elapsed().as_millis()
    );
}

/// Move heartbeat WAKEUP.md files from `.k2so/agent/heartbeats/<sched>/`
/// (the agent-relative path that 0.37.0's incomplete heartbeat
/// write-path fix used) to the workspace-level
/// `.k2so/heartbeats/<sched>/`. DB rows are already pointed at the
/// workspace-level path, so this aligns disk with DB.
///
/// Idempotent — workspaces with no orphaned files are no-ops. GH#27:
/// when the destination already exists the orphan is no longer left in
/// place forever — the workspace-level file stays authoritative and the
/// orphan dir is preserved as `<name>.orphaned` (renamed aside, never
/// deleted; diverging contents log a loud warning). Already-archived
/// `*.orphaned` dirs are skipped so re-boots are no-ops.
fn migrate_orphaned_agent_heartbeats(projects: &[k2_core::db::schema::Project]) {
    let mut moved = 0usize;
    for project in projects {
        if !std::path::Path::new(&project.path).exists() {
            continue;
        }
        // Resolver-anchored so a post-cutover `.k2/` workspace is inspected at
        // `.k2/agent/heartbeats` (and never has a stray `.k2so/` rebuilt here).
        let dot_dir = k2_core::workspace_dot_dir(&project.path);
        let orphan_root = dot_dir.join("agent/heartbeats");
        if !orphan_root.exists() {
            continue;
        }
        let workspace_hb_root = dot_dir.join("heartbeats");
        if let Err(e) = fs::create_dir_all(&workspace_hb_root) {
            log_debug!(
                "[daemon/unification] WARN: create {workspace_hb_root:?}: {e}"
            );
            continue;
        }
        let Ok(entries) = fs::read_dir(&orphan_root) else { continue };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else { continue };
            if !file_type.is_dir() {
                continue;
            }
            let sched_name = entry.file_name();
            // GH#27: skip dirs a previous boot already archived aside.
            if sched_name.to_string_lossy().ends_with(".orphaned") {
                continue;
            }
            let from = orphan_root.join(&sched_name);
            let to = workspace_hb_root.join(&sched_name);
            if to.exists() {
                // GH#27: the workspace-level dir wins. If it is missing
                // its WAKEUP.md, adopt the orphan's copy (user data,
                // never dropped); then rename the orphan aside as
                // `<name>.orphaned` (or plain-remove it when empty).
                let canonical_wakeup = to.join("WAKEUP.md");
                let orphan_wakeup = from.join("WAKEUP.md");
                if !canonical_wakeup.exists() && orphan_wakeup.exists() {
                    match fs::rename(&orphan_wakeup, &canonical_wakeup) {
                        Ok(_) => {
                            log_debug!(
                                "[daemon/unification] adopted orphan WAKEUP.md {orphan_wakeup:?} \
                                 → {canonical_wakeup:?} (workspace-level dir existed without one)"
                            );
                            moved += 1;
                        }
                        Err(e) => log_debug!(
                            "[daemon/unification] WARN: adopt orphan WAKEUP.md \
                             {orphan_wakeup:?} → {canonical_wakeup:?}: {e}"
                        ),
                    }
                }
                if fs::remove_dir(&from).is_ok() {
                    // Orphan was empty (or emptied by the adopt above).
                    continue;
                }
                k2_core::workspace::migrations::archive_agent_tree_orphan(
                    &from,
                    &canonical_wakeup,
                );
                continue;
            }
            match fs::rename(&from, &to) {
                Ok(_) => {
                    log_debug!(
                        "[daemon/unification] moved orphan heartbeat: {from:?} → {to:?}"
                    );
                    moved += 1;
                }
                Err(e) => log_debug!(
                    "[daemon/unification] WARN: move orphan heartbeat {from:?} → {to:?}: {e}"
                ),
            }
        }
        // Best-effort cleanup of the now-empty .k2so/agent/heartbeats/.
        let _ = fs::remove_dir(&orphan_root);
    }
    if moved > 0 {
        log_debug!(
            "[daemon/unification] moved {moved} orphaned heartbeat dir(s) from \
             .k2so/agent/heartbeats/ to workspace-level .k2so/heartbeats/"
        );
    }
}

// (Pre-0.39.0d: `archive_legacy_unification_dirs()` and
// `rewrite_legacy_heartbeat_wakeup_paths()` lived here as one-time
// pre-0.37.0 → post-0.37.0 layout migrations. Both were removed in
// 0.39.0d once the 0.37.0+ version floor was established — any
// workspace upgrading from pre-0.37.0 must first pass through a
// 0.37.x build to pick up these migrations.)

/// Write `contents` to `path` with permissions 0600 so other users on the
/// same machine can't read the auth token or port.
fn write_restricted(path: &PathBuf, contents: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(contents)?;
    }
    #[cfg(windows)]
    {
        // Windows ACLs are process-owner based by default for user-profile
        // files; 0600 is a POSIX concept. Plain write is the first cut.
        fs::write(path, contents)?;
    }
    Ok(())
}

/// 32-hex-char cryptographically random token. Same shape as the
/// agent_hooks server's `generate_token` so a future unification is a
/// trivial move.
fn generate_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf).expect("getrandom failed");
    buf.iter().map(|b| format!("{:02x}", b)).collect()
}

// ─────────────────────────────────────────────────────────────────────
// Inline unit tests — boot-only helpers
// ─────────────────────────────────────────────────────────────────────
//
#[cfg(test)]
#[path = "daemon_main_sweep_tests.rs"]
mod sweep_tests;

// All HTTP/dispatch tests now live alongside their code (token_ok,
// project_param, parse_params under `routes::http::tests`;
// dispatch_unit6_post under `routes::dispatcher::tests`). What's left
// here is `generate_token`, which is boot-time-only and stays in
// main.rs alongside `async_main`'s consumer.

#[cfg(test)]
mod tests {
    use super::*;

    /// 0.47.3: the exit-77 hold is one line that says why (the reason
    /// `server_keeps_home` gives, naming the desktop app's file or the
    /// display variable) and that it exits 77; the boot prints that line
    /// and nothing else before it stops.
    #[test]
    fn the_hold_beside_k2s_home_is_one_line_naming_why() {
        let why = "this is not a server (a desktop app at /usr/bin/k5-app; DISPLAY is set in the daemon's environment)";
        let line = server_hold_line(why);
        assert!(!line.contains('\n'), "{line}");
        assert!(line.starts_with("[daemon/boot] K2's home is here and nothing is chosen yet"), "{line}");
        assert!(line.contains(why) && line.contains("exit 77"), "{line}");
        let src = include_str!("daemon_main.rs");
        let at = src.find("if let Err(why) = server_keeps_home(&home) {").expect("the hold");
        let hold = &src[at..at + src[at..].find("\n                }").expect("its end")];
        assert_eq!(hold.matches("eprintln!").count(), 1, "one line: {hold}");
        assert!(hold.contains("server_hold_line(&why)") && hold.contains("stop_for_good()"), "{hold}");
        let keep = &src[src.find("fn server_keeps_home(").expect("server_keeps_home")..];
        let keep = &keep[..keep.find("\n}\n").expect("its end")];
        assert!(keep.contains("facts.why_not_server()"), "the reason names the deciding facts");
    }

    #[test]
    fn generate_token_is_32_hex_chars() {
        let t = generate_token();
        assert_eq!(t.len(), 32, "token should be 32 chars, got {t:?}");
        assert!(
            t.chars().all(|c| c.is_ascii_hexdigit()),
            "token contains non-hex char: {t:?}",
        );
    }

    #[test]
    fn generate_token_produces_unique_values() {
        // 16 random bytes → collision probability astronomically low.
        // Two calls back-to-back must differ.
        let a = generate_token();
        let b = generate_token();
        assert_ne!(a, b, "tokens should not collide: {a} vs {b}");
    }
}

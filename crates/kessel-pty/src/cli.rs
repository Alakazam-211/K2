//! The host binary's entry point. `kessel-ptyd` is
//! `std::process::exit(kessel_pty::cli::main(&Names::KESSEL))`; a program
//! that ships the host under its own name calls [`main`] with its own
//! [`Names`].
//!
//! - `--launch`: double-fork + setsid, start the server detached, exit 0
//!   once it listens (3 if one already owns this state home).
//! - `--serve`: run the server in the foreground (tests, debugging).
//! - `--version`: print `<program> <version> proto <n>`.
//! - `--selftest --state-format N`: print `ok <version> N` and exit 0 when
//!   this build can take over a running host's state.
//! - `--resume-state-fd N --listen-fd M`: the new image after a
//!   self-upgrade exec (never run by hand).
//! - `--help`.
//!
//! The state home comes from `--home DIR` or the [`Names::home_env`]
//! variable (an owner launching the host sets it, see
//! [`crate::launch::spawn_detached`]); the orphan timeout from
//! `--orphan-secs N` or `<prefix>ORPHAN_SECS`; the budgets
//! ([`crate::server::Limits`]) from their flags. `--version`, `--help` and
//! `--selftest` need no environment at all.

use std::path::PathBuf;
use std::time::Duration;

use crate::launch;
use crate::names::Names;
use crate::paths::Paths;
use crate::proto::{PROTO_MAX, PTYD_VERSION};
use crate::server::{self, orphan_timeout, Config, Exit, Limits, EXITED_TTL, IDLE_DEFAULT};

/// Exit code for a command line the host doesn't accept.
pub const EXIT_USAGE: i32 = 2;

fn usage(names: &Names) -> String {
    let p = names.program;
    let d = Limits::default();
    format!(
        "usage: {p} --launch [OPTIONS] | --serve [OPTIONS] | --version | --selftest --state-format N | --help\n\
         \n\
         \x20 --launch                      start detached; return once the server listens\n\
         \x20                               (exit 0; 3 if a host already owns the state home)\n\
         \x20 --serve                       run in the foreground\n\
         \x20 --version                     print `{p} <version> proto <n>`\n\
         \x20 --selftest --state-format N   can this build take over a running host's state?\n\
         \n\
         options (--launch, --serve):\n\
         \x20 --home DIR                    absolute state home (else ${home})\n\
         \x20 --orphan-secs N               seconds sessions run with no owner; minimum 120,\n\
         \x20                               default 900 (else ${orphan})\n\
         \x20 --max-sessions N              sessions at once, running or unacknowledged (default {ms})\n\
         \x20 --max-conns N                 client connections at once (default {mc})\n\
         \x20 --max-input-bytes N           input queued per session before backpressure (default {mi})\n\
         \x20 --ring-total-bytes N          output kept in all rings together (default {rt})\n\
         \x20 --max-held N                  named fds held for the owner (default {mh})\n\
         \x20 --hello-timeout-ms N          handshake and attach deadline (default {ht})\n\
         \n\
         --home and --orphan-secs are kept in the host's own environment, so an\n\
         in-place upgrade keeps them; the limits ride in the upgrade's state.\n\
         --version, --help and --selftest need no environment at all.",
        home = names.home_env,
        orphan = names.orphan_env(),
        ms = d.max_sessions,
        mc = d.max_conns,
        mi = d.max_input,
        rt = d.ring_total,
        mh = d.max_held,
        ht = d.hello_timeout_ms,
    )
}

/// What `--launch` and `--serve` were given on the command line.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    home: Option<PathBuf>,
    orphan_secs: Option<u64>,
    limits: Limits,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{flag} needs a value"));
        let mut number = || -> Result<u64, String> {
            let v = value()?;
            v.parse::<u64>().map_err(|_| format!("{flag}: {v:?} is not a number"))
        };
        let size = |n: u64| usize::try_from(n).map_err(|_| format!("{flag}: {n} is too large"));
        match flag.as_str() {
            "--home" => o.home = Some(PathBuf::from(value()?)),
            "--orphan-secs" => o.orphan_secs = Some(number()?),
            "--max-sessions" => o.limits.max_sessions = size(number()?)?,
            "--max-conns" => o.limits.max_conns = size(number()?)?,
            "--max-input-bytes" => o.limits.max_input = size(number()?)?,
            "--ring-total-bytes" => o.limits.ring_total = size(number()?)?,
            "--max-held" => o.limits.max_held = size(number()?)?,
            "--hello-timeout-ms" => o.limits.hello_timeout_ms = number()?,
            other => return Err(format!("unknown option {other:?}")),
        }
    }
    o.limits.validate()?;
    Ok(o)
}

/// Run the host binary with `args` (without `argv[0]`) and return its exit
/// code. See the module docs for the modes.
pub fn run(names: &Names, args: &[String]) -> i32 {
    let p = names.program;
    let mode = args.first().map(String::as_str).unwrap_or("");
    match mode {
        "--version" => {
            println!("{p} {PTYD_VERSION} proto {PROTO_MAX}");
            return launch::EXIT_OK;
        }
        "--help" | "-h" => {
            println!("{}", usage(names));
            return launch::EXIT_OK;
        }
        "--selftest" => {
            let format = (args.get(1).map(String::as_str) == Some("--state-format")).then(|| args.get(2).map(String::as_str)).flatten();
            return match server::selftest_reply(names, format) {
                Ok(line) => {
                    println!("{line}");
                    launch::EXIT_OK
                }
                Err(e) => {
                    eprintln!("{p}: {e}");
                    launch::EXIT_FAILED
                }
            };
        }
        "--launch" | "--serve" | "--resume-state-fd" => {}
        _ => {
            eprintln!("{}", usage(names));
            return EXIT_USAGE;
        }
    }
    // Only the command line so far (nothing else is read before the
    // process is hardened below).
    let opts = if mode == "--resume-state-fd" {
        // The new image of a self-upgrade: its home and orphan timeout are
        // in its environment, its limits in the state.
        Options::default()
    } else {
        match parse_options(&args[1..]) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("{p}: {e}\n\n{}", usage(names));
                return EXIT_USAGE;
            }
        }
    };
    // Harden before anything else — before the env, the config, the log
    // and, for `--resume-state-fd` after an exec self-upgrade, before the
    // state fd (key, rings) and the inherited master fds are touched.
    // `execve` made this image dumpable again.
    server::harden_process();
    // The flags become the host's own environment (single-threaded here),
    // so a self-upgrade's exec, which passes the allowlisted environment
    // on, keeps them.
    if let Some(home) = &opts.home {
        std::env::set_var(names.home_env, home);
    }
    if let Some(secs) = opts.orphan_secs {
        std::env::set_var(names.orphan_env(), secs.to_string());
    }
    let Some(home) = std::env::var_os(names.home_env).filter(|h| !h.is_empty()) else {
        eprintln!("{p}: a state home is required (--home DIR or {})", names.home_env);
        return launch::EXIT_FAILED;
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        eprintln!("{p}: the state home must be an absolute path");
        return launch::EXIT_FAILED;
    }
    let paths = Paths::from_home(&home, names);
    // Test knob (debug builds only): shorter idle exit.
    let idle = if cfg!(debug_assertions) {
        std::env::var(names.var("TEST_IDLE_SECS")).ok().and_then(|s| s.parse().ok()).map(Duration::from_secs).unwrap_or(IDLE_DEFAULT)
    } else {
        IDLE_DEFAULT
    };
    let cfg = Config {
        paths,
        orphan: orphan_timeout(std::env::var(names.var("TEST_ORPHAN_MS")).ok().as_deref(), std::env::var(names.orphan_env()).ok().as_deref()),
        idle,
        exited_ttl: EXITED_TTL,
        ready_fd: None,
        limits: opts.limits,
    };
    match mode {
        "--launch" => launch::launcher(cfg),
        "--serve" => exit_code(names, server::serve(cfg)),
        _ => {
            let state_fd = args.get(1).and_then(|s| s.parse().ok());
            let listen_fd = (args.get(2).map(String::as_str) == Some("--listen-fd")).then(|| args.get(3).and_then(|s| s.parse().ok())).flatten();
            match (state_fd, listen_fd) {
                (Some(state), Some(listen)) => exit_code(names, server::resume(cfg, state, listen)),
                _ => {
                    eprintln!("usage: {p} --resume-state-fd N --listen-fd M");
                    EXIT_USAGE
                }
            }
        }
    }
}

/// [`run`] with the process's own arguments.
pub fn main(names: &Names) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(names, &args)
}

fn exit_code(names: &Names, r: std::io::Result<Exit>) -> i32 {
    match r {
        Ok(Exit::Clean) => launch::EXIT_OK,
        Ok(Exit::AlreadyRunning(pid)) => {
            eprintln!("{}: already running (pid {})", names.program, pid.map(|p| p.to_string()).unwrap_or_else(|| "?".into()));
            launch::EXIT_ALREADY_RUNNING
        }
        Err(e) => {
            eprintln!("{}: {e}", names.program);
            launch::EXIT_FAILED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_parse_into_home_orphan_and_limits() {
        let o = parse_options(&args(&[
            "--home",
            "/s",
            "--orphan-secs",
            "300",
            "--max-sessions",
            "8",
            "--max-conns",
            "20",
            "--max-input-bytes",
            "4096",
            "--ring-total-bytes",
            "1048576",
            "--max-held",
            "3",
            "--hello-timeout-ms",
            "500",
        ]))
        .unwrap();
        assert_eq!(o.home, Some(PathBuf::from("/s")));
        assert_eq!(o.orphan_secs, Some(300));
        let want = Limits { max_sessions: 8, max_conns: 20, max_input: 4096, ring_total: 1 << 20, max_held: 3, hello_timeout_ms: 500, ..Limits::default() };
        assert_eq!(o.limits, want);
        assert_eq!(parse_options(&[]).unwrap(), Options::default());
    }

    #[test]
    fn bad_options_are_refused() {
        for bad in [&["--nope"][..], &["--home"], &["--max-sessions", "x"], &["--max-sessions", "0"], &["--ring-total-bytes", "10"], &["--orphan-secs", "-1"]] {
            assert!(parse_options(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn version_help_and_a_bad_mode_need_nothing() {
        let n = Names::KESSEL;
        assert_eq!(run(&n, &args(&["--version"])), launch::EXIT_OK);
        assert_eq!(run(&n, &args(&["--help"])), launch::EXIT_OK);
        assert_eq!(run(&n, &args(&["--frobnicate"])), EXIT_USAGE);
        assert_eq!(run(&n, &args(&[])), EXIT_USAGE);
        assert_eq!(run(&n, &args(&["--serve", "--bogus"])), EXIT_USAGE);
    }
}

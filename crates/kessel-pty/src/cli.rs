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
//! The state home comes from the [`Names::home_env`] variable (an owner
//! launching the host sets it, see [`crate::launch::spawn_detached`]); the
//! orphan timeout from `<prefix>ORPHAN_SECS`. `--version`, `--help` and
//! `--selftest` need no environment at all.

use std::path::PathBuf;
use std::time::Duration;

use crate::launch;
use crate::names::Names;
use crate::paths::Paths;
use crate::proto::{PROTO_MAX, PTYD_VERSION};
use crate::server::{self, orphan_timeout, Config, Exit, EXITED_TTL, IDLE_DEFAULT};

fn usage(names: &Names) -> String {
    let p = names.program;
    format!(
        "usage: {p} --launch | --serve | --version | --selftest --state-format N | --help\n\
         \n\
         \x20 --launch                      start detached; return once the server listens\n\
         \x20 --serve                       run in the foreground\n\
         \x20 --version                     print `{p} <version> proto <n>`\n\
         \x20 --selftest --state-format N   can this build take over a running host's state?\n\
         \n\
         environment: {home} (absolute state home, required to launch or serve),\n\
         \x20            {orphan} (seconds a session runs with no owner; minimum 120, default 900)",
        home = names.home_env,
        orphan = names.orphan_env(),
    )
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
        _ => {}
    }
    // Harden before anything else — before the env, the config, the log
    // and, for `--resume-state-fd` after an exec self-upgrade, before the
    // state fd (key, rings) and the inherited master fds are touched.
    // `execve` made this image dumpable again.
    server::harden_process();
    let Some(home) = std::env::var_os(names.home_env).filter(|h| !h.is_empty()) else {
        eprintln!("{p}: {} is required", names.home_env);
        return launch::EXIT_FAILED;
    };
    let home = PathBuf::from(home);
    if !home.is_absolute() {
        eprintln!("{p}: {} must be absolute", names.home_env);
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
    };
    match mode {
        "--launch" => launch::launcher(cfg),
        "--serve" => exit_code(names, server::serve(cfg)),
        "--resume-state-fd" => {
            let state_fd = args.get(1).and_then(|s| s.parse().ok());
            let listen_fd = (args.get(2).map(String::as_str) == Some("--listen-fd")).then(|| args.get(3).and_then(|s| s.parse().ok())).flatten();
            match (state_fd, listen_fd) {
                (Some(state), Some(listen)) => exit_code(names, server::resume(cfg, state, listen)),
                _ => {
                    eprintln!("usage: {p} --resume-state-fd N --listen-fd M");
                    2
                }
            }
        }
        _ => {
            eprintln!("{}", usage(names));
            2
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

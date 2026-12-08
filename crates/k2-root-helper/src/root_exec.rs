//! `exec run` / `exec stop <id>` (protocol 25, `namespaces.exec`,
//! [`k2_root_proto::rootexec`]): one root command the daemon asks for on an
//! agent's behalf.
//!
//! The daemon decided whether (the agent's fence, the install class, a
//! person's card). Here, again and on the helper's own: the request's
//! bounds and an install approval's class ([`RunRequest::parse`]), the
//! validity window against this box's clock, the single-use nonce, a
//! program that resolves to a regular file owned by root through folders
//! (and links) that are all root's, none writable by group or others
//! ([`resolve_program`]), and a working folder opened one component at a
//! time without following a link. Then it runs in its own transient scope
//! with a fixed environment, started in that open folder; at its timeout
//! (or `exec stop`) the scope gets SIGTERM, a short grace, then SIGKILL for
//! whatever is left.
//!
//! Refusals answer exit 2/3 with the code as the one stderr line
//! (`not_an_install`, `nonce_used`, `expired`, `program_not_found`,
//! `program_not_root_owned`, `bad_cwd`, `bad_request`, `busy`), never
//! caller bytes.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::time::Duration;

use k2_root_proto::paths::{LOCK_DIR, SYSTEMCTL};
use k2_root_proto::rootexec::{self as rx, RunRequest, RunResult, ExecVerb};
use k2_root_proto::sudo;
use sha2::{Digest, Sha256};

use crate::ctx::{Ctx, Fail, HResult, RootRun};
use crate::fsx::Kind;

/// How far ahead of this box's clock a request may say it was made (the
/// daemon and the helper read the same clock; this is only rounding).
const SKEW_SECS: u64 = 60;

pub fn run(ctx: &Ctx, v: &ExecVerb, stdin: &[u8]) -> HResult<serde_json::Value> {
    match v {
        ExecVerb::Run => run_one(ctx, stdin),
        ExecVerb::Stop { id } => stop(ctx, id),
    }
}

/// The audit line's fields for an `exec run`, read from its stdin whether
/// or not it ran: the request id, workspace, approval and its card, and
/// the argv (sha256, and the line capped at 1 KiB). Never stdin text, env
/// values or output.
pub fn audit_note(stdin: &[u8]) -> Option<serde_json::Value> {
    let r: RunRequest = serde_json::from_slice(stdin).ok()?;
    let line = rx::argv_line(&r.argv);
    let capped: String = line.chars().take(1024).collect();
    Some(serde_json::json!({
        "runId": r.id.chars().take(40).collect::<String>(),
        "workspace": r.workspace.chars().take(128).collect::<String>(),
        "approval": r.approval.as_str(),
        "ref": r.approval_ref.chars().take(128).collect::<String>(),
        "argvSha256": argv_sha256(&r.argv),
        "argv": capped,
    }))
}

/// sha256 over the argv words, each followed by a NUL.
pub fn argv_sha256(argv: &[String]) -> String {
    let mut h = Sha256::new();
    for w in argv {
        h.update(w.as_bytes());
        h.update([0u8]);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn run_one(ctx: &Ctx, stdin: &[u8]) -> HResult<serde_json::Value> {
    let req = RunRequest::parse(stdin).map_err(|e| {
        if e == rx::NOT_AN_INSTALL {
            Fail::argv(rx::NOT_AN_INSTALL)
        } else {
            Fail::argv(rx::BAD_REQUEST)
        }
    })?;
    let now = (ctx.now)();
    if now + SKEW_SECS < req.issued_at || now > req.expires_at {
        return Err(Fail::state(rx::EXPIRED));
    }
    let program = resolve_program(ctx, &req.argv[0])?;
    // The folder it starts in: walked from the root one component at a
    // time, never through a link (the daemon checked this exact path
    // against the fenced workspaces; a link swapped in since is refused).
    // `RealExec::run_root` opens it the same way and starts the command in
    // that open folder (`fchdir`), never by name.
    // And it is the folder the daemon checked (device and inode at its
    // check): a folder renamed onto the path since is refused.
    let st = ctx.dir(&req.cwd).and_then(|d| d.stat_self()).map_err(|_| Fail::state(rx::BAD_CWD))?;
    // `dev_t` is u64 on Linux and i32 on macOS (unit tests).
    #[allow(clippy::unnecessary_cast)]
    let (dev, ino) = (st.st_dev as u64, st.st_ino as u64);
    if (dev, ino) != (req.cwd_dev, req.cwd_ino) {
        return Err(Fail::state(rx::BAD_CWD));
    }
    spend_nonce(ctx, &req.nonce, req.expires_at, now)?;
    let mut env: Vec<(String, String)> = rx::base_env().into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    for (k, v) in &req.env {
        // A later word replaces the base (DEBIAN_FRONTEND=readline, say);
        // ENV_DENY keeps PATH, HOME and every code path out.
        env.retain(|(b, _)| b != k);
        env.push((k.clone(), v.clone()));
    }
    let mut argv = req.argv.clone();
    argv[0] = program;
    let unit = req.scope_unit();
    let spec = RootRun {
        unit: unit.clone(),
        argv,
        env,
        cwd: req.cwd.clone(),
        cwd_dev: req.cwd_dev,
        cwd_ino: req.cwd_ino,
        stdin: req.stdin.as_bytes().to_vec(),
        timeout: Duration::from_secs(u64::from(req.timeout_secs)),
    };
    let out = ctx.exec.run_root(&spec).map_err(|e| {
        // The folder it opened (again, without a link) is not the checked one.
        if e.kind() == std::io::ErrorKind::InvalidData {
            Fail::state(rx::BAD_CWD)
        } else {
            Fail::io(format!("run: {}", e.kind()))
        }
    })?;
    let stopped = take_stop_marker(ctx, &req.id);
    let res = RunResult {
        ok: true,
        id: req.id.clone(),
        exit: if stopped { None } else { out.status },
        timed_out: out.timed_out,
        stopped,
        stdout: out.stdout,
        stderr: out.stderr,
        millis: out.millis,
    };
    serde_json::to_value(res).map_err(|_| Fail::io("answer"))
}

/// The most links one program's path may go through.
const MAX_LINKS: usize = 40;

/// `argv[0]` → the absolute program root runs. A bare name is looked up on
/// [`sudo::ROOT_PATH_DIRS`] only (never the caller's PATH); a path must be
/// absolute. The path is walked one component at a time from the box's
/// root ([`walk_root_owned`]): every folder a component is read from (a
/// link's own folder, and every folder of the link's target) must be
/// root's and not writable by group or others, and the program a regular
/// file with the same. So a link found in a folder an agent can write is
/// never followed, and a path through such a folder is refused
/// (`program_not_root_owned`).
pub fn resolve_program(ctx: &Ctx, argv0: &str) -> HResult<String> {
    let candidates: Vec<String> = if argv0.contains('/') {
        if !sudo::abs_path_ok(argv0) {
            return Err(Fail::state(rx::PROGRAM_NOT_FOUND));
        }
        vec![argv0.to_string()]
    } else {
        if argv0 == "." || argv0 == ".." {
            return Err(Fail::state(rx::PROGRAM_NOT_FOUND));
        }
        sudo::ROOT_PATH_DIRS.iter().map(|d| format!("{d}/{argv0}")).collect()
    };
    for c in candidates {
        if let Some(real) = walk_root_owned(ctx, &c)? {
            return Ok(real);
        }
    }
    Err(Fail::state(rx::PROGRAM_NOT_FOUND))
}

/// Root's and not writable by group or others.
fn root_only(ctx: &Ctx, m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.uid() == ctx.root_uid && m.mode() & 0o022 == 0
}

/// `abs` walked component by component from the box's root (see
/// [`resolve_program`]), links resolved by hand: `Some(real path)` of a
/// root-only regular file; `None` when something on the way is missing or
/// is not a folder (the next candidate is tried).
fn walk_root_owned(ctx: &Ctx, abs: &str) -> HResult<Option<String>> {
    let not_root = || Fail::state(rx::PROGRAM_NOT_ROOT_OWNED);
    let mut pending: VecDeque<String> = abs.split('/').filter(|c| !c.is_empty()).map(str::to_string).collect();
    // Resolved so far: real folders only (each link is replaced by its target).
    let mut real: Vec<String> = Vec::new();
    let mut links = 0;
    while let Some(name) = pending.pop_front() {
        match name.as_str() {
            "." => continue,
            ".." => {
                real.pop();
                continue;
            }
            _ => {}
        }
        let dir = format!("/{}", real.join("/"));
        let mut next = real.clone();
        next.push(name);
        let here = format!("/{}", next.join("/"));
        let meta = match std::fs::symlink_metadata(ctx.p(&here)) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Fail::io_err("stat program path", e)),
        };
        // The folder `name` was read from: root's, not group/other-writable
        // (a link in a folder an agent can write is never followed).
        let dmeta = std::fs::symlink_metadata(ctx.p(&dir)).map_err(|e| Fail::io_err("stat folder", e))?;
        if !dmeta.is_dir() || !root_only(ctx, &dmeta) {
            return Err(not_root());
        }
        if meta.file_type().is_symlink() {
            links += 1;
            if links > MAX_LINKS {
                return Err(Fail::state(rx::PROGRAM_NOT_FOUND));
            }
            let target = std::fs::read_link(ctx.p(&here)).map_err(|e| Fail::io_err("read link", e))?;
            let parts: Vec<String> = if target.is_absolute() {
                // Production's root is `/`; a test's link out of its temp
                // root is not root's.
                let rel = target.strip_prefix(&ctx.root).map_err(|_| not_root())?;
                real.clear();
                rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect()
            } else {
                target.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect()
            };
            for p in parts.into_iter().rev() {
                pending.push_front(p);
            }
            continue;
        }
        if pending.is_empty() {
            if !meta.is_file() {
                return Ok(None);
            }
            if !root_only(ctx, &meta) {
                return Err(not_root());
            }
            return Ok(Some(here));
        }
        if !meta.is_dir() {
            return Ok(None);
        }
        real = next;
    }
    Ok(None)
}

/// Record `nonce` as used until `expires_at`, under its own short lock.
/// Seen before: `nonce_used`. Too many live ones: `busy`.
fn spend_nonce(ctx: &Ctx, nonce: &str, expires_at: u64, now: u64) -> HResult<()> {
    let _lock = crate::take_lock(ctx, "exec-nonce")?;
    let (dir_abs, name) = rx::NONCE_FILE.rsplit_once('/').ok_or_else(|| Fail::io("nonce path"))?;
    let d = match ctx.dir(dir_abs) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let (parent, leaf) = dir_abs.rsplit_once('/').ok_or_else(|| Fail::io("state path"))?;
            let p = ctx.dir(parent).map_err(|e| Fail::io_err("open state parent", e))?;
            p.mkdir(OsStr::new(leaf), 0o700).map_err(|e| Fail::io_err("create state dir", e))?;
            ctx.dir(dir_abs).map_err(|e| Fail::io_err("open state dir", e))?
        }
        Err(e) => return Err(Fail::io_err("open state dir", e)),
    };
    let cap = rx::MAX_NONCES * 64;
    let text = d.read_file(OsStr::new(name), cap).map_err(|e| Fail::io_err("read nonces", e))?.unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let mut live: Vec<(String, u64)> = Vec::new();
    for l in text.lines() {
        let mut w = l.split(' ');
        let (Some(n), Some(t)) = (w.next(), w.next()) else { continue };
        let Ok(t) = t.parse::<u64>() else { continue };
        if t + SKEW_SECS >= now {
            live.push((n.to_string(), t));
        }
    }
    if live.iter().any(|(n, _)| n == nonce) {
        return Err(Fail::state(rx::NONCE_USED));
    }
    if live.len() >= rx::MAX_NONCES {
        return Err(Fail::state("busy"));
    }
    live.push((nonce.to_string(), expires_at));
    let mut out = String::new();
    for (n, t) in &live {
        out.push_str(&format!("{n} {t}\n"));
    }
    d.write_atomic(OsStr::new(name), out.as_bytes(), 0o600, ctx.root_owner()).map_err(|e| Fail::io_err("write nonces", e))
}

fn marker_name(id: &str) -> String {
    format!("k2-root-helper.exec-{id}.stopped")
}

/// Did `exec stop` mark this run? (The marker goes either way.)
pub fn take_stop_marker(ctx: &Ctx, id: &str) -> bool {
    let Ok(d) = ctx.dir(LOCK_DIR) else { return false };
    let name = marker_name(id);
    match d.kind(OsStr::new(&name)) {
        Ok(Kind::File) => {
            let _ = d.unlink(OsStr::new(&name));
            true
        }
        _ => false,
    }
}

/// Stop a run's whole scope: SIGTERM to every process in it, a short grace
/// ([`rx::STOP_GRACE_SECS`]) while it is still active, then SIGKILL to
/// whatever is left, always. `{"running": false}` when no such scope runs.
pub fn stop(ctx: &Ctx, id: &str) -> HResult<serde_json::Value> {
    if !rx::run_id_ok(id) {
        return Err(Fail::argv(rx::BAD_REQUEST));
    }
    let unit = format!("{}{id}.scope", rx::SCOPE_PREFIX);
    let d = ctx.dir(LOCK_DIR).map_err(|e| Fail::io_err("open /run", e))?;
    let name = marker_name(id);
    let marker = OsStr::new(&name);
    // The marker first, so the run reports `stopped` whichever finishes first.
    if d.kind(marker).map_err(|e| Fail::io_err("stat marker", e))? == Kind::Missing {
        d.create_excl(marker).map_err(|e| Fail::io_err("marker", e))?;
    }
    let term = ctx.run_ok(SYSTEMCTL, &["kill", "--signal=TERM", "--", &unit], None);
    if term.is_err() {
        // Not loaded: nothing ran under that id (or it already ended).
        let _ = d.unlink(marker);
        return Ok(serde_json::json!({"ok": true, "id": id, "running": false}));
    }
    for _ in 0..rx::STOP_GRACE_SECS * 10 {
        if ctx.run_ok(SYSTEMCTL, &["is-active", "--quiet", "--", &unit], None).is_err() {
            break;
        }
        if ctx.waits {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    // Whatever is left in the scope (a process that ignored SIGTERM, or one
    // it started): gone, always. A scope already gone answers an error here.
    let _ = ctx.run_ok(SYSTEMCTL, &["kill", "--signal=KILL", "--", &unit], None);
    Ok(serde_json::json!({"ok": true, "id": id, "running": true}))
}

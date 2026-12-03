//! `exec run` / `exec stop <id>` (protocol 25, `namespaces.exec`,
//! [`k2_root_proto::rootexec`]): one root command the daemon asks for on an
//! agent's behalf.
//!
//! The daemon decided whether (the agent's fence, the install class, a
//! person's card). Here, again and on the helper's own: the request's
//! bounds and an install approval's class ([`RunRequest::parse`]), the
//! validity window against this box's clock, the single-use nonce, and a
//! program that resolves to a regular file owned by root, in a folder owned
//! by root, neither writable by group or others. Then it runs in its own
//! transient scope with a fixed environment, killed at its timeout.
//!
//! Refusals answer exit 2/3 with the code as the one stderr line
//! (`not_an_install`, `nonce_used`, `expired`, `program_not_found`,
//! `program_not_root_owned`, `bad_request`, `busy`), never caller bytes.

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
        stdin: req.stdin.as_bytes().to_vec(),
        timeout: Duration::from_secs(u64::from(req.timeout_secs)),
    };
    let out = ctx.exec.run_root(&spec).map_err(|e| Fail::io(format!("run: {}", e.kind())))?;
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

/// `argv[0]` → the absolute program root runs. A bare name is looked up on
/// [`sudo::ROOT_PATH_DIRS`] only (never the caller's PATH); a path must be
/// absolute. The final file (links followed) must be a regular file owned
/// by root, not writable by group or others, in a folder with the same.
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
    let root = ctx.root.canonicalize().map_err(|e| Fail::io_err("root", e))?;
    for c in candidates {
        let Ok(real) = ctx.p(&c).canonicalize() else { continue };
        let Ok(rel) = real.strip_prefix(&root) else {
            // A link out of the box's root (tests only: production's root is /).
            return Err(Fail::state(rx::PROGRAM_NOT_ROOT_OWNED));
        };
        let meta = std::fs::metadata(&real).map_err(|e| Fail::io_err("stat program", e))?;
        if !meta.is_file() {
            continue;
        }
        let dir = real.parent().ok_or_else(|| Fail::state(rx::PROGRAM_NOT_FOUND))?;
        let dmeta = std::fs::metadata(dir).map_err(|e| Fail::io_err("stat folder", e))?;
        use std::os::unix::fs::MetadataExt;
        let root_owned = |m: &std::fs::Metadata| m.uid() == ctx.root_uid && m.mode() & 0o022 == 0;
        if !root_owned(&meta) || !root_owned(&dmeta) {
            return Err(Fail::state(rx::PROGRAM_NOT_ROOT_OWNED));
        }
        return Ok(format!("/{}", rel.to_string_lossy()));
    }
    Err(Fail::state(rx::PROGRAM_NOT_FOUND))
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

/// Kill a run's whole scope. `{"running": false}` when no such scope runs.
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
    let kill = ctx.run_ok(SYSTEMCTL, &["kill", "--signal=KILL", "--", &unit], None);
    if kill.is_err() {
        // Not loaded: nothing ran under that id (or it already ended).
        let _ = d.unlink(marker);
        return Ok(serde_json::json!({"ok": true, "id": id, "running": false}));
    }
    Ok(serde_json::json!({"ok": true, "id": id, "running": true}))
}

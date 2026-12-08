//! The server login (protocol 25, `namespaces.login`,
//! [`k2_root_proto::login`]): the daemon user's own password, the owner's
//! sudo rule, the "Agents can use sudo without a password" drop-in, and
//! what is set now.
//!
//! The password arrives on stdin only and goes to `chpasswd` on stdin
//! only; it is never in argv, an error line or the audit line. Only the
//! daemon's own user (from `daemon.toml`, never root) gets it.
//!
//! A sudoers file is written to a dot-name in `/etc/sudoers.d` (sudo skips
//! names with a `.`), checked with `visudo -c -q -f`, made root:root 0440,
//! renamed into place, then the whole config is checked again (`visudo -c
//! -q`); a failed check removes what was written, so no file is left.
//! Off removes only K5's own file: a drop-in K5 didn't write is never
//! touched, and is reported (`nopasswd_outside`, `still_granted_by`).
//! `status` also asks sudo itself, as root (`sudo -n -l -U <user>`), which
//! sees a group's rule, an include and the rules' order
//! (`sudo_l_nopasswd_all`).

use std::ffi::OsStr;

use k2_root_proto::login::{self as lg, LoginVerb, OnOff};
use k2_root_proto::paths::{SUDOERS_PATH, SUDO_PATH, VISUDO};

use crate::caller::{self, Caller};
use crate::ctx::{Ctx, Fail, HResult};
use crate::fsx::{Dir, Kind};

pub fn run(ctx: &Ctx, v: &LoginVerb, stdin: &[u8], who: &Caller) -> HResult<serde_json::Value> {
    let user = caller::require_daemon(who)?;
    if !lg::user_ok(&user) {
        return Err(Fail::state("the daemon's user can't have a server login (root, or not a plain user name)"));
    }
    match v {
        LoginVerb::SetPassword => set_password(ctx, &user, stdin),
        LoginVerb::SudoRule(w) => {
            let changed = set_file(ctx, lg::OWNER_RULE_PATH, *w, &lg::owner_rule(&user))?;
            Ok(serde_json::json!({"ok": true, "sudoRule": w.word(), "changed": changed}))
        }
        LoginVerb::Nopasswd(w) => {
            let changed = set_file(ctx, lg::NOPASSWD_PATH, *w, &lg::nopasswd_rule(&user))?;
            let outside = outside_grants(ctx, &user)?;
            Ok(serde_json::json!({"ok": true, "nopasswd": w.word(), "changed": changed, "still_granted_by": outside}))
        }
        LoginVerb::Status => serde_json::to_value(status(ctx, &user)?).map_err(|_| Fail::io("answer")),
    }
}

/// `user`'s password from `stdin`, through `chpasswd` on stdin only. The
/// caller has checked `user` ([`run`]: the daemon's own, never root).
pub fn set_password(ctx: &Ctx, user: &str, stdin: &[u8]) -> HResult<serde_json::Value> {
    let pw = lg::read_password(stdin).map_err(Fail::argv)?;
    let mut line = format!("{user}:{pw}\n").into_bytes();
    drop(pw);
    let res = ctx.exec.run(lg::CHPASSWD, &[], Some(&line));
    crate::creds::wipe(&mut line);
    // Never chpasswd's words: they could quote the line.
    match res {
        Ok(o) if o.status == 0 => Ok(serde_json::json!({"ok": true, "user": user, "passwordSet": true})),
        Ok(o) => Err(Fail::io(format!("chpasswd exit {}", o.status))),
        Err(e) => Err(Fail::io(format!("chpasswd: {}", e.kind()))),
    }
}

fn sudoers_dir(ctx: &Ctx) -> HResult<Dir> {
    ctx.dir(lg::SUDOERS_D).map_err(|e| Fail::io_err("open sudoers.d", e))
}

fn leaf(abs: &str) -> &OsStr {
    OsStr::new(abs.rsplit('/').next().unwrap_or(abs))
}

fn full_check(ctx: &Ctx) -> bool {
    ctx.exec.run(VISUDO, &["-c".into(), "-q".into()], None).is_ok_and(|o| o.status == 0)
}

/// Make `abs` hold exactly `bytes` (on) or be gone (off). `true` when
/// something changed. `abs` is a file directly in `/etc/sudoers.d` whose
/// name sudo reads: the verbs pass K5's two fixed paths; the root e2e
/// (`tests/root_e2e_linux.rs`) passes its own recorded names.
pub fn set_file(ctx: &Ctx, abs: &str, w: OnOff, bytes: &str) -> HResult<bool> {
    match abs.rsplit_once('/') {
        Some((dir, name)) if dir == lg::SUDOERS_D && !name.is_empty() && !name.contains('.') && !name.ends_with('~') => {}
        _ => return Err(Fail::argv("not a sudoers.d file name")),
    }
    let d = sudoers_dir(ctx)?;
    let name = leaf(abs);
    let kind = d.kind(name).map_err(|e| Fail::io_err("stat", e))?;
    if !matches!(kind, Kind::Missing | Kind::File) {
        return Err(Fail::state("refused: the sudoers path is not a regular file"));
    }
    match w {
        OnOff::Off => {
            if kind == Kind::Missing {
                return Ok(false);
            }
            d.unlink(name).map_err(|e| Fail::io_err("remove", e))?;
            d.fsync().map_err(|e| Fail::io_err("fsync", e))?;
            Ok(true)
        }
        OnOff::On => {
            if kind == Kind::File {
                let cur = d.read_file(name, 64 * 1024).map_err(|e| Fail::io_err("read", e))?;
                if cur.as_deref() == Some(bytes.as_bytes()) {
                    return Ok(false);
                }
            }
            write_checked(ctx, &d, abs, bytes)?;
            Ok(true)
        }
    }
}

fn write_checked(ctx: &Ctx, d: &Dir, abs: &str, bytes: &str) -> HResult<()> {
    use std::io::Write;
    let name = leaf(abs);
    let mut rnd = [0u8; 8];
    ctx.rand.fill(&mut rnd).map_err(|e| Fail::io_err("random", e))?;
    let tmp_s = format!(".{}.k2tmp.{}", name.to_string_lossy(), rnd.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let tmp = OsStr::new(&tmp_s);
    let gone = |d: &Dir| {
        let _ = d.unlink(tmp);
    };
    let written = (|| -> std::io::Result<()> {
        let mut f = d.create_excl(tmp)?;
        f.write_all(bytes.as_bytes())?;
        use std::os::fd::AsRawFd;
        if let Some((uid, gid)) = ctx.root_owner() {
            // SAFETY: fd owned by f.
            if unsafe { libc::fchown(f.as_raw_fd(), uid, gid) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        // SAFETY: fd owned by f.
        if unsafe { libc::fchmod(f.as_raw_fd(), lg::MODE as libc::mode_t) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        f.sync_all()
    })();
    if let Err(e) = written {
        gone(d);
        return Err(Fail::io_err("write sudoers", e));
    }
    let tmp_abs = format!("{}/{tmp_s}", lg::SUDOERS_D);
    let tmp_path = ctx.p(&tmp_abs).to_string_lossy().into_owned();
    let checked = ctx.exec.run(VISUDO, &["-c".into(), "-q".into(), "-f".into(), tmp_path], None).is_ok_and(|o| o.status == 0);
    if !checked {
        gone(d);
        return Err(Fail::state("visudo refused the rule; nothing was written"));
    }
    if let Err(e) = d.rename(tmp, name) {
        gone(d);
        return Err(Fail::io_err("rename", e));
    }
    if !full_check(ctx) {
        let _ = d.unlink(name);
        return Err(Fail::state("visudo refused the whole configuration with the rule; it was removed"));
    }
    d.fsync().map_err(|e| Fail::io_err("fsync", e))
}

/// Files outside K5's own that give `user` NOPASSWD for everything:
/// `/etc/sudoers` and `/etc/sudoers.d/*` (names sudo reads: no `.`, not
/// ending in `~`), bounded. K5's two files and the helper's rule are not
/// "outside".
fn outside_grants(ctx: &Ctx, user: &str) -> HResult<Vec<String>> {
    let mut out = Vec::new();
    if let Ok(etc) = ctx.dir("/etc") {
        if let Ok(Some(b)) = etc.read_file(OsStr::new("sudoers"), lg::STATUS_MAX_FILE_BYTES) {
            if lg::grants_nopasswd_all(&String::from_utf8_lossy(&b), user) {
                out.push("/etc/sudoers".to_string());
            }
        }
    }
    let d = sudoers_dir(ctx)?;
    let ours = [leaf(lg::OWNER_RULE_PATH), leaf(lg::NOPASSWD_PATH), leaf(SUDOERS_PATH)];
    let names = d.entries().map_err(|e| Fail::io_err("list sudoers.d", e))?;
    for n in names.into_iter().take(lg::STATUS_MAX_FILES) {
        let s = n.to_string_lossy();
        if s.contains('.') || s.ends_with('~') || ours.contains(&n.as_os_str()) {
            continue;
        }
        // A link, a folder or an oversized file is not read.
        let Ok(Some(b)) = d.read_file(&n, lg::STATUS_MAX_FILE_BYTES) else { continue };
        if lg::grants_nopasswd_all(&String::from_utf8_lossy(&b), user) {
            out.push(format!("{}/{s}", lg::SUDOERS_D));
        }
    }
    Ok(out)
}

/// `login status` for `user` (the caller has checked it: [`run`]). Public for
/// the root e2e, which reads it for a throwaway user.
pub fn status(ctx: &Ctx, user: &str) -> HResult<lg::Status> {
    // `passwd -S <user>`: "<user> P …" when a usable password is set.
    let password_set = ctx
        .exec
        .run(lg::PASSWD, &["-S".into(), user.into()], None)
        .ok()
        .filter(|o| o.status == 0)
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1) == Some("P"));
    let d = sudoers_dir(ctx)?;
    let is_file = |abs: &str| d.kind(leaf(abs)).is_ok_and(|k| k == Kind::File);
    // What sudo itself says, as root (no password asked, `-n`): rules the
    // file reading can't see (a group's, an include outside sudoers.d) and
    // their order. The files still name where an outside grant lives.
    let sudo_l = ctx
        .exec
        .run(SUDO_PATH, &["-n".into(), "-l".into(), "-U".into(), user.into()], None)
        .ok()
        .and_then(|o| lg::sudo_l_nopasswd_all(&String::from_utf8_lossy(&o.stdout)));
    Ok(lg::Status {
        user: user.to_string(),
        password_set,
        sudo_rule: is_file(lg::OWNER_RULE_PATH),
        nopasswd: is_file(lg::NOPASSWD_PATH),
        nopasswd_outside: outside_grants(ctx, user)?,
        sudo_l_nopasswd_all: sudo_l,
    })
}

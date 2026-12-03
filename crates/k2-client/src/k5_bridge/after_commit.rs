//! What K5's daemon does after its commit, at that boot and every start
//! after it until done (PRD 6.9 steps 11-14, 7.1-7.4; checklist C7):
//!
//! 1. **Stored.** The import record goes from `received` to `stored`
//!    (what K2 0.46.20's app retire mode checks), with this computer's
//!    server marked moved, and one commit line in the vault's audit chain
//!    (S1, T39). Only once the commit marker is K5's.
//! 2. **Re-key** (Mac, when a vault key came over): the vault moves to a
//!    fresh key by the crash-safe rotation (`LocalVault::rekey_as_system`).
//!    A failure is recorded as `pending` and asked again at every start
//!    (S9, T42); nothing below runs until it is `done`.
//! 3. **K2's copies.** With K2.app still there and genuine (each program's
//!    Developer ID requirement checked before it is run), K5 runs K2's own
//!    headless retire modes with the retire secret on **stdin** (never
//!    argv, the environment or a file): `k2-daemon --retire-k2-vault-keys`
//!    (when a vault key came over), then `k2 --retire-k2-app-items`. Each
//!    prints one JSON line (names and counts), kept in the record. Both
//!    `ok`: K5's `k2-retire` item is deleted and the record says `removed`.
//!    K2.app gone: `left`. A refusal or an error: `left`, and the next
//!    start tries again while K2.app is there.
//!
//! The record is a same-user file: it decides only what K5 tries next, and
//! a forged one can at most make K5 try a step again. K2's retire modes
//! check their own facts (the secret's hash in K2's own item, the real
//! home, K5's marker and signed owner, the re-keyed vault) before they
//! delete anything.

use std::path::{Path, PathBuf};

use super::import_record::{self, copies, rekey, ImportRecord};

/// K2 0.46.20's two retire modes (`k5_bridge::retire`, compiled into brand
/// k2 only; the same words, pinned by a test).
pub const RETIRE_VAULT_ARG: &str = "--retire-k2-vault-keys";
pub const RETIRE_APP_ARG: &str = "--retire-k2-app-items";

/// What the steps need from the system (the daemon gives the real one).
pub trait System {
    /// K5's commit marker is in the real `~/.k5`, owned by this K5.
    fn committed(&self) -> bool;
    /// The vault's re-key (step 2).
    fn rekey(&self) -> Result<(), String>;
    /// One commit line into the vault's audit chain (names and counts).
    fn audit_commit(&self, rec: &ImportRecord);
    /// K2.app, when it is there and its two programs are K2's (Developer
    /// ID, `dev.k2.app` and `dev.k2.app.daemon`).
    fn k2_programs(&self) -> Option<K2Programs>;
    /// The retire secret from K5's `k2-retire` item (`Ok(None)`: none).
    fn retire_secret(&self) -> Result<Option<zeroize::Zeroizing<[u8; 32]>>, String>;
    /// Run `program arg` with `secret` on stdin; its one JSON line.
    fn run_retire(&self, program: &Path, arg: &str, secret: &[u8; 32]) -> Result<serde_json::Value, String>;
    /// Delete K5's `k2-retire` item.
    fn forget_retire_secret(&self) -> Result<(), String>;
    fn now(&self) -> u64;
}

/// K2's two programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct K2Programs {
    pub daemon: PathBuf,
    pub app: PathBuf,
}

impl K2Programs {
    /// Inside `k2_app` (`K2.app`): the app's `k2` and its bundled daemon.
    pub fn in_bundle(k2_app: &Path) -> K2Programs {
        K2Programs {
            app: k2_app.join("Contents/MacOS/k2"),
            daemon: k2_app.join("Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon"),
        }
    }
}

/// Run the steps once. `Ok(None)`: no import record (no handover here).
pub fn run(k5_home: &Path, sys: &dyn System) -> Result<Option<ImportRecord>, String> {
    let Some(mut rec) = import_record::read(k5_home)? else { return Ok(None) };
    if rec.result == "failed" || !sys.committed() {
        return Ok(Some(rec));
    }
    let save = |r: &ImportRecord| import_record::write(k5_home, r).map_err(|e| format!("the import record: {e}"));
    // 1. Stored.
    if rec.result != "stored" {
        rec.result = "stored".into();
        rec.outcome = "ok".into();
        rec.local_server.moved = true;
        rec.local_server.at = Some(sys.now());
        save(&rec)?;
        sys.audit_commit(&rec);
    }
    // 2. Re-key.
    if rec.vault_key && rec.rekey != rekey::DONE {
        match sys.rekey() {
            Ok(()) => {
                rec.rekey = rekey::DONE.into();
                rec.rekey_error = None;
                save(&rec)?;
            }
            Err(e) => {
                rec.rekey = rekey::PENDING.into();
                rec.rekey_error = Some(e.chars().take(200).collect());
                save(&rec)?;
                // K2's copies stay until the vault no longer opens with them.
                return Ok(Some(rec));
            }
        }
    }
    // 3. K2's copies.
    if rec.k2_copies == copies::REMOVED || rec.k2_copies == copies::KEPT {
        return Ok(Some(rec));
    }
    let Some(k2) = sys.k2_programs() else {
        rec.k2_copies = copies::LEFT.into();
        save(&rec)?;
        return Ok(Some(rec));
    };
    let secret = match sys.retire_secret() {
        Ok(Some(s)) => s,
        Ok(None) => {
            rec.k2_copies = copies::LEFT.into();
            rec.retires = vec![serde_json::json!({"result": "refused", "reason": "no-retire-secret"})];
            save(&rec)?;
            return Ok(Some(rec));
        }
        Err(e) => return Err(format!("the retire secret: {e}")),
    };
    let mut results = Vec::new();
    let mut all_ok = true;
    let mut modes: Vec<(&Path, &str)> = Vec::new();
    if rec.vault_key {
        modes.push((&k2.daemon, RETIRE_VAULT_ARG));
    }
    modes.push((&k2.app, RETIRE_APP_ARG));
    for (program, arg) in modes {
        let out = sys.run_retire(program, arg, &secret).unwrap_or_else(|e| serde_json::json!({"mode": &arg[2..], "result": "error", "detail": e}));
        all_ok &= out.get("result").and_then(|r| r.as_str()) == Some("ok");
        results.push(out);
        if !all_ok {
            break;
        }
    }
    drop(secret);
    rec.retires = results;
    if all_ok {
        sys.forget_retire_secret()?;
        rec.k2_copies = copies::REMOVED.into();
    } else {
        rec.k2_copies = copies::LEFT.into();
    }
    save(&rec)?;
    Ok(Some(rec))
}

/// Run a retire mode: no environment but `HOME` (the user record's) and a
/// plain `PATH` (the mode reads none of it), the secret on stdin, one JSON
/// line back, at most `limit` to finish.
pub fn run_program(program: &Path, arg: &str, secret: &[u8; 32], home: Option<&Path>, limit: std::time::Duration) -> Result<serde_json::Value, String> {
    use std::io::{Read, Write};
    let mut cmd = std::process::Command::new(program);
    cmd.arg(arg).env_clear().env("PATH", "/usr/bin:/bin");
    if let Some(h) = home {
        cmd.env("HOME", h);
    }
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("start {}: {e}", program.display()))?;
    {
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        stdin.write_all(secret).map_err(|e| format!("stdin: {e}"))?;
    }
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{} didn't finish in {}s", program.display(), limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
    let mut out = String::new();
    child.stdout.take().ok_or("no stdout")?.take(64 * 1024).read_to_string(&mut out).map_err(|e| e.to_string())?;
    let line = out.lines().find(|l| l.trim_start().starts_with('{')).ok_or_else(|| "no result line".to_string())?;
    serde_json::from_str(line).map_err(|e| format!("a result line that isn't JSON ({e})"))
}

/// The real system on a Mac, but for the vault (the daemon passes its
/// re-key and audit calls).
#[cfg(target_os = "macos")]
pub struct MacSystem<'a> {
    pub real_home: PathBuf,
    /// Where K2.app is looked for.
    pub k2_app: PathBuf,
    pub vault_service: String,
    pub rekey: &'a (dyn Fn() -> Result<(), String> + Sync),
    pub audit: &'a (dyn Fn(&ImportRecord) + Sync),
}

#[cfg(target_os = "macos")]
impl System for MacSystem<'_> {
    fn committed(&self) -> bool {
        let k5 = crate::paths::k5_home_in(&self.real_home);
        let Ok(real) = std::fs::canonicalize(&k5) else { return false };
        let Ok(Some(m)) = crate::takeover_marker::read_marker_at(&real.join(crate::takeover_marker::MARKER_FILE)) else { return false };
        // The marker's owner is this very daemon program.
        let me = std::env::current_exe().ok().and_then(|e| std::fs::canonicalize(e).ok());
        let owner = std::fs::canonicalize(&m.owner_binary).ok();
        me.is_some() && me == owner
    }
    fn rekey(&self) -> Result<(), String> {
        (self.rekey)()
    }
    fn audit_commit(&self, rec: &ImportRecord) {
        (self.audit)(rec)
    }
    fn k2_programs(&self) -> Option<K2Programs> {
        use super::peer::{developer_id_requirement, CodeCheck, K2_APP_ID, K2_DAEMON_ID};
        let p = K2Programs::in_bundle(&self.k2_app);
        let code = super::mac::code::MacCode;
        let ok = |path: &Path, id: &str| path.is_file() && code.satisfies(path, &developer_id_requirement(id)).unwrap_or(false);
        (ok(&p.daemon, K2_DAEMON_ID) && ok(&p.app, K2_APP_ID)).then_some(p)
    }
    fn retire_secret(&self) -> Result<Option<zeroize::Zeroizing<[u8; 32]>>, String> {
        use crate::keychain_exact::ExactItems;
        let items = crate::macos_keychain_exact::MacItems::default();
        let Some(mut v) = items.read(&self.vault_service, super::receive::K5_RETIRE_ACCOUNT).map_err(|e| e.to_string())? else { return Ok(None) };
        let out = (v.len() == 32).then(|| {
            let mut a = zeroize::Zeroizing::new([0u8; 32]);
            a.copy_from_slice(&v);
            a
        });
        zeroize::Zeroize::zeroize(&mut v);
        Ok(out)
    }
    fn run_retire(&self, program: &Path, arg: &str, secret: &[u8; 32]) -> Result<serde_json::Value, String> {
        run_program(program, arg, secret, Some(&self.real_home), std::time::Duration::from_secs(120))
    }
    fn forget_retire_secret(&self) -> Result<(), String> {
        use crate::keychain_exact::ExactItems;
        crate::macos_keychain_exact::MacItems::default().delete(&self.vault_service, super::receive::K5_RETIRE_ACCOUNT).map_err(|e| e.to_string())
    }
    fn now(&self) -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
}

#[cfg(test)]
#[path = "after_commit_tests.rs"]
mod tests;

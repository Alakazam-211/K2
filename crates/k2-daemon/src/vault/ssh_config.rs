//! The managed ssh config (vault-ssh-passport): so plain `ssh`, `scp`,
//! `rsync`, `git` and ProxyJump use the vault's keys through the passport
//! agent ([`super::passport_agent`]) with no wrapper and no fallback to a
//! key file lying around.
//!
//! What K2 writes, in the daemon user's `~/.ssh`:
//! - `config.d/<cli>-vault.conf`, rewritten whole by K2:
//!   `IdentityAgent <passport agent socket>`, `IdentitiesOnly yes`, and one
//!   `IdentityFile <cli>-vault/<id>` per ssh key in the vault. Each is a
//!   path whose `.pub` K2 writes beside it (public halves only) and whose
//!   private file never exists: ssh offers the key only through the agent
//!   (which lists a process its own agent's keys only); another agent's
//!   key has no agent entry for it and no file, so ssh skips it silently.
//!   No default `~/.ssh/id_*` is tried once an `IdentityFile` is set.
//! - one line at the top of `~/.ssh/config`: `Include config.d/<cli>-vault.conf`
//!   (with a comment line above it), added once; nothing else in that
//!   file is ever changed. A config that is a link is left alone (status
//!   says to add the line by hand).
//!
//! When ([`decide`]):
//! - `auto` (the default): on for an agent's own environment, a Linux
//!   server: Linux, no display manager enabled (`display-manager.service`)
//!   and no display in the daemon's environment. Off on macOS, Windows and
//!   a Linux desktop: a person's computer.
//! - `on`: a person turned it on (`k2 vault ssh-config on`, people only). On
//!   a person's computer the block applies only inside K2's sessions and
//!   job runs (`Match exec` on `$K2_PASSPORT_AGENT`, which every new
//!   session and run gets), so the person's own terminal keeps their own
//!   keys and agent. Never silent: only that command turns it on there.
//! - `off`: never; K2 removes its file, its stubs and its Include line.
//!
//! Re-made at vault boot, on the minute tick and after `ssh-key new` /
//! `import`, only in a daemon that booted its vault (never in a test run).

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use k2_core::brand::CLI_NAME;
use k2_core::product_name;
use serde::{Deserialize, Serialize};

/// The env every new session and job run gets: the passport agent's
/// socket (the person's-computer block matches on it).
pub use super::spawn::PASSPORT_AGENT_ENV;

/// The owner's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Auto,
    On,
    Off,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "auto" => Some(Mode::Auto),
            "on" => Some(Mode::On),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::On => "on",
            Mode::Off => "off",
        }
    }
}

/// What kind of computer this is, as [`decide`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Facts {
    pub linux: bool,
    pub display_manager: bool,
    pub display_env: bool,
}

impl Facts {
    /// An agent's own environment: a Linux server.
    pub fn agents_own(&self) -> bool {
        self.linux && !self.display_manager && !self.display_env
    }

    pub fn here() -> Facts {
        let env = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        Facts {
            linux: cfg!(target_os = "linux"),
            display_manager: Path::new("/etc/systemd/system/display-manager.service").exists(),
            display_env: env("DISPLAY") || env("WAYLAND_DISPLAY"),
        }
    }
}

/// How the block applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Every ssh of this user (an agent's own environment).
    Everything,
    /// Only inside K2's sessions and job runs (a person's computer).
    K2Sessions,
}

/// On or off, how, and why (status says it).
pub fn decide(mode: Mode, f: Facts) -> (Option<Reach>, &'static str) {
    match (mode, f.agents_own()) {
        (Mode::Off, _) => (None, "off: a person turned it off"),
        (Mode::Auto, true) => (Some(Reach::Everything), "on: this is an agent's own environment (a Linux server with no display)"),
        (Mode::Auto, false) => (None, concat!("off: this looks like a person's computer; a person can turn it on for ", product_name!(), "'s sessions with ssh-config on")),
        (Mode::On, true) => (Some(Reach::Everything), "on: a person turned it on (an agent's own environment: every ssh of this user)"),
        (Mode::On, false) => (Some(Reach::K2Sessions), concat!("on: a person turned it on (a person's computer: inside ", product_name!(), "'s sessions and job runs only)")),
    }
}

pub fn conf_name() -> String {
    format!("{CLI_NAME}-vault.conf")
}

pub fn stub_dir_name() -> String {
    format!("{CLI_NAME}-vault")
}

/// The two lines K2 puts at the top of `~/.ssh/config`.
pub fn include_lines() -> String {
    format!("# Added by {}: keys from the vault ({CLI_NAME} vault ssh-config). Keep this first.\nInclude config.d/{}\n", k2_core::brand::PRODUCT_NAME, conf_name())
}

/// `config` with K2's Include at the top (`None`: already there).
pub fn with_include(config: &str) -> Option<String> {
    let line = format!("Include config.d/{}", conf_name());
    if config.lines().any(|l| l.trim() == line) {
        return None;
    }
    Some(format!("{}{config}", include_lines()))
}

/// `config` without K2's two lines (exactly them; nothing else).
pub fn without_include(config: &str) -> String {
    config.replacen(&include_lines(), "", 1)
}

fn quote(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

/// The managed file's text.
pub fn render(sock: &Path, stubs: &[PathBuf], reach: Reach) -> String {
    let mut s = format!(
        "# Managed by {}: do not edit, it is rewritten ({CLI_NAME} vault ssh-config).\n# The vault's ssh keys sign through the passport agent; no key file is used.\n",
        k2_core::brand::PRODUCT_NAME
    );
    match reach {
        Reach::Everything => s.push_str("Host *\n"),
        // No nested quotes or braces (ssh's own parsing of the line): unset,
        // the test is `x != x`, false; a path with a space fails closed.
        Reach::K2Sessions => s.push_str(&format!("Match exec \"test x${PASSPORT_AGENT_ENV} != x\"\n")),
    }
    s.push_str(&format!("    IdentityAgent {}\n    IdentitiesOnly yes\n", quote(sock)));
    for st in stubs {
        s.push_str(&format!("    IdentityFile {}\n", quote(st)));
    }
    s
}

/// The stub path of a key: 16 hex chars of its public blob's SHA-256.
pub fn stub_name(blob: &[u8]) -> String {
    k2_vault::crypto::hex(&k2_vault::crypto::sha256(blob)[..8])
}

fn is_stub_file(name: &str) -> bool {
    name.strip_suffix(".pub").is_some_and(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn write_atomic(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "a link; left alone"));
    }
    if std::fs::read_to_string(path).is_ok_and(|t| t == text) {
        return Ok(());
    }
    let tmp = path.with_extension(format!("k2tmp-{}", k2_vault::crypto::base62(6)));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, path)
}

fn private_dir(d: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(d) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "not a folder")),
        Err(_) => {
            std::fs::create_dir_all(d)?;
            std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700))
        }
    }
}

/// What [`apply`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub on: bool,
    pub file: String,
    pub included: bool,
    pub keys: usize,
    /// Something it couldn't do (the config is a link, a folder isn't
    /// one), said plainly.
    pub problem: Option<String>,
}

/// Write (or remove) K2's file, stubs and Include line in `ssh_dir`.
/// `keys`: public blobs; `reach: None` removes.
pub fn apply(ssh_dir: &Path, sock: Option<&Path>, keys: &[Vec<u8>], reach: Option<Reach>) -> Applied {
    let conf = ssh_dir.join("config.d").join(conf_name());
    let stubs = ssh_dir.join(stub_dir_name());
    let config = ssh_dir.join("config");
    let mut out = Applied { file: conf.display().to_string(), ..Default::default() };
    let (Some(reach), Some(sock)) = (reach, sock) else {
        let _ = std::fs::remove_file(&conf);
        for e in std::fs::read_dir(&stubs).into_iter().flatten().flatten() {
            if e.file_name().to_str().is_some_and(is_stub_file) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let _ = std::fs::remove_dir(&stubs);
        if let Ok(t) = std::fs::read_to_string(&config) {
            let t2 = without_include(&t);
            if t2 != t {
                if let Err(e) = write_atomic(&config, &t2, 0o600) {
                    out.problem = Some(format!("couldn't take {}'s Include line out of {}: {e}", k2_core::brand::PRODUCT_NAME, config.display()));
                }
            }
        }
        return out;
    };
    let r = (|| -> std::io::Result<Applied> {
        private_dir(ssh_dir)?;
        private_dir(&ssh_dir.join("config.d"))?;
        private_dir(&stubs)?;
        let mut paths = vec![];
        let mut wanted = vec![];
        for blob in keys {
            let name = stub_name(blob);
            let Some((line, _fp)) = k2_vault::ssh_agent::public_line_of_blob(blob, &format!("{} vault", k2_core::brand::PRODUCT_NAME)) else { continue };
            write_atomic(&stubs.join(format!("{name}.pub")), &format!("{line}\n"), 0o644)?;
            wanted.push(format!("{name}.pub"));
            paths.push(stubs.join(&name));
        }
        for e in std::fs::read_dir(&stubs).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if is_stub_file(&n) && !wanted.contains(&n) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        write_atomic(&conf, &render(sock, &paths, reach), 0o600)?;
        let mut a = Applied { on: true, file: conf.display().to_string(), keys: paths.len(), ..Default::default() };
        match std::fs::symlink_metadata(&config) {
            Ok(m) if m.file_type().is_symlink() => {
                a.problem = Some(format!("{} is a link, so {} left it alone: add this line at its top yourself: Include config.d/{}", config.display(), k2_core::brand::PRODUCT_NAME, conf_name()));
            }
            Ok(_) => {
                let t = std::fs::read_to_string(&config)?;
                if let Some(t2) = with_include(&t) {
                    write_atomic(&config, &t2, 0o600)?;
                }
                a.included = true;
            }
            Err(_) => {
                write_atomic(&config, &include_lines(), 0o600)?;
                a.included = true;
            }
        }
        Ok(a)
    })();
    r.unwrap_or_else(|e| Applied { problem: Some(format!("couldn't write {}: {e}", ssh_dir.display())), ..out })
}

// ── the daemon's side ───────────────────────────────────────────────

fn mode_path(home: &Path) -> PathBuf {
    home.join("ssh-config.json")
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    mode: Mode,
}

/// The owner's choice (`auto` when never set or unreadable).
pub fn mode(home: &Path) -> Mode {
    std::fs::read(mode_path(home)).ok().and_then(|b| serde_json::from_slice::<Stored>(&b).ok()).map(|s| s.mode).unwrap_or_default()
}

pub fn set_mode(home: &Path, m: Mode) -> std::io::Result<()> {
    let text = serde_json::to_string(&Stored { mode: m }).map_err(std::io::Error::other)?;
    write_atomic(&mode_path(home), &text, 0o600)
}

fn ssh_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".ssh"))
}

/// Status, and the file brought up to date: only in a daemon that booted
/// its vault (`boot_home`), never in a test run.
pub fn refresh(vault: &k2_vault::LocalVault) -> Option<(Mode, &'static str, Applied)> {
    let home = super::boot_home()?;
    let dir = ssh_dir()?;
    let m = mode(&home);
    let (reach, why) = decide(m, Facts::here());
    let keys: Vec<Vec<u8>> = vault.ssh_public_blobs().unwrap_or_default().into_iter().map(|(_, b)| b).collect();
    let sock = super::passport_agent::socket_path();
    let a = apply(&dir, sock.as_deref(), &keys, reach);
    if let Some(p) = &a.problem {
        k2_core::log_debug!("[vault] ssh config: {p}");
    }
    Some((m, why, a))
}

#[cfg(test)]
#[path = "ssh_config_tests.rs"]
mod tests;

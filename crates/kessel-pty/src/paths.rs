//! Paths. Everything resolves from the state home the owner passes in
//! (the binary reads it from its environment; see [`crate::cli`]), never
//! from a literal path under the user's home directory.

use std::path::{Path, PathBuf};

use crate::names::Names;

/// macOS `sun_path` holds 104 bytes including the NUL; Linux 108. Use the
/// smaller one everywhere so behaviour matches across OSes.
pub const SUN_PATH_MAX: usize = 103;

#[derive(Debug, Clone, PartialEq, Eq)]
/// Where a host's files are, for one state home.
pub struct Paths {
    /// The names of this host family (the short socket prefix here; the
    /// client and server take the rest from here too).
    pub names: Names,
    /// The state home.
    pub home: PathBuf,
    /// `<home>/run/ptyd` (0700).
    pub dir: PathBuf,
    /// The control socket. `<dir>/ctl.sock`, or the short fallback
    /// `<tmpdir>/<short_sock_prefix><hash>/ctl.sock`.
    pub sock: PathBuf,
    /// Written only when `sock` is the short fallback.
    pub endpoint_file: PathBuf,
    /// The 0600 key file (a fresh one per host instance).
    pub key: PathBuf,
    /// The lock file (holds the running host's pid).
    pub lock: PathBuf,
    /// The host's log (`<home>/logs/ptyd.log`, rotated at 8 MiB).
    pub log: PathBuf,
}

fn hash12(home: &Path) -> String {
    let h = crate::auth::sha256_hex(home.as_os_str().to_string_lossy().as_bytes());
    h[..12].to_string()
}

impl Paths {
    /// Resolve every path for a state home. `tmpdir` is the short-path base
    /// used when `<home>/run/ptyd/ctl.sock` would not fit in `sun_path`.
    pub fn resolve(home: &Path, tmpdir: &Path, names: &Names) -> Paths {
        let dir = home.join("run").join("ptyd");
        let default_sock = dir.join("ctl.sock");
        let sock = if default_sock.as_os_str().len() > SUN_PATH_MAX {
            tmpdir.join(format!("{}{}", names.short_sock_prefix, hash12(home))).join("ctl.sock")
        } else {
            default_sock
        };
        Paths {
            names: *names,
            endpoint_file: dir.join("endpoint"),
            key: dir.join("key"),
            lock: dir.join("lock"),
            log: home.join("logs").join("ptyd.log"),
            home: home.to_path_buf(),
            dir,
            sock,
        }
    }

    /// Resolve with `$TMPDIR` (or `/tmp`) as the short-path base.
    pub fn from_home(home: &Path, names: &Names) -> Paths {
        let tmp = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        Paths::resolve(home, &tmp, names)
    }

    /// For clients: the socket ptyd actually listens on. The endpoint file
    /// (written by ptyd when it used the fallback) wins over the computed
    /// default, so a client with a different `$TMPDIR` still finds it.
    pub fn client_sock(&self) -> PathBuf {
        match std::fs::read_to_string(&self.endpoint_file) {
            Ok(s) if !s.trim().is_empty() => PathBuf::from(s.trim()),
            _ => self.sock.clone(),
        }
    }

    /// `true` when the socket is the short fallback under the temp dir.
    pub fn uses_fallback(&self) -> bool {
        self.sock.parent() != Some(self.dir.as_path())
    }

    /// Every socket a client should try, in order, when the home was
    /// moved from `previous` (for example a state directory renamed, the
    /// old name left as a link). A host started before the move keeps
    /// its socket under the hash of the OLD home's path; one started after
    /// is under the new one's. First the endpoint file's answer, then this
    /// home's socket, then each previous home's (its short socket under
    /// the same base, and its default path). No repeats.
    pub fn client_socks(&self, previous: &[PathBuf]) -> Vec<PathBuf> {
        let mut out = vec![self.client_sock(), self.sock.clone()];
        let base = if self.uses_fallback() {
            self.sock.parent().and_then(Path::parent).map(Path::to_path_buf)
        } else {
            None
        }
        .unwrap_or_else(std::env::temp_dir);
        for prev in previous {
            out.push(base.join(format!("{}{}", self.names.short_sock_prefix, hash12(prev))).join("ctl.sock"));
            out.push(prev.join("run").join("ptyd").join("ctl.sock"));
        }
        let mut seen = std::collections::HashSet::new();
        out.retain(|p| seen.insert(p.clone()));
        out
    }

    /// The first of [`Paths::client_socks`] that exists, else
    /// [`Paths::client_sock`].
    pub fn live_client_sock(&self, previous: &[PathBuf]) -> PathBuf {
        self.client_socks(previous).into_iter().find(|p| p.exists()).unwrap_or_else(|| self.client_sock())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: Names = Names::KESSEL;

    #[test]
    fn short_home_uses_run_ptyd() {
        let p = Paths::resolve(Path::new("/home/a/state"), Path::new("/tmp"), &N);
        assert_eq!(p.sock, Path::new("/home/a/state/run/ptyd/ctl.sock"));
        assert_eq!(p.key, Path::new("/home/a/state/run/ptyd/key"));
        assert_eq!(p.log, Path::new("/home/a/state/logs/ptyd.log"));
        assert!(!p.uses_fallback());
    }

    #[test]
    fn long_home_falls_back_to_a_short_hashed_path() {
        let home = PathBuf::from(format!("/var/folders/{}/T/.tmpXYZ/home/state", "x".repeat(80)));
        let p = Paths::resolve(&home, Path::new("/tmp"), &N);
        assert!(p.uses_fallback());
        assert!(p.sock.as_os_str().len() <= SUN_PATH_MAX, "{:?}", p.sock);
        assert!(p.sock.starts_with("/tmp"));
        let dir = p.sock.parent().and_then(Path::file_name).map(|d| d.to_string_lossy().into_owned());
        assert!(dir.as_deref().is_some_and(|d| d.starts_with(N.short_sock_prefix)), "{:?}", p.sock);
        // Deterministic per home, different across homes.
        assert_eq!(p.sock, Paths::resolve(&home, Path::new("/tmp"), &N).sock);
        let other = Paths::resolve(&home.join("b"), Path::new("/tmp"), &N);
        assert_ne!(p.sock, other.sock);
    }

    /// A moved home: a host started under the old home's path hash is
    /// still found from the new home (the new hash alone misses it), and
    /// the new home's own socket is tried first.
    #[test]
    fn a_moved_home_tries_both_hashes() {
        let long = "x".repeat(80);
        let old = PathBuf::from(format!("/var/folders/{long}/T/u/old"));
        let new = PathBuf::from(format!("/var/folders/{long}/T/u/new"));
        let tmp = Path::new("/tmp");
        let p = Paths::resolve(&new, tmp, &N);
        assert!(p.uses_fallback());
        let old_sock = Paths::resolve(&old, tmp, &N).sock;
        assert_ne!(old_sock, p.sock, "the two homes hash apart");
        let socks = p.client_socks(std::slice::from_ref(&old));
        assert_eq!(socks[0], p.sock, "this home's socket first (no endpoint file)");
        assert!(socks.contains(&old_sock), "{socks:?}");
        assert_eq!(p.client_socks(&[]), vec![p.sock.clone()], "no move: only this home's");

        // On disk: only the old hash's socket exists, and it is the one found.
        let base = std::env::temp_dir().join(format!("kpty-moved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let newh = base.join(&long).join("new");
        let oldh = base.join(&long).join("old");
        let tmpd = base.join("t");
        let pn = Paths::resolve(&newh, &tmpd, &N);
        assert!(pn.uses_fallback());
        let po = Paths::resolve(&oldh, &tmpd, &N);
        std::fs::create_dir_all(po.sock.parent().unwrap()).unwrap();
        std::fs::write(&po.sock, b"").unwrap();
        assert_eq!(pn.live_client_sock(std::slice::from_ref(&oldh)), po.sock);
        assert_eq!(pn.live_client_sock(&[]), pn.sock, "without the old home only the new hash is tried");
        std::fs::remove_dir_all(&base).unwrap();
    }
}

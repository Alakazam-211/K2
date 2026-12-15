//! What a host and its clients are called.
//!
//! These are the only names the host's runtime contract uses: the program
//! name in its log and messages, the environment variables it reads, the
//! short socket directory, the client name in `hello` and the tag on a
//! self-upgrade's state. [`Names::KESSEL`] is this crate's own set (the
//! `kessel-ptyd` binary). A program that already ships a host under other
//! names passes those instead, so the hosts it has running keep working
//! with new code and a self-upgrade can hand over to the new image.
//!
//! Names are explicit everywhere: [`crate::paths::Paths`] carries them, and
//! every client and server entry point takes them from there or as an
//! argument. Nothing falls back to a default set.

/// The names one host family uses. All fields are fixed strings, so a
/// `Names` is a `const` and copies freely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Names {
    /// The host program: log lines, error messages, `--version` and the
    /// `argv[0]` of a self-upgrade exec.
    pub program: &'static str,
    /// The `client` field of `hello`. Informational: the host doesn't
    /// check it and it isn't part of the MAC.
    pub client: &'static str,
    /// The environment variable that holds the absolute state home.
    pub home_env: &'static str,
    /// The prefix of the host's other environment variables:
    /// `<prefix>ORPHAN_SECS`, and in debug builds the test knobs
    /// `<prefix>TEST_ORPHAN_MS`, `<prefix>TEST_IDLE_SECS`,
    /// `<prefix>TEST_VERSION` and `<prefix>TEST_FAIL_EXEC`.
    pub env_prefix: &'static str,
    /// The directory name prefix of the short socket fallback,
    /// `<tmpdir>/<prefix><hash>/ctl.sock`, used when the socket under the
    /// state home would not fit in `sun_path`.
    pub short_sock_prefix: &'static str,
    /// The first 8 bytes of a self-upgrade's state. An image only takes
    /// over state with its own tag.
    pub state_magic: [u8; 8],
}

/// Environment variables the host always inherits (besides `LC_*`, its
/// [`Names::home_env`] and `<prefix>ORPHAN_SECS`). Everything else is
/// cleared when it is launched and when it execs a new image of itself.
pub const BASE_ENV: &[&str] = &["HOME", "USER", "LOGNAME", "PATH", "LANG", "TMPDIR", "XDG_RUNTIME_DIR"];

impl Names {
    /// `kessel-ptyd`'s own names.
    pub const KESSEL: Names = Names {
        program: "kessel-ptyd",
        client: "kessel-pty",
        home_env: "KESSEL_PTY_HOME",
        env_prefix: "KESSEL_PTY_",
        short_sock_prefix: "kpty-",
        state_magic: *b"KPTYDST1",
    };

    /// `<prefix><suffix>`: one of the host's own variables.
    pub fn var(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.env_prefix)
    }

    /// The variable holding the orphan timeout in seconds.
    pub fn orphan_env(&self) -> String {
        self.var("ORPHAN_SECS")
    }

    /// True for the environment variables the host may inherit: the
    /// [`BASE_ENV`] list, `LC_*`, the home variable and the orphan timeout.
    pub fn env_allowed(&self, name: &str) -> bool {
        BASE_ENV.contains(&name) || name.starts_with("LC_") || name == self.home_env || name == self.orphan_env()
    }

    /// The allowlist as names (without the `LC_*` family).
    pub fn env_allowlist(&self) -> Vec<String> {
        let mut v: Vec<String> = BASE_ENV.iter().map(|s| s.to_string()).collect();
        v.push(self.home_env.to_string());
        v.push(self.orphan_env());
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_allowlist_is_the_base_list_home_and_orphan_timeout() {
        let n = Names::KESSEL;
        for ok in ["HOME", "PATH", "TMPDIR", "LC_ALL", "KESSEL_PTY_HOME", "KESSEL_PTY_ORPHAN_SECS"] {
            assert!(n.env_allowed(ok), "{ok}");
        }
        for bad in ["NOTIFY_SOCKET", "LISTEN_FDS", "LISTEN_PID", "KESSEL_PTY_TEST_ORPHAN_MS", "KESSEL_PTY_TEST_VERSION", "SSH_AUTH_SOCK", "TOKEN"] {
            assert!(!n.env_allowed(bad), "{bad}");
        }
        assert_eq!(n.env_allowlist().len(), BASE_ENV.len() + 2);
    }

    /// `kessel-ptyd`'s names carry no other product's name, so its runtime
    /// files and messages can't be confused with an embedder's host.
    #[test]
    fn kessel_names_are_their_own() {
        let n = Names::KESSEL;
        let magic = String::from_utf8_lossy(&n.state_magic).into_owned();
        for s in [n.program, n.client, n.home_env, n.env_prefix, n.short_sock_prefix, magic.as_str()] {
            let lower = s.to_ascii_lowercase();
            assert!(lower.starts_with("kessel") || lower.starts_with("kpty"), "{s}");
        }
    }
}

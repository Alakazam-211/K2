//! The server login (protocol 25, `namespaces.login`,
//! `prd-agent-toolchains-v1` §5): the server user's own password, the
//! owner's sudo rule, and the server-wide "Agents can use sudo without a
//! password" drop-in.
//!
//! - `login set-password`: stdin is the new password (one line, see
//!   [`password_ok`]). The helper sets it for the daemon's user only (never
//!   root, never anyone else) with `chpasswd`. The daemon generates it and
//!   keeps it only in the owner's vault (`server_login`). Never in argv,
//!   never in the audit line, never in a log.
//! - `login sudo-rule on|off`: [`OWNER_RULE_PATH`], the user's own sudo
//!   with its password and no remembered ticket ([`owner_rule`]).
//! - `login nopasswd on|off`: [`NOPASSWD_PATH`], the owner's server-wide
//!   switch ([`nopasswd_rule`]). Off removes only that file; a drop-in K5
//!   didn't write is never touched (status reports it).
//! - `login status`: [`Status`].
//!
//! **Order.** sudo reads `/etc/sudoers.d` in name order and the last
//! matching rule wins. So the password rule sorts FIRST of all
//! ([`OWNER_RULE_PATH`], `00-k2-…`): every NOPASSWD rule after it wins over
//! it, whether K5's switch ([`NOPASSWD_PATH`], `k2-agents-…`), a drop-in
//! written outside K5 (hosted boxes' `50-k2-customer-sudo`), or the
//! helper's own rule (`k2-root-helper`, NOPASSWD for the helper only). So
//! adding the owner's password rule never takes away a no-password sudo a
//! box already had, and never shadows the helper. [`ORDER_OK`] pins this.
//!
//! Every file is written to a temporary name in the folder, checked with
//! `visudo -c -q -f`, made root:root 0440, then renamed. A failed check
//! leaves no file behind.

use crate::paths::SUDOERS_PATH;

/// The owner's own sudo rule (password, no ticket).
pub const OWNER_RULE_PATH: &str = "/etc/sudoers.d/00-k2-owner-sudo";
/// "Agents can use sudo without a password".
pub const NOPASSWD_PATH: &str = "/etc/sudoers.d/k2-agents-nopasswd";
/// The folder.
pub const SUDOERS_D: &str = "/etc/sudoers.d";
/// The sudoers files' mode.
pub const MODE: u32 = 0o440;
/// `chpasswd`.
pub const CHPASSWD: &str = "/usr/sbin/chpasswd";
/// `passwd -S <user>` (whether a password is set).
pub const PASSWD: &str = "/usr/bin/passwd";
/// `set-password`'s stdin.
pub const PASSWORD_STDIN_CAP: usize = 256;
/// The shortest password the helper sets.
pub const PASSWORD_MIN: usize = 16;
/// The longest.
pub const PASSWORD_MAX: usize = 128;
/// The most `/etc/sudoers.d` files status reads, and how much of each.
pub const STATUS_MAX_FILES: usize = 128;
pub const STATUS_MAX_FILE_BYTES: usize = 64 * 1024;

/// The three files sort in the order the rules need (see the module doc).
pub const ORDER_OK: bool = const_lt(OWNER_RULE_PATH.as_bytes(), NOPASSWD_PATH.as_bytes()) && const_lt(NOPASSWD_PATH.as_bytes(), SUDOERS_PATH.as_bytes());

const fn const_lt(a: &[u8], b: &[u8]) -> bool {
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

const _: () = assert!(ORDER_OK, "sudoers.d names must sort owner rule < nopasswd < helper rule");
const _: () = assert!(const_lt(OWNER_RULE_PATH.as_bytes(), b"/etc/sudoers.d/01"), "the password rule sorts before every numbered drop-in from 01");

/// A password the helper sets: printable ASCII (no space), no `:` (chpasswd's
/// separator), [`PASSWORD_MIN`]..=[`PASSWORD_MAX`] long.
pub fn password_ok(pw: &str) -> bool {
    (PASSWORD_MIN..=PASSWORD_MAX).contains(&pw.len()) && pw.bytes().all(|b| b.is_ascii_graphic() && b != b':')
}

/// `set-password`'s stdin: the password, an optional trailing newline.
pub fn read_password(stdin: &[u8]) -> Result<String, &'static str> {
    if stdin.len() > PASSWORD_STDIN_CAP {
        return Err("too long");
    }
    let s = std::str::from_utf8(stdin).map_err(|_| "not text")?;
    let s = s.strip_suffix('\n').unwrap_or(s);
    if !password_ok(s) {
        return Err("not a password the helper sets (16-128 printable characters, no spaces or colons)");
    }
    Ok(s.to_string())
}

/// A user name a sudoers line may carry (the daemon's, from daemon.toml).
pub fn user_ok(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 32
        && u != "root"
        && u.bytes().next().is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && u.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// The owner rule's bytes.
pub fn owner_rule(user: &str) -> String {
    format!(
        "# Written by the root helper (login sudo-rule on). Do not edit: it is rewritten.\n\
         # {user}'s own sudo, with the server login's password (kept in the owner's vault).\n\
         # No remembered ticket: agents run as {user} too, so a password typed once\n\
         # must not let a later sudo in the same terminal pass without it.\n\
         Defaults:{user} timestamp_timeout=0\n\
         {user} ALL=(ALL:ALL) ALL\n"
    )
}

/// The switch's bytes.
pub fn nopasswd_rule(user: &str) -> String {
    format!(
        "# Written by the root helper (login nopasswd on): the owner turned on\n\
         # \"Agents can use sudo without a password\". Turning it off removes this file.\n\
         {user} ALL=(ALL:ALL) NOPASSWD:ALL\n"
    )
}

/// Does this sudoers text give `user` NOPASSWD for everything? (Status's
/// "on (set outside K5)".) Reads plain user lines only: `user ALL=(…)
/// NOPASSWD: ALL` or `NOPASSWD:ALL`, comments and `Defaults` skipped.
pub fn grants_nopasswd_all(text: &str, user: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        if l.starts_with('#') || l.starts_with("Defaults") {
            return false;
        }
        let mut words = l.split_whitespace();
        if words.next() != Some(user) {
            return false;
        }
        let rest: String = words.collect::<Vec<_>>().join(" ");
        let compact: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
        compact.ends_with("NOPASSWD:ALL")
    })
}

/// `login sudo-rule` / `login nopasswd`'s word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnOff {
    On,
    Off,
}

impl OnOff {
    pub fn word(self) -> &'static str {
        match self {
            OnOff::On => "on",
            OnOff::Off => "off",
        }
    }
    fn parse(w: &str) -> Option<Self> {
        match w {
            "on" => Some(OnOff::On),
            "off" => Some(OnOff::Off),
            _ => None,
        }
    }
}

/// The verbs after `login`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginVerb {
    SetPassword,
    SudoRule(OnOff),
    Nopasswd(OnOff),
    Status,
}

impl LoginVerb {
    pub fn parse(rest: &[&str]) -> Option<Self> {
        Some(match rest {
            ["set-password"] => LoginVerb::SetPassword,
            ["sudo-rule", w] => LoginVerb::SudoRule(OnOff::parse(w)?),
            ["nopasswd", w] => LoginVerb::Nopasswd(OnOff::parse(w)?),
            ["status"] => LoginVerb::Status,
            _ => return None,
        })
    }

    pub fn tail(&self) -> Vec<String> {
        match self {
            LoginVerb::SetPassword => vec!["set-password".into()],
            LoginVerb::SudoRule(w) => vec!["sudo-rule".into(), w.word().into()],
            LoginVerb::Nopasswd(w) => vec!["nopasswd".into(), w.word().into()],
            LoginVerb::Status => vec!["status".into()],
        }
    }

    /// The daemon's only.
    pub fn class(&self) -> crate::verbs::Class {
        crate::verbs::Class::Daemon
    }

    pub fn stdin_cap(&self) -> Option<usize> {
        matches!(self, LoginVerb::SetPassword).then_some(PASSWORD_STDIN_CAP)
    }

    pub fn reads_only(&self) -> bool {
        matches!(self, LoginVerb::Status)
    }

    pub fn catalog() -> Vec<Self> {
        vec![
            LoginVerb::SetPassword,
            LoginVerb::SudoRule(OnOff::On),
            LoginVerb::SudoRule(OnOff::Off),
            LoginVerb::Nopasswd(OnOff::On),
            LoginVerb::Nopasswd(OnOff::Off),
            LoginVerb::Status,
        ]
    }
}

/// `login status`'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Status {
    pub user: String,
    /// `passwd -S` says the user has a usable password.
    pub password_set: bool,
    /// [`OWNER_RULE_PATH`] is there.
    pub sudo_rule: bool,
    /// [`NOPASSWD_PATH`] is there (K5's switch).
    pub nopasswd: bool,
    /// Other `/etc/sudoers.d` files (not K5's) that give the user
    /// NOPASSWD for everything: "on (set outside K5)".
    #[serde(default)]
    pub nopasswd_outside: Vec<String>,
    /// What sudo itself says (`sudo -n -l -U <user>`, run as root): the
    /// last rule letting the user run ALL as root has NOPASSWD
    /// ([`sudo_l_nopasswd_all`]). Catches what the file reading can't (a
    /// group rule, `/etc/sudoers` includes, rule order). `None`: sudo's
    /// answer couldn't be read (an older helper sends none).
    #[serde(default)]
    pub sudo_l_nopasswd_all: Option<bool>,
}

/// `sudo -l -U <user>`'s text → may the user run ALL as root without a
/// password? `Some(false)` when sudo lists no such rule (or the user may
/// not run sudo), `None` when the text isn't sudo's list. sudo uses the
/// last matching rule, and lists rules in that order, so the LAST rule
/// whose commands include `ALL` (run as `ALL` or `root`) decides; a
/// `NOPASSWD:` / `PASSWD:` tag carries on to the commands after it on its
/// line, as in sudoers.
pub fn sudo_l_nopasswd_all(text: &str) -> Option<bool> {
    if text.lines().any(|l| l.contains("is not allowed to run sudo")) {
        return Some(false);
    }
    let mut lines = text.lines();
    lines.by_ref().find(|l| l.contains("may run the following commands"))?;
    let mut last: Option<bool> = None;
    for l in lines {
        if !l.starts_with(char::is_whitespace) || l.trim().is_empty() {
            break;
        }
        let mut rest = l.trim();
        // `(runas[ : group])`: the commands run as root only for ALL or root.
        let mut as_root = true;
        if let Some(r) = rest.strip_prefix('(') {
            let Some((runas, after)) = r.split_once(')') else { continue };
            let user = runas.split(':').next().unwrap_or("").trim();
            as_root = matches!(user, "ALL" | "root" | "");
            rest = after.trim();
        }
        let mut nopasswd = false;
        for item in rest.split(',') {
            let mut words: Vec<&str> = item.split_whitespace().collect();
            // Leading tags: `NOPASSWD:`, `PASSWD:`, `SETENV:`, … (a tag may
            // be glued to the command: `NOPASSWD:ALL`).
            let mut cmd = String::new();
            while let Some(w) = words.first().copied() {
                match w.split_once(':') {
                    Some((tag, after)) if !tag.is_empty() && tag.chars().all(|c| c.is_ascii_uppercase() || c == '_') => {
                        match tag {
                            "NOPASSWD" => nopasswd = true,
                            "PASSWD" => nopasswd = false,
                            _ => {}
                        }
                        words.remove(0);
                        if !after.is_empty() {
                            words.insert(0, after);
                        }
                    }
                    _ => {
                        cmd = words.join(" ");
                        break;
                    }
                }
            }
            if as_root && cmd == "ALL" {
                last = Some(nopasswd);
            }
        }
    }
    Some(last.unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbs_round_trip() {
        for v in LoginVerb::catalog() {
            let t = v.tail();
            let r: Vec<&str> = t.iter().map(String::as_str).collect();
            assert_eq!(LoginVerb::parse(&r), Some(v));
        }
        assert_eq!(LoginVerb::parse(&["nopasswd", "maybe"]), None);
        assert_eq!(LoginVerb::parse(&["set-password", "hunter2hunter2hunter2"]), None, "never a password on argv");
    }

    #[test]
    fn passwords() {
        assert!(password_ok("Abcdefgh12345678"));
        assert!(!password_ok("short"));
        assert!(!password_ok("has space in it 123"));
        assert!(!password_ok("colon:breaks:chpasswd"));
        assert!(!password_ok(&"a".repeat(PASSWORD_MAX + 1)));
        assert_eq!(read_password(b"Abcdefgh12345678\n"), Ok("Abcdefgh12345678".into()));
        assert!(read_password(b"Abcdefgh12345678\nk2:x").is_err(), "one line only");
    }

    #[test]
    fn users() {
        assert!(user_ok("k2"));
        assert!(!user_ok("root"));
        assert!(!user_ok("ALL"));
        assert!(!user_ok("a b"));
        assert!(!user_ok("%sudo"));
    }

    #[test]
    fn rules_are_exactly_what_the_prd_says() {
        assert!(owner_rule("k2").ends_with("Defaults:k2 timestamp_timeout=0\nk2 ALL=(ALL:ALL) ALL\n"));
        assert!(nopasswd_rule("k2").ends_with("\nk2 ALL=(ALL:ALL) NOPASSWD:ALL\n"));
        assert!(grants_nopasswd_all(&nopasswd_rule("k2"), "k2"));
        assert!(!grants_nopasswd_all(&owner_rule("k2"), "k2"));
    }

    #[test]
    fn outside_drop_ins_are_recognised() {
        assert!(grants_nopasswd_all("k2 ALL=(ALL) NOPASSWD:ALL\n", "k2"));
        assert!(grants_nopasswd_all("k2   ALL=(ALL:ALL)  NOPASSWD: ALL\n", "k2"));
        assert!(!grants_nopasswd_all("# k2 ALL=(ALL) NOPASSWD:ALL\n", "k2"));
        assert!(!grants_nopasswd_all("k2 ALL=(root) NOPASSWD: /usr/local/libexec/k2-root-helper\n", "k2"));
        assert!(!grants_nopasswd_all("bob ALL=(ALL) NOPASSWD:ALL\n", "k2"));
        assert!(!grants_nopasswd_all("k22 ALL=(ALL) NOPASSWD:ALL\n", "k2"));
    }

    const SUDO_L_HEAD: &str = "Matching Defaults entries for k2 on box:\n    env_reset, mail_badpass, secure_path=/usr/local/sbin\\:/usr/bin\n\nUser k2 may run the following commands on box:\n";

    fn l(rules: &str) -> Option<bool> {
        sudo_l_nopasswd_all(&format!("{SUDO_L_HEAD}{rules}"))
    }

    #[test]
    fn sudo_l_is_read_as_sudo_decides() {
        // K5's own order: the password rule, then the switch, then the helper.
        assert_eq!(l("    (ALL : ALL) ALL\n    (ALL : ALL) NOPASSWD: ALL\n    (root) NOPASSWD: /usr/local/libexec/k2-root-helper\n"), Some(true));
        // A group rule (no file names the user): only sudo -l sees it.
        assert_eq!(l("    (ALL) NOPASSWD:ALL\n"), Some(true));
        // The last ALL rule wins: a later password rule takes it back.
        assert_eq!(l("    (ALL : ALL) NOPASSWD: ALL\n    (ALL : ALL) ALL\n"), Some(false));
        // A tag carries on along its line; PASSWD: turns it off again.
        assert_eq!(l("    (root) NOPASSWD: /bin/ls, ALL\n"), Some(true));
        assert_eq!(l("    (root) NOPASSWD: /bin/ls, PASSWD: ALL\n"), Some(false));
        assert_eq!(l("    (ALL) SETENV: NOPASSWD: ALL\n"), Some(true));
        // Only the helper, or ALL as someone else: not root for everything.
        assert_eq!(l("    (root) NOPASSWD: /usr/local/libexec/k2-root-helper\n"), Some(false));
        assert_eq!(l("    (postgres) NOPASSWD: ALL\n"), Some(false));
        // Rules after a blank line are another section.
        assert_eq!(l("    (ALL) ALL\n\nSomething else:\n    (ALL) NOPASSWD: ALL\n"), Some(false));
        assert_eq!(sudo_l_nopasswd_all("User k2 is not allowed to run sudo on box.\n"), Some(false));
        assert_eq!(sudo_l_nopasswd_all(""), None);
        assert_eq!(sudo_l_nopasswd_all("sudo: unknown user k2\n"), None);
    }

    #[test]
    fn a_status_without_sudo_l_still_reads() {
        let s: Status = serde_json::from_str(r#"{"user":"k2","password_set":true,"sudo_rule":false,"nopasswd":false}"#).expect("old helper's status");
        assert_eq!(s.sudo_l_nopasswd_all, None);
    }

    #[test]
    fn names_sort_so_every_nopasswd_rule_wins_over_the_password_rule() {
        let outside = "/etc/sudoers.d/50-k2-customer-sudo";
        let cloud = "/etc/sudoers.d/90-cloud-init-users";
        let mut names = vec![SUDOERS_PATH, NOPASSWD_PATH, cloud, outside, OWNER_RULE_PATH];
        names.sort();
        assert_eq!(names, vec![OWNER_RULE_PATH, outside, cloud, NOPASSWD_PATH, SUDOERS_PATH]);
        // sudo skips names with a '.' or ending in '~': ours have neither.
        for n in [OWNER_RULE_PATH, NOPASSWD_PATH] {
            let base = n.rsplit('/').next().expect("name");
            assert!(!base.contains('.') && !base.ends_with('~'));
        }
    }
}

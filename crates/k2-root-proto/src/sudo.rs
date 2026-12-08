//! `sudo` typed in an agent's session (protocol 25, `prd-agent-toolchains-v1`
//! §6–§7). Pure: the CLI, the daemon and the root helper read the same
//! rules, so what K5 calls an install is the same everywhere.
//!
//! - [`parse_sudo`]: sudo's own options, as an agent types them, mapped to
//!   one [`Invocation`] (the exact argv, `VAR=value` words, `-D` and `-T`)
//!   or refused (an interactive root shell, another user, a password on
//!   stdin, `sudoedit`).
//! - [`classify`] / [`classify_with_env`]: is that command an **install**
//!   (a package manager installing packages by name from the box's
//!   configured repositories, or refreshing its index) or anything else?
//!   An unfenced agent's installs run without a card; every other root
//!   command is a card for its exact argv, every time.
//!
//! The install grammar is an allowlist (the Steward's ruling, 12-08: "keep
//! the promise"): a flag, a word or a `VAR=value` it doesn't know makes the
//! whole command "other" (a card), never a refusal. A local package file,
//! a repository or its key, `snap`/`flatpak`, a language installer (npm,
//! pip, pipx, gem, cargo, corepack), apt's `-o`/`-c`/`-f`/`--allow-*`,
//! dnf's `--nogpgcheck`/`--enablerepo`, zypper's `--gpg-auto-import-keys`,
//! pacman's `-Sy`/`-Syu`/`-U`, and any upgrade, removal or purge are all
//! cards.
//!
//! Every token is bounded ([`MAX_ARG_BYTES`], [`MAX_ARGV`],
//! [`MAX_ARGV_BYTES`]) and never holds a NUL.

/// The most words a command may have.
pub const MAX_ARGV: usize = 64;
/// The longest word.
pub const MAX_ARG_BYTES: usize = 4096;
/// All words together.
pub const MAX_ARGV_BYTES: usize = 32 * 1024;
/// The most `VAR=value` words.
pub const MAX_ENV: usize = 16;
/// The longest `value`.
pub const MAX_ENV_VALUE: usize = 1024;
/// Text piped to the command (`echo … | sudo tee …`), UTF-8 only.
pub const MAX_STDIN: usize = 64 * 1024;
/// How long a root command runs when the agent sets nothing.
pub const DEFAULT_TIMEOUT_SECS: u32 = 600;
/// The longest a root command may run.
pub const MAX_TIMEOUT_SECS: u32 = 3600;
/// The PATH every root command runs with (sudo's `secure_path` on Debian
/// and Ubuntu). Nothing from the agent's PATH.
pub const ROOT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// [`ROOT_PATH`]'s folders, in order: a bare program name resolves here.
pub const ROOT_PATH_DIRS: &[&str] = &["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"];

/// Environment names a `VAR=value` word may never set for a root command:
/// what the loader, a shell, an interpreter or sudo itself reads as code or
/// as where to find code. A name ending in `*` is a prefix. (An install
/// with no card takes no `VAR=value` word at all but `DEBIAN_FRONTEND`:
/// [`install_env_ok`].)
pub const ENV_DENY: &[&str] = &[
    "PATH", "HOME", "SHELL", "USER", "LOGNAME", "IFS", "ENV", "BASH_ENV", "BASH_FUNC_*", "SHELLOPTS", "BASHOPTS", "PS4", "PROMPT_COMMAND",
    "LD_*", "DYLD_*", "GCONV_PATH", "LOCPATH", "NLSPATH", "HOSTALIASES", "RESOLV_HOST_CONF", "LOCALDOMAIN", "MALLOC_*", "GLIBC_TUNABLES",
    "PYTHON*", "PERL*", "RUBY*", "GEM_*", "NODE_OPTIONS", "NODE_PATH", "NPM_CONFIG_*", "npm_config_*", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS",
    "SUDO_*", "GIT_*", "APT_CONFIG", "DPKG_*", "SYSTEMD_*", "XDG_*",
];

/// Why `sudo …` was refused before anything ran (exit 1, like sudo's own
/// usage errors).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse(code: &'static str, message: impl Into<String>) -> Refusal {
    Refusal { code, message: message.into() }
}

/// What the agent asked root to run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Invocation {
    /// The command, word for word (`argv[0]` as typed: resolved later).
    pub argv: Vec<String>,
    /// `VAR=value` words before the command, in order.
    pub env: Vec<(String, String)>,
    /// `-D <dir>` / `--chdir=<dir>`.
    pub chdir: Option<String>,
    /// `-T <timeout>` / `--command-timeout=<timeout>`, in seconds.
    pub timeout_secs: Option<u32>,
    /// `-n`: never wait for a person (a card is a refusal at once).
    pub non_interactive: bool,
    /// Options K5 took but that change nothing here (`-E`, `-H`, `-p`…),
    /// one line each, for stderr.
    pub notices: Vec<String>,
}

/// One `sudo …` line, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Run(Invocation),
    /// `-h` / `--help`.
    Help,
    /// `-V` / `--version`.
    Version,
    /// `-l` / `--list`: what this agent may do.
    List,
    /// `-v` / `--validate`: no ticket to refresh; answers how sudo works here.
    Validate,
    /// `-k` / `-K` alone: no ticket to drop; succeeds.
    Reset,
}

fn word_ok(w: &str) -> bool {
    w.len() <= MAX_ARG_BYTES && !w.contains('\0')
}

/// An environment name sudo would read as `VAR=value`.
pub fn env_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The [`ENV_DENY`] entry `n` matches.
pub fn env_denied(n: &str) -> Option<&'static str> {
    ENV_DENY.iter().copied().find(|d| match d.strip_suffix('*') {
        Some(p) => n.starts_with(p),
        None => n == *d,
    })
}

/// A `VAR=value` word K5 passes to the root command, checked.
pub fn env_pair(w: &str) -> Result<(String, String), Refusal> {
    let (n, v) = w.split_once('=').ok_or_else(|| refuse("bad_env", "not VAR=value"))?;
    if !env_name_ok(n) {
        return Err(refuse("bad_env", format!("{n:?} is not an environment name")));
    }
    if let Some(d) = env_denied(n) {
        return Err(refuse("env_denied", format!("{n} can't be set for a root command (it decides what code runs; {d} is never passed)")));
    }
    if v.len() > MAX_ENV_VALUE || v.contains('\0') || v.contains('\n') {
        return Err(refuse("bad_env", format!("{n}'s value is too long or holds a line break")));
    }
    Ok((n.to_string(), v.to_string()))
}

/// `-T` / `--command-timeout`: `90`, `90s`, `15m`, `1h`, `1h30m`.
pub fn parse_timeout(s: &str) -> Option<u32> {
    if let Ok(n) = s.parse::<u32>() {
        return (1..=MAX_TIMEOUT_SECS).contains(&n).then_some(n);
    }
    let mut total: u64 = 0;
    let mut num = String::new();
    let mut any = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            _ => return None,
        };
        any = true;
    }
    if !num.is_empty() || !any {
        return None;
    }
    let t = u32::try_from(total).ok()?;
    (1..=MAX_TIMEOUT_SECS).contains(&t).then_some(t)
}

fn user_is_root(u: &str) -> bool {
    matches!(u, "root" | "0" | "#0")
}

/// sudo's command line after `sudo`, as an agent types it.
///
/// Mapped: `-n` (never wait for a card), `-D`/`--chdir`, `-T`/
/// `--command-timeout`, `-u root`. Taken with a notice (no effect here):
/// `-E`/`--preserve-env` (the environment never passes), `-H`, `-P`, `-p`,
/// `-k`/`-K` before a command. Answered by K5: `-h`, `-V`, `-l`, `-v`, and
/// `-k`/`-K` alone. Refused: `-i`/`-s` (an interactive root shell), `-u`
/// for anyone but root, `-g`, `-S`/`-A` (no password exists here), `-b`,
/// `-e`/`sudoedit`, `-r`/`-t`, `-C`, `-U`, a lone `sudo`.
pub fn parse_sudo(args: &[String]) -> Result<Parsed, Refusal> {
    let mut inv = Invocation::default();
    let mut i = 0;
    let mut local: Option<Parsed> = None;
    let mut reset = false;
    let take = |i: &mut usize, flag: &str| -> Result<String, Refusal> {
        *i += 1;
        args.get(*i).cloned().ok_or_else(|| refuse("usage", format!("{flag} needs a value")))
    };
    while i < args.len() {
        let a = args[i].as_str();
        if !word_ok(a) {
            return Err(refuse("argv_too_large", "a word is too long or holds a NUL byte"));
        }
        if a == "--" {
            i += 1;
            break;
        }
        if !a.starts_with('-') || a == "-" {
            break;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, val) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (long, None),
            };
            let value = |i: &mut usize| -> Result<String, Refusal> {
                match &val {
                    Some(v) => Ok(v.clone()),
                    None => take(i, a),
                }
            };
            match name {
                "non-interactive" => inv.non_interactive = true,
                "preserve-env" => inv.notices.push(notice_env()),
                "set-home" | "preserve-groups" => {}
                "prompt" => {
                    value(&mut i)?;
                }
                "user" => {
                    let u = value(&mut i)?;
                    if !user_is_root(&u) {
                        return Err(not_root(&u));
                    }
                }
                "chdir" => inv.chdir = Some(value(&mut i)?),
                "command-timeout" => {
                    let t = value(&mut i)?;
                    inv.timeout_secs = Some(parse_timeout(&t).ok_or_else(|| bad_timeout(&t))?);
                }
                "help" => local = Some(Parsed::Help),
                "version" => local = Some(Parsed::Version),
                "list" => local = Some(Parsed::List),
                "validate" => local = Some(Parsed::Validate),
                "reset-timestamp" | "remove-timestamp" => reset = true,
                "login" | "shell" => return Err(no_shell()),
                "stdin" | "askpass" => return Err(no_password()),
                "background" => return Err(refuse("no_background", "sudo -b isn't available here: run the command in the background yourself")),
                "edit" => return Err(no_edit()),
                "group" => return Err(refuse("not_root", "sudo -g isn't available here: root commands run as root only")),
                _ => return Err(refuse("unknown_option", format!("sudo {a} isn't an option this sudo takes"))),
            }
            i += 1;
            continue;
        }
        // Short options, possibly bundled (`-nE`); one that takes a value
        // takes the rest of the word or the next word.
        let chars: Vec<char> = a[1..].chars().collect();
        let mut j = 0;
        while j < chars.len() {
            let c = chars[j];
            let rest: String = chars[j + 1..].iter().collect();
            let mut value = |i: &mut usize| -> Result<String, Refusal> {
                let v = if rest.is_empty() { take(i, &format!("-{c}"))? } else { rest.clone() };
                j = chars.len();
                Ok(v)
            };
            match c {
                'n' => inv.non_interactive = true,
                'E' => inv.notices.push(notice_env()),
                'H' | 'P' => {}
                'k' | 'K' => reset = true,
                'p' => {
                    value(&mut i)?;
                }
                'u' => {
                    let u = value(&mut i)?;
                    if !user_is_root(&u) {
                        return Err(not_root(&u));
                    }
                }
                'D' => inv.chdir = Some(value(&mut i)?),
                'T' => {
                    let t = value(&mut i)?;
                    inv.timeout_secs = Some(parse_timeout(&t).ok_or_else(|| bad_timeout(&t))?);
                }
                'h' => local = Some(Parsed::Help),
                'V' => local = Some(Parsed::Version),
                'l' => local = Some(Parsed::List),
                'v' => local = Some(Parsed::Validate),
                'i' | 's' => return Err(no_shell()),
                'S' | 'A' => return Err(no_password()),
                'b' => return Err(refuse("no_background", "sudo -b isn't available here: run the command in the background yourself")),
                'e' => return Err(no_edit()),
                'g' => return Err(refuse("not_root", "sudo -g isn't available here: root commands run as root only")),
                _ => return Err(refuse("unknown_option", format!("sudo -{c} isn't an option this sudo takes"))),
            }
            j += 1;
        }
        i += 1;
    }
    let rest = &args[i.min(args.len())..];
    // `VAR=value` words before the command.
    let mut k = 0;
    while k < rest.len() && rest[k].contains('=') && !rest[k].starts_with('=') && env_name_ok(rest[k].split('=').next().unwrap_or("")) {
        if inv.env.len() == MAX_ENV {
            return Err(refuse("bad_env", format!("at most {MAX_ENV} VAR=value words")));
        }
        inv.env.push(env_pair(&rest[k])?);
        k += 1;
    }
    let cmd = &rest[k..];
    if cmd.is_empty() {
        return match local {
            Some(p) => Ok(p),
            None if reset => Ok(Parsed::Reset),
            None => Err(refuse("usage", "usage: sudo [-n] [-D dir] [-T timeout] [VAR=value…] <command> [args…]")),
        };
    }
    if local.is_some() {
        return Err(refuse("usage", "-h, -V, -l and -v take no command"));
    }
    check_argv(cmd)?;
    inv.argv = cmd.to_vec();
    if let Some(d) = &inv.chdir {
        if !abs_path_ok(d) {
            return Err(refuse("bad_chdir", "-D needs an absolute folder"));
        }
    }
    Ok(Parsed::Run(inv))
}

fn notice_env() -> String {
    "sudo: -E has no effect here: a root command runs with a fixed environment (pass VAR=value words for what it needs)".to_string()
}

fn not_root(u: &str) -> Refusal {
    refuse("not_root", format!("sudo -u {u} isn't available here: root commands run as root only"))
}

fn bad_timeout(t: &str) -> Refusal {
    refuse("bad_timeout", format!("-T {t}: a timeout is 1 second to {} minutes (90, 15m, 1h)", MAX_TIMEOUT_SECS / 60))
}

fn no_shell() -> Refusal {
    refuse("no_root_shell", "an interactive root shell isn't available here: run each command with sudo")
}

fn no_password() -> Refusal {
    refuse("no_password", "sudo -S and -A read a password, and none is used here: run the command without them: installs just run, and anything else gives you a card to ask with")
}

fn no_edit() -> Refusal {
    refuse("no_sudoedit", "sudoedit isn't available here: write the file in your own folder, then `sudo cp` it into place (a card for that exact command)")
}

/// The bounds every command meets, install or not.
pub fn check_argv(argv: &[String]) -> Result<(), Refusal> {
    if argv.is_empty() {
        return Err(refuse("usage", "no command"));
    }
    if argv.len() > MAX_ARGV {
        return Err(refuse("argv_too_large", format!("at most {MAX_ARGV} words")));
    }
    if argv.iter().any(|w| !word_ok(w)) || argv.iter().map(String::len).sum::<usize>() > MAX_ARGV_BYTES {
        return Err(refuse("argv_too_large", "a word is too long, a word holds a NUL byte, or the command is too long"));
    }
    if argv[0].is_empty() {
        return Err(refuse("usage", "no command"));
    }
    Ok(())
}

/// An absolute path with no `.`/`..` part, no empty part and no NUL.
pub fn abs_path_ok(p: &str) -> bool {
    p.starts_with('/')
        && p.len() <= MAX_ARG_BYTES
        && !p.contains('\0')
        && (p == "/" || p[1..].trim_end_matches('/').split('/').all(|s| !s.is_empty() && s != "." && s != ".."))
}


// ── what counts as an install ─────────────────────────────────────────

/// The values of the one `VAR=value` word an install may carry and still
/// run with no card, `DEBIAN_FRONTEND`. Any other word (a proxy, a compiler
/// flag, a certificate file, an index URL, `OPENSSL_CONF`…) makes it a card.
pub const INSTALL_FRONTENDS: &[&str] = &["noninteractive", "readline", "teletype", "text"];

/// What an install command does (for the audit line and the answer's words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// A package manager installs packages by name from the box's
    /// configured repositories.
    Packages,
    /// A package manager refreshes its index of those repositories.
    Refresh,
}

impl InstallKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InstallKind::Packages => "packages",
            InstallKind::Refresh => "refresh",
        }
    }
}

/// [`classify`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Install(InstallKind),
    /// Any other root command: a card for the exact argv.
    Other,
}

/// The program a command names, as a bare name: `apt-get` for `apt-get`
/// or `/usr/bin/apt-get`. `None` for a path outside [`ROOT_PATH_DIRS`]
/// (an install never runs a program from anywhere else).
pub fn program_name(argv0: &str) -> Option<&str> {
    if !argv0.contains('/') {
        return Some(argv0);
    }
    let (dir, name) = argv0.rsplit_once('/')?;
    (ROOT_PATH_DIRS.contains(&dir) && !name.is_empty()).then_some(name)
}

/// Endings a package manager reads as a local package file rather than a
/// name in a repository (`dnf install x.rpm` installs `./x.rpm`).
const PACKAGE_FILE_ENDINGS: &[&str] = &[".deb", ".udeb", ".ddeb", ".rpm", ".dsc", ".changes", ".pkg.tar", ".pkg.tar.zst", ".pkg.tar.xz", ".pkg.tar.gz"];

/// A package name as apt, dnf, pacman or zypper write it. Never an option
/// (no leading `-`), a path, a URL, a glob, a local package file or a
/// removal (apt reads a trailing `-` as "remove").
pub fn package_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 128
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && !n.ends_with('-')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-' | '@'))
        && !PACKAGE_FILE_ENDINGS.iter().any(|e| n.ends_with(e))
}

/// apt's package word: `name`, `name:arch`, `name=version` or
/// `name/release` (a release the box's sources already name).
fn apt_package_ok(w: &str) -> bool {
    let (base, tail) = match w.find(['=', '/']) {
        Some(i) => (&w[..i], Some((&w[i..i + 1], &w[i + 1..]))),
        None => (w, None),
    };
    let base = match base.split_once(':') {
        Some((n, arch)) if !arch.is_empty() && arch.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) => n,
        Some(_) => return false,
        None => base,
    };
    if !package_name_ok(base) || base.chars().any(|c| c.is_ascii_uppercase()) {
        return false;
    }
    match tail {
        None => true,
        Some(("=", v)) => !v.is_empty() && v.len() <= 128 && v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '+' | '~' | ':' | '-')),
        Some(("/", r)) => !r.is_empty() && r.len() <= 64 && r.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-')),
        Some(_) => false,
    }
}

/// Is `argv` (after sudo's own options) an install, and which kind?
///
/// The whole no-card class (the Steward's ruling, 12-08): installs from
/// the box's configured repositories, by package name, and the index
/// refresh before them:
///
/// - `apt` / `apt-get` `install|reinstall <name>…` and `update`; flags
///   `-y`/`--yes`/`--assume-yes`, `-q`/`--quiet`, `--no-install-recommends`,
///   `--install-recommends`, `--no-install-suggests`, `--reinstall`,
///   `--only-upgrade`, `--no-upgrade`; a name may be `name:arch`,
///   `name=version` or `name/release`;
/// - `dnf` / `dnf5` / `yum` / `microdnf` `install|in|reinstall <name>…`
///   and `makecache`; flags `-y`/`--assumeyes`, `-q`/`--quiet`,
///   `--refresh`, `--setopt=install_weak_deps=False|false|0`;
/// - `pacman -S [--needed] [--noconfirm] <name>…`;
/// - `zypper [-n|--non-interactive] [-q|--quiet] install|in <name>…`
///   (flags `-y`/`--no-confirm`, `--no-recommends`,
///   `-l`/`--auto-agree-with-licenses`) and `zypper refresh|ref`.
///
/// Everything else is a card: a local package file, a repository or its
/// key, `snap`/`flatpak`, a language installer (npm, pip, gem, cargo…),
/// any upgrade or removal, any flag not listed here. Brew needs no root.
pub fn classify(argv: &[String]) -> Use {
    if check_argv(argv).is_err() {
        return Use::Other;
    }
    let Some(prog) = program_name(&argv[0]) else { return Use::Other };
    let rest: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
    let kind = match prog {
        "apt" | "apt-get" => apt(&rest),
        "dnf" | "dnf5" | "yum" | "microdnf" => dnf(&rest),
        "pacman" => pacman(&rest),
        "zypper" => zypper(&rest),
        _ => None,
    };
    kind.map_or(Use::Other, Use::Install)
}

/// The `VAR=value` words an install may carry with no card: none, or
/// `DEBIAN_FRONTEND` set to one of [`INSTALL_FRONTENDS`].
pub fn install_env_ok(env: &[(String, String)]) -> bool {
    env.iter().all(|(n, v)| n == "DEBIAN_FRONTEND" && INSTALL_FRONTENDS.contains(&v.as_str()))
}

/// [`classify`] for a whole request: any `VAR=value` word but
/// `DEBIAN_FRONTEND` makes it "other" (a card). The daemon and the root
/// helper both decide with this.
pub fn classify_with_env(argv: &[String], env: &[(String, String)]) -> Use {
    if !install_env_ok(env) {
        return Use::Other;
    }
    classify(argv)
}

/// Text a card may show: printable ASCII only (0x20..=0x7E). No control
/// character, no accent or emoji, no invisible or direction-changing
/// character, so a card shows exactly the bytes that run.
pub fn card_text_ok(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// Split bundled short flags (`-yq` → `y`, `q`); `None` for a long flag.
fn shorts(w: &str) -> Option<Vec<char>> {
    let s = w.strip_prefix('-')?;
    (!s.is_empty() && !s.starts_with('-')).then(|| s.chars().collect())
}

fn apt(rest: &[&str]) -> Option<InstallKind> {
    let mut sub: Option<&str> = None;
    let mut words: Vec<&str> = Vec::new();
    for w in rest {
        if w.starts_with('-') {
            let ok = match *w {
                "--yes" | "--assume-yes" | "--quiet" | "--no-install-recommends" | "--install-recommends" | "--no-install-suggests" | "--reinstall"
                | "--only-upgrade" | "--no-upgrade" => true,
                _ => shorts(w).is_some_and(|cs| cs.iter().all(|c| matches!(c, 'y' | 'q'))),
            };
            if !ok {
                return None;
            }
        } else if sub.is_none() {
            sub = Some(w);
        } else {
            words.push(w);
        }
    }
    match sub? {
        "update" if words.is_empty() => Some(InstallKind::Refresh),
        "install" | "reinstall" if !words.is_empty() && words.iter().all(|w| apt_package_ok(w)) => Some(InstallKind::Packages),
        _ => None,
    }
}

fn dnf_flag_ok(w: &str) -> bool {
    matches!(
        w,
        "--assumeyes" | "--quiet" | "--refresh" | "--setopt=install_weak_deps=False" | "--setopt=install_weak_deps=false" | "--setopt=install_weak_deps=0"
    ) || shorts(w).is_some_and(|cs| cs.iter().all(|c| matches!(c, 'y' | 'q')))
}

fn dnf(rest: &[&str]) -> Option<InstallKind> {
    let mut words: Vec<&str> = Vec::new();
    for w in rest {
        if w.starts_with('-') {
            if !dnf_flag_ok(w) {
                return None;
            }
        } else {
            words.push(w);
        }
    }
    match words.as_slice() {
        ["install" | "in" | "reinstall", names @ ..] if !names.is_empty() && names.iter().all(|w| package_name_ok(w)) => Some(InstallKind::Packages),
        ["makecache"] => Some(InstallKind::Refresh),
        _ => None,
    }
}

fn pacman(rest: &[&str]) -> Option<InstallKind> {
    let (flags, words): (Vec<&str>, Vec<&str>) = rest.iter().partition(|w| w.starts_with('-'));
    let sync = flags.iter().filter(|f| matches!(**f, "-S" | "--sync")).count() == 1;
    let others_ok = flags.iter().all(|f| matches!(*f, "-S" | "--sync" | "--needed" | "--noconfirm"));
    (sync && others_ok && !words.is_empty() && words.iter().all(|w| package_name_ok(w) && !w.chars().any(|c| c.is_ascii_uppercase())))
        .then_some(InstallKind::Packages)
}

fn zypper(rest: &[&str]) -> Option<InstallKind> {
    let mut i = 0;
    while i < rest.len() && matches!(rest[i], "-n" | "--non-interactive" | "-q" | "--quiet") {
        i += 1;
    }
    let sub = *rest.get(i)?;
    let mut words = Vec::new();
    let mut flags = 0;
    for w in &rest[i + 1..] {
        match *w {
            "-y" | "--no-confirm" | "--no-recommends" | "-l" | "--auto-agree-with-licenses" => flags += 1,
            _ if w.starts_with('-') => return None,
            _ => words.push(*w),
        }
    }
    match sub {
        "install" | "in" if !words.is_empty() && words.iter().all(|w| package_name_ok(w)) => Some(InstallKind::Packages),
        "refresh" | "ref" if words.is_empty() && flags == 0 => Some(InstallKind::Refresh),
        _ => None,
    }
}

#[cfg(test)]
#[path = "sudo_tests.rs"]
mod tests;

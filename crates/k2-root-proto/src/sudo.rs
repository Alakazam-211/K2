//! `sudo` typed in an agent's session (protocol 25, `prd-agent-toolchains-v1`
//! §6–§7). Pure: the CLI, the daemon and the root helper read the same
//! rules, so what K5 calls an install is the same everywhere.
//!
//! - [`parse_sudo`]: sudo's own options, as an agent types them, mapped to
//!   one [`Invocation`] (the exact argv, `VAR=value` words, `-D` and `-T`)
//!   or refused (an interactive root shell, another user, a password on
//!   stdin, `sudoedit`).
//! - [`classify`]: is that argv an **install** (a package manager's install
//!   or index refresh, a local package file, a package repository and its
//!   signing key, `snap`/`flatpak`, a language installer run as root) or
//!   anything else? An unfenced agent's installs run without a card; every
//!   other root command is a card for its exact argv, every time.
//!
//! The install grammar is an allowlist: a flag or a word it doesn't know
//! makes the whole command "other" (a card), never a refusal. Flags that
//! turn an install into running something else are never in it: apt's
//! `-o` (`APT::Update::Pre-Invoke`, `DPkg::Pre-Invoke`), `-c`,
//! `--allow-unauthenticated`, `--allow-downgrades`,
//! `--allow-remove-essential`; dnf's `--nogpgcheck`; rpm's `--nosignature`
//! and `--nodeps`; pacman's `-Sy`/`-Syu` (a partial or full upgrade); and
//! any upgrade, removal or purge.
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
/// as where to find code. A name ending in `*` is a prefix.
pub const ENV_DENY: &[&str] = &[
    "PATH", "HOME", "SHELL", "USER", "LOGNAME", "IFS", "ENV", "BASH_ENV", "BASH_FUNC_*", "SHELLOPTS", "BASHOPTS", "PS4", "PROMPT_COMMAND",
    "LD_*", "DYLD_*", "GCONV_PATH", "LOCPATH", "NLSPATH", "HOSTALIASES", "RESOLV_HOST_CONF", "LOCALDOMAIN", "MALLOC_*", "GLIBC_TUNABLES",
    "PYTHON*", "PERL*", "RUBY*", "GEM_*", "NODE_OPTIONS", "NODE_PATH", "NPM_CONFIG_*", "npm_config_*", "JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS",
    "SUDO_*", "GIT_*", "APT_CONFIG", "DPKG_*", "SYSTEMD_*", "XDG_*",
];

/// Folders whose files define package repositories and their signing keys.
/// An install may write a file directly in one of them (`tee`, `curl -o`,
/// `gpg --dearmor -o`, `install`, `cp`), never below a deeper folder.
pub const REPO_DIRS: &[&str] = &[
    "/etc/apt/sources.list.d",
    "/etc/apt/keyrings",
    "/etc/apt/trusted.gpg.d",
    "/etc/apt/preferences.d",
    "/usr/share/keyrings",
    "/etc/yum.repos.d",
    "/etc/pki/rpm-gpg",
    "/etc/zypp/repos.d",
];

/// Folders an install may create (`install -d`, `mkdir`).
pub const KEY_DIRS: &[&str] = &["/etc/apt/keyrings", "/etc/pki/rpm-gpg"];

/// pacman's own config: an install may only append to it (`tee -a`), the
/// way third-party repositories ask.
pub const PACMAN_CONF: &str = "/etc/pacman.conf";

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
                _ => return Err(refuse("unknown_option", format!("sudo {a} isn't an option K5's sudo takes"))),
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
                _ => return Err(refuse("unknown_option", format!("sudo -{c} isn't an option K5's sudo takes"))),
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
    refuse("no_sudoedit", "sudoedit isn't available here: write the file in your own folder, then `sudo cp` it into place (a card for that exact command if it is not a repository file)")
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

/// What an install command does (for the audit line and the card's words).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    /// A package manager installs packages by name.
    Packages,
    /// A package manager refreshes its index.
    Refresh,
    /// A package file (`dpkg -i x.deb`, `apt install ./x.deb`, `rpm -i`).
    LocalPackage,
    /// A package repository (`add-apt-repository`, a sources file, a
    /// `.repo`, `dnf config-manager --add-repo`, `zypper ar`).
    Repository,
    /// A repository's signing key (`curl … -o /etc/apt/keyrings/…`,
    /// `gpg --dearmor`, `rpm --import`, `pacman-key`).
    Key,
    /// `snap install`.
    Snap,
    /// `flatpak install` / `flatpak remote-add`.
    Flatpak,
    /// npm, pnpm, yarn, bun, pip, pipx, gem, cargo or corepack, run as root.
    Language,
}

impl InstallKind {
    pub fn as_str(self) -> &'static str {
        match self {
            InstallKind::Packages => "packages",
            InstallKind::Refresh => "refresh",
            InstallKind::LocalPackage => "local-package",
            InstallKind::Repository => "repository",
            InstallKind::Key => "key",
            InstallKind::Snap => "snap",
            InstallKind::Flatpak => "flatpak",
            InstallKind::Language => "language",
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

/// A package name as apt, dnf, pacman or zypper write it. Never an option
/// (no leading `-`), a path, a glob or a removal (apt reads a trailing
/// `-` as "remove").
pub fn package_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 128
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && !n.ends_with('-')
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-' | '@'))
}

/// apt's package word: `name`, `name:arch`, `name=version` or
/// `name/release`.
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

/// An `https://` URL with nothing a shell or a parser could split.
pub fn https_url_ok(u: &str) -> bool {
    u.starts_with("https://")
        && u.len() > "https://".len()
        && u.len() <= 2048
        && u.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\' | '`' | '<' | '>'))
}

/// A package file: a path (with a `/`) ending in `ext`, no NUL, no leading `-`.
fn package_file_ok(w: &str, exts: &[&str]) -> bool {
    w.contains('/') && !w.starts_with('-') && word_ok(w) && exts.iter().any(|e| w.ends_with(e)) && !w.contains('\n')
}

/// A file name K5 lets an install write: letters, digits, `.`, `_`, `-`,
/// `+`, `@`; not starting with `.`.
fn file_name_ok(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 128
        && n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '@'))
}

/// A file directly in one of `dirs` (never deeper, never the folder).
pub fn file_in(p: &str, dirs: &[&str]) -> bool {
    abs_path_ok(p)
        && !p.ends_with('/')
        && match p.rsplit_once('/') {
            Some((dir, name)) => dirs.contains(&dir) && file_name_ok(name),
            None => false,
        }
}

/// One of `dirs` itself (a trailing `/` allowed).
fn dir_is(p: &str, dirs: &[&str]) -> bool {
    let t = if p.len() > 1 { p.trim_end_matches('/') } else { p };
    abs_path_ok(p) && dirs.contains(&t)
}

/// A file mode an install sets on a key or a repository file.
fn mode_ok(m: &str) -> bool {
    matches!(m, "644" | "0644" | "755" | "0755" | "a+r" | "go+r" | "o+r" | "+r" | "u=rw,go=r")
}

/// Is `argv` (after sudo's own options) an install, and which kind?
pub fn classify(argv: &[String]) -> Use {
    if check_argv(argv).is_err() {
        return Use::Other;
    }
    let Some(prog) = program_name(&argv[0]) else { return Use::Other };
    let rest: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
    let kind = match prog {
        "apt" | "apt-get" => apt(&rest),
        "dpkg" => dpkg(&rest),
        "add-apt-repository" | "apt-add-repository" => add_apt_repository(&rest),
        "apt-key" => apt_key(&rest),
        "dnf" | "dnf5" | "yum" | "microdnf" => dnf(&rest),
        "yum-config-manager" => repo_url_cmd(&rest),
        "rpm" => rpm(&rest),
        "pacman" => pacman(&rest),
        "pacman-key" => pacman_key(&rest),
        "zypper" => zypper(&rest),
        "snap" => snap(&rest),
        "flatpak" => flatpak(&rest),
        "tee" => tee(&rest),
        "curl" => curl(&rest),
        "wget" => wget(&rest),
        "gpg" => gpg(&rest),
        "install" => install_cmd(&rest),
        "mkdir" => mkdir(&rest),
        "chmod" => chmod(&rest),
        "cp" => cp(&rest),
        "npm" | "pnpm" | "bun" => js_global(prog, &rest),
        "yarn" => yarn(&rest),
        "pip" | "pip3" => pip(&rest),
        "python" | "python3" => python_m_pip(&rest),
        "pipx" => pipx(&rest),
        "gem" => gem(&rest),
        "cargo" => cargo(&rest),
        "corepack" => (rest == ["enable"]).then_some(InstallKind::Language),
        _ => None,
    };
    kind.map_or(Use::Other, Use::Install)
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
                "--yes" | "--assume-yes" | "--quiet" | "--no-install-recommends" | "--install-recommends" | "--no-install-suggests" | "--fix-broken"
                | "--reinstall" | "--only-upgrade" | "--no-upgrade" | "--fix-missing" => true,
                _ => shorts(w).is_some_and(|cs| cs.iter().all(|c| matches!(c, 'y' | 'q' | 'f' | 'm'))),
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
        "install" | "reinstall" => {
            if words.is_empty() {
                // `apt-get install -f`: finish an interrupted install.
                return rest.iter().any(|w| *w == "-f" || *w == "--fix-broken" || shorts(w).is_some_and(|c| c.contains(&'f'))).then_some(InstallKind::Packages);
            }
            let files = words.iter().filter(|w| w.contains('/') && w.ends_with(".deb")).count();
            if words.iter().all(|w| apt_package_ok(w) || package_file_ok(w, &[".deb"])) {
                Some(if files > 0 { InstallKind::LocalPackage } else { InstallKind::Packages })
            } else {
                None
            }
        }
        "build-dep" if !words.is_empty() && words.iter().all(|w| apt_package_ok(w)) => Some(InstallKind::Packages),
        _ => None,
    }
}

fn dpkg(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        ["--configure", "-a"] => Some(InstallKind::Packages),
        [flag, files @ ..] if matches!(*flag, "-i" | "--install") && !files.is_empty() => {
            files.iter().all(|f| package_file_ok(f, &[".deb"])).then_some(InstallKind::LocalPackage)
        }
        _ => None,
    }
}

fn add_apt_repository(rest: &[&str]) -> Option<InstallKind> {
    let mut source: Option<&str> = None;
    for w in rest {
        match *w {
            "-y" | "--yes" | "-n" | "--no-update" | "-u" | "--update" | "-s" | "--enable-source" | "-P" | "--ppa" => {}
            _ if w.starts_with('-') => return None,
            _ if source.is_none() => source = Some(w),
            _ => return None,
        }
    }
    let s = source?;
    let ok = (s.starts_with("ppa:") && s[4..].split('/').count() == 2 && s[4..].split('/').all(file_name_ok))
        || matches!(s, "universe" | "multiverse" | "restricted" | "main")
        || (s.starts_with("deb ") && s.len() <= 512 && !s.contains('\n') && !s.contains('\0'))
        || (s.starts_with("deb [") && s.len() <= 512 && !s.contains('\n') && !s.contains('\0'));
    ok.then_some(InstallKind::Repository)
}

fn apt_key(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        ["add", "-"] => Some(InstallKind::Key),
        ["add", f] if !f.starts_with('-') && word_ok(f) => Some(InstallKind::Key),
        _ => None,
    }
}

fn dnf_flag_ok(w: &str) -> bool {
    matches!(
        w,
        "-y" | "--assumeyes"
            | "-q"
            | "--quiet"
            | "--refresh"
            | "-yq"
            | "-qy"
            | "--setopt=install_weak_deps=False"
            | "--setopt=install_weak_deps=false"
            | "--setopt=install_weak_deps=0"
    ) || w.strip_prefix("--enablerepo=").is_some_and(|v| !v.is_empty() && v.split(',').all(file_name_ok))
}

fn dnf(rest: &[&str]) -> Option<InstallKind> {
    // Flags anywhere; `--add-repo`, `--set-enabled` and `--from-repofile=`
    // are `config-manager`'s words.
    let mut words: Vec<&str> = Vec::new();
    for w in rest {
        let config_word = matches!(*w, "--add-repo" | "--set-enabled") || w.starts_with("--from-repofile=");
        if w.starts_with('-') && !config_word {
            if !dnf_flag_ok(w) {
                return None;
            }
        } else {
            words.push(w);
        }
    }
    let names_ok = |ws: &[&str]| {
        !ws.is_empty() && ws.iter().all(|w| package_name_ok(w) || package_file_ok(w, &[".rpm"]) || (https_url_ok(w) && w.ends_with(".rpm")))
    };
    let group_ok = |ws: &[&str]| !ws.is_empty() && ws.iter().all(|w| w.split(' ').all(file_name_ok));
    match words.as_slice() {
        ["install" | "in" | "reinstall", names @ ..] if names_ok(names) => {
            Some(if names.iter().any(|w| w.ends_with(".rpm")) { InstallKind::LocalPackage } else { InstallKind::Packages })
        }
        ["makecache"] => Some(InstallKind::Refresh),
        ["groupinstall", gs @ ..] | ["group", "install", gs @ ..] if group_ok(gs) => Some(InstallKind::Packages),
        ["config-manager", "--add-repo", u] if https_url_ok(u) => Some(InstallKind::Repository),
        ["config-manager", "--set-enabled", r] if file_name_ok(r) => Some(InstallKind::Repository),
        ["config-manager", "addrepo", f] if f.strip_prefix("--from-repofile=").is_some_and(https_url_ok) => Some(InstallKind::Repository),
        ["copr", "enable", p] if p.split('/').count() == 2 && p.split('/').all(file_name_ok) => Some(InstallKind::Repository),
        _ => None,
    }
}

fn repo_url_cmd(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        ["--add-repo", u] if https_url_ok(u) => Some(InstallKind::Repository),
        _ => None,
    }
}

fn rpm(rest: &[&str]) -> Option<InstallKind> {
    let (flags, files): (Vec<&str>, Vec<&str>) = rest.iter().partition(|w| w.starts_with('-'));
    if flags == ["--import"] {
        return (files.len() == 1 && (https_url_ok(files[0]) || (files[0].starts_with('/') && word_ok(files[0])))).then_some(InstallKind::Key);
    }
    let installs = flags.iter().any(|f| matches!(*f, "--install" | "--upgrade") || shorts(f).is_some_and(|cs| cs.contains(&'i') || cs.contains(&'U')));
    let all_ok = flags
        .iter()
        .all(|f| matches!(*f, "--install" | "--upgrade" | "--hash" | "--verbose") || shorts(f).is_some_and(|cs| cs.iter().all(|c| matches!(c, 'i' | 'U' | 'v' | 'h'))));
    (installs && all_ok && !files.is_empty() && files.iter().all(|f| package_file_ok(f, &[".rpm"]) || (https_url_ok(f) && f.ends_with(".rpm"))))
        .then_some(InstallKind::LocalPackage)
}

fn pacman(rest: &[&str]) -> Option<InstallKind> {
    let (flags, words): (Vec<&str>, Vec<&str>) = rest.iter().partition(|w| w.starts_with('-'));
    let sync = flags.iter().filter(|f| matches!(**f, "-S" | "--sync")).count() == 1;
    let upgrade = flags.iter().filter(|f| matches!(**f, "-U" | "--upgrade")).count() == 1;
    let others_ok = flags.iter().all(|f| matches!(*f, "-S" | "--sync" | "-U" | "--upgrade" | "--needed" | "--noconfirm" | "-q" | "--quiet"));
    if !others_ok || words.is_empty() || sync == upgrade {
        return None;
    }
    if sync {
        return words.iter().all(|w| package_name_ok(w) && !w.chars().any(|c| c.is_ascii_uppercase())).then_some(InstallKind::Packages);
    }
    words
        .iter()
        .all(|w| package_file_ok(w, &[".pkg.tar.zst", ".pkg.tar.xz"]) || (https_url_ok(w) && (w.ends_with(".pkg.tar.zst") || w.ends_with(".pkg.tar.xz"))))
        .then_some(InstallKind::LocalPackage)
}

fn key_id_ok(k: &str) -> bool {
    (8..=40).contains(&k.len()) && k.chars().all(|c| c.is_ascii_hexdigit())
}

fn pacman_key(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        ["--init"] | ["--populate"] => Some(InstallKind::Key),
        ["--populate", n] if file_name_ok(n) => Some(InstallKind::Key),
        ["--recv-keys" | "-r", ids @ ..] if !ids.is_empty() && ids.iter().all(|k| key_id_ok(k)) => Some(InstallKind::Key),
        ["--recv-keys" | "-r", k, "--keyserver", s] if key_id_ok(k) && (https_url_ok(s) || s.starts_with("hkps://")) => Some(InstallKind::Key),
        ["--lsign-key", k] if key_id_ok(k) => Some(InstallKind::Key),
        _ => None,
    }
}

fn zypper(rest: &[&str]) -> Option<InstallKind> {
    let mut i = 0;
    while i < rest.len() && matches!(rest[i], "-n" | "--non-interactive" | "-q" | "--quiet" | "--gpg-auto-import-keys") {
        i += 1;
    }
    let sub = *rest.get(i)?;
    let mut words = Vec::new();
    let mut force = false;
    for w in &rest[i + 1..] {
        match *w {
            "-y" | "--no-confirm" | "--no-recommends" | "-l" | "--auto-agree-with-licenses" => {}
            "-f" | "--refresh" => force = true,
            _ if w.starts_with('-') => return None,
            _ => words.push(*w),
        }
    }
    let _ = force;
    match sub {
        "install" | "in" if !words.is_empty() && words.iter().all(|w| package_name_ok(w) || package_file_ok(w, &[".rpm"])) => {
            Some(if words.iter().any(|w| w.ends_with(".rpm")) { InstallKind::LocalPackage } else { InstallKind::Packages })
        }
        "refresh" | "ref" if words.is_empty() => Some(InstallKind::Refresh),
        "addrepo" | "ar" => match words.as_slice() {
            [u, alias] if https_url_ok(u) && file_name_ok(alias) => Some(InstallKind::Repository),
            [u] if https_url_ok(u) && u.ends_with(".repo") => Some(InstallKind::Repository),
            _ => None,
        },
        _ => None,
    }
}

fn snap(rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    if !matches!(*sub, "install" | "refresh") {
        return None;
    }
    let mut names = 0;
    for w in tail {
        match *w {
            "--classic" | "--edge" | "--beta" | "--candidate" | "--stable" => {}
            _ if w.strip_prefix("--channel=").is_some_and(|c| !c.is_empty() && c.chars().all(|x| x.is_ascii_alphanumeric() || matches!(x, '/' | '.' | '-' | '_'))) => {}
            _ if !w.starts_with('-') && package_name_ok(w) => names += 1,
            _ => return None,
        }
    }
    (names > 0).then_some(InstallKind::Snap)
}

fn flatpak(rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    let (flags, words): (Vec<&str>, Vec<&str>) = tail.iter().partition(|w| w.starts_with('-'));
    match *sub {
        "install" => {
            let flags_ok = flags.iter().all(|f| matches!(*f, "-y" | "--assumeyes" | "--noninteractive" | "--system" | "--user"));
            (flags_ok && !words.is_empty() && words.iter().all(|w| package_name_ok(w) || w.split('/').all(|p| p.is_empty() || package_name_ok(p))))
                .then_some(InstallKind::Flatpak)
        }
        "remote-add" => {
            let flags_ok = flags.iter().all(|f| matches!(*f, "--if-not-exists" | "--system" | "--user"));
            match words.as_slice() {
                [name, url] if flags_ok && file_name_ok(name) && https_url_ok(url) => Some(InstallKind::Flatpak),
                _ => None,
            }
        }
        _ => None,
    }
}

fn tee(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        [p] if file_in(p, REPO_DIRS) => Some(InstallKind::Repository),
        ["-a" | "--append", p] if file_in(p, REPO_DIRS) || *p == PACMAN_CONF => Some(InstallKind::Repository),
        _ => None,
    }
}

fn curl(rest: &[&str]) -> Option<InstallKind> {
    let mut out: Option<&str> = None;
    let mut url: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i];
        match w {
            "-o" | "--output" => {
                out = Some(rest.get(i + 1)?);
                i += 2;
                continue;
            }
            "--fail" | "--silent" | "--show-error" | "--location" | "--proto" => {
                if w == "--proto" {
                    // `--proto '=https'` only.
                    if rest.get(i + 1) != Some(&"=https") {
                        return None;
                    }
                    i += 1;
                }
            }
            _ if w.starts_with('-') => {
                let cs = shorts(w)?;
                if cs.iter().all(|c| matches!(c, 'f' | 's' | 'S' | 'L')) {
                } else if let Some(pos) = cs.iter().position(|c| *c == 'o') {
                    // `-fsSLo <file>`: `o` last, takes the next word.
                    if pos != cs.len() - 1 || !cs[..pos].iter().all(|c| matches!(c, 'f' | 's' | 'S' | 'L')) {
                        return None;
                    }
                    out = Some(rest.get(i + 1)?);
                    i += 2;
                    continue;
                } else {
                    return None;
                }
            }
            _ if url.is_none() && https_url_ok(w) => url = Some(w),
            _ => return None,
        }
        i += 1;
    }
    (url.is_some() && out.is_some_and(|o| file_in(o, REPO_DIRS))).then_some(InstallKind::Key)
}

fn wget(rest: &[&str]) -> Option<InstallKind> {
    let mut out: Option<&str> = None;
    let mut url: Option<&str> = None;
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i];
        match w {
            "-O" | "-qO" => {
                out = Some(rest.get(i + 1)?);
                i += 2;
                continue;
            }
            "-q" | "--quiet" => {}
            _ if w.starts_with("--output-document=") => out = w.strip_prefix("--output-document="),
            _ if url.is_none() && https_url_ok(w) => url = Some(w),
            _ => return None,
        }
        i += 1;
    }
    (url.is_some() && out.is_some_and(|o| file_in(o, REPO_DIRS))).then_some(InstallKind::Key)
}

fn gpg(rest: &[&str]) -> Option<InstallKind> {
    let mut dearmor = false;
    let mut out: Option<&str> = None;
    let mut inputs = 0;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--dearmor" | "--dearmour" => dearmor = true,
            "--batch" | "--yes" | "--no-tty" | "--quiet" | "-q" => {}
            "-o" | "--output" => {
                out = Some(rest.get(i + 1)?);
                i += 1;
            }
            w if w.starts_with('-') => return None,
            w if word_ok(w) => inputs += 1,
            _ => return None,
        }
        i += 1;
    }
    (dearmor && inputs <= 1 && out.is_some_and(|o| file_in(o, REPO_DIRS))).then_some(InstallKind::Key)
}

fn install_cmd(rest: &[&str]) -> Option<InstallKind> {
    let mut dir = false;
    let mut words = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "-d" | "--directory" => dir = true,
            "-m" | "--mode" => {
                if !mode_ok(rest.get(i + 1)?) {
                    return None;
                }
                i += 1;
            }
            "-o" | "-g" | "--owner" | "--group" => {
                if *rest.get(i + 1)? != "root" {
                    return None;
                }
                i += 1;
            }
            w if w.starts_with('-') => {
                // `-dm0755`, `-m0644`.
                let s = w.strip_prefix('-')?;
                let s = match s.strip_prefix('d') {
                    Some(t) => {
                        dir = true;
                        t
                    }
                    None => s,
                };
                if !s.is_empty() && !s.strip_prefix('m').is_some_and(mode_ok) {
                    return None;
                }
            }
            w => words.push(w),
        }
        i += 1;
    }
    if dir {
        return (!words.is_empty() && words.iter().all(|d| dir_is(d, KEY_DIRS))).then_some(InstallKind::Key);
    }
    match words.as_slice() {
        [src, dest] if word_ok(src) && !src.starts_with('-') && file_in(dest, REPO_DIRS) => Some(InstallKind::Key),
        _ => None,
    }
}

fn mkdir(rest: &[&str]) -> Option<InstallKind> {
    let mut dirs = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "-p" | "--parents" => {}
            "-m" | "--mode" => {
                if !mode_ok(rest.get(i + 1)?) {
                    return None;
                }
                i += 1;
            }
            w if w.starts_with('-') => return None,
            w => dirs.push(w),
        }
        i += 1;
    }
    (!dirs.is_empty() && dirs.iter().all(|d| dir_is(d, KEY_DIRS))).then_some(InstallKind::Key)
}

fn chmod(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        [m, files @ ..] if mode_ok(m) && !files.is_empty() && files.iter().all(|f| file_in(f, REPO_DIRS)) => Some(InstallKind::Key),
        _ => None,
    }
}

fn cp(rest: &[&str]) -> Option<InstallKind> {
    let words: Vec<&str> = rest.iter().copied().filter(|w| *w != "-f" && *w != "--force").collect();
    if words.iter().any(|w| w.starts_with('-')) {
        return None;
    }
    match words.as_slice() {
        [src, dest] if word_ok(src) && (file_in(dest, REPO_DIRS) || dir_is(dest, REPO_DIRS)) => Some(InstallKind::Repository),
        _ => None,
    }
}

/// A package spec a language installer takes: no whitespace, no NUL, not
/// an option, and no `file:` or path (a local folder's install scripts
/// would run as root from a folder an agent can write).
fn spec_ok(w: &str) -> bool {
    !w.is_empty()
        && w.len() <= 512
        && !w.starts_with('-')
        && !w.starts_with('.')
        && !w.starts_with('/')
        && !w.starts_with("file:")
        && !w.starts_with("git+file")
        && w.chars().all(|c| c.is_ascii_graphic())
}

fn js_global(prog: &str, rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    let sub_ok = match prog {
        "npm" => matches!(*sub, "install" | "i" | "add"),
        "pnpm" => matches!(*sub, "add" | "install" | "i"),
        "bun" => matches!(*sub, "add" | "install" | "i"),
        _ => false,
    };
    let global = tail.iter().any(|w| matches!(*w, "-g" | "--global"));
    let flags_ok = tail
        .iter()
        .filter(|w| w.starts_with('-'))
        .all(|w| matches!(*w, "-g" | "--global" | "--no-audit" | "--no-fund" | "--unsafe-perm" | "--silent" | "--quiet" | "-q"));
    let specs: Vec<&&str> = tail.iter().filter(|w| !w.starts_with('-')).collect();
    (sub_ok && global && flags_ok && !specs.is_empty() && specs.iter().all(|w| spec_ok(w))).then_some(InstallKind::Language)
}

fn yarn(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        ["global", "add", specs @ ..] if !specs.is_empty() && specs.iter().all(|w| spec_ok(w)) => Some(InstallKind::Language),
        _ => None,
    }
}

fn pip(rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    if *sub != "install" {
        return None;
    }
    let mut specs = 0;
    let mut i = 0;
    while i < tail.len() {
        match tail[i] {
            "-U" | "--upgrade" | "-q" | "--quiet" | "--no-cache-dir" | "--break-system-packages" | "--pre" | "--no-deps" | "--force-reinstall"
            | "--ignore-installed" | "--root-user-action=ignore" => {}
            "-r" | "--requirement" => {
                let f = tail.get(i + 1)?;
                if f.starts_with('-') || !word_ok(f) {
                    return None;
                }
                specs += 1;
                i += 1;
            }
            "-i" | "--index-url" | "--extra-index-url" => {
                if !https_url_ok(tail.get(i + 1)?) {
                    return None;
                }
                i += 1;
            }
            w if spec_ok(w) => specs += 1,
            _ => return None,
        }
        i += 1;
    }
    (specs > 0).then_some(InstallKind::Language)
}

fn python_m_pip(rest: &[&str]) -> Option<InstallKind> {
    match rest {
        ["-m", "pip", tail @ ..] => pip(tail),
        _ => None,
    }
}

fn pipx(rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    let flags_ok = tail.iter().filter(|w| w.starts_with('-')).all(|w| matches!(*w, "--global" | "--force" | "-f"));
    let specs: Vec<&&str> = tail.iter().filter(|w| !w.starts_with('-')).collect();
    (*sub == "install" && flags_ok && !specs.is_empty() && specs.iter().all(|w| spec_ok(w))).then_some(InstallKind::Language)
}

fn gem(rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    if *sub != "install" {
        return None;
    }
    let mut specs = 0;
    let mut i = 0;
    while i < tail.len() {
        match tail[i] {
            "--no-document" | "-N" | "--conservative" => {}
            "-v" | "--version" => {
                let v = tail.get(i + 1)?;
                if !v.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '~' | '>' | '=' | '<' | ' ')) {
                    return None;
                }
                i += 1;
            }
            w if spec_ok(w) => specs += 1,
            _ => return None,
        }
        i += 1;
    }
    (specs > 0).then_some(InstallKind::Language)
}

fn cargo(rest: &[&str]) -> Option<InstallKind> {
    let (sub, tail) = rest.split_first()?;
    if *sub != "install" {
        return None;
    }
    let mut specs = 0;
    let mut i = 0;
    while i < tail.len() {
        match tail[i] {
            "--locked" | "-f" | "--force" | "--all-features" => {}
            "--version" | "--vers" | "--features" | "-F" => {
                let v = tail.get(i + 1)?;
                if v.starts_with('-') || !spec_ok(v) {
                    return None;
                }
                i += 1;
            }
            w if spec_ok(w) => specs += 1,
            _ => return None,
        }
        i += 1;
    }
    (specs > 0).then_some(InstallKind::Language)
}

#[cfg(test)]
#[path = "sudo_tests.rs"]
mod tests;

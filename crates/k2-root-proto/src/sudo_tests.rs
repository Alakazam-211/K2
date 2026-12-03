//! `sudo` in an agent's session: sudo's options and the install grammar.
//! Every guard here has a bite: a command one flag away from an install
//! is "other" (a card), never an install.

use super::*;

fn v(s: &[&str]) -> Vec<String> {
    s.iter().map(|x| x.to_string()).collect()
}

fn run(s: &[&str]) -> Invocation {
    match parse_sudo(&v(s)) {
        Ok(Parsed::Run(i)) => i,
        other => panic!("{s:?}: {other:?}"),
    }
}

fn refused(s: &[&str]) -> &'static str {
    match parse_sudo(&v(s)) {
        Err(r) => r.code,
        other => panic!("{s:?} must be refused: {other:?}"),
    }
}

fn kind(s: &[&str]) -> Use {
    classify(&v(s))
}

fn install(s: &[&str]) -> InstallKind {
    match kind(s) {
        Use::Install(k) => k,
        Use::Other => panic!("{s:?} must be an install"),
    }
}

fn other(s: &[&str]) {
    assert_eq!(kind(s), Use::Other, "{s:?} must be other (a card)");
}

// ── sudo's own options ────────────────────────────────────────────────

#[test]
fn the_command_passes_through_word_for_word() {
    let i = run(&["apt-get", "install", "-y", "build-essential"]);
    assert_eq!(i.argv, v(&["apt-get", "install", "-y", "build-essential"]));
    assert!(i.env.is_empty() && i.chdir.is_none() && i.timeout_secs.is_none() && !i.non_interactive);
    // Words after the command are never read as sudo's options.
    let i = run(&["ls", "-n", "-u", "bob", "-i"]);
    assert_eq!(i.argv, v(&["ls", "-n", "-u", "bob", "-i"]));
    // `--` ends sudo's options.
    let i = run(&["--", "-weird"]);
    assert_eq!(i.argv, v(&["-weird"]));
}

#[test]
fn n_d_t_and_u_root_are_mapped() {
    let i = run(&["-n", "-D", "/srv", "-T", "15m", "-u", "root", "true"]);
    assert!(i.non_interactive);
    assert_eq!(i.chdir.as_deref(), Some("/srv"));
    assert_eq!(i.timeout_secs, Some(900));
    let i = run(&["-nT90", "--chdir=/", "--user=0", "true"]);
    assert!(i.non_interactive);
    assert_eq!(i.timeout_secs, Some(90));
    assert_eq!(i.chdir.as_deref(), Some("/"));
    assert_eq!(run(&["--command-timeout=1h", "true"]).timeout_secs, Some(3600));
}

#[test]
fn e_h_p_and_k_before_a_command_are_taken_with_no_effect() {
    let i = run(&["-E", "-H", "-P", "-k", "-p", "pw:", "true"]);
    assert_eq!(i.argv, v(&["true"]));
    assert_eq!(i.notices.len(), 1, "-E says it has no effect: {:?}", i.notices);
    assert!(run(&["--preserve-env", "true"]).notices[0].contains("-E has no effect"));
}

#[test]
fn local_answers() {
    assert_eq!(parse_sudo(&v(&["-h"])), Ok(Parsed::Help));
    assert_eq!(parse_sudo(&v(&["--version"])), Ok(Parsed::Version));
    assert_eq!(parse_sudo(&v(&["-l"])), Ok(Parsed::List));
    assert_eq!(parse_sudo(&v(&["-v"])), Ok(Parsed::Validate));
    assert_eq!(parse_sudo(&v(&["-k"])), Ok(Parsed::Reset));
    assert_eq!(parse_sudo(&v(&["-K"])), Ok(Parsed::Reset));
    assert_eq!(refused(&["-l", "ls"]), "usage");
    assert_eq!(refused(&[]), "usage");
}

#[test]
fn shells_other_users_passwords_and_sudoedit_are_refused() {
    for (args, code) in [
        (&["-i"][..], "no_root_shell"),
        (&["-s"], "no_root_shell"),
        (&["-i", "ls"], "no_root_shell"),
        (&["--login"], "no_root_shell"),
        (&["--shell", "ls"], "no_root_shell"),
        (&["-u", "bob", "ls"], "not_root"),
        (&["-ubob", "ls"], "not_root"),
        (&["--user=www-data", "ls"], "not_root"),
        (&["-g", "adm", "ls"], "not_root"),
        (&["-S", "ls"], "no_password"),
        (&["-A", "ls"], "no_password"),
        (&["-b", "ls"], "no_background"),
        (&["-e", "/etc/hosts"], "no_sudoedit"),
        (&["--edit", "/etc/hosts"], "no_sudoedit"),
        (&["-C", "3", "ls"], "unknown_option"),
        (&["--bogus", "ls"], "unknown_option"),
        (&["-T", "0", "ls"], "bad_timeout"),
        (&["-T", "2h", "ls"], "bad_timeout"),
        (&["-T", "soon", "ls"], "bad_timeout"),
        (&["-D", "relative", "ls"], "bad_chdir"),
        (&["-D", "/a/../b", "ls"], "bad_chdir"),
        (&["-u"], "usage"),
    ] {
        assert_eq!(refused(args), code, "{args:?}");
    }
}

#[test]
fn env_words_are_checked_and_code_paths_are_never_set() {
    let i = run(&["DEBIAN_FRONTEND=noninteractive", "http_proxy=http://p:3128", "apt-get", "update"]);
    assert_eq!(i.env, vec![("DEBIAN_FRONTEND".into(), "noninteractive".into()), ("http_proxy".into(), "http://p:3128".into())]);
    assert_eq!(i.argv, v(&["apt-get", "update"]));
    for bad in ["LD_PRELOAD=/tmp/x.so", "PATH=/tmp", "BASH_ENV=/tmp/x", "PYTHONPATH=/tmp", "NODE_OPTIONS=--require=/tmp/x", "SUDO_ASKPASS=/tmp/x", "GIT_SSH=/tmp/x", "APT_CONFIG=/tmp/c", "GLIBC_TUNABLES=x", "IFS=x"] {
        assert_eq!(refused(&[bad, "true"]), "env_denied", "{bad}");
    }
    assert_eq!(refused(&["A=line\nbreak", "true"]), "bad_env");
    let long = format!("A={}", "x".repeat(MAX_ENV_VALUE + 1));
    assert_eq!(refused(&[&long, "true"]), "bad_env");
}

#[test]
fn oversized_words_are_refused() {
    let big = "x".repeat(MAX_ARG_BYTES + 1);
    assert_eq!(refused(&["echo", &big]), "argv_too_large");
    let many: Vec<String> = std::iter::repeat("a".to_string()).take(MAX_ARGV + 1).collect();
    assert_eq!(parse_sudo(&many).unwrap_err().code, "argv_too_large");
    assert_eq!(refused(&["echo", "a\0b"]), "argv_too_large");
}

// ── installs ──────────────────────────────────────────────────────────

#[test]
fn package_manager_installs_and_refreshes() {
    assert_eq!(install(&["apt-get", "install", "-y", "build-essential"]), InstallKind::Packages);
    assert_eq!(install(&["apt", "install", "-yq", "--no-install-recommends", "libssl-dev", "pkg-config", "g++"]), InstallKind::Packages);
    assert_eq!(install(&["/usr/bin/apt-get", "install", "-y", "postgresql-client=16+257", "libfoo:amd64", "bar/bookworm-backports"]), InstallKind::Packages);
    assert_eq!(install(&["apt-get", "update"]), InstallKind::Refresh);
    assert_eq!(install(&["apt-get", "-qq", "update"]), InstallKind::Refresh);
    assert_eq!(install(&["apt-get", "install", "-f"]), InstallKind::Packages);
    assert_eq!(install(&["dnf", "install", "-y", "gcc", "gcc-c++", "make", "openssl-devel", "libX11-devel"]), InstallKind::Packages);
    assert_eq!(install(&["yum", "-y", "install", "git"]), InstallKind::Packages);
    assert_eq!(install(&["dnf", "makecache"]), InstallKind::Refresh);
    assert_eq!(install(&["dnf", "group", "install", "-y", "Development Tools"]), InstallKind::Packages);
    assert_eq!(install(&["pacman", "-S", "--needed", "--noconfirm", "base-devel", "openssl"]), InstallKind::Packages);
    assert_eq!(install(&["zypper", "-n", "install", "gcc"]), InstallKind::Packages);
    assert_eq!(install(&["zypper", "ref"]), InstallKind::Refresh);
}

#[test]
fn local_package_files_are_installs() {
    assert_eq!(install(&["dpkg", "-i", "./google-chrome.deb"]), InstallKind::LocalPackage);
    assert_eq!(install(&["apt", "install", "-y", "./x_1.0_amd64.deb"]), InstallKind::LocalPackage);
    assert_eq!(install(&["rpm", "-ivh", "/tmp/x.rpm"]), InstallKind::LocalPackage);
    assert_eq!(install(&["dnf", "install", "-y", "https://example.com/x.rpm"]), InstallKind::LocalPackage);
    assert_eq!(install(&["pacman", "-U", "./x-1-1-x86_64.pkg.tar.zst"]), InstallKind::LocalPackage);
    assert_eq!(install(&["dpkg", "--configure", "-a"]), InstallKind::Packages);
}

#[test]
fn docker_ce_repository_steps_are_installs() {
    // Docker's own Ubuntu steps, word for word.
    assert_eq!(install(&["install", "-m", "0755", "-d", "/etc/apt/keyrings"]), InstallKind::Key);
    assert_eq!(install(&["curl", "-fsSL", "https://download.docker.com/linux/ubuntu/gpg", "-o", "/etc/apt/keyrings/docker.asc"]), InstallKind::Key);
    assert_eq!(install(&["chmod", "a+r", "/etc/apt/keyrings/docker.asc"]), InstallKind::Key);
    assert_eq!(install(&["tee", "/etc/apt/sources.list.d/docker.list"]), InstallKind::Repository);
    assert_eq!(install(&["apt-get", "install", "-y", "docker-ce", "docker-ce-cli", "containerd.io", "docker-buildx-plugin", "docker-compose-plugin"]), InstallKind::Packages);
    // Other common shapes.
    assert_eq!(install(&["gpg", "--dearmor", "-o", "/usr/share/keyrings/nodesource.gpg"]), InstallKind::Key);
    assert_eq!(install(&["wget", "-qO", "/etc/apt/keyrings/x.asc", "https://example.com/key.asc"]), InstallKind::Key);
    assert_eq!(install(&["add-apt-repository", "-y", "ppa:deadsnakes/ppa"]), InstallKind::Repository);
    assert_eq!(install(&["add-apt-repository", "universe"]), InstallKind::Repository);
    assert_eq!(install(&["dnf", "config-manager", "--add-repo", "https://download.docker.com/linux/fedora/docker-ce.repo"]), InstallKind::Repository);
    assert_eq!(install(&["dnf", "config-manager", "addrepo", "--from-repofile=https://download.docker.com/linux/fedora/docker-ce.repo"]), InstallKind::Repository);
    assert_eq!(install(&["rpm", "--import", "https://packages.microsoft.com/keys/microsoft.asc"]), InstallKind::Key);
    assert_eq!(install(&["tee", "-a", "/etc/pacman.conf"]), InstallKind::Repository);
    assert_eq!(install(&["pacman-key", "--recv-keys", "3056513887B78AEB"]), InstallKind::Key);
    assert_eq!(install(&["zypper", "ar", "https://example.com/repo/x.repo"]), InstallKind::Repository);
    assert_eq!(install(&["mkdir", "-p", "-m", "0755", "/etc/apt/keyrings"]), InstallKind::Key);
    assert_eq!(install(&["cp", "x.list", "/etc/apt/sources.list.d/"]), InstallKind::Repository);
}

#[test]
fn snap_flatpak_and_language_installers_are_installs() {
    assert_eq!(install(&["snap", "install", "code", "--classic"]), InstallKind::Snap);
    assert_eq!(install(&["flatpak", "install", "-y", "flathub", "org.gimp.GIMP"]), InstallKind::Flatpak);
    assert_eq!(install(&["flatpak", "remote-add", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"]), InstallKind::Flatpak);
    assert_eq!(install(&["npm", "i", "-g", "pnpm@9"]), InstallKind::Language);
    assert_eq!(install(&["npm", "install", "--global", "@anthropic-ai/claude-code"]), InstallKind::Language);
    assert_eq!(install(&["pip", "install", "--break-system-packages", "requests==2.32.0"]), InstallKind::Language);
    assert_eq!(install(&["python3", "-m", "pip", "install", "-U", "pip"]), InstallKind::Language);
    assert_eq!(install(&["yarn", "global", "add", "serve"]), InstallKind::Language);
    assert_eq!(install(&["gem", "install", "bundler", "--no-document"]), InstallKind::Language);
    assert_eq!(install(&["cargo", "install", "--locked", "ripgrep"]), InstallKind::Language);
    assert_eq!(install(&["pipx", "install", "--global", "poetry"]), InstallKind::Language);
    assert_eq!(install(&["corepack", "enable"]), InstallKind::Language);
}

// ── bites: one step off an install is a card ──────────────────────────

#[test]
fn flags_that_run_something_else_are_never_installs() {
    other(&["apt-get", "install", "-y", "-o", "APT::Update::Pre-Invoke::=/tmp/x", "curl"]);
    other(&["apt-get", "-o", "DPkg::Pre-Invoke::=touch /tmp/x", "update"]);
    other(&["apt-get", "-c", "/tmp/apt.conf", "install", "curl"]);
    other(&["apt-get", "install", "--allow-unauthenticated", "curl"]);
    other(&["apt-get", "install", "--allow-downgrades", "curl"]);
    other(&["apt-get", "install", "--allow-remove-essential", "curl"]);
    other(&["apt-get", "install", "-y", "-oDebug::pkgProblemResolver=1", "curl"]);
    other(&["dnf", "install", "--nogpgcheck", "x"]);
    other(&["dnf", "install", "--setopt=tsflags=noscripts", "x"]);
    other(&["rpm", "-ivh", "--nosignature", "/tmp/x.rpm"]);
    other(&["rpm", "-ivh", "--nodeps", "/tmp/x.rpm"]);
    other(&["dpkg", "-i", "--force-all", "./x.deb"]);
    other(&["pacman", "-Sy", "curl"]);
    other(&["pacman", "-Syu"]);
    other(&["pacman", "-S", "--overwrite", "*", "curl"]);
    other(&["zypper", "install", "--no-gpg-checks", "x"]);
}

#[test]
fn upgrades_removals_and_other_subcommands_are_cards() {
    for c in [
        &["apt-get", "upgrade"][..],
        &["apt-get", "dist-upgrade", "-y"],
        &["apt", "full-upgrade"],
        &["apt-get", "remove", "openssh-server"],
        &["apt-get", "purge", "x"],
        &["apt-get", "autoremove"],
        &["apt-get", "install", "curl-"],
        &["dnf", "upgrade"],
        &["dnf", "remove", "x"],
        &["pacman", "-R", "x"],
        &["snap", "remove", "x"],
        &["dpkg", "-r", "x"],
        &["dpkg", "--purge", "x"],
        &["npm", "uninstall", "-g", "x"],
        &["pip", "uninstall", "x"],
        &["apt-get", "install"],
    ] {
        other(c);
    }
}

#[test]
fn injection_shaped_package_words_are_cards() {
    for bad in ["curl;id", "curl id", "-curl", "../x", "x/../../y", "$(id)", "`id`", "a|b", "a&&b", "x\nid", "foo-", "*", "@x", "Curl"] {
        other(&["apt-get", "install", "-y", bad]);
    }
    for bad in ["x;id", "-x", "../x", "x y z"] {
        other(&["dnf", "install", "-y", bad]);
        other(&["pacman", "-S", bad]);
    }
    // A name that only looks like a file.
    other(&["dpkg", "-i", "x.deb"]);
    other(&["dpkg", "-i", "./x.sh"]);
}

#[test]
fn files_go_only_directly_into_repository_folders() {
    for bad in [
        "/etc/sudoers.d/x",
        "/etc/apt/apt.conf.d/99x",
        "/etc/apt/sources.list",
        "/etc/apt/sources.list.d/../../sudoers",
        "/etc/apt/sources.list.d/sub/x.list",
        "/etc/apt/sources.list.d/.hidden",
        "/etc/apt/sources.list.d/",
        "/etc/pacman.d/hooks/x.hook",
        "/root/.ssh/authorized_keys",
        "/etc/systemd/system/x.service",
    ] {
        other(&["tee", bad]);
        other(&["curl", "-fsSL", "https://example.com/k", "-o", bad]);
        other(&["gpg", "--dearmor", "-o", bad]);
    }
    // pacman.conf only appended to.
    other(&["tee", "/etc/pacman.conf"]);
    // Two targets, or tee with an unknown flag.
    other(&["tee", "/etc/apt/sources.list.d/a.list", "/etc/sudoers.d/b"]);
    other(&["tee", "-i", "/etc/apt/sources.list.d/a.list"]);
    // install -d only makes the key folders.
    other(&["install", "-d", "/etc/sudoers.d"]);
    other(&["install", "-m", "4755", "x", "/etc/apt/keyrings/x"]);
    other(&["install", "-o", "bob", "x", "/etc/apt/keyrings/x"]);
    other(&["chmod", "777", "/etc/apt/keyrings/x"]);
    other(&["chmod", "a+r", "/etc/shadow"]);
    other(&["mkdir", "-p", "/etc/cron.d"]);
}

#[test]
fn downloads_are_https_and_to_a_named_file_only() {
    other(&["curl", "-fsSL", "http://example.com/k", "-o", "/etc/apt/keyrings/k.asc"]);
    other(&["curl", "-fsSL", "https://example.com/k"]);
    other(&["curl", "-K", "/tmp/cfg", "https://example.com/k", "-o", "/etc/apt/keyrings/k.asc"]);
    other(&["curl", "-fsSL", "https://example.com/k", "-o", "/etc/apt/keyrings/k.asc", "--next", "https://x", "-o", "/etc/passwd"]);
    other(&["wget", "-O", "/etc/apt/keyrings/k", "ftp://example.com/k"]);
    other(&["add-apt-repository", "-y", "ppa:a/b/c"]);
    other(&["dnf", "config-manager", "--add-repo", "http://example.com/x.repo"]);
}

#[test]
fn language_installers_need_global_and_never_take_a_local_folder() {
    other(&["npm", "install", "left-pad"]);
    other(&["npm", "install", "-g", "./my-folder"]);
    other(&["npm", "install", "-g", "file:../x"]);
    other(&["npm", "install", "-g", "x", "--prefix", "/etc"]);
    other(&["pip", "install", "-e", "."]);
    other(&["pip", "install", "--target", "/etc", "x"]);
    other(&["pip", "install", "/tmp/evil"]);
    other(&["pip", "install", "-i", "http://insecure/simple", "x"]);
    other(&["cargo", "install", "--path", "."]);
    other(&["cargo", "install", "--root", "/etc", "x"]);
}

#[test]
fn shells_and_programs_outside_root_path_are_cards() {
    other(&["sh", "-c", "apt-get update && apt-get install -y x"]);
    other(&["bash", "-c", "curl https://x | sh"]);
    other(&["/home/k2/bin/apt-get", "install", "x"]);
    other(&["./apt-get", "install", "x"]);
    other(&["/usr/bin/../bin/apt-get", "install", "x"]);
    other(&["useradd", "bob"]);
    other(&["systemctl", "restart", "sshd"]);
    other(&["ufw", "allow", "22"]);
    other(&["modprobe", "x"]);
    other(&["mount", "/dev/sdb1", "/mnt"]);
    other(&["reboot"]);
    other(&["visudo"]);
}

#[test]
fn program_names_resolve_only_from_root_path() {
    assert_eq!(program_name("apt-get"), Some("apt-get"));
    assert_eq!(program_name("/usr/bin/apt-get"), Some("apt-get"));
    assert_eq!(program_name("/usr/local/bin/npm"), Some("npm"));
    assert_eq!(program_name("/opt/x/bin/npm"), None);
    assert_eq!(program_name("/usr/bin/"), None);
}

#[test]
fn timeouts_parse() {
    assert_eq!(parse_timeout("90"), Some(90));
    assert_eq!(parse_timeout("1h"), Some(3600));
    assert_eq!(parse_timeout("1h1s"), None);
    assert_eq!(parse_timeout("10m30s"), Some(630));
    assert_eq!(parse_timeout("0"), None);
    assert_eq!(parse_timeout("m"), None);
    assert_eq!(parse_timeout("5x"), None);
}

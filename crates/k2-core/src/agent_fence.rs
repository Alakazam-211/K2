//! Agent Isolation M1 (`plan-agent-isolation-build-v1` §3.1 steps 2–3, §4):
//! the exec helper that puts an agent's terminal into its own cgroup and,
//! when the owner turned the agent's folder fence on, under a Landlock
//! fence, before the agent's program runs.
//!
//! The daemon starts every isolated session as
//! `k2-daemon --agent-exec -- <program> <args…>` with the plan in the
//! environment ([`ENV_SPEC`], a JSON [`ExecSpec`]). The helper, already the
//! session's child (same pid, same PTY, same session):
//! 1. joins its agent's cgroup (writes `0` to its `cgroup.procs`) and
//!    reads `/proc/self/cgroup` back: anything else ends the spawn;
//! 2. with a fence: sets no-new-privileges and applies one Landlock
//!    ruleset (the [`FenceView`]): read-write for the workspace, its
//!    private temp dir, its own harness login (of Claude Code's project
//!    folders, only its own workspace's) and the shared build caches;
//!    read-only for the system and the toolchains; nothing else. No rule
//!    covers `/sys/fs/cgroup` for writing or `~/.k2` (only its CLI, the
//!    daemon's port file and its own login slot), so the agent can't leave
//!    its cgroup, read the owner token or open a sibling's folder;
//! 3. drops its own environment and `exec`s the program with the session's.
//!
//! The helper itself runs with a fixed environment ([`helper_env`]): the
//! plan, a few names of the daemon's own ([`helper_own_names`]), and the program's
//! environment carried as data ([`ENV_ENTRY`]), which applies only to the
//! program, after the cgroup and the fence.
//!
//! Every failure ends the spawn with one line on the terminal and exit
//! 126: an isolated session never runs outside its cgroup or unfenced
//! ("never silently unfenced", plan §6 ground rules).
//!
//! The same code runs for both terminal backends (k2-ptyd and the
//! in-process one), so neither needs async-signal-safe code after `fork`.
//!
//! Linux only. Elsewhere [`run_from_args`] refuses (the daemon never
//! wraps a spawn there).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The helper's first argument (`k2-daemon --agent-exec -- <argv…>`).
pub const ARG: &str = "--agent-exec";
/// The helper's plan, as JSON (removed before the program runs).
pub const ENV_SPEC: &str = "K2_AGENT_EXEC";
/// The program's environment as the helper is handed it: one variable per
/// entry, `<ENV_ENTRY><n>` = `NAME=value`, numbered from 0
/// ([`ExecSpec::env`] says how many). One string each, so the whole may be
/// as large as any environment.
pub const ENV_ENTRY: &str = "K2_AGENT_EXEC_ENV_";
/// The helper's exit status when it refuses to start the program.
pub const EXIT_REFUSED: i32 = 126;

/// What the helper does before `exec`. Unknown fields are refused: the
/// whole spec is read and checked before anything runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecSpec {
    /// Format version (1).
    pub v: u32,
    /// How many [`ENV_ENTRY`] variables hold the program's environment; the
    /// program gets those and nothing else of the helper's own. `None`: the
    /// plan carries none, and the program gets this process's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<usize>,
    /// The agent cgroup's directory (`/sys/fs/cgroup/<unit>/agents/a-<ws>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cgroup: Option<String>,
    /// M1b: the root helper moves this process into the agent's root-owned
    /// cgroup (this directory) once the spawn reports its pid; the helper
    /// waits for it (bounded), and runs nothing until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_cgroup: Option<String>,
    /// 0.47.1 walls, record mode only: a file the daemon writes when the
    /// root helper didn't place this process. Seen while waiting for
    /// [`ExecSpec::wait_cgroup`], the helper removes it and runs the program
    /// unplaced (record mode degrades; the daemon records it). Refused
    /// beside the terminal device rule ([`degrade_allowed`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degrade: Option<String>,
    /// The folder fence, when the agent's owner turned it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fence: Option<FenceView>,
    /// Variables removed before `exec` (both terminal backends start the
    /// child with the daemon's whole environment, so only the helper can
    /// take one away).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unset: Vec<String>,
    /// Variables set before `exec`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
    /// M2: the Unix-socket block (fenced sessions only): the helper stays
    /// as the session's supervisor ([`crate::agent_sockblock`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sockblock: Option<crate::agent_sockblock::BlockSpec>,
    /// A fenced session's terminal devices ([`crate::agent_terminals`]): a
    /// mode only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminals: Option<crate::agent_terminals::TerminalsSpec>,
}

/// One fence: the paths the agent may open. Paths that don't exist are
/// skipped, except `required` ones (the workspace).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FenceView {
    pub rw: Vec<String>,
    pub ro: Vec<String>,
    #[serde(default)]
    pub required: Vec<String>,
}

// ── the default view (plan §4, hard-coded for M1: no grant table) ─────

/// What [`default_view`] needs.
pub struct ViewInputs<'a> {
    pub home: &'a Path,
    pub k2_home: &'a Path,
    /// The agent's workspace folder.
    pub workspace: &'a Path,
    /// The agent's private temp dir (made by the daemon, 0700).
    pub tmp_dir: &'a Path,
    /// What the daemon gives the view by name ([`given_names`]): `PATH`, the
    /// program folders, and each harness home variable, the login this
    /// session runs on. Never the session's environment.
    pub given: &'a BTreeMap<String, String>,
    /// The secrets folder the vault made for this session (review V2: never
    /// taken from the environment, which a spawn caller can set).
    pub own_secrets: Option<&'a Path>,
    /// The harness launchers this session runs, as found on its PATH (not
    /// resolved): a launcher that links into its own install under `$HOME`
    /// (Claude Code's `~/.local/bin/claude` → `~/.local/share/claude/versions/<v>`)
    /// gets that install read-only ([`launcher_roots`]). Empty: none.
    pub launchers: &'a [PathBuf],
    /// Every workspace folder registered on this server
    /// ([`registered_workspaces`]): a Claude Code project folder another
    /// workspace's path also names is never opened ([`claude_project_dir`]).
    /// `None`: not known, and no Claude Code project folder is opened.
    pub workspaces: Option<&'a [PathBuf]>,
}

/// System paths an agent reads (and executes from). Not `/run` as a whole
/// ([`RUN_RO`]).
pub const SYSTEM_RO: &[&str] = &[
    "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/etc", "/opt", "/nix", "/snap", "/var",
    "/proc", "/sys", "/dev", "/tmp", "/home/linuxbrew/.linuxbrew",
];

/// The only folders under `/run` an agent reads: where the resolvers keep
/// the `resolv.conf` that `/etc/resolv.conf` links to (a folder, not the
/// file: they replace it by rename). Nothing else there: `/run` holds the
/// services' credentials (`/run/credentials/<unit>`, where the daemon's
/// vault key can be), container secrets (`/run/secrets`), each user's
/// runtime folder (`/run/user/<uid>`: buses and agent sockets) and whatever
/// a service adds later.
pub const RUN_RO: &[&str] = &["/run/systemd/resolve", "/run/NetworkManager", "/run/resolvconf", "/run/connman"];

/// Devices a terminal program writes.
pub const DEVICES_RW: &[&str] = &[
    "/dev/null", "/dev/zero", "/dev/full", "/dev/random", "/dev/urandom", "/dev/tty", "/dev/pts", "/dev/ptmx", "/dev/shm",
];

/// Toolchains and non-secret dotfiles under `$HOME`, read-only.
pub const HOME_RO: &[&str] = &[
    ".rustup", ".cargo/bin", ".cargo/env", ".nvm", ".bun/bin", ".deno/bin",
    ".local/bin", ".local/share/pnpm", ".pyenv", ".volta", ".gitconfig", ".config/git", ".bashrc", ".bash_profile",
    ".profile", ".zshrc", ".zshenv", ".zprofile", ".inputrc", ".tmux.conf", ".vimrc", ".config/nvim", ".editorconfig",
    ".npmrc.k2-allowed",
];

/// Folders under `$HOME` that hold programs the agent CLIs or the person
/// run (installs, tool managers, their shims and versions, and the caches
/// installs hard-link from), or that the owner's builds run from (the
/// shared build and package caches: a fenced session has its own,
/// [`FENCE_CACHE_ENV`]): read-only to a fenced session, and no read-write
/// rule may reach into them (one that would is left out, one holding one is
/// opened around it), so an agent can't swap a program another session
/// starts or a build later runs. Every `PATH` entry under `$HOME` at
/// view-build time counts too ([`program_dirs`]).
pub const HOME_PROGRAMS: &[&str] = &[
    ".local/bin", ".cargo/bin", ".rustup", ".bun", ".deno", ".nvm", ".pyenv", ".volta", ".asdf", ".npm-global",
    ".local/share/pnpm", ".local/share/fnm", ".fnm", ".nodenv", ".rbenv", ".goenv", ".local/share/mise", "go/bin",
    ".dotnet/tools", ".local/share/uv/tools", ".sdkman", ".cache/uv", ".cargo/registry", ".cargo/git", "go/pkg/mod",
    ".cache/go-build", ".cache/pip", ".cache/yarn", ".cache/pnpm",
];

/// Shared caches a fenced session still writes: only npm's, whose entries
/// are checked against their hash on every read. Every other build or
/// package cache the owner's builds and tools run from is the session's
/// own ([`FENCE_CACHE_ENV`]).
pub const HOME_CACHES_RW: &[&str] = &[".npm"];

/// The build and package caches a fenced session gets of its own, under
/// its agent's cache folder ([`fence_cache_dir`]), by environment (variable,
/// sub-folder): the shared ones (`~/.cargo/registry` and `git`, Go's module
/// and build caches, pip's, uv's, yarn's, pnpm's store and cache, bun's)
/// are never written from inside the fence, since the owner's builds and
/// tools run what they hold. `CARGO_HOME` is the agent's own folder with
/// a link to the owner's `config.toml` ([`prepare_harness_homes`]).
pub const FENCE_CACHE_ENV: &[(&str, &str)] = &[
    ("CARGO_HOME", "cargo"),
    ("GOMODCACHE", "go-mod"),
    ("GOCACHE", "go-build"),
    ("PIP_CACHE_DIR", "pip"),
    ("UV_CACHE_DIR", "uv"),
    ("YARN_CACHE_FOLDER", "yarn"),
    ("npm_config_store_dir", "pnpm-store"),
    ("npm_config_cache_dir", "pnpm-cache"),
    ("BUN_INSTALL_CACHE_DIR", "bun"),
];

/// The agent's own cache folder: `cache` beside its private temp dir
/// (`~/.k2/agents/<workspace>/cache`).
pub fn fence_cache_dir(tmp_dir: &Path) -> PathBuf {
    tmp_dir.parent().unwrap_or(tmp_dir).join("cache")
}

/// Claude Code's config folder variable (a slot, or the tool's own home).
const CLAUDE_VAR: &str = "CLAUDE_CONFIG_DIR";

/// Folders Claude Code writes in its config folder on every run. A fenced
/// session opens that folder's entries one by one (never the folder: it
/// holds every workspace's `projects/<name>`), so it can't make a new entry
/// there; [`prepare_claude_home`] makes these first.
pub const CLAUDE_SESSION_DIRS: &[&str] =
    &["todos", "shell-snapshots", "statsig", "session-env", "file-history", "plans", "debug", "paste-cache", "sessions"];

/// The longest project folder name Claude Code uses as is; a longer one
/// gets a hash added, which K2 doesn't compute, so nothing is opened.
pub const CLAUDE_PROJECT_NAME_MAX: usize = 200;

/// Entries of a Claude Code config folder (and its `.claude.json` beside
/// `~/.claude`) a fenced session only reads: what sets the commands other
/// sessions run (settings, hooks, plugins with their hooks and MCP servers,
/// `.claude.json`'s MCP servers) and what steers them (skills, agents,
/// commands, `CLAUDE.md`), as a slot's links to the shared ones already are,
/// a local install (`local`: the program other sessions run), and the files
/// each session sources before its commands (`shell-snapshots`,
/// `session-env`: shared by every session). `ide` (IDE connection tokens)
/// isn't opened at all.
pub const CLAUDE_READ_ONLY_ENTRIES: &[&str] =
    &["settings.json", "settings.local.json", "hooks", "plugins", "skills", "agents", "commands", "CLAUDE.md", ".claude.json", "local", "shell-snapshots", "session-env"];

/// Entries of a Codex home (`~/.codex` or a slot) a fenced session only
/// reads: what sets the commands other sessions run (`config.toml`'s notify
/// and MCP servers, `hooks.json`, plugins, rules) and what steers them
/// (skills, prompts, `AGENTS.md`), as a slot's links to them already are.
pub const CODEX_READ_ONLY_ENTRIES: &[&str] = &["config.toml", "hooks.json", "plugins", "rules", "skills", "prompts", "AGENTS.md", "shell_snapshots"];

/// Folders Codex writes in its home. A fenced session opens that home's
/// entries one by one (so its settings can be read-only), so it can't make
/// a new entry there; [`prepare_harness_homes`] makes these first, and the
/// `-wal` / `-shm` files of each SQLite database there.
pub const CODEX_HOME_DIRS: &[&str] = &["sessions", "archived_sessions", "log", "tmp", ".tmp", "memories", "shell_snapshots", "cache"];

/// A harness home opened entry by entry (not as one folder): its read-only
/// entries and the folders made first. `None`: one read-write rule. Gemini's
/// stays one read-write rule: opened entry by entry, a fenced Gemini (0.71)
/// stopped before its first model call and never went on (it can't make or
/// remove entries at the top of its home then); its settings are writable
/// inside the fence (HONEST LIMITS in `k2 study isolation`).
fn carved_home(var: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match var {
        "CODEX_HOME" => Some((CODEX_READ_ONLY_ENTRIES, CODEX_HOME_DIRS)),
        "GROK_HOME" => Some((GROK_READ_ONLY_ENTRIES, GROK_HOME_DIRS)),
        _ => None,
    }
}

/// Entries of a Grok home a fenced session only reads: its settings and MCP
/// servers (`config.toml`), plugins, skills, folder trust, hooks, and its
/// own install and helpers (`bin`, `downloads`, `vendor`, `bundled`, `grove`:
/// programs other sessions run).
pub const GROK_READ_ONLY_ENTRIES: &[&str] =
    &["config.toml", "installed-plugins", "plugins", "skills", "trusted_folders.toml", "hooks", "AGENTS.md", "bin", "downloads", "vendor", "bundled", "grove"];

/// Folders Grok writes in its home, made first ([`CODEX_HOME_DIRS`]).
pub const GROK_HOME_DIRS: &[&str] = &[
    "sessions", "logs", "memory", "memory-v2", "memtrace", "process-records", "upload_queue", "long-running-background-tasks",
    "marketplace-cache", "worktrees", "relocations",
];

/// The harness homes a session may run on: env var, default dir, default
/// extra file.
const HARNESS_HOMES: &[(&str, &str, Option<&str>)] = &[
    ("CLAUDE_CONFIG_DIR", ".claude", Some(".claude.json")),
    ("CODEX_HOME", ".codex", None),
    ("GROK_HOME", ".grok", None),
    ("GEMINI_HOME", ".gemini", None),
];

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `true` when `inner` is `outer` or under it (lexically).
fn under(inner: &Path, outer: &Path) -> bool {
    inner.starts_with(outer)
}

/// The git dirs a worktree workspace commits into (`<ws>/.git` is a file
/// `gitdir: X`; X's `commondir` names the main `.git`).
pub fn git_dirs(workspace: &Path) -> Vec<PathBuf> {
    let dot = workspace.join(".git");
    let Ok(text) = std::fs::read_to_string(&dot) else { return Vec::new() };
    let Some(gd) = text.lines().find_map(|l| l.strip_prefix("gitdir:")).map(str::trim) else { return Vec::new() };
    let gd = if Path::new(gd).is_absolute() { PathBuf::from(gd) } else { workspace.join(gd) };
    let mut out = vec![gd.clone()];
    if let Ok(c) = std::fs::read_to_string(gd.join("commondir")) {
        let c = c.trim();
        let common = if Path::new(c).is_absolute() { PathBuf::from(c) } else { gd.join(c) };
        out.push(common);
    }
    out
}

/// The fence for one agent session. Refuses a workspace the fence can't
/// separate from the owner's secrets (the home folder itself, or a folder
/// holding `~/.k2`).
pub fn default_view(i: &ViewInputs) -> Result<FenceView, String> {
    default_view_in(i, &secrets_roots())
}

/// The session's own secrets folder (`$K2_SECRETS_DIR`, set by the vault at
/// spawn) as an environment variable name.
pub const SECRETS_DIR_ENV: &str = "K2_SECRETS_DIR";

/// The vault's secrets-root candidates on Linux, in its order (the vault
/// and the fence take them from here, so they can't disagree): the
/// daemon's `$K2_RUNTIME_DIR` alone when set; else the unit's
/// `RuntimeDirectory` (not in test processes), `$XDG_RUNTIME_DIR/k2`,
/// `/run/k2`, and last `/dev/shm/k2-<uid>` (review V3: only when nothing
/// else can be made; fenced sessions then can't create shared memory).
pub fn secrets_root_candidates(override_dir: Option<&Path>, systemd_dir: Option<&Path>, xdg_runtime_dir: Option<&Path>, uid: u32, is_test: bool) -> Vec<PathBuf> {
    if let Some(d) = override_dir {
        return vec![d.to_path_buf()];
    }
    let mut v = Vec::new();
    if let Some(s) = systemd_dir.filter(|_| !is_test) {
        v.push(s.to_path_buf());
    }
    if let Some(x) = xdg_runtime_dir {
        v.push(x.join("k2"));
    }
    v.push(PathBuf::from("/run/k2"));
    v.push(PathBuf::from(format!("/dev/shm/k2-{uid}")));
    v
}

/// The secrets root that is `/dev/shm`'s, when the box keeps session
/// secrets there (no other root could be made): `agents check` and the
/// fence switch say fenced sessions there can't create shared memory.
pub fn shm_secrets_root(roots: &[PathBuf]) -> Option<&PathBuf> {
    roots.iter().find(|r| r.starts_with("/dev/shm"))
}

/// Where K2 keeps per-session secrets folders and its runtime files on this
/// box, those that exist: every vault candidate (above, with and without
/// the override), K2's runtime dir chain (`/run/user/<uid>/k2`), and the
/// vault's ssh-agent fallback folders (`/tmp/k2a-<uid>-<ns>`). A fenced view
/// leaves them all out but the session's own folder: they hold other
/// sessions' secret files, passports and ssh-agent sockets, and `/tmp` and
/// `/dev/shm` are otherwise open (of `/run`, only [`RUN_RO`]).
pub fn secrets_roots() -> Vec<PathBuf> {
    #[cfg(unix)]
    // SAFETY: geteuid has no failure mode.
    let uid = unsafe { libc::geteuid() };
    #[cfg(not(unix))]
    let uid = 0u32;
    let env = |k: &str| std::env::var_os(k).filter(|x| !x.is_empty()).map(PathBuf::from);
    let xdg = env("XDG_RUNTIME_DIR");
    let mut v: Vec<PathBuf> = Vec::new();
    v.extend(env(crate::runtime_dir::RUNTIME_DIR_ENV));
    v.extend(secrets_root_candidates(None, crate::runtime_dir::systemd_runtime_directory().as_deref(), xdg.as_deref(), uid, false));
    v.push(PathBuf::from(format!("/run/user/{uid}/k2")));
    let agent_prefix = format!("k2a-{uid}-");
    if let Ok(rd) = std::fs::read_dir("/tmp") {
        v.extend(rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with(&agent_prefix)).map(|e| e.path()));
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for p in v.into_iter().filter(|p| p.is_absolute() && p.exists()) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// [`default_view`] with the secrets roots given (tests).
pub fn default_view_in(i: &ViewInputs, secrets: &[PathBuf]) -> Result<FenceView, String> {
    if !i.workspace.is_absolute() {
        return Err(format!("the workspace path {} isn't absolute", i.workspace.display()));
    }
    // Checked and opened as the kernel will see them (review F2: a
    // workspace path that is a link to the home would pass a lexical check).
    let ws_c = canon(i.workspace);
    let ws = ws_c.as_path();
    let (home_c, k2_c) = (canon(i.home), canon(i.k2_home));
    // Each side both as given and resolved, every pair compared: a side
    // that doesn't resolve (or resolves through a link, as macOS's /home,
    // /tmp and /var do) stays as given, so one form alone could miss
    // (0.46.18 macOS nightly: a workspace at /home resolved to
    // /System/Volumes/Data/home and passed against /home/k2 as given).
    let holds = |w: &Path| w == home_c || w == i.home || under(&k2_c, w) || under(&home_c, w) || under(i.k2_home, w) || under(i.home, w);
    if holds(ws) || holds(i.workspace) {
        return Err(format!(
            "the workspace {} holds the home folder or ~/.k2, so a fence can't keep the owner's keys out; \
             give the agent its own folder first",
            ws.display()
        ));
    }
    if under(ws, i.k2_home) || under(ws, &k2_c) || under(i.workspace, i.k2_home) || under(i.workspace, &k2_c) {
        return Err(format!("the workspace {} is inside ~/.k2", ws.display()));
    }
    let mut v = FenceView { required: vec![s(ws)], ..FenceView::default() };
    v.ro.extend(SYSTEM_RO.iter().chain(RUN_RO).map(|p| p.to_string()));
    v.rw.extend(DEVICES_RW.iter().map(|p| p.to_string()));
    v.rw.push(s(ws));
    v.rw.push(s(i.tmp_dir));
    // M2 review F2: the workspace's `.git` file is the agent's own, so the
    // git dirs it names are never opened from it. One that resolves inside
    // the workspace is already open; one outside (a worktree of an outside
    // repo, or a file planted to name another folder) refuses the fence.
    for d in git_dirs(ws) {
        let dc = canon(&d);
        if !dc.starts_with(ws) {
            return Err(format!(
                "the workspace's .git names a git folder outside it ({}); a fence opens only the workspace, \
                 so give the agent a clone of its own instead of a worktree",
                d.display()
            ));
        }
    }
    for rel in HOME_RO {
        v.ro.push(s(&i.home.join(rel)));
    }
    for rel in HOME_CACHES_RW {
        v.rw.push(s(&i.home.join(rel)));
    }
    // Its own build and package caches (FENCE_CACHE_ENV).
    v.rw.push(s(&fence_cache_dir(i.tmp_dir)));
    // Cargo reads the config file of every folder above the one it builds
    // in, and the home's: those, read-only, when they hold no secret
    // (cargo_config_secret). Never credentials.toml.
    for p in cargo_configs(ws, &canon(i.home)) {
        match cargo_config_secret(&p) {
            None => v.ro.push(s(&p)),
            Some(why) => crate::log_debug!("{}", cargo_config_closed_note(&p, why)),
        }
    }
    // The CLI and the daemon's port (never the token files), and K2's own
    // hook scripts (notify, status line), read and run, when the folder
    // holds only plain files of this user's (no links, no folders).
    v.ro.push(s(&i.k2_home.join("bin")));
    if hooks_are_plain(&i.k2_home.join("hooks")) {
        v.ro.push(s(&i.k2_home.join("hooks")));
    }
    v.ro.push(s(&i.k2_home.join("daemon.port")));
    v.ro.push(s(&i.k2_home.join("heartbeat.port")));
    // The harness logins this session runs on: exactly its own slot when
    // pinned (`~/.k2/llm-accounts/<tool>/<id>/`), else the tool's own home.
    let slots = i.k2_home.join("llm-accounts");
    harness_rules(i, &slots, &mut v)?;
    // No rule may cover the home folder or ~/.k2 as a whole (a home under
    // /tmp, or under /var, would sit inside a system rule): such a rule is
    // replaced by its contents minus the path down to them.
    // Nor K2's secrets roots (other sessions' secret files, passports and
    // ssh-agent sockets): the session's own folder is opened again by name,
    // read-only, when it is one of theirs.
    let mut avoid: Vec<PathBuf> = [i.home, i.k2_home].iter().map(|p| canon(p)).collect();
    let roots: Vec<PathBuf> = secrets.iter().map(|p| canon(p)).collect();
    avoid.extend(roots.iter().cloned());
    // Review V1 (and its re-review R1): the base rules go to the exec helper
    // resolved, BEFORE the carve, so the helper can open each with no link
    // followed; a carved folder's children stay as listed (never resolved
    // again: one swapped for a link after the listing opens nothing).
    v.ro = resolve_then_carve(&v.ro, &avoid);
    v.rw = resolve_then_carve(&v.rw, &avoid);
    // Program folders: read-only, and never reached by a read-write rule.
    let programs = program_dirs(i, &roots);
    v.rw = keep_programs_read_only(&v.rw, &programs);
    v.ro.extend(programs.iter().map(|p| s(p)));
    v.required = v.required.iter().map(|r| s(&canon(Path::new(r)))).collect();
    // A harness whose launcher links into its own install under $HOME: that
    // install, read-only (never written: an agent can't replace a harness
    // other agents run). Already resolved and checked, so after the carve.
    for d in launcher_roots(i, &v, &roots) {
        crate::log_debug!("{}", launcher_note(&d));
        v.ro.push(s(&d));
    }
    let own = i.own_secrets.map(canon);
    if let Some(own) = own.filter(|o| roots.iter().any(|r| o.starts_with(r) && o != r)) {
        v.ro.push(s(&own));
    }
    Ok(v)
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The Cargo config files a build in `ws` reads that exist: `.cargo/config.toml`
/// and `.cargo/config` in every folder above the workspace, and the home's
/// (`~/.cargo`, when the home isn't above it). Plain files only, no links.
pub fn cargo_configs(ws: &Path, home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for up in ws.ancestors().skip(1).chain(std::iter::once(home)) {
        for f in [".cargo/config.toml", ".cargo/config"] {
            let p = up.join(f);
            if std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Does this Cargo config hold no secret, so a fenced session may read it?
/// Refused (`false`) when it can't be read or parsed, or holds a registry
/// token or credential provider (`[registry]`, `[registries.*]`), an
/// `[env]` table, `[credential-alias]`, or an `http.proxy` with a login
/// (`user:pass@`). Cargo keeps tokens in `credentials.toml`, which the
/// fence never opens.
pub fn cargo_config_is_plain(p: &Path) -> bool {
    cargo_config_secret(p).is_none()
}

/// Why a Cargo config stays closed to a fenced session (`None`: it holds no
/// secret and opens read-only): the words name what it holds.
pub fn cargo_config_secret(p: &Path) -> Option<&'static str> {
    let Ok(text) = std::fs::read_to_string(p) else { return Some("it can't be read") };
    let Ok(v) = text.parse::<toml::Table>() else { return Some("it can't be parsed, so it may hold anything") };
    let secret_key = |t: &toml::Value| -> Option<&'static str> {
        let t = t.as_table()?;
        if t.contains_key("token") || t.contains_key("secret-key") {
            return Some("it has a registry token");
        }
        t.keys().any(|k| k.starts_with("credential-provider") || k == "global-credential-providers").then_some("it names a registry credential provider")
    };
    if let Some(why) = v.get("registry").and_then(secret_key) {
        return Some(why);
    }
    if let Some(why) = v.get("registries").and_then(|r| r.as_table()).and_then(|r| r.values().find_map(secret_key)) {
        return Some(why);
    }
    if v.contains_key("env") {
        return Some("it has an [env] table");
    }
    if v.contains_key("credential-alias") {
        return Some("it has a [credential-alias] table");
    }
    let proxy = v.get("http").and_then(|h| h.get("proxy")).and_then(|p| p.as_str()).unwrap_or("");
    proxy.contains('@').then_some("its http.proxy carries a login")
}

/// The line the daemon logs for a Cargo config kept closed to a fenced
/// session: the file, why, and the way out (a fenced cargo stops at it).
pub fn cargo_config_closed_note(p: &Path, why: &str) -> String {
    format!(
        "[agents] fence view: {} stays closed to fenced sessions because {why}, so a fenced cargo stops there; move tokens to ~/.cargo/credentials.toml (the fence never opens it) or keep secrets out of that file",
        p.display()
    )
}

/// What a view takes by name for one session ([`ViewInputs::given`]):
/// `PATH`, the folders a person put in this session's own `PATH` and then the
/// server's login `PATH`; and the login home each harness variable of the
/// session names, when it is one this session was given. `set_for` holds what
/// a person, or K2's login step, set for this session
/// ([`crate::agent_cgroup::SessionIsolation::given`]); `session` is its
/// environment, which decides nothing here: a harness variable in it that
/// names another login is refused, not followed.
pub fn given_names(
    session: &BTreeMap<String, String>,
    set_for: &BTreeMap<String, String>,
    server_path: &str,
    home: &Path,
    workspace: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    let own = set_for.get("PATH").map(String::as_str).unwrap_or("");
    let path: Vec<&str> = own.split(':').chain(server_path.split(':')).filter(|p| !p.is_empty()).collect();
    out.insert("PATH".to_string(), path.join(":"));
    for (var, _, _) in HARNESS_HOMES {
        let Some(dir) = session.get(*var).filter(|d| !d.trim().is_empty()) else { continue };
        match login_home(var, Path::new(dir), home, workspace) {
            LoginHome::Workspace => {}
            LoginHome::Usual => {
                out.insert(var.to_string(), dir.clone());
            }
            LoginHome::Other if set_for.get(*var) == Some(dir) => {
                out.insert(var.to_string(), dir.clone());
            }
            LoginHome::Other => {
                return Err(format!(
                    "{var} points at {dir}, a login this agent wasn't given: take {var} out of the agent's start settings and choose its token in {} instead",
                    crate::brand::PRODUCT_NAME
                ))
            }
        }
    }
    Ok(out)
}

/// Whose login folder a harness variable names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginHome {
    /// The tool's own home, or the one the daemon itself was started with.
    Usual,
    /// A folder inside the session's own workspace.
    Workspace,
    /// Any other folder: another login slot, another agent's folder.
    Other,
}

/// The variables that name a harness's login folder.
pub fn login_home_vars() -> Vec<&'static str> {
    HARNESS_HOMES.iter().map(|(v, _, _)| *v).chain(crate::llm_accounts::Tool::ALL.iter().map(|t| t.home_env_var())).fold(Vec::new(), |mut v, n| {
        if !v.contains(&n) {
            v.push(n);
        }
        v
    })
}

/// [`LoginHome`] of `dir` for the harness variable `var`.
pub fn login_home(var: &str, dir: &Path, home: &Path, workspace: &Path) -> LoginHome {
    let dir_c = canon(dir);
    let tool = HARNESS_HOMES.iter().find(|(v, _, _)| *v == var).is_some_and(|(_, d, _)| dir_c == canon(&home.join(d)));
    let daemons = std::env::var(var).ok().is_some_and(|d| !d.trim().is_empty() && canon(Path::new(&d)) == dir_c);
    if tool || daemons {
        LoginHome::Usual
    } else if dir_c.starts_with(canon(workspace)) && !dir.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        LoginHome::Workspace
    } else {
        LoginHome::Other
    }
}

/// The program folders under `$HOME` for this session, resolved, those that
/// exist: [`HOME_PROGRAMS`] and every absolute entry of the given `PATH`
/// ([`ViewInputs::given`]) under `$HOME`. Never the home itself, anything in
/// K2's home folders (its CLI is opened apart), the agent's own workspace or
/// temp dir, a credential folder of [`HOME_NEVER`] or K2's secrets roots
/// (`roots`, resolved); and no `PATH` entry in or around another workspace.
pub fn program_dirs(i: &ViewInputs, roots: &[PathBuf]) -> Vec<PathBuf> {
    let home = canon(i.home);
    let mut never: Vec<PathBuf> = HOME_NEVER.iter().map(|r| canon(&i.home.join(r))).collect();
    never.extend([canon(i.k2_home), canon(i.workspace), canon(i.tmp_dir)]);
    never.extend([".k2", ".k5", ".k2so"].iter().map(|r| canon(&i.home.join(r))));
    never.extend(roots.iter().cloned());
    // A workspace that holds the home (or is it) is no reason to close the
    // home's own program folders.
    let others: Vec<PathBuf> = i.workspaces.unwrap_or(&[]).iter().map(|w| canon(w)).filter(|w| !home.starts_with(w)).collect();
    let path = i.given.get("PATH").map(String::as_str).unwrap_or("");
    let listed = HOME_PROGRAMS.iter().map(|r| i.home.join(r));
    let on_path = path.split(':').filter(|p| Path::new(p).is_absolute()).map(PathBuf::from).filter(|p| {
        let c = canon(p);
        !others.iter().any(|w| c.starts_with(w) || w.starts_with(&c))
    });
    let mut out: Vec<PathBuf> = Vec::new();
    for p in listed.chain(on_path) {
        if !p.is_dir() {
            continue;
        }
        let c = canon(&p);
        if c == home || !c.starts_with(&home) || never.iter().any(|n| c.starts_with(n) || n.starts_with(&c)) {
            continue;
        }
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Read-write rules (resolved) with every program folder kept out: a rule
/// at or inside one is left out (logged), a rule holding one is opened
/// around it ([`carve`]).
fn keep_programs_read_only(rules: &[String], programs: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rules {
        let p = canon(Path::new(r));
        if let Some(a) = programs.iter().find(|a| p.starts_with(a)) {
            crate::log_debug!("[agents] fence view: {} is in the program folder {}, left read-only", p.display(), a.display());
            continue;
        }
        if programs.iter().any(|a| a.starts_with(&p)) {
            out.extend(carve(&p, programs).iter().map(|c| s(c)));
        } else {
            out.push(r.clone());
        }
    }
    out
}

/// The base rules resolved first, then carved; carved children as listed.
fn resolve_then_carve(rules: &[String], avoid: &[PathBuf]) -> Vec<String> {
    let resolved: Vec<String> = rules.iter().map(|r| s(&canon(Path::new(r)))).collect();
    carve_all(&resolved, avoid)
}

fn carve_all(rules: &[String], avoid: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rules {
        let p = canon(Path::new(r));
        if avoid.iter().any(|a| a.starts_with(&p)) {
            out.extend(carve(&p, avoid).iter().map(|c| s(c)));
        } else {
            out.push(r.clone());
        }
    }
    out
}

/// `entry`'s contents, minus every path in `avoid` and the folders on the
/// way down to them (recursively): what a rule on `entry` may open without
/// opening an avoided path.
pub fn carve(entry: &Path, avoid: &[PathBuf]) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(entry) else { return Vec::new() };
    let mut out = Vec::new();
    let mut kids: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    kids.sort();
    for k in kids {
        // Review V1: a link is never a rule (it would open its target): a
        // carved folder's children are taken as they are, links skipped.
        match std::fs::symlink_metadata(&k) {
            Ok(m) if m.file_type().is_symlink() => {
                crate::log_debug!("[agents] fence view: {} is a link, left out", k.display());
                continue;
            }
            Ok(_) => {}
            Err(_) => continue,
        }
        if avoid.iter().any(|a| *a == k) {
            continue;
        }
        if avoid.iter().any(|a| a.starts_with(&k)) {
            out.extend(carve(&k, avoid));
        } else {
            out.push(k);
        }
    }
    out
}

// ── a harness launcher that links into its own install ───────────────

/// The toolchain folders (of [`HOME_RO`], read-only to every agent) a
/// harness launcher may sit in for its install to be opened.
pub const LAUNCHER_DIRS: &[&str] = &[".local/bin", ".cargo/bin", ".bun/bin", ".deno/bin", ".local/share/pnpm", ".volta", ".nvm", ".pyenv"];

/// The most links followed from a launcher to its real file; a longer
/// chain opens nothing.
pub const LAUNCHER_MAX_HOPS: usize = 8;

/// Where `start` really is, walked by hand: each component looked at with
/// no link followed (`lstat`), each link read and its target walked the
/// same way, at most `max_hops` links in all (more: refused). Returns the
/// real path and every link passed on the way (where each really sits).
pub fn resolve_links_no_follow(start: &Path, max_hops: usize) -> Result<(PathBuf, Vec<PathBuf>), String> {
    use std::ffi::OsString;
    use std::path::Component;
    fn push_parts(stack: &mut Vec<OsString>, p: &Path) {
        let parts: Vec<OsString> = p
            .components()
            .filter_map(|c| match c {
                Component::Normal(n) => Some(n.to_os_string()),
                Component::ParentDir => Some(OsString::from("..")),
                _ => None,
            })
            .collect();
        stack.extend(parts.into_iter().rev());
    }
    if !start.is_absolute() {
        return Err(format!("{} isn't an absolute path", start.display()));
    }
    let mut stack = Vec::new();
    push_parts(&mut stack, start);
    let mut out = PathBuf::from("/");
    let mut links = Vec::new();
    while let Some(part) = stack.pop() {
        if part == ".." {
            out.pop();
            continue;
        }
        let next = out.join(&part);
        let m = std::fs::symlink_metadata(&next).map_err(|e| format!("{}: {}", next.display(), e.kind()))?;
        if !m.file_type().is_symlink() {
            out = next;
            continue;
        }
        if links.len() >= max_hops {
            return Err(format!("{} passes more than {max_hops} links", start.display()));
        }
        let target = std::fs::read_link(&next).map_err(|e| format!("{}: {}", next.display(), e.kind()))?;
        links.push(next);
        if target.is_absolute() {
            out = PathBuf::from("/");
        }
        push_parts(&mut stack, &target);
    }
    Ok((out, links))
}

/// The install a launcher's real file belongs to: the nearest folder
/// (from the file up to the home folder) that is one version in a
/// `versions` folder (Claude Code's own installer:
/// `~/.local/share/claude/versions/<v>`, which is the file itself there),
/// or an npm/bun package in a `node_modules` folder; else the file alone.
pub fn install_root(real: &Path, home: &Path) -> PathBuf {
    let name = |p: Option<&Path>| p.and_then(|p| p.file_name()).and_then(|n| n.to_str()).map(str::to_string);
    for a in real.ancestors() {
        if !a.starts_with(home) {
            break;
        }
        let parent = a.parent();
        if name(parent).as_deref() == Some("versions") {
            return a.to_path_buf();
        }
        let pkg = a != real && std::fs::symlink_metadata(a.join("package.json")).is_ok_and(|m| m.is_file());
        let in_modules = name(parent).as_deref() == Some("node_modules")
            || (name(parent).is_some_and(|n| n.starts_with('@')) && name(parent.and_then(Path::parent)).as_deref() == Some("node_modules"));
        if pkg && in_modules {
            return a.to_path_buf();
        }
    }
    real.to_path_buf()
}

/// Why `dir` (resolved) may not be opened as a launcher's install: it is
/// the home folder, outside it, or is (or is inside, or holds) a path the
/// fence never opens (`never`: the credential folders, `~/.k2`, K2's
/// secrets roots, the agent's own folders). `None`: it may.
pub fn launcher_root_refusal(dir: &Path, home: &Path, never: &[PathBuf]) -> Option<String> {
    if dir == home {
        return Some(format!("{} is the home folder", dir.display()));
    }
    if !dir.starts_with(home) {
        return Some(format!("{} is outside the home folder", dir.display()));
    }
    never.iter().find(|n| dir.starts_with(n) || n.starts_with(dir)).map(|n| format!("{} is or holds {}, which the fence never opens", dir.display(), n.display()))
}

/// The line the daemon logs for each install a fenced session's view adds.
pub fn launcher_note(dir: &Path) -> String {
    format!("[agents] fence view: harness install added read-only: {}", dir.display())
}

/// The installs to open read-only for the session's harness launchers
/// ([`ViewInputs::launchers`]), given the view built so far (`v`, resolved
/// and carved) and K2's secrets roots (resolved). A launcher counts only
/// when it is an agent CLI sitting in one of [`LAUNCHER_DIRS`] and is a
/// link; its chain is walked with no link followed ([`LAUNCHER_MAX_HOPS`]),
/// every link on it and its real file must lie under `$HOME` in no folder
/// the agent may write, and the real file must not be open already. The
/// install ([`install_root`]) is then checked ([`launcher_root_refusal`]).
/// Read-only only; nothing outside `$HOME`.
pub fn launcher_roots(i: &ViewInputs, v: &FenceView, secret_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if i.launchers.is_empty() {
        return out;
    }
    let home = canon(i.home);
    let in_any = |p: &Path, rules: &[String]| rules.iter().any(|r| p.starts_with(r));
    let toolchains: Vec<PathBuf> = LAUNCHER_DIRS.iter().map(|d| canon(&i.home.join(d))).collect();
    let mut never: Vec<PathBuf> = Vec::new();
    for rel in HOME_NEVER {
        never.push(i.home.join(rel));
        never.push(canon(&i.home.join(rel)));
    }
    never.extend([i.k2_home.to_path_buf(), canon(i.k2_home), canon(i.workspace), canon(i.tmp_dir)]);
    never.extend(secret_roots.iter().cloned());
    for l in i.launchers {
        let left_out = |why: &str| crate::log_debug!("[agents] fence view: harness launcher {} {why}, nothing added", l.display());
        if !l.is_absolute() || !crate::terminal::agent_spawn_guard::is_agent_cli(&s(l)) {
            continue;
        }
        let Some(dir) = l.parent().map(canon) else { continue };
        if !toolchains.iter().any(|t| dir.starts_with(t)) {
            continue;
        }
        let (real, links) = match resolve_links_no_follow(l, LAUNCHER_MAX_HOPS) {
            Ok(r) => r,
            Err(e) => {
                left_out(&format!("can't be followed ({e})"));
                continue;
            }
        };
        if links.is_empty() {
            continue;
        }
        if !real.starts_with(&home) {
            left_out("links outside the home folder");
            continue;
        }
        if in_any(&real, &v.ro) || in_any(&real, &v.rw) {
            continue;
        }
        if links.iter().any(|k| !k.starts_with(&home) || in_any(k, &v.rw)) {
            left_out("passes a link outside the home folder or in a folder the agent writes");
            continue;
        }
        if !std::fs::symlink_metadata(&real).is_ok_and(|m| m.is_file()) {
            left_out("doesn't end at a file");
            continue;
        }
        let root = install_root(&real, &home);
        if let Some(why) = launcher_root_refusal(&root, &home, &never) {
            left_out(&why);
            continue;
        }
        if !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

// ── what the daemon reads for an agent (M2, v2 §1.5 S0) ──────────────

/// Folders and files under `$HOME` the daemon never reads for an agent (to
/// hand over to another agent's inbox, publish or ship), fenced or not: the
/// usual credential stores and the harness logins. K2's own home is never
/// read either (except the agent's own private temp dir).
pub const HOME_NEVER: &[&str] = &[
    ".ssh", ".aws", ".azure", ".gnupg", ".config/gh", ".config/gcloud", ".config/op", ".docker", ".kube",
    ".netrc", ".git-credentials", ".npmrc", ".pypirc", ".password-store", ".local/share/keyrings",
    ".claude", ".claude.json", ".codex", ".grok", ".gemini", ".cargo/credentials", ".cargo/credentials.toml",
    "Library/Keychains",
];

/// Who the daemon reads for: one agent's folders.
pub struct AgentReach<'a> {
    pub home: &'a Path,
    pub k2_home: &'a Path,
    /// The agent's workspace folder.
    pub workspace: &'a Path,
    /// The agent's private temp dir (`~/.k2/agents/<ws>/tmp`), when it has one.
    pub tmp_dir: Option<&'a Path>,
    /// The agent's folder fence is on: only its own folders.
    pub fenced: bool,
}

/// Why the daemon may not read `path` for this agent; `None`: it may. The
/// path is resolved (links followed) first; one that can't be resolved is
/// refused. Then [`resolved_refusal`].
pub fn reach_refusal(r: &AgentReach, path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return Some(format!("{} isn't an absolute path", path.display()));
    }
    match std::fs::canonicalize(path) {
        Ok(p) => resolved_refusal(r, &p, path),
        Err(e) => Some(format!("{} can't be resolved ({})", path.display(), e.kind())),
    }
}

/// [`reach_refusal`] for a path already resolved (`real`; `shown` names it
/// in the reason). Refusals first, in this order, before anything is
/// allowed: K2's own folder (except the agent's own temp dir), a folder
/// holding it, a credential folder of [`HOME_NEVER`] (by where it resolves
/// too) or a folder holding one. Then a fenced agent reads only inside its
/// workspace and its temp dir. Nothing is taken from the agent's own files
/// (a repo pointer file in the workspace naming another folder counts for
/// nothing here).
pub fn resolved_refusal(r: &AgentReach, real: &Path, shown: &Path) -> Option<String> {
    let k2 = canon(r.k2_home);
    // The temp dir counts only where it really is, inside K2's folder.
    let tmp = r.tmp_dir.map(canon).filter(|t| t.starts_with(&k2));
    let in_tmp = tmp.as_ref().is_some_and(|t| under(real, t));
    if !in_tmp && (under(real, &k2) || under(real, r.k2_home)) {
        return Some(format!("{} is in {p}'s own folder, which {p} never reads for an agent", shown.display(), p = crate::brand::PRODUCT_NAME));
    }
    if k2.starts_with(real) || r.k2_home.starts_with(real) {
        return Some(format!("{} holds {p}'s own folder, which {p} never reads for an agent", shown.display(), p = crate::brand::PRODUCT_NAME));
    }
    let home = canon(r.home);
    for rel in HOME_NEVER {
        let spots = [home.join(rel), r.home.join(rel), canon(&r.home.join(rel))];
        if spots.iter().any(|c| under(real, c)) {
            return Some(format!("{} is in ~/{rel}, a credential folder {} never reads for an agent (secrets go through the vault)", shown.display(), crate::brand::PRODUCT_NAME));
        }
        if spots.iter().any(|c| c.starts_with(real) && c.as_path() != real) {
            return Some(format!("{} holds ~/{rel}, a credential folder {} never reads for an agent", shown.display(), crate::brand::PRODUCT_NAME));
        }
    }
    if r.fenced && !in_tmp && !under(real, &canon(r.workspace)) {
        return Some(format!("{} is outside this agent's workspace, and its folder fence is on", shown.display()));
    }
    None
}

/// Open `path` once for the daemon to read for this agent, and check the
/// file it actually opened: links are followed by the kernel at the open,
/// the opened file's own path is read back from the handle and checked
/// ([`resolved_refusal`]), and the caller reads from the handle, never by
/// name again (a swap after the check changes nothing). Only a regular
/// file; never blocks on a FIFO. `Ok((file, real path))`.
#[cfg(unix)]
pub fn open_for_agent(r: &AgentReach, path: &Path) -> Result<(std::fs::File, PathBuf), String> {
    use std::os::unix::fs::OpenOptionsExt;
    if !path.is_absolute() {
        return Err(format!("{} isn't an absolute path", path.display()));
    }
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY)
        .open(path)
        .map_err(|e| format!("{} can't be opened ({})", path.display(), e.kind()))?;
    let meta = f.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a regular file", path.display()));
    }
    // M2 review: a hard link made before the fence went on is a second name
    // for a file the fence may not reach; a fenced agent's file has one.
    {
        use std::os::unix::fs::MetadataExt;
        if r.fenced && meta.nlink() > 1 {
            return Err(format!("{} has more than one name (a hard link), and this agent's folder fence is on: copy it first", path.display()));
        }
    }
    let real = fd_path(&f).ok_or_else(|| format!("{}: can't read where the opened file is", path.display()))?;
    if let Some(why) = resolved_refusal(r, &real, path) {
        return Err(why);
    }
    Ok((f, real))
}

/// The path of an open file, from the handle (Linux: `/proc/self/fd`;
/// macOS: `F_GETPATH`).
#[cfg(unix)]
pub fn fd_path(f: &std::fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok().filter(|p| p.is_absolute())
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let mut buf = vec![0u8; libc::PATH_MAX as usize];
        // SAFETY: F_GETPATH writes at most PATH_MAX bytes into `buf`.
        let rc = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) };
        if rc == -1 {
            return None;
        }
        let n = buf.iter().position(|b| *b == 0)?;
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..n])))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = f.as_raw_fd();
        None
    }
}

/// The home a given harness variable names ([`ViewInputs::given`]), when
/// set: `(dir, slot)`.
/// Only one login slot (`~/.k2/llm-accounts/<tool>/<id>`), the tool's own
/// default home, or the home the daemon itself was started with for that
/// tool (its owner's choice). Anything else refuses (review F2).
fn pinned_home(i: &ViewInputs, slots: &Path, var: &str, tool_home: &Path) -> Result<Option<(PathBuf, bool)>, String> {
    let Some(dir) = i.given.get(var).map(String::as_str).filter(|v| !v.trim().is_empty()) else { return Ok(None) };
    let dir = PathBuf::from(dir);
    let rel = dir.strip_prefix(slots).ok().map(|r| r.components().count());
    let slot = rel == Some(2) && !dir.components().any(|c| matches!(c, std::path::Component::ParentDir));
    let daemon_own = std::env::var(var).ok().filter(|d| !d.trim().is_empty()).map(PathBuf::from);
    let known = slot || canon(&dir) == canon(tool_home) || daemon_own.as_deref().is_some_and(|d| canon(d) == canon(&dir));
    if !known {
        return Err(format!("{var} points at {}, which is neither its login slot nor the tool's own home", dir.display()));
    }
    if under(&canon(&dir), &canon(i.k2_home)) && !slot {
        return Err(format!("{var} points inside ~/.k2 but not at one login slot: {}", dir.display()));
    }
    Ok(Some((dir, slot)))
}

/// The Claude Code config folder this session runs on (its slot, or
/// `~/.claude`), or why the view refuses it.
fn claude_home(i: &ViewInputs) -> Result<PathBuf, String> {
    let tool_home = i.home.join(".claude");
    Ok(pinned_home(i, &i.k2_home.join("llm-accounts"), CLAUDE_VAR, &tool_home)?.map(|(d, _)| d).unwrap_or(tool_home))
}

/// This workspace's own project folder in the Claude Code config folder
/// `dir`: `<dir>/projects/<name>`, where the name is the workspace's real
/// path as Claude Code writes it ([`crate::chat_history::claude_project_hash`]:
/// every character but a letter or digit becomes `-`). Refused when another
/// registered workspace's path gives the same name (`/w/a-b` and `/w/a/b`
/// both give `-w-a-b`; a second row for the same folder, or one linking to
/// it, too), when the registered workspaces aren't known, when
/// the name is longer than Claude Code uses as is, or when `projects` or
/// the folder itself is a link (a link made before the fence went on would
/// open its target).
pub fn claude_project_dir(i: &ViewInputs, dir: &Path) -> Result<PathBuf, String> {
    let ws = canon(i.workspace);
    let name = crate::chat_history::claude_project_hash(&s(&ws));
    if name.len() > CLAUDE_PROJECT_NAME_MAX {
        return Err(format!("the workspace's Claude Code project name is longer than {CLAUDE_PROJECT_NAME_MAX} characters"));
    }
    let Some(others) = i.workspaces else { return Err("the server's registered workspaces aren't known".into()) };
    // Every other registered row, by its own path: one that is (or links
    // to) the same folder counts as another workspace too.
    if let Some(o) = others.iter().find(|o| o.as_path() != i.workspace && crate::chat_history::claude_project_hash(&s(o)) == name) {
        return Err(format!("another workspace ({}) has the same Claude Code project name ({name})", o.display()));
    }
    let projects = canon(dir).join("projects");
    let own = projects.join(&name);
    for p in [&projects, &own] {
        if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link", p.display()));
        }
    }
    Ok(own)
}

/// The rules for a Claude Code config folder: each of its entries but
/// `projects`, read-write as they are except [`CLAUDE_READ_ONLY_ENTRIES`],
/// read-only (a link is never a rule: a slot's
/// links get theirs from [`slot_links`]), and of `projects` only this
/// workspace's own folder ([`claude_project_dir`]). Never the folder
/// itself: a rule there would reach every workspace's project folder.
fn claude_home_rules(i: &ViewInputs, dir: &Path, v: &mut FenceView) {
    if let Ok(rd) = std::fs::read_dir(canon(dir)) {
        let mut kids: Vec<std::fs::DirEntry> = rd.flatten().collect();
        kids.sort_by_key(|e| e.file_name());
        for e in kids {
            if e.file_name() == "projects" || e.file_name() == "ide" || e.file_type().map_or(true, |t| t.is_symlink()) {
                continue;
            }
            let read_only = e.file_name().to_str().is_some_and(|n| CLAUDE_READ_ONLY_ENTRIES.contains(&n));
            if read_only {
                v.ro.push(s(&e.path()));
            } else {
                v.rw.push(s(&e.path()));
            }
        }
    }
    match claude_project_dir(i, dir) {
        Ok(p) => v.rw.push(s(&p)),
        Err(why) => crate::log_debug!("[agents] fence view: no Claude Code project folder opened: {why}"),
    }
}

/// Before a fenced session's view is built: make its Claude Code project
/// folder and [`CLAUDE_SESSION_DIRS`] in the config folder it runs on, so
/// the view names them (a fenced session can't make them itself). Nothing
/// is made through a link, nor when the view would refuse the folder.
pub fn prepare_claude_home(i: &ViewInputs) {
    let Ok(dir) = claude_home(i) else { return };
    if let Ok(own) = claude_project_dir(i, &dir) {
        if let Err(e) = std::fs::create_dir_all(&own) {
            crate::log_debug!("[agents] fence view: can't make {}: {e}", own.display());
        }
    }
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return;
    }
    for name in CLAUDE_SESSION_DIRS {
        let p = dir.join(name);
        if std::fs::symlink_metadata(&p).is_err() {
            if let Err(e) = std::fs::create_dir(&p) {
                crate::log_debug!("[agents] fence view: can't make {}: {e}", p.display());
            }
        }
    }
}

/// Before a fenced session's view is built, for every harness home it may
/// run on: [`prepare_claude_home`], and in a home opened entry by entry
/// ([`carved_home`]) its folders and each SQLite database's `-wal` and
/// `-shm` files (beside the database where it really is), which the
/// session can't make itself. Nothing is made through a link (a database
/// reached through one of a slot's links gets its files beside its target).
pub fn prepare_harness_homes(i: &ViewInputs) {
    prepare_claude_home(i);
    prepare_cache_dir(i);
    let slots = i.k2_home.join("llm-accounts");
    for (var, default_dir, _) in HARNESS_HOMES {
        let Some((_, dirs)) = carved_home(var) else { continue };
        let tool_home = i.home.join(default_dir);
        let Ok(dir) = pinned_home(i, &slots, var, &tool_home).map(|p| p.map(|(d, _)| d).unwrap_or(tool_home)) else { continue };
        if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let made = |p: &Path| std::fs::symlink_metadata(p).is_ok();
        for name in dirs.iter() {
            let p = dir.join(name);
            if !made(&p) {
                if let Err(e) = std::fs::create_dir(&p) {
                    crate::log_debug!("[agents] fence view: can't make {}: {e}", p.display());
                }
            }
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().ends_with(".sqlite") {
                continue;
            }
            let Ok(db) = std::fs::canonicalize(e.path()) else { continue };
            for suffix in ["-wal", "-shm"] {
                let side = PathBuf::from(format!("{}{suffix}", db.display()));
                if !made(&side) {
                    if let Err(e) = side_file(&side) {
                        crate::log_debug!("[agents] fence view: can't make {}: {e}", side.display());
                    }
                }
            }
        }
    }
}

/// The agent's own cache folder ([`fence_cache_dir`], owner-only) with its
/// `CARGO_HOME` (`cargo/`), whose `config.toml` links to the owner's
/// (`~/.cargo/config.toml`, read-only inside the fence) when there is one
/// that holds no secret ([`cargo_config_is_plain`]), so the agent's cargo
/// keeps the owner's settings. Nothing through a link.
fn prepare_cache_dir(i: &ViewInputs) {
    let cache = fence_cache_dir(i.tmp_dir);
    let cargo = cache.join("cargo");
    let made = (|| -> std::io::Result<()> {
        for d in [&cache, &cargo] {
            match std::fs::symlink_metadata(d) {
                Ok(m) if m.file_type().is_symlink() => return Err(std::io::Error::other(format!("{} is a link", d.display()))),
                Ok(_) => {}
                Err(_) => {
                    #[cfg_attr(not(unix), allow(unused_mut))]
                    let mut b = std::fs::DirBuilder::new();
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::DirBuilderExt;
                        b.mode(0o700);
                    }
                    b.create(d)?;
                }
            }
        }
        let owners = i.home.join(".cargo/config.toml");
        let link = cargo.join("config.toml");
        if owners.is_file() && cargo_config_is_plain(&owners) && std::fs::symlink_metadata(&link).is_err() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&owners, &link)?;
        }
        Ok(())
    })();
    if let Err(e) = made {
        crate::log_debug!("[agents] fence view: the agent's cache folder {}: {e}", cache.display());
    }
}

/// A new empty file, owner-only, never through a link.
fn side_file(p: &Path) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    o.open(p).map(|_| ())
}

/// The rules for a home opened entry by entry: each entry read-write but
/// `read_only`'s, read-only. A link is never a rule (a slot's links get
/// theirs from [`slot_links`]); never the home itself.
fn entry_rules(dir: &Path, read_only: &[&str], v: &mut FenceView) {
    let Ok(rd) = std::fs::read_dir(canon(dir)) else { return };
    let mut kids: Vec<std::fs::DirEntry> = rd.flatten().collect();
    kids.sort_by_key(|e| e.file_name());
    for e in kids {
        if e.file_type().map_or(true, |t| t.is_symlink()) {
            continue;
        }
        if e.file_name().to_str().is_some_and(|n| read_only.contains(&n)) {
            v.ro.push(s(&e.path()));
        } else {
            v.rw.push(s(&e.path()));
        }
    }
}

/// Folders outside `$HOME` whose programs only the server's owner installs.
pub const SYSTEM_PROGRAMS: &[&str] = &["/usr", "/bin", "/sbin", "/opt", "/nix", "/snap", "/home/linuxbrew/.linuxbrew"];

/// The installed program a start names: a bare name as the given `path`
/// finds it, or an absolute path (no `..`) whose own folder, where it really
/// is, is on that `path` or in a system program folder ([`SYSTEM_PROGRAMS`]).
/// Where the program sits decides, not where a link at that place leads: a
/// link or file in any other folder that only carries an agent CLI's name is
/// none. What it leads to is checked link by link where it is used
/// ([`runs_any`], [`launcher_roots`]).
pub fn installed_launcher(named: &str, path: &str) -> Option<PathBuf> {
    let p = Path::new(named);
    if p.components().count() == 1 {
        return crate::terminal::agent_spawn_guard::locate_on_path(p.file_name()?.to_str()?, path);
    }
    if !p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) || !std::fs::metadata(p).is_ok_and(|m| m.is_file()) {
        return None;
    }
    let folder = std::fs::canonicalize(p.parent()?).ok()?;
    let on_path = path.split(':').filter(|d| Path::new(d).is_absolute()).any(|d| canon(Path::new(d)) == folder);
    (on_path || SYSTEM_PROGRAMS.iter().any(|d| folder.starts_with(d))).then(|| p.to_path_buf())
}

/// The agent CLIs whose sessions get Gemini's home ([`harness_rules`]).
pub const GEMINI_HOME_CLIS: &[&str] = &["gemini", "agy"];

/// Does this session run one of `names` (by its harness launchers,
/// [`ViewInputs::launchers`])? A launcher counts only when it is there and
/// it, every link on its way and its real file lie outside `~/.k2`, every
/// folder the session writes and the credential folders of [`HOME_NEVER`] (walked with no link followed,
/// [`resolve_links_no_follow`]): a launcher can't widen the fence through
/// a target there.
fn runs_any(i: &ViewInputs, names: &[&str]) -> bool {
    let mut never: Vec<PathBuf> = vec![canon(i.k2_home), i.k2_home.to_path_buf()];
    let writes = [i.workspace.to_path_buf(), i.tmp_dir.to_path_buf(), fence_cache_dir(i.tmp_dir)];
    let shared = DEVICES_RW.iter().map(PathBuf::from).chain(HOME_CACHES_RW.iter().map(|r| i.home.join(r)));
    never.extend(writes.into_iter().chain(shared).flat_map(|p| [canon(&p), p]));
    for rel in HOME_NEVER {
        never.push(i.home.join(rel));
        never.push(canon(&i.home.join(rel)));
    }
    let bad = |p: &Path| never.iter().any(|n| p.starts_with(n));
    i.launchers.iter().any(|l| {
        l.file_name().and_then(|n| n.to_str()).is_some_and(|n| names.contains(&n))
            && !bad(l)
            && resolve_links_no_follow(l, LAUNCHER_MAX_HOPS).is_ok_and(|(real, links)| !bad(&real) && !links.iter().any(|k| bad(k)))
    })
}

/// The rules for one harness home: Claude Code's ([`claude_home_rules`]),
/// one opened entry by entry ([`carved_home`]), or one read-write rule.
fn home_rules(i: &ViewInputs, var: &str, dir: &Path, v: &mut FenceView) {
    if var == CLAUDE_VAR {
        claude_home_rules(i, dir, v);
    } else if let Some((read_only, _)) = carved_home(var) {
        entry_rules(dir, read_only, v);
    } else {
        v.rw.push(s(dir));
    }
}

/// The workspace folders registered on this server (`None`: no database,
/// or it can't be read).
pub fn registered_workspaces() -> Option<Vec<PathBuf>> {
    let db = crate::db::try_shared()?;
    db.read(|c| -> rusqlite::Result<Vec<PathBuf>> {
        let mut st = c.prepare("SELECT path FROM projects WHERE path IS NOT NULL AND path != ''")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        rows.map(|r| r.map(PathBuf::from)).collect()
    })
    .map_err(|e| crate::log_debug!("[agents] fence view: the registered workspaces can't be read: {e}"))
    .ok()
}

/// The harness logins this session runs on: exactly its own slot when
/// pinned (`~/.k2/llm-accounts/<tool>/<id>/`), else the tool's own home.
/// A Claude Code home is opened entry by entry ([`claude_home_rules`]).
fn harness_rules(i: &ViewInputs, slots: &Path, v: &mut FenceView) -> Result<(), String> {
    for (var, default_dir, default_file) in HARNESS_HOMES {
        let tool_home = i.home.join(default_dir);
        // Gemini's home is one read-write rule ([`carved_home`]), so only a
        // session that runs Gemini (or Antigravity, which keeps its state
        // there) gets it; any other fenced session can't reach it at all.
        if *var == "GEMINI_HOME" && !runs_any(i, GEMINI_HOME_CLIS) {
            continue;
        }
        match pinned_home(i, slots, var, &tool_home)? {
            Some((dir, slot)) => {
                home_rules(i, var, &dir, v);
                // A slot's links into the tool's own home: only the ones K2's
                // slot code makes, each to the same-named entry there.
                if slot {
                    for (target, write) in slot_links(&dir, &tool_home, var) {
                        if !under(&target, &canon(i.k2_home)) {
                            if write {
                                // A database's -wal / -shm beside it (made
                                // by prepare_harness_homes), when they are
                                // plain files there.
                                if target.to_string_lossy().ends_with(".sqlite") {
                                    for suffix in ["-wal", "-shm"] {
                                        let side = PathBuf::from(format!("{}{suffix}", target.display()));
                                        if std::fs::symlink_metadata(&side).is_ok_and(|m| m.is_file()) {
                                            v.rw.push(s(&side));
                                        }
                                    }
                                }
                                v.rw.push(s(&target));
                            } else {
                                v.ro.push(s(&target));
                            }
                        }
                    }
                }
            }
            None => {
                home_rules(i, var, &tool_home, v);
                if let Some(f) = default_file {
                    if CLAUDE_READ_ONLY_ENTRIES.contains(f) {
                        v.ro.push(s(&i.home.join(f)));
                    } else {
                        v.rw.push(s(&i.home.join(f)));
                    }
                }
            }
        }
    }
    Ok(())
}

/// The Codex home entries a fenced session may reach through its slot's
/// links, by name (review R2): `Some(true)` read-write (its conversations
/// and their state), `Some(false)` read-only (shared skills, prompts,
/// instructions), `None` never: `auth.json`, `config.toml` (its notify and
/// MCP commands run in unfenced sessions), and every name not listed (a
/// link K2 didn't make, or a new Codex entry, stays outside the fence
/// until it is listed here).
pub fn codex_link_access(name: &str) -> Option<bool> {
    const RW: &[&str] = &["sessions", "archived_sessions", "history.jsonl"];
    const RO: &[&str] = &["skills", "prompts", "AGENTS.md", "rules"];
    if RW.contains(&name) || codex_state_db(name) {
        return Some(true);
    }
    RO.contains(&name).then_some(false)
}

/// Codex's state database: `state_<n>.sqlite`, with `-wal` / `-shm`.
fn codex_state_db(name: &str) -> bool {
    let base = name.strip_suffix("-wal").or_else(|| name.strip_suffix("-shm")).unwrap_or(name);
    base.strip_prefix("state_")
        .and_then(|r| r.strip_suffix(".sqlite"))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The links inside a login slot that K2's slot code makes
/// (`llm_accounts::pins`), and where they point: each must resolve to the
/// same-named entry directly inside the tool's own home (a Claude slot:
/// only [`crate::llm_accounts::pins::CLAUDE_SHARED_ENTRIES`]). A link the
/// agent planted (the slot is read-write to it) to anywhere else gets no
/// rule (review F2). A Codex slot only by name too ([`codex_link_access`],
/// review R2): it writes through its conversation links and reads its
/// skills; a Claude slot only reads its linked settings and skills.
pub fn slot_links(slot: &Path, tool_home: &Path, var: &str) -> Vec<(PathBuf, bool)> {
    let tool_home = canon(tool_home);
    let Ok(rd) = std::fs::read_dir(slot) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_symlink()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let write = match var {
                "CLAUDE_CONFIG_DIR" if crate::llm_accounts::pins::CLAUDE_SHARED_ENTRIES.contains(&name.as_str()) => false,
                "CODEX_HOME" => codex_link_access(&name)?,
                _ => return None,
            };
            let target = std::fs::canonicalize(e.path()).ok()?;
            (target == tool_home.join(&name)).then_some((target, write))
        })
        .collect()
}

// ── the environment of a fenced session ───────────────────────────────

/// Variables a fenced session never gets: they hand it something outside
/// its fence (the owner's ssh-agent, the session bus).
pub const FENCE_ENV_DROP: &[&str] = &["SSH_AUTH_SOCK", "SSH_AGENT_PID", "GPG_AGENT_INFO", "DBUS_SESSION_BUS_ADDRESS"];

/// The fence's environment, as the helper applies it: the drops above,
/// the private temp dir as `TMPDIR`, and its own build and package caches
/// ([`FENCE_CACHE_ENV`]).
pub fn fence_env(spec: &mut ExecSpec, tmp_dir: &Path) {
    spec.unset.extend(FENCE_ENV_DROP.iter().map(|k| k.to_string()));
    spec.set.insert("TMPDIR".into(), s(tmp_dir));
    let cache = fence_cache_dir(tmp_dir);
    for (var, sub) in FENCE_CACHE_ENV {
        spec.set.insert(var.to_string(), s(&cache.join(sub)));
    }
}

/// The daemon's own variables the exec helper also gets, with the daemon's
/// values: where K2's home is. Beside them only the plan and the program's
/// environment as data.
pub fn helper_own_names() -> Vec<&'static str> {
    let mut v = vec!["HOME", "USER"];
    v.extend(k2_client::env_names::names_under(k2_client::env_names::HOME_OVERRIDE, k2_client::env_names::BRAND_PREFIX));
    v
}

/// The exec helper's whole environment: the daemon's own
/// [`helper_own_names`] (`own` looks them up), the plan, and each variable of
/// the program's environment as data ([`ENV_ENTRY`]). No variable of the
/// session has an effect on the helper.
pub fn helper_env(spec_json: &str, program: &BTreeMap<String, String>, own: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = helper_own_names().into_iter().filter_map(|k| Some((k.to_string(), own(k)?))).collect();
    env.insert(ENV_SPEC.into(), spec_json.into());
    for (n, (k, v)) in program.iter().enumerate() {
        env.insert(format!("{ENV_ENTRY}{n}"), format!("{k}={v}"));
    }
    env
}

/// The program's environment from the helper's own ([`helper_env`]): all `n`
/// entries, or why the plan can't be carried out.
fn program_env(n: usize, get: impl Fn(&str) -> Option<std::ffi::OsString>) -> Result<Vec<(std::ffi::OsString, std::ffi::OsString)>, String> {
    let mut out = Vec::new();
    for i in 0..n {
        let name = format!("{ENV_ENTRY}{i}");
        let raw = get(&name).ok_or_else(|| format!("{name} is missing"))?;
        let bytes = raw.as_encoded_bytes();
        let eq = bytes.iter().position(|b| *b == b'=').filter(|p| *p > 0).ok_or_else(|| format!("{name} isn't NAME=value"))?;
        // SAFETY: both halves come from `as_encoded_bytes`, split at an ASCII
        // byte.
        unsafe {
            out.push((
                std::ffi::OsString::from_encoded_bytes_unchecked(bytes[..eq].to_vec()),
                std::ffi::OsString::from_encoded_bytes_unchecked(bytes[eq + 1..].to_vec()),
            ));
        }
    }
    Ok(out)
}

/// `kv` (one string of a process's environment) without the [`ENV_ENTRY`]
/// wrapping: what a reader of a session's `/proc/<pid>/environ` compares,
/// the same before and after the helper runs the program.
pub fn plain_env_entry(kv: &[u8]) -> &[u8] {
    let Some(rest) = kv.strip_prefix(ENV_ENTRY.as_bytes()) else { return kv };
    match rest.iter().position(|b| *b == b'=') {
        Some(p) if p > 0 && rest[..p].iter().all(u8::is_ascii_digit) => &rest[p + 1..],
        _ => kv,
    }
}

// ── Landlock (raw syscalls; ABI 1–5) ──────────────────────────────────

/// Landlock filesystem rights (`include/uapi/linux/landlock.h`).
pub mod access {
    pub const EXECUTE: u64 = 1 << 0;
    pub const WRITE_FILE: u64 = 1 << 1;
    pub const READ_FILE: u64 = 1 << 2;
    pub const READ_DIR: u64 = 1 << 3;
    pub const REMOVE_DIR: u64 = 1 << 4;
    pub const REMOVE_FILE: u64 = 1 << 5;
    pub const MAKE_CHAR: u64 = 1 << 6;
    pub const MAKE_DIR: u64 = 1 << 7;
    pub const MAKE_REG: u64 = 1 << 8;
    pub const MAKE_SOCK: u64 = 1 << 9;
    pub const MAKE_FIFO: u64 = 1 << 10;
    pub const MAKE_BLOCK: u64 = 1 << 11;
    pub const MAKE_SYM: u64 = 1 << 12;
    /// ABI 2.
    pub const REFER: u64 = 1 << 13;
    /// ABI 3.
    pub const TRUNCATE: u64 = 1 << 14;
    /// ABI 5.
    pub const IOCTL_DEV: u64 = 1 << 15;
    /// The rights a rule on a file (not a directory) may carry.
    pub const FILE_RIGHTS: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
    pub const RO: u64 = EXECUTE | READ_FILE | READ_DIR;
}

/// Every filesystem right a ruleset handles at Landlock ABI `abi` (all of
/// them: what isn't granted is denied). `0` below ABI 1.
pub fn handled_for_abi(abi: i64) -> u64 {
    use access::*;
    if abi < 1 {
        return 0;
    }
    let mut h = (1u64 << 13) - 1;
    if abi >= 2 {
        h |= REFER;
    }
    if abi >= 3 {
        h |= TRUNCATE;
    }
    if abi >= 5 {
        h |= IOCTL_DEV;
    }
    h
}

/// The rights one rule carries: read-only or read-write, cut to what the
/// ruleset handles, and to file rights when the path is a file.
pub fn rule_rights(rw: bool, is_dir: bool, handled: u64) -> u64 {
    let want = if rw { handled } else { access::RO };
    let want = want & handled;
    if is_dir {
        want
    } else {
        want & access::FILE_RIGHTS
    }
}

/// Landlock scopes (ABI 6, Linux 6.12; review F11): a fenced agent can't
/// signal processes outside its domain (the daemon, ptyd, other agents) or
/// connect to an abstract Unix socket outside it. Below ABI 6 there is no
/// scope: signals stay a known gap until the Jail or Guard.
pub const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
pub const SCOPE_SIGNAL: u64 = 1 << 1;

pub fn scoped_for_abi(abi: i64) -> u64 {
    if abi >= 6 {
        SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
    } else {
        0
    }
}

/// What the fence did (for the session's audit line and the tests).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FenceReport {
    pub abi: i64,
    pub rules: usize,
    pub skipped: Vec<String>,
}

#[cfg(target_os = "linux")]
mod ll {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: i32 = 1;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    /// The kernel's Landlock ABI (≤ 0: not available, with the errno).
    pub fn abi() -> Result<i64, std::io::Error> {
        // SAFETY: the version query takes no attribute.
        let r = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, std::ptr::null::<u8>(), 0usize, CREATE_RULESET_VERSION) };
        if r < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(r)
        }
    }

    pub fn create(handled: u64, scoped: u64) -> std::io::Result<OwnedFd> {
        let attr = RulesetAttr { handled_access_fs: handled, handled_access_net: 0, scoped };
        // SAFETY: attr outlives the call; the size is its size (the
        // kernel accepts a larger struct whose extra fields are zero).
        let fd = unsafe {
            libc::syscall(libc::SYS_landlock_create_ruleset, &attr as *const RulesetAttr, std::mem::size_of::<RulesetAttr>(), 0u32)
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a new fd owned from here.
        Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
    }

    pub fn add(ruleset: &OwnedFd, path: &OwnedFd, allowed: u64) -> std::io::Result<()> {
        let attr = PathBeneathAttr { allowed_access: allowed, parent_fd: path.as_raw_fd() };
        // SAFETY: attr outlives the call.
        let r = unsafe {
            libc::syscall(libc::SYS_landlock_add_rule, ruleset.as_raw_fd(), RULE_PATH_BENEATH, &attr as *const PathBeneathAttr, 0u32)
        };
        if r < 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn restrict(ruleset: &OwnedFd) -> std::io::Result<()> {
        // SAFETY: plain prctl/syscall on our own process.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// Tests only: this thread (or, by [`TEST_NO_LANDLOCK_ENV`], this test
    /// process) acts as a kernel without Landlock.
    pub(crate) static TEST_NO_LANDLOCK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(crate) const TEST_NO_LANDLOCK_ENV: &str = "K2_TEST_NO_LANDLOCK";

/// The kernel's Landlock ABI, or why there is none.
pub fn landlock_abi() -> Result<i64, String> {
    #[cfg(test)]
    if TEST_NO_LANDLOCK.with(|c| c.get()) || std::env::var_os(TEST_NO_LANDLOCK_ENV).is_some() {
        return Err("this kernel has no Landlock (test)".into());
    }
    #[cfg(target_os = "linux")]
    {
        match ll::abi() {
            Ok(n) if n >= 1 => Ok(n),
            Ok(n) => Err(format!("Landlock ABI {n}")),
            Err(e) if e.raw_os_error() == Some(libc::EOPNOTSUPP) => Err("Landlock is built in but not enabled at boot (lsm=)".into()),
            Err(e) if e.raw_os_error() == Some(libc::ENOSYS) => Err("this kernel has no Landlock".into()),
            Err(e) => Err(format!("Landlock: {e}")),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("Landlock is Linux only".into())
    }
}

/// Fence this process (and everything it runs from now on) with `view`.
/// No way back: Landlock domains only ever narrow.
pub fn apply_fence(view: &FenceView) -> Result<FenceReport, String> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::{FromRawFd, OwnedFd};
        let abi = landlock_abi()?;
        let handled = handled_for_abi(abi);
        let ruleset = ll::create(handled, scoped_for_abi(abi)).map_err(|e| format!("Landlock ruleset: {e}"))?;
        let mut rep = FenceReport { abi, ..FenceReport::default() };
        for req in &view.required {
            if !Path::new(req).exists() {
                return Err(format!("{req} doesn't exist"));
            }
        }
        let rules = view.ro.iter().map(|p| (p, false)).chain(view.rw.iter().map(|p| (p, true)));
        for (p, rw) in rules {
            let c = std::ffi::CString::new(p.as_str()).map_err(|_| format!("NUL in {p:?}"))?;
            // Review V1: no link followed anywhere in the path (the daemon
            // sends resolved paths); a link there opens nothing.
            let fd = open_no_links(&c);
            if fd < 0 {
                let e = std::io::Error::last_os_error();
                if view.required.contains(p) {
                    return Err(format!("{p}: {e}"));
                }
                rep.skipped.push(format!("{p}: {e}"));
                continue;
            }
            // SAFETY: just opened.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let Some(is_dir) = kind_of(&fd) else {
                rep.skipped.push(format!("{p}: a link or an unknown kind"));
                continue;
            };
            ll::add(&ruleset, &fd, rule_rights(rw, is_dir, handled)).map_err(|e| format!("Landlock rule {p}: {e}"))?;
            rep.rules += 1;
        }
        ll::restrict(&ruleset).map_err(|e| format!("Landlock restrict: {e}"))?;
        Ok(rep)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = view;
        Err("the folder fence is Linux only in this release".into())
    }
}

/// `open(path, O_PATH)` following no link in any component: `openat2` with
/// `RESOLVE_NO_SYMLINKS`, or `O_NOFOLLOW` (the last component only) on a
/// kernel without it. `-1` with errno set on failure.
#[cfg(target_os = "linux")]
fn open_no_links(c: &std::ffi::CStr) -> libc::c_int {
    #[repr(C)]
    struct OpenHow {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    const RESOLVE_NO_SYMLINKS: u64 = 0x04;
    let how = OpenHow { flags: (libc::O_PATH | libc::O_CLOEXEC) as u64, mode: 0, resolve: RESOLVE_NO_SYMLINKS };
    // SAFETY: openat2 with a NUL-terminated path and a sized struct.
    let fd = unsafe { libc::syscall(libc::SYS_openat2, libc::AT_FDCWD, c.as_ptr(), &how as *const OpenHow, std::mem::size_of::<OpenHow>()) } as libc::c_int;
    if fd >= 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOSYS) {
        return fd;
    }
    // SAFETY: O_PATH open; the caller owns the fd.
    unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC) }
}

/// A rule's kind from its open handle: `Some(true)` a folder, `Some(false)`
/// a file or device, `None` a link (opened as itself) or unreadable.
#[cfg(target_os = "linux")]
fn kind_of(fd: &std::os::fd::OwnedFd) -> Option<bool> {
    use std::os::fd::AsRawFd;
    // SAFETY: fstat into a zeroed struct on an open fd.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return None;
    }
    match st.st_mode & libc::S_IFMT {
        libc::S_IFLNK => None,
        libc::S_IFDIR => Some(true),
        _ => Some(false),
    }
}

/// `~/.k2/hooks` is opened only when it is a real folder of this user's
/// holding plain files only.
fn hooks_are_plain(dir: &Path) -> bool {
    let Ok(m) = std::fs::symlink_metadata(dir) else { return false };
    if !m.is_dir() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no failure mode.
        if m.uid() != unsafe { libc::geteuid() } {
            return false;
        }
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().all(|e| e.file_type().is_ok_and(|t| t.is_file()))
}

/// The largest spec the exec helper is handed (it travels in one
/// environment string; Linux takes up to 128 KiB there).
pub const SPEC_MAX: usize = 120 * 1024;

/// The spec as the exec helper reads it, or a refusal that says why when
/// the view is too large to hand over (review V4).
pub fn spec_json(spec: &ExecSpec) -> Result<String, String> {
    let json = serde_json::to_string(spec).map_err(|e| e.to_string())?;
    if json.len() > SPEC_MAX {
        let rules = spec.fence.as_ref().map_or(0, |v| v.ro.len() + v.rw.len());
        return Err(format!(
            "the folder fence's view has {rules} rules ({} KiB), more than a session start can carry ({} KiB): a folder {} carves (/tmp, /dev) holds too many entries; the session doesn't start",
            json.len() / 1024,
            SPEC_MAX / 1024,
            crate::brand::PRODUCT_NAME
        ));
    }
    Ok(json)
}

/// Join the cgroup at `dir` (this process; children follow) and confirm
/// the kernel put it there.
pub fn join_cgroup(dir: &str) -> Result<(), String> {
    use std::io::Write;
    let procs = Path::new(dir).join("cgroup.procs");
    let mut f = std::fs::OpenOptions::new().write(true).open(&procs).map_err(|e| format!("{}: {e}", procs.display()))?;
    f.write_all(b"0").map_err(|e| format!("join {dir}: {e}"))?;
    let me = std::fs::read_to_string("/proc/self/cgroup").map_err(|e| format!("/proc/self/cgroup: {e}"))?;
    let now = crate::agents_leaf::parse_self_cgroup(&me).ok_or("no cgroup v2 path in /proc/self/cgroup")?;
    let want = dir.strip_prefix(crate::agent_cgroup::CGROUP_FS).unwrap_or(dir);
    if now.trim_end_matches('/') != want.trim_end_matches('/') {
        return Err(format!("joined {dir} but the kernel says {now}"));
    }
    Ok(())
}

/// How long the helper waits for the root helper to place it (M1b).
pub const WAIT_PLACED_SECS: u64 = 30;

/// M1b: wait until the kernel says this process is in `dir` (the root
/// helper moved it there), and that the cgroup is root's.
pub fn wait_placed(dir: &str, within: std::time::Duration) -> Result<(), String> {
    match wait_placed_or(dir, within, None)? {
        Waited::Placed => Ok(()),
        Waited::Degraded => Err("degraded without a degrade file".into()),
    }
}

/// How [`wait_placed_or`] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// In `dir`, a root-owned cgroup holding this process.
    Placed,
    /// Record mode: the daemon wrote the degrade file (the root helper
    /// didn't place it); the file is gone and the program runs unplaced.
    Degraded,
}

/// [`wait_placed`], or, with `degrade` (record mode only), until the daemon
/// writes that file. The file is removed once seen; a file that can't be
/// removed is refused (it would degrade the next spawn of the same id).
pub fn wait_placed_or(dir: &str, within: std::time::Duration, degrade: Option<&std::path::Path>) -> Result<Waited, String> {
    let want = dir.strip_prefix(crate::agent_cgroup::CGROUP_FS).unwrap_or(dir).trim_end_matches('/').to_string();
    let t = std::time::Instant::now();
    loop {
        if let Some(f) = degrade {
            if std::fs::symlink_metadata(f).is_ok() {
                std::fs::remove_file(f).map_err(|e| format!("the degrade file {}: {e}", f.display()))?;
                return Ok(Waited::Degraded);
            }
        }
        let me = std::fs::read_to_string("/proc/self/cgroup").map_err(|e| format!("/proc/self/cgroup: {e}"))?;
        let now = crate::agents_leaf::parse_self_cgroup(&me).ok_or("no cgroup v2 path in /proc/self/cgroup")?;
        if now.trim_end_matches('/') == want {
            // Review B3: the cgroup it is in now is root's and holds it, by
            // one handle (never a lookup by name after reading /proc).
            if !crate::agent_cgroup::held_by(std::path::Path::new(dir), std::process::id(), 0) {
                return Err(format!("{dir} is not a root-owned cgroup holding this process"));
            }
            return Ok(Waited::Placed);
        }
        if t.elapsed() >= within {
            return Err(format!("the root helper didn't place it in {dir} within {}s (still in {now})", within.as_secs()));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Pure: a degrade file only for a record-mode session that waits to be
/// placed, never beside the terminal device rule (that rule lives on the
/// scope, so such a session never runs unplaced), and only as an absolute
/// path. A fenced session in record mode keeps the shared terminal mode,
/// its fence and its socket block, as it has without a scope, so it may
/// degrade.
pub fn degrade_allowed(spec: &ExecSpec) -> Result<(), String> {
    let Some(d) = spec.degrade.as_deref() else { return Ok(()) };
    if spec.terminals.is_some_and(|t| t.mode == crate::agent_terminals::Mode::Device) {
        return Err("a degrade file beside the terminal device rule (it needs the scope)".into());
    }
    if spec.wait_cgroup.is_none() {
        return Err("a degrade file without a placement to wait for".into());
    }
    if !std::path::Path::new(d).is_absolute() {
        return Err(format!("the degrade file {d:?} isn't an absolute path"));
    }
    Ok(())
}

/// The helper: `k2-daemon --agent-exec -- <program> [args…]` (argv as the
/// process got it). Never returns on success.
pub fn run_from_args(args: &[std::ffi::OsString]) -> i32 {
    let refuse = |why: String| -> i32 {
        eprintln!("{} agent isolation refused to start this terminal: {why}. Nothing ran.", crate::brand::PRODUCT_NAME);
        EXIT_REFUSED
    };
    let rest: Vec<&std::ffi::OsString> = args.iter().skip(2).collect();
    let (dashdash, argv) = match rest.split_first() {
        Some((d, a)) => (d.to_str() == Some("--"), a),
        None => (false, &[][..]),
    };
    if !dashdash || argv.is_empty() {
        return refuse("usage: --agent-exec -- <program> [args…]".into());
    }
    let Some(raw) = std::env::var_os(ENV_SPEC) else { return refuse(format!("{ENV_SPEC} is missing")) };
    let spec: ExecSpec = match serde_json::from_slice(raw.as_encoded_bytes()) {
        Ok(s) => s,
        Err(e) => return refuse(format!("{ENV_SPEC}: {e}")),
    };
    if spec.v != 1 {
        return refuse(format!("{ENV_SPEC} version {} (this build reads 1)", spec.v));
    }
    let program_env = match spec.env.map(|n| program_env(n, |k| std::env::var_os(k))).transpose() {
        Ok(e) => e,
        Err(e) => return refuse(e),
    };
    if let Some(t) = spec.terminals {
        if t.v != 1 {
            return refuse(format!("{ENV_SPEC}: terminals version {} (this build reads 1)", t.v));
        }
        if spec.fence.is_none() {
            return refuse("a terminal device rule without a folder fence".into());
        }
        if t.mode == crate::agent_terminals::Mode::Device && spec.wait_cgroup.is_none() {
            return refuse("the terminal device rule needs a scope the root helper places".into());
        }
    }
    if let Some(dir) = spec.cgroup.as_deref() {
        if let Err(e) = join_cgroup(dir) {
            return refuse(format!("its agent cgroup: {e}"));
        }
    }
    if let Err(e) = degrade_allowed(&spec) {
        return refuse(e);
    }
    if let Some(dir) = spec.wait_cgroup.as_deref() {
        let degrade = spec.degrade.as_deref().map(std::path::Path::new);
        match wait_placed_or(dir, std::time::Duration::from_secs(WAIT_PLACED_SECS), degrade) {
            Ok(Waited::Placed) => {}
            // Record mode: the daemon recorded it; nothing is refused.
            Ok(Waited::Degraded) => eprintln!("{} agent walls (record mode): this session runs without its own scope.", crate::brand::PRODUCT_NAME),
            Err(e) => return refuse(format!("its agent cgroup: {e}")),
        }
    }
    // M2: the Unix-socket block's log and temp folder handle are opened
    // before the fence (the log is outside the view); only with a fence.
    #[cfg(target_os = "linux")]
    let block = match (spec.sockblock.as_ref(), spec.fence.is_some()) {
        (Some(b), true) => match crate::agent_sockblock::supervisor::prepare(b) {
            Ok(p) => p,
            Err(e) => return refuse(format!("its Unix-socket block: {e}")),
        },
        (Some(_), false) => return refuse("a Unix-socket block without a folder fence".into()),
        (None, _) => None,
    };
    #[cfg(not(target_os = "linux"))]
    if spec.sockblock.is_some() {
        return refuse("the Unix-socket block is Linux only".into());
    }
    // The session's terminal devices, before the fence: in the device mode
    // nothing runs until the scope refuses other terminals; in the shared
    // mode the fence opens only the session's own pty.
    let fence_view = match (spec.terminals.map(|t| t.mode), spec.fence.as_ref()) {
        #[cfg(target_os = "linux")]
        (Some(crate::agent_terminals::Mode::Device), v) => {
            if let Err(e) = crate::agent_terminals::wait_device_rule(crate::agent_terminals::DEVICE_RULE_WAIT) {
                return refuse(e);
            }
            v.cloned()
        }
        #[cfg(unix)]
        (Some(crate::agent_terminals::Mode::Shared), Some(v)) => Some(crate::agent_terminals::shared_view(v, crate::agent_terminals::own_pty_name().as_deref())),
        (_, v) => v.cloned(),
    };
    if let Some(view) = fence_view.as_ref() {
        if let Err(e) = apply_fence(view) {
            return refuse(format!("its folder fence: {e}"));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // The program's environment: the one the plan carries, minus the
        // fence's drops, plus its settings (this process's own stays put,
        // and reaches the program in no part).
        // Under the block the program is the supervisor's child, in this
        // session (never one of its own: it keeps the terminal).
        #[cfg(target_os = "linux")]
        let mut c = if block.is_some() { crate::bg_proc::command_keeping_session(argv[0]) } else { crate::bg_proc::command(argv[0]) };
        #[cfg(not(target_os = "linux"))]
        let mut c = crate::bg_proc::command(argv[0]);
        c.args(&argv[1..]);
        match program_env {
            Some(env) => c.env_clear().envs(env),
            None => c.env_remove(ENV_SPEC),
        };
        for k in &spec.unset {
            c.env_remove(k);
        }
        for (k, v) in &spec.set {
            c.env(k, v);
        }
        #[cfg(target_os = "linux")]
        if let Some(p) = block {
            return crate::agent_sockblock::supervisor::run(p, c);
        }
        let e = c.exec();
        eprintln!("{}: {}: {e}", crate::brand::PRODUCT_NAME, argv[0].to_string_lossy());
        127
    }
    #[cfg(not(unix))]
    {
        let _ = program_env;
        refuse("Unix only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// M2 (S0): what the daemon reads for an agent. A fenced agent: its
    /// workspace and private temp dir only. Any agent: never K2's home or
    /// a credential folder, also through a link in its workspace.
    #[cfg(unix)]
    #[test]
    fn the_daemon_reads_only_what_the_agent_may() {
        let root = std::env::temp_dir().join(format!("k2-reach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let k2 = home.join(".k2");
        let ws = home.join("DevProjects/A");
        let other = home.join("DevProjects/B");
        let tmp = k2.join("agents/ws-a/tmp");
        for d in [&ws, &other, &tmp, &home.join(".ssh"), &home.join(".config/gh")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [ws.join("report.md"), other.join("notes.md"), tmp.join("bundle.tar.gz"), home.join(".ssh/id_ed25519"), k2.join("daemon.token"), home.join(".config/gh/hosts.yml")] {
            std::fs::write(&f, "x").unwrap();
        }
        std::os::unix::fs::symlink(home.join(".ssh/id_ed25519"), ws.join("key")).unwrap();
        std::os::unix::fs::symlink(k2.join("daemon.token"), ws.join("token")).unwrap();
        for fenced in [false, true] {
            let r = AgentReach { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: Some(&tmp), fenced };
            let what = if fenced { "fenced" } else { "unfenced" };
            assert_eq!(reach_refusal(&r, &ws.join("report.md")), None, "{what}: its workspace");
            assert_eq!(reach_refusal(&r, &tmp.join("bundle.tar.gz")), None, "{what}: its temp dir");
            for secret in [home.join(".ssh/id_ed25519"), k2.join("daemon.token"), home.join(".config/gh/hosts.yml"), ws.join("key"), ws.join("token")] {
                assert!(reach_refusal(&r, &secret).is_some(), "{what}: {} is refused", secret.display());
            }
            assert!(reach_refusal(&r, Path::new("relative.md")).is_some(), "{what}: a relative path");
            assert_eq!(reach_refusal(&r, &other.join("notes.md")).is_some(), fenced, "{what}: another workspace");
            assert_eq!(reach_refusal(&r, &ws.join("../B/notes.md")).is_some(), fenced, "{what}: another workspace by ..");
        }
        // Another agent's temp dir is K2's folder to this one.
        let r = AgentReach { home: &home, k2_home: &k2, workspace: &other, tmp_dir: Some(&k2.join("agents/ws-b/tmp")), fenced: false };
        assert!(reach_refusal(&r, &tmp.join("bundle.tar.gz")).is_some(), "another agent's temp dir");
        // M2 review: a folder holding K2's folder or a credential folder (the
        // home, the root) is refused; an unresolvable path is refused for
        // every agent (L4).
        for fenced in [false, true] {
            let r = AgentReach { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: Some(&tmp), fenced };
            assert!(reach_refusal(&r, &home).is_some(), "the home folder");
            assert!(reach_refusal(&r, Path::new("/")).is_some(), "the root");
            assert!(reach_refusal(&r, &ws.join("gone.md")).is_some(), "an unresolvable path");
        }
        // L3: a credential folder that is itself a link is matched by where it resolves.
        let vault_dir = root.join("elsewhere-aws");
        std::fs::create_dir_all(&vault_dir).unwrap();
        std::fs::write(vault_dir.join("credentials"), "x").unwrap();
        std::os::unix::fs::symlink(&vault_dir, home.join(".aws")).unwrap();
        let r = AgentReach { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: Some(&tmp), fenced: false };
        assert!(reach_refusal(&r, &home.join(".aws/credentials")).is_some(), "~/.aws through its link");
        assert!(reach_refusal(&r, &vault_dir.join("credentials")).is_some(), "~/.aws's target by its own name");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// M2 review F2: the workspace's `.git` file is the agent's own. A git
    /// folder it names counts for nothing in the reach check, and the fence
    /// refuses one outside the workspace (a planted `.git` naming `~/.ssh`,
    /// or a `commondir` of `../../../.k2`) instead of opening it.
    #[cfg(unix)]
    #[test]
    fn a_planted_git_file_opens_nothing() {
        let root = std::env::temp_dir().join(format!("k2-gitfile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let k2 = home.join(".k2");
        let ws = home.join("DevProjects/A");
        let tmp = k2.join("agents/ws-a/tmp");
        for d in [&ws, &tmp, &home.join(".ssh"), &ws.join("g")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(home.join(".ssh/id_ed25519"), "KEY").unwrap();
        std::fs::write(k2.join("daemon.token"), "TOKEN").unwrap();
        let env = BTreeMap::new();
        let view = |ws: &Path| default_view(&ViewInputs { home: &home, k2_home: &k2, workspace: ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: None });
        // `.git` naming ~/.ssh.
        std::fs::write(ws.join(".git"), format!("gitdir: {}\n", home.join(".ssh").display())).unwrap();
        let r = AgentReach { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: Some(&tmp), fenced: true };
        assert!(reach_refusal(&r, &home.join(".ssh/id_ed25519")).is_some(), "a git dir named by the agent opens nothing");
        let e = view(&ws).expect_err("the fence refuses a git folder outside the workspace");
        assert!(e.contains("outside it"), "{e}");
        // `.git` naming a folder inside, whose commondir climbs to ~/.k2.
        std::fs::write(ws.join(".git"), "gitdir: g\n").unwrap();
        std::fs::write(ws.join("g/commondir"), "../../../.k2\n").unwrap();
        let e = view(&ws).expect_err("a commondir out to ~/.k2 refuses the fence");
        assert!(e.contains("outside it"), "{e}");
        // Both inside the workspace: the fence is the workspace's, nothing more.
        std::fs::create_dir_all(ws.join("main.git")).unwrap();
        std::fs::write(ws.join("g/commondir"), "../main.git\n").unwrap();
        let v = view(&ws).expect("git folders inside the workspace are fine");
        for p in v.rw.iter().chain(&v.ro) {
            let p = canon(Path::new(p));
            assert!(!p.starts_with(canon(&k2)) || p.starts_with(canon(&tmp)) || p.starts_with(fence_cache_dir(&canon(&tmp))) || p.ends_with("bin") || p.ends_with("hooks") || p.ends_with("daemon.port") || p.ends_with("heartbeat.port"), "{}", p.display());
            assert!(!p.starts_with(canon(&home.join(".ssh"))), "{}", p.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The secrets roots leave a fenced view (other sessions' secret files,
    /// passports and ssh-agent sockets), except the folder the vault made for
    /// this session (review V2: an input of its own, never the environment),
    /// opened read-only; the rest of a folder holding a root stays open;
    /// `~/.k2/hooks` is read and run when it holds plain files only.
    #[test]
    fn a_fenced_view_leaves_other_sessions_secrets_out() {
        // TMPDIR held steady while the views are built; the temp folder read once.
        let _env = crate::test_env::lock();
        let root = canon(&crate::test_env::stable_temp_dir()).join(format!("k2-secview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let k2 = home.join(".k2");
        let ws = home.join("DevProjects/A");
        let tmp = k2.join("agents/ws-a/tmp");
        let secrets = root.join("run-k2");
        let (own, other) = (secrets.join("own-1"), secrets.join("other-2"));
        let beside = root.join("beside");
        for d in [&ws, &tmp, &own, &other, &beside, &k2.join("hooks")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(other.join(".k2-passport"), "P").unwrap();
        std::fs::write(k2.join("hooks/notify.sh"), "#!/bin/sh\n").unwrap();
        let covers = |rules: &[String], p: &Path| rules.iter().any(|r| canon(p).starts_with(canon(Path::new(r))));
        // A system-wide rule over the root (the way `/run` and `/dev/shm` are).
        let carved = carve_all(&[root.display().to_string()], &[canon(&home), canon(&secrets)]);
        assert!(!covers(&carved, &other.join(".k2-passport")) && !covers(&carved, &own), "{carved:?}");
        assert!(covers(&carved, &beside), "what sits beside the roots stays open: {carved:?}");
        // The view: the vault's folder is opened, read-only.
        let mut env = BTreeMap::new();
        env.insert(SECRETS_DIR_ENV.to_string(), other.display().to_string());
        let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: Some(&own), launchers: &[], workspaces: None };
        let v = default_view_in(&i, &[secrets.clone()]).unwrap();
        assert!(covers(&v.ro, &own) && !covers(&v.rw, &own), "the session's own folder is read only: {:?}", v.ro);
        for (name, rules) in [("ro", &v.ro), ("rw", &v.rw)] {
            assert!(!covers(rules, &other), "{name}: the environment names another folder; it stays out: {rules:?}");
        }
        assert!(covers(&v.ro, &k2.join("hooks")), "the hooks are read and run: {:?}", v.ro);
        // No vault folder: nothing under the root opens, whatever the environment says.
        let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: None };
        let v = default_view_in(&i, &[secrets.clone()]).unwrap();
        assert!(!covers(&v.ro, &other) && !covers(&v.rw, &other) && !covers(&v.ro, &own), "{:?}", v.ro);
        // A folder outside every root, named as the session's own: nothing is
        // opened for it, so the view is the one that names no folder. (Is it
        // open at all? That depends on where the temp folder sits: under a
        // system rule such as /tmp or /var, it is open like the rest there.)
        let unnamed = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: None };
        let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: Some(&other), launchers: &[], workspaces: None };
        // Compared on this test's own folders: `root` sits under a system
        // rule (/tmp, /var), so each view also lists what sits beside `root`
        // and beside each folder above it, where other tests (in this
        // process or others) make and remove entries between the two calls.
        // An entry sitting directly in a folder above `root` (other than `/`)
        // is left out, unless it is itself on the way down to `root`. All
        // else is compared as it is: everything under `root`, the folders
        // above it, and every rule not sitting beside them.
        let ours = |v: FenceView| -> FenceView {
            let keep = |e: &String| {
                let p = Path::new(e);
                let beside = p.parent().is_some_and(|up| up.parent().is_some() && up != root.as_path() && root.starts_with(up));
                !beside || root.starts_with(p)
            };
            FenceView {
                rw: v.rw.into_iter().filter(|e| keep(e)).collect(),
                ro: v.ro.into_iter().filter(|e| keep(e)).collect(),
                required: v.required.into_iter().filter(|e| keep(e)).collect(),
            }
        };
        assert_eq!(
            ours(default_view_in(&i, &[own.clone()]).unwrap()),
            ours(default_view_in(&unnamed, &[own.clone()]).unwrap()),
            "a folder outside every root, named as the session's own, opens nothing"
        );
        // A link in the hooks folder: the folder stays out.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(home.join(".ssh"), k2.join("hooks/x")).unwrap();
            let v = default_view_in(&i, &[]).unwrap();
            assert!(!covers(&v.ro, &k2.join("hooks")), "{:?}", v.ro);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Review V1: a link in a carved folder (as a fenced session can plant
    /// in /dev/shm) is never a rule: one to the owner's keys, one into
    /// another session's secrets folder; a real folder beside them is.
    #[cfg(unix)]
    #[test]
    fn a_link_planted_in_a_carved_folder_is_never_a_rule() {
        let root = canon(&std::env::temp_dir()).join(format!("k2-carvelink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let shm = root.join("shm");
        let secrets = shm.join("k2-1000");
        let other = secrets.join("other-2");
        for d in [&home.join(".ssh"), &other, &shm.join("plain")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(home.join(".ssh"), shm.join("x")).unwrap();
        std::os::unix::fs::symlink(&other, shm.join("y")).unwrap();
        let rules = carve_all(&[shm.display().to_string()], &[canon(&home), canon(&secrets)]);
        assert!(rules.iter().any(|r| Path::new(r) == shm.join("plain")), "{rules:?}");
        for link in ["x", "y"] {
            assert!(!rules.iter().any(|r| Path::new(r) == shm.join(link)), "{link} is a link, never a rule: {rules:?}");
        }
        assert!(!rules.iter().any(|r| canon(Path::new(r)).starts_with(canon(&home))), "{rules:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Re-review R1: a base rule that is a link is resolved before the carve;
    /// the carved children are its real folder's, listed as they are, and a
    /// child that is a link is left out (never resolved again).
    #[cfg(unix)]
    #[test]
    fn base_rules_resolve_before_the_carve() {
        let root = canon(&std::env::temp_dir()).join(format!("k2-r1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let real = root.join("real");
        let (keep, secret, elsewhere) = (real.join("keep"), real.join("k2-1000"), root.join("elsewhere"));
        for d in [&keep, &secret, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&real, root.join("alias")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, real.join("swapped")).unwrap();
        let rules = resolve_then_carve(&[root.join("alias").display().to_string()], &[secret.clone()]);
        assert_eq!(rules, [keep.display().to_string()], "the real folder's own children, the link child out");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Review V4: a view too large to hand over is refused, saying why.
    #[test]
    fn a_view_too_large_to_hand_over_is_refused() {
        let view = FenceView { rw: vec![], ro: (0..5000).map(|n| format!("/tmp/an-entry-with-a-fairly-long-name-{n:05}")).collect(), required: vec![] };
        let spec = ExecSpec { v: 1, env: None, degrade: None, cgroup: None, wait_cgroup: None, fence: Some(view), unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
        let e = spec_json(&spec).expect_err("refused");
        assert!(e.contains("5000 rules") && e.contains("doesn't start"), "{e}");
        let small = ExecSpec { v: 1, env: None, degrade: None, cgroup: None, wait_cgroup: None, fence: Some(FenceView::default()), unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
        assert!(spec_json(&small).is_ok());
    }

    /// One list of roots for the vault and the fence, the `/dev/shm` one last.
    #[test]
    fn the_secrets_roots_keep_dev_shm_last() {
        let c = secrets_root_candidates(None, Some(Path::new("/run/k2-daemon")), Some(Path::new("/run/user/1000")), 1000, false);
        assert_eq!(c, [PathBuf::from("/run/k2-daemon"), PathBuf::from("/run/user/1000/k2"), PathBuf::from("/run/k2"), PathBuf::from("/dev/shm/k2-1000")]);
        assert_eq!(secrets_root_candidates(Some(Path::new("/x")), None, None, 1, false), [PathBuf::from("/x")]);
        assert_eq!(shm_secrets_root(&c), Some(&PathBuf::from("/dev/shm/k2-1000")));
    }

    /// M2 review F3: the daemon reads a file for an agent from the handle it
    /// checked. A link out is refused by where it opens; a swap after the
    /// open changes nothing; only regular files.
    #[cfg(unix)]
    #[test]
    fn the_daemon_reads_from_the_handle_it_checked() {
        use std::io::Read;
        let root = std::env::temp_dir().join(format!("k2-handle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let k2 = home.join(".k2");
        let ws = home.join("DevProjects/A");
        let tmp = k2.join("agents/ws-a/tmp");
        for d in [&ws, &tmp, &home.join(".ssh")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(home.join(".ssh/id_ed25519"), "KEY").unwrap();
        std::fs::write(ws.join("x"), "PLAIN").unwrap();
        std::os::unix::fs::symlink(home.join(".ssh/id_ed25519"), ws.join("key")).unwrap();
        let r = AgentReach { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: Some(&tmp), fenced: true };
        let e = open_for_agent(&r, &ws.join("key")).expect_err("a link out is checked where it opens");
        assert!(e.contains(".ssh"), "{e}");
        let (mut f, real) = open_for_agent(&r, &ws.join("x")).expect("its own file");
        assert_eq!(real, canon(&ws.join("x")), "the handle's own path");
        // The agent swaps the name for a link to the key after the check.
        std::fs::remove_file(ws.join("x")).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh/id_ed25519"), ws.join("x")).unwrap();
        let mut got = String::new();
        f.read_to_string(&mut got).unwrap();
        assert_eq!(got, "PLAIN", "the read comes from the checked handle, never the name");
        // Not a regular file: refused, without blocking.
        let fifo = ws.join("pipe");
        let c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(open_for_agent(&r, &fifo).unwrap_err().contains("regular file"));
        // A hard link made before the fence went on: refused for a fenced
        // agent, read for an unfenced one (its courtesy check is the path).
        std::fs::write(ws.join("one"), "ONE").unwrap();
        std::fs::hard_link(ws.join("one"), ws.join("two")).unwrap();
        assert!(open_for_agent(&r, &ws.join("two")).unwrap_err().contains("more than one name"));
        let open = AgentReach { fenced: false, ..r };
        assert!(open_for_agent(&open, &ws.join("two")).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn inputs<'a>(home: &'a Path, k2: &'a Path, ws: &'a Path, tmp: &'a Path, env: &'a BTreeMap<String, String>) -> ViewInputs<'a> {
        ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: env, own_secrets: None, launchers: &[], workspaces: None }
    }

    #[test]
    fn the_default_view_opens_the_workspace_and_never_k2_home() {
        let home = Path::new("/home/k2");
        let k2 = home.join(".k2");
        let ws = home.join("DevProjects/A");
        let tmp = k2.join("agents/ws-a/tmp");
        let env = BTreeMap::new();
        let v = default_view(&inputs(home, &k2, &ws, &tmp, &env)).unwrap();
        assert!(v.rw.contains(&"/home/k2/DevProjects/A".to_string()));
        assert_eq!(v.required, vec!["/home/k2/DevProjects/A".to_string()]);
        for p in v.rw.iter().chain(&v.ro) {
            assert_ne!(p, "/home/k2", "never the whole home");
            assert_ne!(p, "/home/k2/.k2", "never the whole ~/.k2");
            assert!(!p.ends_with("daemon.token") && !p.ends_with("heartbeat.token"), "{p}");
            assert!(!p.starts_with("/sys/fs/cgroup") || !v.rw.contains(p), "{p}");
            assert!(!p.contains("DevProjects/B"), "{p}");
            assert!(!p.ends_with(".ssh") && !p.ends_with(".aws") && !p.ends_with(".gnupg"), "{p}");
            assert!(!p.ends_with(".cargo/credentials.toml") && !p.ends_with(".config/gh"), "{p}");
            if p.starts_with("/home/k2/.k2") {
                assert!(
                    p == "/home/k2/.k2/bin" || p.ends_with(".port") || p.starts_with("/home/k2/.k2/agents/ws-a/tmp") || p == "/home/k2/.k2/agents/ws-a/cache",
                    "only the CLI, the port files and its own temp dir and cache folder under ~/.k2: {p}"
                );
            }
        }
        assert!(!v.rw.iter().any(|p| p == "/sys" || p == "/sys/fs/cgroup"), "no write under /sys");
        // The pool login's own homes when no slot is pinned: Claude Code's
        // config folder only entry by entry, never as a whole.
        assert!(!v.rw.contains(&"/home/k2/.claude".to_string()) && v.ro.contains(&"/home/k2/.claude.json".to_string()) && !v.rw.contains(&"/home/k2/.claude.json".to_string()), "{:?}", v.rw);
        // With the registered workspaces known: its own project folder.
        let none: Vec<PathBuf> = Vec::new();
        let v = default_view(&ViewInputs { workspaces: Some(none.as_slice()), ..inputs(home, &k2, &ws, &tmp, &env) }).unwrap();
        assert!(v.rw.contains(&"/home/k2/.claude/projects/-home-k2-DevProjects-A".to_string()), "{:?}", v.rw);
        assert!(!v.rw.iter().chain(&v.ro).any(|p| p == "/home/k2/.claude" || p == "/home/k2/.claude/projects"), "{:?}", v.rw);
    }

    #[test]
    fn a_pinned_login_opens_exactly_its_own_slot() {
        let home = Path::new("/home/k2");
        let k2 = home.join(".k2");
        let ws = home.join("w/A");
        let tmp = PathBuf::from("/tmp/x");
        let mut env = BTreeMap::new();
        env.insert("CLAUDE_CONFIG_DIR".to_string(), "/home/k2/.k2/llm-accounts/claude/acct-1".to_string());
        let none: Vec<PathBuf> = Vec::new();
        let v = default_view(&ViewInputs { workspaces: Some(none.as_slice()), ..inputs(home, &k2, &ws, &tmp, &env) }).unwrap();
        assert!(v.rw.contains(&"/home/k2/.k2/llm-accounts/claude/acct-1/projects/-home-k2-w-A".to_string()), "{:?}", v.rw);
        assert!(!v.rw.iter().any(|p| p == "/home/k2/.claude"
            || p == "/home/k2/.k2/llm-accounts"
            || p == "/home/k2/.k2/llm-accounts/claude"
            || p == "/home/k2/.k2/llm-accounts/claude/acct-1"
            || p == "/home/k2/.k2/llm-accounts/claude/acct-1/projects"));
        // Not one slot: the wallet itself, or another part of ~/.k2.
        for bad in ["/home/k2/.k2/llm-accounts", "/home/k2/.k2/llm-accounts/claude", "/home/k2/.k2", "/home/k2/.k2/llm-accounts/claude/a/b"] {
            env.insert("CLAUDE_CONFIG_DIR".to_string(), bad.to_string());
            assert!(default_view(&inputs(home, &k2, &ws, &tmp, &env)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_workspace_holding_the_home_or_k2_home_is_refused() {
        let home = Path::new("/home/k2");
        let k2 = home.join(".k2");
        let tmp = PathBuf::from("/tmp/x");
        let env = BTreeMap::new();
        for ws in ["/home/k2", "/home", "/", "/home/k2/.k2", "/home/k2/.k2/x"] {
            assert!(default_view(&inputs(home, &k2, Path::new(ws), &tmp, &env)).is_err(), "{ws}");
        }
        assert!(default_view(&inputs(home, &k2, Path::new("relative/ws"), &tmp, &env)).is_err());
    }

    /// 0.46.18 macOS nightly: a workspace that resolves through a link
    /// (macOS's /home is a link to /System/Volumes/Data/home) was compared
    /// resolved against a home that didn't resolve, and passed. Real
    /// folders, so it bites on Linux too: a workspace given through a
    /// linked parent holding a home that isn't there (yet) is refused, and
    /// so is one holding a real home, given either way.
    #[cfg(unix)]
    #[test]
    fn a_workspace_holding_the_home_through_a_link_is_refused_either_way() {
        let base = std::env::temp_dir().join(format!("k2-fence-via-{}", uuid::Uuid::new_v4().simple()));
        let real = base.join("real");
        std::fs::create_dir_all(real.join("someone/.k2")).unwrap();
        std::os::unix::fs::symlink(&real, base.join("via")).unwrap();
        let via = base.join("via");
        let tmp = PathBuf::from("/tmp/x");
        let env = BTreeMap::new();
        // A home that doesn't resolve, under a workspace that does.
        let ghost = via.join("k2");
        let ghost_k2 = ghost.join(".k2");
        assert_ne!(canon(&via), via, "the workspace as given runs through a link");
        assert!(default_view(&inputs(&ghost, &ghost_k2, &via, &tmp, &env)).is_err(), "{}", via.display());
        // A real home, given through the link; the workspace given either way.
        let home = via.join("someone");
        let k2 = home.join(".k2");
        for ws in [via.clone(), real.clone(), home.clone(), k2.clone()] {
            assert!(default_view(&inputs(&home, &k2, &ws, &tmp, &env)).is_err(), "{}", ws.display());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A home under a system rule (/tmp here; /var/lib/k2 on some boxes):
    /// the system rule is carved so it never covers the home or ~/.k2.
    #[test]
    fn a_rule_never_covers_the_home_or_k2_home() {
        let root = std::env::temp_dir().join(format!("k2-carve-{}", uuid::Uuid::new_v4().simple()));
        let home = root.join("homes/k2");
        let k2 = home.join(".k2");
        for d in [k2.clone(), home.join("ws/A"), root.join("other/x"), root.join("homes/someone")] {
            std::fs::create_dir_all(&d).unwrap();
        }
        let avoid = vec![canon(&home), canon(&k2)];
        let got: Vec<PathBuf> = carve(&canon(&root), &avoid);
        let r = canon(&root);
        assert_eq!(got, vec![r.join("homes/someone"), r.join("other")], "siblings stay, the home and the path down to it don't");
        let env = BTreeMap::new();
        let v = FenceView { ro: vec![s(&root)], ..FenceView::default() };
        let carved = carve_all(&v.ro, &avoid);
        assert!(!carved.iter().any(|p| Path::new(p) == r || canon(Path::new(p)) == canon(&home)), "{carved:?}");
        let tmp = root.join("tmp-a");
        let view = default_view(&inputs(&home, &k2, &home.join("ws/A"), &tmp, &env)).unwrap();
        for p in view.ro.iter().chain(&view.rw) {
            let c = canon(Path::new(p));
            assert!(!canon(&k2).starts_with(&c), "a rule covers ~/.k2: {p}");
            assert!(!canon(&home).starts_with(&c), "a rule covers the home: {p}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Review F2: a link the agent plants in its own (read-write) slot, a
    /// harness home pointing anywhere else, or a workspace that is a link to
    /// the home never widens the fence.
    #[cfg(unix)]
    #[test]
    fn planted_links_and_odd_harness_homes_never_widen_the_fence() {
        let root = std::env::temp_dir().join(format!("k2-f2-{}", uuid::Uuid::new_v4().simple()));
        let home = root.join("home");
        let k2 = home.join(".k2");
        let slot = k2.join("llm-accounts/codex/acct-1");
        for d in [slot.clone(), home.join(".ssh"), home.join(".codex/sessions"), home.join("ws/A"), home.join(".claude/skills")] {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(home.join(".codex/config.toml"), "x").unwrap();
        // K2's own link (same name in the tool home) and two planted ones.
        std::os::unix::fs::symlink(home.join(".codex/sessions"), slot.join("sessions")).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh"), slot.join("x")).unwrap();
        std::os::unix::fs::symlink(&home, slot.join("everything")).unwrap();
        std::os::unix::fs::symlink(home.join(".codex/config.toml"), slot.join("renamed.toml")).unwrap();
        // Review R2: same-named links to the default login and its config.
        std::fs::write(home.join(".codex/auth.json"), "{}").unwrap();
        std::os::unix::fs::symlink(home.join(".codex/auth.json"), slot.join("auth.json")).unwrap();
        std::os::unix::fs::symlink(home.join(".codex/config.toml"), slot.join("config.toml")).unwrap();
        std::fs::write(home.join(".codex/state_5.sqlite"), "").unwrap();
        std::os::unix::fs::symlink(home.join(".codex/state_5.sqlite"), slot.join("state_5.sqlite")).unwrap();
        assert_eq!(slot_links(&slot, &home.join(".codex"), "CODEX_HOME").len(), 2, "only sessions and the state db: {:?}", slot_links(&slot, &home.join(".codex"), "CODEX_HOME"));
        assert_eq!((codex_link_access("auth.json"), codex_link_access("config.toml"), codex_link_access("state_5.sqlite-wal")), (None, None, Some(true)));
        assert_eq!((codex_link_access("state_.sqlite"), codex_link_access("skills"), codex_link_access("anything")), (None, Some(false), None));
        let tmp = root.join("tmp");
        let mut env = BTreeMap::new();
        env.insert("CODEX_HOME".to_string(), s(&slot));
        let v = default_view(&inputs(&home, &k2, &home.join("ws/A"), &tmp, &env)).unwrap();
        let all: Vec<PathBuf> = v.rw.iter().chain(&v.ro).map(|p| canon(Path::new(p))).collect();
        assert!(all.contains(&canon(&home.join(".codex/sessions"))), "K2's own slot link is followed: {all:?}");
        for bad in [home.join(".ssh"), canon(&home), home.join(".codex/config.toml"), home.join(".codex/auth.json")] {
            assert!(!all.contains(&canon(&bad)), "a planted link widened the fence to {}: {all:?}", bad.display());
        }
        // A harness home that is neither a slot nor the tool's own home.
        env.insert("CODEX_HOME".to_string(), s(&home.join(".ssh")));
        assert!(default_view(&inputs(&home, &k2, &home.join("ws/A"), &tmp, &env)).is_err());
        env.insert("CODEX_HOME".to_string(), s(&home.join(".codex")));
        assert!(default_view(&inputs(&home, &k2, &home.join("ws/A"), &tmp, &env)).is_ok(), "the tool's own home");
        // A workspace that is a link to the home.
        std::os::unix::fs::symlink(&home, root.join("ws-link")).unwrap();
        let env = BTreeMap::new();
        assert!(default_view(&inputs(&home, &k2, &root.join("ws-link"), &tmp, &env)).is_err(), "a link to the home is the home");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rights_follow_the_abi_and_the_file_kind() {
        use access::*;
        assert_eq!((scoped_for_abi(4), scoped_for_abi(5)), (0, 0), "no scopes before ABI 6");
        assert_eq!(scoped_for_abi(6), SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL);
        assert_eq!(handled_for_abi(0), 0);
        assert_eq!(handled_for_abi(1), (1 << 13) - 1);
        assert_eq!(handled_for_abi(4), handled_for_abi(3), "ABI 4 adds network rights only");
        assert!(handled_for_abi(3) & TRUNCATE != 0 && handled_for_abi(2) & TRUNCATE == 0);
        assert!(handled_for_abi(5) & IOCTL_DEV != 0);
        let h = handled_for_abi(4);
        assert_eq!(rule_rights(false, true, h), RO);
        assert_eq!(rule_rights(false, false, h), EXECUTE | READ_FILE, "a file rule can't carry READ_DIR");
        assert_eq!(rule_rights(true, false, h), EXECUTE | READ_FILE | WRITE_FILE | TRUNCATE);
        assert_eq!(rule_rights(true, true, h), h);
        assert_eq!(rule_rights(false, true, h) & (WRITE_FILE | MAKE_REG | REMOVE_FILE), 0, "read-only means read-only");
    }

    #[test]
    fn the_fence_env_drops_the_owners_agents_and_sets_tmpdir() {
        let mut spec = ExecSpec { v: 1, env: None, degrade: None, cgroup: None, wait_cgroup: None, fence: None, unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
        fence_env(&mut spec, Path::new("/home/k2/.k2/agents/a/tmp"));
        assert!(spec.unset.iter().any(|k| k == "SSH_AUTH_SOCK"));
        assert_eq!(spec.set["TMPDIR"], "/home/k2/.k2/agents/a/tmp");
        assert!(!spec.unset.iter().any(|k| k == "PATH" || k == "K2_HOOK_TOKEN" || k == "K2_HOOK_SOCK"), "the passport and socket stay");
    }

    #[test]
    fn the_spec_round_trips() {
        let spec = ExecSpec { v: 1, env: None, degrade: None, cgroup: Some("/sys/fs/cgroup/x/agents/a-1".into()), wait_cgroup: None, fence: None, unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
        let j = serde_json::to_string(&spec).unwrap();
        assert_eq!(serde_json::from_str::<ExecSpec>(&j).unwrap(), spec);
        assert!(!j.contains("fence") && !j.contains("unset"), "no fence keys when off: {j}");
    }
}

#[cfg(all(test, unix))]
#[path = "agent_fence_launcher_tests.rs"]
mod launcher_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "agent_fence_device_tests.rs"]
mod device_tests;

#[cfg(all(test, target_os = "linux"))]
#[path = "agent_fence_terminal_tests.rs"]
mod terminal_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_claude_tests.rs"]
mod claude_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_run_tests.rs"]
mod run_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_sudo_tests.rs"]
mod sudo_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_env_tests.rs"]
mod env_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_given_tests.rs"]
mod given_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_codex_tests.rs"]
mod codex_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_cli_tests.rs"]
mod cli_tests;

#[cfg(all(test, unix))]
#[path = "agent_fence_program_tests.rs"]
mod program_tests;

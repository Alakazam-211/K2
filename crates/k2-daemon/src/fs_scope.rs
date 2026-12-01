//! Where a Member's files reach (0.46.20): the one gate every `/cli/fs/*`
//! and `/cli/git/*` request from a Member or Voice & Chat login passes
//! before its arm runs.
//!
//! **Who it holds.** A live Connect login whose role is below Admin. The
//! owner token, Owner and Admin logins, agent passports (the folder fence
//! governs them), App passes and every other credential pass through
//! untouched: their arms decide, exactly as before.
//!
//! **What it allows.** Every path the request names (query and JSON body:
//! `path`, `paths`, `sources`, `destination`, `dir`, `root`, `old_path`
//! plus `new_name`, a download token's `path`, and where a duplicate, a
//! zip or an extracted folder lands) must, once links and `..` are
//! resolved, sit inside a registered workspace folder (`projects.path`).
//! K2's own folder and the credential folders stay refused even inside
//! one ([`k2_core::agent_fence::resolved_refusal`], the same list the
//! agent fence uses). A git route's repository folder is required, and
//! the root of the repository git finds from it must be in reach too (a
//! workspace inside a bigger repository is refused). A path that doesn't
//! exist yet is checked at its
//! deepest existing folder; a dangling link, or a `..` past what exists,
//! is refused. A folder a copy, move or duplicate would follow links in
//! is walked: a link inside it that leads out is refused too.
//!
//! **Fail closed.** A `/cli/fs/*` route the gate has no rule for is
//! refused for these logins. `open-external`, `open-finder` (they start a
//! program on the server) and `clipboard-paths` (the server's clipboard)
//! need an Admin login.
//!
//! **The refusal** is a 403 `fs_outside_workspace` or `fs_needs_admin`
//! with a message and a hint, and one `fs_refused` line in the auth audit
//! log (route, login, role, category; never a path or a name), at most one
//! per login and route a minute, with a count of the ones held back.
//!
//! **Bodies.** A POST route's body is read here once, checked, and handed
//! to the arm: `routes::http::read_post_body*` returns it from this
//! request's stash ([`take_body`]) instead of reading the socket again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::connect_users::Role;

use crate::cli_response::CliResponse;

/// The routes this gate covers: the files routes and the Changes (git)
/// routes.
pub const PREFIX: &str = "/cli/fs/";
pub const GIT_PREFIX: &str = "/cli/git/";

/// Is `path` a route this gate covers?
pub fn covers(path: &str) -> bool {
    path.starts_with(PREFIX) || path.starts_with(GIT_PREFIX) || rule(path).is_some()
}

/// Routes outside `/cli/fs/` and `/cli/git/` the gate also holds (each has
/// a rule in [`rule`]; a test pins the two together): adding a folder as a
/// workspace (a Member may only name one already registered), opening a
/// workspace in a program on the server, and the routes that read, write
/// or run in a folder the caller names.
pub const OTHER_ROUTES: &[&str] = &[
    "/cli/agents/archive-orphans",
    "/cli/agents/disable-workspace-claude-md",
    "/cli/agents/launch",
    "/cli/agents/regenerate-workspace-skill",
    "/cli/agents/run-workspace-ingest",
    "/cli/canonical/detect-state",
    "/cli/chat/archive",
    "/cli/chat/continue-seed",
    "/cli/chat/detect-active",
    "/cli/chat/discover-ide",
    "/cli/chat/list",
    "/cli/chat/migrate-ide",
    "/cli/chat/release-names",
    "/cli/chat/rename",
    "/cli/chat/restore",
    "/cli/chat/session-exists",
    "/cli/chat/session-path",
    "/cli/chat/storage-paths",
    "/cli/clone/bundle",
    "/cli/clone/unpack",
    "/cli/db/migrate",
    "/cli/inbox",
    "/cli/inbox/archive",
    "/cli/inbox/count",
    "/cli/inbox/delete",
    "/cli/inbox/deliver",
    "/cli/inbox/deliver-bundle",
    "/cli/inbox/folders",
    "/cli/inbox/list",
    "/cli/inbox/migrate",
    "/cli/inbox/move",
    "/cli/inbox/read",
    "/cli/inbox/respond",
    "/cli/inbox/search",
    "/cli/onboarding/adopt",
    "/cli/onboarding/agents-md-generate-enabled",
    "/cli/onboarding/harness-fanout-enabled",
    "/cli/onboarding/set-agents-md-generate-enabled",
    "/cli/onboarding/set-harness-fanout-enabled",
    "/cli/project-config/get",
    "/cli/project-config/has-run-command",
    "/cli/project-config/run-command",
    "/cli/projects/add-from-path",
    "/cli/projects/add-without-git",
    "/cli/projects/create",
    "/cli/projects/delete",
    "/cli/projects/get-icon",
    "/cli/projects/init-git-and-open",
    "/cli/projects/open-in-editor",
    "/cli/projects/open-in-finder",
    "/cli/projects/open-in-terminal",
    "/cli/publish/run",
    "/cli/review-checklist/init",
    "/cli/review-checklist/read",
    "/cli/review-checklist/toggle",
    "/cli/review-checklist/write",
    "/cli/sessions/v2/refresh",
    "/cli/sessions/v2/spawn",
    "/cli/skills/create",
    "/cli/skills/remove",
    "/cli/skills/write-opt-in",
    "/cli/terminal/create",
    "/cli/terminal/spawn",
    "/cli/terminal/spawn-background",
    "/cli/vault/doctor",
    "/cli/wiki/chat",
    "/cli/wiki/chat/off",
    "/cli/wiki/chat/on",
    "/cli/wiki/index",
    "/cli/wiki/location",
    "/cli/wiki/note",
    "/cli/wiki/seed",
    "/cli/wiki/serve",
    "/cli/wiki/serve/off",
    "/cli/wiki/serve/on",
    "/cli/wiki/serve/status",
    "/cli/wiki/status",
    "/cli/workspace/create",
    "/cli/workspace/open",
    "/cli/workspace/remove",
    "/cli/workspaces/create",
];

/// Most entries a copy, move or duplicate source is walked for links
/// before the gate gives up and refuses (a Member asks an Admin).
pub const TREE_WALK_MAX: usize = 250_000;

// ── who the gate holds ────────────────────────────────────────────────

/// A login the gate holds to workspaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scoped {
    pub username: String,
    pub role: Role,
}

/// The request's login when it is a Member or Voice & Chat login; `None`
/// for anything else (no token, the owner token, an Admin or Owner login,
/// a passport, a pass, a dead token).
pub fn scoped_login(query: &str, owner_token: &str) -> Option<Scoped> {
    let tok = crate::routes::http::extract_token(query)?;
    if tok.is_empty() || crate::routes::http::ct_eq_token(tok, owner_token) {
        return None;
    }
    let (username, role) = k2_core::connect_users::validate_session_role(tok)?;
    (role < Role::Admin).then_some(Scoped { username, role })
}

// ── what each route names ─────────────────────────────────────────────

/// One field a route reads a path from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// A path (a string; in a body, also each string of an array).
    Path(&'static str),
    /// A path whose folder a copy follows links in (walked for links).
    Tree(&'static str),
    /// Where an output lands next to this path: its folder, lexically and
    /// as resolved (a duplicate, a zip, an extracted folder).
    FolderOf(&'static str),
    /// `<dir field>/<name field>` (an upload's or a new file's name).
    Joined(&'static str, &'static str),
    /// `<folder of path field>/<name field>` (a rename's new path).
    Sibling(&'static str, &'static str),
    /// A git repository's folder (required): it, and the root of the repo
    /// git finds from it (which may sit above it), must be in reach.
    Repo(&'static str),
    /// A folder that must already be a registered workspace (resolved):
    /// adding a new one is an Admin's or the owner's.
    Registered(&'static str),
    /// A folder relative to the route's workspace (no `..`), or an
    /// absolute one that must be inside a workspace.
    WsRel(&'static str),
    /// A field a Member may not send at all (a command line to run).
    Absent(&'static str),
}

/// What a route needs from a scoped login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// No path from the caller reaches the disk: a job id, a registered
    /// workspace the handler resolves itself, or a guest-only door (a login
    /// gets the handler's usage 400).
    Open,
    /// Starts a program or reads the server's own clipboard: Admin login.
    NeedsAdmin,
    /// Every listed field must name a path inside a workspace.
    Names(&'static [Want]),
    /// Refused for a Member or Voice & Chat login, with this category.
    Refuse(Category),
}

/// The rule for a `/cli/fs/*` route; `None`: not reviewed (refused).
pub fn rule(path: &str) -> Option<Rule> {
    use Want::*;
    Some(match path {
        // Reads by absolute path.
        "/cli/fs/read-dir" | "/cli/fs/read-file" | "/cli/fs/read-binary" | "/cli/fs/read-range"
        | "/cli/fs/stat" | "/cli/fs/zip-list" => Rule::Names(&[Path("path")]),
        "/cli/fs/search-tree" => Rule::Names(&[Path("root")]),
        // The web client's Download: a token for a file at its absolute path.
        "/cli/fs/download/token" => Rule::Names(&[Path("path")]),
        // Writes.
        "/cli/fs/write-file" | "/cli/fs/create" => Rule::Names(&[Path("path")]),
        "/cli/fs/untitled-name" => Rule::Names(&[Path("dir")]),
        "/cli/fs/create-untitled" => Rule::Names(&[Path("dir"), Joined("dir", "prefer")]),
        "/cli/fs/upload-binary" | "/cli/fs/upload-chunk" => Rule::Names(&[Path("dir"), Joined("dir", "filename")]),
        "/cli/fs/copy" | "/cli/fs/move" => Rule::Names(&[Tree("sources"), Path("destination")]),
        "/cli/fs/duplicate" => Rule::Names(&[Tree("path"), FolderOf("path")]),
        "/cli/fs/rename" => Rule::Names(&[Path("old_path"), Sibling("old_path", "new_name")]),
        "/cli/fs/delete" => Rule::Names(&[Path("paths")]),
        "/cli/fs/compress" | "/cli/fs/extract" => Rule::Names(&[Path("path"), FolderOf("path")]),
        // A job id only.
        "/cli/fs/compress-cancel" | "/cli/fs/compress-status" | "/cli/fs/extract-cancel"
        | "/cli/fs/extract-status" => Rule::Open,
        // The host's home and separator; no input.
        "/cli/fs/info" => Rule::Open,
        // `workspace=` resolves to a registered workspace in the handler,
        // and links answer only inside it.
        "/cli/fs/events" | "/cli/fs/resolve-links" => Rule::Open,
        // An App guest's doors: a login gets the handler's usage 400.
        "/cli/fs/download" | "/cli/fs/downloads" | "/cli/fs/upload/abort" | "/cli/fs/upload/complete"
        | "/cli/fs/upload/create" | "/cli/fs/upload/status" | "/cli/fs/upload/token" => Rule::Open,
        "/cli/fs/open-external" | "/cli/fs/open-finder" | "/cli/fs/clipboard-paths" => Rule::NeedsAdmin,
        "/cli/projects/open-in-editor" | "/cli/projects/open-in-finder" | "/cli/projects/open-in-terminal" => Rule::NeedsAdmin,
        "/cli/projects/create" | "/cli/projects/add-from-path" | "/cli/projects/add-without-git"
        | "/cli/projects/init-git-and-open" | "/cli/workspace/create" | "/cli/workspace/open" => {
            Rule::Names(&[Registered("path")])
        }
        // Changes (git): the repository folder, by `path` …
        "/cli/git/info" | "/cli/git/branches" | "/cli/git/worktrees" | "/cli/git/changes"
        | "/cli/git/diff-summary" | "/cli/git/merge-status" | "/cli/git/snapshot" | "/cli/git/diff-between"
        | "/cli/git/diff-file" | "/cli/git/file-at-ref" | "/cli/git/notes" | "/cli/git/init"
        | "/cli/git/stage" | "/cli/git/unstage" | "/cli/git/discard" | "/cli/git/stage-all"
        | "/cli/git/commit" | "/cli/git/merge-branch" | "/cli/git/abort-merge" | "/cli/git/resolve"
        | "/cli/git/delete-branch" | "/cli/git/open-changes" | "/cli/git/notes/add"
        | "/cli/git/notes/send" => Rule::Names(&[Repo("path")]),
        // … or by `projectPath` (the worktree routes).
        "/cli/git/create-worktree" | "/cli/git/prune-worktrees" => Rule::Names(&[Repo("projectPath")]),
        "/cli/git/remove-worktree" | "/cli/git/reopen-worktree" => {
            Rule::Names(&[Repo("projectPath"), Path("worktreePath")])
        }
        // A review note by its id.
        "/cli/git/notes/update" | "/cli/git/notes/resolve" | "/cli/git/notes/delete" => Rule::Open,
        // ── other routes that name a folder (0.46.20 sweep) ──
        // The wiki and the inbox of a folder: `project` / `project_path`.
        "/cli/wiki/index" | "/cli/wiki/note" | "/cli/wiki/serve/status" | "/cli/wiki/status"
        | "/cli/wiki/location" | "/cli/wiki/seed" | "/cli/wiki/serve" | "/cli/wiki/serve/on"
        | "/cli/wiki/serve/off" | "/cli/wiki/chat" | "/cli/wiki/chat/off" | "/cli/wiki/chat/on"
        | "/cli/inbox" | "/cli/inbox/list" | "/cli/inbox/count" | "/cli/inbox/read" | "/cli/inbox/folders"
        | "/cli/inbox/search" | "/cli/inbox/move" | "/cli/inbox/archive" | "/cli/inbox/delete"
        | "/cli/inbox/respond" | "/cli/inbox/migrate" => Rule::Names(&[Path("project"), Path("project_path")]),
        // Delivering files into an inbox: the source files too.
        "/cli/inbox/deliver" | "/cli/inbox/deliver-bundle" => {
            Rule::Names(&[Path("project"), Path("project_path"), Path("path"), Path("paths")])
        }
        // A folder's chat transcripts (read, move, rename).
        "/cli/chat/list" | "/cli/chat/storage-paths" | "/cli/chat/detect-active" | "/cli/chat/discover-ide"
        | "/cli/chat/session-exists" | "/cli/chat/session-path" | "/cli/chat/rename" | "/cli/chat/archive"
        | "/cli/chat/restore" | "/cli/chat/migrate-ide" | "/cli/chat/release-names" => {
            Rule::Names(&[Path("project_path"), Path("project")])
        }
        "/cli/chat/continue-seed" => Rule::Names(&[Path("projectPath"), Path("project_path")]),
        // A folder's settings, review checklist and icon.
        "/cli/project-config/get" | "/cli/project-config/has-run-command" | "/cli/project-config/run-command"
        | "/cli/projects/get-icon" => Rule::Names(&[Path("project"), Path("path")]),
        "/cli/review-checklist/read" | "/cli/review-checklist/write" | "/cli/review-checklist/toggle"
        | "/cli/review-checklist/init" => Rule::Names(&[Path("workspace_path"), Path("workspace")]),
        // A folder's skills, harness files and agent files.
        "/cli/skills/create" | "/cli/skills/remove" | "/cli/skills/write-opt-in"
        | "/cli/onboarding/set-harness-fanout-enabled" | "/cli/onboarding/set-agents-md-generate-enabled"
        | "/cli/onboarding/harness-fanout-enabled" | "/cli/onboarding/agents-md-generate-enabled"
        | "/cli/canonical/detect-state" | "/cli/agents/regenerate-workspace-skill"
        | "/cli/agents/disable-workspace-claude-md" | "/cli/agents/run-workspace-ingest"
        | "/cli/agents/archive-orphans" => Rule::Names(&[Path("project_path")]),
        // A program started in a folder: the folder is a workspace's.
        "/cli/terminal/spawn" | "/cli/terminal/spawn-background" | "/cli/terminal/create" | "/cli/sessions/v2/spawn"
        | "/cli/sessions/v2/refresh" | "/cli/publish/run" => Rule::Names(&[Path("cwd")]),
        // An agent launched with a command line of the caller's: Admin.
        "/cli/agents/launch" => Rule::Names(&[Absent("command")]),
        // Packing a folder reads all of it; unpacking registers a new one.
        "/cli/clone/bundle" => Rule::Names(&[Tree("project_path")]),
        "/cli/clone/unpack" => Rule::Refuse(Category::RegisterWorkspace),
        // Migration files: in the workspace's folder.
        "/cli/db/migrate" => Rule::Names(&[WsRel("dir")]),
        // Adopting a harness file copies it into the workspace and moves
        // the original to the Trash: the file is the workspace's.
        "/cli/onboarding/adopt" => Rule::Names(&[Path("source")]),
        // Watching a worktree folder, removing a workspace, and the vault's
        // check of the server's credential files: an Admin's or the owner's.
        "/cli/workspaces/create" | "/cli/workspace/remove" | "/cli/projects/delete" | "/cli/vault/doctor" => {
            Rule::Refuse(Category::AdminOnly)
        }
        _ => return None,
    })
}

/// The cap the route's own arm reads its body with (so the gate reads it
/// the same way): `None` = uncapped.
fn body_cap(path: &str) -> Option<usize> {
    match path {
        "/cli/fs/upload-chunk" => Some(k2_core::fs_guest_upload::MAX_UPLOAD_CHUNK_BODY),
        "/cli/fs/download/token" => Some(TRANSFER_BODY_MAX),
        _ => None,
    }
}

/// `transfer_routes`' body cap (the dispatcher arm's `TRANSFER_BODY_MAX`).
const TRANSFER_BODY_MAX: usize = 64 * 1024;

// ── why a path is refused ─────────────────────────────────────────────

/// Why the gate refused (the audit line's category; never a path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    K2Home,
    Credentials,
    OutsideWorkspace,
    OpenExternal,
    NeedsAdmin,
    UnreviewedRoute,
    RegisterWorkspace,
    /// A body the gate couldn't read whole.
    UnreadableBody,
    /// A file with more than one name (a hard link).
    HardLink,
    /// A workspace's own `.k2/` folder, or a write into its `.git/`.
    WorkspaceConfig,
    /// A command line of the caller's to run.
    RunCommand,
    /// A route that changes or reads other people's workspaces or the
    /// server's own setup.
    AdminOnly,
}

impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Category::K2Home => "k2_home",
            Category::Credentials => "credentials",
            Category::OutsideWorkspace => "outside_workspace",
            Category::OpenExternal => "open_external",
            Category::NeedsAdmin => "needs_admin",
            Category::UnreviewedRoute => "unreviewed_route",
            Category::RegisterWorkspace => "register_workspace",
            Category::UnreadableBody => "unreadable_body",
            Category::HardLink => "hard_link",
            Category::WorkspaceConfig => "workspace_config",
            Category::RunCommand => "run_command",
            Category::AdminOnly => "admin_only",
        }
    }

    fn code(self) -> &'static str {
        match self {
            Category::OpenExternal
            | Category::NeedsAdmin
            | Category::RegisterWorkspace
            | Category::WorkspaceConfig
            | Category::RunCommand
            | Category::AdminOnly => {
                "fs_needs_admin"
            }
            Category::UnreadableBody => "fs_refused",
            _ => "fs_outside_workspace",
        }
    }
}

/// The 403 for a refused request.
pub fn refusal(category: Category) -> CliResponse {
    let product_name = k2_core::brand::PRODUCT_NAME;
    let (message, hint) = match category {
        Category::OpenExternal => (
            format!("Opening a file or link in a program on this server needs an Admin login on {product_name}."),
            "Ask an Admin or the owner to open it. It can't be requested.".to_string(),
        ),
        Category::NeedsAdmin => (
            format!("Reading this server's clipboard needs an Admin login on {product_name}."),
            "Ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::UnreviewedRoute => (
            "This file route isn't open to Member logins yet.".to_string(),
            "Ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::UnreadableBody => (
            "The request body couldn't be read as one JSON object (or form), so it can't be checked.".to_string(),
            "Send a plain JSON object. It can't be requested.".to_string(),
        ),
        Category::HardLink => (
            "This file has more than one name (a hard link), so your login can't open or change it.".to_string(),
            "Copy it into the workspace first. It can't be requested.".to_string(),
        ),
        Category::WorkspaceConfig => (
            format!("A workspace's own {product_name} folder and its git settings need an Admin or Owner login."),
            "Ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::AdminOnly => (
            format!("This needs an Admin or Owner login on {product_name}."),
            "Ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::RunCommand => (
            format!("Running a command line of your own on {product_name} needs an Admin or Owner login."),
            "Launch the agent with its own command, or ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::RegisterWorkspace => (
            format!("Adding a folder as a workspace needs an Admin or Owner login on {product_name}."),
            "Hire an agent instead (its folder is made in the hire root), or ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::K2Home => (
            format!("Your login can open and change files only inside a workspace, never {product_name}'s own folder."),
            "Ask an Admin or the owner. It can't be requested.".to_string(),
        ),
        Category::Credentials => (
            "Your login can open and change files only inside a workspace, never a credential folder.".to_string(),
            "Secrets go through the vault. It can't be requested.".to_string(),
        ),
        Category::OutsideWorkspace => (
            "Your login can open and change files only inside a workspace on this server, and this path is outside every workspace.".to_string(),
            "Ask an Admin or the owner to move what you need into a workspace. It can't be requested.".to_string(),
        ),
    };
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({
            "ok": false,
            "error": category.code(),
            "code": category.code(),
            "category": category.as_str(),
            "message": message,
            "hint": hint,
        })
        .to_string(),
    }
}

// ── where a path really is ────────────────────────────────────────────

/// `raw` made absolute (against the daemon's working folder, as the OS
/// would) and resolved: links and `..` followed in the part that exists,
/// the rest appended by name. `None` when it can't be resolved safely: a
/// dangling or looping link, or a `..` past what exists.
pub fn resolve(raw: &str) -> Option<PathBuf> {
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let p = Path::new(raw);
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().ok()?.join(p) };
    let mut existing: &Path = &abs;
    let mut rest = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        // `file_name` is `None` for a path ending in `..`: refused.
        let name = existing.file_name()?;
        rest.push(name.to_os_string());
        existing = existing.parent()?;
    }
    let mut real = dunce::canonicalize(existing).ok()?;
    for name in rest.into_iter().rev() {
        real.push(name);
    }
    Some(real)
}

/// What a scoped login may reach: the registered workspace folders, minus
/// K2's own folder and the credential folders.
pub struct Reach {
    home: PathBuf,
    k2_home: PathBuf,
    /// Every other name K2's home has had under the user home.
    old_homes: Vec<PathBuf>,
    roots: Vec<PathBuf>,
    /// The request changes files: a workspace's `.git/` is refused too.
    write: bool,
}

impl Reach {
    /// Read now: the registered workspaces (a store that can't be read
    /// leaves none, so everything is refused). A workspace folder that
    /// holds the user home or K2's own folder (`/`, `~`) gives a Member no
    /// reach at all: it would cover the whole home.
    pub fn now() -> Reach {
        let roots = k2_core::projects_ops::projects_list()
            .unwrap_or_default()
            .iter()
            .filter(|p| !p.path.trim().is_empty())
            .filter_map(|p| dunce::canonicalize(Path::new(&p.path)).ok())
            .collect();
        let mut reach = Reach::with_roots(roots);
        let wide: Vec<PathBuf> = [reach.home.clone(), reach.k2_home.clone()]
            .into_iter()
            .flat_map(|p| [dunce::canonicalize(&p).unwrap_or_else(|_| p.clone()), p])
            .collect();
        reach.roots.retain(|root| !wide.iter().any(|w| w.starts_with(root)));
        reach
    }

    /// [`Reach::now`] with the workspace folders given (tests).
    pub fn with_roots(roots: Vec<PathBuf>) -> Reach {
        let home = k2_core::paths::home_dir().unwrap_or_else(|| PathBuf::from("/nonexistent-k2-home"));
        let k2_home = k2_core::paths::k2_home();
        // K2's home in this user home (`paths::k2_home_in`), and every name
        // it has had or will have there: the same names as a workspace's
        // own folder (`paths::WORKSPACE_DOT_DIR_NAMES`).
        let old_homes = std::iter::once(k2_core::paths::k2_home_in(&home))
            .chain(k2_core::paths::WORKSPACE_DOT_DIR_NAMES.iter().map(|n| home.join(n)))
            .collect();
        Reach { home, k2_home, old_homes, roots, write: false }
    }

    /// Why `real` (already resolved) is out of reach; `None`: in reach.
    pub fn refusal_for(&self, real: &Path) -> Option<Category> {
        let fence = k2_core::agent_fence::AgentReach {
            home: &self.home,
            k2_home: &self.k2_home,
            workspace: real,
            tmp_dir: None,
            fenced: false,
        };
        let k2_spots: Vec<PathBuf> = std::iter::once(self.k2_home.clone())
            .chain(self.old_homes.iter().cloned())
            .flat_map(|p| [dunce::canonicalize(&p).unwrap_or_else(|_| p.clone()), p])
            .collect();
        let in_k2 = |r: &Path| k2_spots.iter().any(|k| r.starts_with(k) || k.starts_with(r));
        if in_k2(real) {
            return Some(Category::K2Home);
        }
        if k2_core::agent_fence::resolved_refusal(&fence, real, real).is_some() {
            return Some(Category::Credentials);
        }
        let Some(root) = self.roots.iter().find(|root| real.starts_with(root)) else {
            return Some(Category::OutsideWorkspace);
        };
        // A workspace's own K2 folder (agent role, heartbeats, skills: what
        // its agent reads) is an Admin's or the owner's, under any of its
        // names; and with `write`, so is its `.git/` (settings git runs).
        let rel = real.strip_prefix(root).unwrap_or(real);
        for part in rel.components() {
            let name = part.as_os_str().to_string_lossy();
            if k2_core::paths::is_workspace_dot_dir(&name) {
                return Some(Category::WorkspaceConfig);
            }
            if self.write && name.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git") {
                return Some(Category::WorkspaceConfig);
            }
        }
        // A file with a second name may be a protected file under another
        // name (the agent fence refuses these too).
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if std::fs::symlink_metadata(real).is_ok_and(|m| m.is_file() && m.nlink() > 1) {
                return Some(Category::HardLink);
            }
        }
        None
    }

    /// The same reach for a request that changes files (see `write`).
    pub fn writing(mut self, write: bool) -> Reach {
        self.write = write;
        self
    }

    /// Resolve `raw` and check it.
    pub fn check(&self, raw: &str) -> Result<PathBuf, Category> {
        let real = resolve(raw).ok_or(Category::OutsideWorkspace)?;
        match self.refusal_for(&real) {
            Some(c) => Err(c),
            None => Ok(real),
        }
    }

    /// A folder a copy follows links in: every link under it (and under a
    /// folder a link leads to) must resolve in reach. Never follows a link
    /// it hasn't checked; a link loop is walked once.
    pub fn check_tree(&self, real: &Path) -> Result<(), Category> {
        if !real.is_dir() {
            return Ok(());
        }
        let mut seen = std::collections::HashSet::new();
        let mut stack = vec![real.to_path_buf()];
        let mut walked = 0usize;
        while let Some(dir) = stack.pop() {
            if !seen.insert(dir.clone()) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                walked += 1;
                if walked > TREE_WALK_MAX {
                    return Err(Category::OutsideWorkspace);
                }
                let Ok(ft) = entry.file_type() else { continue };
                let child = entry.path();
                if ft.is_symlink() {
                    // A dangling link copies nothing (the copy fails on it).
                    let Ok(target) = dunce::canonicalize(&child) else { continue };
                    if let Some(c) = self.refusal_for(&target) {
                        return Err(c);
                    }
                    if target.is_dir() {
                        stack.push(target);
                    }
                } else if ft.is_dir() {
                    stack.push(child);
                }
            }
        }
        Ok(())
    }
}

/// The strings a field names: a string, or each string of an array.
fn strings(v: Option<&serde_json::Value>) -> Vec<String> {
    // A number or a true/false is read as text too: the catch-all routes
    // turn them into strings (`merge_json_object_params`), so `{"cwd":123}`
    // reaches them as the relative path "123".
    fn scalar(x: &serde_json::Value) -> Option<String> {
        match x {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            serde_json::Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }
    match v {
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(scalar).collect(),
        Some(x) => scalar(x).into_iter().collect(),
        None => Vec::new(),
    }
}

/// Every value of `field` in the query and the body.
fn values(field: &str, query: &HashMap<String, String>, body: Option<&serde_json::Value>) -> Vec<String> {
    let mut out: Vec<String> = query.get(field).cloned().into_iter().collect();
    out.extend(strings(body.and_then(|b| b.get(field))));
    // A field some routes take as a JSON array in a string (`paths`): its
    // elements are what it names (a string that isn't such a list stays
    // one path).
    let mut listed = Vec::new();
    for v in out {
        match serde_json::from_str::<Vec<String>>(&v) {
            Ok(list) if v.trim_start().starts_with('[') => listed.extend(list),
            _ => listed.push(v),
        }
    }
    listed
}

/// Check every path `wants` names in the query and the body. A field that
/// isn't there names nothing (the handler refuses a missing field).
pub fn check_wants(
    reach: &Reach,
    wants: &[Want],
    query: &HashMap<String, String>,
    body: Option<&serde_json::Value>,
) -> Result<(), Category> {
    for want in wants {
        match *want {
            Want::Path(f) => {
                for raw in values(f, query, body) {
                    reach.check(&raw)?;
                }
            }
            Want::Tree(f) => {
                for raw in values(f, query, body) {
                    let real = reach.check(&raw)?;
                    reach.check_tree(&real)?;
                }
            }
            Want::FolderOf(f) => {
                for raw in values(f, query, body) {
                    let lexical = Path::new(&raw).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                    reach.check(&lexical)?;
                    let real = resolve(&raw).ok_or(Category::OutsideWorkspace)?;
                    let folder = real.parent().ok_or(Category::OutsideWorkspace)?;
                    if let Some(c) = reach.refusal_for(folder) {
                        return Err(c);
                    }
                }
            }
            Want::Joined(dir, name) => {
                for d in values(dir, query, body) {
                    for n in values(name, query, body) {
                        reach.check(&Path::new(&d).join(&n).to_string_lossy())?;
                    }
                }
            }
            Want::Repo(f) => {
                let named = values(f, query, body);
                // Required: an empty folder would make git look from the
                // daemon's own working folder.
                if named.is_empty() || named.iter().any(|v| v.trim().is_empty()) {
                    return Err(Category::OutsideWorkspace);
                }
                for raw in named {
                    reach.check(&raw)?;
                    if let Some((_, root)) = k2_core::git_changes::repo_key_and_root(&raw) {
                        let root = dunce::canonicalize(&root).map_err(|_| Category::OutsideWorkspace)?;
                        if let Some(c) = reach.refusal_for(&root) {
                            return Err(c);
                        }
                    }
                }
            }
            Want::WsRel(f) => {
                for raw in values(f, query, body) {
                    let p = Path::new(&raw);
                    if p.is_absolute() {
                        reach.check(&raw)?;
                    } else if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                        return Err(Category::OutsideWorkspace);
                    }
                }
            }
            Want::Absent(f) => {
                if values(f, query, body).iter().any(|v| !v.trim().is_empty()) {
                    return Err(Category::RunCommand);
                }
            }
            Want::Registered(f) => {
                let named = values(f, query, body);
                if named.iter().all(|v| v.trim().is_empty()) || named.iter().any(|v| v.trim().is_empty()) {
                    return Err(Category::RegisterWorkspace);
                }
                for raw in named {
                    let real = resolve(&raw).ok_or(Category::RegisterWorkspace)?;
                    if !reach.roots.contains(&real) {
                        return Err(Category::RegisterWorkspace);
                    }
                }
            }
            Want::Sibling(path, name) => {
                for p in values(path, query, body) {
                    let folder = Path::new(&p).parent().map(Path::to_path_buf).unwrap_or_default();
                    for n in values(name, query, body) {
                        reach.check(&folder.join(&n).to_string_lossy())?;
                    }
                }
            }
        }
    }
    Ok(())
}

// ── a route's project folder ──────────────────────────────────────────

/// The login a route's params carry (`token`, from the request's
/// effective auth query), when it is a Member or Voice & Chat login.
pub fn scoped_login_in(params: &HashMap<String, String>) -> Option<Scoped> {
    let tok = params.get("token").map(String::as_str).filter(|t| !t.is_empty())?;
    let (username, role) = k2_core::connect_users::validate_session_role(tok)?;
    (role < Role::Admin).then_some(Scoped { username, role })
}

/// For a Member or Voice & Chat login, a route's project folder (`project`,
/// `project_path`, `workspace_path`: whatever the route reads as the
/// folder it works in) must be inside a registered workspace, links and
/// `..` resolved; K2's own folder and the credential folders never. The
/// owner token, Admin and Owner logins and passports: `Ok` as before.
/// The refusal is the files gate's 403 and its audit line.
pub fn project_param_check(params: &HashMap<String, String>, folder: &str) -> Result<(), CliResponse> {
    let Some(who) = scoped_login_in(params) else { return Ok(()) };
    match Reach::now().check(folder) {
        Ok(_) => Ok(()),
        Err(c) => {
            audit(&who, PROJECT_ROUTE_LABEL, c);
            Err(refusal(c))
        }
    }
}

/// The audit line's route for a refused project folder (the shared
/// resolver doesn't know which route called it).
pub const PROJECT_ROUTE_LABEL: &str = "project-folder";

// ── the audit line ────────────────────────────────────────────────────

/// One audit line per login and route per this long.
pub const AUDIT_WINDOW: Duration = Duration::from_secs(60);
/// Most (login, route) pairs the limiter remembers.
const AUDIT_KEYS_MAX: usize = 4096;

#[derive(Debug, Default)]
pub(crate) struct Limiter {
    slots: HashMap<(String, String), (Instant, u64)>,
}

impl Limiter {
    /// `Some(held back since the last line)` when a line is due now.
    pub(crate) fn note(&mut self, user: &str, route: &str, now: Instant) -> Option<u64> {
        let key = (user.to_string(), route.to_string());
        if let Some((last, held)) = self.slots.get_mut(&key) {
            if now.duration_since(*last) < AUDIT_WINDOW {
                *held += 1;
                return None;
            }
            let n = *held;
            *last = now;
            *held = 0;
            return Some(n);
        }
        if self.slots.len() >= AUDIT_KEYS_MAX {
            self.slots.retain(|_, (last, _)| now.duration_since(*last) < AUDIT_WINDOW);
            if self.slots.len() >= AUDIT_KEYS_MAX {
                // Every slot is live: count it against the oldest instead
                // of growing (a flood can't widen the map).
                return None;
            }
        }
        self.slots.insert(key, (now, 0));
        Some(0)
    }
}

fn limiter() -> &'static Mutex<Limiter> {
    static L: OnceLock<Mutex<Limiter>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Limiter::default()))
}

/// Write the `fs_refused` line (rate-limited). Never a path or a name.
pub fn audit(who: &Scoped, route: &str, category: Category) {
    let due = limiter().lock().unwrap_or_else(|e| e.into_inner()).note(&who.username, route, Instant::now());
    let Some(held_back) = due else { return };
    let ev = k2_core::auth_audit::AuditEvent::new("fs_refused", &who.username, category.as_str(), "-", "-", "api");
    let detail = serde_json::json!({
        "route": route,
        "login": k2_core::auth_audit::clean_user(&who.username),
        "role": who.role.as_wire(),
        "category": category.as_str(),
        "heldBack": held_back,
    });
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[fs_scope] WARN could not write the fs_refused audit line: {e}");
    }
}

// ── the request's body, read once ─────────────────────────────────────

tokio::task_local! {
    static STASH: RefCell<Option<Vec<u8>>>;
}

/// Run one connection with its body stash (the dispatcher's loop).
pub async fn scope<F: std::future::Future>(f: F) -> F::Output {
    STASH.scope(RefCell::new(None), f).await
}

/// Forget any stashed body (the top of every request).
pub fn reset() {
    let _ = STASH.try_with(|s| s.borrow_mut().take());
}

/// The body this gate already read for the current request, once.
pub(crate) fn take_body() -> Option<Vec<u8>> {
    STASH.try_with(|s| s.borrow_mut().take()).ok().flatten()
}

fn stash(body: Vec<u8>) {
    let _ = STASH.try_with(|s| *s.borrow_mut() = Some(body));
}

/// Does this request change files? Every POST the gate checks, except the
/// ones that only read (a search, a name suggestion, a download token).
pub fn is_write(path: &str, is_post: bool) -> bool {
    is_post && !matches!(path, "/cli/fs/search-tree" | "/cli/fs/untitled-name" | "/cli/fs/download/token")
}

/// The fields a checked POST body names, read the way the routes read it:
/// a JSON object (`{…}`), or form fields (`a=b&c=d`, which the catch-all
/// routes also take). `Ok(None)`: an empty body. A body the gate can't
/// read whole (not UTF-8, not an object, too deeply nested for the
/// parser, cut short) is refused: a route's own parser may read fields
/// from it that the gate never saw.
pub fn body_fields(raw: &[u8]) -> Result<Option<serde_json::Value>, Category> {
    let Ok(text) = std::str::from_utf8(raw) else { return Err(Category::UnreadableBody) };
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.starts_with('{') {
        return match serde_json::from_str::<serde_json::Value>(t) {
            Ok(v @ serde_json::Value::Object(_)) => Ok(Some(v)),
            _ => Err(Category::UnreadableBody),
        };
    }
    if t.starts_with('[') {
        return Err(Category::UnreadableBody);
    }
    let form = crate::routes::http::parse_form_body(raw);
    let obj: serde_json::Map<String, serde_json::Value> =
        form.into_iter().map(|(k, v)| (k, serde_json::Value::String(v))).collect();
    Ok(Some(serde_json::Value::Object(obj)))
}

// ── the dispatcher's one call ─────────────────────────────────────────

/// What the gate decided before any socket work.
#[derive(Debug, PartialEq, Eq)]
pub enum Head {
    /// Not ours to hold: the route's own gates decide.
    Pass,
    /// Refused without looking at paths.
    Refuse(Category),
    /// Check these fields (POST: in the body too).
    Check(&'static [Want]),
}

/// The decision from the method-free facts: the route and the login.
pub fn head(path: &str, who: Option<&Scoped>) -> Head {
    if !covers(path) || who.is_none() {
        return Head::Pass;
    }
    match rule(path) {
        Some(Rule::Open) => Head::Pass,
        Some(Rule::NeedsAdmin) if path == "/cli/fs/clipboard-paths" => Head::Refuse(Category::NeedsAdmin),
        Some(Rule::NeedsAdmin) => Head::Refuse(Category::OpenExternal),
        Some(Rule::Names(w)) => Head::Check(w),
        Some(Rule::Refuse(c)) => Head::Refuse(c),
        None => Head::Refuse(Category::UnreviewedRoute),
    }
}

/// The gate, once per request, after the role gate and before the route
/// match. `true`: it answered (the dispatcher closes the connection).
pub(crate) async fn gate_tcp(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    path: &str,
    query: &str,
    owner_token: &str,
    is_post: bool,
) -> bool {
    use tokio::io::AsyncReadExt;
    reset();
    if !covers(path) {
        return false;
    }
    let who = scoped_login(query, owner_token);
    let wants = match head(path, who.as_ref()) {
        Head::Pass => return false,
        Head::Check(w) => w,
        Head::Refuse(c) => {
            if let Some(who) = &who {
                audit(who, path, c);
            }
            let r = refusal(c);
            if is_post {
                let unread = crate::routes::http::BodyTooLarge { declared: None, read: 0, remaining: None };
                crate::routes::http::refuse_body_too_large(stream, &unread, r.status, r.content_type, &r.body).await;
            } else {
                let _ = stream.read(buf).await;
                crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
            }
            return true;
        }
    };
    let Some(who) = who else { return false };
    let body = if is_post {
        let read = match body_cap(path) {
            Some(max) => crate::routes::http::read_post_body_capped(stream, buf, max).await,
            None => Ok(crate::routes::http::read_post_body(stream, buf).await),
        };
        match read {
            Ok(b) => Some(b),
            Err(refused) => {
                let msg = serde_json::json!({ "error": "too_large", "message": "the request body is larger than this route takes" }).to_string();
                crate::routes::http::refuse_body_too_large(stream, &refused, "413 Payload Too Large", "application/json", &msg).await;
                return true;
            }
        }
    } else {
        None
    };
    let write = is_write(path, is_post);
    let params = {
        let mut p = crate::routes::http::parse_params(path, query);
        p.remove("token");
        p
    };
    let parsed = match body.as_deref().map(body_fields) {
        None => Ok(None),
        Some(Ok(v)) => Ok(v),
        Some(Err(c)) => Err(c),
    };
    let verdict = match parsed {
        Err(c) => Err(c),
        Ok(parsed) => tokio::task::spawn_blocking(move || check_wants(&Reach::now().writing(write), wants, &params, parsed.as_ref()))
            .await
            .unwrap_or(Err(Category::OutsideWorkspace)),
    };
    match verdict {
        Ok(()) => {
            if let Some(b) = body {
                stash(b);
            }
            false
        }
        Err(c) => {
            audit(&who, path, c);
            let r = refusal(c);
            if !is_post {
                let _ = stream.read(buf).await;
            }
            crate::routes::http::send_response(stream, r.status, r.content_type, &r.body).await;
            true
        }
    }
}

#[cfg(test)]
#[path = "fs_scope_tests.rs"]
mod tests;

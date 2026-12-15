//! `--from-k2`'s commands (0.47.6): after the move, `k5` and `k2` run K5's
//! CLI, in the server's system unit (its PATH starts with /usr/local/bin)
//! and in the daemon user's login shell (Debian and Ubuntu put
//! ~/.local/bin first).
//!
//! Before 0.47.6 the move swapped only the binaries at ExecStart. K2's
//! provisioning installed /usr/local/bin/k2 as a regular file (the daemon
//! user's); K5's daemon stages its own command, `k5`, which it can't make
//! in the root-owned folder (so ~/.local/bin/k5); and the root helper
//! refreshes only a `k5` that is already there and tends only a `k2` that
//! is a link. So `k2` stayed K2's script for good and there was no `k5` in
//! /usr/local/bin.
//!
//! What the move does now, as root, after the daemon is in place and
//! before the restart (so K5's first boot finds its command current):
//! - /usr/local/bin/k5: this program's own copy of K5's CLI (the release's
//!   version, checked before anything changes), 0755, owned as K2's `k2`
//!   was: the daemon user's in provisioning's layout, so K5's daemon keeps
//!   it current at each boot as K2's did; otherwise root's, and the root
//!   helper keeps it current. Only over nothing, a copy of the CLI, or a
//!   link to the k5 program: anything else there is refused before
//!   anything changes.
//! - /usr/local/bin/k2: a link to `k5` (the brand's `notice` alias, which
//!   the root helper's cli-refresh keeps pointed there). Only over
//!   nothing, a copy of the CLI, or a link to the k5 program; another
//!   program or link named k2 is left as it is, and the move says so.
//! - ~/.local/bin/k2 and ~/.local/bin/k5, when one is a copy of the CLI
//!   (K2's daemon's fallback stage): a link to /usr/local/bin/k5, written
//!   as the daemon user. Nothing else there is touched.
//!
//! Each is saved first (its bytes, owner and mode, or the link's target)
//! and recorded in move.json's `commands`; `--back-to-k2` puts each back,
//! and removes what the move made where there was nothing.
//!
//! /usr/local/bin and every folder above it must be root's alone, as for
//! the move's other root-side places. The daemon user's ~/.local/bin is
//! written only through `runuser`; root only looks at names there
//! (`lstat`, `readlink`) and reads a file's bytes as the daemon user.

use super::{as_user, jstr, root_place, root_replace, sha_hex, write_new, Ctx, Step, User, Writer, CLI, PRODUCT};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The system command folder, relative to `/`.
pub(super) const SYS_BIN_REL: &str = "usr/local/bin";
/// K2's command: an alias of this brand's after the move.
pub(super) const K2_NAME: &str = "k2";
/// The most the move reads of a command file (the CLI is about 1 MB).
pub(super) const MAX_CLI_BYTES: u64 = 16 << 20;

/// What is at a command's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum At {
    Absent,
    /// A copy of the shell CLI (`#!/bin/bash` and its version line): K2's
    /// or K5's.
    Script,
    /// A link, and its target.
    Link(PathBuf),
    /// Anything else (another program, a folder, a FIFO): what it is.
    Other(String),
}

/// What the move does at one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Act {
    /// Write K5's CLI there.
    Write,
    /// Put a link there.
    Link,
    /// Leave it; the reason, said in the plan (empty: nothing to say).
    Keep(String),
    /// Refuse the move (nothing has changed yet).
    Refuse(String),
}

/// The version of a file that is a copy of the shell CLI: `#!/bin/bash` on
/// the first line and its version line in the first 30. `None` for any
/// other file (another program named k2 is never taken for the CLI).
pub(super) fn script_version(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(64 << 10)]);
    let mut lines = text.lines();
    if lines.next() != Some("#!/bin/bash") {
        return None;
    }
    text.lines().take(30).find_map(|l| {
        let v = l.strip_prefix("K2_CLI_VERSION=").or_else(|| l.strip_prefix("K2SO_CLI_VERSION="))?;
        let v = v.trim().trim_matches('"');
        (!v.is_empty()).then(|| v.to_string())
    })
}

/// True when a link's target is the k5 program (by its file name).
pub(super) fn is_program_link(target: &Path) -> bool {
    k2_client::cli_install::is_binary_target(target)
}

/// /usr/local/bin/<this brand's command>.
pub(super) fn cmd_act(at: &At) -> Act {
    match at {
        At::Absent | At::Script => Act::Write,
        At::Link(t) if is_program_link(t) => Act::Write,
        At::Link(t) => Act::Refuse(format!("a link to {} (not the {CLI} command or program)", t.display())),
        At::Other(what) => Act::Refuse(what.clone()),
    }
}

/// /usr/local/bin/k2: a link to this brand's command.
pub(super) fn alias_act(at: &At) -> Act {
    match at {
        At::Absent | At::Script => Act::Link,
        At::Link(t) if t.file_name().is_some_and(|n| n == CLI) => Act::Keep(format!("already runs {CLI}")),
        At::Link(t) if is_program_link(t) => Act::Link,
        At::Link(t) => Act::Keep(format!("a link to {}, left as it is", t.display())),
        At::Other(what) => Act::Keep(format!("{what}, left as it is")),
    }
}

/// ~/.local/bin/k2 and ~/.local/bin/<command>: only a copy of the CLI is
/// replaced (by a link to the system command); anything else stays.
pub(super) fn user_act(at: &At) -> Act {
    match at {
        At::Script => Act::Link,
        _ => Act::Keep(String::new()),
    }
}

/// What was at a path before the move changed it (what goes back).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Was {
    Absent,
    File { bytes: Vec<u8>, uid: u32, gid: u32, mode: u32 },
    Link(PathBuf),
}

/// What the move puts there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Now {
    /// K5's CLI, 0755, owned by uid:gid.
    Script { uid: u32, gid: u32 },
    Link(PathBuf),
}

/// One path the move changes.
#[derive(Debug, Clone)]
pub(super) struct Place {
    pub(super) path: PathBuf,
    pub(super) by: Writer,
    pub(super) was: Was,
    pub(super) now: Now,
}

/// The commands' part of the move.
#[derive(Debug, Clone)]
pub(super) struct Plan {
    /// K5's CLI (this program's own copy), checked at the release's version.
    pub(super) script: Vec<u8>,
    pub(super) places: Vec<Place>,
    /// Paths left as they are, with why.
    pub(super) notes: Vec<String>,
}

/// The CLI this program carries, at `version` (the release's), or the
/// refusal.
pub(super) fn own_script(version: &str) -> Step<Vec<u8>> {
    let Some(packed) = crate::fallthrough::embedded() else {
        return Err(vec![format!("This {CLI} program carries no shell CLI to install as the {CLI} command. Nothing was changed.")]);
    };
    let bytes = packed.unpack().map_err(|e| vec![format!("This program's copy of the {CLI} CLI doesn't unpack: {e}. Nothing was changed.")])?;
    check_script_version(script_version(&bytes).as_deref(), version)?;
    Ok(bytes)
}

/// The CLI the move installs must be the release's version.
pub(super) fn check_script_version(have: Option<&str>, release: &str) -> Step<()> {
    if have == Some(release) {
        return Ok(());
    }
    Err(vec![
        format!("This program carries the {CLI} CLI {}, but the release folder is {PRODUCT} {release}: the commands it installs must be the release's.", have.unwrap_or("<none>")),
        "Run the release folder's own k5-cli-linux-<arch> (copied under /root). Nothing was changed.".to_string(),
    ])
}

fn egid() -> u32 {
    // SAFETY: getegid has no preconditions.
    unsafe { libc::getegid() }
}

/// Root reads a regular file in its own folder (no link, no FIFO wait), at
/// most [`MAX_CLI_BYTES`].
fn read_capped(p: &Path) -> std::io::Result<Vec<u8>> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a regular file"));
    }
    let mut v = Vec::new();
    f.take(MAX_CLI_BYTES).read_to_end(&mut v)?;
    Ok(v)
}

/// What is at `p` and what would go back there. `by`: who reads a file's
/// bytes (root in its own folder; the daemon user in its home).
fn look(ctx: &Ctx, user: &User, by: Writer, p: &Path) -> Result<(At, Option<Was>), String> {
    let m = match std::fs::symlink_metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((At::Absent, Some(Was::Absent))),
        Err(e) => return Err(format!("{}: {e}", p.display())),
        Ok(m) => m,
    };
    if m.file_type().is_symlink() {
        let t = std::fs::read_link(p).map_err(|e| format!("{}: {e}", p.display()))?;
        return Ok((At::Link(t.clone()), Some(Was::Link(t))));
    }
    if !m.is_file() {
        return Ok((At::Other("not a regular file".to_string()), None));
    }
    let bytes = match by {
        Writer::Root => read_capped(p).map_err(|e| format!("{}: {e}", p.display()))?,
        Writer::User => super::read_place(ctx, user, Writer::User, p)?.unwrap_or_default(),
    };
    let at = match script_version(&bytes) {
        Some(_) => At::Script,
        None => At::Other(format!("{} isn't the {CLI} or K2 CLI", p.display())),
    };
    Ok((at, Some(Was::File { bytes, uid: m.uid(), gid: m.gid(), mode: m.mode() & 0o7777 })))
}

/// The plan: every check before the move changes anything. Refuses when
/// /usr/local/bin isn't root's alone, when this program's CLI isn't the
/// release's, or when something other than the CLI holds the command's
/// name there.
pub(super) fn plan(ctx: &Ctx, user: &User, version: &str) -> Step<Plan> {
    let script = own_script(version)?;
    let sys = ctx.at(SYS_BIN_REL);
    let cmd = sys.join(CLI);
    root_place(ctx, &cmd).map_err(|e| {
        vec![
            format!("The command folder {}: {e}.", sys.display()),
            format!("The move puts the {CLI} and k2 commands there. Nothing was changed."),
        ]
    })?;
    let fail = |e: String| vec![format!("{e}. Nothing was changed.")];
    let (cmd_at, cmd_was) = look(ctx, user, Writer::Root, &cmd).map_err(fail)?;
    let mut alias = None;
    if CLI != K2_NAME {
        let p = sys.join(K2_NAME);
        alias = Some((look(ctx, user, Writer::Root, &p).map_err(fail)?, p));
    }
    // The command is owned as K2's was: the daemon user's (provisioning's
    // layout: K5's daemon refreshes it at boot) or root's (the root helper
    // refreshes it).
    let users = |w: &Option<Was>| matches!(w, Some(Was::File { bytes, uid, .. }) if *uid == user.uid && script_version(bytes).is_some());
    let (uid, gid) = if users(&cmd_was) || alias.as_ref().is_some_and(|((_, w), _)| users(w)) { (user.uid, user.gid) } else { (ctx.me, egid()) };
    let mut places = Vec::new();
    let mut notes = Vec::new();
    match (cmd_act(&cmd_at), cmd_was) {
        (Act::Write, Some(was)) => places.push(Place { path: cmd.clone(), by: Writer::Root, was, now: Now::Script { uid, gid } }),
        (Act::Refuse(why), _) | (Act::Keep(why), _) => {
            return Err(vec![
                format!("{} is there and isn't the {CLI} command: {why}.", cmd.display()),
                format!("The move installs {PRODUCT}'s {CLI} command there. Move it away first. Nothing was changed."),
            ])
        }
        _ => return Err(vec![format!("{} can't be saved. Nothing was changed.", cmd.display())]),
    }
    if let Some(((at, was), p)) = alias {
        match (alias_act(&at), was) {
            (Act::Link, Some(was)) => places.push(Place { path: p, by: Writer::Root, was, now: Now::Link(PathBuf::from(CLI)) }),
            (Act::Keep(why), _) => notes.push(format!("{}: {why}", p.display())),
            _ => notes.push(format!("{}: left as it is", p.display())),
        }
    }
    let ub = user.home.join(".local").join("bin");
    if std::fs::symlink_metadata(&ub).is_ok_and(|m| m.is_dir()) {
        let mut names = vec![K2_NAME, CLI];
        names.dedup();
        for name in names {
            let p = ub.join(name);
            let (at, was) = look(ctx, user, Writer::User, &p).map_err(fail)?;
            if let (Act::Link, Some(was)) = (user_act(&at), was) {
                places.push(Place { path: p, by: Writer::User, was, now: Now::Link(cmd.clone()) });
            }
        }
    }
    Ok(Plan { script, places, notes })
}

impl Plan {
    /// The dry run's and the report's lines.
    pub fn lines(&self, user: &User) -> Vec<String> {
        let mut l: Vec<String> = self
            .places
            .iter()
            .map(|p| match &p.now {
                Now::Script { uid, .. } => {
                    let owner = if *uid == user.uid { user.name.clone() } else { "root".to_string() };
                    format!("{}: {PRODUCT}'s {CLI} CLI (owner {owner})", p.path.display())
                }
                Now::Link(t) => format!("{} \u{2192} {}{}", p.path.display(), t.display(), if p.by == Writer::User { format!(" (as {})", user.name) } else { String::new() }),
            })
            .collect();
        l.extend(self.notes.iter().cloned());
        l
    }
}

/// Root puts a link at `dst` in its own folder: made beside it, renamed
/// over it (never through a link; a folder at `dst` fails the rename).
fn root_link(dst: &Path, target: &Path) -> Result<(), String> {
    let (Some(dir), Some(name)) = (dst.parent(), dst.file_name()) else {
        return Err(format!("{}: no folder", dst.display()));
    };
    let tmp = dir.join(format!(".{}.k5-move", name.to_string_lossy()));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp).map_err(|e| format!("link {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dst).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename to {}: {e}", dst.display())
    })
}

/// The daemon user's steps, in order; on a failure the temp is removed.
fn user_steps(ctx: &Ctx, user: &User, tmp: &str, steps: &[(&str, Vec<&str>)]) -> Result<(), String> {
    let _ = as_user(ctx, user, "rm", &["-f", "--", tmp]);
    for (tool, args) in steps {
        let r = as_user(ctx, user, tool, args);
        if !r.ok {
            let _ = as_user(ctx, user, "rm", &["-f", "--", tmp]);
            return Err(format!("{tool} {} as {}: {}", args.join(" "), user.name, r.why()));
        }
    }
    Ok(())
}

/// The daemon user puts a link at `dst` (made beside it, `mv -T` over it).
fn user_link(ctx: &Ctx, user: &User, dst: &Path, target: &Path) -> Result<(), String> {
    let d = dst.to_string_lossy().into_owned();
    let t = target.to_string_lossy().into_owned();
    let tmp = format!("{d}.k5-move");
    user_steps(ctx, user, &tmp, &[("ln", vec!["-s", "--", t.as_str(), tmp.as_str()]), ("mv", vec!["-f", "-T", "--", tmp.as_str(), d.as_str()])])
}

/// Root writes `bytes` at `dst` in its own folder, `mode`, owned uid:gid.
fn root_file(ctx: &Ctx, dst: &Path, bytes: &[u8], mode: u32, uid: u32, gid: u32) -> Result<(), String> {
    root_replace(dst, bytes, mode)?;
    if (uid, gid) != (ctx.me, egid()) {
        std::os::unix::fs::chown(dst, Some(uid), Some(gid)).map_err(|e| format!("chown {}: {e}", dst.display()))?;
    }
    Ok(())
}

/// The daemon user writes `bytes` at `dst` (a root-owned copy in
/// `stage_dir`, which the daemon user reads, then cp, chmod, `mv -T`).
fn user_file(ctx: &Ctx, user: &User, stage_dir: &Path, dst: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let src = stage_dir.join(format!("{name}.cmd-for-user"));
    let _ = std::fs::remove_file(&src);
    write_new(&src, bytes, 0o644).map_err(|e| format!("write {}: {e}", src.display()))?;
    let (s, d) = (src.to_string_lossy().into_owned(), dst.to_string_lossy().into_owned());
    let tmp = format!("{d}.k5-move");
    let m = format!("{:o}", mode & 0o7777);
    let r = user_steps(ctx, user, &tmp, &[("cp", vec!["--", s.as_str(), tmp.as_str()]), ("chmod", vec![m.as_str(), "--", tmp.as_str()]), ("mv", vec!["-f", "-T", "--", tmp.as_str(), d.as_str()])]);
    let _ = std::fs::remove_file(&src);
    r
}

/// The move's step: every place in the plan, in order (the command before
/// the links to it).
pub(super) fn apply(ctx: &Ctx, user: &User, plan: &Plan) -> Result<(), String> {
    for p in &plan.places {
        match (&p.now, p.by) {
            (Now::Script { uid, gid }, Writer::Root) => root_file(ctx, &p.path, &plan.script, 0o755, *uid, *gid)?,
            (Now::Link(t), Writer::Root) => root_link(&p.path, t)?,
            (Now::Link(t), Writer::User) => user_link(ctx, user, &p.path, t)?,
            (Now::Script { .. }, Writer::User) => return Err(format!("{}: the move writes the CLI only in {SYS_BIN_REL}", p.path.display())),
        }
    }
    Ok(())
}

/// Saves what each place held into `sys` (`cmd-<n>`, root only) and
/// returns move.json's `commands` array.
pub(super) fn save(sys: &Path, plan: &Plan) -> Step<String> {
    let mut items = Vec::new();
    for (i, p) in plan.places.iter().enumerate() {
        let by = if p.by == Writer::User { "user" } else { "root" };
        let head = format!("\"path\":{},\"by\":{}", jstr(&p.path.to_string_lossy()), jstr(by));
        let item = match &p.was {
            Was::Absent => format!("{{{head},\"was\":\"absent\"}}"),
            Was::Link(t) => format!("{{{head},\"was\":\"link\",\"target\":{}}}", jstr(&t.to_string_lossy())),
            Was::File { bytes, uid, gid, mode } => {
                let what = format!("cmd-{i}");
                write_new(&sys.join(&what), bytes, 0o600).map_err(|e| vec![format!("save {what}: {e}. Nothing on the server was changed.")])?;
                format!("{{{head},\"was\":\"file\",\"saved\":{},\"sha256\":{},\"uid\":{uid},\"gid\":{gid},\"mode\":{mode}}}", jstr(&what), jstr(&sha_hex(bytes)))
            }
        };
        items.push(item);
    }
    Ok(format!("[{}]", items.join(",")))
}

/// One path `--back-to-k2` puts back.
#[derive(Debug, Clone)]
pub(super) struct Back {
    pub(super) path: PathBuf,
    pub(super) by: Writer,
    pub(super) was: Was,
}

/// move.json's `commands` (none in a backup made before 0.47.6), each
/// saved file read and checked against its sha256.
pub(super) fn read_back(v: Option<&crate::out::json::Value>, sys: &Path) -> Step<Vec<Back>> {
    use crate::out::json::Value;
    let Some(Value::Array(items)) = v else { return Ok(Vec::new()) };
    let bad = |why: &str| vec![format!("move.json: a bad commands entry ({why}). Nothing was changed.")];
    let mut out = Vec::new();
    for it in items {
        let Value::Object(f) = it else { return Err(bad("not an object")) };
        let s = |k: &str| super::str_field(f, k);
        let n = |k: &str| match super::get(f, k) {
            Some(Value::Int(i)) => i.parse::<u32>().ok(),
            _ => None,
        };
        let path = PathBuf::from(s("path").ok_or_else(|| bad("no path"))?);
        if !path.is_absolute() || !path.file_name().is_some_and(|f| f == K2_NAME || f == CLI) {
            return Err(bad(&path.display().to_string()));
        }
        let by = match s("by").as_deref() {
            Some("root") => Writer::Root,
            Some("user") => Writer::User,
            _ => return Err(bad("by")),
        };
        let was = match s("was").as_deref() {
            Some("absent") => Was::Absent,
            Some("link") => Was::Link(PathBuf::from(s("target").ok_or_else(|| bad("no target"))?)),
            Some("file") => {
                let what = s("saved").ok_or_else(|| bad("no saved"))?;
                if what.contains('/') || what.starts_with('.') {
                    return Err(bad(&what));
                }
                let bytes = super::read_plain(&sys.join(&what)).map_err(|e| vec![format!("{}: {e}. Nothing was changed.", sys.join(&what).display())])?;
                if Some(sha_hex(&bytes)) != s("sha256") {
                    return Err(vec![format!("{} doesn't match move.json's sha256. Nothing was changed.", sys.join(&what).display())]);
                }
                let (Some(uid), Some(gid), Some(mode)) = (n("uid"), n("gid"), n("mode")) else { return Err(bad("uid/gid/mode")) };
                Was::File { bytes, uid, gid, mode }
            }
            _ => return Err(bad("was")),
        };
        out.push(Back { path, by, was });
    }
    Ok(out)
}

/// True when the path holds what the backup has (bytes, owner and mode;
/// the link's target; nothing).
pub(super) fn is_back(ctx: &Ctx, user: &User, b: &Back) -> bool {
    let m = std::fs::symlink_metadata(&b.path);
    match (&b.was, m) {
        (Was::Absent, Err(e)) => e.kind() == std::io::ErrorKind::NotFound,
        (Was::Link(t), Ok(m)) => m.file_type().is_symlink() && std::fs::read_link(&b.path).ok().as_ref() == Some(t),
        (Was::File { bytes, uid, gid, mode }, Ok(m)) if m.is_file() => {
            m.uid() == *uid
                && m.gid() == *gid
                && m.permissions().mode() & 0o7777 == *mode
                && matches!(look(ctx, user, b.by, &b.path), Ok((_, Some(Was::File { bytes: now, .. }))) if &now == bytes)
        }
        _ => false,
    }
}

/// Puts one path back: the line to say, and whether it is back (`false`
/// only for a path the move made where there was nothing that now holds
/// something else: it is left, and said). Such a path is removed only when
/// it is a link or a copy of the CLI (what the move puts there).
pub(super) fn restore(ctx: &Ctx, user: &User, stage_dir: &Path, b: &Back) -> Result<(String, bool), String> {
    let shown = b.path.display().to_string();
    match (&b.was, b.by) {
        (Was::Absent, by) => {
            let (at, _) = look(ctx, user, by, &b.path)?;
            if !matches!(at, At::Link(_) | At::Script) {
                return Ok((format!("Left {shown}: it isn't what the move put there."), false));
            }
            match by {
                Writer::Root => std::fs::remove_file(&b.path).map_err(|e| format!("remove {shown}: {e}"))?,
                Writer::User => {
                    let r = as_user(ctx, user, "rm", &["-f", "--", shown.as_str()]);
                    if !r.ok {
                        return Err(format!("rm -f -- {shown} as {}: {}", user.name, r.why()));
                    }
                }
            }
            Ok((format!("Removed {shown} (there was none before the move)."), true))
        }
        (Was::Link(t), Writer::Root) => root_link(&b.path, t).map(|()| (format!("Restored {shown} \u{2192} {}.", t.display()), true)),
        (Was::Link(t), Writer::User) => user_link(ctx, user, &b.path, t).map(|()| (format!("Restored {shown} \u{2192} {}.", t.display()), true)),
        (Was::File { bytes, uid, gid, mode }, Writer::Root) => root_file(ctx, &b.path, bytes, *mode, *uid, *gid).map(|()| (format!("Restored {shown} from the backup."), true)),
        (Was::File { bytes, mode, .. }, Writer::User) => user_file(ctx, user, stage_dir, &b.path, bytes, *mode).map(|()| (format!("Restored {shown} from the backup."), true)),
    }
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;

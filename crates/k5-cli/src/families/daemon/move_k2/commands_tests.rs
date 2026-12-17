//! The commands' part of the move: what it reads a path as, what it does
//! there, and a whole round trip (plan, save, apply, read back, restore)
//! under a test stand-in for `/` and the daemon user's home.

use super::super::{Ctx, User, FIXED_PATH};
use super::*;
use crate::out::json::Value;
use crate::out::pylib::json::loads;
use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn k2_script(v: &str) -> Vec<u8> {
    format!("#!/bin/bash\n# K2 CLI\n\nK2_CLI_VERSION=\"{v}\"\necho k2\n").into_bytes()
}

#[test]
fn a_copy_of_the_cli_is_known_by_its_first_line_and_version() {
    assert_eq!(script_version(&k2_script("0.46.19")).as_deref(), Some("0.46.19"));
    assert_eq!(script_version(b"#!/bin/bash\nK2_CLI_VERSION=0.47.6\n").as_deref(), Some("0.47.6"));
    assert_eq!(script_version(b"#!/bin/bash\nK2SO_CLI_VERSION=\"0.39.1\"\n").as_deref(), Some("0.39.1"));
    for not in [&b"#!/bin/sh\nK2_CLI_VERSION=\"0.46.19\"\n"[..], b"\x7fELF\x02\x01K2_CLI_VERSION=1", b"#!/bin/bash\necho another k2\n", b"#!/bin/bash\nK2_CLI_VERSION=\"\"\n", b""] {
        assert_eq!(script_version(not), None, "{:?}", String::from_utf8_lossy(not));
    }
    // The line must be in the first 30.
    let mut late = b"#!/bin/bash\n".to_vec();
    late.extend_from_slice("#\n".repeat(40).as_bytes());
    late.extend_from_slice(b"K2_CLI_VERSION=\"0.46.19\"\n");
    assert_eq!(script_version(&late), None);
}

#[test]
fn what_the_move_does_at_each_place() {
    let link = |t: &str| At::Link(PathBuf::from(t));
    let (dir, program) = (Path::new("/usr/local/bin"), Path::new("/home/k2/.local/bin/k5-cli"));
    // /usr/local/bin/k5: written over nothing, a CLI copy or a link to this
    // server's k5 program; anything else refuses the move.
    assert_eq!(cmd_act(&At::Absent, dir, program), Act::Write);
    assert_eq!(cmd_act(&At::Script, dir, program), Act::Write);
    assert_eq!(cmd_act(&link("/home/k2/.local/bin/k5-cli"), dir, program), Act::Write);
    assert!(matches!(cmd_act(&link("/opt/other/k5-cli"), dir, program), Act::Refuse(w) if w.contains("/opt/other/k5-cli")), "another product's k5-cli");
    assert!(matches!(cmd_act(&link("/opt/other/k5"), dir, program), Act::Refuse(w) if w.contains("/opt/other/k5")));
    assert!(matches!(cmd_act(&At::Other("a folder".into()), dir, program), Act::Refuse(w) if w == "a folder"));
    // /usr/local/bin/k2: a link to k5 over nothing, a CLI copy or a link to
    // this server's k5 program; a link to k5 already is kept; anything else
    // (another product's k5-cli too) is left.
    assert_eq!(alias_act(&At::Absent, dir, program), Act::Link);
    assert_eq!(alias_act(&At::Script, dir, program), Act::Link);
    assert_eq!(alias_act(&link("/home/k2/.local/bin/k5-cli"), dir, program), Act::Link);
    assert!(matches!(alias_act(&link("k5"), dir, program), Act::Keep(w) if w.contains("already")));
    assert!(matches!(alias_act(&link("/usr/local/bin/k5"), dir, program), Act::Keep(w) if w.contains("already")));
    assert!(matches!(alias_act(&link("/opt/other/k5"), dir, program), Act::Keep(w) if w.contains("left as it is")), "a k5 elsewhere is not the command");
    assert!(matches!(alias_act(&link("/opt/other/k5-cli"), dir, program), Act::Keep(w) if w.contains("left as it is")));
    assert!(matches!(alias_act(&link("/home/dev/K2/cli/k2"), dir, program), Act::Keep(w) if w.contains("left as it is")));
    assert!(matches!(alias_act(&At::Other("/usr/local/bin/k2 isn't a copy of the CLI".into()), dir, program), Act::Keep(w) if w.contains("left as it is")));
    // ~/.local/bin: only a CLI copy the daemon user owns (uid and group).
    let me = (1001, 1001);
    assert_eq!(user_act(&At::Script, Some(me), me), Act::Link);
    assert!(matches!(user_act(&At::Script, Some((0, 0)), me), Act::Keep(w) if w.contains("0:0")), "root's copy");
    assert!(matches!(user_act(&At::Script, Some((1001, 27)), me), Act::Keep(w) if w.contains("1001:27")), "another group");
    for keep in [At::Absent, link("/home/k2/.local/bin/k5-cli"), link("/usr/local/bin/k5"), At::Other("x".into())] {
        assert_eq!(user_act(&keep, None, me), Act::Keep(String::new()), "{keep:?}");
    }
    // A relative link is taken from its folder.
    assert!(is_program_link(Path::new("/home/k2/.local/bin"), Path::new("k5-cli"), program));
    assert!(!is_program_link(Path::new("/usr/local/bin"), Path::new("k5-cli"), program));
}

/// The command is root's whenever a root helper is there (its cli-refresh
/// keeps it current; the daemon user can't write what root runs); with
/// none, the daemon user's only when K2's command was.
#[test]
fn who_owns_the_command() {
    let (user, root) = ((1001, 1001), (0, 0));
    assert_eq!(command_owner(true, true, user, root), root, "a root helper: root's, even where K2's k2 was the daemon user's");
    assert_eq!(command_owner(true, false, user, root), root);
    assert_eq!(command_owner(false, true, user, root), user, "no root helper: as K2's k2 was");
    assert_eq!(command_owner(false, false, user, root), root);
}

#[test]
fn the_cli_installed_must_be_the_releases() {
    assert!(check_script_version(Some("0.47.6"), "0.47.6").is_ok());
    for have in [Some("0.47.5"), Some("0.47.6-rc.1"), None] {
        let e = check_script_version(have, "0.47.6").unwrap_err();
        assert!(e[0].contains("0.47.6") && e[1].contains("release folder's own") && e[1].contains("Nothing was changed."), "{have:?}: {e:?}");
    }
    // This program's own copy is at its own version.
    let own = own_script(crate::embedded::SCRIPT_VERSION).expect("this build carries the CLI");
    assert_eq!(script_version(&own).as_deref(), Some(crate::embedded::SCRIPT_VERSION));
    assert!(own_script("0.0.1").is_err());
}

/// A server in a temp folder: `/usr/local/bin` and the daemon user's home
/// (the test is both root and the daemon user, as in the move's e2e).
struct Server {
    dir: PathBuf,
    ctx: Ctx,
    user: User,
}

impl Server {
    fn new(tag: &str) -> Server {
        let dir = std::env::temp_dir().join(format!("k5-move-cmds-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["usr/local/bin", "home/k2/.local/bin"] {
            std::fs::create_dir_all(dir.join(d)).expect("mkdir");
        }
        // The node may hand the job a group-writable umask: the stand-in's
        // folders are made root's alone (here: the test's), as on a server.
        for d in ["", "usr", "usr/local", "usr/local/bin", "home", "home/k2", "home/k2/.local", "home/k2/.local/bin"] {
            std::fs::set_permissions(dir.join(d), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let ctx = Ctx { root: dir.clone(), test: true, me, path: FIXED_PATH.into() };
        let user = User { name: "k2".into(), uid: me, gid: egid(), home: dir.join("home/k2") };
        Server { dir, ctx, user }
    }
    fn sys(&self, n: &str) -> PathBuf {
        self.dir.join("usr/local/bin").join(n)
    }
    fn ub(&self, n: &str) -> PathBuf {
        self.user.home.join(".local/bin").join(n)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn write(p: &Path, b: &[u8], mode: u32) {
    std::fs::write(p, b).expect("write");
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

/// K2's provisioning layout (k2 a regular file, no k5) and a stale copy in
/// ~/.local/bin: after the move k5 is K5's CLI and every k2 and k5 on the
/// way resolves to it; the move back puts each path as it was.
#[test]
fn a_k2_server_s_commands_go_to_k5_and_back() {
    let b = Server::new("round");
    let version = crate::embedded::SCRIPT_VERSION;
    let old = k2_script("0.46.19");
    write(&b.sys("k2"), &old, 0o755);
    write(&b.ub("k2"), &k2_script("0.46.18"), 0o700);
    // Files that happen to have the old temp names: never removed or
    // written through (temps are fresh names now).
    write(&b.ub("k2.k5-move"), b"someone's file", 0o600);
    write(&b.sys(".k2.k5-move"), b"root's file", 0o600);
    let made = plan(&b.ctx, &b.user, version, &b.ub("k5-cli"), false).expect("plan");
    let paths: Vec<&Path> = made.places.iter().map(|p| p.path.as_path()).collect();
    assert_eq!(paths, vec![b.sys(CLI).as_path(), b.sys(K2_NAME).as_path(), b.ub(K2_NAME).as_path()], "{made:?}");
    assert!(made.notes.is_empty(), "{:?}", made.notes);
    let lines = made.lines(&b.user).join("\n");
    assert!(lines.contains("CLI (owner k2)"), "owned as K2's k2 was (the daemon user's): {lines}");

    let sys_dir = b.dir.join("saved");
    std::fs::create_dir(&sys_dir).expect("mkdir");
    let json = save(&sys_dir, &made).expect("save");
    // Before the restart only the command itself: `k2` is K2's until then.
    apply(&b.ctx, &b.user, &made, When::BeforeRestart).expect("apply");
    assert!(std::fs::symlink_metadata(b.ctx.at(SYS_BIN_REL).join(K2_NAME)).is_ok_and(|m| !m.file_type().is_symlink()), "k2 changed before the restart");
    apply(&b.ctx, &b.user, &made, When::AfterRestart).expect("apply");

    let cmd = b.sys(CLI);
    assert_eq!(std::fs::read(&cmd).expect("k5"), made.script);
    assert_eq!(std::fs::metadata(&cmd).expect("k5").permissions().mode() & 0o777, 0o755);
    assert_eq!(std::fs::read_link(b.sys(K2_NAME)).expect("k2 link"), PathBuf::from(CLI));
    assert_eq!(std::fs::read_link(b.ub(K2_NAME)).expect("user k2 link"), cmd);
    assert_eq!(std::fs::read(b.ub("k2.k5-move")).expect("kept"), b"someone's file");
    assert_eq!(std::fs::read(b.sys(".k2.k5-move")).expect("kept"), b"root's file");
    let leftovers: Vec<String> = std::fs::read_dir(b.ub("")).expect("ls").chain(std::fs::read_dir(b.sys("")).expect("ls")).filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".k5-move.")).collect();
    assert!(leftovers.is_empty(), "temps left behind: {leftovers:?}");
    for p in [b.sys(K2_NAME), b.ub(K2_NAME), cmd.clone()] {
        assert_eq!(std::fs::canonicalize(&p).expect("resolves"), std::fs::canonicalize(&cmd).expect("cmd"), "{}", p.display());
        assert_eq!(script_version(&std::fs::read(&p).expect("read")).as_deref(), Some(version), "{} runs K5's CLI", p.display());
    }
    // Run again: the plan now finds nothing more to do at the links.
    let again = plan(&b.ctx, &b.user, version, &b.ub("k5-cli"), false).expect("plan again");
    assert_eq!(again.places.len(), 1, "only k5 itself is rewritten (same bytes): {again:?}");
    assert!(again.notes.iter().any(|n| n.contains("already runs")), "{:?}", again.notes);

    // The record, as --back-to-k2 reads it.
    let Value::Array(_) = loads(&json).expect("json") else { panic!("an array: {json}") };
    let v = loads(&json).expect("json");
    let backs = read_back(Some(&v), &sys_dir).expect("read back");
    assert_eq!(backs.len(), 3);
    assert!(backs.iter().all(|x| !is_back(&b.ctx, &b.user, x)), "every path changed");
    assert!(backs.iter().all(|x| is_as_left(&b.ctx, &b.user, x, &b.ub("k5-cli"))), "every path as the move left it");
    let stage = b.dir.join("stage");
    std::fs::create_dir(&stage).expect("mkdir");
    std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // Someone repoints ~/.local/bin/k2 after the move: the move back leaves
    // it as it is, says so, and puts the rest back.
    let elsewhere = b.dir.join("elsewhere-k2");
    std::fs::remove_file(b.ub(K2_NAME)).expect("rm");
    std::os::unix::fs::symlink(&elsewhere, b.ub(K2_NAME)).expect("repoint");
    for x in &backs {
        let (line, back) = restore(&b.ctx, &b.user, &stage, x, &b.ub("k5-cli")).expect("restore");
        if x.path == b.ub(K2_NAME) {
            assert!(!back && line.contains("changed after the move"), "{line}");
        } else {
            assert!(back, "{line}");
        }
    }
    assert_eq!(std::fs::read_link(b.ub(K2_NAME)).expect("still repointed"), elsewhere, "a link changed after the move is left");
    let mine: Vec<&Back> = backs.iter().filter(|x| x.path != b.ub(K2_NAME)).collect();
    assert!(mine.iter().all(|x| is_back(&b.ctx, &b.user, x)), "every other path is as it was");
    // K5's daemon itself repoints its k2 alias at the k5 program beside it:
    // that is the move's (K5's) link still, and it goes back too (owner,
    // group, mode as before the move).
    std::fs::remove_file(b.ub(K2_NAME)).expect("rm");
    std::os::unix::fs::symlink(b.ub("k5-cli"), b.ub(K2_NAME)).expect("K5's alias link");
    let user_k2 = backs.iter().find(|x| x.path == b.ub(K2_NAME)).expect("entry");
    let (line, back) = restore(&b.ctx, &b.user, &stage, user_k2, &b.ub("k5-cli")).expect("restore");
    assert!(back, "{line}");
    assert!(backs.iter().all(|x| is_back(&b.ctx, &b.user, x)), "every path is as it was");
    assert!(std::fs::symlink_metadata(&cmd).is_err(), "k5 was not there before");
    assert_eq!(std::fs::read(b.sys(K2_NAME)).expect("k2"), old);
    let m = std::fs::metadata(b.ub(K2_NAME)).expect("user k2");
    assert_eq!((m.permissions().mode() & 0o777, m.uid(), m.gid()), (0o700, b.user.uid, b.user.gid));
    assert_eq!(std::fs::read(b.ub("k2.k5-move")).expect("kept"), b"someone's file");
    // A changed saved copy is refused before anything.
    std::fs::write(sys_dir.join("cmd-1"), b"tampered").expect("write");
    let e = read_back(Some(&v), &sys_dir).unwrap_err();
    assert!(e[0].contains("doesn't match"), "{e:?}");
}

/// A `commands` that isn't a list is refused (a backup from before 0.47.6
/// has none at all, which is no command to put back).
#[test]
fn a_bad_commands_entry_is_refused() {
    let none = read_back(None, Path::new("/nonexistent")).expect("none");
    assert!(none.is_empty());
    let v = loads("\"corrupt\"").expect("json");
    let e = read_back(Some(&v), Path::new("/nonexistent")).unwrap_err();
    assert!(e[0].contains("isn't a list") && e[0].contains("Nothing was changed."), "{e:?}");
    let v = loads("[{\"path\":\"/usr/local/bin/k2\",\"by\":\"root\",\"was\":\"absent\"}]").expect("json");
    let e = read_back(Some(&v), Path::new("/nonexistent")).unwrap_err();
    assert!(e[0].contains("(now)"), "an entry without what the move left is refused: {e:?}");
}

/// A file over the bound in ~/.local/bin is never read whole and never
/// taken for the CLI.
#[test]
fn an_oversized_user_file_is_left_unread() {
    let b = Server::new("big");
    let f = std::fs::File::create(b.ub("k2")).expect("create");
    f.set_len(MAX_CLI_BYTES + 1).expect("sparse");
    drop(f);
    let (at, was) = look(&b.ctx, &b.user, Writer::User, &b.ub("k2")).expect("look");
    assert!(matches!(at, At::Other(ref w) if w.contains("over")), "{at:?}");
    assert!(was.is_none());
    let p = plan(&b.ctx, &b.user, crate::embedded::SCRIPT_VERSION, &b.ub("k5-cli"), false).expect("plan");
    assert!(p.places.iter().all(|x| x.path != b.ub("k2")), "{p:?}");
}

/// Something that isn't the CLI at /usr/local/bin/k5 refuses the move; at
/// k2 it is left (and said); a CLI that isn't the release's refuses; and a
/// /usr/local/bin others may write refuses.
#[test]
fn what_isnt_the_cli_is_refused_or_left() {
    let b = Server::new("refuse");
    let v = crate::embedded::SCRIPT_VERSION;
    write(&b.sys(CLI), b"\x7fELF another program", 0o755);
    let e = plan(&b.ctx, &b.user, v, &b.ub("k5-cli"), false).unwrap_err();
    assert!(e[0].contains("isn't the") && e[1].contains("Nothing was changed."), "{e:?}");
    std::fs::remove_file(b.sys(CLI)).expect("rm");
    write(&b.sys(K2_NAME), b"#!/bin/sh\necho someone else's k2\n", 0o755);
    write(&b.ub(CLI), b"not a script", 0o755);
    let p = plan(&b.ctx, &b.user, v, &b.ub("k5-cli"), false).expect("plan");
    assert_eq!(p.places.len(), 1, "only k5: {p:?}");
    // Another product's k5-cli is never taken for this server's program:
    // at k5 it refuses the move, at k2 it is left.
    std::fs::remove_file(b.sys(K2_NAME)).expect("rm");
    std::os::unix::fs::symlink("/opt/other/k5-cli", b.sys(K2_NAME)).expect("link");
    let p = plan(&b.ctx, &b.user, v, &b.ub("k5-cli"), false).expect("plan");
    assert!(p.places.iter().all(|x| x.path != b.sys(K2_NAME)), "{p:?}");
    assert!(p.notes.iter().any(|n| n.contains("/opt/other/k5-cli, left as it is")), "{:?}", p.notes);
    std::os::unix::fs::symlink("/opt/other/k5-cli", b.sys(CLI)).expect("link");
    let e = plan(&b.ctx, &b.user, v, &b.ub("k5-cli"), false).unwrap_err();
    assert!(e[0].contains("/opt/other/k5-cli"), "{e:?}");
    std::fs::remove_file(b.sys(CLI)).expect("rm");
    assert!(p.notes.iter().any(|n| n.contains("left as it is")), "{:?}", p.notes);
    let e = plan(&b.ctx, &b.user, "0.0.1", &b.ub("k5-cli"), false).unwrap_err();
    assert!(e[1].contains("release folder's own"), "{e:?}");
    std::fs::set_permissions(b.dir.join("usr/local/bin"), std::fs::Permissions::from_mode(0o777)).expect("chmod");
    let e = plan(&b.ctx, &b.user, v, &b.ub("k5-cli"), false).unwrap_err();
    assert!(e[0].contains("The command folder") && e[1].contains("Nothing was changed."), "{e:?}");
}

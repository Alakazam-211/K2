//! `fs_scope`: the rules, the path checks and the audit limiter. The
//! end-to-end requests are in `tests/fs_member_scope_integration.rs`.

use super::*;
use std::path::{Path, PathBuf};

/// A temp home with `~/.k2/token`, `~/.zshrc`, `~/.ssh/id`, a workspace
/// `~/ws` (with `inside.txt` and `sub/`) and a folder `~/other` outside it.
struct Rig {
    _home: k2_core::test_env::TempHome,
    home: PathBuf,
    ws: PathBuf,
}

impl Rig {
    fn new() -> Rig {
        let th = k2_core::test_env::TempHome::new();
        let home = dunce::canonicalize(th.path()).expect("canonical home");
        for d in [".k2", ".ssh", "ws/sub", "other"] {
            std::fs::create_dir_all(home.join(d)).expect("mkdir");
        }
        std::fs::write(home.join(".k2").join("token"), "secret").expect("token");
        std::fs::write(home.join(".zshrc"), "rc").expect("zshrc");
        std::fs::write(home.join(".ssh").join("id"), "key").expect("ssh key");
        std::fs::write(home.join("ws").join("inside.txt"), "in").expect("inside");
        std::fs::write(home.join("other").join("x.txt"), "out").expect("outside");
        let ws = home.join("ws");
        Rig { _home: th, home, ws }
    }

    fn reach(&self) -> Reach {
        Reach::with_roots(vec![self.ws.clone()])
    }

    fn s(&self, p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }
}

/// `git init` with no user or system config.
fn git_init(dir: &Path) {
    let out = std::process::Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("spawn git");
    assert!(out.status.success(), "git init: {}", String::from_utf8_lossy(&out.stderr));
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).expect("symlink");
}

// ── rules ─────────────────────────────────────────────────────────────

#[test]
fn every_fs_route_in_the_policy_table_has_a_rule() {
    let fs_rows: Vec<&str> = crate::routes::route_policy::ROUTES
        .iter()
        .map(|r| r.path)
        .filter(|p| p.starts_with(PREFIX))
        .collect();
    assert!(fs_rows.len() >= 35,"the table lists the fs routes: {fs_rows:?}");
    for p in fs_rows {
        assert!(rule(p).is_some(), "{p} has no fs_scope rule: a Member would be refused, review it");
    }
    let git_rows: Vec<&str> = crate::routes::route_policy::ROUTES
        .iter()
        .map(|r| r.path)
        .filter(|p| p.starts_with(GIT_PREFIX))
        .collect();
    assert!(git_rows.len() >= 25, "the table lists the git routes: {git_rows:?}");
    for p in git_rows {
        assert!(rule(p).is_some(), "{p} has no fs_scope rule: a Member would be refused, review it");
    }
    assert!(!covers("/cli/git-tools"), "git-tools names no folder");
    for p in OTHER_ROUTES {
        assert!(covers(p) && rule(p).is_some(), "{p}");
        assert!(crate::routes::route_policy::lookup(p).is_some(), "{p} is a real route");
    }
}

#[test]
fn adding_a_workspace_needs_a_registered_folder_and_open_in_needs_an_admin() {
    let rig = Rig::new();
    let r = rig.reach();
    let w = [Want::Registered("path")];
    let q = |v: &Path| HashMap::from([("path".to_string(), rig.s(v))]);
    check_wants(&r, &w, &q(&rig.ws), None).expect("the registered workspace itself");
    assert_eq!(check_wants(&r, &w, &q(&rig.ws.join("sub")), None), Err(Category::RegisterWorkspace), "a folder inside it is a new workspace");
    assert_eq!(check_wants(&r, &w, &q(&rig.home.join("other")), None), Err(Category::RegisterWorkspace));
    assert_eq!(check_wants(&r, &w, &HashMap::new(), None), Err(Category::RegisterWorkspace), "no folder named");
    let m = Scoped { username: "mia".into(), role: Role::Member };
    for p in ["/cli/projects/open-in-editor", "/cli/projects/open-in-finder", "/cli/projects/open-in-terminal"] {
        assert_eq!(head(p, Some(&m)), Head::Refuse(Category::OpenExternal), "{p}");
    }
    assert_eq!(head("/cli/projects/create", Some(&m)), Head::Check(&[Want::Registered("path")]));
    assert_eq!(head("/cli/projects/create", None), Head::Pass, "Admin, Owner, the owner token");
}

#[test]
fn a_git_route_needs_its_folder_and_the_repo_root_in_reach() {
    let rig = Rig::new();
    let r = rig.reach();
    let w = [Want::Repo("path")];
    let q = |v: &Path| HashMap::from([("path".to_string(), rig.s(v))]);
    // Not a repository: the folder alone decides.
    check_wants(&r, &w, &q(&rig.ws), None).expect("the workspace");
    assert_eq!(check_wants(&r, &w, &q(&rig.home.join("other")), None), Err(Category::OutsideWorkspace));
    assert_eq!(check_wants(&r, &w, &HashMap::new(), None), Err(Category::OutsideWorkspace), "a missing folder is refused");
    assert_eq!(check_wants(&r, &w, &HashMap::from([("path".to_string(), " ".to_string())]), None), Err(Category::OutsideWorkspace), "an empty one too");
    // A repository holding the workspace (the home is one): its root is
    // outside, so even the workspace folder is refused.
    git_init(&rig.home);
    assert_eq!(check_wants(&r, &w, &q(&rig.ws), None), Err(Category::K2Home), "the repo root is the home folder");
    // A repository of its own inside the workspace is fine.
    let inner = rig.ws.join("proj");
    std::fs::create_dir_all(&inner).expect("proj");
    git_init(&inner);
    check_wants(&r, &w, &q(&inner), None).expect("a repo inside the workspace");
}

#[test]
fn unknown_fs_route_is_refused_for_a_member_and_passes_for_others() {
    let m = Scoped { username: "mia".into(), role: Role::Member };
    assert_eq!(head("/cli/fs/not-a-route", Some(&m)), Head::Refuse(Category::UnreviewedRoute));
    assert_eq!(head("/cli/fs/not-a-route", None), Head::Pass, "owner, Admin, passports: the arm decides");
    assert_eq!(head("/cli/projects/list", Some(&m)), Head::Pass, "not a files route");
}

#[test]
fn open_routes_need_an_admin_login() {
    let m = Scoped { username: "mia".into(), role: Role::Member };
    assert_eq!(head("/cli/fs/open-external", Some(&m)), Head::Refuse(Category::OpenExternal));
    assert_eq!(head("/cli/fs/open-finder", Some(&m)), Head::Refuse(Category::OpenExternal));
    assert_eq!(head("/cli/fs/clipboard-paths", Some(&m)), Head::Refuse(Category::NeedsAdmin));
    assert_eq!(head("/cli/fs/open-external", None), Head::Pass);
    let r = refusal(Category::OpenExternal);
    assert_eq!(r.status, "403 Forbidden");
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"], "fs_needs_admin", "{v}");
    assert!(v["hint"].as_str().is_some_and(|h| h.contains("It can't be requested.")), "{v}");
}

#[test]
fn refusal_names_no_path() {
    for c in [Category::K2Home, Category::Credentials, Category::OutsideWorkspace, Category::UnreviewedRoute] {
        let v: serde_json::Value = serde_json::from_str(&refusal(c).body).expect("json");
        assert_eq!(v["error"], "fs_outside_workspace", "{v}");
        assert_eq!(v["category"], c.as_str(), "{v}");
        assert!(!v.to_string().contains('/'), "no path in the refusal: {v}");
    }
}

// ── where a path really is ───────────────────────────────────────────

#[test]
fn resolve_follows_what_exists_and_appends_the_rest() {
    let rig = Rig::new();
    assert_eq!(resolve(&rig.s(&rig.ws.join("inside.txt"))), Some(rig.ws.join("inside.txt")));
    assert_eq!(resolve(&rig.s(&rig.ws.join("new").join("f.txt"))), Some(rig.ws.join("new").join("f.txt")));
    // `..` inside what exists is resolved by the OS.
    let up = rig.ws.join("sub").join("..").join("..").join(".zshrc");
    assert_eq!(resolve(&rig.s(&up)), Some(rig.home.join(".zshrc")));
    // `..` past what exists can't be resolved.
    let past = rig.ws.join("nope").join("..").join("..").join(".zshrc");
    assert_eq!(resolve(&rig.s(&past)), None);
    assert_eq!(resolve(""), None);
}

#[cfg(unix)]
#[test]
fn resolve_refuses_a_dangling_link() {
    let rig = Rig::new();
    link(&rig.home.join("not-there"), &rig.ws.join("dangling"));
    assert_eq!(resolve(&rig.s(&rig.ws.join("dangling"))), None);
}

// ── what a Member reaches ─────────────────────────────────────────────

#[test]
fn inside_a_workspace_is_in_reach() {
    let rig = Rig::new();
    let r = rig.reach();
    r.check(&rig.s(&rig.ws)).expect("the workspace folder itself");
    r.check(&rig.s(&rig.ws.join("inside.txt"))).expect("a file in it");
    r.check(&rig.s(&rig.ws.join("brand-new.txt"))).expect("a new file in it");
    r.check(&rig.s(&rig.ws.join("sub").join("deeper").join("new.txt"))).expect("a new file in a new folder");
}

#[test]
fn outside_every_workspace_is_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    assert_eq!(r.check(&rig.s(&rig.home.join(".zshrc"))), Err(Category::OutsideWorkspace));
    assert_eq!(r.check(&rig.s(&rig.home.join("other").join("x.txt"))), Err(Category::OutsideWorkspace));
    assert_eq!(r.check(&rig.s(&rig.home)), Err(Category::K2Home), "the home holds K2's folder");
    assert_eq!(r.check(&rig.s(&rig.ws.join("..").join(".zshrc"))), Err(Category::OutsideWorkspace), "via ..");
    assert_eq!(Reach::with_roots(Vec::new()).check(&rig.s(&rig.ws.join("inside.txt"))), Err(Category::OutsideWorkspace), "no workspaces: nothing");
}

#[test]
fn k2_home_and_credentials_are_refused_even_inside_a_workspace() {
    let rig = Rig::new();
    // A workspace at the home folder still never reaches ~/.k2 or ~/.ssh.
    let r = Reach::with_roots(vec![rig.home.clone()]);
    assert_eq!(r.check(&rig.s(&rig.home.join(".k2").join("token"))), Err(Category::K2Home));
    assert_eq!(r.check(&rig.s(&rig.home.join(".k2").join("new"))), Err(Category::K2Home));
    assert_eq!(r.check(&rig.s(&rig.home.join(".ssh").join("id"))), Err(Category::Credentials));
    assert_eq!(r.check(&rig.s(&rig.home.join(".k5").join("x"))), Err(Category::K2Home), "the coming name too");
    r.check(&rig.s(&rig.home.join("other").join("x.txt"))).expect("the rest of that workspace");
}

#[cfg(unix)]
#[test]
fn a_link_inside_a_workspace_that_leads_out_is_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    link(&rig.home.join(".k2").join("token"), &rig.ws.join("tok"));
    link(&rig.home.join(".zshrc"), &rig.ws.join("rc"));
    link(&rig.home.join("other"), &rig.ws.join("otherdir"));
    link(&rig.ws.join("inside.txt"), &rig.ws.join("fine"));
    assert_eq!(r.check(&rig.s(&rig.ws.join("tok"))), Err(Category::K2Home));
    assert_eq!(r.check(&rig.s(&rig.ws.join("rc"))), Err(Category::OutsideWorkspace));
    assert_eq!(r.check(&rig.s(&rig.ws.join("otherdir").join("new.txt"))), Err(Category::OutsideWorkspace), "a new file through a linked folder");
    r.check(&rig.s(&rig.ws.join("fine"))).expect("a link that stays inside");
}

#[cfg(unix)]
#[test]
fn a_copied_folder_with_a_link_out_is_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    let tree = rig.ws.join("tree");
    std::fs::create_dir_all(tree.join("a").join("b")).expect("tree");
    r.check_tree(&tree).expect("no links");
    link(&rig.ws.join("inside.txt"), &tree.join("a").join("in"));
    r.check_tree(&tree).expect("a link that stays inside");
    // A linked folder inside the workspace is walked too.
    let hop = rig.ws.join("hop");
    std::fs::create_dir_all(&hop).expect("hop");
    link(&hop, &tree.join("a").join("b").join("to-hop"));
    r.check_tree(&tree).expect("hop is clean");
    link(&rig.home.join(".k2").join("token"), &hop.join("tok"));
    assert_eq!(r.check_tree(&tree), Err(Category::K2Home), "the link out is under a linked folder");
}

#[test]
fn fields_are_read_from_the_query_and_the_body() {
    let rig = Rig::new();
    let r = rig.reach();
    let q = |k: &str, v: &Path| HashMap::from([(k.to_string(), rig.s(v))]);
    let inside = rig.ws.join("inside.txt");
    let out = rig.home.join(".zshrc");
    check_wants(&r, &[Want::Path("path")], &q("path", &inside), None).expect("query inside");
    assert_eq!(check_wants(&r, &[Want::Path("path")], &q("path", &out), None), Err(Category::OutsideWorkspace));
    let body = serde_json::json!({ "paths": [rig.s(&inside), rig.s(&out)] });
    assert_eq!(check_wants(&r, &[Want::Path("paths")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "every element");
    let body = serde_json::json!({ "sources": [rig.s(&inside)], "destination": rig.s(&rig.home.join("other")) });
    assert_eq!(check_wants(&r, &[Want::Tree("sources"), Want::Path("destination")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "copy out");
    let body = serde_json::json!({ "sources": [rig.s(&out)], "destination": rig.s(&rig.ws) });
    assert_eq!(check_wants(&r, &[Want::Tree("sources"), Want::Path("destination")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "copy in from outside");
    // Missing fields name nothing (the handler refuses them).
    check_wants(&r, &[Want::Path("path")], &HashMap::new(), Some(&serde_json::json!({}))).expect("nothing named");
}

#[test]
fn outputs_next_to_the_workspace_folder_are_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    let w = [Want::Path("path"), Want::FolderOf("path")];
    let body = |p: &Path| serde_json::json!({ "path": rig.s(p) });
    check_wants(&r, &w, &HashMap::new(), Some(&body(&rig.ws.join("sub")))).expect("a folder in the workspace zips beside itself");
    assert_eq!(check_wants(&r, &w, &HashMap::new(), Some(&body(&rig.ws))), Err(Category::K2Home), "the workspace folder's own folder is the home");
    assert_eq!(check_wants(&r, &w, &HashMap::new(), Some(&body(&rig.ws.join("sub").join("..")))), Err(Category::K2Home), "lexically inside, really the workspace");
    // A rename's new name is checked where it lands.
    let rn = [Want::Path("old_path"), Want::Sibling("old_path", "new_name")];
    let b = serde_json::json!({ "old_path": rig.s(&rig.ws.join("inside.txt")), "new_name": "renamed.txt" });
    check_wants(&r, &rn, &HashMap::new(), Some(&b)).expect("rename in place");
    let b = serde_json::json!({ "old_path": rig.s(&rig.ws.join("inside.txt")), "new_name": ".." });
    assert_eq!(check_wants(&r, &rn, &HashMap::new(), Some(&b)), Err(Category::K2Home), "rename onto the folder above");
    // An upload's name joins its folder.
    let up = [Want::Path("dir"), Want::Joined("dir", "filename")];
    let b = serde_json::json!({ "dir": rig.s(&rig.ws), "filename": "a.bin" });
    check_wants(&r, &up, &HashMap::new(), Some(&b)).expect("upload in");
    let b = serde_json::json!({ "dir": rig.s(&rig.ws), "filename": rig.s(&rig.home.join(".zshrc")) });
    assert_eq!(check_wants(&r, &up, &HashMap::new(), Some(&b)), Err(Category::OutsideWorkspace), "an absolute name");
}

// ── the audit limiter ─────────────────────────────────────────────────

#[test]
fn audit_limiter_writes_one_line_a_minute_per_login_and_route_and_counts_the_rest() {
    let mut l = Limiter::default();
    let t0 = Instant::now();
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0), Some(0));
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + Duration::from_secs(1)), None);
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + Duration::from_secs(30)), None);
    assert_eq!(l.note("mia", "/cli/fs/write-file", t0), Some(0), "another route");
    assert_eq!(l.note("ben", "/cli/fs/read-file", t0), Some(0), "another login");
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + AUDIT_WINDOW), Some(2), "next window: the two held back");
    assert_eq!(l.note("mia", "/cli/fs/read-file", t0 + AUDIT_WINDOW + Duration::from_secs(1)), None);
}

#[test]
fn audit_limiter_never_grows_past_its_cap() {
    let mut l = Limiter::default();
    let t0 = Instant::now();
    for i in 0..(AUDIT_KEYS_MAX + 50) {
        let _ = l.note(&format!("u{i}"), "/cli/fs/read-file", t0);
    }
    assert!(l.slots.len() <= AUDIT_KEYS_MAX, "{}", l.slots.len());
}

// ── what a body names, workspace config, hard links ──────────────────

/// A body nested `depth` levels deep in a field the routes ignore.
fn deep_body(path: &str, depth: usize) -> Vec<u8> {
    let pad = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    format!(r#"{{"path":{},"content":"x","pad":{pad}}}"#, serde_json::Value::String(path.to_string())).into_bytes()
}

#[test]
fn a_body_the_gate_can_t_read_whole_is_refused() {
    assert_eq!(body_fields(b""), Ok(None));
    assert_eq!(body_fields(b"  \n"), Ok(None));
    assert!(matches!(body_fields(br#"{"path":"/a"}"#), Ok(Some(_))));
    assert_eq!(body_fields(&deep_body("/a", 10)).map(|v| v.is_some()), Ok(true), "a shallow body reads");
    for depth in [127, 200, 5000] {
        assert_eq!(body_fields(&deep_body("/a", depth)), Err(Category::UnreadableBody), "depth {depth}");
    }
    assert_eq!(body_fields(br#"["/a"]"#), Err(Category::UnreadableBody), "not an object");
    assert_eq!(body_fields(br#"{"path":"/a""#), Err(Category::UnreadableBody), "cut short");
    assert_eq!(body_fields(b"{\"path\":\"/a\"}\xff"), Err(Category::UnreadableBody), "not UTF-8");
    let form = body_fields(b"path=%2Fa%2Fb&x=1").expect("form").expect("fields");
    assert_eq!(form["path"], "/a/b", "form fields are read like the catch-all routes read them");
}

#[test]
fn a_workspace_s_own_folder_and_its_git_settings_need_an_admin() {
    let rig = Rig::new();
    std::fs::create_dir_all(rig.ws.join(".k2").join("agent")).expect(".k2");
    std::fs::write(rig.ws.join(".k2").join("agent").join("ROLE.md"), "role").expect("role");
    std::fs::create_dir_all(rig.ws.join(".git")).expect(".git");
    std::fs::write(rig.ws.join(".git").join("config"), "[core]").expect("config");
    let read = rig.reach();
    assert_eq!(read.check(&rig.s(&rig.ws.join(".k2").join("agent").join("ROLE.md"))), Err(Category::WorkspaceConfig));
    assert_eq!(read.check(&rig.s(&rig.ws.join(".K5").join("x"))), Err(Category::WorkspaceConfig), "any of its names");
    read.check(&rig.s(&rig.ws.join(".git").join("config"))).expect("reading .git is fine");
    let write = rig.reach().writing(true);
    assert_eq!(write.check(&rig.s(&rig.ws.join(".git").join("config"))), Err(Category::WorkspaceConfig));
    assert_eq!(write.check(&rig.s(&rig.ws.join(".git").join("hooks").join("pre-commit"))), Err(Category::WorkspaceConfig));
    write.check(&rig.s(&rig.ws.join(".github").join("ci.yml"))).expect(".github is not .git");
    assert!(is_write("/cli/fs/write-file", true) && !is_write("/cli/fs/search-tree", true) && !is_write("/cli/fs/read-file", false));
}

#[test]
fn relative_folders_lists_in_strings_and_command_lines() {
    let rig = Rig::new();
    let r = rig.reach();
    let q = |k: &str, v: &str| HashMap::from([(k.to_string(), v.to_string())]);
    check_wants(&r, &[Want::WsRel("dir")], &q("dir", "migrations"), None).expect("relative, inside");
    assert_eq!(check_wants(&r, &[Want::WsRel("dir")], &q("dir", "../../x"), None), Err(Category::OutsideWorkspace));
    assert_eq!(check_wants(&r, &[Want::WsRel("dir")], &q("dir", &rig.s(&rig.home.join("other"))), None), Err(Category::OutsideWorkspace));
    let list = serde_json::to_string(&[rig.s(&rig.ws.join("inside.txt")), rig.s(&rig.home.join(".zshrc"))]).expect("json");
    assert_eq!(check_wants(&r, &[Want::Path("paths")], &q("paths", &list), None), Err(Category::OutsideWorkspace), "each element of a JSON list in a string");
    let inside = serde_json::to_string(&[rig.s(&rig.ws.join("inside.txt")), rig.s(&rig.ws.join("sub"))]).expect("json");
    check_wants(&r, &[Want::Path("paths")], &q("paths", &inside), None).expect("a list of workspace paths is its elements, not one path");
    assert_eq!(check_wants(&r, &[Want::Absent("command")], &q("command", "sh -c id"), None), Err(Category::RunCommand));
    check_wants(&r, &[Want::Absent("command")], &q("command", " "), None).expect("an empty command is no command");
    let m = Scoped { username: "mia".into(), role: Role::Member };
    assert_eq!(head("/cli/clone/unpack", Some(&m)), Head::Refuse(Category::RegisterWorkspace));
}

#[test]
fn numbers_are_read_as_text_and_admin_routes_are_refused() {
    let rig = Rig::new();
    let r = rig.reach();
    let body = serde_json::json!({ "cwd": 123 });
    assert_eq!(check_wants(&r, &[Want::Path("cwd")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "a number is the relative path it becomes");
    let body = serde_json::json!({ "paths": [rig.s(&rig.ws.join("inside.txt")), 7] });
    assert_eq!(check_wants(&r, &[Want::Path("paths")], &HashMap::new(), Some(&body)), Err(Category::OutsideWorkspace), "a number in a list too");
    let m = Scoped { username: "mia".into(), role: Role::Member };
    for p in ["/cli/workspaces/create", "/cli/workspace/remove", "/cli/projects/delete", "/cli/vault/doctor"] {
        assert_eq!(head(p, Some(&m)), Head::Refuse(Category::AdminOnly), "{p}");
        assert_eq!(head(p, None), Head::Pass, "{p}: Admin and Owner as before");
    }
    assert_eq!(head("/cli/onboarding/adopt", Some(&m)), Head::Check(&[Want::Path("source")]));
}

#[cfg(unix)]
#[test]
fn a_file_with_a_second_name_is_refused() {
    let rig = Rig::new();
    std::fs::hard_link(rig.home.join(".k2").join("token"), rig.ws.join("token-copy")).expect("hard link");
    assert_eq!(rig.reach().check(&rig.s(&rig.ws.join("token-copy"))), Err(Category::HardLink));
    rig.reach().check(&rig.s(&rig.ws.join("inside.txt"))).expect("one name");
}

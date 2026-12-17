//! Which launch block wakes the main session: a person, the main session
//! and K2 use the role file as it is; a sidecar or heartbeat the block the
//! main session last started with.

use super::*;
use crate::caller_workspace::{with_request_principal, with_request_session};
use crate::session_token::HookPrincipal;

struct Ws {
    _home: crate::test_support::TempHome,
    _rt: tokio::runtime::Runtime,
    id: String,
    path: String,
}

fn ws() -> Ws {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio");
    let id = uuid::Uuid::new_v4().to_string();
    let dir = home.path().join("bot");
    std::fs::create_dir_all(dir.join(".k2/agent")).unwrap();
    let path = dunce::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
    k2_core::db::shared()
        .lock()
        .execute("INSERT INTO projects (id, name, path, handle, agent_mode, agent_enabled) VALUES (?1, 'bot', ?2, ?1, 'custom', 1)", rusqlite::params![id, path])
        .expect("project");
    Ws { _home: home, _rt: rt, id, path }
}

impl Ws {
    fn role(&self, launch: &str) {
        std::fs::write(std::path::Path::new(&self.path).join(".k2/agent/ROLE.md"), format!("---\nname: bot\ntype: custom\n{launch}---\n# bot\n")).unwrap();
    }

    fn command(&self) -> Option<String> {
        self.start().profile.command
    }

    fn start(&self) -> Start {
        for_start(&self.id, &self.path, "bot").expect("a start")
    }

    /// Run `f` as the session under `key` (a live one, registered for it).
    fn as_session<R>(&self, key: &str, f: impl FnOnce() -> R) -> R {
        let _rt = self._rt.enter();
        let s = k2_core::test_env::spawn_plain_pty(k2_core::terminal::DaemonPtyConfig { program: Some("cat".into()), ..Default::default() }).expect("pty");
        let sid = s.session_id.to_string();
        crate::v2_session_map::register(key.to_string(), s.clone());
        let me = HookPrincipal { workspace_uuid: self.id.clone(), agent_address: "bot".into() };
        let r = with_request_principal(Some(me), || with_request_session(&sid, f));
        crate::v2_session_map::unregister(key);
        s.kill();
        r
    }
}

/// Run `f` for a request that carries the owner's credential.
fn as_person<R>(f: impl FnOnce() -> R) -> R {
    k2_core::hook_config::set_token("role-launch-owner".into());
    k2_core::terminal::write_floor::with_credential(Some("role-launch-owner".into()), f)
}

const ONE: &str = "launch:\n  command: one\n";
const TWO: &str = "launch:\n  command: two\n  env:\n    A: b\n";

#[test]
fn a_sidecar_wakes_the_main_session_with_the_block_it_last_started_with() {
    let w = ws();
    let (side, hb) = (format!("tab-{}", uuid::Uuid::new_v4()), format!("{}:hb:daily", w.id));
    w.role(ONE);
    assert!(!as_person(|| started(&w.id, &w.path)), "the first record");
    w.role(TWO);
    for key in [&side, &hb] {
        let s = w.as_session(key, || w.start());
        assert_eq!((s.profile.command.as_deref(), s.held_back), (Some("one"), true), "{key}");
        assert!(w.as_session(key, || started(&w.id, &w.path)), "changed, and not recorded");
    }
    // A person, K2, and the main session: the role file as it is. K2's own
    // start records nothing new.
    assert_eq!(w.command().as_deref(), Some("two"));
    assert!(started(&w.id, &w.path));
    assert!(w.as_session(&side, || w.start()).held_back);
    let main = w.as_session(&w.id, || w.start());
    assert_eq!((main.profile.command.as_deref(), main.held_back), (Some("two"), false));
    assert!(as_person(|| started(&w.id, &w.path)), "recorded by a person's start");
    let s = w.as_session(&side, || w.start());
    assert_eq!((s.profile.command.as_deref(), s.held_back), (Some("two"), false), "now it is the last one");
    assert!(!s.profile.env_owner_set, "a recorded block is still the role file's");
}

/// "No block" is recorded too: one added later waits for a person's start,
/// and the rest of the role file never matters.
#[test]
fn a_block_added_later_waits_and_the_rest_of_the_role_file_doesnt_matter() {
    let w = ws();
    w.role("");
    as_person(|| started(&w.id, &w.path));
    let side = format!("tab-{}", uuid::Uuid::new_v4());
    w.role("role: someone new\n");
    assert!(!w.as_session(&side, || w.start()).held_back);
    w.role(ONE);
    let s = w.as_session(&side, || w.start());
    assert!(s.held_back && s.profile.command.as_deref() != Some("one") && s.profile.env_owner_set, "the preset: {:?}", s.profile);
}

/// Nothing recorded yet: the block as it is starts. Only the main session's
/// own start, or a person's, makes the first record.
#[test]
fn with_nothing_recorded_a_sidecars_start_records_nothing() {
    let w = ws();
    let (side, hb) = (format!("tab-{}", uuid::Uuid::new_v4()), format!("{}:hb:daily", w.id));
    w.role(ONE);
    for key in [&side, &hb] {
        let s = w.as_session(key, || {
            let s = w.start();
            assert!(!started(&w.id, &w.path), "nothing to compare with");
            s
        });
        assert_eq!((s.profile.command.as_deref(), s.held_back), (Some("one"), false), "{key}");
        assert!(!file().exists() && recorded(&w.id).is_none(), "{key}");
    }
    let them = HookPrincipal { workspace_uuid: "other".into(), agent_address: "x".into() };
    with_request_principal(Some(them), || started(&w.id, &w.path));
    started(&w.id, &w.path);
    assert!(recorded(&w.id).is_none(), "nor another workspace's, nor the server's");
    w.role(TWO);
    w.as_session(&w.id, || started(&w.id, &w.path));
    w.role(ONE);
    assert_eq!(w.as_session(&side, || w.command()).as_deref(), Some("two"), "the main session's own start is the record");
}

/// A passport whose session can't be told is a sidecar's, never the main
/// session's; another workspace's agent isn't this workspace's session.
#[test]
fn an_unknown_session_is_never_the_main_one() {
    let w = ws();
    let me = HookPrincipal { workspace_uuid: w.id.clone(), agent_address: "bot".into() };
    assert_eq!(with_request_principal(Some(me), || asker(&w.id)), Asker::OtherSession);
    let them = HookPrincipal { workspace_uuid: "other".into(), agent_address: "x".into() };
    assert_eq!(with_request_principal(Some(them), || asker(&w.id)), Asker::OtherWorkspace);
    assert_eq!(asker(&w.id), Asker::Server);
    assert_eq!(as_person(|| asker(&w.id)), Asker::Person);
}

/// A fenced agent's block starts it inside its project; an unfenced one's
/// wherever the block says.
#[cfg(unix)]
#[test]
fn a_fenced_agent_starts_inside_its_project() {
    let w = ws();
    let inside = std::path::Path::new(&w.path).join("app");
    std::fs::create_dir_all(&inside).unwrap();
    let fence = |mode: &str| {
        k2_core::db::shared().lock().execute("UPDATE projects SET isolation_mode = ?1 WHERE id = ?2", rusqlite::params![mode, w.id]).expect("mode");
    };
    let start = |cwd: &str| {
        w.role(&format!("launch:\n  command: one\n  cwd: \"{cwd}\"\n"));
        let s = w.start();
        (crate::canonical_session::launch_request_for("bot", &w.id, &w.path, &s.profile).cwd, s.cwd_left_out)
    };
    let at = |p: &std::path::Path| p.to_string_lossy().into_owned();
    fence("off");
    assert_eq!(start("/tmp"), ("/tmp".to_string(), false));
    fence("fence");
    assert_eq!(start("app"), (at(&inside), false));
    for out in ["/tmp", "~", "..", "missing"] {
        assert_eq!(start(out), (w.path.clone(), true), "{out}");
    }
}

/// One door: no other file of this crate starts a session from a role
/// file's launch block.
#[test]
fn every_start_from_a_role_file_goes_through_here() {
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    assert!(files.len() > 300);
    let mut users = Vec::new();
    for f in files {
        let rel = f.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
        let text = std::fs::read_to_string(&f).unwrap();
        if !rel.ends_with("_tests.rs") && ["resolve_launch_profile(", "load_launch_profile(", "load_agent_config("].iter().any(|n| text.contains(n)) {
            users.push(rel);
        }
    }
    users.sort();
    // server_refs only lists the vault references a block names.
    assert_eq!(users, ["role_launch.rs", "vault/server_refs.rs"]);
}

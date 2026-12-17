//! What a fence's view takes by name ([`given_names`]): the server's login
//! `PATH`, and what a person or K2's login step set for the session. The
//! session's own environment decides nothing.

use super::*;

struct Place {
    root: PathBuf,
    home: PathBuf,
    k2: PathBuf,
    ws: PathBuf,
    other: PathBuf,
    tmp: PathBuf,
}

impl Place {
    fn new(tag: &str) -> Place {
        let root = canon(&std::env::temp_dir()).join(format!("k2-given-{tag}-{}", uuid::Uuid::new_v4().simple()));
        let home = root.join("home");
        let p = Place { k2: home.join(".k2"), ws: home.join("ws/A"), other: home.join("ws/B"), tmp: root.join("tmp"), home, root };
        for d in [&p.k2, &p.ws, &p.other, &p.tmp] {
            std::fs::create_dir_all(d).unwrap();
        }
        p
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let d = self.home.join(rel);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn given(&self, session: &[(&str, String)], set_for: &[(&str, String)], server: &Path) -> Result<BTreeMap<String, String>, String> {
        given_names(&names(session), &names(set_for), &s(server), &self.home, &self.ws)
    }

    fn view(&self, given: &BTreeMap<String, String>) -> FenceView {
        let workspaces = [self.ws.clone(), self.other.clone()];
        let i = ViewInputs { home: &self.home, k2_home: &self.k2, workspace: &self.ws, tmp_dir: &self.tmp, given, own_secrets: None, launchers: &[], workspaces: Some(&workspaces) };
        default_view_in(&i, &[]).expect("the view")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn names(v: &[(&str, String)]) -> BTreeMap<String, String> {
    v.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

fn opens(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().chain(&v.ro).any(|r| p.starts_with(r))
}

/// The view is the same whatever the session's `PATH` says: the server's
/// login `PATH` opens its folders, the session's opens none.
#[test]
fn a_fence_view_never_depends_on_the_sessions_path() {
    let p = Place::new("path");
    let (tools, notes) = (p.dir("tools/bin"), p.dir("notes"));
    let plain = p.view(&p.given(&[], &[], &tools).unwrap());
    let session = p.view(&p.given(&[("PATH", s(&notes))], &[], &tools).unwrap());
    assert_eq!(plain, session);
    assert!(opens(&session, &tools) && !opens(&session, &notes), "{:?}", session.ro);
}

/// A `PATH` a person set for the session opens its folders, read-only.
#[test]
fn a_persons_path_opens_its_folders() {
    let p = Place::new("person");
    let (tools, mine) = (p.dir("tools/bin"), p.dir("my-tools"));
    let v = p.view(&p.given(&[("PATH", s(&mine))], &[("PATH", s(&mine))], &tools).unwrap());
    assert!(opens(&v, &tools) && v.ro.contains(&s(&canon(&mine))), "{:?}", v.ro);
    assert!(!v.rw.contains(&s(&canon(&mine))));
}

/// No `PATH` opens a folder of K2's homes, of another workspace, or one
/// that holds either; the home's own program folders stay open.
#[test]
fn no_path_opens_k2s_home_or_another_workspace() {
    let p = Place::new("never");
    let tools = p.dir(".local/bin");
    let closed = [p.dir(".k2/agents/x"), p.dir(".k5/agents/x"), p.dir("ws/B/bin"), p.other.clone(), p.home.join("ws"), p.home.clone(), p.dir(".ssh")];
    let path = closed.iter().map(|d| s(d)).collect::<Vec<_>>().join(":");
    let v = p.view(&p.given(&[], &[("PATH", path.clone())], Path::new(&path)).unwrap());
    for d in &closed {
        assert!(!opens(&v, d), "{} is open: {:?}", d.display(), v.ro);
    }
    assert!(opens(&v, &tools));
    // A workspace registered at the home itself closes none of them.
    let workspaces = [p.home.clone()];
    let given = p.given(&[], &[], &p.dir("tools/bin")).unwrap();
    let i = ViewInputs { home: &p.home, k2_home: &p.k2, workspace: &p.ws, tmp_dir: &p.tmp, given: &given, own_secrets: None, launchers: &[], workspaces: Some(&workspaces) };
    let dirs = program_dirs(&i, &[]);
    assert!(dirs.contains(&canon(&tools)) && dirs.contains(&canon(&p.home.join("tools/bin"))), "{dirs:?}");
}

/// A login home the session names counts only when it was given to it, is
/// the tool's own, or lies in its workspace (open already, so not given).
#[test]
fn a_login_home_counts_only_when_it_was_given() {
    let p = Place::new("login");
    let slot = p.dir(".k2/llm-accounts/codex/acct-1");
    let tool = p.dir(".codex");
    let own = p.dir("ws/A/codex-home");
    let none = Path::new("");
    let var = |d: &Path| [("CODEX_HOME", s(d))];
    let e = p.given(&var(&slot), &[], none).expect_err("a slot nobody gave it");
    assert!(e.contains("CODEX_HOME") && e.contains("wasn't given") && e.contains("take CODEX_HOME out"), "{e}");
    assert_eq!(p.given(&var(&slot), &var(&slot), none).unwrap().get("CODEX_HOME"), Some(&s(&slot)));
    assert!(opens(&p.view(&p.given(&var(&slot), &var(&slot), none).unwrap()), &p.dir(".k2/llm-accounts/codex/acct-1/sessions")));
    assert!(p.given(&var(&slot), &var(&tool), none).is_err(), "given another one");
    assert_eq!(p.given(&var(&tool), &[], none).unwrap().get("CODEX_HOME"), Some(&s(&tool)));
    assert_eq!(p.given(&var(&own), &[], none).unwrap().get("CODEX_HOME"), None);
    assert_eq!(p.given(&[], &var(&slot), none).unwrap().get("CODEX_HOME"), None, "the session doesn't run on it");
}

/// The wrapped start asks for the given names, never the session's
/// environment, and the launchers are found on the given `PATH`.
#[test]
fn the_wrapped_start_builds_its_view_from_given_names() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agent_cgroup.rs")).unwrap();
    let body = &src[src.find("pub fn wrap_with(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let given = body.find("let given = crate::agent_fence::given_names(&env, &iso.given, &server_path, &home, ws)?;").expect("the given names");
    assert!(body.find("let path = given.get(\"PATH\")").expect("the launchers' PATH") > given);
    assert_eq!(body.matches("given: &given,").count(), 1);
}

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
    let chats = p.dir(".k2/llm-accounts/codex/acct-1/sessions");
    let tool = p.dir(".codex");
    let own = p.dir("ws/A/codex-home");
    let none = Path::new("");
    let var = |d: &Path| [("CODEX_HOME", s(d))];
    let e = p.given(&var(&slot), &[], none).expect_err("a slot nobody gave it");
    assert!(e.contains("CODEX_HOME") && e.contains("wasn't given") && e.contains("take CODEX_HOME out"), "{e}");
    assert_eq!(p.given(&var(&slot), &var(&slot), none).unwrap().get("CODEX_HOME"), Some(&s(&slot)));
    assert!(opens(&p.view(&p.given(&var(&slot), &var(&slot), none).unwrap()), &chats));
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
    assert!(body.contains("agent_fence::installed_launcher(n, path)"));
}

/// Does a start naming `named` open Gemini's home, with `path` given?
#[cfg(unix)]
fn opens_gemini(p: &Place, named: &str, path: &str) -> bool {
    let launchers: Vec<PathBuf> = installed_launcher(named, path).into_iter().collect();
    let given = BTreeMap::new();
    let i = ViewInputs { home: &p.home, k2_home: &p.k2, workspace: &p.ws, tmp_dir: &p.tmp, given: &given, own_secrets: None, launchers: &launchers, workspaces: Some(&[]) };
    opens(&default_view_in(&i, &[]).unwrap(), &p.dir(".gemini"))
}

#[cfg(unix)]
fn program(f: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(f, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn link(from: &Path, to: &Path) {
    std::fs::create_dir_all(from.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(to, from).unwrap();
}

/// A file or link in a folder a session writes never counts as an installed
/// program, wherever it leads and whether or not a `PATH` names that folder.
#[cfg(unix)]
#[test]
fn a_program_in_a_writable_folder_is_never_an_installed_one() {
    let p = Place::new("named");
    let bin = p.dir(".local/bin");
    program(&bin.join("gemini"));
    for (n, own) in [p.ws.join("bin"), p.tmp.join("x"), p.home.join(".npm/x"), fence_cache_dir(&p.tmp).join("x")].into_iter().enumerate() {
        let (file, shell, real) = (own.join("gemini"), own.join("sh/gemini"), own.join("real/gemini"));
        program(&file);
        link(&shell, Path::new("/bin/sh"));
        link(&real, &bin.join("gemini"));
        for f in [&file, &shell, &real] {
            assert_eq!(installed_launcher(&s(f), &s(&bin)), None, "{}", f.display());
            assert!(!opens_gemini(&p, &s(f), &s(&bin)), "{}", f.display());
            let named = s(f.parent().unwrap());
            assert!(!opens_gemini(&p, &s(f), &named) && !opens_gemini(&p, "gemini", &named), "{n}: on a PATH: {}", f.display());
        }
    }
    // The shared memory folder is every session's.
    #[cfg(target_os = "linux")]
    {
        let dir = Path::new("/dev/shm").join(format!("k2-named-{}", uuid::Uuid::new_v4().simple()));
        link(&dir.join("gemini"), Path::new("/bin/sh"));
        let (f, on) = (s(&dir.join("gemini")), s(&dir));
        let got = (installed_launcher(&f, &s(&bin)), opens_gemini(&p, &f, &on));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, (None, false));
    }
    // Not through `..`.
    let up = format!("{}/../bin/gemini", bin.display());
    assert_eq!(installed_launcher(&up, &s(&bin)), None);
    // Nor by a relative path, also to a file that is there, in a folder on
    // the PATH (a test runs in its crate's folder).
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    assert!(Path::new("src/lib.rs").is_file());
    assert_eq!(installed_launcher("src/lib.rs", &s(&here)), None);
    assert!(installed_launcher(&s(&here.join("lib.rs")), &s(&here)).is_some(), "the same file by its whole path");
}

/// Every honest install counts, named or by its path: each is a link in its
/// own program folder to the real file elsewhere.
#[cfg(unix)]
#[test]
fn an_installed_program_counts_wherever_its_installer_put_it() {
    let p = Place::new("installs");
    for (folder, real) in [
        (".local/bin", ".local/share/{}/versions/1.2.3"),
        (".nvm/versions/node/v22.1.0/bin", ".nvm/versions/node/v22.1.0/lib/node_modules/{}/cli.js"),
        (".bun/bin", ".bun/install/global/node_modules/{}/cli.js"),
        (".local/share/pnpm", ".local/share/pnpm/global/5/node_modules/{}/cli.js"),
        ("homebrew/bin", "homebrew/Cellar/{}/1.2.3/bin/run"),
    ] {
        let bin = p.dir(folder);
        // Another install of the same name may come first on the PATH.
        let first = p.dir("first/bin");
        let path = format!("{}:{}:/usr/bin", first.display(), bin.display());
        for name in ["claude", "codex", "grok", "gemini"] {
            let file = p.home.join(real.replace("{}", name));
            program(&file);
            link(&bin.join(name), &file);
            assert_eq!(installed_launcher(name, &path), Some(bin.join(name)), "{folder} {name}");
            program(&first.join(name));
            assert_eq!(installed_launcher(&s(&bin.join(name)), &path), Some(bin.join(name)), "{folder} {name} by its path");
            std::fs::remove_file(first.join(name)).unwrap();
        }
        assert!(opens_gemini(&p, "gemini", &path) && opens_gemini(&p, &s(&bin.join("gemini")), &path), "{folder}");
    }
    // A system folder's program counts by its path alone.
    assert_eq!(installed_launcher("/bin/sh", ""), Some(PathBuf::from("/bin/sh")));
    assert!(!opens_gemini(&p, "gemini", "/nonexistent"), "not installed at all");
}

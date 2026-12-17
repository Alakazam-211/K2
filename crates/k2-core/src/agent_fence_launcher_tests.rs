//! A fenced session's harness launcher that links into its own install
//! under `$HOME` (Claude Code's native installer: `~/.local/bin/claude` →
//! `~/.local/share/claude/versions/<v>`): that install, and only it, is
//! opened read-only ([`launcher_roots`]). 0.46.19 field report: every
//! fenced session exited 127 three milliseconds after it started.

use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

/// A scratch box: `<root>/<home_rel>` as the home, its `.k2`, a workspace
/// and the agent's temp dir. Returns (root, home, k2, ws, tmp).
fn scratch(tag: &str, home_rel: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    scratch_in(&std::env::temp_dir(), tag, home_rel)
}

fn scratch_in(base: &Path, tag: &str, home_rel: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(base).unwrap();
    let root = canon(base).join(format!("k2-launch-{tag}-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join(home_rel);
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &home.join(".local/bin"), &home.join(".ssh"), &home.join(".config/gh"), &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    (root, home, k2, ws, tmp)
}

/// An executable script at `p` (its folders made).
fn script(p: &Path, body: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn view_with(home: &Path, k2: &Path, ws: &Path, tmp: &Path, launchers: &[PathBuf]) -> FenceView {
    let env = BTreeMap::new();
    let i = ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: &env, own_secrets: None, launchers, workspaces: None };
    default_view_in(&i, &[]).expect("the fenced view")
}

fn roots_for(home: &Path, k2: &Path, ws: &Path, tmp: &Path, launchers: &[PathBuf]) -> Vec<PathBuf> {
    let env = BTreeMap::new();
    let base = ViewInputs { home, k2_home: k2, workspace: ws, tmp_dir: tmp, given: &env, own_secrets: None, launchers: &[], workspaces: None };
    let v = default_view_in(&base, &[]).expect("the fenced view");
    launcher_roots(&ViewInputs { launchers, ..base }, &v, &[])
}

/// The rules under the home folder (stable: the carve of the shared temp
/// folder lists other tests' folders too, which come and go).
fn home_rules(v: &FenceView, home: &Path) -> (Vec<String>, Vec<String>) {
    let h = canon(home);
    let keep = |xs: &[String]| -> Vec<String> {
        let mut out: Vec<String> = xs.iter().filter(|r| Path::new(r).starts_with(&h)).cloned().collect();
        out.sort();
        out
    };
    (keep(&v.ro), keep(&v.rw))
}

fn covers(rules: &[String], p: &Path) -> bool {
    rules.iter().any(|r| p.starts_with(r))
}

#[test]
fn a_launcher_linking_into_its_versions_folder_opens_that_version_read_only() {
    let (root, home, k2, ws, tmp) = scratch("ver", "home");
    let version = home.join(".local/share/claude/versions/9.9.9");
    script(&version, "exit 42");
    script(&home.join(".local/share/claude/versions/9.9.8"), "exit 41");
    let launcher = home.join(".local/bin/claude");
    symlink(&version, &launcher).unwrap();
    let real = canon(&version);

    // Without the launcher, the version is outside the view (the 127).
    let before = view_with(&home, &k2, &ws, &tmp, &[]);
    assert!(!covers(&before.ro, &real) && !covers(&before.rw, &real), "the version starts outside the view: {:?}", before.ro);

    let v = view_with(&home, &k2, &ws, &tmp, std::slice::from_ref(&launcher));
    assert!(v.ro.contains(&s(&real)), "the version the launcher links to is read-only in the view: {:?}", v.ro);
    assert!(!covers(&v.rw, &real), "and never writable: {:?}", v.rw);
    for wider in [home.join(".local/share/claude/versions"), home.join(".local/share/claude"), home.join(".local/share"), home.join(".local/share/claude/versions/9.9.8")] {
        assert!(!v.ro.contains(&s(&canon(&wider))), "only that version, not {}: {:?}", wider.display(), v.ro);
    }
    // Exactly one rule more than the view without it.
    let (ro_before, rw_before) = home_rules(&before, &home);
    let (ro_after, rw_after) = home_rules(&v, &home);
    assert_eq!(rw_after, rw_before, "nothing writable is added");
    let added: Vec<&String> = ro_after.iter().filter(|r| !ro_before.contains(r)).collect();
    assert_eq!(added, vec![&s(&real)], "one read-only rule, the version");
    // The logged line names the folder added, by path.
    let note = launcher_note(&real);
    assert!(note.contains(&s(&real)) && note.contains("read-only"), "{note}");
    // A short chain of links (within the cap) ends at the same version.
    let hop = home.join(".local/share/claude/current");
    symlink(&version, &hop).unwrap();
    let chained = home.join(".local/bin/codex");
    symlink(&hop, &chained).unwrap();
    assert_eq!(roots_for(&home, &k2, &ws, &tmp, &[chained]), vec![real.clone()]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_launcher_into_an_npm_package_opens_that_package_read_only() {
    let (root, home, k2, ws, tmp) = scratch("npm", "home");
    // npm's global prefix at ~/.local (not a program folder of its own: the
    // package is what opens). Bun's folder is one (HOME_PROGRAMS), already
    // read-only as a whole.
    let pkg = home.join(".local/lib/node_modules/@openai/codex");
    std::fs::create_dir_all(pkg.join("vendor")).unwrap();
    std::fs::write(pkg.join("package.json"), "{}").unwrap();
    script(&pkg.join("bin/codex.js"), "exit 42");
    symlink("../lib/node_modules/@openai/codex/bin/codex.js", home.join(".local/bin/codex")).unwrap();
    assert_eq!(roots_for(&home, &k2, &ws, &tmp, &[home.join(".local/bin/codex")]), vec![canon(&pkg)], "the package, not the whole node_modules");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn launchers_that_must_not_widen_the_fence_add_nothing() {
    let (root, home, k2, ws, tmp) = scratch("no", "home");
    let base = view_with(&home, &k2, &ws, &tmp, &[]);
    let mut cases: Vec<(&str, PathBuf)> = Vec::new();
    // A plain file (no link): nothing new.
    script(&home.join(".local/bin/claude"), "exit 42");
    cases.push(("a launcher that is no link", home.join(".local/bin/claude")));
    // Into ~/.ssh and into ~/.k2.
    script(&home.join(".ssh/versions/1/codex"), "exit 42");
    symlink(home.join(".ssh/versions/1/codex"), home.join(".local/bin/codex")).unwrap();
    cases.push(("a target under ~/.ssh", home.join(".local/bin/codex")));
    script(&k2.join("tools/versions/1"), "exit 42");
    symlink(k2.join("tools/versions/1"), home.join(".local/bin/gemini")).unwrap();
    cases.push(("a target under ~/.k2", home.join(".local/bin/gemini")));
    // Outside the home folder.
    script(&root.join("outside/versions/1"), "exit 42");
    symlink(root.join("outside/versions/1"), home.join(".local/bin/grok")).unwrap();
    cases.push(("a target outside $HOME", home.join(".local/bin/grok")));
    // A launcher outside the toolchain folders (in the agent's workspace).
    script(&home.join(".local/share/x/versions/1"), "exit 42");
    symlink(home.join(".local/share/x/versions/1"), ws.join("opencode")).unwrap();
    cases.push(("a launcher in the workspace", ws.join("opencode")));
    // A chain through the agent's own (writable) workspace.
    symlink(home.join(".local/share/x/versions/1"), ws.join("hop")).unwrap();
    symlink(ws.join("hop"), home.join(".local/bin/goose")).unwrap();
    cases.push(("a chain through the workspace", home.join(".local/bin/goose")));
    // Not an agent CLI.
    symlink(home.join(".local/share/x/versions/1"), home.join(".local/bin/notes")).unwrap();
    cases.push(("not a harness", home.join(".local/bin/notes")));
    // A chain longer than the cap.
    let target = home.join(".local/share/y/versions/1");
    script(&target, "exit 42");
    let mut prev = target.clone();
    for n in 0..LAUNCHER_MAX_HOPS {
        let link = home.join(format!(".local/share/y/l{n}"));
        symlink(&prev, &link).unwrap();
        prev = link;
    }
    symlink(&prev, home.join(".local/bin/aider")).unwrap();
    assert!(resolve_links_no_follow(&home.join(".local/bin/aider"), LAUNCHER_MAX_HOPS).unwrap_err().contains("more than"));
    assert!(resolve_links_no_follow(&prev, LAUNCHER_MAX_HOPS).is_ok(), "exactly the cap still resolves");
    cases.push(("a chain longer than the cap", home.join(".local/bin/aider")));

    for (what, l) in &cases {
        assert!(roots_for(&home, &k2, &ws, &tmp, std::slice::from_ref(l)).is_empty(), "{what}: nothing added");
        let v = view_with(&home, &k2, &ws, &tmp, std::slice::from_ref(l));
        assert_eq!(home_rules(&v, &home), home_rules(&base, &home), "{what}: the view is unchanged");
    }
    let all: Vec<PathBuf> = cases.iter().map(|c| c.1.clone()).collect();
    assert!(roots_for(&home, &k2, &ws, &tmp, &all).is_empty(), "all at once: nothing added");
    let _ = std::fs::remove_dir_all(&root);
}

/// An install that would be the home folder, or a folder holding a path
/// the fence never opens, adds nothing.
#[test]
fn an_install_that_is_the_home_or_holds_a_denied_path_adds_nothing() {
    // The home folder sits in a `versions` folder: the nearest install
    // folder for `~/tool/claude` is the home itself.
    let (root, home, k2, ws, tmp) = scratch("home", "versions/h");
    script(&home.join("tool/claude"), "exit 42");
    symlink(home.join("tool/claude"), home.join(".local/bin/claude")).unwrap();
    assert_eq!(install_root(&canon(&home.join("tool/claude")), &canon(&home)), canon(&home), "the setup reaches the home");
    assert!(roots_for(&home, &k2, &ws, &tmp, &[home.join(".local/bin/claude")]).is_empty(), "the home folder is never added");
    let _ = std::fs::remove_dir_all(&root);

    // The home folder is named `versions`: the install folder for
    // `~/.config/claude-x/claude` is `~/.config`, which holds ~/.config/gh.
    let (root, home, k2, ws, tmp) = scratch("parent", "versions");
    script(&home.join(".config/claude-x/claude"), "exit 42");
    symlink(home.join(".config/claude-x/claude"), home.join(".local/bin/claude")).unwrap();
    assert_eq!(install_root(&canon(&home.join(".config/claude-x/claude")), &canon(&home)), canon(&home.join(".config")));
    assert!(roots_for(&home, &k2, &ws, &tmp, &[home.join(".local/bin/claude")]).is_empty(), "a parent of ~/.config/gh is never added");

    // The check itself.
    let h = canon(&home);
    let never = vec![h.join(".local/share/keyrings"), h.join(".ssh"), h.join(".k2")];
    assert!(launcher_root_refusal(&h, &h, &never).is_some(), "the home folder");
    assert!(launcher_root_refusal(&h.join(".local/share"), &h, &never).is_some(), "a parent of ~/.local/share/keyrings");
    assert!(launcher_root_refusal(&h.join(".ssh/x"), &h, &never).is_some(), "inside ~/.ssh");
    assert!(launcher_root_refusal(Path::new("/opt/claude"), &h, &never).is_some(), "outside the home");
    assert_eq!(launcher_root_refusal(&h.join(".local/share/claude/versions/9.9.9"), &h, &never), None);
    let _ = std::fs::remove_dir_all(&root);
}

/// The harness a session runs, as `wrap` reads it from the spawn.
#[test]
fn the_session_harness_is_its_program_or_named_in_its_shell_script() {
    use crate::terminal::agent_spawn_guard::agent_clis_run;
    let none: Vec<String> = Vec::new();
    assert_eq!(agent_clis_run("claude", &none), vec!["claude"]);
    assert_eq!(agent_clis_run("/home/k2/.local/bin/claude", &none), vec!["/home/k2/.local/bin/claude"]);
    let lc = vec!["-lc".to_string(), "claude --resume abc".to_string()];
    assert_eq!(agent_clis_run("/bin/zsh", &lc), vec!["claude"]);
    assert!(agent_clis_run("/bin/zsh", &none).is_empty(), "a plain shell runs no harness");
    assert!(agent_clis_run("vim", &none).is_empty());
}

/// On a real kernel: a process fenced with the view runs the symlinked
/// launcher, and can't write it; with the view built without the launcher
/// (the bite) the exec fails as the field report's did.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_fenced_process_runs_a_symlinked_launcher_on_a_real_kernel() {
    const VIEW: &str = "K2_TEST_LAUNCHER_FENCE_VIEW";
    const EXEC: &str = "K2_TEST_LAUNCHER_FENCE_EXEC";
    if let (Ok(view), Ok(exec)) = (std::env::var(VIEW), std::env::var(EXEC)) {
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        apply_fence(&view).expect("the fence applies");
        let code = match std::process::Command::new(&exec).status() {
            Ok(st) => st.code().unwrap_or(-1),
            Err(e) => {
                eprintln!("exec {exec}: {e}");
                127
            }
        };
        std::process::exit(code);
    }
    landlock_abi().expect("this kernel has Landlock");
    // Not in the temp folder: a sandbox (K2 Compute's jobs) may mount the
    // job's temp folder at /tmp too, where the /tmp system rule would open
    // the scratch home under another name. The build's target folder.
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-launcher-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "ll", "home");
    let version = home.join(".local/share/claude/versions/9.9.9");
    // Exit 42 when it ran and couldn't write its own file; 3 if it could.
    // (In a subshell: a failed redirection on `:`, a special built-in,
    // ends a POSIX shell with 2.)
    script(&version, "if (: > \"$0\") 2>/dev/null; then exit 3; fi\nexit 42");
    let launcher = home.join(".local/bin/claude");
    symlink(&version, &launcher).unwrap();
    let run = |view: &FenceView| -> i32 {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "agent_fence::launcher_tests::a_fenced_process_runs_a_symlinked_launcher_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
            .env(VIEW, serde_json::to_string(view).unwrap())
            .env(EXEC, &launcher)
            .output()
            .expect("the child runs");
        eprintln!("child: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        out.status.code().expect("the child exited")
    };
    let with = view_with(&home, &k2, &ws, &tmp, std::slice::from_ref(&launcher));
    assert_eq!(run(&with), 42, "the fenced process runs the launcher and can't write its file");
    let without = view_with(&home, &k2, &ws, &tmp, &[]);
    let code = run(&without);
    let mounts: String = std::fs::read_to_string("/proc/self/mountinfo")
        .unwrap_or_default()
        .lines()
        .filter(|l| l.split(' ').nth(4).is_some_and(|m| m == "/tmp" || m == "/var" || m.starts_with("/var/lib")))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(code != 42 && code != 3 && code != 0, "the bite: without the install in the view the exec fails (got {code}); scratch {}; mounts:\n{mounts}", root.display());
    let _ = std::fs::remove_dir_all(&root);
}

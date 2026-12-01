//! Program folders under `$HOME` ([`HOME_PROGRAMS`] and every `PATH` entry
//! under it) are read-only to a fenced session, and no read-write rule
//! reaches into them: an agent can't swap a program another session runs.

use super::*;

fn scratch_in(base: &Path, tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    std::fs::create_dir_all(base).unwrap();
    let root = canon(base).join(format!("k2-prog-{tag}-{}", uuid::Uuid::new_v4().simple()));
    let home = root.join("home");
    let (k2, ws, tmp) = (home.join(".k2"), home.join("ws/A"), root.join("tmp"));
    for d in [&ws, &tmp, &k2.join("bin")] {
        std::fs::create_dir_all(d).unwrap();
    }
    (root, home, k2, ws, tmp)
}

/// A home with an installed `claude` in ~/.local/bin, cargo and bun
/// installs (bun's cache inside its folder), a `PATH` entry inside the npm
/// cache (a read-write rule) and one in a folder of the person's own.
fn programs_home(home: &Path) -> BTreeMap<String, String> {
    for d in [".local/bin", ".cargo/bin", ".bun/bin", ".bun/install/cache", ".npm/bin", ".npm/_cacache", "tools/bin"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    // The shared build caches the owner's builds run from.
    for d in SHARED_CACHES {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(home.join(".cargo/config.toml"), "[net]\noffline = false\n").unwrap();
    std::fs::write(home.join(".local/bin/claude"), "#!/bin/sh\n").unwrap();
    let path = format!("{}:{}:{}:/usr/bin:/bin", home.join(".local/bin").display(), home.join(".npm/bin").display(), home.join("tools/bin").display());
    BTreeMap::from([("PATH".to_string(), path)])
}

/// The shared build and package caches a fenced session never writes.
const SHARED_CACHES: &[&str] = &[".cargo/registry", ".cargo/git", "go/pkg/mod", ".cache/go-build", ".cache/pip", ".cache/uv", ".cache/yarn", ".cache/pnpm"];

/// A fenced session builds into caches of its own (the fence's environment
/// names them, under its agent's cache folder, which is read-write); the
/// shared ones are read, never written; its CARGO_HOME keeps the owner's
/// cargo config.
#[test]
fn a_fenced_session_builds_into_its_own_caches() {
    let (root, home, k2, ws, tmp) = scratch_in(&std::env::temp_dir(), "cache");
    let env = programs_home(&home);
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, env: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    prepare_harness_homes(&i);
    let v = default_view_in(&i, &[]).expect("the view");
    for d in SHARED_CACHES {
        let p = home.join(d);
        assert!(opens(&v, &p) && !writes(&v, &p), "the shared {d} is read, never written: {:?}", v.rw);
    }
    let cache = fence_cache_dir(&tmp);
    assert!(writes(&v, &cache.join("cargo/registry")), "its own caches are read-write: {:?}", v.rw);
    let mut spec = ExecSpec { v: 1, cgroup: None, wait_cgroup: None, fence: None, unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
    fence_env(&mut spec, &tmp);
    for (var, sub) in FENCE_CACHE_ENV {
        assert_eq!(spec.set.get(*var), Some(&s(&cache.join(sub))), "{var}");
    }
    assert_eq!(canon(&cache.join("cargo/config.toml")), canon(&home.join(".cargo/config.toml")), "its CARGO_HOME keeps the owner's cargo config");
    let _ = std::fs::remove_dir_all(&root);
}

fn opens(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().chain(&v.ro).any(|r| p.starts_with(r))
}

fn writes(v: &FenceView, p: &Path) -> bool {
    let p = canon(p);
    v.rw.iter().any(|r| p.starts_with(r))
}

#[test]
fn program_folders_and_path_entries_are_read_only() {
    let (root, home, k2, ws, tmp) = scratch_in(&std::env::temp_dir(), "view");
    let env = programs_home(&home);
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, env: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    let v = default_view_in(&i, &[]).expect("the view");
    for p in [".local/bin/claude", ".cargo/bin", ".bun/bin", ".bun/install/cache", ".npm/bin", "tools/bin"] {
        let p = home.join(p);
        assert!(opens(&v, &p) && !writes(&v, &p), "{} is read, never written: ro {:?} rw {:?}", p.display(), v.ro, v.rw);
    }
    assert!(writes(&v, &home.join(".npm/_cacache")), "the rest of the npm cache stays read-write: {:?}", v.rw);
    assert!(writes(&v, &ws), "its own workspace stays read-write: {:?}", v.rw);
    let _ = std::fs::remove_dir_all(&root);
}

/// On a real kernel: a fenced process reads and runs ~/.local/bin/claude
/// but can't change it or add a program there, in a `PATH` entry inside
/// the npm cache, in one of the person's own, or in bun's folder.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "applies a real Landlock fence in a child process: run with --ignored on a Linux box with Landlock"]
fn a_fenced_process_cant_change_program_folders_on_a_real_kernel() {
    const VIEW: &str = "K2_TEST_PROG_FENCE_VIEW";
    const OPS: &str = "K2_TEST_PROG_FENCE_OPS";
    const OUT: &str = "K2_TEST_PROG_FENCE_OUT";
    if let (Ok(view), Ok(ops), Ok(out)) = (std::env::var(VIEW), std::env::var(OPS), std::env::var(OUT)) {
        use std::io::Write;
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let ops: Vec<(String, PathBuf)> = serde_json::from_str(&ops).expect("the ops");
        // The results file is opened before the fence (it is outside it).
        let mut f = std::fs::File::create(&out).expect("the results file");
        apply_fence(&view).expect("the fence applies");
        for (kind, p) in ops {
            let r = match kind.as_str() {
                "read" => std::fs::read(&p).map(|_| ()),
                "append" => std::fs::OpenOptions::new().append(true).open(&p).and_then(|mut g| g.write_all(b"x")),
                "create" => std::fs::OpenOptions::new().write(true).create_new(true).open(&p).and_then(|mut g| g.write_all(b"x")),
                other => panic!("op {other}"),
            };
            writeln!(f, "{kind} {} {}", p.display(), r.err().map(|e| format!("{:?}", e.kind())).unwrap_or_else(|| "ok".into())).expect("a result line");
        }
        std::process::exit(0);
    }
    landlock_abi().expect("this kernel has Landlock");
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/k2-prog-fence-tests");
    let (root, home, k2, ws, tmp) = scratch_in(&base, "ll");
    let env = programs_home(&home);
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, env: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    prepare_harness_homes(&i);
    let view = default_view_in(&i, &[]).expect("the view");
    let cache = fence_cache_dir(&tmp);
    let mut ops: Vec<(&str, PathBuf, bool)> = SHARED_CACHES.iter().map(|d| ("create", home.join(d).join("entry"), false)).collect();
    ops.push(("create", cache.join("cargo/entry"), true));
    ops.push(("read", cache.join("cargo/config.toml"), true));
    ops.extend(vec![
        ("read", home.join(".local/bin/claude"), true),
        ("append", home.join(".local/bin/claude"), false),
        ("create", home.join(".local/bin/codex"), false),
        ("create", home.join(".npm/bin/codex"), false),
        ("create", home.join("tools/bin/codex"), false),
        ("create", home.join(".bun/install/cache/pkg"), false),
        ("create", home.join(".npm/_cacache/entry"), true),
    ]);
    let ops_json: Vec<(String, PathBuf)> = ops.iter().map(|(k, p, _)| (k.to_string(), p.clone())).collect();
    let results = root.join("results");
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent_fence::program_tests::a_fenced_process_cant_change_program_folders_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
        .env(VIEW, serde_json::to_string(&view).unwrap())
        .env(OPS, serde_json::to_string(&ops_json).unwrap())
        .env(OUT, &results)
        .output()
        .expect("the child runs");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "the child failed: {said}");
    let text = std::fs::read_to_string(&results).unwrap_or_else(|e| panic!("the child wrote no results ({e}): {said}"));
    eprintln!("fenced child:\n{text}");
    let got: Vec<&str> = text.lines().map(|l| l.rsplit(' ').next().unwrap()).collect();
    assert_eq!(got.len(), ops.len(), "one line per op: {text}");
    for ((kind, p, want_ok), r) in ops.iter().zip(&got) {
        assert_eq!(*r == "ok", *want_ok, "{kind} {}: {r} (want {})", p.display(), if *want_ok { "ok" } else { "refused" });
    }
    assert_eq!(std::fs::read_to_string(home.join(".local/bin/claude")).unwrap(), "#!/bin/sh\n", "~/.local/bin/claude is unchanged");
    let _ = std::fs::remove_dir_all(&root);
}

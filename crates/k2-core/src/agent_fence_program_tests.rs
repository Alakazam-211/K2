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
    // Cargo's credentials, and a config above the workspace holding a token.
    std::fs::write(home.join(".cargo/credentials.toml"), "[registry]\ntoken = \"t\"\n").unwrap();
    std::fs::create_dir_all(home.join("ws/.cargo")).unwrap();
    std::fs::write(home.join("ws/.cargo/config.toml"), "[registries.corp]\ntoken = \"t\"\n").unwrap();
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
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    prepare_harness_homes(&i);
    let v = default_view_in(&i, &[]).expect("the view");
    for d in SHARED_CACHES {
        let p = home.join(d);
        assert!(opens(&v, &p) && !writes(&v, &p), "the shared {d} is read, never written: {:?}", v.rw);
    }
    let cache = fence_cache_dir(&tmp);
    assert!(writes(&v, &cache.join("cargo/registry")), "its own caches are read-write: {:?}", v.rw);
    let mut spec = ExecSpec { v: 1, env: None, degrade: None, cgroup: None, wait_cgroup: None, fence: None, unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
    fence_env(&mut spec, &tmp);
    for (var, sub) in FENCE_CACHE_ENV {
        assert_eq!(spec.set.get(*var), Some(&s(&cache.join(sub))), "{var}");
    }
    assert_eq!(canon(&cache.join("cargo/config.toml")), canon(&home.join(".cargo/config.toml")), "its CARGO_HOME keeps the owner's cargo config");
    let _ = std::fs::remove_dir_all(&root);
}

/// Which Cargo configs a fenced session may read: plain settings yes; a
/// registry token, a credential provider, `[env]`, `[credential-alias]` or a
/// proxy login no (nor one that can't be parsed).
#[test]
fn a_cargo_config_holding_a_secret_is_never_opened() {
    let (root, home, k2, ws, tmp) = scratch_in(&std::env::temp_dir(), "cargocfg");
    let f = root.join("cfg.toml");
    for (body, plain) in [
        ("[net]\noffline = true\n[source.crates-io]\nreplace-with = \"mirror\"\n", true),
        ("[http]\nproxy = \"http://proxy:3128\"\n", true),
        ("[registry]\ntoken = \"t\"\n", false),
        ("[registries.corp]\nindex = \"sparse+https://x\"\ntoken = \"t\"\n", false),
        ("[registries.corp]\ncredential-provider = [\"cargo:token-from-stdout\", \"pass\"]\n", false),
        ("[registry]\nglobal-credential-providers = [\"cargo:token\"]\n", false),
        ("[env]\nAPI_KEY = \"k\"\n", false),
        ("[credential-alias]\nmy = \"x\"\n", false),
        ("[http]\nproxy = \"http://user:pass@proxy:3128\"\n", false),
        ("not = [toml", false),
    ] {
        std::fs::write(&f, body).unwrap();
        assert_eq!(cargo_config_is_plain(&f), plain, "{body}");
    }
    // The log line names the file, why it's closed and the way out.
    for (body, why) in [
        ("[registries.corp]\ntoken = \"t\"\n", "it has a registry token"),
        ("[env]\nAPI_KEY = \"k\"\n", "it has an [env] table"),
        ("[http]\nproxy = \"http://user:pass@proxy:3128\"\n", "its http.proxy carries a login"),
        ("[registry]\nglobal-credential-providers = [\"cargo:token\"]\n", "it names a registry credential provider"),
    ] {
        std::fs::write(&f, body).unwrap();
        assert_eq!(cargo_config_secret(&f), Some(why), "{body}");
        let note = cargo_config_closed_note(&f, why);
        assert!(note.contains(&s(&f)) && note.contains(why) && note.contains("credentials.toml"), "{note}");
    }
    // In the view: the home's plain config, read-only; one above the
    // workspace with a token, and credentials.toml, never.
    std::fs::create_dir_all(home.join(".cargo")).unwrap();
    std::fs::write(home.join(".cargo/config.toml"), "[net]\noffline = true\n").unwrap();
    std::fs::write(home.join(".cargo/credentials.toml"), "[registry]\ntoken = \"t\"\n").unwrap();
    std::fs::create_dir_all(home.join("ws/.cargo")).unwrap();
    std::fs::write(home.join("ws/.cargo/config.toml"), "[registries.corp]\ntoken = \"t\"\n").unwrap();
    let env = BTreeMap::new();
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    let v = default_view_in(&i, &[]).expect("the view");
    assert!(opens(&v, &home.join(".cargo/config.toml")) && !writes(&v, &home.join(".cargo/config.toml")), "the plain home config: {:?}", v.ro);
    assert!(!opens(&v, &home.join(".cargo/credentials.toml")), "credentials.toml: {:?}", v.ro);
    assert!(!opens(&v, &home.join("ws/.cargo/config.toml")), "a config holding a token: {:?}", v.ro);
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
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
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
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    prepare_harness_homes(&i);
    let view = default_view_in(&i, &[]).expect("the view");
    let cache = fence_cache_dir(&tmp);
    let mut ops: Vec<(&str, PathBuf, bool)> = SHARED_CACHES.iter().map(|d| ("create", home.join(d).join("entry"), false)).collect();
    ops.push(("create", cache.join("cargo/entry"), true));
    ops.push(("read", cache.join("cargo/config.toml"), true));
    // Cargo's settings are read; its credentials, and a config holding a
    // token, never.
    ops.push(("read", home.join(".cargo/config.toml"), true));
    ops.push(("append", home.join(".cargo/config.toml"), false));
    ops.push(("read", home.join(".cargo/credentials.toml"), false));
    ops.push(("read", home.join("ws/.cargo/config.toml"), false));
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

/// Every file and folder under `dir` with its size and mtime, sorted (a
/// folder's own listing changes with any entry added or removed).
#[cfg(target_os = "linux")]
fn tree_state(dir: &Path) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        let m = std::fs::symlink_metadata(&p).expect("metadata");
        out.push(format!("{} {} {}", p.display(), m.size(), m.mtime_nsec() + m.mtime() * 1_000_000_000));
        if m.is_dir() {
            out.extend(tree_state(&p));
        }
    }
    out.sort();
    out
}

/// The real `cargo` on `PATH` (the job's toolchain), resolved.
#[cfg(target_os = "linux")]
fn on_path(name: &str) -> PathBuf {
    let path = std::env::var("PATH").expect("PATH");
    path.split(':').map(|d| Path::new(d).join(name)).find(|p| p.is_file()).unwrap_or_else(|| panic!("{name} isn't on PATH"))
}

/// On a real kernel, a real build fenced with the fence's own environment
/// ([`fence_env`]): `cargo build` of a project that fetches a crate from
/// crates.io, and `pip install` of a package into a venv. Both work, and
/// their downloads land in the agent's own caches: the shared ones
/// (`~/.cargo/registry`, `~/.cargo/git`, `~/.cache/pip`) are exactly as
/// before (every entry, size and mtime). Needs the network and a Rust
/// toolchain and python3 with venv on `PATH`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "builds for real under a real Landlock fence (network, cargo, python3): run with --ignored on a Linux box"]
fn a_fenced_build_uses_its_own_caches_on_a_real_kernel() {
    use std::os::unix::process::CommandExt;
    const VIEW: &str = "K2_TEST_BUILD_FENCE_VIEW";
    const ARGV: &str = "K2_TEST_BUILD_ARGV";
    if let (Ok(view), Ok(argv)) = (std::env::var(VIEW), std::env::var(ARGV)) {
        let view: FenceView = serde_json::from_str(&view).expect("the view");
        let argv: Vec<String> = serde_json::from_str(&argv).expect("the argv");
        apply_fence(&view).expect("the fence applies");
        let e = std::process::Command::new(&argv[0]).args(&argv[1..]).env_remove(VIEW).env_remove(ARGV).exec();
        eprintln!("exec {}: {e}", argv[0]);
        std::process::exit(127);
    }
    landlock_abi().expect("this kernel has Landlock");
    let real_home = PathBuf::from(std::env::var("HOME").expect("HOME"));
    let rustup = std::env::var("RUSTUP_HOME").map(PathBuf::from).unwrap_or_else(|_| real_home.join(".rustup"));
    let cargo = on_path("cargo");
    // Outside this checkout: cargo reads the config of every folder above
    // the project, and this checkout's holds an [env] table, which the fence
    // never opens (a fenced cargo would stop there, as it should).
    let base = PathBuf::from(std::env::var("K2_TEST_BUILD_BASE").unwrap_or_else(|_| "/var/tmp/k2-build-fence-tests".into()));
    let (root, home, k2, ws, tmp) = scratch_in(&base, "build");
    let shared = [home.join(".cargo/registry"), home.join(".cargo/git"), home.join(".cache/pip")];
    for d in &shared {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("owner-entry"), "owner").unwrap();
    }
    let proj = ws.join("proj");
    std::fs::create_dir_all(proj.join("src")).unwrap();
    std::fs::write(proj.join("Cargo.toml"), "[package]\nname = \"proj\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n# Its own workspace root.\n[workspace]\n\n[dependencies]\nitoa = \"1\"\n").unwrap();
    std::fs::write(proj.join("src/main.rs"), "fn main() { println!(\"built {}\", itoa::Buffer::new().format(42)); }\n").unwrap();
    let env = BTreeMap::from([("PATH".to_string(), std::env::var("PATH").unwrap())]);
    let i = ViewInputs { home: &home, k2_home: &k2, workspace: &ws, tmp_dir: &tmp, given: &env, own_secrets: None, launchers: &[], workspaces: Some(&[]) };
    prepare_harness_homes(&i);
    let mut view = default_view_in(&i, &[]).expect("the view");
    // The job's toolchain, wherever the box keeps it.
    view.ro.push(s(&canon(&rustup)));
    view.ro.push(s(&canon(cargo.parent().unwrap())));
    let mut spec = ExecSpec { v: 1, env: None, degrade: None, cgroup: None, wait_cgroup: None, fence: None, unset: vec![], set: BTreeMap::new(), sockblock: None, terminals: None };
    fence_env(&mut spec, &tmp);
    let before: Vec<Vec<String>> = shared.iter().map(|d| tree_state(d)).collect();
    let script = format!(
        "set -e; cd {proj}; cargo build --quiet; ./target/debug/proj; cd {ws}; python3 -m venv venv; venv/bin/pip install --quiet --disable-pip-version-check six; venv/bin/python -c 'import six; print(\"pip-installed six\", six.__version__)'",
        proj = proj.display(),
        ws = ws.display()
    );
    let argv = vec!["bash".to_string(), "-c".to_string(), script];
    let mut c = std::process::Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "agent_fence::program_tests::a_fenced_build_uses_its_own_caches_on_a_real_kernel", "--ignored", "--nocapture", "--test-threads=1"])
        .env(VIEW, serde_json::to_string(&view).unwrap())
        .env(ARGV, serde_json::to_string(&argv).unwrap())
        .env("HOME", &home)
        .env("RUSTUP_HOME", &rustup)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("RUSTC_WRAPPER")
        .current_dir(&ws);
    for (k, v) in &spec.set {
        c.env(k, v);
    }
    let out = c.output().expect("the child runs");
    let said = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    eprintln!("──── fenced build ────\n{said}");
    assert!(out.status.success(), "the fenced build failed: {said}");
    assert!(said.contains("built 42") && said.contains("pip-installed six"), "both builds ran: {said}");
    let after: Vec<Vec<String>> = shared.iter().map(|d| tree_state(d)).collect();
    for ((d, b), a) in shared.iter().zip(&before).zip(&after) {
        assert_eq!(a, b, "the shared {} is exactly as before", d.display());
    }
    let own = fence_cache_dir(&tmp);
    for sub in ["cargo/registry", "pip"] {
        let n = tree_state(&own.join(sub)).len();
        eprintln!("own cache {sub}: {n} entries");
        assert!(n > 0, "the download landed in the agent's own {sub} cache");
    }
    let _ = std::fs::remove_dir_all(&root);
}

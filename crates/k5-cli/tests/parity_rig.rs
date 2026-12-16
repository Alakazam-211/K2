//! The parity rig ([`common::parity`]) fails a case whose requests cross:
//! one side's CLI talking to the other side's stub. Each side has its own
//! stub (its own port, socket and log), so a request can only land in
//! the log of the side that sent it; one found anywhere else fails the
//! case, naming it as crossed.

#![cfg(unix)]

mod common;

use common::parity::*;

const UPDATED: &str = r#"{"ok":true,"agent":"Acme"}"#;

/// A case with two requests, from `workspace_agent_parity.rs`.
fn update() -> Case {
    case(
        "the agent's name from the daemon",
        &["update", "--field", "role", "--value", "v"],
        &[],
        vec![ok(r#"{"display_name":"Acme Lead"}"#), ok(UPDATED)],
        owner_and_port,
        0,
        2,
    )
}

#[test]
fn the_case_passes_when_nothing_crosses() {
    Rig::new("workspace", "nocross").check(&update());
}

#[test]
#[should_panic(expected = "crossed")]
fn bash_talking_to_the_binary_s_stub_fails_the_case() {
    let rig = Rig::new("workspace", "crossb");
    rig.cross(Side::Bash, Side::Rust);
    rig.check(&update());
}

#[test]
#[should_panic(expected = "crossed")]
fn the_binary_talking_to_bash_s_stub_fails_the_case() {
    let rig = Rig::new("workspace", "crossr");
    rig.cross(Side::Rust, Side::Bash);
    rig.check(&update());
}

#[test]
fn shell_cli_caches_and_reuses_one_copy_without_temp_leaks() {
    let first = shell_cli();
    let second = shell_cli();
    assert_eq!(first, second);
    assert!(first.is_file(), "cached shell CLI must exist at {}", first.display());
    if k2_client::brand::BRAND_ID != "k2" && std::env::var_os("K5_PARITY_SHELL_CLI").is_none() {
        let root = common::cli_src().join("../..");
        let root = root.canonicalize().unwrap_or(root);
        let cache_root = parity_shell_cache_root(&root);
        let dir = first.parent().expect("cached shell parent dir");
        assert!(
            dir.starts_with(&cache_root),
            "cached shell {} must live under target cache {}",
            dir.display(),
            cache_root.display()
        );
        let pid_prefix = format!(
            "k5-parity-shell-{}-{}-",
            k2_client::brand::BRAND_ID,
            std::process::id()
        );
        let leaked = std::fs::read_dir(std::env::temp_dir())
            .expect("read temp_dir")
            .filter_map(Result::ok)
            .any(|e| e.file_name().to_string_lossy().starts_with(&pid_prefix));
        assert!(!leaked, "shell_cli leaked a per-PID temp dir matching {pid_prefix}*");
        let leftover_tmp: Vec<String> = std::fs::read_dir(dir)
            .expect("read cache entry dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("k2.tmp."))
            .collect();
        assert!(
            leftover_tmp.is_empty(),
            "leftover temporary build files in {}: {:?}",
            dir.display(),
            leftover_tmp
        );
    }
}

struct DirCleanupGuard(std::path::PathBuf);

impl Drop for DirCleanupGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn resolve_shell_cli_honors_override_and_deduplicates_concurrent_builds() {
    let root = common::cli_src().join("../..");
    let root = root.canonicalize().unwrap_or(root);
    let scratch = std::env::temp_dir().join(format!("k5-shell-cache-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).expect("create scratch dir");
    let _cleanup = DirCleanupGuard(scratch.clone());

    // Explicit absolute override file is returned canonicalized and absolute.
    let fake_cli = scratch.join("override-cli");
    std::fs::write(&fake_cli, b"#!/bin/sh\necho ok\n").expect("write fake cli");
    let got_override =
        resolve_shell_cli_with("k5", Some(fake_cli.as_os_str().to_os_string()), &root, &scratch);
    assert!(got_override.is_absolute(), "override must be absolute: {}", got_override.display());
    assert_eq!(
        got_override,
        fake_cli.canonicalize().unwrap_or(fake_cli)
    );

    // Concurrent builders racing on an empty cache root converge on one cached file
    // with no leftover temporary files or lockfiles inside the entry directory.
    let cache_root = scratch.join("cache");
    let mut handles = Vec::new();
    for _ in 0..4 {
        let r = root.clone();
        let c = cache_root.clone();
        handles.push(std::thread::spawn(move || {
            resolve_shell_cli_with("k5", None, &r, &c)
        }));
    }
    let paths: Vec<std::path::PathBuf> = handles
        .into_iter()
        .map(|h| h.join().expect("builder thread succeeded"))
        .collect();
    for p in &paths[1..] {
        assert_eq!(p, &paths[0], "every caller must get the same cached path");
    }
    assert!(paths[0].is_absolute(), "cached path must be absolute: {}", paths[0].display());
    let entry_dir = paths[0].parent().expect("entry dir");
    let entries: Vec<String> = std::fs::read_dir(entry_dir)
        .expect("read entry dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["k2".to_string()], "only the renamed k2 binary remains");
}

#[test]
fn relative_cargo_target_dir_and_override_resolve_to_absolute_paths() {
    let root = common::cli_src().join("../..");
    let root = root.canonicalize().unwrap_or(root);

    // Relative CARGO_TARGET_DIR resolves against repo root, not caller CWD.
    let cache_from_rel =
        parity_shell_cache_root_from(Some(std::ffi::OsString::from("target-k5")), &root);
    assert!(
        cache_from_rel.is_absolute(),
        "relative CARGO_TARGET_DIR must resolve to absolute cache root: {}",
        cache_from_rel.display()
    );
    assert_eq!(
        cache_from_rel,
        root.join("target-k5").join("k5-parity-shell-cache")
    );

    // Relative K5_PARITY_SHELL_CLI (relative to repo root, e.g. `./cli/k2`)
    // resolves to an absolute existing path so Rig::run_on works from $TMPDIR.
    let rel_root_override =
        resolve_shell_cli_with("k5", Some(std::ffi::OsString::from("./cli/k2")), &root, &root);
    assert!(
        rel_root_override.is_absolute(),
        "relative override must return an absolute path: {}",
        rel_root_override.display()
    );
    assert!(
        rel_root_override.is_file(),
        "resolved override must exist: {}",
        rel_root_override.display()
    );
    assert_eq!(
        rel_root_override,
        root.join("cli/k2").canonicalize().expect("canonical cli/k2")
    );

    // Relative K5_PARITY_SHELL_CLI relative to current_dir (`../../cli/k2` from
    // `crates/k5-cli` or `Cargo.toml` in current_dir) also resolves cleanly.
    let rel_cwd_override =
        resolve_shell_cli_with("k5", Some(std::ffi::OsString::from("Cargo.toml")), &root, &root);
    assert!(
        rel_cwd_override.is_absolute() && rel_cwd_override.is_file(),
        "cwd-relative override must resolve to an absolute existing file: {}",
        rel_cwd_override.display()
    );
}

#[test]
#[should_panic(expected = "K5_PARITY_SHELL_CLI points to a missing file")]
fn resolve_shell_cli_rejects_missing_override() {
    let root = common::cli_src().join("../..");
    let missing = std::env::temp_dir().join(format!("k5-missing-shell-cli-{}", std::process::id()));
    let _ = std::fs::remove_file(&missing);
    let _ = resolve_shell_cli_with(
        "k5",
        Some(missing.as_os_str().to_os_string()),
        &root,
        &std::env::temp_dir(),
    );
}

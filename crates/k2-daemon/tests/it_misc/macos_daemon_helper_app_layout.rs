//! 0.43.2: on macOS the daemon runs from a nested helper app,
//! `K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon`, so
//! Activity Monitor shows the K2 icon and "K2 Daemon".
//!
//! These tests pin the pure path logic in `k2_core::daemon_lifecycle` and
//! `k2_core::tunnel::lease` that every caller relies on: where the app
//! looks for the daemon, where the daemon looks for its sidecars (`frpc`,
//! `k2-power-helper`, the `k2` app binary), and how an existing LaunchAgent
//! plist that still points at `K2.app/Contents/MacOS/k2-daemon` migrates.
//! They live in k2-daemon (not k2-core) so they run with the daemon suite.

use std::path::{Path, PathBuf};

use k2_core::daemon_lifecycle as dl;

const APP_EXE: &str = "/Applications/K2.app/Contents/MacOS/k2";
const NESTED_DAEMON: &str =
    "/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon";
const LEGACY_DAEMON: &str = "/Applications/K2.app/Contents/MacOS/k2-daemon";
const HOST_MACOS: &str = "/Applications/K2.app/Contents/MacOS";

#[test]
fn helper_identity_constants() {
    use k2_core::brand::{ids, BRAND_ID, PRODUCT_NAME};
    // Every brand: `<product> Daemon.app` and `<bundle id>.daemon`, the
    // names scripts/lib/release-names.sh makes from the brand file.
    assert_eq!(dl::DAEMON_HELPER_APP_NAME, format!("{PRODUCT_NAME} Daemon.app"));
    assert_eq!(dl::DAEMON_HELPER_BUNDLE_ID, format!("{}.daemon", ids::APP));
    if BRAND_ID == "k2" {
        assert_eq!(dl::DAEMON_HELPER_APP_NAME, "K2 Daemon.app");
        assert_eq!(dl::DAEMON_HELPER_BUNDLE_ID, "dev.k2.app.daemon");
    }
    assert_eq!(dl::DAEMON_BINARY_NAME, "k2-daemon");
    // The bundle id must not collide with the launchd label.
    assert_ne!(dl::DAEMON_HELPER_BUNDLE_ID, dl::DAEMON_LAUNCH_AGENT_LABEL);
}

/// Brand k2's own names are the script's defaults; another brand's build
/// sets them through scripts/lib/release-names.sh (`K2RN_DAEMON_APP` and
/// `K2RN_ID_DAEMON`, from `[names] product` and `[package] bundle_id`), so
/// there the defaults stay brand k2's and the loader's lines make this
/// build's constants.
#[test]
fn helper_bundle_id_matches_build_script() {
    use k2_core::brand::{ids, BRAND_ID, PRODUCT_NAME};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
    let body = read("scripts/macos-daemon-helper-app.sh");
    let (want_id, want_app) = if BRAND_ID == "k2" {
        (dl::DAEMON_HELPER_BUNDLE_ID, dl::DAEMON_HELPER_APP_NAME)
    } else {
        ("dev.k2.app.daemon", "K2 Daemon.app")
    };
    assert!(
        assigns(&body, "K2_DAEMON_HELPER_BUNDLE_ID", want_id),
        "scripts/macos-daemon-helper-app.sh bundle id drifted from DAEMON_HELPER_BUNDLE_ID"
    );
    assert!(
        assigns(&body, "K2_DAEMON_HELPER_APP", want_app),
        "scripts/macos-daemon-helper-app.sh app name drifted from DAEMON_HELPER_APP_NAME"
    );
    let names = read("scripts/lib/release-names.sh");
    let lines: Vec<&str> = names.lines().map(str::trim).collect();
    assert!(lines.contains(&"K2RN_DAEMON_APP=\"${BRAND_PRODUCT} Daemon.app\""), "release-names.sh no longer names the daemon helper <product> Daemon.app");
    assert!(lines.contains(&"K2RN_ID_DAEMON=\"${BRAND_BUNDLE_ID}.daemon\""), "release-names.sh no longer gives the daemon helper <bundle id>.daemon");
    assert_eq!(dl::DAEMON_HELPER_APP_NAME, format!("{PRODUCT_NAME} Daemon.app"));
    assert_eq!(dl::DAEMON_HELPER_BUNDLE_ID, format!("{}.daemon", ids::APP));
}

/// A helper script sets `key` to `want`: `KEY="want"`, or, since the K5
/// preview build, `KEY="${K2RN_…:-want}"` (a brand's release names override
/// it; ours is the default). Either way the default is pinned to `want`.
fn assigns(body: &str, key: &str, want: &str) -> bool {
    body.lines().map(str::trim).any(|l| {
        let Some(v) = l.strip_prefix(key).and_then(|r| r.strip_prefix('=')) else { return false };
        v == format!("\"{want}\"")
            || v.strip_prefix("\"${K2RN_").and_then(|r| r.strip_suffix("}\"")).and_then(|r| r.split_once(":-")).is_some_and(
                |(name, default)| !name.is_empty() && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') && default == want,
            )
    })
}

#[test]
fn assigns_reads_both_forms_and_pins_the_default() {
    let body = "A=\"x\"\nB=\"${K2RN_B:-y}\"\nC=\"${OTHER:-z}\"\nD=\"${K2RN_D:-wrong}\"\n  E=\"${K2RN_E:-e}\"";
    assert!(assigns(body, "A", "x") && assigns(body, "B", "y") && assigns(body, "E", "e"));
    assert!(!assigns(body, "A", "y") && !assigns(body, "C", "z") && !assigns(body, "D", "d") && !assigns(body, "B", "x"));
    assert!(!assigns("AB=\"x\"", "A", "x"), "a longer key is not this key");
}

/// k2-ptyd is nested beside k2-daemon under the name the daemon looks
/// for (`shipped_binary`), and every macOS build path passes it to
/// `k2_daemon_helper_assemble` (which requires it).
///
/// Since build-once, release.sh, build-app.sh and dev-build.sh build
/// through one shared step, `k2_build_mac_binaries` in
/// scripts/lib/build-binaries.sh: that function must build k2-ptyd and
/// assemble with it unconditionally (at its top level: inside no
/// `if`/`case`/loop and after no early `return`), and each of the three
/// must both source the file and call the function. build-local.sh still
/// builds inline and is checked as before.
///
/// Since 0.46.4 that function builds every sidecar in one cargo call over
/// `K2_MAC_SIDECAR_CARGO_ARGS` (scripts/macos-daemon-helper-app.sh), so
/// the build step is that call, and the array (defined at the script's top
/// level, not inside a function or conditional) must list
/// `-p k2-ptyd --bin k2-ptyd`.
///
/// Since 0.46.13 that call lives in its own function, `_k2_mac_sidecar_cargo`
/// (nothing but the call), and `k2_build_mac_binaries` runs it either after
/// `tauri build` (`K2_MAC_BUILD_PARALLEL=0`) or beside it (the default): an
/// `if`/`else` at its top level whose every branch calls it. A call at the
/// top level, or in every branch of an `if` that has an `else`, reaches the
/// build on every path; a branch without it, or no `else`, fails.
///
/// Since 0.47.0 (a non-k2 brand's Mac app) `k2_build_mac_binaries` wraps
/// the build in the brand's begin/end (`k2_mac_brand_begin`, then
/// `k2_mac_brand_end` whatever the build gave), and the build itself is
/// `_k2_build_mac_binaries`: the wrapper must call it at its top level, and
/// that body is the one checked as above.
#[cfg(unix)]
#[test]
fn ptyd_is_nested_beside_the_daemon_by_every_build_script() {
    const PTYD_BUILD: &str = "cargo build --release -p k2-ptyd --bin k2-ptyd";
    // The sidecars build with the release path maps (scripts/lib/build-paths.sh),
    // so no builder path lands in a shipped binary.
    const SIDECAR_BUILD: &str = "k2_path_mapped cargo build --release \"${K2_MAC_SIDECAR_CARGO_ARGS[@]}\"";
    const SIDECAR_ARRAY: &str = "K2_MAC_SIDECAR_CARGO_ARGS=(";
    const PTYD_ARGS: &str = "-p k2-ptyd --bin k2-ptyd";
    const SHARED: &str = "scripts/lib/build-binaries.sh";
    const SHARED_FN: &str = "k2_build_mac_binaries";
    const BUILD_FN: &str = "_k2_build_mac_binaries";
    const SIDECAR_FN: &str = "_k2_mac_sidecar_cargo";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
    let helper = read("scripts/macos-daemon-helper-app.sh");
    let name = k2_core::terminal::ptyd::client::PTYD_BINARY_NAME;
    assert!(
        helper.contains(&format!("K2_DAEMON_HELPER_PTYD=\"{name}\"")),
        "scripts/macos-daemon-helper-app.sh ptyd name drifted from PTYD_BINARY_NAME"
    );

    // A shell function's body in the shared file: `<name>() {` up to its
    // closing `}` at column 0.
    let shared = read(SHARED);
    let fn_body = |name: &str| -> Vec<&str> {
        let start = shared
            .lines()
            .position(|l| l.trim_end() == format!("{name}() {{"))
            .unwrap_or_else(|| panic!("{SHARED} does not define {name}()"));
        shared.lines().skip(start + 1).take_while(|l| *l != "}").collect()
    };
    // How a code line moves the block depth: `if`/`case`/a loop opens a
    // block, `fi`/`esac`/`done` closes one, and a block opened and closed on
    // the one line (`case "$x" in a) ;; esac`) leaves it as it was.
    let opens = |t: &str| t.starts_with("if ") || t.starts_with("case ") || t.ends_with("; do") || t == "do";
    let closes_alone = |t: &str| t == "fi" || t == "esac" || t == "done" || t.starts_with("fi ") || t.starts_with("done ");
    let closes_inline = |t: &str| t.ends_with("; fi") || t.ends_with(" esac") || t.ends_with("; done");
    let step = |t: &str, depth: &mut i32| {
        if opens(t) && !closes_inline(t) {
            *depth += 1;
        }
        if closes_alone(t) {
            *depth -= 1;
        }
    };
    let early_return = |t: &str| t == "return" || t == "return 0";
    // A line at a function's top level: an `if`/`case`/loop the line sits
    // in, or an early `return` before it, would let a caller skip it.
    let unconditional = |body: &[&str], fname: &str, needle: &dyn Fn(&str) -> bool, what: &str| -> String {
        let mut depth: i32 = 0;
        for l in body {
            let t = l.trim();
            if t.starts_with('#') {
                continue;
            }
            if needle(t) {
                assert_eq!(depth, 0, "{fname}: {what} sits inside a conditional block: {t}");
                return t.to_string();
            }
            assert!(!early_return(t), "{fname}: an early `{t}` comes before {what}");
            step(t, &mut depth);
        }
        panic!("{fname} does not {what}");
    };

    // The sidecar build: the one cargo call over the array, unconditional
    // in its own function.
    unconditional(&fn_body(SIDECAR_FN), SIDECAR_FN, &|t| t.starts_with(SIDECAR_BUILD), "build the sidecars (K2_MAC_SIDECAR_CARGO_ARGS)");

    // The shared step (the brand wrapper) runs the build at its top level.
    unconditional(
        &fn_body(SHARED_FN),
        SHARED_FN,
        &|t| t.split_whitespace().next() == Some(BUILD_FN),
        "run the build (_k2_build_mac_binaries)",
    );
    // The build reaches that function on every path: a call at its top
    // level, or one in every branch of a top-level `if` with an `else`.
    let body = fn_body(BUILD_FN);
    // 0.47.0 (the Intel Mac app): the folder comes from k2_mac_out_dir,
    // whose host build (no K2_MAC_TARGET) is still target/release.
    assert!(body.iter().any(|l| l.trim() == "out=\"$(k2_mac_out_dir)\""), "{BUILD_FN} no longer takes its folder from k2_mac_out_dir");
    let out_dir = fn_body("k2_mac_out_dir");
    assert!(
        out_dir.iter().any(|l| {
            let t = l.trim();
            t.starts_with("if [ -n \"${K2_MAC_TARGET:-}\" ]; then ") && t.ends_with("else printf 'target/release'; fi")
        }),
        "the host build (no K2_MAC_TARGET) no longer builds into target/release: {out_dir:?}"
    );
    let calls_sidecar = |t: &str| t.split_whitespace().any(|w| w == SIDECAR_FN);
    let mut depth: i32 = 0;
    let mut branches: Vec<bool> = Vec::new();
    let mut has_else = false;
    let mut reached = false;
    for l in &body {
        let t = l.trim();
        if t.starts_with('#') {
            continue;
        }
        if depth == 0 && calls_sidecar(t) {
            reached = true;
            break;
        }
        assert!(!early_return(t), "{BUILD_FN}: an early `{t}` comes before the sidecar build ({SIDECAR_FN})");
        if depth == 0 && t.starts_with("if ") && !closes_inline(t) {
            branches = vec![false];
            has_else = false;
        } else if depth == 1 && !branches.is_empty() && (t == "else" || t.starts_with("elif ")) {
            has_else |= t == "else";
            branches.push(false);
        } else if depth >= 1 && calls_sidecar(t) {
            if let Some(b) = branches.last_mut() {
                *b = true;
            }
        }
        step(t, &mut depth);
        if depth == 0 && closes_alone(t) && !branches.is_empty() {
            if has_else && branches.iter().all(|b| *b) {
                reached = true;
                break;
            }
            branches.clear();
        }
    }
    assert!(
        reached,
        "{BUILD_FN} does not build the sidecars ({SIDECAR_FN}) on every path: call it at its top level or in every branch of an if/else"
    );
    // The array that call expands: assigned once, at column 0 (top level),
    // and one of its lines is exactly k2-ptyd's package + bin.
    let arrays: Vec<usize> = helper
        .lines()
        .enumerate()
        .filter(|(_, l)| l.trim_start().starts_with(SIDECAR_ARRAY))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(arrays.len(), 1, "scripts/macos-daemon-helper-app.sh must assign {SIDECAR_ARRAY}…) exactly once");
    let lines: Vec<&str> = helper.lines().collect();
    assert_eq!(
        lines[arrays[0]].trim_end(),
        SIDECAR_ARRAY,
        "{SIDECAR_ARRAY} must start a multi-line array at column 0 (top level)"
    );
    let array: Vec<&str> = lines[arrays[0] + 1..]
        .iter()
        .take_while(|l| l.trim() != ")")
        .map(|l| l.trim())
        .filter(|t| !t.is_empty() && !t.starts_with('#'))
        .collect();
    assert!(
        array.iter().any(|t| *t == PTYD_ARGS),
        "K2_MAC_SIDECAR_CARGO_ARGS no longer builds k2-ptyd ({PTYD_ARGS}): {array:?}"
    );
    let call = unconditional(&body, BUILD_FN, &|t| t.starts_with("k2_daemon_helper_assemble "), "assemble K2 Daemon.app");
    assert!(call.contains("\"$out/k2-ptyd\""), "{BUILD_FN} assembles without k2-ptyd: {call}");
    // The export worker (vs-live §3.1) rides the same way: built in the one
    // sidecar call and nested beside the daemon, under the name the daemon
    // looks for (`docs::export_worker::binary`).
    let export_name = k2_docs::docs::export_worker::BINARY_NAME;
    assert!(
        helper.contains(&format!("K2_DAEMON_HELPER_EXPORT=\"{export_name}\"")),
        "scripts/macos-daemon-helper-app.sh export name drifted from k2_export::proto::BINARY_NAME"
    );
    assert!(
        array.iter().any(|t| *t == "-p k2-export --bin k2-export"),
        "K2_MAC_SIDECAR_CARGO_ARGS no longer builds k2-export: {array:?}"
    );
    assert!(call.contains("\"$out/k2-export\""), "{BUILD_FN} assembles without k2-export: {call}");
    // The .pptx slide renderer rides the same way: built in the one sidecar
    // call and nested beside the daemon (k2_deckrender::proto::BINARY_NAME).
    assert!(
        helper.contains("K2_DAEMON_HELPER_DECKRENDER=\"k2-deckrender\""),
        "scripts/macos-daemon-helper-app.sh deckrender name drifted"
    );
    assert!(
        array.iter().any(|t| *t == "-p k2-deckrender --bin k2-deckrender"),
        "K2_MAC_SIDECAR_CARGO_ARGS no longer builds k2-deckrender: {array:?}"
    );
    assert!(call.contains("\"$out/k2-deckrender\""), "{BUILD_FN} assembles without k2-deckrender: {call}");
    // The 3D stills renderer rides the same way (k2_scenerender::proto::BINARY_NAME).
    assert!(
        helper.contains("K2_DAEMON_HELPER_SCENERENDER=\"k2-scenerender\""),
        "scripts/macos-daemon-helper-app.sh scenerender name drifted"
    );
    assert!(
        array.iter().any(|t| *t == "-p k2-scenerender --bin k2-scenerender"),
        "K2_MAC_SIDECAR_CARGO_ARGS no longer builds k2-scenerender: {array:?}"
    );
    assert!(call.contains("\"$out/k2-scenerender\""), "{BUILD_FN} assembles without k2-scenerender: {call}");

    // The three callers source the shared file and call the function.
    for script in ["scripts/release.sh", "scripts/build-app.sh", "scripts/dev-build.sh"] {
        let src = read(script);
        let code: Vec<&str> = src.lines().map(str::trim).filter(|t| !t.starts_with('#')).collect();
        assert!(
            code.iter().any(|t| (t.starts_with("source ") || t.starts_with(". ")) && t.contains(SHARED)),
            "{script} does not source {SHARED}"
        );
        assert!(
            code.iter().any(|t| t.starts_with(&format!("{SHARED_FN} "))),
            "{script} sources {SHARED} but never calls {SHARED_FN}"
        );
    }

    // build-local.sh builds inline, as before.
    let script = "scripts/build-local.sh";
    let body = read(script);
    assert!(body.contains(PTYD_BUILD), "{script} does not build k2-ptyd");
    let call = body
        .lines()
        .find(|l| l.trim_start().starts_with("k2_daemon_helper_assemble "))
        .unwrap_or_else(|| panic!("{script} does not assemble K2 Daemon.app"));
    assert!(call.contains("target/release/k2-ptyd") || call.contains("$PTYD_SRC"), "{script} assembles without k2-ptyd: {call}");
    assert!(body.contains("cargo build --release -p k2-export --bin k2-export"), "{script} does not build k2-export");
    assert!(call.contains("$EXPORT_SRC"), "{script} assembles without k2-export: {call}");
    assert!(body.contains("cargo build --release -p k2-deckrender --bin k2-deckrender"), "{script} does not build k2-deckrender");
    assert!(call.contains("$DECKRENDER_SRC"), "{script} assembles without k2-deckrender: {call}");
    assert!(body.contains("cargo build --release -p k2-scenerender --bin k2-scenerender"), "{script} does not build k2-scenerender");
    assert!(call.contains("$SCENERENDER_SRC"), "{script} assembles without k2-scenerender: {call}");
}

/// Remote desktop (prd-remote-desktop-tab-v1 D3): K2 Screen.app is built in
/// the one sidecar call, assembled by the shared step and by build-local.sh,
/// and its names match what the daemon looks for (k2_deskd_proto and
/// desktop::launch_agent::screen_exe_for). A drift would leave a release
/// whose daemon reports `needs_app` on every Mac.
#[cfg(unix)]
#[test]
fn k2_screen_is_nested_beside_the_daemon_by_every_build_script() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |rel: &str| std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
    let screen = read("scripts/macos-screen-helper-app.sh");
    // The script's defaults are brand k2's; another brand's build sets the
    // app name and id through scripts/lib/release-names.sh (`<product>
    // Screen.app`, `<bundle id>.screen`), checked against this build's.
    let k2_brand = k2_core::brand::BRAND_ID == "k2";
    let names = read("scripts/lib/release-names.sh");
    let names: Vec<&str> = names.lines().map(str::trim).collect();
    assert!(names.contains(&"K2RN_SCREEN_APP=\"${BRAND_PRODUCT} Screen.app\""), "release-names.sh no longer names K2 Screen <product> Screen.app");
    assert!(names.contains(&"K2RN_ID_SCREEN=\"${BRAND_BUNDLE_ID}.screen\""), "release-names.sh no longer gives K2 Screen <bundle id>.screen");
    use k2_desktop::k2_deskd_proto;
    assert_eq!(k2_deskd_proto::APP_NAME, format!("{} Screen.app", k2_core::brand::PRODUCT_NAME));
    assert_eq!(k2_deskd_proto::BUNDLE_ID, format!("{}.screen", k2_core::brand::ids::APP));
    for (key, want) in [
        ("K2_SCREEN_HELPER_APP", if k2_brand { k2_deskd_proto::APP_NAME } else { "K2 Screen.app" }),
        ("K2_SCREEN_HELPER_BUNDLE_ID", if k2_brand { k2_deskd_proto::BUNDLE_ID } else { "dev.k2.app.screen" }),
        ("K2_SCREEN_HELPER_EXE", k2_deskd_proto::BINARY_NAME),
        ("K2_SCREEN_DEV_MARKER", k2_deskd_proto::DEV_REQUIREMENT_MARKER),
    ] {
        assert!(assigns(&screen, key, want), "scripts/macos-screen-helper-app.sh {key} drifted from k2_deskd_proto ({want})");
    }
    let helper = read("scripts/macos-daemon-helper-app.sh");
    assert!(helper.contains("macos-screen-helper-app.sh"), "macos-daemon-helper-app.sh no longer sources the K2 Screen script");
    let array_start = helper.lines().position(|l| l.trim_end() == "K2_MAC_SIDECAR_CARGO_ARGS=(").expect("the sidecar array");
    let in_array = helper.lines().skip(array_start + 1).take_while(|l| l.trim() != ")").any(|l| l.trim() == "-p k2-deskd --bin k2-deskd");
    assert!(in_array, "K2_MAC_SIDECAR_CARGO_ARGS no longer builds k2-deskd");
    let shared = read("scripts/lib/build-binaries.sh");
    assert!(
        shared.lines().any(|l| l.trim().starts_with("k2_screen_helper_assemble ") && l.contains("\"$out/k2-deskd\"")),
        "k2_build_mac_binaries no longer assembles K2 Screen.app from $out/k2-deskd"
    );
    let local = read("scripts/build-local.sh");
    assert!(local.contains("cargo build --release -p k2-deskd --bin k2-deskd"), "build-local.sh does not build k2-deskd");
    assert!(local.lines().any(|l| l.trim_start().starts_with("k2_screen_helper_assemble ")), "build-local.sh does not assemble K2 Screen.app");
    for script in ["scripts/release.sh", "scripts/build-app.sh", "scripts/dev-build.sh", "scripts/build-local.sh"] {
        let src = read(script);
        let code: Vec<&str> = src.lines().map(str::trim).filter(|t| !t.starts_with('#')).collect();
        for f in ["k2_screen_helper_sign ", "k2_screen_helper_verify_signed "] {
            assert!(code.iter().any(|t| t.starts_with(f)), "{script} never calls {}", f.trim());
        }
    }
    // The daemon resolves the same nested path.
    let exe = Path::new("/Applications/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon");
    assert_eq!(
        k2_daemon::desktop::launch_agent::screen_exe_for(exe).unwrap(),
        Path::new("/Applications/K2.app/Contents/Helpers").join(k2_deskd_proto::APP_NAME).join("Contents/MacOS/k2-deskd")
    );
}

#[cfg(target_os = "macos")]
#[test]
fn app_resolves_nested_daemon_on_macos() {
    assert_eq!(
        dl::bundled_daemon_path(Path::new(APP_EXE)),
        Some(PathBuf::from(NESTED_DAEMON))
    );
}

#[test]
fn bare_dev_build_keeps_sibling_daemon() {
    #[cfg(not(windows))]
    assert_eq!(
        dl::bundled_daemon_path(Path::new("/Users/x/dev/K2/target/debug/k2")),
        Some(PathBuf::from("/Users/x/dev/K2/target/debug/k2-daemon"))
    );
}

#[test]
fn app_contents_detection() {
    assert_eq!(
        dl::app_contents_of_bundle_exe(Path::new(APP_EXE)),
        Some(Path::new("/Applications/K2.app/Contents"))
    );
    assert_eq!(dl::app_contents_of_bundle_exe(Path::new("/usr/local/bin/k2-daemon")), None);
    assert_eq!(
        dl::app_contents_of_bundle_exe(Path::new("/opt/Contents/MacOS/k2")),
        None,
        "a Contents/MacOS that is not inside a .app is not a bundle"
    );
}

#[test]
fn nested_daemon_finds_sidecars_in_host_app() {
    assert_eq!(
        dl::bundle_sidecar_dir(Path::new(NESTED_DAEMON)),
        Some(PathBuf::from(HOST_MACOS))
    );
    // The app binary itself, a dev build, and a Linux/standalone daemon
    // keep exe.parent().
    assert_eq!(dl::bundle_sidecar_dir(Path::new(APP_EXE)), Some(PathBuf::from(HOST_MACOS)));
    assert_eq!(
        dl::bundle_sidecar_dir(Path::new("/Users/x/dev/K2/target/release/k2-daemon")),
        Some(PathBuf::from("/Users/x/dev/K2/target/release"))
    );
    assert_eq!(
        dl::bundle_sidecar_dir(Path::new("/usr/bin/k2-daemon")),
        Some(PathBuf::from("/usr/bin"))
    );
    // A .app nested somewhere other than Contents/Helpers is not ours.
    assert_eq!(
        dl::bundle_sidecar_dir(Path::new(
            "/Applications/K2.app/Contents/Resources/X.app/Contents/MacOS/k2-daemon"
        )),
        Some(PathBuf::from("/Applications/K2.app/Contents/Resources/X.app/Contents/MacOS"))
    );
}

/// Real files on disk: the daemon in the nested helper finds `frpc` and
/// `k2-power-helper` in the host app, the way `resolve_frpc` and
/// `install_wake_helper` join them.
#[test]
fn sidecar_lookup_on_a_real_bundle_tree() {
    let root = std::env::temp_dir().join(format!(
        "k2-helper-layout-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let host_macos = root.join("K2.app/Contents/MacOS");
    let daemon = dl::nested_daemon_path(&root.join("K2.app/Contents"));
    std::fs::create_dir_all(&host_macos).expect("mkdir host MacOS");
    std::fs::create_dir_all(daemon.parent().expect("daemon dir")).expect("mkdir helper MacOS");
    for f in ["k2", "frpc", "k2-power-helper"] {
        std::fs::write(host_macos.join(f), b"x").expect("write sidecar");
    }
    std::fs::write(&daemon, b"x").expect("write daemon");

    let dir = dl::bundle_sidecar_dir(&daemon).expect("sidecar dir");
    assert_eq!(dir, host_macos);
    assert!(dir.join("frpc").is_file(), "frpc not found from nested daemon");
    assert!(dir.join("k2-power-helper").is_file(), "power helper not found from nested daemon");
    // Without the fix, the helper's own MacOS dir has no sidecars.
    assert!(!daemon.parent().unwrap().join("frpc").exists());

    #[cfg(target_os = "macos")]
    assert_eq!(
        dl::bundled_daemon_path(&host_macos.join("k2")).as_deref(),
        Some(daemon.as_path())
    );

    std::fs::remove_dir_all(&root).expect("cleanup");
}

#[cfg(target_os = "macos")]
#[test]
fn keychain_peers_match_from_app_and_daemon() {
    let from_daemon = k2_core::tunnel::lease::bundle_peer_binaries(Path::new(NESTED_DAEMON));
    let from_app = k2_core::tunnel::lease::bundle_peer_binaries(Path::new(APP_EXE));
    let want = vec![PathBuf::from(APP_EXE), PathBuf::from(NESTED_DAEMON)];
    assert_eq!(from_daemon, want);
    assert_eq!(from_app, want);
}

#[test]
fn legacy_path_of_nested_daemon() {
    assert_eq!(
        dl::legacy_bundled_daemon_path(Path::new(NESTED_DAEMON)),
        Some(PathBuf::from(LEGACY_DAEMON))
    );
    assert_eq!(
        dl::legacy_bundled_daemon_path(Path::new("/Users/x/dev/K2/target/release/k2-daemon")),
        None
    );
    assert_eq!(dl::legacy_bundled_daemon_path(Path::new(LEGACY_DAEMON)), None);
}

// ── plist migration (heal_daemon_plist_program decision) ───────────────

#[test]
fn plist_on_legacy_path_migrates_even_if_file_still_exists() {
    // `ditto` over an old install leaves Contents/MacOS/k2-daemon behind.
    assert!(dl::should_rewrite_plist(
        Path::new(LEGACY_DAEMON),
        Path::new(NESTED_DAEMON),
        /* recorded_exists */ true,
        /* current_is_transient */ false,
    ));
}

#[test]
fn plist_on_legacy_path_migrates_after_full_replace() {
    // The app updater replaced the whole bundle: old path is gone.
    assert!(dl::should_rewrite_plist(
        Path::new(LEGACY_DAEMON),
        Path::new(NESTED_DAEMON),
        false,
        false,
    ));
}

#[test]
fn plist_already_on_nested_path_is_left_alone() {
    assert!(!dl::should_rewrite_plist(
        Path::new(NESTED_DAEMON),
        Path::new(NESTED_DAEMON),
        true,
        false,
    ));
}

#[test]
fn plist_on_other_apps_legacy_path_is_left_alone() {
    // A different, still-present install (~/Applications) is not this
    // app's legacy path; same "don't churn a stable path" rule as dev boxes.
    assert!(!dl::should_rewrite_plist(
        Path::new("/Users/x/Applications/K2.app/Contents/MacOS/k2-daemon"),
        Path::new(NESTED_DAEMON),
        true,
        false,
    ));
}

#[test]
fn plist_on_dev_path_is_left_alone() {
    assert!(!dl::should_rewrite_plist(
        Path::new("/Users/x/dev/K2/target/release/k2-daemon"),
        Path::new(NESTED_DAEMON),
        true,
        false,
    ));
}

#[test]
fn plist_never_migrates_from_transient_app() {
    assert!(!dl::should_rewrite_plist(
        Path::new("/Volumes/K2/K2.app/Contents/MacOS/k2-daemon"),
        Path::new("/Volumes/K2/K2.app/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon"),
        true,
        true,
    ));
}

#[test]
fn plist_program_with_space_round_trips() {
    let xml = dl::generate_plist_content(PathBuf::from(NESTED_DAEMON));
    assert!(
        xml.contains(&format!("<string>{NESTED_DAEMON}</string>")),
        "plist must carry the nested path verbatim: {xml}"
    );
    assert_eq!(dl::parse_plist_program(&xml), Some(PathBuf::from(NESTED_DAEMON)));
}

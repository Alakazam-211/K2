//! 0.47.2: on a Mac the takeover's `this_app` is the `.app` bundle, never
//! its program. 0.47.1 passed `K5.app/Contents/MacOS/k2`: the handover
//! helper's path (`<this_app>/Contents/Helpers/K5 Handover.app/...`) never
//! existed, receive-handover failed and every switch rolled back; the same
//! value also blinded preflight's same-bundle check and the relink guard.

use std::path::{Path, PathBuf};

use super::entry::{handover_helper_in, mac_app_bundle, mac_parts_for_exe, FirstLaunch, HANDOVER_EXE};
use super::fake::{FakeOs, K5Daemon, Node};
use super::plan::{OwnIds, Plan};
use super::*;

/// A built Mac app as the release lays it out, in a temp folder: the
/// program, the nested daemon, the shell CLI and (unless `helper` is
/// false) the handover helper. Answers (the program, the bundle, the
/// helper's program).
fn bundle(name: &str, helper: bool) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("k5-bundle-{}", uuid::Uuid::new_v4()));
    let app = root.join(format!("{name}.app"));
    let exe = app.join("Contents").join("MacOS").join("k2");
    let daemon = crate::daemon_lifecycle::nested_daemon_path(&app.join("Contents"));
    let cli = app.join("Contents").join("Resources").join(crate::bundled_script::BUNDLE_SCRIPT_PLACE);
    let helper_exe = app.join("Contents").join("Helpers").join("K5 Handover.app").join("Contents").join("MacOS").join("k5-handover");
    for (p, body) in [(&exe, "app"), (&daemon, "daemon"), (&cli, "#!/bin/bash\nK2_CLI_VERSION=\"0.47.2\"\n")] {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }
    if helper {
        std::fs::create_dir_all(helper_exe.parent().unwrap()).unwrap();
        std::fs::write(&helper_exe, "helper").unwrap();
    }
    (exe, app, helper_exe)
}

fn cleanup(app: &Path) {
    std::fs::remove_dir_all(app.parent().unwrap()).unwrap();
}

/// Item 2: `FirstLaunch` built from a real bundle-shaped path derives the
/// helper that is in the bundle. (Bite: `this_app: &exe`, 0.47.1's value,
/// derives `.../MacOS/k2/Contents/Helpers/...`, which isn't there.)
#[test]
fn first_launch_from_the_bundle_finds_the_helper_inside_it() {
    let (exe, app, helper) = bundle("K5", true);
    let this_app = mac_app_bundle(&exe).expect("a bundle-shaped program");
    assert_eq!(this_app, app, "the bundle, never the program");
    let daemon = crate::daemon_lifecycle::nested_daemon_path(&this_app.join("Contents"));
    let cli = this_app.join("Contents/Resources").join(crate::bundled_script::BUNDLE_SCRIPT_PLACE);
    let ctx = FirstLaunch { this_app: &this_app, this_daemon: &daemon, this_cli: &cli, version: "0.47.2" };
    let derived = ctx.handover_helper();
    assert_eq!(derived, helper, "the helper the takeover starts is the one in the bundle");
    assert!(derived.is_file(), "{} is there", derived.display());
    assert!(derived.ends_with(Path::new("Contents/Helpers").join(crate::k5_bridge::peer::RECEIVER_BUNDLE).join("Contents/MacOS").join(HANDOVER_EXE)));
    // The parts the app's own lookup answers: the same bundle and helper.
    let parts = mac_parts_for_exe(&exe).expect("every part is there");
    assert_eq!(parts.app, app);
    assert_eq!(parts.daemon, daemon);
    assert_eq!(parts.cli, cli);
    assert_eq!(parts.handover_helper(), Ok(helper.clone()));
    assert_eq!(parts.first_launch("0.47.2").handover_helper(), helper);
    cleanup(&app);
}

/// The program itself as `this_app` (0.47.1) names a helper that isn't
/// there: what the field saw.
#[test]
fn the_program_as_this_app_names_no_helper() {
    let (exe, app, _) = bundle("K5", true);
    assert!(!handover_helper_in(&exe).exists(), "{}", handover_helper_in(&exe).display());
    cleanup(&app);
}

/// Any other shape is refused loudly, never guessed.
#[test]
fn only_an_apps_program_names_a_bundle() {
    for bad in ["/usr/bin/k2", "/Applications/K5.app/Contents/Resources/k2", "/Applications/K5/Contents/MacOS/k2", "/Applications/K5.app/MacOS/k2", "k2", "/"] {
        let e = mac_app_bundle(Path::new(bad)).expect_err(bad);
        assert!(e.contains("isn't an app's program"), "{bad}: {e}");
    }
    assert_eq!(mac_app_bundle(Path::new("/Applications/K5.app/Contents/MacOS/k2")), Ok(PathBuf::from("/Applications/K5.app")));
    assert_eq!(mac_app_bundle(Path::new("/Users/p/Applications/My K5.app/Contents/MacOS/k2")), Ok(PathBuf::from("/Users/p/Applications/My K5.app")));
}

/// A built app without the helper: its parts are found, the helper is
/// refused by name (what --check-switch-parts and the start answer).
#[test]
fn a_bundle_without_the_helper_is_refused() {
    let (exe, app, helper) = bundle("K5", false);
    let parts = mac_parts_for_exe(&exe).expect("the other parts are there");
    let e = parts.handover_helper().expect_err("no helper");
    assert!(e.contains("handover helper") && e.contains(&helper.display().to_string()), "{e}");
    cleanup(&app);
    // A missing daemon or command is named too.
    let (exe, app, _) = bundle("K5", true);
    std::fs::remove_file(crate::daemon_lifecycle::nested_daemon_path(&app.join("Contents"))).unwrap();
    assert_eq!(mac_parts_for_exe(&exe), Err("this app's daemon isn't beside it".to_string()));
    cleanup(&app);
    let (exe, app, _) = bundle("K5", true);
    std::fs::remove_file(app.join("Contents/Resources").join(crate::bundled_script::BUNDLE_SCRIPT_PLACE)).unwrap();
    assert_eq!(mac_parts_for_exe(&exe), Err("this app's command isn't beside it".to_string()));
    cleanup(&app);
}

// ── Item 5: the engine's checks with the bundle value ─────────────────

const HOME: &str = "/Users/p";
const OLD: &str = "/Users/p/.k2";
const NEW: &str = "/Users/p/.k5";
const K2_APP: &str = "/Applications/K2.app";
const K2_CLI: &str = "/Applications/K2.app/Contents/Resources/cli/k2";
const K5_EXE: &str = "/Applications/K5.app/Contents/MacOS/k2";
const K5_CLI: &str = "/Applications/K5.app/Contents/Resources/_up_/cli/k2";
const K5_DAEMON: &str = "/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon";
/// A K5 command at another place inside K5.app: this app's own, never K2's.
const K5_OTHER_CLI: &str = "/Applications/K5.app/Contents/Resources/cli/k2";

fn own() -> OwnIds<'static> {
    OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5", "k2"], version: "0.47.2" }
}

/// The product's Mac plan (`Plan::for_this_mac`) for the app whose
/// program is `exe`, with `this_app` as the product derives it.
fn product_plan(this_app: &Path) -> Plan {
    let mut p = Plan::for_this_mac(Path::new(HOME), this_app, Path::new(K5_DAEMON), Path::new(K5_CLI), &own()).unwrap();
    (p.quit_secs, p.stop_secs, p.ready_secs) = (5, 5, 5);
    p
}

fn scene() -> FakeOs {
    let os = FakeOs::new();
    os.put(&format!("{OLD}/k2.db"), "db");
    os.put(&format!("{OLD}/daemon.port"), "38000");
    os.put(&format!("{K2_APP}/Contents/MacOS/k2"), "app");
    os.put(K2_CLI, &format!("#!/bin/bash\nK2_CLI_VERSION={}\n", crate::takeover_marker::bridge_version()));
    os.put(K5_CLI, "k5");
    os.put(K5_DAEMON, "k5d");
    os.put(&format!("{HOME}/Library/LaunchAgents/dev.k2.daemon.plist"), "k2 daemon plist");
    os.loaded.borrow_mut().insert("dev.k2.daemon".to_string());
    os.daemon_homes.borrow_mut().insert("dev.k2.daemon".into(), PathBuf::from(OLD));
    os.daemon_versions.borrow_mut().insert(PathBuf::from(OLD), crate::takeover_marker::bridge_version().into());
    os.k5_daemons.borrow_mut().insert("dev.k5.daemon".into(), K5Daemon { old: OLD.into(), new: NEW.into(), passes_peer_check: true, commits: true, leaves_flag: false });
    os.apps.borrow_mut().push((PathBuf::from(K2_APP), 100, true));
    os
}

/// Preflight's same-bundle check sees the bundle: K2.app's own program
/// opening the takeover is refused with nothing changed. (Bite: the
/// program's path is never equal to `/Applications/K2.app`.)
#[test]
fn preflight_refuses_when_this_app_is_k2s_bundle() {
    let this_app = mac_app_bundle(Path::new("/Applications/K2.app/Contents/MacOS/k2")).unwrap();
    let p = product_plan(&this_app);
    assert_eq!(p.new_app, PathBuf::from(K2_APP));
    let os = scene();
    let before = os.tree.borrow().clone();
    let out = Takeover::new(p, &os, vec![]).run();
    assert!(matches!(&out, Outcome::Refused(w) if w.contains("the same bundle")), "{out:?}");
    assert_eq!(*os.tree.borrow(), before, "nothing changed");
    // K5's own bundle passes that check (and the whole run).
    let p = product_plan(&mac_app_bundle(Path::new(K5_EXE)).unwrap());
    let os = scene();
    let out = Takeover::new(p, &os, vec![]).run();
    assert!(matches!(&out, Outcome::Done(_)), "{out:?}");
}

/// The relink guard (`!abs.starts_with(new_app)`) sees the bundle: a
/// command link into K5.app, at another place than the plan's target, is
/// this app's and stays as it is; K2's links are re-pointed. (Bite: with
/// the program as `new_app`, nothing starts with it and the K5 link is
/// taken for K2's and re-pointed.)
#[test]
fn the_relink_guard_leaves_links_into_this_bundle() {
    let p = product_plan(&mac_app_bundle(Path::new(K5_EXE)).unwrap());
    let os = scene();
    os.put(K5_OTHER_CLI, "#!/bin/bash\nK2_CLI_VERSION=0.47.2\n");
    os.link(&format!("{HOME}/.local/bin/k2"), K2_CLI);
    os.link(&format!("{HOME}/.local/bin/k2so"), K5_OTHER_CLI);
    let out = Takeover::new(p, &os, vec![]).run();
    let Outcome::Done(notes) = &out else { panic!("{out:?}") };
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2so")), Some(Node::Link(K5_OTHER_CLI.into())), "a link into this app stays");
    assert!(notes.iter().any(|n| n.contains("k2so is not the old app's")), "{notes:?}");
    assert_eq!(os.node(&format!("{HOME}/.local/bin/k2")), Some(Node::Link(K5_CLI.into())), "K2's link re-pointed at K5's command");
}

/// The app's start, recovery and Trash take `this_app` from the bundle
/// lookup on a Mac (src-tauri's k5_takeover.rs), never `current_exe()`
/// as the app.
#[test]
fn the_apps_mac_sites_take_the_bundle() {
    let app = include_str!("../../../../src-tauri/src/commands/k5_takeover.rs");
    let mac_install = &app[app.find("#[cfg(target_os = \"macos\")]\nfn this_mac_parts(").expect("the Mac parts lookup")..];
    let mac_install = &mac_install[..mac_install.find("\n}\n").expect("its end")];
    assert!(mac_install.contains("takeover::entry::mac_parts_for_exe(&exe)"), "{mac_install}");
    let this_install = &app[app.find("#[cfg(target_os = \"macos\")]\nfn this_install(").expect("the Mac this_install")..];
    let this_install = &this_install[..this_install.find("\n}\n").expect("its end")];
    assert!(this_install.contains("this_mac_parts()?") && this_install.contains("p.app"), "{this_install}");
    let mac_start = &app[app.find("#[cfg(target_os = \"macos\")]\nfn start_blocking(").expect("the Mac start")..];
    let mac_start = &mac_start[..mac_start.find("\n}\n").expect("its end")];
    assert!(mac_start.contains("this_mac_parts()") && mac_start.contains("handover_helper()") && mac_start.contains("parts.first_launch("), "{mac_start}");
    assert!(!app.contains("this_app: &exe"), "the program is never this_app");
    // The helper the Mac takeover starts is FirstLaunch's own derivation.
    let entry = include_str!("entry.rs");
    let hand = &entry[entry.find("fn with_mac_handover<R>(").expect("with_mac_handover")..];
    let hand = &hand[..hand.find("\n}\n").expect("its end")];
    assert!(hand.contains("let exe = ctx.handover_helper();"), "{hand}");
}

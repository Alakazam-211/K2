//! The system command links after the switch (12-09; silent since
//! 0.47.5): which targets are safe to replace, the power helper when it is
//! there, `~/.local/bin` when it isn't, foreign links never touched, and
//! never an administrator prompt.

use std::cell::RefCell;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};

use super::os::Kind;
use super::real_os::RealOs;
use super::system_cli_link::*;
use crate::cli_root_link;

const K2_APP: &str = "/Applications/K2.app";
const K5_APP: &str = "/Applications/K5.app";
const K5_CLI: &str = "/Applications/K5.app/Contents/Resources/_up_/cli/k2";
const K2_CLI: &str = "/Applications/K2.app/Contents/Resources/_up_/cli/k2";

fn link(name: &str) -> PathBuf {
    PathBuf::from("/usr/local/bin").join(name)
}

fn j(current: Kind) -> LinkNow {
    judge(&link("k2"), &current, Path::new(K5_CLI), Path::new(K2_APP), Path::new(K5_APP))
}

#[test]
fn a_link_into_k2_app_is_safe_to_replace() {
    assert_eq!(j(Kind::Link(K2_CLI.into())), LinkNow::Replace { old: K2_CLI.into() });
    let rel = PathBuf::from("../../../Applications/K2.app/Contents/Resources/_up_/cli/k2");
    assert!(matches!(j(Kind::Link(rel)), LinkNow::Foreign(_)), "a target with .. is never judged by its name");
}

#[test]
fn a_link_already_into_this_app_is_left_as_it_is() {
    assert_eq!(j(Kind::Link(K5_CLI.into())), LinkNow::Ours);
    assert_eq!(j(Kind::Link("/Applications/K5.app/Contents/MacOS/k5".into())), LinkNow::Ours, "its own k5 binary");
}

#[test]
fn anything_else_is_judged_foreign() {
    for t in [
        "/opt/homebrew/bin/k2",
        "/Applications/K2.app.evil/cli/k2",
        "/Applications/K2.appx/Contents/cli/k2",
        "/Users/p/K2/cli/k2",
        "/Applications/K2.app/../Evil.app/cli/k2",
    ] {
        assert!(matches!(j(Kind::Link(t.into())), LinkNow::Foreign(_)), "{t}");
    }
    assert!(matches!(j(Kind::File), LinkNow::Foreign(_)));
    assert!(matches!(j(Kind::Dir), LinkNow::Foreign(_)));
    assert_eq!(j(Kind::Missing), LinkNow::Missing);
}

// ── settle, over a temp root ────────────────────────────────────────────

/// A temp root: `bin` (the system folder, this user's, 0755), `home/.local/bin`,
/// `Applications/K5.app` with its CLI. K2.app is not there (in the Trash).
struct Root {
    root: PathBuf,
    facts: Facts,
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn root() -> Root {
    let root = std::env::temp_dir().join(format!("k5-cli-settle-{}", uuid::Uuid::new_v4()));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    let app = root.join("Applications").join("K5.app");
    let cli = app.join(cli_root_link::CLI_IN_BUNDLE);
    std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
    std::fs::write(&cli, "#!/bin/bash\nK2_CLI_VERSION=\"0.47.5\"\n").unwrap();
    let facts = Facts {
        switched: true,
        system_dir: bin,
        user_dir: root.join("home").join(".local").join("bin"),
        target: cli.clone(),
        helper_target: cli,
        old_app: K2_APP.into(),
        new_app: app,
        now: 1_800_000_000,
    };
    Root { root, facts }
}

impl Root {
    fn sys(&self, name: &str) -> PathBuf {
        self.facts.system_dir.join(name)
    }
    fn user(&self, name: &str) -> PathBuf {
        self.facts.user_dir.join(name)
    }
}

fn target_of(p: &Path) -> PathBuf {
    std::fs::read_link(p).unwrap_or_else(|e| panic!("{} must be a link: {e}", p.display()))
}

fn line<'a>(lines: &'a [LinkLine], p: &Path) -> &'a LinkLine {
    lines.iter().find(|l| l.link == p).unwrap_or_else(|| panic!("no line for {}: {lines:?}", p.display()))
}

/// The helper as a fake door: its protocol, and `cli-link` runs the real
/// root side (`cli_root_link::apply`) on the temp root as this user.
struct FakeDoor {
    protocol: Option<u32>,
    others: bool,
    fail: bool,
    rules: cli_root_link::Rules,
    calls: RefCell<Vec<String>>,
}

impl FakeDoor {
    fn new(r: &Root, protocol: Option<u32>) -> FakeDoor {
        FakeDoor {
            protocol,
            others: false,
            fail: false,
            // SAFETY: getuid has no preconditions.
            rules: cli_root_link::Rules { dir: r.facts.system_dir.clone(), owner_uid: unsafe { libc::getuid() }, app: r.facts.new_app.clone() },
            calls: RefCell::new(Vec::new()),
        }
    }
    fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }
}

impl Door for FakeDoor {
    fn helper_protocol(&self) -> Option<u32> {
        self.calls.borrow_mut().push("version".into());
        self.protocol
    }
    fn helper_cli_link(&self, name: &str) -> Result<(), String> {
        self.calls.borrow_mut().push(format!("cli-link {name}"));
        if self.fail {
            return Err("the power helper's cli-link failed: sudo: a password is required".into());
        }
        cli_root_link::apply(&self.rules, name).map(|_| ())
    }
    fn other_users_use_k2(&self) -> bool {
        self.calls.borrow_mut().push("guard".into());
        self.others
    }
}

#[test]
fn with_the_helper_the_system_k2_is_repointed_and_k5_made() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    let rep = settle(&r.facts, &RealOs::new(), &door).expect("switched");
    assert_eq!(rep.via, Via::Helper, "{rep:?}");
    assert_eq!(door.calls(), vec!["guard", "version", "cli-link k2", "cli-link k5"]);
    assert_eq!(target_of(&r.sys("k2")), r.facts.target);
    assert_eq!(target_of(&r.sys("k5")), r.facts.target);
    assert_eq!(line(&rep.system, &r.sys("k2")).action, Action::Repointed);
    assert_eq!(line(&rep.system, &r.sys("k2")).detail, format!("was {K2_CLI}"));
    assert_eq!(line(&rep.system, &r.sys("k5")).action, Action::Created);
    assert!(rep.stale().is_empty());
    // ~/.local/bin gets both names too.
    for n in ["k2", "k5"] {
        assert_eq!(target_of(&r.user(n)), r.facts.target, "{n}");
    }
    // Again: nothing left to ask.
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    let again = settle(&r.facts, &RealOs::new(), &door).unwrap();
    assert_eq!(again.via, Via::Nothing);
    assert!(door.calls().is_empty(), "{:?}", door.calls());
    assert!(!again.worth_recording());
}

#[test]
fn without_the_helper_usr_local_bin_is_left_and_local_bin_runs_this_app() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    std::fs::create_dir_all(&r.facts.user_dir).unwrap();
    symlink(K2_CLI, r.user("k2")).unwrap();
    let door = FakeDoor::new(&r, None);
    let rep = settle(&r.facts, &RealOs::new(), &door).unwrap();
    assert_eq!(rep.via, Via::UserBin);
    assert_eq!(rep.why, "no power helper is installed");
    assert!(!door.calls().iter().any(|c| c.starts_with("cli-link")), "{:?}", door.calls());
    // /usr/local/bin as it was: k2 still K2's, no k5.
    assert_eq!(target_of(&r.sys("k2")), PathBuf::from(K2_CLI));
    assert!(std::fs::symlink_metadata(r.sys("k5")).is_err());
    assert_eq!(line(&rep.system, &r.sys("k2")).action, Action::Stale);
    assert_eq!(line(&rep.system, &r.sys("k5")).action, Action::NotMade);
    assert_eq!(rep.stale().iter().map(|l| l.link.clone()).collect::<Vec<_>>(), vec![r.sys("k2")]);
    // ~/.local/bin: k2 re-pointed, k5 made, both this app's.
    assert_eq!(target_of(&r.user("k2")), r.facts.target);
    assert_eq!(target_of(&r.user("k5")), r.facts.target);
    assert_eq!(line(&rep.user, &r.user("k2")).action, Action::Repointed);
    assert_eq!(line(&rep.user, &r.user("k5")).action, Action::Created);
    assert!(rep.worth_recording());
}

#[test]
fn an_old_helper_without_cli_link_is_not_asked() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let door = FakeDoor::new(&r, Some(1));
    let rep = settle(&r.facts, &RealOs::new(), &door).unwrap();
    assert_eq!(rep.via, Via::UserBin);
    assert!(rep.why.contains("protocol 1"), "{}", rep.why);
    assert_eq!(door.calls(), vec!["guard", "version"]);
    assert_eq!(target_of(&r.sys("k2")), PathBuf::from(K2_CLI));
}

#[test]
fn a_foreign_link_is_never_touched_in_either_folder() {
    let r = root();
    symlink("/opt/homebrew/bin/k2", r.sys("k2")).unwrap();
    std::fs::create_dir_all(&r.facts.user_dir).unwrap();
    symlink("/opt/homebrew/bin/k2", r.user("k2")).unwrap();
    std::fs::write(r.user("k5"), "someone's own k5").unwrap();
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    let rep = settle(&r.facts, &RealOs::new(), &door).unwrap();
    // The helper is asked for the missing k5 only, never for the foreign k2.
    assert_eq!(door.calls(), vec!["guard", "version", "cli-link k5"]);
    assert_eq!(target_of(&r.sys("k2")), PathBuf::from("/opt/homebrew/bin/k2"));
    assert_eq!(target_of(&r.user("k2")), PathBuf::from("/opt/homebrew/bin/k2"));
    assert_eq!(std::fs::read(r.user("k5")).unwrap(), b"someone's own k5");
    assert_eq!(line(&rep.system, &r.sys("k2")).action, Action::Foreign);
    assert_eq!(line(&rep.user, &r.user("k2")).action, Action::Foreign);
    assert_eq!(line(&rep.user, &r.user("k5")).action, Action::Foreign);
    assert!(rep.stale().is_empty(), "a foreign link is not K2's to call stale");
}

#[test]
fn a_link_into_k2_app_that_is_not_its_command_file_is_left_stale() {
    let r = root();
    symlink("/Applications/K2.app/Contents/MacOS/k5", r.sys("k2")).unwrap();
    symlink(r.facts.target.clone(), r.sys("k5")).unwrap();
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    let rep = settle(&r.facts, &RealOs::new(), &door).unwrap();
    assert!(door.calls().is_empty(), "the helper would refuse it: {:?}", door.calls());
    assert_eq!(line(&rep.system, &r.sys("k2")).action, Action::Stale);
    assert_eq!(line(&rep.system, &r.sys("k5")).action, Action::Already);
}

#[test]
fn while_another_account_uses_k2_the_shared_links_stay() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let mut door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    door.others = true;
    let rep = settle(&r.facts, &RealOs::new(), &door).unwrap();
    assert_eq!(door.calls(), vec!["guard"]);
    assert_eq!(rep.via, Via::UserBin);
    assert!(rep.why.contains("another account"), "{}", rep.why);
    assert_eq!(target_of(&r.sys("k2")), PathBuf::from(K2_CLI));
    assert_eq!(target_of(&r.user("k2")), r.facts.target, "the person's own folder still moves");
}

#[test]
fn an_app_outside_applications_is_not_what_the_helper_links() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    let facts = Facts { helper_target: PathBuf::from(K5_CLI), ..r.facts.clone() };
    let rep = settle(&facts, &RealOs::new(), &door).unwrap();
    assert_eq!(door.calls(), vec!["guard"]);
    assert_eq!(rep.via, Via::UserBin);
    assert!(rep.why.contains("the helper links only"), "{}", rep.why);
}

#[test]
fn a_helper_that_fails_leaves_the_link_listed_stale() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let mut door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    door.fail = true;
    let rep = settle(&r.facts, &RealOs::new(), &door).unwrap();
    assert_eq!(line(&rep.system, &r.sys("k2")).action, Action::Failed);
    assert!(line(&rep.system, &r.sys("k2")).detail.contains("password is required"));
    assert_eq!(rep.stale().len(), 1, "{rep:?}");
    assert_eq!(line(&rep.system, &r.sys("k5")).action, Action::NotMade);
    assert_eq!(target_of(&r.sys("k2")), PathBuf::from(K2_CLI));
}

#[test]
fn nothing_happens_before_the_switch_committed() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    assert_eq!(settle(&Facts { switched: false, ..r.facts.clone() }, &RealOs::new(), &door), None);
    assert!(door.calls().is_empty());
    assert_eq!(target_of(&r.sys("k2")), PathBuf::from(K2_CLI));
    assert!(std::fs::symlink_metadata(&r.facts.user_dir).is_err(), "~/.local/bin untouched");
}

#[test]
fn a_missing_system_folder_gets_no_k5() {
    let r = root();
    let facts = Facts { system_dir: r.root.join("no-such-bin"), ..r.facts.clone() };
    let door = FakeDoor::new(&r, Some(cli_root_link::MIN_PROTOCOL));
    let rep = settle(&facts, &RealOs::new(), &door).unwrap();
    assert!(door.calls().is_empty());
    assert_eq!(rep.via, Via::Nothing);
    assert!(rep.system.is_empty());
}

#[test]
fn the_report_is_recorded_private_and_read_back() {
    let r = root();
    symlink(K2_CLI, r.sys("k2")).unwrap();
    let rep = settle(&r.facts, &RealOs::new(), &FakeDoor::new(&r, None)).unwrap();
    let dir = r.root.join("journal");
    assert_eq!(recorded_in(&dir), None);
    record_in(&RealOs::new(), &dir, &rep).unwrap();
    assert_eq!(recorded_in(&dir), Some(rep.clone()));
    let mode = std::fs::metadata(dir.join(RECORD_FILE)).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    assert!(rep.log_line().contains("Stale"), "{}", rep.log_line());
}

/// No administrator prompt anywhere on this path: the module, the app's
/// command file and the switch's renderer have no AppleScript admin call
/// and no card that asks.
#[test]
fn no_osascript_or_admin_prompt_is_ever_used() {
    let admin = ["osa", "script"].concat();
    let privileges = ["administrator", " privileges"].concat();
    for (name, src) in [
        ("system_cli_link.rs", include_str!("system_cli_link.rs")),
        ("k5_takeover.rs", include_str!("../../../../src-tauri/src/commands/k5_takeover.rs")),
    ] {
        assert!(!src.contains(&admin), "{name} runs {admin}");
        assert!(!src.contains(&privileges), "{name} asks for {privileges}");
    }
    assert!(
        !Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/renderer/components/SystemCliLinkOffer").exists(),
        "the 0.47.4 card that asked is gone"
    );
}

#[test]
fn the_system_links_are_the_plans_shared_ones() {
    let plan = super::plan::Plan::for_this_mac(
        Path::new("/Users/p"),
        Path::new(K5_APP),
        Path::new("/Applications/K5.app/Contents/Helpers/d.app/Contents/MacOS/k2-daemon"),
        Path::new(K5_CLI),
        &super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5", "k2"], version: "0.47.4" },
    )
    .expect("a plan");
    let names: Vec<PathBuf> = plan.cli_links.iter().filter(|l| l.shared).map(|l| l.link.clone()).collect();
    assert_eq!(names, vec![link("k2"), link("k5"), link("k2so")]);
    assert!(plan.cli_links.iter().filter(|l| l.shared).all(|l| !l.create), "the engine never creates a system link");
    // The helper's folder is the plan's.
    assert!(names.iter().all(|l| l.parent() == Some(Path::new(cli_root_link::SYSTEM_BIN))));
}

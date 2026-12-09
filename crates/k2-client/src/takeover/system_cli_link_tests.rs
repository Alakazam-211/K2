//! The after-switch offer for the system command links (12-09): which
//! targets are safe to replace, when it asks, that it asks once, and the
//! exact commands it runs.

use std::path::{Path, PathBuf};

use super::os::Kind;
use super::system_cli_link::*;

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
    // Relative to the link's folder.
    let rel = PathBuf::from("../../../Applications/K2.app/Contents/Resources/_up_/cli/k2");
    assert!(matches!(j(Kind::Link(rel)), LinkNow::Foreign(_)), "a target with .. is never judged by its name");
}

#[test]
fn a_link_already_into_this_app_is_left_as_it_is() {
    assert_eq!(j(Kind::Link(K5_CLI.into())), LinkNow::Ours);
    assert_eq!(j(Kind::Link("/Applications/K5.app/Contents/MacOS/k5".into())), LinkNow::Ours, "its own k5 binary");
}

#[test]
fn anything_else_is_never_touched() {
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

fn facts() -> Facts {
    Facts {
        switched: true,
        no_other_users: true,
        asked: false,
        links: vec![
            (link("k2"), Kind::Link(K2_CLI.into())),
            (link("k5"), Kind::Missing),
            (link("k2so"), Kind::Link("/opt/other/k2so".into())),
        ],
        target: K5_CLI.into(),
        old_app: K2_APP.into(),
        new_app: K5_APP.into(),
    }
}

#[test]
fn the_offer_names_only_the_links_into_k2_app_and_never_creates_one() {
    let fixes = offer(&facts()).expect("an offer");
    assert_eq!(fixes, vec![Fix { link: link("k2"), old: K2_CLI.into(), target: K5_CLI.into() }]);
}

#[test]
fn no_offer_before_the_switch_while_another_account_uses_k2_or_once_asked() {
    assert_eq!(offer(&Facts { switched: false, ..facts() }), None);
    assert_eq!(offer(&Facts { no_other_users: false, ..facts() }), None);
    assert_eq!(offer(&Facts { asked: true, ..facts() }), None);
    let mut done = facts();
    done.links[0].1 = Kind::Link(K5_CLI.into());
    assert_eq!(offer(&done), None, "nothing left to repoint");
}

#[test]
fn the_root_script_checks_each_target_again_then_replaces_the_link_itself() {
    let fixes = vec![
        Fix { link: link("k2"), old: K2_CLI.into(), target: K5_CLI.into() },
        Fix { link: link("k5"), old: K2_CLI.into(), target: K5_CLI.into() },
    ];
    assert_eq!(
        root_script(&fixes),
        format!(
            "[ \"$(/usr/bin/readlink '/usr/local/bin/k2')\" = '{K2_CLI}' ] && /bin/ln -sfh '{K5_CLI}' '/usr/local/bin/k2' && \
             [ \"$(/usr/bin/readlink '/usr/local/bin/k5')\" = '{K2_CLI}' ] && /bin/ln -sfh '{K5_CLI}' '/usr/local/bin/k5'"
        )
    );
    assert_eq!(
        manual_command(&fixes),
        format!("sudo ln -sfh '{K5_CLI}' '/usr/local/bin/k2' && sudo ln -sfh '{K5_CLI}' '/usr/local/bin/k5'")
    );
}

#[test]
fn quoting_holds_for_quotes_spaces_and_backslashes() {
    assert_eq!(shell_quote("a b"), "'a b'");
    assert_eq!(shell_quote("it's"), r"'it'\''s'");
    assert_eq!(applescript_string(r#"say "hi" \ there"#), r#""say \"hi\" \\ there""#);
    let fixes = vec![Fix { link: link("k2"), old: "/Applications/K2.app/it's/k2".into(), target: "/Applications/K5 Beta.app/cli/k2".into() }];
    let script = admin_applescript(&fixes, "K5 wants to point the k2 command at K5.");
    assert!(script.starts_with("do shell script \"[ \\\"$(/usr/bin/readlink '/usr/local/bin/k2')\\\" = '/Applications/K2.app/it'\\\\''s/k2' ]"), "{script}");
    assert!(script.ends_with(" with prompt \"K5 wants to point the k2 command at K5.\" with administrator privileges"), "{script}");
}

fn scratch() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-cli-link-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_answer_is_recorded_once_and_then_it_never_asks_again() {
    let root = scratch();
    let dir = root.join("journal");
    assert!(!asked_in(&dir));
    assert_eq!(recorded_in(&dir), None);
    record_in(&dir, Answer::Declined, 1_800_000_000).unwrap();
    assert!(asked_in(&dir));
    assert_eq!(recorded_in(&dir), Some(Answer::Declined));
    // A later answer doesn't replace the first.
    record_in(&dir, Answer::Repointed, 1_800_000_100).unwrap();
    assert_eq!(recorded_in(&dir), Some(Answer::Declined));
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join(ASKED_FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert_eq!(offer(&Facts { asked: asked_in(&dir), ..facts() }), None);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_unreadable_record_still_counts_as_asked() {
    let root = scratch();
    std::fs::write(root.join(ASKED_FILE), b"not json").unwrap();
    assert!(asked_in(&root), "fails toward never asking again");
    assert_eq!(recorded_in(&root), None);
    std::fs::remove_dir_all(&root).unwrap();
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
    assert!(plan.cli_links.iter().filter(|l| l.shared).all(|l| !l.create), "a system link is never created");
}

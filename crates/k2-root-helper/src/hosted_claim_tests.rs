//! `helper hosted-claim-remove` (protocol 20) over the temp root and fakes
//! of `tests.rs`: it removes exactly the marker, treats absent as done,
//! refuses a link, a folder, another owner's file and an unsafe folder, is
//! the daemon's call alone, and takes no argv or stdin.

use super::*;

fn marker(t: &T) -> PathBuf {
    t.p(HOSTED_CLAIM_MARKER)
}

/// The provisioner's marker: a 0600 regular file in the 0755 folder.
fn write_marker(t: &T) {
    std::fs::write(marker(t), b"K2 hosted first-owner claim marker\n").unwrap();
    std::fs::set_permissions(marker(t), std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn remove(t: &T) -> crate::Outcome {
    t.call(&["helper", "hosted-claim-remove"])
}

#[test]
fn removes_the_marker_and_nothing_else_then_answers_absent() {
    let t = box_root();
    write_marker(&t);
    let toml_before = std::fs::read(t.p(DAEMON_TOML)).unwrap();
    let v = cli_json(&remove(&t));
    assert_eq!(v["result"], "removed", "{v}");
    assert!(std::fs::symlink_metadata(marker(&t)).is_err(), "the marker is gone");
    // Its neighbour in the same root folder is untouched, and the folder stays.
    assert_eq!(std::fs::read(t.p(DAEMON_TOML)).unwrap(), toml_before);
    assert!(t.p(CONFIG_DIR).is_dir());
    let line: serde_json::Value = serde_json::from_str(&t.audit.0.borrow().last().unwrap().clone()).unwrap();
    assert_eq!(
        (line["verb"].as_str(), line["marker"].as_str(), line["class"].as_str()),
        (Some("helper hosted-claim-remove"), Some("removed"), Some("daemon"))
    );
    // Already absent is success; a second call changes nothing.
    let v = cli_json(&remove(&t));
    assert_eq!(v["result"], "absent", "{v}");
    // No process was run for any of it.
    assert!(t.non_query_calls().is_empty(), "{:?}", t.non_query_calls());
    // No folder at all: absent too. (The verb itself: without daemon.toml,
    // which lives in that folder, the caller check refuses first.)
    std::fs::remove_file(t.p(DAEMON_TOML)).unwrap();
    std::fs::remove_dir(t.p(CONFIG_DIR)).unwrap();
    assert_eq!(crate::hosted_claim::remove(&t.ctx).expect("absent")["result"], "absent");
}

#[test]
fn a_link_in_the_markers_place_is_refused_and_neither_it_nor_its_target_is_touched() {
    let t = box_root();
    let victim = t.p("/etc/victim");
    std::fs::write(&victim, b"keep me\n").unwrap();
    symlink(&victim, marker(&t)).unwrap();
    let o = remove(&t);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("symlink"), "{}", o.stderr);
    assert!(std::fs::symlink_metadata(marker(&t)).unwrap().file_type().is_symlink(), "the link stays");
    assert_eq!(std::fs::read(&victim).unwrap(), b"keep me\n");
    // A dangling link too.
    std::fs::remove_file(&victim).unwrap();
    assert_eq!(remove(&t).code, exit::STATE);
    assert!(std::fs::symlink_metadata(marker(&t)).is_ok(), "the dangling link stays");
}

#[test]
fn a_folder_or_another_owners_file_in_the_markers_place_is_refused() {
    let mut t = box_root();
    // A folder at the path is not the marker.
    std::fs::create_dir(marker(&t)).unwrap();
    let o = remove(&t);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("not a regular file"), "{}", o.stderr);
    assert!(marker(&t).is_dir());
    std::fs::remove_dir(marker(&t)).unwrap();
    // A file whose owner isn't root (the test's root_uid stands in for 0).
    write_marker(&t);
    // SAFETY: getuid has no preconditions.
    let me = unsafe { libc::getuid() };
    t.ctx.root_uid = me + 1;
    let o = remove(&t);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("root-owned") || o.stderr.contains("not owned by root"), "{}", o.stderr);
    assert!(marker(&t).is_file(), "another owner's file is left alone");
    t.ctx.root_uid = me;
    assert_eq!(cli_json(&remove(&t))["result"], "removed");
}

/// The checks alone, for what a non-root test can't make on disk: a file
/// owned by someone other than root inside root's folder.
#[test]
fn the_checks_refuse_another_owners_file_a_link_and_an_unsafe_folder() {
    use crate::fsx::Kind;
    use crate::hosted_claim::{check_folder, check_marker};
    assert_eq!(check_marker(Kind::File, 0, 0), Ok(()));
    let refused = |r: crate::ctx::HResult<()>, want: &str| {
        let f = r.expect_err(want);
        assert_eq!(f.code, exit::STATE);
        assert!(f.msg.contains(want), "{} should say {want}", f.msg);
    };
    refused(check_marker(Kind::File, 1001, 0), "not owned by root");
    refused(check_marker(Kind::Symlink, 0, 0), "symlink");
    refused(check_marker(Kind::Dir, 0, 0), "not a regular file");
    refused(check_marker(Kind::Other, 0, 0), "not a regular file");
    assert_eq!(check_folder(0, 0o040755, 0), Ok(()));
    refused(check_folder(1001, 0o040755, 0), "not root-owned");
    refused(check_folder(0, 0o040775, 0), "group/other-writable");
    refused(check_folder(0, 0o040757, 0), "group/other-writable");
}

#[test]
fn an_unsafe_marker_folder_is_refused() {
    let t = box_root();
    write_marker(&t);
    for mode in [0o775, 0o757] {
        std::fs::set_permissions(t.p(CONFIG_DIR), std::fs::Permissions::from_mode(mode)).unwrap();
        let o = remove(&t);
        assert_eq!(o.code, exit::STATE, "{mode:o}: {}", o.stderr);
        assert!(o.stderr.contains("group/other-writable"), "{}", o.stderr);
        assert!(marker(&t).is_file());
    }
    std::fs::set_permissions(t.p(CONFIG_DIR), std::fs::Permissions::from_mode(0o755)).unwrap();
    // The folder itself a link to a look-alike: never followed. (The verb
    // itself: through the link the caller check can't read daemon.toml and
    // refuses first.)
    let real = t.p("/etc/k2-root-helper-real");
    std::fs::rename(t.p(CONFIG_DIR), &real).unwrap();
    symlink(&real, t.p(CONFIG_DIR)).unwrap();
    let f = crate::hosted_claim::remove(&t.ctx).expect_err("a linked folder");
    assert_eq!(f.code, exit::STATE, "{}", f.msg);
    assert!(f.msg.contains("symlink") || f.msg.contains("not a directory"), "{}", f.msg);
    assert!(real.join("hosted-claim").is_file(), "nothing behind the link is removed");
}

#[test]
fn it_is_the_daemons_call_takes_no_argv_or_stdin_and_helper_version_names_it() {
    let t = box_root();
    write_marker(&t);
    // An agent (a child of the daemon) may not ask root to remove it.
    t.as_agent();
    assert_eq!(remove(&t).code, exit::NOT_DAEMON);
    assert!(marker(&t).is_file());
    t.as_daemon();
    for extra in ["/etc/k2-root-helper/hosted-claim", "/etc/passwd", "hosted-claim", "--force"] {
        assert_eq!(t.call(&["helper", "hosted-claim-remove", extra]).code, exit::ARGV, "{extra}");
        assert!(marker(&t).is_file(), "{extra}");
    }
    let o = crate::run(&t.ctx, &["helper", "hosted-claim-remove"], NoRead);
    assert_eq!(cli_json(&o)["result"], "removed");
    let v = cli_json(&t.call(&["helper", "version"]));
    assert_eq!(v["namespaces"]["hostedclaim"], true);
    assert_eq!(v["protocol"], 26, "26 is 0.47.2's agent walls record mode (W-B2); 25 is the first bump after 0.46.20 (sudo for agents, desktop x11-dir); 24 is 0.46.20's root owner reset; 20 is the first bump after 0.46.18; 21 (the report card's compliance read) is on top of it; 22 is 0.46.20's (fenced sessions' terminal devices)");
}

//! Join links, daemon side (prd-compute-join-links-v1): the script, the
//! line, what a card may ask for, and who may approve what.

use super::*;

#[test]
fn the_script_names_this_server_and_holds_no_secret() {
    let s = script_for("https://acme.k2.dev");
    assert!(s.starts_with("#!/bin/sh\n"), "a POSIX sh script");
    assert!(s.contains("SERVER=\"https://acme.k2.dev\""), "this server's address is baked in");
    assert!(!s.contains("@@"), "every placeholder is filled: {}", s.lines().filter(|l| l.contains("@@")).collect::<Vec<_>>().join("\n"));
    assert!(s.contains("/cli/compute/join/node?os=$OS&arch=$ARCH"), "asks this server which build");
    assert!(s.contains("didn't match the server's checksum, so nothing was installed"), "refuses a download whose SHA-256 differs");
    assert!(s.contains("--enroll - --name") && s.contains("< \"$TMP/code\""), "the code reaches k2-node on stdin only");
    assert!(s.contains("--label \"join.os=$OS\"") && s.contains("join.tools_missing"), "the machine's own facts ride as join.* labels");
    // The served script carries no code shape at all, only the pattern it checks.
    assert!(!regex_like_code(&s), "no join code in the script");
}

/// A literal `XXXXX-XXXXX.<16 hex>` anywhere but the usage examples.
fn regex_like_code(s: &str) -> bool {
    s.lines().filter(|l| !l.trim_start().starts_with('#')).any(|l| {
        l.split(|c: char| c.is_whitespace() || c == '"').any(|w| {
            k2_core::compute::proto::pairing::EnrollString::parse(w).is_some() && !w.contains("XXXXX")
        })
    })
}

#[test]
fn the_line_puts_the_code_after_the_script_never_in_the_url() {
    let l = line_for("https://acme.k2.dev", "ABCDE-FGHJK.0123456789abcdef", jl::Home::Private);
    assert_eq!(l, "curl -fsSL https://acme.k2.dev/cli/compute/join.sh | sudo sh -s -- ABCDE-FGHJK.0123456789abcdef");
    let l = line_for("https://acme.k2.dev", "ABCDE-FGHJK.0123456789abcdef", jl::Home::Leave);
    assert!(l.ends_with(" -- ABCDE-FGHJK.0123456789abcdef --leave-homes"), "{l}");
    let (url, _) = l.split_once(" | ").unwrap();
    assert!(!url.contains("ABCDE"), "the code is never in the URL (proxy and relay logs)");
}

#[test]
fn what_a_link_may_ask_for() {
    let n = new_link_from(&json!({}), true).unwrap();
    assert_eq!((n.uses, n.ttl_secs, n.pre_approve, n.home), (jl::DEFAULT_USES, jl::DEFAULT_TTL_SECS, false, jl::Home::Private), "defaults: 10 uses, 7 days, approval on");
    let n = new_link_from(&json!({"uses": 3, "expires": "24h", "label": "ryzen pool", "os": "linux", "home": "leave", "preApprove": true}), true).unwrap();
    assert_eq!((n.uses, n.ttl_secs, n.label.as_deref(), n.os.as_deref(), n.home, n.pre_approve), (3, 86_400, Some("ryzen pool"), Some("linux"), jl::Home::Leave, true));
    let n = new_link_from(&json!({"uses": 5, "preApprove": true, "autoApproveMax": 2}), true).unwrap();
    assert_eq!((n.pre_approve, n.auto_approve_max), (true, Some(2)), "an optional cap on automatic approval");
    assert_eq!(new_link_from(&json!({"preApprove": true, "autoApproveMax": null}), true).unwrap().auto_approve_max, None, "off by default");
    let e = new_link_from(&json!({"autoApproveMax": 2}), true).unwrap_err();
    assert!(e.hint.contains("needs automatic approval"), "{}", e.hint);
    let e = new_link_from(&json!({"uses": 3, "preApprove": true, "autoApproveMax": 4}), true).unwrap_err();
    assert!(e.hint.contains("1 to the link's uses (3)"), "{}", e.hint);
    let e = new_link_from(&json!({"preApprove": true}), false).unwrap_err();
    assert_eq!((e.code, e.status), (codes::BAD_REQUEST, 400));
    assert!(e.hint.contains("never on a card"), "{}", e.hint);
    for (body, want) in [
        (json!({"uses": 0}), "uses is 1 to 100"),
        (json!({"uses": -1}), "uses is a number"),
        (json!({"expires": "forever"}), "e.g. 30m, 24h or 7d"),
        (json!({"expires": "31d"}), "10 minutes to 30 days"),
        (json!({"home": "open"}), "private or leave"),
        (json!({"os": "windows"}), "linux or macos"),
    ] {
        let e = new_link_from(&body, true).unwrap_err();
        assert!(e.hint.contains(want), "{body}: {}", e.hint);
    }
}

fn node(state: &str, enrolled_by: &str) -> store::NodeRow {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    let c = db.lock();
    store::insert_pending_node(&c, "n1", "box-1", "fp", "pem", &Default::default(), enrolled_by, "123456", 1).unwrap();
    if state == "active" {
        store::confirm_node(&c, "n1", "owner", 2).unwrap();
    }
    store::node_by_id(&c, "n1").unwrap()
}

/// `join.sh` names the machine by the server's own rule: its
/// `node_name()` (run under `sh`, as `curl … | sudo sh` does) and
/// `k2_node_proto::names::from_hostname` agree on real hostnames.
#[test]
fn the_script_names_machines_by_the_servers_rule() {
    let start = SCRIPT_TEXT.find("# BEGIN node_name").expect("join.sh marks node_name()");
    let end = SCRIPT_TEXT.find("# END node_name").expect("join.sh marks node_name()'s end");
    let func = &SCRIPT_TEXT[start..end];
    let hosts = [
        "Box_A",
        "Box_A.local",
        "build-01.corp.example.com",
        ".local",
        "Alexs-MacBook_Pro.local",
        "DESKTOP-AB12CD",
        "Alex's MacBook Pro",
        "  node7--vin.  ",
        "café-01",
        "_.-",
        "!!!",
        "日本",
        &"a".repeat(40),
        &format!("{}_b", "a".repeat(31)),
    ];
    for h in hosts {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(format!("{func}\nprintf %s \"$(node_name \"$1\")\""))
            .arg("sh")
            .arg(h)
            .output()
            .expect("run sh");
        assert!(out.status.success(), "{h:?}: {}", String::from_utf8_lossy(&out.stderr));
        let got = String::from_utf8(out.stdout).unwrap();
        assert_eq!(got, k2_node_proto::names::from_hostname(h), "join.sh and the server differ on {h:?}");
    }
    assert_eq!(k2_node_proto::names::from_hostname("Box_A"), "box-a");
    assert_eq!(k2_node_proto::names::from_hostname("Box_A.local"), "box-a");
}

/// The approve card shows the name the server made next to the hostname
/// the machine reported; after a rename the card shows the new name.
#[test]
fn the_approve_card_shows_the_name_beside_the_reported_hostname() {
    let _db = k2_core::db::scoped_for_test();
    let db = k2_core::db::shared();
    let c = db.lock();
    let (_, link) = jl::create(&c, &NewLink::default(), "owner", 100).unwrap();
    let name = jl::pick_name("Alexs-MacBook_Pro", "abcdef0123456789", |_| false).unwrap();
    assert_eq!(name, "alexs-macbook-pro");
    store::insert_pending_node_via(&c, "n1", &name, "fp", "pem", &Default::default(), &format!("link:{}", link.id), "123456", 101, "code").unwrap();
    let facts: std::collections::BTreeMap<String, String> =
        [("hostname", "Alexs-MacBook_Pro.local"), ("os", "macos"), ("cpus", "10")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    jl::record_use(&c, &link.id, "n1", &name, &facts, "lan", "0.47.1", 101).unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    let line = crate::permission::actions::compute_join_links::says_line(&c, &n);
    assert!(line.starts_with("from hostname Alexs-MacBook_Pro.local · says: macos"), "{line}");
    // The owner renames it (the card's Rename is the same call).
    store::rename_node(&c, "n1", "alex-mbp").unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    assert_eq!(n.name, "alex-mbp");
    assert!(crate::permission::actions::compute_join_links::says_line(&c, &n).starts_with("from hostname Alexs-MacBook_Pro.local"));
    // A hostname that is already the name isn't repeated.
    store::rename_node(&c, "n1", "Alexs-MacBook_Pro.local").unwrap();
    let n = store::node_by_id(&c, "n1").unwrap();
    assert!(crate::permission::actions::compute_join_links::says_line(&c, &n).starts_with("says: "));
}

#[test]
fn only_machines_that_joined_by_link_and_wait_are_approvable() {
    assert_eq!(not_approvable(&node("pending", "link:jl-1")), None);
    let why = not_approvable(&node("pending", "owner")).unwrap();
    assert!(why.contains("one-time code") && why.contains("compute node confirm box-1"), "{why}");
    let why = not_approvable(&node("active", "link:jl-1")).unwrap();
    assert!(why.contains("approved already"), "{why}");
    // The code clients read, beside the words.
    assert_eq!(skip_reason(&node("pending", "owner")), "one_time_code");
    assert_eq!(skip_reason(&node("active", "link:jl-1")), "approved");
    let mut gone = node("pending", "link:jl-1");
    gone.state = "revoked".into();
    assert_eq!(skip_reason(&gone), "removed");
}

#[test]
fn approving_and_making_links_are_the_owners_alone() {
    let agent = Who::Agent { project_id: "p".into(), session_id: "s".into() };
    let shell = Who::Shell { project_id: "p".into(), session_id: "s".into() };
    let admin = Who::Login { username: "ann".into(), role: k2_core::connect_users::Role::Admin };
    for who in [&agent, &shell, &admin] {
        assert_eq!(approve(who, br#"{"all":true}"#).unwrap_err().code, codes::OWNER_ONLY, "{who:?} approves");
        assert_eq!(create(who, b"{}").unwrap_err().code, codes::OWNER_ONLY, "{who:?} makes a link");
        assert_eq!(approve_card(who, &[], "agent:x").unwrap_err().code, codes::OWNER_ONLY, "{who:?} on the card");
        assert_eq!(create_card(who, b"{}", "agent:x").unwrap_err().code, codes::OWNER_ONLY, "{who:?} on the card");
    }
    assert_eq!(approve(&Who::Invalid, b"{}").unwrap_err().code, "forbidden");
}

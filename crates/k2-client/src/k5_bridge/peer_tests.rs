//! T2 (extended), T2b, T30b, T45: the rules each identity is held to, over
//! made-up facts. The real signature reads are pending a Mac run.

use super::*;

const UID: u32 = 501;
const K5: &str = "/Applications/K5.app";

fn floor() -> Version {
    Version::parse("0.47.0").unwrap()
}

fn receiver() -> Identity {
    Identity::Receiver { floor: floor(), k5_app: PathBuf::from(K5) }
}

fn good_receiver() -> PeerFacts {
    PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(RECEIVER_ID.into()),
        cs_status: cs::VALID | cs::HARD | cs::KILL | cs::RUNTIME,
        entitlements: vec![],
        signed_version: Some("0.47.0".into()),
        running_cdhash: Some(vec![7; 20]),
        static_cdhash: Some(vec![7; 20]),
        brand_mark: Some("k5".into()),
        executable: Some(PathBuf::from(format!("{K5}/Contents/Helpers/K5 Handover.app/Contents/MacOS/k5-handover"))),
        translocated: false,
    }
}

fn good_k2_app() -> PeerFacts {
    PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(K2_APP_ID.into()),
        cs_status: cs::VALID | cs::RUNTIME,
        brand_mark: Some("k2".into()),
        executable: Some("/Applications/K2.app/Contents/MacOS/k2".into()),
        ..Default::default()
    }
}

fn good_k5_daemon() -> PeerFacts {
    PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(K5_DAEMON_ID.into()),
        cs_status: cs::VALID | cs::RUNTIME,
        entitlements: vec![DISABLE_LIBRARY_VALIDATION.into()],
        brand_mark: Some("k5".into()),
        ..Default::default()
    }
}

fn code(r: Result<(), Refusal>) -> &'static str {
    r.err().map(|e| e.code).unwrap_or("ok")
}

#[test]
fn the_good_peers_pass() {
    assert_eq!(code(check(&receiver(), &good_receiver(), UID)), "ok");
    assert_eq!(code(check(&Identity::K2App, &good_k2_app(), UID)), "ok");
    assert_eq!(code(check(&Identity::K5Daemon, &good_k5_daemon(), UID)), "ok");
}

/// T2 (extended): every receiver that must be refused, and the reason.
#[test]
fn t2_receiver_refusals() {
    type Change = Box<dyn Fn(&mut PeerFacts)>;
    let cases: Vec<(&str, Change, &str)> = vec![
        // Ad hoc, another team, our team's Apple Development or App Store
        // certificate, `dev.k5.preview.app.handover`: the Developer ID
        // requirement for dev.k5.app.handover fails (the signature read
        // reports it; the requirement text is pinned below).
        ("ad hoc / other team / development cert", Box::new(|f| f.satisfies_requirement = false), "peer-check:requirement"),
        ("preview id", Box::new(|f| f.identifier = Some("dev.k5.preview.app.handover".into())), "peer-check:identifier"),
        ("older K5 below the floor", Box::new(|f| f.signed_version = Some("0.46.99".into())), "k5-too-old"),
        ("an RC of the floor", Box::new(|f| f.signed_version = Some("0.47.0-rc.3".into())), "k5-too-old"),
        ("unreadable version", Box::new(|f| f.signed_version = None), "k5-too-old"),
        ("garbage version", Box::new(|f| f.signed_version = Some("v0.47".into())), "k5-too-old"),
        ("get-task-allow flag", Box::new(|f| f.cs_status |= cs::GET_TASK_ALLOW), "peer-check:flags"),
        (
            "get-task-allow entitlement",
            Box::new(|f| f.entitlements.push("com.apple.security.get-task-allow".into())),
            "peer-check:entitlement",
        ),
        (
            "disable-library-validation",
            Box::new(|f| f.entitlements.push("com.apple.security.cs.disable-library-validation".into())),
            "peer-check:entitlement",
        ),
        (
            "allow-dyld-environment-variables",
            Box::new(|f| f.entitlements.push("com.apple.security.cs.allow-dyld-environment-variables".into())),
            "peer-check:entitlement",
        ),
        (
            "allow-unsigned-executable-memory",
            Box::new(|f| f.entitlements.push("com.apple.security.cs.allow-unsigned-executable-memory".into())),
            "peer-check:entitlement",
        ),
        ("debugger attached", Box::new(|f| f.cs_status |= cs::DEBUGGED), "peer-check:flags"),
        ("not valid now", Box::new(|f| f.cs_status &= !cs::VALID), "peer-check:flags"),
        ("no hardened runtime", Box::new(|f| f.cs_status &= !cs::RUNTIME), "peer-check:flags"),
        ("no hard", Box::new(|f| f.cs_status &= !cs::HARD), "peer-check:flags"),
        ("no kill", Box::new(|f| f.cs_status &= !cs::KILL), "peer-check:flags"),
        ("xy brand mark", Box::new(|f| f.brand_mark = Some("xy".into())), "peer-check:brand"),
        ("k2 brand mark", Box::new(|f| f.brand_mark = Some("k2".into())), "peer-check:brand"),
        ("no brand mark", Box::new(|f| f.brand_mark = None), "peer-check:brand"),
        ("translocated", Box::new(|f| f.translocated = true), "peer-check:translocated"),
        (
            "outside the checked K5.app",
            Box::new(|f| f.executable = Some("/Users/x/Downloads/K5.app/Contents/Helpers/K5 Handover.app/Contents/MacOS/k5-handover".into())),
            "peer-check:path",
        ),
        ("another user", Box::new(|f| f.uid = 502), "peer-check:uid"),
    ];
    for (name, change, want) in cases {
        let mut f = good_receiver();
        change(&mut f);
        assert_eq!(code(check(&receiver(), &f, UID)), want, "{name}");
    }
}

/// T2b: the version must come from the code that is running.
#[test]
fn t2b_cdhash_mismatch_is_refused() {
    for (running, stat) in [
        (Some(vec![1; 20]), Some(vec![2; 20])), // the version read from one copy, another running
        (None, Some(vec![2; 20])),
        (Some(vec![1; 20]), None),
        (Some(vec![]), Some(vec![])),
    ] {
        let mut f = good_receiver();
        f.running_cdhash = running;
        f.static_cdhash = stat;
        assert_eq!(code(check(&receiver(), &f, UID)), "peer-check:cdhash");
    }
}

/// T48 through the receiver check: the floor raised to 0.47.2 refuses 0.47.1.
#[test]
fn t48_a_raised_floor_holds_in_the_check() {
    let who = Identity::Receiver { floor: Version::parse("0.47.2").unwrap(), k5_app: PathBuf::from(K5) };
    let mut f = good_receiver();
    f.signed_version = Some("0.47.1".into());
    assert_eq!(code(check(&who, &f, UID)), "k5-too-old");
    f.signed_version = Some("0.47.2".into());
    assert_eq!(code(check(&who, &f, UID)), "ok");
}

/// T30b / T50: app-set only from K2's app; a receiver can't pass as the
/// app, and the app can't pass as a receiver.
#[test]
fn t30b_t50_each_verb_has_one_identity() {
    assert_ne!(code(check(&Identity::K2App, &good_receiver(), UID)), "ok");
    assert_ne!(code(check(&receiver(), &good_k2_app(), UID)), "ok");
    let mut f = good_k2_app();
    f.cs_status |= cs::DEBUGGED;
    assert_eq!(code(check(&Identity::K2App, &f, UID)), "peer-check:flags");
    let mut f = good_k2_app();
    f.brand_mark = Some("xy".into());
    assert_eq!(code(check(&Identity::K2App, &f, UID)), "peer-check:brand");
    let mut f = good_k2_app();
    f.satisfies_requirement = false;
    assert_eq!(code(check(&Identity::K2App, &f, UID)), "peer-check:requirement");
}

/// get-task-allow, as the flag or as the entitlement, is refused for every
/// identity; the daemons' tolerated disable-library-validation is not.
#[test]
fn get_task_allow_is_refused_for_every_identity() {
    let mut k2_daemon = good_k5_daemon();
    k2_daemon.identifier = Some(K2_DAEMON_ID.into());
    k2_daemon.brand_mark = Some("k2".into());
    let cases = [
        (receiver(), good_receiver()),
        (Identity::K2App, good_k2_app()),
        (Identity::K2Daemon, k2_daemon),
        (Identity::K5Daemon, good_k5_daemon()),
    ];
    for (who, good) in cases {
        assert_eq!(code(check(&who, &good, UID)), "ok", "{who:?}");
        let mut f = good.clone();
        f.entitlements.push("com.apple.security.get-task-allow".into());
        assert_eq!(code(check(&who, &f, UID)), "peer-check:entitlement", "{who:?} entitlement");
        let mut f = good.clone();
        f.cs_status |= cs::GET_TASK_ALLOW;
        assert_eq!(code(check(&who, &f, UID)), "peer-check:flags", "{who:?} flag");
        let mut f = good.clone();
        f.cs_status |= cs::DEBUGGED;
        assert_eq!(code(check(&who, &f, UID)), "peer-check:flags", "{who:?} debugged");
        let mut f = good.clone();
        f.cs_status &= !cs::RUNTIME;
        assert_eq!(code(check(&who, &f, UID)), "peer-check:flags", "{who:?} runtime");
        let mut f = good.clone();
        f.brand_mark = Some("xy".into());
        assert_eq!(code(check(&who, &f, UID)), "peer-check:brand", "{who:?} brand");
        let mut f = good;
        f.uid += 1;
        assert_eq!(code(check(&who, &f, UID)), "peer-check:uid", "{who:?} uid");
    }
}

/// The app holds the socket's listener to K2's daemon before it sends.
#[test]
fn the_app_sends_only_to_k2s_daemon() {
    let mut d = good_k5_daemon();
    d.identifier = Some(K2_DAEMON_ID.into());
    d.brand_mark = Some("k2".into());
    assert_eq!(code(check(&Identity::K2Daemon, &d, UID)), "ok");
    assert_ne!(code(check(&Identity::K2Daemon, &good_k5_daemon(), UID)), "ok");
    assert_ne!(code(check(&Identity::K2Daemon, &good_k2_app(), UID)), "ok");
    let mut squat = d.clone();
    squat.satisfies_requirement = false;
    assert_eq!(code(check(&Identity::K2Daemon, &squat, UID)), "peer-check:requirement");
}

/// T45: the lock goes only to K5's daemon.
#[test]
fn t45_only_k5s_daemon_gets_the_lock() {
    let mut k2_daemon = good_k5_daemon();
    k2_daemon.identifier = Some(K2_DAEMON_ID.into());
    k2_daemon.brand_mark = Some("k2".into());
    assert_ne!(code(check(&Identity::K5Daemon, &k2_daemon, UID)), "ok", "a K2 daemon");
    let mut ad_hoc = good_k5_daemon();
    ad_hoc.satisfies_requirement = false;
    assert_eq!(code(check(&Identity::K5Daemon, &ad_hoc, UID)), "peer-check:requirement");
    let mut k5_app = good_k5_daemon();
    k5_app.identifier = Some("dev.k5.app".into());
    assert_eq!(code(check(&Identity::K5Daemon, &k5_app, UID)), "peer-check:identifier");
    let mut debugged = good_k5_daemon();
    debugged.cs_status |= cs::DEBUGGED;
    assert_eq!(code(check(&Identity::K5Daemon, &debugged, UID)), "peer-check:flags");
    let mut gta = good_k5_daemon();
    gta.entitlements.push("com.apple.security.get-task-allow".into());
    assert_eq!(code(check(&Identity::K5Daemon, &gta, UID)), "peer-check:entitlement");
}

/// K5's daemon holds the takeover socket's listener to K5's app (PRD
/// 11.3): K5's signed app passes; K2's app, K5's daemon, a debugged or
/// get-task-allow app, another user, and an app with K2's mark don't.
#[test]
fn only_k5s_app_passes_as_the_takeover_listener() {
    let k5_app = || PeerFacts {
        uid: UID,
        satisfies_requirement: true,
        identifier: Some(K5_APP_ID.into()),
        cs_status: cs::VALID | cs::RUNTIME,
        brand_mark: Some("k5".into()),
        ..Default::default()
    };
    assert_eq!(code(check(&Identity::K5App, &k5_app(), UID)), "ok");
    assert!(Identity::K5App.requirement().ends_with("identifier \"dev.k5.app\""));
    assert_eq!(code(check(&Identity::K5App, &good_k2_app(), UID)), "peer-check:identifier");
    assert_eq!(code(check(&Identity::K5App, &good_k5_daemon(), UID)), "peer-check:identifier");
    let mut marked_k2 = k5_app();
    marked_k2.brand_mark = Some("k2".into());
    assert_eq!(code(check(&Identity::K5App, &marked_k2, UID)), "peer-check:brand");
    let mut debugged = k5_app();
    debugged.cs_status |= cs::DEBUGGED;
    assert_eq!(code(check(&Identity::K5App, &debugged, UID)), "peer-check:flags");
    let mut gta = k5_app();
    gta.entitlements.push("com.apple.security.get-task-allow".into());
    assert_eq!(code(check(&Identity::K5App, &gta, UID)), "peer-check:entitlement");
    let mut ad_hoc = k5_app();
    ad_hoc.satisfies_requirement = false;
    assert_eq!(code(check(&Identity::K5App, &ad_hoc, UID)), "peer-check:requirement");
    assert_eq!(code(check(&Identity::K5App, &k5_app(), UID + 1)), "peer-check:uid");
}

#[test]
fn the_requirement_pins_developer_id_team_and_identifier() {
    let r = developer_id_requirement(RECEIVER_ID);
    assert!(r.starts_with("anchor apple generic"));
    assert!(r.contains("certificate 1[field.1.2.840.113635.100.6.2.6] exists"), "Developer ID intermediate");
    assert!(r.contains("certificate leaf[field.1.2.840.113635.100.6.1.13] exists"), "Developer ID leaf");
    assert!(r.contains("certificate leaf[subject.OU] = \"36B8R93HXV\""));
    assert!(r.ends_with("identifier \"dev.k5.app.handover\""));
    assert_eq!(receiver().requirement(), r);
    assert!(Identity::K5Daemon.requirement().ends_with("identifier \"dev.k5.app.daemon\""));
    assert!(Identity::K2App.requirement().ends_with("identifier \"dev.k2.app\""));
}

/// The ids K2 holds K5 to come from K5's own brand file: its bundle id is
/// `dev.k5.app`, so its helper and daemon are `dev.k5.app.handover` and
/// `dev.k5.app.daemon` (the brand's helper naming, L1/L8).
#[cfg(k2_bridge_serve)]
#[test]
fn the_k5_ids_match_k5s_brand_file() {
    let text = include_str!("../../../../brand/k5/brand.toml");
    assert!(text.lines().any(|l| l.trim() == "bundle_id = \"dev.k5.app\""), "brand/k5 bundle id changed");
    assert_eq!(K5_DAEMON_ID, "dev.k5.app.daemon");
    assert_eq!(RECEIVER_ID, "dev.k5.app.handover");
    assert_eq!(K2_APP_ID, crate::brand::ids::APP, "this build is brand k2");
}

#[test]
fn brand_marks_are_whole_blocks() {
    // The mark's bytes come from its own file (k2_brand::mark::test_mark,
    // built at run time: a literal with the prefix and an id would sit in
    // this test binary's own data, where padding NULs after it can make it
    // read as a second mark in the last check below). The bare prefix is
    // the empty id's mark up to its first NUL.
    let mark = k2_brand::mark::test_mark("k5");
    let bare = k2_brand::mark::test_mark("");
    let prefix: &[u8] = &bare[..bare.iter().position(|b| *b == 0).unwrap()];
    let mut bin = [&b"junk "[..], prefix, &b" more text k5 then"[..]].concat();
    bin.extend_from_slice(&mark);
    bin.extend_from_slice(b"tail");
    assert_eq!(brand_mark_in(&bin).as_deref(), Some("k5"));
    // The bare prefix alone (a string elsewhere) is not a mark.
    assert_eq!(brand_mark_in(&[prefix, &b"k5"[..]].concat()), None);
    assert_eq!(brand_mark_in(&[prefix, &b"k5"[..], "x".repeat(33).as_bytes()].concat()), None);
    // Two different marks: none.
    let other = k2_brand::mark::test_mark("xy");
    let mut two = bin.clone();
    two.extend_from_slice(&other);
    assert_eq!(brand_mark_in(&two), None);
    // This test binary carries brand k2's mark (the session values read
    // it, so the linker keeps it).
    let me = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    assert_eq!(crate::brand::session::session_env()[0].1, k2_brand::BRAND_ID);
    assert_eq!(brand_mark_in(&me).as_deref(), Some(k2_brand::BRAND_ID));
}

//! `k5-cli compute node share|shares`, `compute shared`, `compute share
//! settings` and `compute node servers <node> max` (0.46.20, share by
//! assign) against the shell CLI's `cli/k2`, on the parity rig
//! ([`common::parity`]): the same requests, stdout, stderr and exit code.
//! The k5 binary hands these verbs to the shell ([`Compare::Shell`]):
//! each case proves it does, with the shell's own answer.

#![cfg(unix)]

mod common;

use common::parity::*;

const VERB: &str = "compute";

/// The binary hands these verbs to the shell: both sides reach the daemon
/// through it, read by its rules ([`Compare::Shell`]).
fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

fn one(name: &'static str, args: &'static [&'static str], body: &'static str, code: i32) -> Case {
    shell(case(name, args, &[], vec![ok(body)], owner_and_port, code, 1))
}

fn words(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    shell(case(name, args, &[], vec![], owner_and_port, code, 0))
}

const MAX: &str = r#"{"ok":true,"node":"mini","max":4}"#;

const HELD: &str = r#"{"held":true,"request":{"id":"car_0123456789abcdef","summary":"Share mini with partner.example?"},"card":{"title":"Share mini with partner.example?","body":"partner.example gets its own folders on mini.\nYou can narrow, pause or stop this at any time."},"offer":{"id":"0123456789abcdef0123456789abcdef"}}"#;

const SHARES: &str = r#"{"byAssign":true,"offers":[{"id":"0123456789abcdef0123456789abcdef","node":"mini","peerHost":"partner.example","trust":"team","state":"sent","stateText":"waiting to accept"},{"id":"fedcba9876543210fedcba9876543210","node":"mini","peerHost":"other.example","trust":"own","state":"failed"}]}"#;

const SHARES_OFF: &str = r#"{"byAssign":false,"offers":[]}"#;

const SHARED: &str = r#"{"offersIn":true,"byAssign":true,"offers":[{"id":"0123456789abcdef0123456789abcdef","card":{"title":"owner.example offers you a computer","body":"owner.example shares mini with this server.\nYour share: 1 job at a time."}}],"shared":[{"node":{"name":"mini"},"ownerHost":"owner.example","state":"joined"}]}"#;

const SHARED_OFF: &str = r#"{"offersIn":false,"byAssign":true,"offers":[],"shared":[]}"#;

const SETTINGS: &str = r#"{"byAssign":true,"offersIn":false,"seatRequestsIn":false}"#;

#[test]
fn compute_share_by_assign() {
    let rig = Rig::new(VERB, "sharebyassign");
    let v = vec![
        // covers: compute node servers max
        one("servers max", &["node", "servers", "mini", "max", "4"], MAX, 0),
        words("servers max, out of range", &["node", "servers", "mini", "max", "9"], 2),
        words("servers max, no value", &["node", "servers", "mini", "max"], 2),
        // covers: compute node share
        one(
            "share, held for the owner",
            &["node", "share", "mini", "--with", "partner.example", "--for", "30d", "--jobs", "2"],
            HELD,
            2,
        ),
        words("share, no --with", &["node", "share", "mini"], 2),
        words("share, no node", &["node", "share", "--with", "p.example"], 2),
        // covers: compute node shares
        one("shares", &["node", "shares", "mini"], SHARES, 0),
        one("shares, sharing off", &["node", "shares"], SHARES_OFF, 0),
        // covers: compute node shares --json
        one("shares --json", &["node", "shares", "--json"], SHARES, 0),
        // covers: compute shared
        one("shared", &["shared"], SHARED, 0),
        one("shared, offers off", &["shared"], SHARED_OFF, 0),
        // covers: compute shared --json
        one("shared --json", &["shared", "--json"], SHARED, 0),
        // covers: compute share settings
        one("share settings", &["share", "settings"], SETTINGS, 0),
        words("share, no settings word", &["share"], 2),
        // covers: compute share settings --json
        one("share settings --json", &["share", "settings", "--json"], SETTINGS, 0),
    ];
    for c in v {
        rig.check(&c);
    }
}

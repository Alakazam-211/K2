//! `k5-cli compute join-link create|list|revoke` and `compute node
//! approve|reject` (0.47.2, compute join links) against the shell CLI's
//! `cli/k2`, on the parity rig ([`common::parity`]): the same requests,
//! stdout, stderr and exit code. The k5 binary hands these verbs to the
//! shell ([`Compare::Shell`]): each case proves it does, with the shell's
//! own answer.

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

const CREATED: &str = r#"{"link":{"id":"jl_0123456789ab","label":"lab","uses":10,"used":0,"expiresAt":1893456000,"state":"on"},"line":"curl -fsSL https://box.example/.k2/join.sh | sudo sh","code":"ABCDE-FGHIJ.0123456789abcdef","codeNote":"Shown once: keep it with the line.","note":"Each machine waits for your approval."}"#;

const LINKS: &str = r#"{"links":[{"id":"jl_0123456789ab","state":"on","used":2,"uses":10,"expiresAt":1893456000,"label":"lab"},{"id":"jl_ba9876543210","state":"off","used":1,"uses":1,"expiresAt":1893456000,"preApprove":true}],"pending":[{"name":"rig4","linkId":"jl_0123456789ab","linkLabel":"lab","route":"tunnel","joinedAt":1893400000,"sas":"4821","says":{"os":"linux","os_version":"6.8","arch":"x86_64","cpus":"16","mem_mb":"65536","disk_free_gb":"400","tools_missing":"cmake"}}],"unconfirmed":[{"name":"rig5","linkId":"jl_ba9876543210"}],"unconfirmedNote":"no * secrets or git, no placed jobs until you confirm."}"#;

const NO_LINKS: &str = r#"{"links":[],"pending":[],"unconfirmed":[]}"#;

const REVOKED: &str = r#"{"link":{"id":"jl_0123456789ab","used":2,"uses":10}}"#;

const APPROVED: &str = r#"{"approved":["rig4"],"skipped":[{"node":"rig6","why":"removed since you asked"}],"autoGranted":["k2"]}"#;

const REJECTED: &str = r#"{"rejected":["rig4"],"revokedLinks":["jl_0123456789ab"]}"#;

const NONE_WAITING: &str = r#"{"approved":[]}"#;

#[test]
fn compute_join_links() {
    let rig = Rig::new(VERB, "joinlinks");
    let v = vec![
        // covers: compute join-link create
        one("create", &["join-link", "create", "--uses", "10", "--expires", "7d", "--label", "lab"], CREATED, 0),
        words("create, uses not a number", &["join-link", "create", "--uses", "ten"], 2),
        words("create, unknown flag", &["join-link", "create", "--nope"], 2),
        // covers: compute join-link create --json
        one("create --json", &["join-link", "create", "--os", "linux", "--json"], CREATED, 0),
        // covers: compute join-link list
        one("list", &["join-link", "list"], LINKS, 0),
        one("list, none", &["join-link", "list"], NO_LINKS, 0),
        // covers: compute join-link list --json
        one("list --json", &["join-link", "list", "--json"], LINKS, 0),
        // covers: compute join-link revoke
        one("revoke", &["join-link", "revoke", "jl_0123456789ab"], REVOKED, 0),
        words("revoke, no id", &["join-link", "revoke"], 2),
        words("join-link, unknown verb", &["join-link", "nope"], 2),
        // covers: compute node approve
        one("approve", &["node", "approve", "rig4", "rig6"], APPROVED, 0),
        one("approve, none waiting", &["node", "approve", "rig4"], NONE_WAITING, 0),
        words("approve, no machine", &["node", "approve"], 2),
        words("approve, --revoke-link is reject's", &["node", "approve", "rig4", "--revoke-link"], 2),
        // covers: compute node reject
        one("reject --revoke-link", &["node", "reject", "rig4", "--revoke-link"], REJECTED, 0),
        words("reject, names and --all", &["node", "reject", "rig4", "--all"], 2),
    ];
    for c in v {
        rig.check(&c);
    }
}

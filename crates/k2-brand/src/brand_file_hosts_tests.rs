//! Tests for the host rules (`brand_file_hosts.rs`) on copies of
//! brand/xy, and for the edge keys the repo's brand files hold.

use super::hosts::names_k2_dev;
use super::tests::{default_fields, default_file, refused, repo};
use super::*;
use std::path::PathBuf;

/// brand/xy's own file.
fn xy_text() -> String {
    std::fs::read_to_string(repo("brand/xy/brand.toml")).expect("read brand/xy")
}

/// brand/xy's file with `from` replaced by `to` (it holds `from` once).
fn xy_with(from: &str, to: &str) -> String {
    let xy = xy_text();
    assert_eq!(xy.matches(from).count(), 1, "brand/xy holds {from:?} once");
    xy.replacen(from, to, 1)
}

/// The password rule: a copy of brand/xy whose sign-in edge's zone is
/// ours, or under ours, is refused, naming the rule.
#[test]
fn xy_with_a_k2_dev_app_zone_is_refused() {
    let app = "app = \"app.desk.example.invalid\"";
    for (i, (to, zone)) in [("app.k2.dev", "k2.dev"), ("k2.dev", "k2.dev"), ("login.k5.dev", "k5.dev")].iter().enumerate() {
        refused(
            &format!("xy-app-ours-{i}"),
            &xy_with(app, &format!("app = {to:?}")),
            &format!("zones.app {to:?} is {zone} or a name under it: a password is typed on the sign-in edge, so a brand that isn't ours puts its app zone under its own domain, never k2.dev or k5.dev"),
        );
    }
}

/// The box zone rules: a copy of brand/xy whose site or mail is its box
/// zone or its sign-in edge's zone, or a name under one, or is one of
/// ours, is refused; so is a box zone of ours. `{server}` (each box's
/// own name) stays.
#[test]
fn xy_with_its_site_under_its_box_zone_is_refused() {
    let site = "site = \"https://desk.example.invalid\"";
    let shared = "the brand's site and mail never share a name with its boxes or its sign-in edge, whose zones hold its customers' names";
    for (i, (from, to, want)) in [
        (site, "site = \"https://www.box.desk.example.invalid\"", format!("links.site's host \"www.box.desk.example.invalid\" is zones.label \"box.desk.example.invalid\" or a name under it: {shared}")),
        (site, "site = \"https://box.desk.example.invalid/home\"", format!("links.site's host \"box.desk.example.invalid\" is zones.label \"box.desk.example.invalid\" or a name under it: {shared}")),
        (site, "site = \"https://app.desk.example.invalid\"", format!("links.site's host \"app.desk.example.invalid\" is zones.app \"app.desk.example.invalid\" or a name under it: {shared}")),
        (site, "site = \"https://desk.k5.dev\"", "links.site's host \"desk.k5.dev\" is k5.dev or a name under it: a brand that isn't ours has its site and mail under its own domain".to_string()),
        ("support_email = \"help@desk.example.invalid\"", "support_email = \"help@box.desk.example.invalid\"", format!("links.support_email's domain \"box.desk.example.invalid\" is zones.label \"box.desk.example.invalid\" or a name under it: {shared}")),
        ("contact_email = \"hello@desk.example.invalid\"", "contact_email = \"hello@mail.app.desk.example.invalid\"", format!("links.contact_email's domain \"mail.app.desk.example.invalid\" is zones.app \"app.desk.example.invalid\" or a name under it: {shared}")),
        ("system_from = \"noreply@{server}\"", "system_from = \"noreply@box.desk.example.invalid\"", format!("mail.system_from's domain \"box.desk.example.invalid\" is zones.label \"box.desk.example.invalid\" or a name under it: {shared}")),
        ("label = \"box.desk.example.invalid\"", "label = \"desk.k5.dev\"", "zones.label \"desk.k5.dev\" is k5.dev or a name under it: a brand that isn't ours names its boxes under its own domain, never k2.dev or k5.dev".to_string()),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-subzone-{i}"), &xy_with(from, to), want);
    }
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    assert_eq!(xy.fields.system_from, "noreply@{server}", "each box sends from its own name");
}

/// `[control]` is required of a brand that isn't ours: a copy of
/// brand/xy without it is refused, naming control.connect, so a
/// partner never takes our k2.dev endpoints by leaving the table out.
#[test]
fn xy_without_control_is_refused() {
    let xy = xy_text();
    let at = xy.find("\n[control]\n").expect("brand/xy has [control]") + 1;
    let end = xy[at..].find("\n[").map(|e| at + e + 1).expect("a table after [control]");
    refused(
        "xy-no-control",
        &format!("{}{}", &xy[..at], &xy[end..]),
        "control.connect is missing: a brand that isn't ours sets it on purpose (the default brand's is ours)",
    );
}

/// No value in a brand file that isn't ours names k2.dev: a copy of
/// brand/xy with a k2.dev feed, control endpoint, link or name is
/// refused, naming the field. brand/xy's own k5.dev twins load.
#[test]
fn xy_with_a_k2_dev_feed_is_refused() {
    let why = "names k2.dev: a brand that isn't ours names k2.dev nowhere in its file";
    for (i, (from, to, want)) in [
        ("app_updates = \"\"", "app_updates = \"https://dl.k2.dev\"", format!("feeds.app_updates \"https://dl.k2.dev\" {why}")),
        ("app_updates = \"\"", "app_updates = \"https://apps.desk.k2.dev/feed\"", format!("feeds.app_updates \"https://apps.desk.k2.dev/feed\" {why}")),
        ("connect = \"https://connect.k5.dev\"", "connect = \"https://connect.k2.dev\"", format!("control.connect \"https://connect.k2.dev\" {why}")),
        ("dashboard = \"\"", "dashboard = \"https://k2.dev/globex\"", format!("links.dashboard \"https://k2.dev/globex\" {why}")),
        ("system_from_name = \"Globex Desk\"", "system_from_name = \"Globex Desk on K2.dev\"", format!("mail.system_from_name \"Globex Desk on K2.dev\" {why}")),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-k2dev-{i}"), &xy_with(from, to), want);
    }
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    assert!(xy.fields.connect.ends_with(".k5.dev") && xy.fields.nameservers.iter().all(|n| n.ends_with(".k5.dev")));
}

/// The nameservers too: a copy of brand/xy served by k2.dev nameservers
/// is refused, naming the first.
#[test]
fn xy_with_a_k2_dev_nameserver_is_refused() {
    let ns = "nameservers = [\"ns1.k5.dev\", \"ns2.k5.dev\"]";
    refused(
        "xy-ns-k2",
        &xy_with(ns, "nameservers = [\"ns1.k2.dev\", \"ns2.k2.dev\"]"),
        "zones.nameservers[0] \"ns1.k2.dev\" names k2.dev: a brand that isn't ours names k2.dev nowhere in its file",
    );
    refused(
        "xy-ns-k2-second",
        &xy_with(ns, "nameservers = [\"ns1.k5.dev\", \"ns2.k2.dev\"]"),
        "zones.nameservers[1] \"ns2.k2.dev\" names k2.dev",
    );
}

/// A brand that isn't ours carries none of the default brand's edge
/// keys, by its key or by its kid; the refusal says what the keys are.
#[test]
fn xy_with_brand_k2s_edge_pubkey_is_refused() {
    let base = default_fields();
    let (kid, pubkey) = base.edge_keys.first().expect("brand/k2 has an edge key").clone();
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    let (xy_kid, xy_pubkey) = xy.fields.edge_keys.first().expect("brand/xy has an edge key").clone();
    let want = format!("zones.edge_keys holds the default brand's own edge key {kid} (by its kid or its key): a brand that isn't ours sets its own. {EDGE_KEYS_RULE}");
    refused("xy-edge-k2-key", &xy_with(&xy_pubkey, &pubkey), &want);
    refused("xy-edge-k2-kid", &xy_with(&format!("kid = {xy_kid:?}"), &format!("kid = {kid:?}")), &want);
}

/// Every zone has its own edge key: no two brand files this repo holds
/// (brand/*, and the distributor template) spell the same kid or key,
/// and no brand that isn't ours resolves to one of ours.
#[test]
fn no_two_brand_files_share_an_edge_key() {
    let root = repo("brand");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("the repo has a brand folder")
        .map(|e| e.expect("a brand folder entry").path().join("brand.toml"))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files.push(repo("templates/distributor/brand/brand.toml"));
    let mut seen: Vec<(String, String, String)> = Vec::new();
    let mut spelled = 0;
    for file in &files {
        let doc: toml::Table = toml::from_str(&std::fs::read_to_string(file).expect("read a brand file")).expect("TOML");
        let Some(keys) = get_edge_keys(&doc).unwrap_or_else(|e| panic!("{}: {e}", file.display())) else {
            continue;
        };
        spelled += 1;
        for (kid, pubkey) in keys {
            if let Some((_, _, other)) = seen.iter().find(|(k, p, _)| *k == kid || *p == pubkey) {
                panic!("{} and {other} share the edge key {kid}", file.display());
            }
            seen.push((kid, pubkey, file.display().to_string()));
        }
    }
    assert!(spelled >= 3, "brand/k2, brand/xy and the template spell edge keys");
    let resolved = |file: &Path| load(file, &default_file()).unwrap_or_else(|e| panic!("{e}"));
    let ours: Vec<Brand> = files.iter().map(|f| resolved(f.as_path())).filter(|b| b.ours).collect();
    assert!(ours.len() >= 2, "brand/k2 and brand/k5 are ours");
    for b in files.iter().map(|f| resolved(f.as_path())).filter(|b| !b.ours) {
        for o in &ours {
            for (kid, pubkey) in &b.fields.edge_keys {
                assert!(
                    !o.fields.edge_keys.iter().any(|(k, p)| k == kid || p == pubkey),
                    "brand {} carries brand {}'s edge key {kid}",
                    b.id,
                    o.id
                );
            }
        }
    }
}

/// The lint says the same edge key rule, word for word.
#[test]
fn the_edge_key_rule_is_the_lints() {
    let lint = std::fs::read_to_string(repo("scripts/brand/lint.py")).expect("read the lint");
    assert!(
        lint.contains(&format!("EDGE_KEYS_RULE = {EDGE_KEYS_RULE:?}\n")),
        "scripts/brand/lint.py holds EDGE_KEYS_RULE = the text in brand_file.rs, on one line"
    );
    for word in ["trust root for password logins", "never put in a repo, a CI log, a command's arguments or a message", "only the edge proxy's user can read it", "custody is recorded", "adds the new kid first and removes the old one after"] {
        assert!(EDGE_KEYS_RULE.contains(word), "{word}");
    }
}

/// brand/xy's control endpoints are our shared services' k5.dev twins,
/// and its zones its own.
#[test]
fn brand_xys_control_is_the_k5_twins() {
    let f = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads").fields;
    assert_eq!(
        [f.connect.as_str(), f.cert.as_str(), f.push.as_str(), f.relay.as_str(), f.relay_list.as_str(), f.web_api.as_str()],
        ["https://connect.k5.dev", "https://cert.k5.dev/cert", "https://push.k5.dev", "relay.k5.dev", "https://k5.dev/api/tunnel/relays", "https://k5.dev"]
    );
    assert_eq!((f.label_zone.as_str(), f.app_zone.as_str()), ("box.desk.example.invalid", "app.desk.example.invalid"));
    assert_eq!(f.nameservers, ["ns1.k5.dev", "ns2.k5.dev"]);
    assert_eq!(f.app_updates, None);
}

/// What names k2.dev: the name and names under it, in any case, and
/// nothing that only holds the letters.
#[test]
fn names_k2_dev_finds_the_zone_and_names_under_it() {
    for yes in ["k2.dev", "https://k2.dev", "https://dl.k2.dev/x", "ns1.k2.dev", "help@k2.dev", "a K2.DEV b", "on k2.dev.", "x.k2.dev:443"] {
        assert!(names_k2_dev(yes), "{yes}");
    }
    for no in ["", "notk2.dev", "my-k2.dev", "k2.devices", "k2.dev-x", "k2.dev.example.com", "k5.dev", "k2-dev", "k2dev"] {
        assert!(!names_k2_dev(no), "{no}");
    }
}

// ── control.claim_keys ──────────────────────────────────────────────────

/// brand/xy's claim key line.
const XY_CLAIM: &str = "claim_keys = [{ kid = \"xy-claim-test\", pubkey = \"omvKu6oPaAOu5vlDoRbRtEopd7+6+QhEcG3FCxHPFTU=\" }]";

/// A claim key is read as the brand's own; `[]` and a left-out line are
/// none (never the default brand's), and the build writes them.
#[test]
fn xy_claim_keys_are_its_own_or_none() {
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    assert_eq!(
        xy.fields.claim_keys,
        vec![("xy-claim-test".to_string(), "omvKu6oPaAOu5vlDoRbRtEopd7+6+QhEcG3FCxHPFTU=".to_string())]
    );
    assert!(render(&xy).contains(
        "    pub const CLAIM_KEYS: &[crate::EdgeKey] = &[crate::EdgeKey { kid: \"xy-claim-test\", pubkey: \"omvKu6oPaAOu5vlDoRbRtEopd7+6+QhEcG3FCxHPFTU=\" }];\n"
    ));
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    for (tag, to) in [("xy-claim-empty", "claim_keys = []"), ("xy-claim-out", "")] {
        let b = parse(&xy_with(XY_CLAIM, to), Some(&base), &|_| false).unwrap_or_else(|e| panic!("{tag}: {e}"));
        assert!(b.fields.claim_keys.is_empty(), "{tag}");
        assert!(render(&b).contains("    pub const CLAIM_KEYS: &[crate::EdgeKey] = &[];\n"), "{tag}");
    }
    assert!(default_fields().claim_keys.is_empty(), "brand/k2 holds none");
}

/// A claim key is never one of ours (by kid prefix or our dashboard's
/// key), never a sign-in edge key (this brand's or the default brand's,
/// by kid or by key), and has the edge keys' shape. Each refusal names
/// the rule.
#[test]
fn xy_claim_keys_refuse_ours_and_the_sign_in_edge_key() {
    let line = |kid: &str, key: &str| format!("claim_keys = [{{ kid = {kid:?}, pubkey = {key:?} }}]");
    let own = "omvKu6oPaAOu5vlDoRbRtEopd7+6+QhEcG3FCxHPFTU=";
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    let (edge_kid, edge_key) = xy.fields.edge_keys[0].clone();
    let (k2_kid, k2_key) = default_fields().edge_keys[0].clone();
    for (i, (to, want)) in [
        (line("k2-edge-dash-2026-11", own), "holds the kid k2-edge-dash-2026-11, which starts with k2-edge-, a kid of ours".to_string()),
        (line("k5-edge-claim", own), "which starts with k5-edge-, a kid of ours".to_string()),
        (line("xy-claim-2", "FYeIcpLWpX6Wdc5NquR99Syc6hShaYsppFF9hMiaKVs="), "holds xy-claim-2, whose key is our dashboard's".to_string()),
        (line("xy-claim-2", &edge_key), format!("which is this brand's sign-in edge key {edge_kid} (by its kid or its key): the sign-in edge's key never signs a claim")),
        (line(&edge_kid, own), format!("which is this brand's sign-in edge key {edge_kid}")),
        (line("xy-claim-2", &k2_key), format!("which is the default brand's sign-in edge key {k2_kid}")),
        ("claim_keys = \"none\"".to_string(), "control.claim_keys must be a list of { kid, pubkey } tables (empty: none)".to_string()),
        (line("xy claim", own), "control.claim_keys[0].kid \"xy claim\" must be 1 to 64 letters".to_string()),
        (line("xy-claim-2", "RWnotakey"), "control.claim_keys[0].pubkey is not an Ed25519 public key".to_string()),
        (
            format!("claim_keys = [{{ kid = \"a\", pubkey = {own:?} }}, {{ kid = \"a\", pubkey = \"J8i4X8OSmUeSz9HJfHDZZuC9IU+Tn4Q83areKyyQOB8=\" }}]"),
            "control.claim_keys lists the kid a twice".to_string(),
        ),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-claim-bad-{i}"), &xy_with(XY_CLAIM, to), want);
    }
    for want in ["sign-in edge", "our dashboard", "sealed (a TPM2 or a KMS)", "never in an env var, a plain file the service user can read"] {
        assert!(hosts::CLAIM_KEYS_RULE.contains(want), "{want}");
    }
}

/// Our brands hold no claim keys: our servers' first owner comes from our
/// dashboard's keys.
#[test]
fn ours_hold_no_claim_keys() {
    let k2 = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let at = "web_api = \"https://k2.dev\"\n";
    assert_eq!(k2.matches(at).count(), 1, "brand/k2's [control] ends with web_api");
    let with = k2.replacen(at, &format!("{at}claim_keys = [{{ kid = \"ours-claim\", pubkey = \"41H3qlbW/dGRBndri8DvhCgSFDnX+JbNvKDDCbdqGco=\" }}]\n"), 1);
    let err = parse(&with, None, &|_| true).expect_err("ours with a claim key");
    assert!(err.contains("control.claim_keys lists 1 key(s): our brands hold none"), "{err}");
    let empty = k2.replacen(at, &format!("{at}claim_keys = []\n"), 1);
    assert!(parse(&empty, None, &|_| true).is_ok(), "an empty list is none");
}

/// The lint says the same claim key rule, word for word.
#[test]
fn the_claim_key_rule_is_the_lints() {
    let lint = std::fs::read_to_string(repo("scripts/brand/lint.py")).expect("read the lint");
    assert!(
        lint.contains(&format!("CLAIM_KEYS_RULE = {:?}\n", hosts::CLAIM_KEYS_RULE)),
        "scripts/brand/lint.py holds CLAIM_KEYS_RULE = the text in brand_file_hosts.rs, on one line"
    );
}

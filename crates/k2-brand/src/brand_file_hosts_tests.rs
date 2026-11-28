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

/// The box zone rules: a copy of brand/xy whose site or mail is its sign-in
/// edge's zone or a name under it, a name a server could take in its box
/// zone (a label that isn't reserved, or more than one label under it), or
/// one of ours, is refused; so is a box zone of ours. The box zone itself
/// and one reserved label under it load. `{server}` (each box's own name)
/// stays.
#[test]
fn xy_with_its_site_under_its_box_zone_is_refused() {
    let site = "site = \"https://desk.example.invalid\"";
    let shared = "the brand's site and mail never share a name with its boxes or its sign-in edge, whose zones hold its customers' names";
    let taken = "a label a server could take: the brand's site and mail are the zone itself, one reserved label under it, or outside it";
    let deep = "more than one label under zones.label \"box.desk.example.invalid\", where a server's own names are";
    for (i, (from, to, want)) in [
        (site, "site = \"https://shop.box.desk.example.invalid\"", format!("links.site's host \"shop.box.desk.example.invalid\" is \"shop\" under zones.label \"box.desk.example.invalid\", {taken}. If the brand already uses \"shop\", list it in zones.reserved")),
        (site, "site = \"https://x.www.box.desk.example.invalid/home\"", format!("links.site's host \"x.www.box.desk.example.invalid\" is {deep}")),
        (site, "site = \"https://app.desk.example.invalid\"", format!("links.site's host \"app.desk.example.invalid\" is zones.app \"app.desk.example.invalid\" or a name under it: {shared}")),
        (site, "site = \"https://desk.k5.dev\"", "links.site's host \"desk.k5.dev\" is k5.dev or a name under it: a brand that isn't ours has its site and mail under its own domain".to_string()),
        ("support_email = \"help@desk.example.invalid\"", "support_email = \"help@box1.box.desk.example.invalid\"", format!("links.support_email's domain \"box1.box.desk.example.invalid\" is \"box1\" under zones.label \"box.desk.example.invalid\", {taken}")),
        ("contact_email = \"hello@desk.example.invalid\"", "contact_email = \"hello@mail.app.desk.example.invalid\"", format!("links.contact_email's domain \"mail.app.desk.example.invalid\" is zones.app \"app.desk.example.invalid\" or a name under it: {shared}")),
        ("system_from = \"noreply@{server}\"", "system_from = \"noreply@x.mail.box.desk.example.invalid\"", format!("mail.system_from's domain \"x.mail.box.desk.example.invalid\" is {deep}")),
        ("label = \"box.desk.example.invalid\"", "label = \"desk.k5.dev\"", "zones.label \"desk.k5.dev\" is k5.dev or a name under it: a brand that isn't ours names its boxes under its own domain, never k2.dev or k5.dev".to_string()),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-subzone-{i}"), &xy_with(from, to), want);
    }
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    for (i, (from, to)) in [
        (site, "site = \"https://box.desk.example.invalid/home\""),
        (site, "site = \"https://www.box.desk.example.invalid\""),
        (site, "site = \"https://studio.box.desk.example.invalid\""),
        ("support_email = \"help@desk.example.invalid\"", "support_email = \"help@box.desk.example.invalid\""),
        ("system_from = \"noreply@{server}\"", "system_from = \"noreply@mail.box.desk.example.invalid\""),
    ]
    .iter()
    .enumerate()
    {
        if let Err(e) = parse(&xy_with(from, to), Some(&base), &|_| false) {
            panic!("xy-apex-ok-{i}: {to}: {e}");
        }
    }
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    assert_eq!(xy.fields.system_from, "noreply@{server}", "each box sends from its own name");
}

// ── Servers directly under the brand's own domain ──

/// An apex-layout copy of brand/xy: its boxes are named directly under
/// desk.example.invalid, its sign-in zone is app.desk.example.invalid, and
/// its site and mail are the domain itself or a reserved label under it.
fn xy_apex() -> String {
    let mut xy = xy_text();
    for (from, to) in [
        ("label = \"box.desk.example.invalid\"", "label = \"desk.example.invalid\""),
        ("system_from = \"noreply@{server}\"", "system_from = \"noreply@mail.desk.example.invalid\""),
    ] {
        assert_eq!(xy.matches(from).count(), 1, "brand/xy holds {from:?} once");
        xy = xy.replacen(from, to, 1);
    }
    xy
}

/// `xy_apex()` with `from` replaced by `to` (it holds `from` once).
fn apex_with(from: &str, to: &str) -> String {
    let xy = xy_apex();
    assert_eq!(xy.matches(from).count(), 1, "the apex copy holds {from:?} once");
    xy.replacen(from, to, 1)
}

/// The apex layout loads: a site at the domain itself, mail at a reserved
/// label, the sign-in zone at a reserved label. A site at a label a server
/// could take is refused, and loads once the brand lists it as its own; a
/// sign-in zone at a label that isn't reserved is refused. Under the old
/// "never under the box zone" rule the apex copy itself is refused.
#[test]
fn brand_rule_an_apex_layout_brand_file_follows_the_reserved_labels() {
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let b = parse(&xy_apex(), Some(&base), &|_| false).unwrap_or_else(|e| panic!("the apex copy: {e}"));
    assert_eq!((b.fields.label_zone.as_str(), b.fields.app_zone.as_str()), ("desk.example.invalid", "app.desk.example.invalid"));
    assert_eq!(b.fields.site, "https://desk.example.invalid");
    assert_eq!(b.fields.reserved, vec!["studio".to_string()]);
    let site = "site = \"https://desk.example.invalid\"";
    refused(
        "apex-shop",
        &apex_with(site, "site = \"https://shop.desk.example.invalid\""),
        "links.site's host \"shop.desk.example.invalid\" is \"shop\" under zones.label \"desk.example.invalid\", a label a server could take",
    );
    let listed = apex_with(site, "site = \"https://shop.desk.example.invalid\"").replacen("reserved = [\"studio\"]", "reserved = [\"studio\", \"shop\"]", 1);
    let b = parse(&listed, Some(&base), &|_| false).unwrap_or_else(|e| panic!("shop listed: {e}"));
    assert_eq!(b.fields.reserved, vec!["studio".to_string(), "shop".to_string()]);
    assert!(render(&b).contains("    pub const RESERVED: &[&str] = &[\"studio\", \"shop\"];\n"));
    let app = "app = \"app.desk.example.invalid\"";
    for (i, (to, want)) in [
        ("app = \"xyz.desk.example.invalid\"", "zones.app \"xyz.desk.example.invalid\" is under zones.label \"desk.example.invalid\" but is not one reserved label under it"),
        ("app = \"app.x.desk.example.invalid\"", "zones.app \"app.x.desk.example.invalid\" is under zones.label \"desk.example.invalid\" but is not one reserved label under it"),
        ("app = \"studio.desk.example.invalid\"", "zones.app \"studio.desk.example.invalid\" is \"studio\" under zones.label, a label zones.reserved lists as the brand's own existing name"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("apex-app-{i}"), &apex_with(app, to), want);
    }
    for to in ["app = \"signin.desk.example.invalid\"", "app = \"signin.example.invalid\""] {
        if let Err(e) = parse(&apex_with(app, to), Some(&base), &|_| false) {
            panic!("{to}: {e}");
        }
    }
}

/// `edge.<zone>` is the control plane's own record (every server's name
/// points at it): never the brand's site, mail or sign-in zone, though
/// `edge` is a reserved label, in the apex layout and under a sub-zone.
#[test]
fn brand_rule_the_edge_record_is_never_the_site_mail_or_sign_in_zone() {
    let own = "a name the control plane writes itself (edge.<zone>, which every server's name points at): never the brand's site, mail or sign-in zone";
    let site = "site = \"https://desk.example.invalid\"";
    for (i, (from, to, want)) in [
        (site, "site = \"https://edge.desk.example.invalid\"", format!("links.site's host \"edge.desk.example.invalid\" is \"edge\" under zones.label \"desk.example.invalid\", {own}")),
        ("support_email = \"help@desk.example.invalid\"", "support_email = \"help@edge.desk.example.invalid\"", format!("links.support_email's domain \"edge.desk.example.invalid\" is \"edge\" under zones.label \"desk.example.invalid\", {own}")),
        ("system_from = \"noreply@mail.desk.example.invalid\"", "system_from = \"noreply@edge.desk.example.invalid\"", format!("mail.system_from's domain \"edge.desk.example.invalid\" is \"edge\" under zones.label \"desk.example.invalid\", {own}")),
        ("app = \"app.desk.example.invalid\"", "app = \"edge.desk.example.invalid\"", format!("zones.app \"edge.desk.example.invalid\" is \"edge\" under zones.label \"desk.example.invalid\", {own}")),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("apex-edge-{i}"), &apex_with(from, to), want);
    }
    refused(
        "xy-edge-site",
        &xy_with(site, "site = \"https://edge.box.desk.example.invalid\""),
        &format!("links.site's host \"edge.box.desk.example.invalid\" is \"edge\" under zones.label \"box.desk.example.invalid\", {own}"),
    );
    assert!(hosts::label_is_reserved_with("edge", &[]).expect("the shared list"), "edge is reserved, so only this rule keeps it out");
}

/// `zones.reserved` holds one lower-case DNS label per entry, none twice,
/// none the control plane already reserves (its list or its rules), and
/// never `edge`, which the control plane writes in every partner zone.
/// Left out, it is none.
#[test]
fn brand_rule_zones_reserved_holds_only_new_labels() {
    let line = "reserved = [\"studio\"]";
    for (i, (to, want)) in [
        ("reserved = [\"Shop\"]", "zones.reserved[0] \"Shop\" must be one DNS label in lower case"),
        ("reserved = [\"shop.x\"]", "zones.reserved[0] \"shop.x\" must be one DNS label in lower case"),
        ("reserved = [\"-shop\"]", "zones.reserved[0] \"-shop\" must be one DNS label in lower case"),
        ("reserved = [\"shop\", \"shop\"]", "zones.reserved lists shop twice"),
        ("reserved = [\"www\"]", "zones.reserved[0] \"www\" is already reserved"),
        ("reserved = [\"shop\", \"_tcp\"]", "zones.reserved[1] \"_tcp\" is already reserved"),
        ("reserved = [\"x\"]", "zones.reserved[0] \"x\" is already reserved"),
        ("reserved = [\"2024\"]", "zones.reserved[0] \"2024\" is already reserved"),
        ("reserved = [\"turn-a\"]", "zones.reserved[0] \"turn-a\" is already reserved"),
        ("reserved = [\"edge\"]", "zones.reserved[0] \"edge\" is a name the control plane writes in every partner zone (edge.<zone>, which every server's name points at): go-live stops"),
        ("reserved = \"shop\"", "zones.reserved must be a list of labels"),
        ("reserved = [7]", "zones.reserved[0] must be a string: one label"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-reserved-{i}"), &xy_with(line, to), want);
    }
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let b = parse(&xy_with(line, ""), Some(&base), &|_| false).expect("left out");
    assert!(b.fields.reserved.is_empty());
    assert!(render(&b).contains("    pub const RESERVED: &[&str] = &[];\n"));
}

/// A label the brand lists as its own existing name is never a name the
/// control plane serves for it: not the sign-in zone, and not a host of
/// its nameservers or [control] directly under its box zone.
#[test]
fn brand_rule_a_listed_label_is_never_a_name_the_brand_serves_from_us() {
    let line = "reserved = [\"studio\"]";
    for (i, (from, to, want)) in [
        ("app = \"app.desk.example.invalid\"", "app = \"studio.box.desk.example.invalid\"", "zones.app \"studio.box.desk.example.invalid\" is \"studio\" under zones.label"),
        ("relay = \"relay.k5.dev\"", "relay = \"studio.box.desk.example.invalid\"", "control.relay \"studio.box.desk.example.invalid\" is \"studio\" under zones.label"),
        ("push = \"https://push.k5.dev\"", "push = \"https://studio.box.desk.example.invalid/push\"", "control.push's host \"studio.box.desk.example.invalid\" is \"studio\" under zones.label"),
        ("nameservers = [\"ns1.k5.dev\", \"ns2.k5.dev\"]", "nameservers = [\"ns1.k5.dev\", \"studio.box.desk.example.invalid\"]", "zones.nameservers \"studio.box.desk.example.invalid\" is \"studio\" under zones.label"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-listed-{i}"), &xy_with(from, to), want);
        let unlisted = xy_with(from, to).replacen(line, "", 1);
        let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
        if let Err(e) = parse(&unlisted, Some(&base), &|_| false) {
            assert!(!e.contains("zones.reserved lists"), "xy-listed-{i} with studio not listed: {e}");
        }
    }
}

/// Our brands hold no reserved extras: the control plane's list is ours.
#[test]
fn ours_hold_no_reserved_extras() {
    let k2 = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let at = "[zones]\n";
    assert_eq!(k2.matches(at).count(), 1, "brand/k2 has one [zones]");
    let with = k2.replacen(at, &format!("{at}reserved = [\"shop\"]\n"), 1);
    let err = parse(&with, None, &|_| true).expect_err("ours with an extra");
    assert!(err.contains("zones.reserved lists 1 label(s): our brands hold none"), "{err}");
    assert!(default_fields().reserved.is_empty());
    for id in ["k2", "k5", "k5-preview"] {
        let text = std::fs::read_to_string(repo(&format!("brand/{id}/brand.toml"))).expect("read our brand");
        assert!(!text.contains("\nreserved = "), "brand/{id} lists no reserved extras");
    }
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

/// Our brands name their boxes under k2.dev or k5.dev exactly (the second
/// is brand k5's): a name under one of ours, or anyone else's domain, is
/// refused for ours, naming the field. brand/k5's own label is k5.dev.
#[test]
fn ours_name_boxes_under_one_of_our_zones() {
    let k2 = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let at = "label = \"k2.dev\"\n";
    assert_eq!(k2.matches(at).count(), 1, "brand/k2's zones.label is k2.dev");
    for ok in ["k2.dev", "k5.dev"] {
        let text = k2.replacen(at, &format!("label = \"{ok}\"\n"), 1);
        let b = parse(&text, None, &|_| true).unwrap_or_else(|e| panic!("{ok}: {e}"));
        assert_eq!(b.fields.label_zone, ok);
    }
    for no in ["box.k5.dev", "acme.k2.dev", "desk.example.invalid", "k6.dev"] {
        let text = k2.replacen(at, &format!("label = \"{no}\"\n"), 1);
        let err = parse(&text, None, &|_| true).expect_err(no);
        assert!(
            err.contains(&format!("zones.label {no:?} is not one of our zones: an our-brand box is named under k2.dev or k5.dev")),
            "{no}: {err}"
        );
    }
    let k5 = load(&repo("brand/k5/brand.toml"), &default_file()).unwrap_or_else(|e| panic!("{e}"));
    assert!(k5.ours);
    assert_eq!(k5.fields.label_zone, "k5.dev", "brand/k5 names its boxes under our second zone");
    assert_eq!(k5.fields.app_zone, "app.k5.dev", "brand/k5 signs in through its own edge");
    // The two relays' keys from K2 Web's custody records, primary first;
    // never K2's edge key, by kid or by key, and never a placeholder.
    let k2_keys = default_fields().edge_keys;
    for (kid, key) in &k5.fields.edge_keys {
        assert!(!k2_keys.iter().any(|(k, p)| k == kid || p == key), "{kid} is K2's");
        assert!(kid.starts_with("k5-edge-app-"), "{kid}");
        assert!(!kid.to_ascii_lowercase().contains("placeholder"), "{kid}");
    }
    let s = |v: &str| v.to_string();
    assert_eq!(
        k5.fields.edge_keys,
        [
            (s("k5-edge-app-k2e-02-2026-11"), s("5OfiZMoYdtI54M38byvkGMc6wvdHsSWZNpe2bVmjwBo=")),
            (s("k5-edge-app-k2e-03-2026-11"), s("cbRYcMPK+FcSgk5gD7IDRe1SxCKcMPSWyyEBd/VFfzg=")),
        ],
        "the primary and standby relays' keys"
    );
    assert_eq!(k5.fields.app_updates.as_deref(), Some("https://dl.k5.dev"), "Apps' updates on K5's own host");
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

// ── control.account_db ──────────────────────────────────────────────────

/// Our three account database bases, in brand/k2's order: the first is the
/// default account server.
const OUR_ACCOUNT_DB: [&str; 3] = ["https://ttgcalfrzzgkxnfepkiu.supabase.co", "https://db.k5.dev", "https://db.k2.dev"];

/// brand/xy with `account_db = <value>` in its [control] table.
fn xy_account_db(value: &str) -> String {
    xy_with(XY_CLAIM, &format!("{XY_CLAIM}\naccount_db = {value}"))
}

/// Our brands keep today's bases byte for byte: brand/k2 spells them, and
/// brand/k5 and brand/k5-preview, which leave [control] out, take them.
#[test]
fn our_brands_keep_today_s_account_db() {
    assert_eq!(default_fields().account_db, OUR_ACCOUNT_DB);
    for b in ["brand/k5/brand.toml", "brand/k5-preview/brand.toml"] {
        let brand = load(&repo(b), &default_file()).unwrap_or_else(|e| panic!("{b}: {e}"));
        assert!(brand.ours, "{b}");
        assert_eq!(brand.fields.account_db, OUR_ACCOUNT_DB, "{b}");
    }
    let k2 = load(&default_file(), &default_file()).expect("brand/k2 loads");
    assert!(render(&k2).contains(
        "    pub const ACCOUNT_DB: &[&str] = &[\"https://ttgcalfrzzgkxnfepkiu.supabase.co\", \"https://db.k5.dev\", \"https://db.k2.dev\"];\n"
    ));
    // The default brand spells it: left out there, it is missing.
    let text = std::fs::read_to_string(default_file()).expect("read brand/k2");
    let line = text.lines().find(|l| l.starts_with("account_db = ")).expect("brand/k2 has an account_db line");
    let err = parse(&text.replacen(&format!("{line}\n"), "", 1), None, &|_| true).expect_err("left out");
    assert!(err.contains("control.account_db is missing; the default brand file spells every field"), "{err}");
}

/// A brand that isn't ours has none of ours by leaving the key out: its
/// bases are its own, and none (left out or `[]`) is no account server.
#[test]
fn xy_account_db_is_its_own_or_none() {
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    assert!(xy.fields.account_db.is_empty(), "brand/xy lists none: {:?}", xy.fields.account_db);
    assert!(render(&xy).contains("    pub const ACCOUNT_DB: &[&str] = &[];\n"));
    for (tag, value, want) in [
        ("empty", "[]", vec![]),
        ("own", "[\"https://db.partner.example\"]", vec!["https://db.partner.example"]),
        (
            "own-two",
            "[\"https://db.partner.example:8443\", \"https://db2.partner.example\"]",
            vec!["https://db.partner.example:8443", "https://db2.partner.example"],
        ),
        (
            "shared",
            "[\"https://db.partner.example\", \"https://db.k5.dev\"]",
            vec!["https://db.partner.example", "https://db.k5.dev"],
        ),
    ] {
        let b = parse(&xy_account_db(value), Some(&base), &|_| false).unwrap_or_else(|e| panic!("{tag}: {e}"));
        assert_eq!(b.fields.account_db, want, "{tag}");
    }
    let own = parse(&xy_account_db("[\"https://db.partner.example\"]"), Some(&base), &|_| false).expect("own");
    assert!(render(&own).contains("    pub const ACCOUNT_DB: &[&str] = &[\"https://db.partner.example\"];\n"));
}

/// A brand that isn't ours lists nothing under k2.dev and none of the
/// default brand's bases but our shared one under k5.dev; every base is an
/// exact https origin. Each refusal names the field.
#[test]
fn xy_account_db_refuses_ours_and_bad_shapes() {
    for (i, (value, want)) in [
        ("[\"https://db.k2.dev\"]", "control.account_db lists https://db.k2.dev, which names k2.dev"),
        ("[\"https://db.partner.example\", \"https://acct.k2.dev\"]", "control.account_db lists https://acct.k2.dev, which names k2.dev"),
        (
            "[\"https://ttgcalfrzzgkxnfepkiu.supabase.co\"]",
            "control.account_db lists https://ttgcalfrzzgkxnfepkiu.supabase.co, the default brand's own account database",
        ),
        ("\"https://db.partner.example\"", "control.account_db must be a list of https origins (empty: no account server)"),
        ("[7]", "control.account_db[0] must be a string: an https origin"),
        ("[\"http://db.partner.example\"]", "control.account_db[0] \"http://db.partner.example\" must be an https origin"),
        ("[\"https://db.partner.example/\"]", "control.account_db[0] \"https://db.partner.example/\" must be an https origin"),
        ("[\"https://db.partner.example/auth\"]", "must be an https origin"),
        ("[\"https://DB.partner.example\"]", "must be an https origin"),
        ("[\"https://db.partner.example:0\"]", "must be an https origin"),
        ("[\"https://db.partner.example:65536\"]", "must be an https origin"),
        ("[\"https://u@db.partner.example\"]", "must be an https origin"),
        ("[\"https://db.partner.example\", \"https://db.partner.example\"]", "control.account_db lists https://db.partner.example twice"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-account-db-{i}"), &xy_account_db(value), want);
    }
}

/// The lint and this reader agree on every control.account_db row of the
/// lint's fields table (tests/garden/brand-lint-fields.tsv): an `ok` row
/// loads, any other is refused.
#[test]
fn the_lint_and_the_reader_agree_on_account_db() {
    let table = std::fs::read_to_string(repo("tests/garden/brand-lint-fields.tsv")).expect("read the lint's table");
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let mut rows = 0;
    for line in table.lines().filter(|l| l.starts_with("control.account_db\t") || l.starts_with("control.account_db_anon_key\t")) {
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 3, "{line:?}");
        let text = xy_with(XY_CLAIM, &format!("{XY_CLAIM}\n{} = {}", &cols[0]["control.".len()..], cols[1]));
        let got = parse(&text, Some(&base), &|_| false);
        assert_eq!(
            got.is_ok(),
            cols[2] == "ok",
            "{line:?}: the reader says {:?}",
            got.map(|b| (b.fields.account_db, b.fields.account_db_anon_key))
        );
        rows += 1;
    }
    assert!(rows >= 17, "the lint's table has {rows} control.account_db and account_db_anon_key rows");
}

// ── control.account_db_anon_key ─────────────────────────────────────────

/// Our account server's public anon key (brand/k2).
const OUR_ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InR0Z2NhbGZyenpna3huZmVwa2l1Iiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODA1MDIyMzksImV4cCI6MjA5NjA3ODIzOX0.L28xgtYkPEj5eCNDGO5Zf5xxhdKQLxKD8c1CJRHNqI8";

/// A placeholder anon key of a partner's own account server (made up).
const PARTNER_ANON_KEY: &str = "eyJhbGciOiJIUzI1NiJ9.eyJyb2xlIjoiYW5vbiJ9.cGFydG5lci1rZXk";

/// Our brands keep today's key; brand/k5 and brand/k5-preview take it.
#[test]
fn our_brands_keep_today_s_anon_key() {
    assert_eq!(default_fields().account_db_anon_key.as_deref(), Some(OUR_ANON_KEY));
    for b in ["brand/k5/brand.toml", "brand/k5-preview/brand.toml"] {
        let brand = load(&repo(b), &default_file()).unwrap_or_else(|e| panic!("{b}: {e}"));
        assert_eq!(brand.fields.account_db_anon_key.as_deref(), Some(OUR_ANON_KEY), "{b}");
    }
    let k2 = load(&default_file(), &default_file()).expect("brand/k2 loads");
    assert!(render(&k2).contains(&format!("    pub const ACCOUNT_DB_ANON_KEY: Option<&str> = Some({OUR_ANON_KEY:?});\n")));
}

/// A brand that isn't ours has no anon key unless its own file names one,
/// never ours: left out, none is compiled in (and no apikey is sent); its
/// own is taken as written; ours is refused.
#[test]
fn xy_anon_key_is_its_own_or_none_never_ours() {
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let xy = load(&repo("brand/xy/brand.toml"), &default_file()).expect("brand/xy loads");
    assert_eq!(xy.fields.account_db_anon_key, None);
    assert!(render(&xy).contains("    pub const ACCOUNT_DB_ANON_KEY: Option<&str> = None;\n"));
    assert!(!render(&xy).contains(OUR_ANON_KEY), "an xy build carries no key of ours");
    let own = parse(
        &xy_with(XY_CLAIM, &format!("{XY_CLAIM}\naccount_db = [\"https://db.partner.example\"]\naccount_db_anon_key = {PARTNER_ANON_KEY:?}")),
        Some(&base),
        &|_| false,
    )
    .expect("its own key");
    assert_eq!(own.fields.account_db_anon_key.as_deref(), Some(PARTNER_ANON_KEY));
    assert!(render(&own).contains(&format!("    pub const ACCOUNT_DB_ANON_KEY: Option<&str> = Some({PARTNER_ANON_KEY:?});\n")));
    for (i, (value, want)) in [
        (format!("{OUR_ANON_KEY:?}"), "control.account_db_anon_key is the default brand's own anon key"),
        ("\"\"".to_string(), "control.account_db_anon_key must be an anon key: a JWT"),
        ("\"not-a-key\"".to_string(), "control.account_db_anon_key must be an anon key"),
        ("7".to_string(), "control.account_db_anon_key must be an anon key"),
    ]
    .iter()
    .enumerate()
    {
        refused(&format!("xy-anon-key-{i}"), &xy_with(XY_CLAIM, &format!("{XY_CLAIM}\naccount_db_anon_key = {value}")), want);
    }
}

// ── the anon key's role ─────────────────────────────────────────────────

/// Base64url of `bytes`, without padding (a JWT part).
fn b64url(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// A made-up token: a fixed header, `payload` as its JSON, a made-up
/// signature. No real key and no real project.
fn token(payload: &str) -> String {
    format!(
        "{}.{}.{}",
        b64url(br#"{"alg":"HS256","typ":"JWT"}"#),
        b64url(payload.as_bytes()),
        b64url(b"made-up-signature")
    )
}

/// The key compiled into every public build is the PUBLIC anon key: a
/// payload whose role is anything but anon, that does not decode, or that
/// has no role is refused with the one plain line; role anon is taken, and
/// so is brand/k2's real key.
#[test]
fn an_anon_key_must_carry_the_anon_role() {
    use super::hosts::anon_key::{has_anon_role, NOT_ANON};
    let anon = token(r#"{"iss":"example","role":"anon","iat":1,"exp":2}"#);
    assert!(has_anon_role(&anon), "{anon}");
    assert!(has_anon_role(OUR_ANON_KEY));
    assert!(has_anon_role(PARTNER_ANON_KEY));
    for (what, key) in [
        ("service_role", token(r#"{"iss":"example","role":"service_role","iat":1}"#)),
        ("authenticated", token(r#"{"role":"authenticated"}"#)),
        ("no role", token(r#"{"iss":"example","iat":1}"#)),
        ("role not a string", token(r#"{"role":["anon"]}"#)),
        ("anon only nested", token(r#"{"app":{"role":"anon"}}"#)),
        ("not JSON", token("role=anon")),
        ("not an object", token(r#""anon""#)),
        ("trailing text", token(r#"{"role":"anon"} x"#)),
        ("bad base64", format!("{}.!!!!.{}", b64url(b"{}"), b64url(b"sig"))),
        ("a duplicate role, anon first", token(r#"{"role":"anon","role":"service_role"}"#)),
        ("a duplicate role, anon last", token(r#"{"role":"service_role","role":"anon"}"#)),
        ("a duplicate role, both anon", token(r#"{"role":"anon","role":"anon"}"#)),
        ("another key twice", token(r#"{"role":"anon","iat":1,"iat":2}"#)),
        ("a key twice in a nested object", token(r#"{"role":"anon","app":{"a":1,"a":2}}"#)),
        ("a role name written with backslash-u", token(r#"{"role":"anon","r\u006fle":"service_role"}"#)),
        ("NaN", token(r#"{"role":"anon","x":NaN}"#)),
    ] {
        assert!(!has_anon_role(&key), "{what}: {key}");
    }
    assert_eq!(NOT_ANON, "this is not an anon key; never put a service_role key in a brand file");
    let lint = std::fs::read_to_string(repo("scripts/brand/lint.py")).expect("read the lint");
    assert!(lint.contains(&format!("NOT_ANON = {NOT_ANON:?}\n")), "scripts/brand/lint.py says the same words");
    let base = load(&default_file(), &default_file()).expect("brand/k2 loads");
    let with = |key: &str| xy_with(XY_CLAIM, &format!("{XY_CLAIM}\naccount_db_anon_key = {key:?}"));
    let b = parse(&with(&anon), Some(&base), &|_| false).expect("role anon is taken");
    assert_eq!(b.fields.account_db_anon_key.as_deref(), Some(anon.as_str()));
    // Backslash sequences that read the same in every reader are taken.
    assert!(has_anon_role(&token(r#"{"role":"anon","iss":"a\/b\n"}"#)));
    for (i, payload) in [
        r#"{"role":"service_role"}"#,
        r#"{"iat":1}"#,
        "role=anon",
        r#"{"role":"anon","role":"service_role"}"#,
        r#"{"role":"service_role","role":"anon"}"#,
    ]
    .iter()
    .enumerate()
    {
        refused(
            &format!("xy-anon-role-{i}"),
            &with(&token(payload)),
            "control.account_db_anon_key: this is not an anon key; never put a service_role key in a brand file",
        );
    }
    // Ours too: brand/k2 with a service_role key in place of its own.
    let k2 = std::fs::read_to_string(default_file()).expect("read brand/k2");
    assert_eq!(k2.matches(OUR_ANON_KEY).count(), 1, "brand/k2 holds its key once");
    let err = parse(&k2.replacen(OUR_ANON_KEY, &token(r#"{"role":"service_role"}"#), 1), None, &|_| true)
        .expect_err("a service_role key in our brand file");
    assert!(err.contains(NOT_ANON), "{err}");
}

//! `agent_nft` (protocol 20): the table's text from a layout, the atomic
//! file's order, what stage 1 never does (drop, reject), the cgroups it
//! names, the port set, and the verbs' argv.

use super::*;
use crate::verbs::{Class, Verb};

const UID: u32 = 1001;
const PORT: u16 = 41234;
const DAEMON: &str = "k2cores.slice/k2-daemon.service";
const APP: &str = "k2apps.slice/k2app-process@acme.service";
const MANAGER: &str = "user.slice/user-1001.slice/user@1001.service";

/// A prepared server: the daemon in the cores slice, one process App, the
/// K2 user's manager running, someone logged in since boot.
fn server() -> NftLayout {
    NftLayout {
        uid: UID,
        daemon_ports: vec![PORT],
        daemon_cgroup: DAEMON.into(),
        apps: vec![AppLine { path: APP.into(), ports: vec![38600, 38900] }],
        apps_slice: true,
        manager: Some(MANAGER.into()),
        manager_apps: None,
        user_slice: true,
    }
}

/// The smallest box: no App, no manager, nobody logged in.
fn bare() -> NftLayout {
    NftLayout {
        uid: UID,
        daemon_ports: vec![PORT],
        daemon_cgroup: "system.slice/k2-daemon.service".into(),
        apps: vec![],
        apps_slice: false,
        manager: None,
        manager_apps: None,
        user_slice: false,
    }
}

/// The rules part of [`ruleset`] for [`server`], written out by hand: the
/// table a box row compares `nft list table inet k2agents_<uid>` with.
const SERVER_RULES: &[&str] = &[
    "table inet k2agents_1001 {",
    "\tset k2_ports {",
    "\t\ttype inet_service",
    "\t\tflags interval",
    "\t\telements = { 2019, 5349, 5432-5449, 7880, 8443, 8470, 38472, 38600-38899, 38900-38999, 41234 }",
    "\t}",
    "\tset fenced_ports {",
    "\t\ttype inet_service",
    "\t\tflags interval",
    "\t\telements = { 41234 }",
    "\t}",
    "\tchain out {",
    "\t\ttype filter hook output priority filter; policy accept;",
    "\t\tmeta skuid 1001 ct state new meta l4proto { tcp, udp } jump k2uid_s1",
    "\t}",
    "\tchain k2uid_s1 {",
    "\t\tfib daddr type local meta l4proto { tcp, udp } th dport @k2_ports jump k2_local",
    "\t\tsocket cgroupv2 level 2 \"k2agents.slice/k2agents-fenced.slice\" jump k2_fenced",
    "\t}",
    "\tchain k2_local {",
    "\t\tsocket cgroupv2 level 2 \"k2cores.slice/k2-daemon.service\" counter name \"daemon\" accept",
    "\t\tsocket cgroupv2 level 2 \"k2apps.slice/k2app-process@acme.service\" meta l4proto { tcp, udp } th dport { 38600, 38900 } counter name \"app_own\" accept",
    "\t\tsocket cgroupv2 level 1 \"k2apps.slice\" counter name \"app_other\" limit rate 2/second burst 5 packets log prefix \"k2agents: app other-port \" level info accept",
    "\t\tsocket cgroupv2 level 1 \"k2apps.slice\" accept",
    "\t\tsocket cgroupv2 level 3 \"user.slice/user-1001.slice/user@1001.service\" counter name \"manager\" accept",
    "\t\tsocket cgroupv2 level 1 \"user.slice\" counter name \"user\" accept",
    "\t\tsocket cgroupv2 level 2 \"k2agents.slice/k2agents-open.slice\" counter name \"open\" accept",
    "\t\tsocket cgroupv2 level 2 \"k2agents.slice/k2agents-fenced.slice\" meta l4proto { tcp, udp } th dport @fenced_ports counter name \"fenced_daemon\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced daemon-port \" level info accept",
    "\t\tsocket cgroupv2 level 2 \"k2agents.slice/k2agents-fenced.slice\" meta l4proto { tcp, udp } th dport @fenced_ports accept",
    "\t\tsocket cgroupv2 level 2 \"k2agents.slice/k2agents-fenced.slice\" counter name \"fenced_k2\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced k2-port \" level info accept",
    "\t\tsocket cgroupv2 level 2 \"k2agents.slice/k2agents-fenced.slice\" accept",
    "\t\tcounter name \"unlisted\" limit rate 2/second burst 5 packets log prefix \"k2agents: unlisted \" level info accept",
    "\t\taccept",
    "\t}",
    "\tchain k2_fenced {",
    "\t\tfib daddr type local meta l4proto { tcp, udp } th dport 53 counter name \"fenced_dns\" accept",
    "\t\tfib daddr type local counter name \"fenced_local\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced local \" level info accept",
    "\t\tfib daddr type local accept",
    "\t\tfib daddr type { broadcast, multicast } counter name \"fenced_lan\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced lan \" level info accept",
    "\t\tfib daddr type { broadcast, multicast } accept",
    "\t\tip daddr { 10.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16 } counter name \"fenced_lan\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced lan \" level info accept",
    "\t\tip daddr { 10.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16 } accept",
    "\t\tip6 daddr { fc00::/7, fe80::/10 } counter name \"fenced_lan\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced lan \" level info accept",
    "\t\tip6 daddr { fc00::/7, fe80::/10 } accept",
    "\t\tcounter name \"fenced_internet\" accept",
    "\t}",
    "}",
];

/// The part of the file after the declarations and the flushes.
fn rules_part(text: &str) -> &str {
    let mark = "flush set inet k2agents_1001 fenced_ports\n";
    let i = text.find(mark).unwrap_or_else(|| panic!("no flush of fenced_ports:\n{text}"));
    &text[i + mark.len()..]
}

#[test]
fn agent_nft_server_table_is_exactly_the_designed_text() {
    let text = ruleset(&server()).expect("renders");
    // The box router's port moves with the brand's port offset.
    let router = format!(" {},", crate::apps::BOX_ROUTER_LOOPBACK_PORT);
    let want = format!("{}\n", SERVER_RULES.join("\n")).replace(" 38472,", &router);
    assert_eq!(rules_part(&text), want, "the whole file:\n{text}");
}

#[test]
fn agent_nft_file_declares_then_flushes_then_loads_in_one_transaction() {
    let text = ruleset(&server()).expect("renders");
    let decl = text.find("table inet k2agents_1001 {\n\tcounter daemon {").expect("the declarations first");
    let flush = text.find("\nflush table inet k2agents_1001\n").expect("flush table");
    let f1 = text.find("\nflush set inet k2agents_1001 k2_ports\n").expect("flush k2_ports");
    let f2 = text.find("\nflush set inet k2agents_1001 fenced_ports\n").expect("flush fenced_ports");
    let rules = text.find("\tchain out {\n\t\ttype filter hook output priority filter; policy accept;\n\t\tmeta skuid").expect("the rules");
    assert_eq!(decl, 0, "{text}");
    assert!(decl < flush && flush < f1 && f1 < f2 && f2 < rules, "{text}");
    assert_eq!(text.matches("flush table").count(), 1, "{text}");
    assert!(!text.contains("delete"), "apply replaces by flush, never delete (counters keep counting): {text}");
    // Every named counter is declared before any rule uses it.
    let head = &text[..flush];
    for c in COUNTERS {
        assert!(head.contains(&format!("\tcounter {c} {{\n\t}}\n")), "counter {c} not declared:\n{head}");
    }
    let used: Vec<&str> = text.match_indices("counter name \"").map(|(i, _)| text[i + 14..].split('"').next().unwrap()).collect();
    for u in &used {
        assert!(COUNTERS.contains(u), "undeclared counter {u}");
    }
    for c in COUNTERS {
        assert!(used.contains(c), "declared but never used: {c}");
    }
    // The declarations carry no rule and no element.
    assert!(!head.contains("accept\n\t\t") && !head.contains("elements"), "{head}");
    assert!(text.ends_with("}\n"));
}

#[test]
fn agent_nft_stage_1_never_drops_or_rejects_and_every_log_line_accepts() {
    for l in [server(), bare(), NftLayout { manager_apps: Some(format!("{MANAGER}/k2apps.slice")), ..server() }] {
        let text = ruleset(&l).expect("renders");
        for bad in ["drop", "reject", "queue", "return", "goto"] {
            assert!(!text.split_whitespace().any(|w| w == bad), "{bad} in stage 1:\n{text}");
        }
        let lines: Vec<&str> = text.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if line.contains(" log prefix ") {
                assert!(line.ends_with(" level info accept"), "a log line that doesn't accept: {line}");
                assert!(line.contains(&format!("limit rate {LOG_RATE} log prefix \"{LOG_PREFIX}")), "{line}");
                // What the limit lets past is accepted on the next line, by the same match.
                let m = line.split(" counter name ").next().unwrap().trim();
                let next = lines[i + 1].trim();
                assert_eq!(next, if m.starts_with("counter") || m.is_empty() { "accept".to_string() } else { format!("{m} accept") }, "after {line}");
            }
        }
        // Both chains end in an accept with no match: nothing falls through.
        for (chain, last) in [(LOCAL_CHAIN, "accept"), (FENCED_CHAIN, "counter name \"fenced_internet\" accept")] {
            let body = rules_part(&text).split(&format!("\tchain {chain} {{\n")).nth(1).unwrap().split("\n\t}").next().unwrap();
            assert_eq!(body.lines().last().map(str::trim), Some(last), "{chain}:\n{body}");
        }
    }
}

#[test]
fn agent_nft_only_the_k2_users_new_tcp_and_udp_enter_the_table() {
    let text = ruleset(&server()).expect("renders");
    let out = rules_part(&text).split("\tchain out {\n").nth(1).unwrap().split("\n\t}").next().unwrap();
    let rules: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.starts_with("type ")).collect();
    assert_eq!(rules, ["meta skuid 1001 ct state new meta l4proto { tcp, udp } jump k2uid_s1"]);
}

#[test]
fn agent_nft_cgroups_that_are_not_there_get_no_line() {
    let text = ruleset(&bare()).expect("renders");
    for absent in ["k2apps.slice", "user.slice", "user@", "app_own", "app_other", "\"manager\"", "\"user\""] {
        assert!(!rules_part(&text).contains(absent), "{absent} named on a box without it:\n{text}");
    }
    assert!(text.contains("socket cgroupv2 level 2 \"system.slice/k2-daemon.service\" counter name \"daemon\" accept"), "{text}");
    let named: Vec<String> = bare().cgroups().into_iter().map(|n| n.path).collect();
    assert_eq!(named, ["system.slice/k2-daemon.service", "k2agents.slice/k2agents-open.slice", "k2agents.slice/k2agents-fenced.slice"]);
}

#[test]
fn agent_nft_every_cgroup_in_the_text_is_one_the_helper_records() {
    let full = NftLayout { manager_apps: Some(format!("{MANAGER}/k2apps.slice")), ..server() };
    let text = ruleset(&full).expect("renders");
    let mut in_text: Vec<(u32, String)> = Vec::new();
    for (i, _) in text.match_indices("socket cgroupv2 level ") {
        let rest = &text[i + "socket cgroupv2 level ".len()..];
        let (level, rest) = rest.split_once(' ').unwrap();
        let path = rest.strip_prefix('"').unwrap().split('"').next().unwrap();
        let e = (level.parse().unwrap(), path.to_string());
        if !in_text.contains(&e) {
            in_text.push(e);
        }
    }
    let mut recorded: Vec<(u32, String)> = full.cgroups().into_iter().map(|n| (n.level, n.path)).collect();
    in_text.sort();
    recorded.sort();
    assert_eq!(in_text, recorded);
    for (level, path) in &recorded {
        assert_eq!(*level, level_of(path), "{path}");
    }
}

#[test]
fn agent_nft_the_managers_tree_is_counted_and_comes_after_its_k2apps_slice() {
    // The helper serves system-unit daemons only (a server): the K2 user's
    // manager gets the open agents' policy, counted, never a desktop's
    // log-only line (review: that line could never be set).
    let server_text = ruleset(&server()).expect("renders");
    assert!(server_text.contains(&format!("\"{MANAGER}\" counter name \"manager\" accept")));
    assert!(!server_text.contains("manager desktop"));
    // The manager's k2apps.slice comes before the manager's own line.
    let ma = format!("{MANAGER}/k2apps.slice");
    let t = ruleset(&NftLayout { manager_apps: Some(ma.clone()), ..server() }).expect("renders");
    let a = t.find(&format!("level 4 \"{ma}\" counter name \"app_other\"")).expect("the manager's k2apps.slice line");
    let m = t.find(&format!("level 3 \"{MANAGER}\" counter name \"manager\"")).expect("the manager line");
    assert!(a < m);
}

#[test]
fn agent_nft_rule_order_follows_the_a2_ruling() {
    let text = ruleset(&server()).expect("renders");
    let at = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle} missing"));
    let order = [
        "counter name \"daemon\"",
        "counter name \"app_own\"",
        "counter name \"app_other\"",
        "counter name \"manager\"",
        "counter name \"user\"",
        "counter name \"open\"",
        "counter name \"fenced_daemon\"",
        "counter name \"fenced_k2\"",
        "counter name \"unlisted\"",
    ];
    for w in order.windows(2) {
        assert!(at(w[0]) < at(w[1]), "{} before {}", w[0], w[1]);
    }
}

#[test]
fn agent_nft_port_set_has_the_fixed_ports_and_the_daemons_without_overlap() {
    let v = k2_port_spans(&[41234, 41235]);
    assert!(v.contains(&(41234, 41234)) && v.contains(&(41235, 41235)), "{v:?}");
    for w in v.windows(2) {
        assert!(w[0].1 < w[1].0, "sorted, no overlap: {v:?}");
    }
    // A daemon port inside a fixed span isn't added again (nft refuses overlap).
    assert_eq!(k2_port_spans(&[5440]), FIXED_K2_PORTS.to_vec());
    for (p, what) in [(5432, "Postgres"), (38600, "App gateways"), (38900, "App proxies"), (8470, "Sew"), (2019, "Caddy admin"), (8443, "Stalwart"), (38_472 + k2_brand::machine::PORT_OFFSET, "box router")] {
        assert!(FIXED_K2_PORTS.iter().any(|(lo, hi)| (*lo..=*hi).contains(&p)), "{what} {p}");
    }
    let text = ruleset(&NftLayout { daemon_ports: vec![41235, 41234], ..server() }).expect("renders");
    assert!(text.contains("\t\telements = { 41234, 41235 }\n"), "fenced_ports sorted: {text}");
}

#[test]
fn agent_nft_layout_checks_refuse_what_nft_must_never_be_given() {
    assert!(server().check().is_ok());
    let bad: Vec<(&str, NftLayout)> = vec![
        ("root uid", NftLayout { uid: 0, ..server() }),
        ("no port", NftLayout { daemon_ports: vec![], ..server() }),
        ("three ports", NftLayout { daemon_ports: vec![4000, 4001, 4002], ..server() }),
        ("repeat", NftLayout { daemon_ports: vec![4000, 4000], ..server() }),
        ("low port", NftLayout { daemon_ports: vec![80], ..server() }),
        ("absolute", NftLayout { daemon_cgroup: "/system.slice/k2.service".into(), ..server() }),
        ("dotdot", NftLayout { daemon_cgroup: "system.slice/../user.slice".into(), ..server() }),
        ("quote", NftLayout { daemon_cgroup: "system.slice/k2\".service".into(), ..server() }),
        ("space", NftLayout { daemon_cgroup: "system.slice/k2 x.service".into(), ..server() }),
        ("backslash", NftLayout { daemon_cgroup: "system.slice/k2\\x2d.service".into(), ..server() }),
        ("newline", NftLayout { daemon_cgroup: "system.slice/k2\n.service".into(), ..server() }),
        ("the daemon is the open slice", NftLayout { daemon_cgroup: open_cgroup(), ..server() }),
        ("the daemon is user.slice", NftLayout { daemon_cgroup: "user.slice".into(), ..server() }),
        ("an App with no port", NftLayout { apps: vec![AppLine { path: APP.into(), ports: vec![] }], ..server() }),
        ("an App path", NftLayout { apps: vec![AppLine { path: "k2apps.slice/x\"y".into(), ports: vec![38600] }], ..server() }),
        ("a manager path", NftLayout { manager: Some("user.slice/ x".into()), ..server() }),
    ];
    for (why, l) in bad {
        assert!(l.check().is_err(), "{why}");
        assert!(ruleset(&l).is_err(), "{why}: rendered");
    }
}

#[test]
fn agent_nft_log_lines_are_distinct_and_each_shows_up() {
    let mut seen = Vec::new();
    for l in LogLine::ALL {
        assert!(l.prefix().starts_with(LOG_PREFIX) && l.prefix().ends_with(' '), "{:?}", l);
        assert!(l.prefix().len() < 64, "nft log prefixes stay short: {}", l.prefix());
        assert!(!seen.contains(&l.prefix()), "{}", l.prefix());
        seen.push(l.prefix());
        assert!(!l.enforce().is_empty());
    }
    let full = ruleset(&server()).expect("renders");
    for l in LogLine::ALL {
        assert!(full.contains(&format!("log prefix \"{}\"", l.prefix())), "{:?} never logged", l);
    }
}

#[test]
fn agent_nft_listing_shape_drops_only_the_counts() {
    let a = "table inet k2agents {\n\tcounter daemon {\n\t\tpackets 12 bytes 720\n\t}\n\tchain k2uid_s1 {\n\t\tfib daddr type local jump k2_local\n\t}\n}\n";
    let b = "table inet k2agents {\n  counter daemon {\n    packets 0 bytes 0\n  }\n  chain k2uid_s1 {\n    fib daddr type local jump k2_local\n  }\n}";
    assert_eq!(listing_shape(a), listing_shape(b));
    assert!(listing_is_stage1(a));
    assert!(!listing_is_stage1("table inet k2agents {\n\tchain k2uid_s2 {\n\t}\n}\n"));
    let c = a.replace("k2_local", "k2_other");
    assert_ne!(listing_shape(a), listing_shape(&c), "a changed rule shows");
    assert_eq!(remove_script(1001), "table inet k2agents_1001\ndelete table inet k2agents_1001\n");
    assert_eq!(remove_script(1002), "table inet k2agents_1002\ndelete table inet k2agents_1002\n");
}

#[test]
fn agent_nft_verbs_parse_round_trip_and_are_daemon_only() {
    assert_eq!(NftVerb::parse(&["apply", "41234"]), Some(NftVerb::Apply { ports: vec![41234] }));
    assert_eq!(NftVerb::parse(&["apply", "41234", "41235"]), Some(NftVerb::Apply { ports: vec![41234, 41235] }));
    assert_eq!(NftVerb::parse(&["remove"]), Some(NftVerb::Remove));
    assert_eq!(NftVerb::parse(&["status"]), Some(NftVerb::Status));
    for bad in [
        &["apply"][..],
        &["apply", "80"],
        &["apply", "1023"],
        &["apply", "65536"],
        &["apply", "041234"],
        &["apply", "41234", "41234"],
        &["apply", "1", "2", "3"],
        &["apply", "4123x"],
        &["apply", "+4123"],
        &["status", "x"],
        &["remove", "now"],
        &["mode", "enforce"],
        &[],
    ] {
        assert_eq!(NftVerb::parse(bad), None, "{bad:?}");
    }
    for v in NftVerb::catalog() {
        let tail = v.tail();
        let refs: Vec<&str> = tail.iter().map(String::as_str).collect();
        assert_eq!(NftVerb::parse(&refs).as_ref(), Some(&v));
        assert_eq!(v.class(), Class::Daemon, "{v:?}");
        let mut argv = vec!["agents", "nft"];
        argv.extend(refs.iter());
        let verb = Verb::parse(&argv).expect("the catalog parses");
        assert_eq!(verb, Verb::AgentNft(v.clone()), "agents nft is never read as an agents scope verb");
        assert_eq!(verb.class(), Class::Daemon);
        assert_eq!(verb.namespace(), "agents");
        assert_eq!(verb.takes_lock(), !matches!(v, NftVerb::Status), "{v:?}");
        assert_eq!(verb.stdin_cap(), None, "{v:?}");
    }
    assert!(Verb::parse(&["agents", "nft", "apply", "41234", "41235", "41236"]).is_err());
}

/// Review F2: the internet is counted, never logged; every log line is
/// sampled at about 2 a second with a small burst.
#[test]
fn agent_nft_internet_is_counted_not_logged_and_logs_are_sampled() {
    assert_eq!(LOG_RATE, "2/second burst 5 packets");
    let text = ruleset(&server()).expect("renders");
    assert!(text.contains("\t\tcounter name \"fenced_internet\" accept\n"), "{text}");
    let logged: Vec<&str> = text.lines().filter(|l| l.contains(" log prefix ")).collect();
    assert!(!logged.is_empty());
    for line in logged {
        assert!(line.contains(" limit rate 2/second burst 5 packets log prefix "), "{line}");
        assert!(!line.contains("internet"), "no internet log line: {line}");
    }
    assert!(LogLine::ALL.iter().all(|l| !l.prefix().contains("internet")));
}

/// Review F3: broadcast and multicast go to the lan line, ahead of the
/// private nets and the internet counter.
#[test]
fn agent_nft_broadcast_and_multicast_are_lan() {
    let text = ruleset(&server()).expect("renders");
    let fenced = rules_part(&text).split("\tchain k2_fenced {\n").nth(1).unwrap();
    let at = |n: &str| fenced.find(n).unwrap_or_else(|| panic!("{n} missing:\n{fenced}"));
    let b = at("fib daddr type { broadcast, multicast } counter name \"fenced_lan\" limit rate 2/second burst 5 packets log prefix \"k2agents: fenced lan \"");
    assert!(at("fib daddr type local counter name \"fenced_local\"") < b);
    assert!(b < at("ip daddr {") && b < at("counter name \"fenced_internet\""));
    assert!(fenced.contains("\t\tfib daddr type { broadcast, multicast } accept\n"), "{fenced}");
}

/// Review F2 (two daemons on one box): each daemon user's own table name,
/// record and skuid; one's file never names the other's table.
#[test]
fn agent_nft_one_table_and_record_per_daemon_user() {
    assert_eq!(table_name(1001), "k2agents_1001");
    assert_eq!(state_file(1002), "/var/lib/k2-root-helper/agents-nft-1002.json");
    let a = ruleset(&server()).expect("renders");
    let b = ruleset(&NftLayout { uid: 1002, daemon_cgroup: "system.slice/k2-daemon-std.service".into(), ..server() }).expect("renders");
    assert!(b.contains("table inet k2agents_1002 {") && b.contains("meta skuid 1002 ct state new"), "{b}");
    assert!(!b.contains("k2agents_1001") && !a.contains("k2agents_1002"));
    for t in [&a, &b] {
        let names: std::collections::BTreeSet<&str> = t.match_indices("inet k2agents_").map(|(i, _)| t[i + 5..].split([' ', '\n']).next().unwrap()).collect();
        assert_eq!(names.len(), 1, "one table per file: {names:?}");
    }
}

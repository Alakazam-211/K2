//! `agents nft apply|remove|status` (protocol 20, Agent Isolation M2's
//! log-only table) over the temp root and test doubles of `tests.rs`. The
//! fake nft keeps, per table name, the last file it was fed as "the loaded
//! table" and lists
//! it back; nothing runs nft for real. `real_owners` is off here (no root
//! on the test runner), so the slices' ownership checks are the box rows'.

use std::cell::RefCell;
use std::os::unix::fs::MetadataExt;

use super::*;
use k2_root_proto::agent_nft::{ruleset, state_file, AppLine, NftLayout};
use k2_root_proto::apps::{NFT, NFT_APPS_STATE};

const UNIT: &str = "/system.slice/k2-daemon.service";
const PORT: &str = "41234";
const TOP: &str = "/sys/fs/cgroup/k2agents.slice";
const OPEN: &str = "/sys/fs/cgroup/k2agents.slice/k2agents-open.slice";
const FENCED: &str = "/sys/fs/cgroup/k2agents.slice/k2agents-fenced.slice";
/// The k2 daemon user's table.
const K2T: &str = "k2agents_1001";

/// The k2 daemon user's record.
fn rec() -> String {
    state_file(K2_UID)
}

/// What the fake nft holds.
#[derive(Default)]
struct Nft {
    /// Table name → the file that loaded it.
    tables: std::collections::BTreeMap<String, String>,
    /// Files fed to `nft -f -`, in order.
    files: Vec<String>,
    /// Re-make this cgroup (relative to the root) during the next N loads.
    remake_during_load: Option<(String, u32)>,
}

/// The daemon in its unit (a system unit, not prepared), the slices
/// `agents setup` made, nft installed, and a fake nft.
fn nft_box() -> (T, Rc<RefCell<Nft>>) {
    let t = box_root();
    mkdirs(&t.root, &[&format!("/proc/{DAEMON_PID}"), &format!("/sys/fs/cgroup{UNIT}"), TOP, OPEN, FENCED, "/usr/sbin"]);
    std::fs::write(t.p(&format!("/proc/{DAEMON_PID}/cgroup")), format!("0::{UNIT}/daemon\n")).unwrap();
    std::fs::write(t.p(NFT), b"\x7fELF nft").unwrap();
    let nft = Rc::new(RefCell::new(Nft::default()));
    let (n, root) = (nft.clone(), t.root.clone());
    let prog: ProgramIn = Rc::new(move |args: &[String], stdin: Option<&[u8]>| {
        let ok = |s: &str| ExecOut { status: 0, stdout: s.as_bytes().to_vec(), stderr: vec![] };
        let mut st = n.borrow_mut();
        if args == ["-f", "-"] {
            let text = String::from_utf8(stdin.expect("nft -f - reads its file from stdin").to_vec()).unwrap();
            st.files.push(text.clone());
            if let Some((rel, left)) = st.remake_during_load.clone() {
                if left > 0 {
                    remake(&root, &rel);
                    st.remake_during_load = Some((rel, left - 1));
                }
            }
            let name = text.split_whitespace().nth(2).expect("table inet <name> first").trim_end_matches('{').to_string();
            assert!(name.starts_with("k2agents_"), "{text}");
            if text.contains(&format!("delete table inet {name}\n")) {
                st.tables.remove(&name);
            } else {
                st.tables.insert(name, text);
            }
            return ok("");
        }
        if args.len() == 4 && args[..3] == ["list", "table", "inet"] {
            return match st.tables.get(&args[3]) {
                Some(t) => ok(t),
                None => ExecOut { status: 1, stdout: vec![], stderr: b"Error: No such file or directory".to_vec() },
            };
        }
        ExecOut { status: 1, stdout: vec![], stderr: format!("unexpected nft call {args:?}").into_bytes() }
    });
    t.exec.0.borrow_mut().programs_in.insert(NFT.into(), prog);
    (t, nft)
}

/// The cgroup at `abs` made again: a new directory (a new inode) in its
/// place, as systemd does when a slice is stopped and started.
fn remake(root: &Path, abs: &str) {
    let p = under(root, abs);
    let fresh = p.with_extension("remade");
    std::fs::create_dir_all(&fresh).unwrap();
    std::fs::remove_dir_all(&p).unwrap();
    std::fs::rename(&fresh, &p).unwrap();
}

/// The layout the box above has, with `ports`.
fn layout(ports: &[u16]) -> NftLayout {
    NftLayout {
        uid: K2_UID,
        daemon_ports: ports.to_vec(),
        daemon_cgroup: "system.slice/k2-daemon.service".into(),
        apps: vec![],
        apps_slice: false,
        manager: None,
        manager_apps: None,
        user_slice: false,
    }
}

fn js(o: &crate::Outcome) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&o.stdout)))
}

fn nft_calls(t: &T) -> Vec<String> {
    t.calls().into_iter().filter(|(p, _, _)| p == NFT).map(|(_, a, _)| a.join(" ")).collect()
}

fn status(t: &T) -> serde_json::Value {
    let o = t.call(&["agents", "nft", "status"]);
    ok(&o);
    js(&o)
}

fn whys(v: &serde_json::Value) -> String {
    v["why"].as_array().unwrap_or_else(|| panic!("no why: {v}")).iter().map(|w| w.as_str().unwrap().to_string()).collect::<Vec<_>>().join(" | ")
}

#[test]
fn agents_nft_apply_loads_the_rendered_table_in_one_nft_f() {
    let (t, nft) = nft_box();
    let o = t.call(&["agents", "nft", "apply", PORT]);
    ok(&o);
    let v = js(&o);
    assert_eq!((v["state"].as_str(), v["applied"].as_bool(), v["settled"].as_bool(), v["tries"].as_u64()), (Some("logging"), Some(true), Some(true), Some(1)), "{v}");
    let want = ruleset(&layout(&[41234])).unwrap();
    assert_eq!(nft.borrow().files, vec![want.clone()], "exactly one nft -f, the rendered file");
    assert_eq!(nft_calls(&t).iter().filter(|c| *c == "-f -").count(), 1);
    // What it loaded is on record, inode by inode.
    let rec: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(t.p(&rec())).expect("the record")).unwrap();
    assert_eq!(rec["text"], want);
    assert_eq!(rec["ports"], serde_json::json!([41234]));
    let paths: Vec<&str> = rec["cgroups"].as_array().unwrap().iter().map(|c| c["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["system.slice/k2-daemon.service", "k2agents.slice/k2agents-open.slice", "k2agents.slice/k2agents-fenced.slice"]);
    for c in rec["cgroups"].as_array().unwrap() {
        let ino = std::fs::metadata(t.p(&format!("/sys/fs/cgroup/{}", c["path"].as_str().unwrap()))).unwrap().ino();
        assert_eq!(c["ino"].as_u64(), Some(ino), "{c}");
    }
    assert!(!want.contains(" drop") && !want.contains("reject"), "stage 1 drops nothing");
}

#[test]
fn agents_nft_apply_twice_gives_the_same_table_and_stays_logging() {
    let (t, nft) = nft_box();
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    let files = nft.borrow().files.clone();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0], files[1]);
    assert_eq!(status(&t)["state"], "logging");
    // Another port is another table (the sets change), and says so.
    ok(&t.call(&["agents", "nft", "apply", "41300", "41301"]));
    let last = nft.borrow().files.last().cloned().unwrap();
    assert!(last.contains("\t\telements = { 41300, 41301 }\n"), "{last}");
}

#[test]
fn agents_nft_status_says_stale_when_a_slice_is_remade_and_apply_mends_it() {
    let (t, _nft) = nft_box();
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    assert_eq!(status(&t)["state"], "logging");
    remake(&t.root, OPEN);
    let v = status(&t);
    assert_eq!(v["state"], "stale", "{v}");
    assert!(whys(&v).contains("k2agents.slice/k2agents-open.slice was re-made since the table loaded"), "{v}");
    let open = v["cgroups"].as_array().unwrap().iter().find(|c| c["line"] == "open").unwrap().clone();
    assert_eq!(open["current"], false, "{open}");
    assert_ne!(open["recordedIno"], open["liveIno"]);
    // The daemon's unit re-made (a full stop and start): stale too.
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    assert_eq!(status(&t)["state"], "logging");
    remake(&t.root, &format!("/sys/fs/cgroup{UNIT}"));
    let v = status(&t);
    assert!(whys(&v).contains("system.slice/k2-daemon.service was re-made"), "{v}");
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    assert_eq!(status(&t)["state"], "logging");
}

#[test]
fn agents_nft_status_says_missing_when_the_table_is_flushed_or_never_loaded() {
    let (t, nft) = nft_box();
    let v = status(&t);
    assert_eq!((v["state"].as_str(), v["table"].as_bool()), (Some("missing"), Some(false)), "{v}");
    assert!(whys(&v).contains("never applied"), "{v}");
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    nft.borrow_mut().tables.remove(K2T); // another program ran `nft flush ruleset`
    let v = status(&t);
    assert_eq!(v["state"], "missing", "{v}");
    assert!(whys(&v).contains("flushed by another program"), "{v}");
    // A table of another shape under the same name is not ours.
    nft.borrow_mut().tables.insert(K2T.into(), "table inet k2agents_1001 {\n\tchain out {\n\t}\n}\n".into());
    let v = status(&t);
    assert_eq!(v["state"], "stale", "{v}");
    assert!(whys(&v).contains("not this helper's stage-1 table"), "{v}");
}

#[test]
fn agents_nft_status_is_stale_when_the_layout_moved_since_the_load() {
    let (t, nft) = nft_box();
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    // The K2 user's manager starts and someone logs in: lines the loaded
    // table doesn't have.
    mkdirs(&t.root, &["/sys/fs/cgroup/user.slice/user-1001.slice/user@1001.service"]);
    let v = status(&t);
    assert_eq!(v["state"], "stale", "{v}");
    let w = whys(&v);
    assert!(w.contains("came") && w.contains("user.slice/user-1001.slice/user@1001.service") && w.contains("user.slice"), "{w}");
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    assert_eq!(status(&t)["state"], "logging");
    let text = nft.borrow().tables.get(K2T).cloned().unwrap();
    assert!(text.contains("socket cgroupv2 level 3 \"user.slice/user-1001.slice/user@1001.service\" counter name \"manager\" accept"), "{text}");
    assert!(text.contains("socket cgroupv2 level 1 \"user.slice\" counter name \"user\" accept"), "{text}");
}

#[test]
fn agents_nft_apps_get_their_own_ports_on_their_own_cgroups_only() {
    let (t, nft) = nft_box();
    let state = r#"{"apps":{"acme":38601,"ghost":38602,"bad id!":38603,"far":4000}}"#;
    std::fs::create_dir_all(t.p("/var/lib/k2-root-helper")).unwrap();
    std::fs::write(t.p(NFT_APPS_STATE), state).unwrap();
    // acme runs as a process App; ghost has no cgroup now.
    mkdirs(&t.root, &["/sys/fs/cgroup/k2apps.slice/k2app-process@acme.service"]);
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    let text = nft.borrow().tables.get(K2T).cloned().unwrap();
    let want = ruleset(&NftLayout {
        apps: vec![AppLine { path: "k2apps.slice/k2app-process@acme.service".into(), ports: vec![38601, 38901] }],
        apps_slice: true,
        ..layout(&[41234])
    })
    .unwrap();
    assert_eq!(text, want);
    for absent in ["ghost", "38602", "38603", "bad id", "4000"] {
        assert!(!text.contains(absent), "{absent}:\n{text}");
    }
    assert!(text.contains("socket cgroupv2 level 1 \"k2apps.slice\" counter name \"app_other\" limit rate 2/second burst 5 packets log prefix \"k2agents: app other-port \""), "{text}");
}

#[test]
fn agents_nft_apply_loads_again_when_a_cgroup_is_remade_during_the_load() {
    let (t, nft) = nft_box();
    nft.borrow_mut().remake_during_load = Some((OPEN.into(), 1));
    let v = js(&{
        let o = t.call(&["agents", "nft", "apply", PORT]);
        ok(&o);
        o
    });
    assert_eq!((v["tries"].as_u64(), v["settled"].as_bool(), v["state"].as_str()), (Some(2), Some(true), Some("logging")), "{v}");
    assert_eq!(nft.borrow().files.len(), 2);
    // Re-made through every try: loaded, said, audited, never refused (stage 1).
    let (t, nft) = nft_box();
    nft.borrow_mut().remake_during_load = Some((OPEN.into(), 99));
    let o = t.call(&["agents", "nft", "apply", PORT]);
    ok(&o);
    let v = js(&o);
    assert_eq!((v["tries"].as_u64(), v["settled"].as_bool(), v["state"].as_str()), (Some(3), Some(false), Some("stale")), "{v}");
    assert!(whys(&v).contains("re-made while the table loaded"), "{v}");
    assert_eq!(nft.borrow().files.len(), 3);
    assert!(t.audit.0.borrow().iter().any(|l| l.contains("cgroup_remade_during_load")), "audited");
}

#[test]
fn agents_nft_without_nft_refuses_apply_and_status_says_why() {
    let (t, nft) = nft_box();
    std::fs::remove_file(t.p(NFT)).unwrap();
    let o = t.call(&["agents", "nft", "apply", PORT]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("nft is not installed on this box"), "{}", o.stderr);
    let v = status(&t);
    assert_eq!((v["state"].as_str(), v["nft"].as_bool()), (Some("missing"), Some(false)), "{v}");
    assert!(whys(&v).contains("nothing else changes"), "{v}");
    assert!(nft.borrow().files.is_empty() && nft_calls(&t).is_empty(), "nft never run: {:?}", nft_calls(&t));
    // Remove still clears the record.
    ok(&t.call(&["agents", "nft", "remove"]));
}

#[test]
fn agents_nft_refuses_before_agents_setup() {
    let (t, nft) = nft_box();
    std::fs::remove_dir_all(t.p(TOP)).unwrap();
    let o = t.call(&["agents", "nft", "apply", PORT]);
    assert_eq!(o.code, exit::STATE, "{}", o.stderr);
    assert!(o.stderr.contains("agents setup first"), "{}", o.stderr);
    assert!(nft.borrow().files.is_empty(), "nothing loaded");
    assert!(!t.p(&rec()).exists());
}

#[test]
fn agents_nft_every_verb_is_the_daemons_alone() {
    let (t, nft) = nft_box();
    t.as_agent();
    for argv in [&["agents", "nft", "apply", PORT][..], &["agents", "nft", "status"], &["agents", "nft", "remove"]] {
        let o = t.call(argv);
        assert_eq!(o.code, exit::NOT_DAEMON, "{argv:?}: {}", o.stderr);
    }
    assert!(nft_calls(&t).is_empty() && nft.borrow().files.is_empty());
    // The daemon's main process, but its daemon.toml entry is a user unit:
    // `agents setup`'s check refuses it too, remove included (review F2:
    // remove takes apply's check, not the bare main-process one).
    t.as_daemon();
    std::fs::write(t.p(DAEMON_TOML), "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"user\"\n").unwrap();
    for argv in [&["agents", "nft", "apply", PORT][..], &["agents", "nft", "status"], &["agents", "nft", "remove"]] {
        let o = t.call(argv);
        assert_ne!(o.code, exit::OK, "{argv:?}");
    }
    assert!(nft.borrow().files.is_empty());
    // Argv beyond the daemon's ports never parses.
    t.as_daemon();
    for argv in [&["agents", "nft", "apply", "80"][..], &["agents", "nft", "apply", PORT, PORT], &["agents", "nft", "apply", "1", "2", "3"], &["agents", "nft", "flush"]] {
        assert_eq!(t.call(argv).code, exit::ARGV, "{argv:?}");
    }
}

#[test]
fn agents_nft_remove_deletes_the_table_and_the_record() {
    let (t, nft) = nft_box();
    ok(&t.call(&["agents", "nft", "apply", PORT]));
    let o = t.call(&["agents", "nft", "remove"]);
    ok(&o);
    let v = js(&o);
    assert_eq!((v["removedTable"].as_bool(), v["removedRecord"].as_bool()), (Some(true), Some(true)), "{v}");
    assert_eq!(nft.borrow().files.last().map(String::as_str), Some("table inet k2agents_1001\ndelete table inet k2agents_1001\n"));
    assert!(!nft.borrow().tables.contains_key(K2T) && !t.p(&rec()).exists());
    let v = js(&t.call(&["agents", "nft", "remove"]));
    assert_eq!(v["changed"], false, "nothing left: {v}");
    assert_eq!(status(&t)["state"], "missing");
}

#[test]
fn agents_nft_rides_protocol_20_and_its_own_namespace_flag() {
    let (t, _) = nft_box();
    let o = t.call(&["helper", "version"]);
    ok(&o);
    let v = js(&o);
    assert_eq!(v["protocol"], 26, "26 is 0.47.2's agent walls record mode (W-B2); 25 is the first bump after 0.46.20 (sudo for agents, desktop x11-dir); 24 is 0.46.20's root owner reset; the agents nft table rides 20, 0.46.19's first bump; 21 (the report card's compliance read) is on top; 22 is 0.46.20's (fenced sessions' terminal devices)");
    assert_eq!(v["namespaces"]["agentnft"], true, "{v}");
    assert_eq!(v["namespaces"]["agentscope"], true, "additive");
    assert_eq!(v["namespaces"]["hostedclaim"], true, "protocol 20 carries the claim marker's removal too: one bump, two flags");
    assert!(crate::BUILD_MARKER.contains(" proto=26 "), "{}", crate::BUILD_MARKER);
    assert_eq!(rec(), format!("{STATE_DIR}/agents-nft-1001.json"), "the record sits in the helper's state dir, one per daemon user");
}

/// Review F2 (two daemons on one box, k2 and k2std): each has its own table
/// and record. One applies, the other applies, either one's remove and
/// status touch only its own; a daemon with scopes off can't delete the
/// other's table.
#[test]
fn agents_nft_two_daemons_keep_their_own_tables() {
    const STD_PID: i32 = 7100;
    const STD_UID: u32 = 1002;
    const STD_UNIT: &str = "/system.slice/k2-daemon-std.service";
    let (t, nft) = nft_box();
    let toml = "[[daemon]]\nuser = \"k2\"\nunit = \"k2-daemon.service\"\nscope = \"system\"\n\
                [[daemon]]\nuser = \"k2std\"\nunit = \"k2-daemon-std.service\"\nscope = \"system\"\n";
    std::fs::write(t.p(DAEMON_TOML), toml).unwrap();
    mkdirs(&t.root, &[&format!("/proc/{STD_PID}"), &format!("/sys/fs/cgroup{STD_UNIT}")]);
    std::fs::write(t.p(&format!("/proc/{STD_PID}/cgroup")), format!("0::{STD_UNIT}/daemon\n")).unwrap();
    {
        let mut p = t.procs.0.borrow_mut();
        p.users.insert("k2std".into(), STD_UID);
        p.procs.insert(STD_PID, P { exe: "/home/k2std/.local/bin/k2-daemon".into(), exe_owner: STD_UID, ppid: 1, ruid: STD_UID, sid: STD_PID });
    }
    t.exec.0.borrow_mut().main_pids.insert("k2-daemon-std.service".into(), STD_PID);
    let as_std = |on: bool| {
        let mut p = t.procs.0.borrow_mut();
        let sudo = p.procs.get_mut(&SUDO_PID).unwrap();
        (sudo.ppid, sudo.sid) = if on { (STD_PID, STD_PID) } else { (DAEMON_PID, DAEMON_PID) };
        p.own_sid = if on { STD_PID } else { DAEMON_PID };
    };

    ok(&t.call(&["agents", "nft", "apply", PORT]));
    as_std(true);
    let v = js(&{
        let o = t.call(&["agents", "nft", "apply", "41300"]);
        ok(&o);
        o
    });
    assert_eq!((v["tableName"].as_str(), v["uid"].as_u64(), v["state"].as_str()), (Some("k2agents_1002"), Some(1002), Some("logging")), "{v}");
    let tables: Vec<String> = nft.borrow().tables.keys().cloned().collect();
    assert_eq!(tables, ["k2agents_1001", "k2agents_1002"], "one table per daemon user");
    let std_text = nft.borrow().tables.get("k2agents_1002").cloned().unwrap();
    assert!(std_text.contains("meta skuid 1002 ") && std_text.contains("\"system.slice/k2-daemon-std.service\"") && !std_text.contains("skuid 1001"), "{std_text}");
    assert!(t.p(&state_file(STD_UID)).exists() && t.p(&rec()).exists());

    // k2std removes (its scopes turned off): k2's table and record stay,
    // and k2's status is still logging.
    let v = js(&{
        let o = t.call(&["agents", "nft", "remove"]);
        ok(&o);
        o
    });
    assert_eq!(v["removedTable"], true, "{v}");
    assert_eq!(nft.borrow().files.last().map(String::as_str), Some("table inet k2agents_1002\ndelete table inet k2agents_1002\n"));
    assert!(nft.borrow().tables.contains_key(K2T) && t.p(&rec()).exists(), "the other daemon's table and record are untouched");
    assert!(!t.p(&state_file(STD_UID)).exists());
    as_std(false);
    assert_eq!(status(&t)["state"], "logging", "k2's own table is current");
    // A daemon's status never reads another's table.
    as_std(true);
    let v = status(&t);
    assert_eq!((v["state"].as_str(), v["tableName"].as_str()), (Some("missing"), Some("k2agents_1002")), "{v}");
}

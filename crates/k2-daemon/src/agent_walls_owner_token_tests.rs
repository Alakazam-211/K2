//! W-B3 tests: held back without the switch; the owner token from an
//! agent's session is recorded and the call still answers; a person's isn't
//! recorded; one lookup per connection; a record row holds only the agent,
//! kind, time and `<channel> <METHOD> <path>` (no header, query, body or
//! token); the lookup by the socket's cgroup id, its `/proc` fallback and
//! their bounds; what a lookup costs.

use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;

const OWNER: &str = "w-b3-owner-token-5f1c9d2e7a4b8c6d0e3f";
const HEADER_VALUE: &str = "w-b3-header-value-31f7";
const QUERY_VALUE: &str = "w-b3-query-value-8c2e";
const BODY_VALUE: &str = "w-b3-body-value-a94d";

/// Every file under `dir`, recursively (no links followed).
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                out.push(e.path());
            }
        }
    }
    out
}

/// Fails if any file under `dir` holds `needle`'s bytes; returns how many
/// files were read (so a test can't pass on an empty tree by accident).
fn assert_no_bytes(dir: &Path, needle: &str) -> usize {
    let files = files_under(dir);
    for f in &files {
        let b = std::fs::read(f).unwrap_or_else(|e| panic!("read {}: {e}", f.display()));
        assert!(!b.windows(needle.len()).any(|w| w == needle.as_bytes()), "{} holds {needle:?}", f.display());
    }
    files.len()
}

/// One answer off a keep-alive connection: status and body (by its
/// Content-Length).
fn read_answer(s: &mut TcpStream) -> (u16, String) {
    let mut raw = Vec::new();
    let mut b = [0u8; 1];
    while !raw.ends_with(b"\r\n\r\n") {
        let n = s.read(&mut b).expect("read the answer's head");
        assert!(n == 1, "the daemon closed before a whole head: {:?}", String::from_utf8_lossy(&raw));
        raw.push(b[0]);
    }
    let head = String::from_utf8_lossy(&raw).to_string();
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("no status line: {head:?}"));
    let len: usize = head
        .lines()
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse().expect("a length")))
        .unwrap_or_else(|| panic!("no Content-Length: {head:?}"));
    let mut body = vec![0u8; len];
    s.read_exact(&mut body).expect("read the body");
    (status, String::from_utf8_lossy(&body).to_string())
}

/// Requests on ONE connection whose client port is first named as `found`
/// (the harness's stand-in for the cgroup lookup). Each answer, and how many
/// lookups the connection took.
fn on_one_connection(port: u16, found: Found, heads: &[String]) -> (Vec<(u16, String)>, u32) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect to the test daemon");
    s.set_read_timeout(Some(Duration::from_secs(30))).expect("read timeout");
    let client = s.local_addr().expect("client addr").port();
    set_test_peer(client, found);
    let mut out = Vec::new();
    for h in heads {
        s.write_all(h.as_bytes()).expect("write");
        out.push(read_answer(&mut s));
    }
    (out, clear_test_peer(client))
}

fn get(path_and_query: &str, bearer: Option<&str>) -> String {
    let auth = bearer.map(|b| format!("Authorization: Bearer {b}\r\n")).unwrap_or_default();
    format!("GET {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}\r\n")
}

fn owner_token_rows(ws: &str) -> u64 {
    k2_core::agent_walls::summary().by_agent.get(ws).and_then(|m| m.get(&Kind::OwnerToken)).copied().unwrap_or(0)
}

/// The gate, end to end through the real dispatcher (and its bite): without
/// `K2_AGENT_WALLS_RECORD=1` an agent's owner-token call takes no lookup and
/// writes nothing; with it, it's recorded once per call, looked up once per
/// connection, and still answers 200. A person's call answers 200 and isn't
/// recorded.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_back_without_the_switch_and_recorded_with_it() {
    let home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    let d = crate::test_harness::start(OWNER).await;
    let port = d.port;
    tokio::task::block_in_place(|| {
        let list = || get(&format!("/cli/projects/list?token={OWNER}"), None);

        let off = k2_core::test_env::EnvVar::remove(crate::agent_walls_record::ENV_RECORD);
        assert!(!switch_on());
        let (answers, lookups) = on_one_connection(port, Found::Agent("wsagent1".into()), &[list()]);
        assert_eq!(answers[0].0, 200, "{}", answers[0].1);
        assert_eq!(lookups, 0, "no lookup without the switch");
        assert_eq!(owner_token_rows("wsagent1"), 0, "nothing recorded without the switch");
        assert!(!std::path::Path::new(&k2_core::agent_walls::default_path()).exists(), "no walls record file without the switch");
        drop(off);

        let _on = k2_core::test_env::EnvVar::set(crate::agent_walls_record::ENV_RECORD, "1");
        assert!(switch_on());
        let heads = [list(), get("/cli/projects/list", Some(OWNER)), list()];
        let (answers, lookups) = on_one_connection(port, Found::Agent("wsagent1".into()), &heads);
        for (st, body) in &answers {
            assert_eq!(*st, 200, "recorded, never refused: {body}");
        }
        assert_eq!(lookups, 1, "one lookup for the connection, not one per request");
        assert_eq!(owner_token_rows("wsagent1"), 3, "each call is in the walls record");

        let before = k2_core::agent_walls::summary().total;
        let (answers, _) = on_one_connection(port, Found::NotAgent, &[list()]);
        assert_eq!(answers[0].0, 200, "a person's call: {}", answers[0].1);
        assert_eq!(k2_core::agent_walls::summary().total, before, "a person's call isn't recorded");
        assert!(assert_no_bytes(home.path(), OWNER) > 0);
    });
}

/// A record row holds the agent, the kind, the time and `tcp GET <path>`:
/// no header, no query, nothing from the body, never the token (the whole
/// `~/.k2`, the audit included, is searched).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_record_row_holds_only_agent_kind_time_channel_method_and_path() {
    let home = k2_core::test_env::TempHome::new();
    k2_core::db::init_for_tests();
    let _on = k2_core::test_env::EnvVar::set(crate::agent_walls_record::ENV_RECORD, "1");
    let d = crate::test_harness::start(OWNER).await;
    let port = d.port;
    tokio::task::block_in_place(|| {
        let head = format!(
            "GET /cli/projects/list?token={OWNER}&probe={QUERY_VALUE} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Probe: {HEADER_VALUE}\r\nContent-Length: {}\r\n\r\n{BODY_VALUE}",
            BODY_VALUE.len()
        );
        let (answers, _) = on_one_connection(port, Found::Agent("wsrow".into()), &[head]);
        assert_eq!(answers[0].0, 200, "{}", answers[0].1);
        k2_core::agent_walls::flush().expect("flush the walls record");
        let rec = std::fs::read_to_string(k2_core::agent_walls::default_path()).expect("the walls record exists");
        let rows: Vec<serde_json::Value> = rec.lines().filter(|l| l.contains("\"wsrow\"")).map(|l| serde_json::from_str(l).expect("a JSON line")).collect();
        assert_eq!(rows.len(), 2, "a first line and a count line: {rec}");
        for r in &rows {
            let keys: std::collections::BTreeSet<&str> = r.as_object().expect("an object").keys().map(String::as_str).collect();
            let want: std::collections::BTreeSet<&str> = match r["t"].as_str() {
                Some("first") => ["t", "v", "at", "ws", "kind", "what"].into(),
                Some("count") => ["t", "v", "hour", "ws", "kind", "what", "n"].into(),
                other => panic!("an unknown line kind {other:?}: {r}"),
            };
            assert_eq!(keys, want, "{r}");
            assert_eq!(r["kind"], "owner_token", "{r}");
            assert_eq!(r["what"], "tcp GET /cli/projects/list", "channel, method and path only: {r}");
        }
        for needle in [OWNER, HEADER_VALUE, QUERY_VALUE, BODY_VALUE] {
            assert!(assert_no_bytes(home.path(), needle) > 0);
        }
    });
}

/// A route that carries the token (in a segment or the query) is kept
/// without it.
#[test]
fn a_route_with_the_token_in_it_is_kept_without_it() {
    let home = k2_core::test_env::TempHome::new();
    note(&Found::Agent("wsagent2".into()), &what_of("tcp", "post", &format!("/cli/x/{OWNER}/y?token={OWNER}"), OWNER));
    assert_eq!(owner_token_rows("wsagent2"), 1);
    k2_core::agent_walls::flush().expect("flush");
    let rec = std::fs::read_to_string(k2_core::agent_walls::default_path()).expect("the walls record exists");
    assert!(rec.contains(&format!("tcp POST /cli/x/{REDACTED}/y")), "{rec}");
    assert!(assert_no_bytes(home.path(), OWNER) > 0);
}

#[test]
fn what_is_channel_method_and_path_only() {
    assert_eq!(route_what("/cli/projects/list?token=abc", "abc"), "/cli/projects/list");
    assert_eq!(route_what("/cli/projects/list", "abc"), "/cli/projects/list");
    assert_eq!(route_what("/cli/grant/abc/open", "abc"), format!("/cli/grant/{REDACTED}/open"));
    assert_eq!(route_what("/cli/a#frag", ""), "/cli/a");
    assert_eq!(what_of("tcp", "get", "/cli/a?x=1", "t"), "tcp GET /cli/a");
    assert_eq!(what_of("cell-socket", "POST", "/cli/b", "t"), "cell-socket POST /cli/b");
    assert_eq!(what_of("tcp", "G3T", "/cli/a", "t"), "tcp - /cli/a", "a method that isn't a word");
}

/// The gate's rule: the switch AND the walls not off.
#[test]
fn the_gate_needs_the_switch_and_the_walls_on() {
    for (switch, mode, on) in [
        (false, Mode::Off, false),
        (false, Mode::Record, false),
        (false, Mode::Enforce, false),
        (true, Mode::Off, false),
        (true, Mode::Record, true),
        (true, Mode::Enforce, true),
    ] {
        assert_eq!(gate_on(switch, mode), on, "switch {switch}, {mode:?}");
    }
    let lo: SocketAddr = "127.0.0.1:50000".parse().unwrap();
    let lan: SocketAddr = "192.168.1.9:50000".parse().unwrap();
    assert!(worth_checking_from(true, lo, || true));
    assert!(!worth_checking_from(false, lo, || panic!("identity isn't read with the gate shut")));
    assert!(!worth_checking_from(true, lan, || true), "off loopback");
    assert!(!worth_checking_from(true, lo, || false), "no agent identity on this box");
}

#[test]
fn availability_is_linux_only_and_a_mac_says_so() {
    if cfg!(target_os = "linux") {
        assert_eq!(availability(), "on");
    } else {
        assert!(availability().starts_with("not available"), "{}", availability());
        assert_eq!(status_json()["note"], UNAVAILABLE_NOTE);
    }
    assert_eq!(status_json()["refuses"], false, "W-B3 refuses nothing");
}

// ── the lookup over a cgroupfs-shaped tree (inode = cgroup id) ──────────

#[cfg(unix)]
struct Tree {
    root: crate::test_support::Scratch,
    avail: Avail,
}

#[cfg(unix)]
const SCOPE_A: &str = "k2agents.slice/k2agents-open.slice/k2-agent-wsA:0123456789abcdef.scope";
#[cfg(unix)]
const OLD: &str = "system.slice/k2-daemon.service/agents";

#[cfg(unix)]
fn tree() -> Tree {
    let root = crate::test_support::Scratch::new();
    for d in [SCOPE_A, &format!("{SCOPE_A}/sub"), "k2agents.slice/k2agents-fenced.slice", &format!("{OLD}/a-wsOld"), "user.slice/user-1000.slice"] {
        std::fs::create_dir_all(root.path().join(d)).expect("tree");
    }
    let avail = Avail {
        agents_dir: root.path().join("k2agents.slice"),
        agents_rel: "/k2agents.slice".into(),
        old_agents_rel: Some(format!("/{OLD}")),
    };
    Tree { root, avail }
}

#[cfg(unix)]
fn ino(t: &Tree, rel: &str) -> u64 {
    inode(&t.root.path().join(rel)).unwrap_or_else(|| panic!("no dir {rel}"))
}

#[cfg(unix)]
fn find_with(t: &Tree, sock: Result<u64, String>, scan: Option<&str>) -> Found {
    let peer: SocketAddr = "127.0.0.1:50000".parse().unwrap();
    let local: SocketAddr = "127.0.0.1:4000".parse().unwrap();
    let sock_id = move |_: SocketAddr, _: SocketAddr| sock.clone();
    let scan = scan.map(str::to_string);
    let proc_scan = move |_: SocketAddr, _: SocketAddr, _: &Path, _: &[PathBuf], _: Instant| scan.clone();
    let p = Probe { fs_root: t.root.path(), avail: &t.avail, sock_id: &sock_id, proc_scan: &proc_scan };
    find(&p, peer, local, Instant::now() + LOOKUP_BUDGET)
}

/// The bite: every row that isn't an agent must stay `NotAgent` (or
/// `Unattributed`); a lookup that skipped the classify step would name an
/// agent for them and go red.
#[cfg(unix)]
#[test]
fn the_sockets_cgroup_id_names_the_agent_and_nothing_else() {
    let t = tree();
    assert_eq!(find_with(&t, Ok(ino(&t, SCOPE_A)), None), Found::Agent("wsA".into()), "an agent's scope");
    assert_eq!(find_with(&t, Ok(ino(&t, &format!("{SCOPE_A}/sub"))), None), Found::Agent("wsA".into()), "below its scope");
    assert_eq!(find_with(&t, Ok(ino(&t, &format!("{OLD}/a-wsOld"))), None), Found::Agent("wsOld".into()), "the old layout");
    // In scope mode the old leaf counts only for an agent's own cgroup in it
    // (Avail::classify); the leaf itself is no agent's.
    assert_eq!(find_with(&t, Ok(ino(&t, OLD)), None), Found::NotAgent, "the old shared leaf, scope mode");
    assert_eq!(find_with(&t, Ok(ino(&t, "k2agents.slice/k2agents-fenced.slice")), None), Found::NotAgent, "a slice is no agent");
    assert_eq!(find_with(&t, Ok(ino(&t, "user.slice/user-1000.slice")), Some(SCOPE_A)), Found::NotAgent, "a person's cgroup; the kernel's answer stands");
    assert_eq!(find_with(&t, Ok(u64::MAX), None), Found::NotAgent, "an id outside the agents' roots");
}

/// Leaf mode (no scopes): the agents' leaf itself names no agent
/// (Unattributed, counted in status only); an `a-<ws>` below it does.
#[cfg(unix)]
#[test]
fn in_leaf_mode_the_shared_leaf_is_unattributed() {
    let mut t = tree();
    t.avail = Avail { agents_dir: t.root.path().join(OLD), agents_rel: format!("/{OLD}"), old_agents_rel: None };
    assert_eq!(find_with(&t, Ok(ino(&t, OLD)), None), Found::Unattributed);
    assert_eq!(find_with(&t, Ok(ino(&t, &format!("{OLD}/a-wsOld"))), None), Found::Agent("wsOld".into()));
    assert_eq!(find_with(&t, Ok(ino(&t, "user.slice/user-1000.slice")), None), Found::NotAgent);
}

#[cfg(unix)]
#[test]
fn without_the_kernels_answer_the_proc_walk_decides() {
    let t = tree();
    let fenced_b = "/k2agents.slice/k2agents-fenced.slice/k2-agent-wsB:fedcba9876543210.scope";
    assert_eq!(find_with(&t, Err("old kernel".into()), Some(fenced_b)), Found::Agent("wsB".into()));
    assert_eq!(find_with(&t, Err("old kernel".into()), None), Found::NotAgent);
    // The root cgroup's id (a cgroup v1 classid on the socket) says nothing.
    let root_id = inode(t.root.path()).expect("root");
    assert_eq!(find_with(&t, Ok(root_id), Some(fenced_b)), Found::Agent("wsB".into()));
}

#[cfg(unix)]
#[test]
fn the_walk_is_bounded_to_the_agents_roots() {
    let t = tree();
    let roots = roots(t.root.path(), &t.avail);
    assert_eq!(roots, vec![t.root.path().join("k2agents.slice"), t.root.path().join(OLD)]);
    let later = Instant::now() + LOOKUP_BUDGET;
    let all = walk(&roots, later);
    assert!(all.iter().all(|d| d.starts_with(&roots[0]) || d.starts_with(&roots[1])), "{all:?}");
    assert_eq!(cgroup_by_id(t.root.path(), &roots, ino(&t, "user.slice/user-1000.slice"), later), None);
    assert_eq!(cgroup_by_id(t.root.path(), &roots, ino(&t, SCOPE_A), later), Some(format!("/{SCOPE_A}")));
}

/// The time bound: past the deadline the walk stops, and a lookup names
/// no agent (records nothing) rather than run on.
#[cfg(unix)]
#[test]
fn a_lookup_past_its_deadline_names_no_agent() {
    let t = tree();
    let roots = roots(t.root.path(), &t.avail);
    assert!(walk(&roots, Instant::now()).is_empty(), "nothing walked past the deadline");
    let peer: SocketAddr = "127.0.0.1:50000".parse().unwrap();
    let local: SocketAddr = "127.0.0.1:4000".parse().unwrap();
    let id = ino(&t, SCOPE_A);
    let sock_id = move |_: SocketAddr, _: SocketAddr| Ok(id);
    let proc_scan = |_: SocketAddr, _: SocketAddr, _: &Path, _: &[PathBuf], _: Instant| None;
    let p = Probe { fs_root: t.root.path(), avail: &t.avail, sock_id: &sock_id, proc_scan: &proc_scan };
    assert_eq!(find(&p, peer, local, Instant::now()), Found::NotAgent);
    assert_eq!(find(&p, peer, local, Instant::now() + LOOKUP_BUDGET), Found::Agent("wsA".into()));
}

/// The count bound: past PROC_PIDS_MAX tableless pids the walk stops,
/// even with the holder listed after them.
#[cfg(target_os = "linux")]
#[test]
fn the_proc_walk_reads_at_most_its_cap_of_processes() {
    let t = tree();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (_s, peer) = l.accept().unwrap();
    let local = l.local_addr().unwrap();
    let roots = roots(t.root.path(), &t.avail);
    let later = || Instant::now() + Duration::from_secs(30);
    // Pids that don't exist read as no fd table; ours comes last.
    let mut procs: String = (0..PROC_PIDS_MAX).map(|i| format!("{}\n", 900_000_000 + i)).collect();
    procs.push_str(&format!("{}\n", std::process::id()));
    std::fs::write(t.root.path().join(SCOPE_A).join("cgroup.procs"), &procs).unwrap();
    assert_eq!(os::proc_scan(peer, local, t.root.path(), &roots, later()), None, "the holder sits past the cap");
    std::fs::write(t.root.path().join(SCOPE_A).join("cgroup.procs"), format!("{}\n", std::process::id())).unwrap();
    assert_eq!(os::proc_scan(peer, local, t.root.path(), &roots, later()), Some(format!("/{SCOPE_A}")));
}

/// What a lookup costs on a busy box (Linux; printed, run with
/// --nocapture): 400 agent scopes, the kernel's answer for a socket in none
/// of them (a person's call: the whole walk, the worst case for the
/// sock_diag way), and the /proc fallback over 400 scopes listing two live
/// processes each that don't hold the socket (its worst case). Each must
/// stay under the budget on average.
#[cfg(target_os = "linux")]
#[test]
fn what_a_lookup_costs_on_a_busy_box() {
    let root = crate::test_support::Scratch::new();
    let mut kids = Vec::new();
    for _ in 0..2 {
        kids.push(std::process::Command::new("sleep").arg("60").spawn().expect("sleep"));
    }
    let listed: String = kids.iter().map(|k| format!("{}\n", k.id())).collect();
    for i in 0..400 {
        let dir = root.path().join(format!("k2agents.slice/k2agents-open.slice/k2-agent-ws{i}:{i:016x}.scope"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup.procs"), &listed).unwrap();
    }
    let avail = Avail { agents_dir: root.path().join("k2agents.slice"), agents_rel: "/k2agents.slice".into(), old_agents_rel: None };
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (_s, peer) = l.accept().unwrap();
    let local = l.local_addr().unwrap();

    let n = 200u32;
    let t0 = Instant::now();
    for _ in 0..n {
        os::sock_cgroup_id(peer, local).expect("sock_diag");
    }
    let diag_only = t0.elapsed() / n;

    let p = Probe { fs_root: root.path(), avail: &avail, sock_id: &os::sock_cgroup_id, proc_scan: &os::proc_scan };
    let t0 = Instant::now();
    for _ in 0..n {
        assert_eq!(find(&p, peer, local, Instant::now() + LOOKUP_BUDGET), Found::NotAgent);
    }
    let diag_walk = t0.elapsed() / n;

    let no_diag = |_: SocketAddr, _: SocketAddr| Err::<u64, String>("as before 5.7".into());
    let p = Probe { fs_root: root.path(), avail: &avail, sock_id: &no_diag, proc_scan: &os::proc_scan };
    let m = 50u32;
    let t0 = Instant::now();
    for _ in 0..m {
        assert_eq!(find(&p, peer, local, Instant::now() + Duration::from_secs(30)), Found::NotAgent);
    }
    let proc_walk = t0.elapsed() / m;
    for mut k in kids {
        let _ = k.kill();
        let _ = k.wait();
    }
    eprintln!("W-B3 cost (400 scopes): sock_diag alone {diag_only:?}; sock_diag + walk {diag_walk:?}; /proc fallback (800 fd tables) {proc_walk:?}; a request after the first on a connection: one task-local read");
    assert!(diag_walk < LOOKUP_BUDGET, "sock_diag + walk {diag_walk:?}");
    assert!(proc_walk < Duration::from_secs(1), "the /proc fallback {proc_walk:?}");
}

// ── sock_diag wire format ───────────────────────────────────────────────

#[test]
fn the_request_asks_for_exactly_the_client_socket() {
    let src: SocketAddr = "127.0.0.1:50000".parse().unwrap();
    let dst: SocketAddr = "127.0.0.1:4000".parse().unwrap();
    let b = diag_request(src, dst, 7);
    assert_eq!(b.len(), 72);
    assert_eq!(u32::from_ne_bytes(b[0..4].try_into().unwrap()), 72);
    assert_eq!(u16::from_ne_bytes(b[4..6].try_into().unwrap()), SOCK_DIAG_BY_FAMILY);
    assert_eq!(&b[16..18], &[2, 6], "AF_INET, TCP");
    assert_eq!(&b[24..26], &50000u16.to_be_bytes(), "the client's port first");
    assert_eq!(&b[26..28], &4000u16.to_be_bytes());
    assert_eq!(&b[28..32], &[127, 0, 0, 1]);
    assert_eq!(&b[44..48], &[127, 0, 0, 1]);
    let v6 = diag_request("[::1]:50000".parse().unwrap(), "[::1]:4000".parse().unwrap(), 7);
    assert_eq!(v6[16], 10, "AF_INET6");
    let mapped = diag_request("[::ffff:127.0.0.1]:50000".parse().unwrap(), "[::ffff:127.0.0.1]:4000".parse().unwrap(), 7);
    assert_eq!(mapped[16], 2, "a v4-mapped peer is an AF_INET socket");
}

fn reply(sport: u16, dport: u16, attrs: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut body = vec![0u8; 72];
    body[0] = 2;
    body[4..6].copy_from_slice(&sport.to_be_bytes());
    body[6..8].copy_from_slice(&dport.to_be_bytes());
    for (ty, data) in attrs {
        let len = 4 + data.len();
        body.extend_from_slice(&(len as u16).to_ne_bytes());
        body.extend_from_slice(&ty.to_ne_bytes());
        body.extend_from_slice(data);
        while !body.len().is_multiple_of(4) {
            body.push(0);
        }
    }
    let mut b = Vec::new();
    b.extend_from_slice(&((16 + body.len()) as u32).to_ne_bytes());
    b.extend_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    b.extend_from_slice(&[0u8; 10]);
    b.extend_from_slice(&body);
    b
}

#[test]
fn the_reply_gives_the_cgroup_id_and_checks_the_socket() {
    let id: u64 = 0x1234_5678_9abc;
    let r = reply(50000, 4000, &[(5, vec![0]), (14, vec![]), (INET_DIAG_CGROUP_ID, id.to_ne_bytes().to_vec())]);
    assert_eq!(diag_cgroup_id(&r, 50000, 4000), Ok(id));
    assert!(diag_cgroup_id(&r, 50001, 4000).is_err(), "another socket's reply");
    let old = reply(50000, 4000, &[(5, vec![0])]);
    assert!(diag_cgroup_id(&old, 50000, 4000).unwrap_err().contains("5.7"));
    let mut err = Vec::new();
    err.extend_from_slice(&36u32.to_ne_bytes());
    err.extend_from_slice(&2u16.to_ne_bytes());
    err.extend_from_slice(&[0u8; 10]);
    err.extend_from_slice(&(-2i32).to_ne_bytes());
    err.extend_from_slice(&[0u8; 16]);
    assert_eq!(diag_cgroup_id(&err, 50000, 4000), Err("sock_diag error 2".into()));
    assert!(diag_cgroup_id(&[1, 2, 3], 1, 2).is_err());
}

// ── the real kernel (Linux) ─────────────────────────────────────────────

/// `sock_diag` names the cgroup this test process made the socket in: its
/// id is that cgroup directory's inode.
#[cfg(target_os = "linux")]
#[test]
fn sock_diag_names_the_cgroup_the_client_socket_was_made_in() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (_s, peer) = l.accept().unwrap();
    assert_eq!(peer, c.local_addr().unwrap());
    let id = os::sock_cgroup_id(peer, l.local_addr().unwrap()).expect("sock_diag answers with a cgroup id (Linux 5.7+)");
    let own = k2_core::agent_cgroup::cgroup_of_pid(std::process::id()).expect("this process's cgroup v2 path");
    let dir = Path::new(k2_core::agent_cgroup::CGROUP_FS).join(own.trim_start_matches('/'));
    assert_eq!(Some(id), inode(&dir), "the socket's cgroup id is {} ({own})", dir.display());
}

/// The fallback finds a process listed in an agent cgroup's `cgroup.procs`
/// that holds the client socket (this test process, listed in a fake one).
#[cfg(target_os = "linux")]
#[test]
fn the_proc_walk_finds_the_holder_listed_in_an_agent_cgroup() {
    let t = tree();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    let (_s, peer) = l.accept().unwrap();
    let local = l.local_addr().unwrap();
    let roots = roots(t.root.path(), &t.avail);
    let later = || Instant::now() + Duration::from_secs(30);
    assert_eq!(os::proc_scan(peer, local, t.root.path(), &roots, later()), None, "no agent cgroup lists this process yet");
    std::fs::write(t.root.path().join(SCOPE_A).join("cgroup.procs"), format!("1\n{}\n", std::process::id())).unwrap();
    assert_eq!(os::proc_scan(peer, local, t.root.path(), &roots, later()), Some(format!("/{SCOPE_A}")));
}

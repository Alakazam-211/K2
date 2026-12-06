//! Antigravity token reading: fixture SQLite files built here with
//! hand-encoded protobuf (the shapes agy writes, per T3 Code's field map),
//! read straight and through the ledger.

use super::*;
use crate::token_usage::{antigravity_roots, host_roots, scan, NoAccounts, Root, Source};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tmp() -> Tmp {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("k2-agy-tokens-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).expect("tmpdir");
    Tmp(dunce::canonicalize(&p).expect("canon tmp"))
}

// ── A tiny protobuf writer ──────────────────────────────────────────

fn put_varint(out: &mut Vec<u8>, mut x: u64) {
    loop {
        let b = (x & 0x7f) as u8;
        x >>= 7;
        if x == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn v(n: u32, x: u64) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, u64::from(n) << 3);
    put_varint(&mut out, x);
    out
}

fn b(n: u32, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_varint(&mut out, (u64::from(n) << 3) | 2);
    put_varint(&mut out, body.len() as u64);
    out.extend_from_slice(body);
    out
}

fn s(n: u32, text: &str) -> Vec<u8> {
    b(n, text.as_bytes())
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

struct U {
    model_id: u64,
    input: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
    reasoning: u64,
    key: &'static str,
}

fn usage_msg(u: &U) -> Vec<u8> {
    let mut parts = vec![v(1, u.model_id), v(2, u.input), v(3, u.output), v(4, u.cache_write), v(5, u.cache_read), v(9, u.reasoning)];
    if !u.key.is_empty() {
        parts.push(s(11, u.key));
    }
    // A fixed64 field agy may add: skipped, never an error.
    let mut fixed = Vec::new();
    put_varint(&mut fixed, (20u64 << 3) | 1);
    fixed.extend_from_slice(&[0u8; 8]);
    parts.push(fixed);
    cat(&parts)
}

fn ts(secs: u64) -> Vec<u8> {
    cat(&[v(1, secs), v(2, 500_000_000)])
}

/// `steps.metadata`: 8 timestamp, 9 usage, 24 {1 model id, 8 name}, 28 retries.
fn step_blob(secs: u64, u: &U, model_id: u64, name: &str, retries: &[U]) -> Vec<u8> {
    let mut model = vec![v(1, model_id)];
    if !name.is_empty() {
        model.push(s(8, name));
    }
    let mut parts = vec![b(8, &ts(secs)), b(9, &usage_msg(u)), b(24, &cat(&model))];
    for r in retries {
        parts.push(b(28, &b(2, &usage_msg(r))));
    }
    cat(&parts)
}

/// `gen_metadata.data`: {1: {3 model id, 4 usage, 9 {4 timestamp}, 19 name}}.
fn gen_blob(secs: u64, u: &U, model_id: u64, name: &str) -> Vec<u8> {
    let inner = cat(&[v(3, model_id), b(4, &usage_msg(u)), b(9, &b(4, &ts(secs))), s(19, name)]);
    b(1, &inner)
}

const A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
const B: &str = "bbbbbbbb-0000-4000-8000-000000000002";
const C: &str = "cccccccc-0000-4000-8000-000000000003";
const T0: u64 = 1_764_900_000; // 2025-12-05

fn conv_db(path: &Path) -> Connection {
    let conn = Connection::open(path).expect("fixture db");
    conn.execute_batch(
        "CREATE TABLE gen_metadata (idx INTEGER, data BLOB);
         CREATE TABLE steps (idx INTEGER, metadata BLOB);
         CREATE TABLE trajectory_metadata_blob (data BLOB);",
    )
    .expect("fixture tables");
    conn
}

fn add_step(conn: &Connection, idx: i64, blob: &[u8]) {
    conn.execute("INSERT INTO steps (idx, metadata) VALUES (?1, ?2)", rusqlite::params![idx, blob]).expect("step");
}

fn add_gen(conn: &Connection, idx: i64, blob: &[u8]) {
    conn.execute("INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)", rusqlite::params![idx, blob]).expect("gen");
}

fn file_uri(p: &Path) -> String {
    format!("file://{}", p.display()).replace(' ', "%20")
}

/// `~/.gemini/antigravity-cli` with the summary index: A in `ws_a`, B in
/// `ws_b`, C a subagent of A whose own folder is `ws_c`.
struct Home {
    _tmp: Tmp,
    home: PathBuf,
    conversations: PathBuf,
    ws_a: PathBuf,
    ws_b: PathBuf,
    ws_c: PathBuf,
    ledger: PathBuf,
}

fn home() -> Home {
    let t = tmp();
    let home = t.0.join("home");
    let cli = home.join(".gemini").join("antigravity-cli");
    let conversations = cli.join("conversations");
    fs::create_dir_all(&conversations).expect("conversations dir");
    let ws_a = t.0.join("work space a");
    let ws_b = t.0.join("ws-b");
    let ws_c = t.0.join("ws-c");
    for w in [&ws_a, &ws_b, &ws_c] {
        fs::create_dir_all(w).expect("ws");
    }
    let idx = Connection::open(cli.join("conversation_summaries.db")).expect("summaries");
    idx.execute_batch(
        "CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT, preview TEXT,
            step_count INTEGER, last_modified_time TEXT, workspace_uris TEXT, parent_conversation_id TEXT);",
    )
    .expect("summaries table");
    for (id, ws, parent) in [(A, &ws_a, ""), (B, &ws_b, ""), (C, &ws_c, A)] {
        idx.execute(
            "INSERT INTO conversation_summaries VALUES (?1, 't', 'p', 2, '2026-12-05 10:00:00.0+00:00', ?2, ?3)",
            rusqlite::params![id, serde_json::json!([file_uri(ws)]).to_string(), parent],
        )
        .expect("summary row");
    }
    let ledger = t.0.join("ledger").join("tokens.sqlite");
    Home { home, conversations, ws_a, ws_b, ws_c, ledger, _tmp: t }
}

/// A: a step and its generation naming the same request (counted once,
/// the larger output), a second step with a nameless Claude model id and a
/// retry on Gemini.
fn write_a(h: &Home) -> Connection {
    let conn = conv_db(&h.conversations.join(format!("{A}.db")));
    let req1 = U { model_id: 1525, input: 100, output: 50, cache_write: 10, cache_read: 1000, reasoning: 20, key: "req-1" };
    add_step(&conn, 0, &step_blob(T0, &req1, 1525, "Gemini 4 Hydrogen", &[]));
    let req1_gen = U { output: 60, ..req1 };
    add_gen(&conn, 0, &gen_blob(T0 + 1, &req1_gen, 1525, "Gemini 4 Hydrogen"));
    let req2 = U { model_id: 333, input: 7, output: 3, cache_write: 0, cache_read: 0, reasoning: 0, key: "req-2" };
    let retry = U { model_id: 1525, input: 5, output: 2, cache_write: 0, cache_read: 0, reasoning: 0, key: "req-3" };
    add_step(&conn, 1, &step_blob(T0 + 60, &req2, 333, "", &[retry]));
    conn
}

fn write_b(h: &Home) {
    let conn = conv_db(&h.conversations.join(format!("{B}.db")));
    let u = U { model_id: 1427, input: 11, output: 22, cache_write: 0, cache_read: 33, reasoning: 0, key: "req-b1" };
    add_step(&conn, 0, &step_blob(T0 + 120, &u, 1427, "", &[]));
}

fn write_c(h: &Home) {
    let conn = conv_db(&h.conversations.join(format!("{C}.db")));
    let u = U { model_id: 1525, input: 1, output: 1, cache_write: 0, cache_read: 0, reasoning: 0, key: "req-c1" };
    add_step(&conn, 0, &step_blob(T0 + 180, &u, 1525, "Gemini 4 Hydrogen", &[]));
}

#[derive(Debug, PartialEq)]
struct Row {
    turn_key: String,
    workspace: String,
    model: String,
    session: String,
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    reasoning: i64,
    recorded_ms: Option<i64>,
}

fn rows(ledger: &Path) -> Vec<Row> {
    let conn = Connection::open(ledger).expect("ledger");
    let mut stmt = conn
        .prepare(
            "SELECT turn_key, workspace_path, model, session_id, input_tokens, output_tokens, cache_read_tokens,
                    cache_write_tokens, reasoning_tokens, recorded_ms
             FROM turns WHERE harness = 'agy' ORDER BY turn_key",
        )
        .expect("select");
    let out = stmt
        .query_map([], |r| {
            Ok(Row {
                turn_key: r.get(0)?,
                workspace: r.get(1)?,
                model: r.get(2)?,
                session: r.get(3)?,
                input: r.get(4)?,
                output: r.get(5)?,
                cache_read: r.get(6)?,
                cache_write: r.get(7)?,
                reasoning: r.get(8)?,
                recorded_ms: r.get(9)?,
            })
        })
        .expect("rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect");
    out
}

fn agy_roots(h: &Home) -> Vec<Root> {
    antigravity_roots(&h.home, true)
}

fn hash(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(fs::read(path).expect("read for hash")).iter().map(|x| format!("{x:02x}")).collect()
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).expect("ls").flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

// ── Straight reads ──────────────────────────────────────────────────

#[test]
fn a_valid_conversation_reads_each_request_once_with_its_model() {
    let h = home();
    drop(write_a(&h));
    let ws = h.ws_a.to_string_lossy().into_owned();
    let drafts = read_conversation(&h.conversations.join(format!("{A}.db")), A, &ws, 0).expect("readable").expect("a conversation");
    let mut by_key: Vec<(String, String, i64, i64, i64, i64, i64)> = drafts
        .iter()
        .map(|d| (d.turn_key.clone(), d.model.clone(), d.input, d.output, d.cache_read, d.cache_write, d.reasoning))
        .collect();
    by_key.sort();
    assert_eq!(
        by_key,
        vec![
            ("agy:11:req-1".into(), "gemini-4-hydrogen".into(), 100, 60, 1000, 10, 20),
            ("agy:11:req-2".into(), "claude-sonnet-4-5".into(), 7, 3, 0, 0, 0),
            ("agy:11:req-3".into(), "gemini-4-hydrogen".into(), 5, 2, 0, 0, 0),
        ],
        "the step and its generation are one request (max of the copies); the nameless id 333 is Claude Sonnet 4.5; the retry is learned Gemini"
    );
    let req1 = drafts.iter().find(|d| d.turn_key == "agy:11:req-1").expect("req-1");
    assert_eq!(req1.recorded_ms, Some(T0 as i64 * 1000 + 500), "the earliest copy's time");
    assert!(drafts.iter().all(|d| d.workspace == ws && d.session_id == A));
}

#[test]
fn the_summary_index_is_not_a_conversation() {
    let h = home();
    let index = h.conversations.parent().expect("cli dir").join("conversation_summaries.db");
    assert_eq!(read_conversation(&index, "x", "", 0), Ok(None));
}

#[test]
fn a_blob_we_do_not_know_is_an_error_not_a_crash_or_zero() {
    let h = home();
    let path = h.conversations.join("dddddddd-0000-4000-8000-000000000004.db");
    let conn = conv_db(&path);
    add_step(&conn, 0, &[0x0f, 0x01]); // wire type 7
    drop(conn);
    let err = read_conversation(&path, "d", "", 0).expect_err("unknown blob");
    assert!(err.0.contains("step 0") && err.0.contains("wire type 7"), "{err}");

    let path = h.conversations.join("eeeeeeee-0000-4000-8000-000000000005.db");
    let conn = Connection::open(&path).expect("db");
    conn.execute_batch("CREATE TABLE steps (idx INTEGER, payload BLOB);").expect("other layout");
    drop(conn);
    let err = read_conversation(&path, "e", "", 0).expect_err("unknown columns");
    assert!(err.0.starts_with("unknown layout"), "{err}");

    // A truncated length-delimited field.
    let path = h.conversations.join("ffffffff-0000-4000-8000-000000000006.db");
    let conn = conv_db(&path);
    add_step(&conn, 3, &[(9 << 3) | 2, 50, 1, 2]);
    drop(conn);
    let err = read_conversation(&path, "f", "", 0).expect_err("truncated");
    assert!(err.0.contains("truncated"), "{err}");
}

#[test]
fn reading_never_changes_the_file_or_leaves_anything_beside_it() {
    let h = home();
    drop(write_a(&h));
    let path = h.conversations.join(format!("{A}.db"));
    let (before, files) = (hash(&path), listing(&h.conversations));
    read_conversation(&path, A, "", 0).expect("readable").expect("conversation");
    assert_eq!(hash(&path), before, "the conversation file is byte-for-byte the same");
    assert_eq!(listing(&h.conversations), files, "no journal, WAL or lock file left beside it");
}

#[test]
fn agy_keeps_writing_while_we_read() {
    let h = home();
    let writer = write_a(&h);
    writer.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())).expect("wal");
    // agy holds a write transaction open: our read still works, and agy's
    // commit afterwards is not blocked by us.
    writer.execute_batch("BEGIN IMMEDIATE").expect("agy writes");
    let u = U { model_id: 1525, input: 9, output: 9, cache_write: 0, cache_read: 0, reasoning: 0, key: "req-4" };
    add_step(&writer, 2, &step_blob(T0 + 240, &u, 1525, "Gemini 4 Hydrogen", &[]));
    let mid = read_conversation(&h.conversations.join(format!("{A}.db")), A, "", 0).expect("read beside a writer").expect("conv");
    assert_eq!(mid.len(), 3, "uncommitted rows are not seen");
    writer.execute_batch("COMMIT").expect("agy's commit goes through");
    let after = read_conversation(&h.conversations.join(format!("{A}.db")), A, "", 0).expect("read").expect("conv");
    assert_eq!(after.len(), 4);
}

#[test]
fn model_names_and_prices_follow_t3() {
    assert_eq!(model_name("Claude 4.5 Sonnet (Thinking)"), "claude-sonnet-4-5-thinking");
    assert_eq!(model_name("Claude 4.6 Opus"), "claude-opus-4-6");
    assert_eq!(model_name("Gemini 3.6 Flash (High)"), "gemini-3.6-flash-high");
    assert_eq!(model_name(""), "");
    assert_eq!(rate_model("gemini-3.6-flash-high"), "gemini-3.6-flash");
    assert_eq!(rate_model("gemini-3-flash-agent-a"), "gemini-3.5-flash");
    assert_eq!(rate_model("gemini-3-flash-low"), "gemini-3-flash-preview");
    assert_eq!(rate_model("gemini-pro-orchestrator"), "gemini-4-carbon");
    assert_eq!(rate_model("gemini-4-neon"), "gemini-4-neon");
    assert!(is_concrete("gemini-4-hydrogen") && is_concrete("claude-opus-5-5") && is_concrete("gpt-oss-120b-medium"));
    assert!(!is_concrete("gemini-3-flash-agent") && !is_concrete("model_placeholder"));
}

// ── Through the ledger ──────────────────────────────────────────────

#[test]
fn each_conversation_lands_in_its_own_workspace_and_a_subagent_in_its_parents() {
    let h = home();
    drop(write_a(&h));
    write_b(&h);
    write_c(&h);
    let stats = scan(&h.ledger, &agy_roots(&h), &NoAccounts).expect("scan");
    assert_eq!((stats.files_read, stats.files_unreadable), (3, 0), "{stats:?}");
    let got = rows(&h.ledger);
    let ws = |r: &Row| r.workspace.clone();
    let (a, b) = (h.ws_a.to_string_lossy().into_owned(), h.ws_b.to_string_lossy().into_owned());
    let of = |sess: &str| got.iter().filter(|r| r.session == sess).map(ws).collect::<Vec<_>>();
    assert_eq!(of(A), vec![a.clone(), a.clone(), a.clone()], "A's three requests are A's folder");
    assert_eq!(of(B), vec![b], "B's folder");
    assert_eq!(of(C), vec![a.clone()], "the subagent counts for its parent's folder, not {}", h.ws_c.display());
    let b_row = got.iter().find(|r| r.session == B).expect("B row");
    assert_eq!(
        (b_row.model.as_str(), b_row.input, b_row.output, b_row.cache_read, b_row.cache_write),
        ("gemini-4-carbon", 11, 22, 33, 0)
    );
    assert_eq!(b_row.recorded_ms, Some((T0 as i64 + 120) * 1000 + 500));
    assert_eq!(b_row.turn_key, "agy:11:req-b1");

    // The report the tokens page shows: agy as its own provider, per folder.
    let report = crate::token_usage::report(
        &h.ledger,
        &crate::token_usage::Filter { workspace: Some(a.clone()), ..Default::default() },
        &crate::token_usage::ReportOpts { cost: false, ..Default::default() },
        &[a.clone(), h.ws_b.to_string_lossy().into_owned()],
    )
    .expect("report");
    let harnesses: Vec<&str> = report.harnesses.iter().map(|x| x.harness.as_str()).collect();
    assert_eq!(harnesses, vec!["agy"]);
    assert_eq!(report.total.requests, 4, "A's three and the subagent's one");
}

#[test]
fn an_unknown_format_is_skipped_logged_and_remembered_and_the_rest_still_reads() {
    let h = home();
    drop(write_a(&h));
    let bad = h.conversations.join("dddddddd-0000-4000-8000-000000000004.db");
    let conn = conv_db(&bad);
    add_step(&conn, 0, &[0x0f, 0x01]);
    drop(conn);
    let stats = scan(&h.ledger, &agy_roots(&h), &NoAccounts).expect("the scan never fails on a bad file");
    assert_eq!((stats.files_read, stats.files_unreadable), (1, 1), "{stats:?}");
    assert_eq!(rows(&h.ledger).len(), 3, "A still counts");
    let unreadable = crate::token_usage::agy_unreadable(&h.ledger).expect("list");
    assert_eq!(unreadable.len(), 1);
    assert_eq!(unreadable[0].0, bad.to_string_lossy());
    assert!(unreadable[0].1.contains("wire type 7"), "{:?}", unreadable[0]);
    // Unchanged: not re-read, still counted as unreadable.
    let again = scan(&h.ledger, &agy_roots(&h), &NoAccounts).expect("rescan");
    assert_eq!((again.files_read, again.files_skipped, again.files_unreadable), (0, 2, 1), "{again:?}");
}

#[test]
fn a_grown_conversation_is_read_again_without_double_counting_even_in_wal() {
    let h = home();
    let writer = write_a(&h);
    writer.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())).expect("wal");
    scan(&h.ledger, &agy_roots(&h), &NoAccounts).expect("scan 1");
    assert_eq!(rows(&h.ledger).len(), 3);
    // agy appends a step; with the writer still open it sits in the WAL.
    let u = U { model_id: 1525, input: 4, output: 4, cache_write: 0, cache_read: 0, reasoning: 0, key: "req-4" };
    add_step(&writer, 2, &step_blob(T0 + 300, &u, 1525, "Gemini 4 Hydrogen", &[]));
    let stats = scan(&h.ledger, &agy_roots(&h), &NoAccounts).expect("scan 2");
    assert_eq!(stats.files_read, 1, "the WAL changed, so the file is read again: {stats:?}");
    let got = rows(&h.ledger);
    assert_eq!(got.len(), 4, "{got:?}");
    let req1 = got.iter().find(|r| r.turn_key == "agy:11:req-1").expect("req-1");
    assert_eq!((req1.input, req1.output), (100, 60), "not doubled");
    let stats = scan(&h.ledger, &agy_roots(&h), &NoAccounts).expect("scan 3");
    assert_eq!((stats.files_read, stats.files_skipped), (0, 1), "nothing changed: skipped");
}

// ── The switch ──────────────────────────────────────────────────────

#[test]
fn off_by_default_and_off_lists_no_folder_and_reads_nothing() {
    assert!(!crate::app_settings::AppSettings::default().usage_antigravity_tokens, "token history stays off by default");
    let h = home();
    drop(write_a(&h));
    assert!(antigravity_roots(&h.home, false).is_empty(), "off: no agy folder");
    let stats = scan(&h.ledger, &antigravity_roots(&h.home, false), &NoAccounts).expect("scan with it off");
    assert_eq!((stats.files_seen, stats.files_read), (0, 0));
    assert!(rows(&h.ledger).is_empty(), "nothing read while off");
    {
        let _off = pin(false);
        assert!(host_roots().iter().all(|r| r.source != Source::Antigravity), "host roots skip agy while off");
    }
    {
        let _on = pin(true);
        let roots = host_roots();
        let agy: Vec<&Root> = roots.iter().filter(|r| r.source == Source::Antigravity).collect();
        assert_eq!(agy.len(), 3, "on: the three agy folders");
        assert!(agy.iter().all(|r| r.dir.ends_with("conversations")));
    }
}

#[test]
fn the_idle_scan_reads_only_that_workspaces_conversations() {
    let h = home();
    drop(write_a(&h));
    write_b(&h);
    write_c(&h);
    let stats = crate::token_usage::scan_workspace(&h.ledger, &agy_roots(&h), &h.ws_b.to_string_lossy(), &NoAccounts).expect("idle scan");
    assert_eq!(stats.files_read, 1, "{stats:?}");
    let got = rows(&h.ledger);
    assert!(got.iter().all(|r| r.session == B), "{got:?}");
}

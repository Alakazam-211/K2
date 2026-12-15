//! Runs the conformance vectors in `vectors/` against this crate. The format
//! is described in `vectors/README.md`; this runner is also its reference.
//!
//! Every scan case runs twice: in the reads the vector gives, and again one
//! byte at a time (same liveness, same gaps). The outcome must not change.

use osc_5377::mux::{combine_views, ClientView};
use osc_5377::{
    parse_frame, Direction, Error, Features, HostSession, Message, NoticeQueue, ProgramState,
    RateLimit, Scanner, Verdict,
};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

const FORMAT: &str = "osc-5377-vectors/1";

fn vectors_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vectors")
}

/// Loads a vector file and checks its header; returns its cases.
fn load(name: &str, kind: &str) -> Vec<Value> {
    let path = vectors_dir().join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let doc: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    keys(&doc, &["format", "kind", "description", "cases"], name);
    assert_eq!(doc["format"], FORMAT, "{name}: format");
    assert_eq!(doc["kind"], kind, "{name}: kind");
    let cases = doc["cases"].as_array().expect("cases is an array").clone();
    assert!(!cases.is_empty(), "{name}: no cases");
    let mut ids: Vec<&str> = cases.iter().map(|c| str_of(&c["id"], "id")).collect();
    ids.sort_unstable();
    let before = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), before, "{name}: duplicate case ids");
    cases
}

/// Fails on any key outside `allowed`, so a misspelt key in a vector can't be
/// silently skipped.
fn keys(obj: &Value, allowed: &[&str], at: &str) {
    let map = obj
        .as_object()
        .unwrap_or_else(|| panic!("{at}: not an object"));
    for k in map.keys() {
        assert!(allowed.contains(&k.as_str()), "{at}: unknown key {k:?}");
    }
}

fn str_of<'a>(v: &'a Value, what: &str) -> &'a str {
    v.as_str()
        .unwrap_or_else(|| panic!("{what}: not a string: {v}"))
}

fn bool_of(v: &Value, what: &str) -> bool {
    v.as_bool()
        .unwrap_or_else(|| panic!("{what}: not a bool: {v}"))
}

/// A decimal string, as every integer in the vectors is.
fn u64_of(v: &Value, what: &str) -> u64 {
    str_of(v, what)
        .parse()
        .unwrap_or_else(|e| panic!("{what}: {e}: {v}"))
}

/// An optional bool with the default the format names.
fn opt_bool(obj: &Value, key: &str, default: bool) -> bool {
    match obj.get(key) {
        None => default,
        Some(v) => bool_of(v, key),
    }
}

/// A `text` value: one byte per character, U+0000 to U+007F only.
fn text_bytes(v: &Value, what: &str) -> Vec<u8> {
    str_of(v, what)
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok().filter(u8::is_ascii))
        .collect::<Option<Vec<u8>>>()
        .unwrap_or_else(|| panic!("{what}: text must be ASCII (use hex)"))
}

fn hex_bytes(v: &Value, what: &str) -> Vec<u8> {
    let s = str_of(v, what);
    assert!(s.len() % 2 == 0, "{what}: odd hex length");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or_else(|e| panic!("{what}: {e}")))
        .collect()
}

fn direction(v: &Value) -> Direction {
    match str_of(v, "direction") {
        "to_host" => Direction::ToHost,
        "to_program" => Direction::ToProgram,
        other => panic!("unknown direction {other:?}"),
    }
}

#[derive(Clone)]
enum Chunk {
    Data { bytes: Vec<u8>, live: bool },
    Gap,
}

fn chunks(input: &Value, id: &str) -> Vec<Chunk> {
    input
        .as_array()
        .unwrap_or_else(|| panic!("{id}: input is not an array"))
        .iter()
        .map(|c| {
            keys(c, &["text", "hex", "live", "repeat", "gap"], id);
            if c.get("gap").is_some() {
                assert!(bool_of(&c["gap"], "gap"), "{id}: gap must be true");
                assert_eq!(
                    c.as_object().map(Map::len),
                    Some(1),
                    "{id}: gap stands alone"
                );
                return Chunk::Gap;
            }
            let once = match (c.get("text"), c.get("hex")) {
                (Some(t), None) => text_bytes(t, id),
                (None, Some(h)) => hex_bytes(h, id),
                _ => panic!("{id}: a chunk has exactly one of text, hex, gap"),
            };
            let repeat = match c.get("repeat") {
                None => 1,
                Some(r) => usize::try_from(u64_of(r, "repeat")).expect("repeat fits usize"),
            };
            Chunk::Data {
                bytes: once.repeat(repeat),
                live: opt_bool(c, "live", true),
            }
        })
        .collect()
}

/// The same stream, one byte per read.
fn one_byte_reads(chunks: &[Chunk]) -> Vec<Chunk> {
    let mut out = Vec::new();
    for c in chunks {
        match c {
            Chunk::Gap => out.push(Chunk::Gap),
            Chunk::Data { bytes, live } => out.extend(bytes.iter().map(|&b| Chunk::Data {
                bytes: vec![b],
                live: *live,
            })),
        }
    }
    out
}

fn scan(direction: Direction, chunks: &[Chunk]) -> (Vec<Result<Message, Error>>, bool) {
    let mut scanner = Scanner::new(direction);
    let mut out = Vec::new();
    for c in chunks {
        match c {
            Chunk::Data { bytes, live } => scanner.feed(bytes, *live, |o| out.push(o)),
            Chunk::Gap => out.extend(scanner.gap().map(Err)),
        }
    }
    (out, scanner.in_frame())
}

fn features_json(f: Features) -> Value {
    Value::from(f.tokens().collect::<Vec<_>>())
}

fn features_of(v: &Value) -> Features {
    v.as_array()
        .expect("features is an array")
        .iter()
        .map(|t| {
            let t = str_of(t, "feature");
            Features::from_token(t).unwrap_or_else(|| panic!("unknown feature {t:?}"))
        })
        .fold(Features::NONE, |a, b| a | b)
}

/// The vectors' JSON form of a message: the verb, then each known field
/// present, integers as decimal strings.
fn message_json(msg: &Message) -> Value {
    let mut m = Map::new();
    m.insert("verb".into(), msg.verb().into());
    let mut put = |k: &str, v: String| {
        m.insert(k.into(), v.into());
    };
    let nonce = match msg {
        Message::Query { nonce }
        | Message::Unsubscribe { nonce }
        | Message::Subscribe { nonce, .. }
        | Message::Capabilities { nonce, .. }
        | Message::Subscribed { nonce, .. } => *nonce,
        _ => None,
    };
    match *msg {
        Message::Attached {
            event,
            gen,
            loss,
            cols,
            rows,
        } => {
            put("event", event.token().into());
            put("gen", gen.to_string());
            put("loss", loss.token().into());
            put("cols", cols.to_string());
            put("rows", rows.to_string());
        }
        Message::Presence {
            viewers,
            active,
            pseq,
            reason,
        } => {
            put("viewers", viewers.to_string());
            put("active", u8::from(active).to_string());
            put("pseq", pseq.to_string());
            if let Some(r) = reason {
                put("reason", r.token().into());
            }
        }
        Message::Repaint { rseq, reason } => {
            put("rseq", rseq.to_string());
            if let Some(r) = reason {
                put("reason", r.token().into());
            }
        }
        _ => {}
    }
    if let Some(n) = nonce {
        put("nonce", n.as_str().into());
    }
    if let Message::Subscribe { features, .. }
    | Message::Capabilities { features, .. }
    | Message::Subscribed { features, .. } = *msg
    {
        m.insert("features".into(), features_json(features));
    }
    Value::Object(m)
}

fn outcome_json(o: &Result<Message, Error>) -> Value {
    match o {
        Ok(m) => json!({ "message": message_json(m) }),
        Err(e) => json!({ "error": e.code() }),
    }
}

fn run_scan_file(name: &str) -> usize {
    let cases = load(name, "scan");
    for case in &cases {
        let id = str_of(&case["id"], "id");
        keys(
            case,
            &[
                "id",
                "description",
                "direction",
                "input",
                "expect",
                "canonical",
                "in_frame",
            ],
            id,
        );
        let dir = direction(&case["direction"]);
        let input = chunks(&case["input"], id);
        let expect = case["expect"].as_array().expect("expect is an array");
        for e in expect {
            keys(e, &["message", "error"], id);
        }
        let in_frame = opt_bool(case, "in_frame", false);

        let (got, open) = scan(dir, &input);
        let got_json: Vec<Value> = got.iter().map(outcome_json).collect();
        assert_eq!(&got_json, expect, "{name} {id}: outcomes");
        assert_eq!(open, in_frame, "{name} {id}: in_frame");

        let (bytewise, open) = scan(dir, &one_byte_reads(&input));
        assert_eq!(bytewise, got, "{name} {id}: one byte per read differs");
        assert_eq!(open, in_frame, "{name} {id}: in_frame, one byte per read");

        if let Some(canonical) = case.get("canonical") {
            let canonical = text_bytes(canonical, id);
            let [Ok(msg)] = got.as_slice() else {
                panic!("{name} {id}: canonical needs exactly one message")
            };
            assert_eq!(
                msg.encoded().expect("parsed messages are valid").as_bytes(),
                canonical.as_slice(),
                "{name} {id}: canonical encoding"
            );
            #[cfg(feature = "alloc")]
            assert_eq!(msg.to_vec(), Ok(canonical.clone()), "{name} {id}: to_vec");
            assert_eq!(
                parse_frame(&canonical, dir),
                Ok(*msg),
                "{name} {id}: canonical parses back"
            );
        }
    }
    cases.len()
}

#[test]
fn frames() {
    assert!(run_scan_file("frames.json") >= 100);
}

#[test]
fn stream() {
    assert!(run_scan_file("stream.json") >= 40);
}

/// Parses frames from the program's output, as a host would.
fn host_messages(scanner: &mut Scanner, text: &[u8], live: bool) -> Vec<Message> {
    let mut out = Vec::new();
    scanner.feed(text, live, |o| {
        if let Ok(m) = o {
            out.push(m);
        }
    });
    out
}

#[test]
fn host() {
    for case in load("host.json", "host") {
        let id = str_of(&case["id"], "id");
        keys(&case, &["id", "description", "supported", "steps"], id);
        let mut host = HostSession::new(features_of(&case["supported"]));
        let mut scanner = Scanner::new(Direction::ToHost);
        for (i, step) in case["steps"].as_array().expect("steps").iter().enumerate() {
            let at = format!("{id} step {i}");
            keys(
                step,
                &["consent", "receive", "at_ms", "live", "reply", "check"],
                &at,
            );
            if let Some(c) = step.get("consent") {
                if bool_of(c, "consent") {
                    host.grant_consent();
                } else {
                    host.revoke_consent();
                }
            } else if let Some(r) = step.get("receive") {
                let now = u64_of(&step["at_ms"], "at_ms");
                let live = opt_bool(step, "live", true);
                let mut replies = Vec::new();
                for msg in host_messages(&mut scanner, &text_bytes(r, &at), live) {
                    if let Some(reply) = host.receive(&msg, now) {
                        let reply = reply.encoded().expect("replies are valid");
                        replies.extend_from_slice(reply.as_bytes());
                    }
                }
                let want = step
                    .get("reply")
                    .unwrap_or_else(|| panic!("{at}: no reply key"));
                match want {
                    Value::Null => assert!(replies.is_empty(), "{at}: expected no reply"),
                    w => assert_eq!(replies, text_bytes(w, &at), "{at}: reply"),
                }
            } else if let Some(check) = step.get("check") {
                keys(check, &["subscribed"], &at);
                if let Some(s) = check.get("subscribed") {
                    assert_eq!(host.subscribed(), features_of(s), "{at}: subscribed");
                }
            } else {
                panic!("{at}: empty step");
            }
        }
    }
}

fn verdict_name(v: Verdict) -> &'static str {
    match v {
        Verdict::Accepted => "accepted",
        Verdict::Stale => "stale",
        Verdict::Unsolicited => "unsolicited",
        Verdict::Unsubscribed => "unsubscribed",
        Verdict::WrongDirection => "wrong_direction",
        Verdict::Invalid => "invalid",
    }
}

#[test]
fn program() {
    for case in load("program.json", "program") {
        let id = str_of(&case["id"], "id");
        keys(&case, &["id", "description", "steps"], id);
        let mut program = ProgramState::new();
        let mut scanner = Scanner::new(Direction::ToProgram);
        for (i, step) in case["steps"].as_array().expect("steps").iter().enumerate() {
            let at = format!("{id} step {i}");
            keys(
                step,
                &["send", "receive", "verdicts", "probe_timeout", "check"],
                &at,
            );
            if let Some(s) = step.get("send") {
                let msg = parse_frame(&text_bytes(s, &at), Direction::ToHost)
                    .unwrap_or_else(|e| panic!("{at}: send is not a program frame: {e}"));
                program.sent(&msg);
            } else if let Some(r) = step.get("receive") {
                let mut verdicts: Vec<String> = Vec::new();
                scanner.feed(&text_bytes(r, &at), true, |o| {
                    verdicts.push(match o {
                        Ok(m) => verdict_name(program.receive(&m)).to_string(),
                        Err(e) => format!("error:{}", e.code()),
                    })
                });
                let want: Vec<&str> = step["verdicts"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{at}: verdicts"))
                    .iter()
                    .map(|v| str_of(v, "verdict"))
                    .collect();
                assert_eq!(verdicts, want, "{at}: verdicts");
            } else if step.get("probe_timeout").is_some() {
                assert!(bool_of(&step["probe_timeout"], "probe_timeout"));
                program.probe_timed_out();
            } else if let Some(check) = step.get("check") {
                check_program(&mut program, check, &at);
            } else {
                panic!("{at}: empty step");
            }
        }
    }
}

fn check_program(program: &mut ProgramState, check: &Value, at: &str) {
    keys(
        check,
        &[
            "subscribed",
            "host_features",
            "waiting",
            "presence",
            "repaint",
            "attached",
        ],
        at,
    );
    if let Some(s) = check.get("subscribed") {
        assert_eq!(program.subscribed(), features_of(s), "{at}: subscribed");
    }
    if let Some(h) = check.get("host_features") {
        let want = (!h.is_null()).then(|| features_of(h));
        assert_eq!(program.host_features(), want, "{at}: host_features");
    }
    if let Some(w) = check.get("waiting") {
        assert_eq!(program.waiting(), bool_of(w, "waiting"), "{at}: waiting");
    }
    if let Some(p) = check.get("presence") {
        let got = program
            .presence()
            .map(|p| json!({ "viewers": p.viewers.to_string(), "active": u8::from(p.active).to_string() }));
        assert_eq!(got.as_ref().unwrap_or(&Value::Null), p, "{at}: presence");
    }
    if let Some(r) = check.get("repaint") {
        assert_eq!(
            program.take_repaint(),
            bool_of(r, "repaint"),
            "{at}: repaint"
        );
    }
    if let Some(a) = check.get("attached") {
        let got = program.take_attached().map(|n| {
            json!({
                "event": n.event.token(),
                "loss": n.loss.token(),
                "cols": n.size.0.to_string(),
                "rows": n.size.1.to_string(),
            })
        });
        assert_eq!(got.as_ref().unwrap_or(&Value::Null), a, "{at}: attached");
    }
}

fn view_of(v: &Value) -> ClientView {
    keys(v, &["viewers", "active"], "view");
    ClientView {
        viewers: u32::try_from(u64_of(&v["viewers"], "viewers")).expect("viewers fits u32"),
        active: match str_of(&v["active"], "active") {
            "0" => false,
            "1" => true,
            other => panic!("active {other:?}"),
        },
    }
}

#[test]
fn mux() {
    for case in load("mux.json", "mux") {
        let id = str_of(&case["id"], "id");
        keys(&case, &["id", "description", "views", "expect"], id);
        let views: Vec<ClientView> = case["views"]
            .as_array()
            .expect("views")
            .iter()
            .map(view_of)
            .collect();
        assert_eq!(combine_views(views), view_of(&case["expect"]), "{id}");
    }
}

fn attempts<const N: usize>(mut limit: RateLimit<N>, case: &Value, id: &str) {
    let times = case["attempts_ms"].as_array().expect("attempts_ms");
    let allowed = case["allowed"].as_array().expect("allowed");
    assert_eq!(times.len(), allowed.len(), "{id}: lengths");
    for (t, a) in times.iter().zip(allowed) {
        let t = u64_of(t, "attempts_ms");
        assert_eq!(
            limit.try_acquire(t),
            bool_of(a, "allowed"),
            "{id} at {t} ms"
        );
    }
}

fn notice(v: &Value, at: &str) -> Message {
    parse_frame(&text_bytes(v, at), Direction::ToProgram)
        .unwrap_or_else(|e| panic!("{at}: not a host frame: {e}"))
}

#[test]
fn limits() {
    for case in load("limits.json", "limits") {
        let id = str_of(&case["id"], "id");
        if let Some(limit) = case.get("limit") {
            keys(
                &case,
                &["id", "description", "limit", "attempts_ms", "allowed"],
                id,
            );
            match str_of(limit, "limit") {
                "replies" => attempts(RateLimit::replies(), &case, id),
                "presence" => attempts(RateLimit::presence(), &case, id),
                "repaint" => attempts(RateLimit::repaint(), &case, id),
                other => panic!("{id}: unknown limit {other:?}"),
            }
            continue;
        }
        keys(&case, &["id", "description", "steps"], id);
        let mut queue = NoticeQueue::new();
        for (i, step) in case["steps"].as_array().expect("steps").iter().enumerate() {
            let at = format!("{id} step {i}");
            keys(
                step,
                &["push", "queued", "pop_at_ms", "next_ready_at_ms", "expect"],
                &at,
            );
            if let Some(p) = step.get("push") {
                let queued = queue.push(notice(p, &at));
                assert_eq!(queued, bool_of(&step["queued"], "queued"), "{at}: queued");
                assert!(
                    queue.pending_bytes() <= 3 * osc_5377::MAX_ENCODED_LEN,
                    "{at}: queue bound"
                );
            } else if let Some(t) = step.get("pop_at_ms") {
                let got = queue.pop(u64_of(t, "pop_at_ms"));
                match &step["expect"] {
                    Value::Null => assert_eq!(got, None, "{at}: pop"),
                    w => assert_eq!(got, Some(notice(w, &at)), "{at}: pop"),
                }
            } else if let Some(t) = step.get("next_ready_at_ms") {
                let got = queue.next_ready(u64_of(t, "next_ready_at_ms"));
                match &step["expect"] {
                    Value::Null => assert_eq!(got, None, "{at}: next_ready"),
                    w => assert_eq!(got, Some(u64_of(w, "expect")), "{at}: next_ready"),
                }
            } else {
                panic!("{at}: empty step");
            }
        }
    }
}

/// Every vector file is run by one of the tests above.
#[test]
fn no_vector_file_is_skipped() {
    let mut names: Vec<String> = std::fs::read_dir(vectors_dir())
        .expect("vectors dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".json"))
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "frames.json",
            "host.json",
            "limits.json",
            "mux.json",
            "program.json",
            "stream.json"
        ]
    );
}

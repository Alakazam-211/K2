//! An origin per session on a drawing: `k2 doc origin set X,Y <f>` keeps a
//! point for the caller's session on that `.dxf`, and K2 adds `--origin X,Y`
//! to each of that session's geometry calls on it (CAD v0.6.0: the pack adds
//! the origin to every point a call takes, never to a delta, a size or an
//! angle).
//!
//! The pack keeps no origin: it belongs to the call, so the drawing's
//! `$UCSORG` is never written and every call record shows the origin it
//! used. Keeping one for a session is the host's: here, in the daemon.
//!
//! **Whose.** An origin is keyed by the authenticated session ([`session_of`])
//! and the drawing: an agent's passport session (so parallel tabs, subagents
//! and later conversations of one workspace each have their own) and the
//! person it acts for (`onBehalfOf`); a person's login and how they came in.
//! It is also bound to the kit's connection it was set on (the shared
//! connection of one-shot verbs).
//!
//! **How long.** Until `k2 doc origin clear`, until that session leaves the
//! drawing (`k2 doc leave`), until the kit's session ends (its idle end, a
//! kick, lost rights: [`kit_ended`], from the kit's `Left` event), or a daemon
//! restart. One session leaving ends only its own: another session's origin
//! on the shared connection the leave closed waits, unbound, for that
//! session's next call, and goes if none comes within the kit's idle time.
//!
//! **Rights.** Setting or clearing one needs edit on the drawing (the calls it
//! changes do); showing it needs read.
//!
//! Which calls: `entity add`, `entity move`, `entity rotate`, `entity scale`
//! and `block insert`, and `entity delete` with a selector (`--window` or
//! `--crossing`); never a read, and never a delete by address. `entity find`
//! takes no `--origin`, so a find by `--window` or `--crossing` is refused
//! while the session has one ([`find_window_refusal`]): it would pick another
//! area than `entity delete --window` does with the same numbers.
//!
//! The words come through `/cli/docs/tool` (`argv` `["origin", ...]`), on a
//! `.dxf` K2 writes ([`super::cad_read_only::writer`]); on any other file
//! the tool route answers as before.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use k2_core::brand::CLI_NAME;
use k2_mpc_base::session::ConnId;
use k2_mpc_base::store::DocKey;

use super::caller::DocCaller;
use super::routes::{self, Call};
use crate::cli_response::CliResponse;

/// The most origins kept at once (every session and drawing); setting one
/// past it drops the one set longest ago.
pub const MAX_ORIGINS: usize = 4096;

/// The geometry verbs an origin is added to, by their first two words.
pub const TAKES_ORIGIN: &[&str] = &["entity add", "entity move", "entity rotate", "entity scale", "block insert"];

/// The flag the pack takes.
const FLAG: &str = "--origin";

/// The authenticated session an origin belongs to: an agent's pid, its
/// passport session and the person it acts for; a person's pid and how they
/// came in (the kit's connection, which ends with their session, binds it
/// further). Never sent anywhere: a key in the daemon's memory.
pub(crate) fn session_of(c: &Call) -> String {
    let pid = c.caller.pid();
    match c.caller {
        DocCaller::Agent { session, .. } => {
            format!("{pid} session={} for={}", session.as_deref().unwrap_or("-"), c.on_behalf.unwrap_or("-"))
        }
        DocCaller::Person { via, .. } => format!("{pid} via={via}"),
    }
}

/// One kept origin.
struct Entry {
    origin: String,
    /// The kit connection it is bound to; `None` while it waits for its
    /// session's next call (another session's leave closed the shared one).
    conn: Option<u64>,
    /// When it lost its connection (ms), while `conn` is `None`.
    unbound_at: u64,
    seq: u64,
}

/// The origins kept: by session and doc.
#[derive(Default)]
struct Origins {
    by: HashMap<(String, DocKey), Entry>,
    seq: u64,
}

impl Origins {
    fn set(&mut self, sess: &str, key: &DocKey, origin: &str, conn: u64) {
        self.seq += 1;
        let k = (sess.to_string(), key.clone());
        if !self.by.contains_key(&k) && self.by.len() >= MAX_ORIGINS {
            if let Some(oldest) = self.by.iter().min_by_key(|(_, e)| e.seq).map(|(k, _)| k.clone()) {
                self.by.remove(&oldest);
            }
        }
        self.by.insert(k, Entry { origin: origin.to_string(), conn: Some(conn), unbound_at: 0, seq: self.seq });
    }

    /// The origin for a call of `sess` on `key` through connection `conn`:
    /// bound to it, or unbound within `idle_ms` (then bound to it now). One
    /// bound to another connection belonged to a kit session that ended: it
    /// goes.
    fn get(&mut self, sess: &str, key: &DocKey, conn: u64, now: u64, idle_ms: u64) -> Option<String> {
        let k = (sess.to_string(), key.clone());
        let e = self.by.get_mut(&k)?;
        match e.conn {
            Some(c) if c == conn => Some(e.origin.clone()),
            None if now.saturating_sub(e.unbound_at) <= idle_ms => {
                e.conn = Some(conn);
                Some(e.origin.clone())
            }
            _ => {
                self.by.remove(&k);
                None
            }
        }
    }

    /// The origin `sess` keeps on `key` now, for a read that opens no
    /// connection: bound, or unbound within `idle_ms`.
    fn peek(&self, sess: &str, key: &DocKey, now: u64, idle_ms: u64) -> Option<String> {
        let e = self.by.get(&(sess.to_string(), key.clone()))?;
        (e.conn.is_some() || now.saturating_sub(e.unbound_at) <= idle_ms).then(|| e.origin.clone())
    }

    fn clear(&mut self, sess: &str, key: &DocKey) -> bool {
        self.by.remove(&(sess.to_string(), key.clone())).is_some()
    }

    /// `sess` left `key` through `conn`: its origin goes; another session's
    /// bound to that connection waits unbound for its next call.
    fn left(&mut self, sess: &str, key: &DocKey, conn: u64, now: u64) {
        self.clear(sess, key);
        for ((_, k), e) in self.by.iter_mut() {
            if k == key && e.conn == Some(conn) {
                e.conn = None;
                e.unbound_at = now;
            }
        }
    }

    /// The kit's session on `conn` ended (idle, kicked, rights lost): every
    /// origin bound to it goes.
    fn kit_ended(&mut self, key: &DocKey, conn: u64) {
        self.by.retain(|(_, k), e| !(k == key && e.conn == Some(conn)));
    }
}

fn origins() -> &'static Mutex<Origins> {
    static O: std::sync::OnceLock<Mutex<Origins>> = std::sync::OnceLock::new();
    O.get_or_init(Default::default)
}

fn with<T>(f: impl FnOnce(&mut Origins) -> T) -> T {
    f(&mut origins().lock().unwrap_or_else(|p| p.into_inner()))
}

/// How long an unbound origin waits for its session's next call: the kit's
/// idle time (a session quiet that long has ended).
pub fn idle_ms() -> u64 {
    match super::runtime() {
        Ok(rt) => rt.config().idle_leave_ms,
        Err(_) => k2_mpc_base::session::Config::default().idle_leave_ms,
    }
}

fn now_ms() -> u64 {
    super::host::now_ms()
}

/// `X,Y`: two finite numbers, as the pack reads a point; `None` otherwise.
pub fn parse(text: &str) -> Option<String> {
    let t = text.trim();
    let (x, y) = t.split_once(',')?;
    let ok = |n: &str| !n.is_empty() && n.trim() == n && n.parse::<f64>().is_ok_and(f64::is_finite);
    (t.len() <= 64 && ok(x) && ok(y)).then(|| t.to_string())
}

/// Keep `origin` for session `sess` on `key`, bound to `conn` (an earlier
/// one is replaced).
pub fn set(sess: &str, key: &DocKey, origin: &str, conn: ConnId) {
    with(|o| o.set(sess, key, origin, conn.get()))
}

/// The origin for a call of `sess` on `key` through `conn` (module docs).
pub fn get(sess: &str, key: &DocKey, conn: ConnId) -> Option<String> {
    let (now, idle) = (now_ms(), idle_ms());
    with(|o| o.get(sess, key, conn.get(), now, idle))
}

/// The origin `sess` keeps on `key`, for a read that opens no connection.
pub fn peek(sess: &str, key: &DocKey) -> Option<String> {
    let (now, idle) = (now_ms(), idle_ms());
    with(|o| o.peek(sess, key, now, idle))
}

/// Drop the origin `sess` keeps on `key`; whether there was one.
pub fn clear(sess: &str, key: &DocKey) -> bool {
    with(|o| o.clear(sess, key))
}

/// `sess` left `key` through `conn` (`k2 doc leave`).
pub fn left(sess: &str, key: &DocKey, conn: ConnId) {
    let now = now_ms();
    with(|o| o.left(sess, key, conn.get(), now))
}

/// The kit's session on `conn` ended without a leave (the kit's `Left` event
/// for an idle end, a kick or lost rights): every origin bound to it goes.
/// Called with the doc's session locked: it touches only this module's map.
pub fn kit_ended(key: &DocKey, conn: ConnId) {
    with(|o| o.kit_ended(key, conn.get()))
}

/// The words before `--` (a call's flags).
fn flags(argv: &[String]) -> &[String] {
    match argv.iter().position(|a| a == "--") {
        Some(n) => &argv[..n],
        None => argv,
    }
}

fn two_words(argv: &[String]) -> String {
    argv.iter().take(2).map(String::as_str).collect::<Vec<_>>().join(" ")
}

/// Whether the call's flags pick an area (`--window` or `--crossing`).
fn by_area(argv: &[String]) -> bool {
    flags(argv)
        .iter()
        .any(|a| a == "--window" || a == "--crossing" || a.starts_with("--window=") || a.starts_with("--crossing="))
}

/// Whether the call is one an origin is added to ([`TAKES_ORIGIN`], or a
/// delete by `--window` / `--crossing`).
pub fn takes_origin(argv: &[String]) -> bool {
    let two = two_words(argv);
    TAKES_ORIGIN.contains(&two.as_str()) || (two == "entity delete" && by_area(argv))
}

/// `argv` with `--origin <origin>` added when the call takes one and gives
/// none itself (before a `--`, else at the end); whether it was added.
pub fn apply(argv: &mut Vec<String>, origin: &str) -> bool {
    if !takes_origin(argv) || flags(argv).iter().any(|a| a == FLAG || a.starts_with("--origin=")) {
        return false;
    }
    let at = argv.iter().position(|a| a == "--").unwrap_or(argv.len());
    argv.splice(at..at, [FLAG.to_string(), origin.to_string()]);
    true
}

/// The note on stderr when an origin was added.
pub fn note(origin: &str, rel: &str) -> String {
    format!("note: {FLAG} {origin} added (your origin on {rel}; {CLI_NAME} doc origin clear {rel} drops it)")
}

/// `entity find --window|--crossing` while the session has an origin: refused
/// (400, exit 2). The find takes no `--origin`, so its area would be the
/// drawing's own while `entity delete --window` with the same numbers adds
/// the origin: the two would pick different entities. `None` for any other
/// call, or with no origin.
pub fn find_window_refusal(argv: &[String], origin: Option<&str>, rel: &str) -> Option<CliResponse> {
    let origin = origin?;
    (two_words(argv) == "entity find" && by_area(argv)).then(|| {
        routes::bad(format!(
            "entity find takes no --origin, and your origin {origin} on {rel} is set, so its --window or --crossing \
             would be the drawing's own coordinates while your edits add the origin. List what an area holds with \
             {CLI_NAME} doc entity delete --window x0,y0,x1,y1 --count N --dry-run {rel} (it adds your origin), or \
             give the area in drawing coordinates after {CLI_NAME} doc origin clear {rel}"
        ))
    })
}

/// `origin [set X,Y | clear]` through the tool route, for session `sess`
/// through connection `conn`: show (read), set or drop (edit) the session's
/// origin on this drawing. A tool answer (`stdout`, `exit`) with `origin`
/// (null when none); a bad form is `bad_request` (exit 2), and setting or
/// clearing without edit `doc_forbidden` (403, exit 3).
pub(crate) fn route(c: &Call, argv: &[String], sess: &str, conn: ConnId) -> Result<Value, CliResponse> {
    let (key, rel) = (c.target.key(), &c.target.rel);
    let usage = || {
        routes::bad(format!(
            "{CLI_NAME} doc origin [set X,Y | clear] {rel}: X,Y two numbers in the drawing's unit, added to each point of your geometry calls on it"
        ))
    };
    let words = argv.get(1..).unwrap_or_default();
    if !words.is_empty() && !c.rights.edit {
        return Err(routes::with_exit(
            super::caller::refusal(
                "403 Forbidden",
                "doc_forbidden",
                format!("setting or clearing an origin needs edit on {rel}: it changes your edits there"),
            ),
            k2_mpc_base::tools::exit::REFUSED,
        ));
    }
    let (origin, line) = match words {
        [] => match get(sess, &key, conn) {
            Some(o) => (Value::from(o.clone()), format!("origin {o} on {rel} (yours, added to each point of your geometry calls)")),
            None => (Value::Null, format!("no origin on {rel}: your points are the drawing's own")),
        },
        [word, xy] if word == "set" => match parse(xy) {
            Some(o) => {
                set(sess, &key, &o, conn);
                (
                    Value::from(o.clone()),
                    format!(
                        "origin {o} on {rel}: added to each point of your geometry calls until you leave, your session ends or the server restarts"
                    ),
                )
            }
            None => return Err(usage()),
        },
        [word] if word == "clear" => {
            let had = clear(sess, &key);
            (Value::Null, if had { format!("origin cleared on {rel}") } else { format!("no origin on {rel} to clear") })
        }
        _ => return Err(usage()),
    };
    Ok(json!({
        "exit": 0,
        "stdout": format!("{line}\n"),
        "stderr": "",
        "origin": origin,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    fn key(n: usize) -> DocKey {
        DocKey { space: format!("ws-origin-{n}"), path: "plan.dxf".into() }
    }

    /// Two finite numbers, as the pack reads a point; nothing else.
    #[test]
    fn an_origin_is_two_numbers() {
        assert_eq!(parse("100,50"), Some("100,50".into()));
        assert_eq!(parse(" -1.5,2e3 "), Some("-1.5,2e3".into()));
        for bad in ["", "100", "100,", ",5", "a,b", "1,2,3", "inf,0", "NaN,1", "1, 2", "1 ,2"] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    /// Added to the geometry verbs and a delete by selector, before `--`;
    /// never to a read, a delete by address or a call with its own.
    #[test]
    fn it_goes_on_geometry_calls_only_and_a_given_one_wins() {
        for verb in TAKES_ORIGIN {
            let mut v: Vec<String> = verb.split(' ').map(str::to_string).collect();
            v.extend(a(&["@h:30", "--by", "1,0"]));
            assert!(apply(&mut v, "100,50"), "{verb}");
            assert_eq!(&v[v.len() - 2..], &a(&["--origin", "100,50"])[..], "{verb}: {v:?}");
        }
        let mut sel = a(&["entity", "delete", "--window", "0,0,5,5", "--count", "3"]);
        assert!(apply(&mut sel, "1,2"));
        let mut sel = a(&["entity", "delete", "--crossing=0,0,5,5", "--count", "3"]);
        assert!(apply(&mut sel, "1,2"));
        let mut dashed = a(&["entity", "add", "text", "--at", "0,0", "--value", "x", "--", "-y"]);
        assert!(apply(&mut dashed, "1,2"));
        assert_eq!(dashed, a(&["entity", "add", "text", "--at", "0,0", "--value", "x", "--origin", "1,2", "--", "-y"]));
        for kept in [
            a(&["entity", "delete", "@h:30"]),
            a(&["entity", "delete", "@h:30", "--", "--window"]),
            a(&["entity", "find", "--window", "0,0,5,5"]),
            a(&["entity", "set", "@h:30", "--layer", "A"]),
            a(&["text", "set", "@h:30", "--rotate", "90"]),
            a(&["entity", "move", "@h:30", "--by", "1,0", "--origin", "0,0"]),
            a(&["block", "insert", "--block", "D", "--at", "0,0", "--origin=0,0"]),
        ] {
            let mut v = kept.clone();
            assert!(!apply(&mut v, "9,9"), "{kept:?}");
            assert_eq!(v, kept);
        }
    }

    /// A find by area is refused while an origin is set, and only then.
    #[test]
    fn a_find_by_area_is_refused_under_an_origin() {
        for f in [a(&["entity", "find", "--window", "0,0,5,5"]), a(&["entity", "find", "--crossing=0,0,5,5", "--layer", "A"])] {
            let r = find_window_refusal(&f, Some("10,20"), "plan.dxf").unwrap_or_else(|| panic!("{f:?} refused"));
            assert!(r.status.starts_with("400"), "{}", r.status);
            assert!(r.body.contains("origin clear") && r.body.contains("--dry-run"), "{}", r.body);
            assert!(find_window_refusal(&f, None, "plan.dxf").is_none(), "no origin: {f:?}");
        }
        for f in [a(&["entity", "find", "--layer", "A"]), a(&["entity", "find", "--", "--window"]), a(&["entity", "delete", "--window", "0,0,1,1"])] {
            assert!(find_window_refusal(&f, Some("10,20"), "plan.dxf").is_none(), "{f:?}");
        }
    }

    /// Kept per session and drawing; a session's leave ends its own and
    /// unbinds the others on that connection, which bind again on their next
    /// call within the idle time and go after it; the kit's end of a
    /// connection takes every origin bound to it; past the cap the one set
    /// longest ago goes (a store of its own: no other test's origin is pushed
    /// out).
    #[test]
    fn kept_per_session_and_drawing_and_ended_with_it() {
        let mut o = Origins::default();
        let (k, other) = (key(usize::MAX), key(usize::MAX - 1));
        let idle = 1_000;
        o.set("agent:ws session=a for=-", &k, "1,2", 7);
        o.set("agent:ws session=b for=-", &k, "3,4", 7);
        assert_eq!(o.get("agent:ws session=a for=-", &k, 7, 0, idle), Some("1,2".into()));
        assert_eq!(o.get("agent:ws session=b for=-", &k, 7, 0, idle), Some("3,4".into()), "each session its own");
        assert_eq!(o.get("agent:ws session=c for=-", &k, 7, 0, idle), None, "a third session has none");
        assert_eq!(o.get("agent:ws session=a for=person:ada", &k, 7, 0, idle), None, "acting for someone is another key");
        assert_eq!(o.peek("agent:ws session=a for=-", &other, 0, idle), None, "another drawing's");

        o.left("agent:ws session=a for=-", &k, 7, 100);
        assert_eq!(o.peek("agent:ws session=a for=-", &k, 100, idle), None, "a's leave ends a's");
        assert_eq!(o.peek("agent:ws session=b for=-", &k, 100, idle), Some("3,4".into()), "b's waits");
        assert_eq!(o.get("agent:ws session=b for=-", &k, 9, 500, idle), Some("3,4".into()), "bound again on b's next call");
        assert_eq!(o.get("agent:ws session=b for=-", &k, 9, 600, idle), Some("3,4".into()));
        o.left("agent:ws session=x for=-", &k, 9, 700);
        assert_eq!(o.get("agent:ws session=b for=-", &k, 11, 700 + idle + 1, idle), None, "unbound past the idle time: gone");
        assert_eq!(o.peek("agent:ws session=b for=-", &k, 700 + idle + 1, idle), None);

        o.set("person:sam via=cli", &k, "5,6", 12);
        assert_eq!(o.get("person:sam via=cli", &k, 13, 0, idle), None, "bound to a connection that ended: gone");
        o.set("person:sam via=cli", &k, "5,6", 12);
        o.set("person:ada via=cli", &other, "0,0", 12);
        o.kit_ended(&k, 12);
        assert_eq!(o.peek("person:sam via=cli", &k, 0, idle), None, "the kit's end of the connection");
        assert_eq!(o.peek("person:ada via=cli", &other, 0, idle), Some("0,0".into()), "another drawing's stays");
        assert!(o.clear("person:ada via=cli", &other));
        assert!(!o.clear("person:ada via=cli", &other));

        o.set("first", &k, "0,0", 1);
        o.set("second", &k, "0,1", 1);
        for n in 0..MAX_ORIGINS - 1 {
            o.set("cap", &key(n), "5,5", 1);
        }
        assert_eq!(o.by.len(), MAX_ORIGINS);
        assert_eq!(o.peek("first", &k, 0, idle), None, "the oldest went at the cap");
        assert_eq!(o.peek("second", &k, 0, idle), Some("0,1".into()), "the next one stays");
        o.set("second", &k, "0,2", 1);
        assert_eq!(o.by.len(), MAX_ORIGINS, "replacing one drops nothing");
    }
}

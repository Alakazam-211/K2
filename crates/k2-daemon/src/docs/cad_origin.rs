//! An origin per session on a drawing: `k2 doc origin set X,Y <f>` keeps a
//! point for the caller on that `.dxf`, and K2 adds `--origin X,Y` to each of
//! the caller's geometry calls on it (CAD v0.6.0: the pack adds the origin to
//! every point a call takes, never to a delta, a size or an angle).
//!
//! The pack keeps no origin: it belongs to the call, so the drawing's
//! `$UCSORG` is never written and every call record shows the origin it
//! used. Keeping one for a session is the host's: here, in the daemon, by the
//! caller's pid and the doc, until `k2 doc origin clear`, `k2 doc leave` or a
//! daemon restart. A call that gives `--origin` itself keeps its own.
//!
//! Which calls: `entity add`, `entity move`, `entity rotate`, `entity scale`
//! and `block insert`, and `entity delete` with a selector (`--window` or
//! `--crossing`); never a read, and never a delete by address.
//!
//! The words come through `/cli/docs/tool` (`argv` `["origin", ...]`), on a
//! `.dxf` K2 writes ([`super::cad_read_only::writer`]); on any other file
//! the tool route answers as before.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use k2_core::brand::CLI_NAME;
use k2_mpc_base::store::DocKey;

use super::routes::{self, Call};
use crate::cli_response::CliResponse;

/// The most origins kept at once (every caller and drawing); setting one
/// past it drops the one set longest ago.
pub const MAX_ORIGINS: usize = 4096;

/// The geometry verbs an origin is added to, by their first two words.
pub const TAKES_ORIGIN: &[&str] = &["entity add", "entity move", "entity rotate", "entity scale", "block insert"];

/// The flag the pack takes.
const FLAG: &str = "--origin";

/// The origins kept: by caller pid and doc, each with when it was set.
#[derive(Default)]
struct Origins {
    by: HashMap<(String, DocKey), (String, u64)>,
    seq: u64,
}

impl Origins {
    fn set(&mut self, pid: &str, key: &DocKey, origin: &str) {
        self.seq += 1;
        let k = (pid.to_string(), key.clone());
        if !self.by.contains_key(&k) && self.by.len() >= MAX_ORIGINS {
            if let Some(oldest) = self.by.iter().min_by_key(|(_, (_, s))| *s).map(|(k, _)| k.clone()) {
                self.by.remove(&oldest);
            }
        }
        self.by.insert(k, (origin.to_string(), self.seq));
    }

    fn get(&self, pid: &str, key: &DocKey) -> Option<String> {
        self.by.get(&(pid.to_string(), key.clone())).map(|(v, _)| v.clone())
    }

    fn clear(&mut self, pid: &str, key: &DocKey) -> bool {
        self.by.remove(&(pid.to_string(), key.clone())).is_some()
    }
}

fn origins() -> &'static Mutex<Origins> {
    static O: std::sync::OnceLock<Mutex<Origins>> = std::sync::OnceLock::new();
    O.get_or_init(Default::default)
}

/// `X,Y`: two finite numbers, as the pack reads a point; `None` otherwise.
pub fn parse(text: &str) -> Option<String> {
    let t = text.trim();
    let (x, y) = t.split_once(',')?;
    let ok = |n: &str| !n.is_empty() && n.trim() == n && n.parse::<f64>().is_ok_and(f64::is_finite);
    (t.len() <= 64 && ok(x) && ok(y)).then(|| t.to_string())
}

/// Keep `origin` for `pid` on `key` (an earlier one is replaced).
pub fn set(pid: &str, key: &DocKey, origin: &str) {
    origins().lock().unwrap_or_else(|p| p.into_inner()).set(pid, key, origin)
}

/// The origin `pid` keeps on `key`.
pub fn get(pid: &str, key: &DocKey) -> Option<String> {
    origins().lock().unwrap_or_else(|p| p.into_inner()).get(pid, key)
}

/// Drop the origin `pid` keeps on `key`; whether there was one.
pub fn clear(pid: &str, key: &DocKey) -> bool {
    origins().lock().unwrap_or_else(|p| p.into_inner()).clear(pid, key)
}

/// The words before `--` (a call's flags).
fn flags(argv: &[String]) -> &[String] {
    match argv.iter().position(|a| a == "--") {
        Some(n) => &argv[..n],
        None => argv,
    }
}

/// Whether the call is one an origin is added to ([`TAKES_ORIGIN`], or a
/// delete by `--window` / `--crossing`).
pub fn takes_origin(argv: &[String]) -> bool {
    let two = argv.iter().take(2).map(String::as_str).collect::<Vec<_>>().join(" ");
    if TAKES_ORIGIN.contains(&two.as_str()) {
        return true;
    }
    two == "entity delete"
        && flags(argv).iter().any(|a| {
            a == "--window" || a == "--crossing" || a.starts_with("--window=") || a.starts_with("--crossing=")
        })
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

/// `origin [set X,Y | clear]` through the tool route: show, set or drop the
/// caller's origin on this drawing. A tool answer (`stdout`, `exit`) with
/// `origin` (null when none); a bad form is `bad_request` (exit 2).
pub(crate) fn route(c: &Call, argv: &[String]) -> Result<Value, CliResponse> {
    let (pid, key, rel) = (c.caller.pid(), c.target.key(), &c.target.rel);
    let usage = || {
        routes::bad(format!(
            "{CLI_NAME} doc origin [set X,Y | clear] {rel}: X,Y two numbers in the drawing's unit, added to each point of your geometry calls on it"
        ))
    };
    let (origin, line) = match argv.get(1..).unwrap_or_default() {
        [] => match get(&pid, &key) {
            Some(o) => (Value::from(o.clone()), format!("origin {o} on {rel} (yours, added to each point of your geometry calls)")),
            None => (Value::Null, format!("no origin on {rel}: your points are the drawing's own")),
        },
        [word, xy] if word == "set" => match parse(xy) {
            Some(o) => {
                set(&pid, &key, &o);
                (Value::from(o.clone()), format!("origin {o} on {rel}: added to each point of your geometry calls until you clear it or leave"))
            }
            None => return Err(usage()),
        },
        [word] if word == "clear" => {
            let had = clear(&pid, &key);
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

    /// Kept per caller and drawing; cleared by clear; past the cap the one
    /// set longest ago goes (a store of its own, so no other test's origin
    /// is pushed out).
    #[test]
    fn kept_per_caller_and_drawing_up_to_the_cap() {
        let mut o = Origins::default();
        let (k, other) = (key(usize::MAX), key(usize::MAX - 1));
        o.set("person:sam", &k, "1,2");
        assert_eq!(o.get("person:sam", &k), Some("1,2".into()));
        assert_eq!(o.get("agent:ws", &k), None, "another caller's");
        assert_eq!(o.get("person:sam", &other), None, "another drawing's");
        o.set("person:sam", &k, "3,4");
        assert_eq!(o.get("person:sam", &k), Some("3,4".into()), "replaced");
        assert!(o.clear("person:sam", &k));
        assert!(!o.clear("person:sam", &k));
        assert_eq!(o.get("person:sam", &k), None);
        o.set("person:first", &k, "0,0");
        o.set("person:second", &k, "0,1");
        for n in 0..MAX_ORIGINS - 1 {
            o.set("person:cap", &key(n), "5,5");
        }
        assert_eq!(o.by.len(), MAX_ORIGINS);
        assert_eq!(o.get("person:first", &k), None, "the oldest went at the cap");
        assert_eq!(o.get("person:second", &k), Some("0,1".into()), "the next one stays");
        o.set("person:second", &k, "0,2");
        assert_eq!(o.by.len(), MAX_ORIGINS, "replacing one drops nothing");
        assert_eq!(o.get("person:cap", &key(0)), Some("5,5".into()));
    }
}

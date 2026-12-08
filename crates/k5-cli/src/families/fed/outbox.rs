//! `k5 fed outbox dead` and `k5 fed outbox drop <id>` (0.47.1): their
//! readers, as the shell's Python prints them (`cli/src/federation.sh`:
//! `_FED_OUTBOX_DEAD_PY` and `_fed_outbox_drop`). Both Pythons check every
//! shape before they use it, so neither ever raises: anything not in shape
//! is skipped, or one line and its exit.

use super::super::{get, Shown};
use crate::exit::Exit;
use crate::out::json::{self, Value};
use crate::out::py;
use k2_client::cli_name;

/// `json.load(sys.stdin)`, or the reader's "unexpected response" line.
fn load(raw: &[u8], verb: &str) -> Result<Value, Shown> {
    std::str::from_utf8(raw).ok().and_then(|t| json::parse(t).ok()).ok_or_else(|| {
        Shown::err(
            format!("{} fed outbox {verb}: unexpected response (is \"Connect agents across servers\" on?)\n", cli_name!()),
            Exit::Error,
        )
    })
}

/// `x or alt`, as the text `%s` prints.
fn or_text(v: Option<&Value>, alt: &str) -> String {
    match v {
        Some(x) if py::truthy(x) => py::str_of(x),
        _ => alt.to_string(),
    }
}

/// `x.get(k)` on a dict.
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(pairs) => get(pairs, key),
        _ => None,
    }
}

/// `outbox dead`'s reader: every dead letter, peer by peer, as the daemon
/// lists them (newest first).
pub fn dead_reader(raw: &[u8]) -> Shown {
    let cli = cli_name!();
    let d = match load(raw, "dead") {
        Ok(d) => d,
        Err(shown) => return shown,
    };
    let Value::Object(pairs) = &d else {
        return Shown::err(format!("{cli} fed outbox dead: unexpected response\n"), Exit::Error);
    };
    if let Some(err) = get(pairs, "error") {
        return Shown::err(format!("{cli} fed outbox dead: {}\n", py::str_of(err)), Exit::Error);
    }
    let mut out = String::new();
    let mut n = 0usize;
    let peers = match get(pairs, "peers") {
        Some(Value::Array(items)) => items.as_slice(),
        _ => &[],
    };
    for p in peers {
        if !matches!(p, Value::Object(_)) {
            continue;
        }
        let who = match (field(p, "label"), field(p, "subdomain")) {
            (Some(l), _) if py::truthy(l) => py::str_of(l),
            (_, Some(s)) if py::truthy(s) => py::str_of(s),
            _ => or_text(field(p, "fingerprint"), "").chars().take(12).collect(),
        };
        let letters = match field(p, "dead_letters") {
            Some(Value::Array(items)) => items.as_slice(),
            _ => &[],
        };
        for dl in letters {
            if !matches!(dl, Value::Object(_)) {
                continue;
            }
            n += 1;
            out.push_str(&format!(
                "{}  {who}  to {}  {}\n    {}\n",
                or_text(field(dl, "dead_at"), "?"),
                or_text(field(dl, "to"), "?"),
                or_text(field(dl, "msg_uuid"), "?"),
                or_text(field(dl, "reason"), ""),
            ));
        }
    }
    if n == 0 {
        out.push_str("no dead-lettered cross-server messages\n");
    }
    Shown::out(out)
}

/// `outbox drop`'s reader: the dropped line (exit 0), or the refusal's
/// hint on stderr: exit 3 for `owner_only`, 2 for `bad_id` and
/// `id_required`, else 1.
pub fn drop_reader(raw: &[u8]) -> Shown {
    let cli = cli_name!();
    let d = match load(raw, "drop") {
        Ok(d) => d,
        Err(shown) => return shown,
    };
    let Value::Object(pairs) = &d else {
        return Shown::err(format!("{cli} fed outbox drop: unexpected response\n"), Exit::Error);
    };
    if get(pairs, "ok") == Some(&Value::Bool(true)) {
        return Shown::out(format!(
            "dropped {} (to {}): {}\n",
            or_text(get(pairs, "dropped"), "?"),
            or_text(get(pairs, "to"), "?"),
            or_text(get(pairs, "hint"), ""),
        ));
    }
    let e = get(pairs, "error");
    let (code, hint) = match e {
        Some(Value::Object(ep)) => (get(ep, "code"), get(ep, "hint")),
        other => (None, other),
    };
    let exit = match code.and_then(|c| match c {
        Value::Str(t) => Some(py::str_of(&Value::Str(t.clone()))),
        _ => None,
    }) {
        Some(c) if c == "owner_only" => Exit::Refused,
        Some(c) if c == "bad_id" || c == "id_required" => Exit::Usage,
        _ => Exit::Error,
    };
    Shown::err(format!("{cli} fed outbox drop: {}\n", or_text(hint, "refused")), exit)
}

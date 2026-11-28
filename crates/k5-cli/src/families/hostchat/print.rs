//! `_hostchat_print <verb>` (`cli/src/hostchat-voice.sh`): the summary
//! lines of an answer, as its Python prints them, or where it raised.
//! `--json` never comes here: the caller prints the answer as it came.

use super::super::voice::sew;
use crate::families::{get, ljust, py_iter, raised, Raise, Shown};
use crate::out::json::{self, Text, Value};
use crate::out::py;
use crate::out::pylib::ops;
use k2_client::brand::{CLI_NAME, PRODUCT_NAME};

/// The line of `json.load(sys.stdin)` in the Python.
pub const LOAD: u32 = 3;

pub(super) type R<T> = Result<T, Raise>;

/// What the Python printed so far.
#[derive(Default)]
pub(super) struct Py {
    pub out: String,
    pub err: String,
}

impl Py {
    pub fn print(&mut self, t: &str) {
        self.out.push_str(t);
        self.out.push('\n');
    }

    pub fn eprint(&mut self, t: &str) {
        self.err.push_str(t);
        self.err.push('\n');
    }

    /// `line(k, x)`: `"%-16s %s" % (k + ":", x)`, unless `x` is `None`,
    /// `""` or `[]`.
    pub fn line(&mut self, k: &str, x: &Value) {
        let skip = match x {
            Value::Null => true,
            Value::Str(t) => t.code_points().is_empty(),
            Value::Array(a) => a.is_empty(),
            _ => false,
        };
        if !skip {
            self.print(&format!("{} {}", ljust(&format!("{k}:"), 16), sv(x)));
        }
    }

    pub fn line_s(&mut self, k: &str, x: &str) {
        self.line(k, &st(x));
    }
}

pub(super) fn st(t: &str) -> Value {
    Value::Str(Text::from(t))
}

pub(super) fn sv(v: &Value) -> String {
    py::str_of(v)
}

pub(super) fn t(v: &Value) -> bool {
    py::truthy(v)
}

pub(super) fn is(v: &Value, text: &str) -> bool {
    matches!(v, Value::Str(s) if s.as_str() == Some(text))
}

pub(super) fn dict() -> Value {
    Value::Object(Vec::new())
}

/// `v.get(k)`, or the `AttributeError` at `line`.
pub(super) fn g(v: &Value, k: &str, line: u32) -> R<Value> {
    gd(v, k, Value::Null, line)
}

/// `v.get(k, d)`.
pub(super) fn gd(v: &Value, k: &str, d: Value, line: u32) -> R<Value> {
    match v {
        Value::Object(pairs) => Ok(get(pairs, k).cloned().unwrap_or(d)),
        other => Err(Raise::no_attribute(line, other, "get")),
    }
}

/// `v[k]`.
pub(super) fn ix(v: &Value, k: &str, line: u32) -> R<Value> {
    ops::index(v, k, line).cloned()
}

/// `a or b`.
pub(super) fn or(a: Value, b: Value) -> Value {
    if t(&a) {
        a
    } else {
        b
    }
}

/// `(v.get(k) or {})`, or the raise.
pub(super) fn sub(v: &Value, k: &str, line: u32) -> R<Value> {
    Ok(or(g(v, k, line)?, dict()))
}

/// `a + b` for two values Python must find strings.
pub(super) fn plus(a: &Value, b: &Value, line: u32) -> R<String> {
    match (a, b) {
        (Value::Str(_), Value::Str(_)) => Ok(format!("{}{}", sv(a), sv(b))),
        (Value::Str(_), other) => Err(Raise::at(
            line,
            format!(
                "TypeError: can only concatenate str (not \"{}\") to str",
                py::type_name(other)
            ),
        )),
        (Value::Array(_), other) => Err(Raise::at(
            line,
            format!(
                "TypeError: can only concatenate list (not \"{}\") to list",
                py::type_name(other)
            ),
        )),
        (x, y) => Err(Raise::at(
            line,
            format!(
                "TypeError: unsupported operand type(s) for +: '{}' and '{}'",
                py::type_name(x),
                py::type_name(y)
            ),
        )),
    }
}

/// `"<head>" + v`.
pub(super) fn cat(head: &str, v: &Value, line: u32) -> R<String> {
    plus(&st(head), v, line)
}

/// `v + "<tail>"`.
pub(super) fn cat_r(v: &Value, tail: &str, line: u32) -> R<String> {
    plus(v, &st(tail), line)
}

/// `sorted(v)`: the keys of a dict, by code point; anything else raises
/// (no caller's value is ever a list of strings here).
fn sorted_keys(v: &Value, line: u32) -> R<Vec<String>> {
    match v {
        Value::Object(pairs) => {
            let mut keys: Vec<(Vec<u32>, String)> = pairs
                .iter()
                .map(|(k, _)| (k.code_points(), sv(&Value::Str(k.clone()))))
                .collect();
            keys.sort();
            keys.dedup();
            Ok(keys.into_iter().map(|(_, k)| k).collect())
        }
        other => Err(Raise::at(
            line,
            format!(
                "TypeError: '{}' object is not subscriptable",
                py::type_name(other)
            ),
        )),
    }
}

/// `for x in (v or [])`.
fn each(v: Value, line: u32) -> R<Vec<Value>> {
    if t(&v) {
        py_iter(&v, line)
    } else {
        Ok(Vec::new())
    }
}

/// `_hostchat_print <verb>` on the answer's text.
pub fn print(raw: &str, verb: &str) -> Shown {
    let mut p = Py::default();
    match print_into(&mut p, raw, verb) {
        Ok(()) => Shown {
            stdout: p.out,
            stderr: p.err,
            exit: crate::exit::Exit::Ok,
        },
        Err(e) => raised(p.out, p.err, &e),
    }
}

/// `json.load(sys.stdin)` at `line`.
pub(super) fn load(raw: &str, line: u32) -> R<Value> {
    json::parse(raw).map_err(|_| {
        Raise::at(
            line,
            "json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0)",
        )
    })
}

fn print_into(p: &mut Py, raw: &str, verb: &str) -> R<()> {
    let v = load(raw, LOAD)?;
    match verb {
        "status" => status(p, &v),
        "recording-status" => recording_status(p, &v),
        "recording-install" | "recording-enable" | "recording-disable" | "recording-uninstall" => {
            recording_change(p, &v, verb)
        }
        "preflight" | "media-preflight" | "recording-preflight" => {
            p.print(if t(&g(&v, "ready", 122)?) {
                "ready"
            } else {
                "NOT ready"
            });
            for c in each(g(&v, "checks", 123)?, 123)? {
                let hint = g(&c, "hint", 124)?;
                let tail = if t(&hint) {
                    format!("{})", cat("  (", &ix(&c, "hint", 124)?, 124)?)
                } else {
                    String::new()
                };
                p.print(&format!(
                    "  {} {} {}{}",
                    ljust(&sv(&g(&c, "status", 124)?), 5),
                    ljust(&sv(&g(&c, "id", 124)?), 14),
                    sv(&g(&c, "detail", 124)?),
                    tail
                ));
            }
            Ok(())
        }
        "users-list" => {
            let rows = or(g(&v, "users", 135)?, Value::Array(Vec::new()));
            if !t(&rows) {
                p.print("(no users)");
            }
            for u in py_iter(&rows, 138)? {
                let name = or(g(&u, "username", 139)?, g(&u, "externalId", 139)?);
                let deact = if t(&g(&u, "deactivated", 140)?) {
                    "  (deactivated)"
                } else {
                    ""
                };
                p.print(&format!(
                    "{} {} {} {}{}",
                    ljust(&sv(&name), 24),
                    ljust(&sv(&g(&u, "installRole", 139)?), 8),
                    ljust(&sv(&g(&u, "kind", 139)?), 6),
                    sv(&or(g(&u, "displayName", 140)?, st(""))),
                    deact
                ));
            }
            Ok(())
        }
        v_ if v_.starts_with("users-") => {
            p.line("user", &g(&v, "username", 126)?);
            p.line("role", &g(&v, "installRole", 127)?);
            let sr = g(&v, "sessionsRevoked", 128)?;
            if !matches!(sr, Value::Null) {
                p.line("sessions ended", &sr);
            }
            let sl = sub(&v, "setupLink", 130)?;
            if t(&g(&sl, "url", 131)?) {
                p.print(&format!(
                    "Setup link (one use, until {}; share it privately):",
                    sv(&g(&sl, "expiresAt", 132)?)
                ));
                p.print(&sv(&ix(&sl, "url", 133)?));
            }
            Ok(())
        }
        "app-spaces" => app_spaces(p, &v),
        "app-space-governance" => {
            let gov = g(&v, "governance", 162)?;
            p.print(&format!(
                "Space {}: governed by {} ({})",
                sv(&g(&v, "spaceId", 162)?),
                sv(&gov),
                if t(&g(&v, "changed", 162)?) {
                    "changed"
                } else {
                    "no change"
                }
            ));
            if t(&g(&v, "hint", 163)?) {
                p.print(&sv(&ix(&v, "hint", 164)?));
            }
            Ok(())
        }
        "rollback" => rollback(p, &v),
        "ship" => {
            let sh = sub(&v, "ship", 187)?;
            let bb = g(&sh, "boxBackup", 188)?;
            if !matches!(bb, Value::Null) {
                p.line("off-box copy", &g(&bb, "line", 190)?);
                p.line("covered by", &g(&bb, "coveredBy", 191)?);
                p.line("timer", &g(&bb, "timer", 192)?);
            } else if is(&g(&sh, "kind", 194)?, "dir") {
                p.line("off-box copy", &g(&sh, "path", 194)?);
            } else {
                p.line_s("off-box copy", "none (backups stay on this box)");
            }
            let mi = sub(&v, "mirror", 195)?;
            let path = g(&mi, "path", 196)?;
            let tail = if t(&path) {
                cat(" ", &ix(&mi, "path", 196)?, 196)?
            } else {
                String::new()
            };
            p.line_s(
                "key mirror",
                &format!("{}{}", sv(&g(&mi, "state", 196)?), tail),
            );
            if t(&g(&mi, "error", 197)?) {
                p.line_s(
                    "key mirror",
                    &format!("waiting: {}", sv(&g(&mi, "error", 198)?)),
                );
            }
            p.line("note", &g(&v, "note", 199)?);
            Ok(())
        }
        "adopt" => {
            p.line("Chat / Voice Hosting", &g(&v, "state", 201)?);
            let iv = sub(&v, "installedVersion", 202)?;
            let (from, to) = (g(&iv, "from", 203)?, g(&iv, "to", 203)?);
            if ops::py_eq(&from, &to) {
                p.line("version", &to);
            } else {
                p.line_s(
                    "version",
                    &format!("{} (record said {})", sv(&to), sv(&from)),
                );
            }
            p.line("cleared error", &g(&v, "clearedError", 204)?);
            for a in each(g(&v, "alarms", 205)?, 205)? {
                p.line("alarm", &a);
            }
            Ok(())
        }
        "recovery-key" => {
            let k = or(or(g(&v, "recoveryKey", 208)?, g(&v, "key", 208)?), st(""));
            p.print(&sv(&k));
            if t(&g(&v, "warning", 209)?) {
                p.eprint(&sv(&ix(&v, "warning", 210)?));
            }
            Ok(())
        }
        _ => {
            let Value::Object(pairs) = &v else {
                return Err(Raise::no_attribute(212, &v, "items"));
            };
            let mut keep: Vec<(Text, Value)> = Vec::new();
            for (k, x) in pairs {
                if k.as_str() == Some("ok") {
                    continue;
                }
                match keep.iter_mut().find(|(k2, _)| k2 == k) {
                    Some(slot) => slot.1 = x.clone(),
                    None => keep.push((k.clone(), x.clone())),
                }
            }
            for (k, x) in keep {
                let x = match x {
                    Value::Object(_) | Value::Array(_) => st(&sew::dumps_default(&x)),
                    x => x,
                };
                p.line(&sv(&Value::Str(k)), &x);
            }
            Ok(())
        }
    }
}

fn status(p: &mut Py, v: &Value) -> R<()> {
    let released = g(v, "released", 9)?;
    if matches!(released, Value::Bool(false)) && is(&g(v, "state", 9)?, "not-installed") {
        let n = or(
            g(v, "notice", 10)?,
            st(&format!("not available in this {PRODUCT_NAME} release yet")),
        );
        p.print(&cat("Chat / Voice Hosting: ", &n, 10)?);
        return Ok(());
    }
    if !t(&gd(v, "supported", Value::Bool(true), 11)?) {
        p.print("Chat / Voice Hosting: not supported here (Linux boxes only)");
        return Ok(());
    }
    p.line("Chat / Voice Hosting", &g(v, "state", 13)?);
    if matches!(released, Value::Bool(false)) {
        p.line("notice", &g(v, "notice", 15)?);
    }
    p.line("identity", &g(v, "identityProvider", 16)?);
    let iv = g(v, "installedVersion", 17)?;
    if t(&iv) {
        p.line("version", &iv);
    } else {
        p.line_s(
            "version",
            &format!("pin {}", sv(&g(v, "pinnedVersion", 17)?)),
        );
    }
    p.line("install id", &g(v, "installId", 18)?);
    p.line("public URL", &g(v, "publicUrl", 19)?);
    p.line("app URL", &g(v, "appUrl", 20)?);
    let owner = g(v, "owner", 21)?;
    if !matches!(owner, Value::Null) && !is(&owner, "none") {
        p.line("owner in Sew", &g(v, "owner", 22)?);
    }
    let sh = sub(&sub(v, "backup", 23)?, "ship", 23)?;
    // The box backup (K2 backups, restic) carrying the folder: an
    // external ship, its own line.
    let ex = sub(&sh, "external", 24)?;
    if t(&g(&ex, "line", 25)?) {
        p.line("off-box copy", &g(&ex, "line", 26)?);
    } else if is(&g(&sh, "kind", 27)?, "box-backup") {
        let line = or(
            g(&sub(&sh, "boxBackup", 28)?, "line", 28)?,
            st("the box backup (k2-backup)"),
        );
        p.line("off-box copy", &line);
    } else if t(&g(&sh, "kind", 29)?) {
        if is(&g(&sh, "kind", 30)?, "dir") {
            p.line("off-box copy", &g(&sh, "path", 30)?);
        } else {
            p.line_s("off-box copy", "none (backups stay on this box)");
        }
        p.line("last copied", &g(&sh, "lastShippedId", 31)?);
        p.line("copy error", &g(&sh, "lastError", 32)?);
    }
    let mi = sub(v, "mirror", 33)?;
    if t(&g(&mi, "kind", 34)?) {
        if is(&g(&mi, "kind", 35)?, "dir") {
            let tail = if t(&g(&mi, "tied", 35)?) {
                " (follows the off-box folder)"
            } else {
                ""
            };
            let path = g(&mi, "path", 35)?;
            p.line_s("key mirror", &cat_r(&path, tail, 35)?);
        } else {
            p.line_s("key mirror", "none");
        }
    }
    let tie = sub(&mi, "tie", 36)?;
    if is(&g(&tie, "state", 37)?, "pending") {
        let why = or(
            g(&tie, "error", 38)?,
            st(&format!("{PRODUCT_NAME} retries on its own")),
        );
        p.line_s("key mirror", &format!("waiting: {}", sv(&why)));
    }
    if t(&g(v, "recoveryKeyInVault", 39)?) {
        let lk = or(g(v, "recoveryKeyVaultName", 40)?, st("sew-launch-key"));
        p.line_s(
            "launch key",
            &format!(
                "in the {PRODUCT_NAME} vault as {} (the owner only); to see it: {CLI_NAME} vault reveal {} --scope engine:sew",
                sv(&lk),
                sv(&lk)
            ),
        );
    }
    let mo = sub(v, "moveOffK2", 42)?;
    if t(&g(&mo, "line", 43)?) {
        p.line(&format!("move off {PRODUCT_NAME}"), &g(&mo, "line", 44)?);
    }
    let au = sub(v, "autoSetup", 45)?;
    if t(&g(&au, "line", 46)?) {
        p.line("set up", &g(&au, "line", 47)?);
    }
    let mt = sub(v, "meet", 48)?;
    if t(&g(&mt, "app", 49)?) {
        p.line_s(
            "meet",
            &format!(
                "{} \u{2192} App {}",
                sv(&g(&mt, "url", 50)?),
                sv(&g(&mt, "app", 50)?)
            ),
        );
    }
    if t(&g(v, "upgradeAvailable", 51)?) {
        p.line_s(
            "upgrade",
            &format!("available: {CLI_NAME} hostchat upgrade"),
        );
    }
    let alarms = or(g(v, "alarms", 53)?, Value::Array(Vec::new()));
    p.line_s("alarms", &ops::join(&alarms, ", ", 53)?);
    let pgs = sub(v, "sewDbPostgres", 54)?;
    if t(&g(&pgs, "stale", 55)?) {
        let iv = g(&pgs, "installedVersion", 57)?;
        let ver = if t(&iv) {
            cat(" ", &ix(&pgs, "installedVersion", 57)?, 57)?
        } else {
            String::new()
        };
        p.line_s(
            "sew-db",
            &format!(
                "runs an older Postgres than the installed {}{}. {}",
                sv(&g(&pgs, "package", 57)?),
                ver,
                sv(&g(&pgs, "fix", 57)?)
            ),
        );
    }
    for w in each(g(v, "warnings", 58)?, 58)? {
        let m = or(g(&w, "message", 59)?, g(&w, "code", 59)?);
        p.line("warning", &m);
    }
    p.line("last error", &g(v, "lastError", 60)?);
    let rc = sub(v, "recording", 61)?;
    if t(&g(&rc, "installed", 62)?) {
        let on = if t(&g(&rc, "enabled", 63)?) {
            "on"
        } else {
            "off, recorder kept"
        };
        let ver = or(g(&rc, "version", 63)?, st("?"));
        p.line_s("recording", &format!("{on} (recorder {})", sv(&ver)));
    }
    model_step(p, &rc, 64)?;
    let vo = sub(v, "voice", 67)?;
    if t(&vo) {
        p.line("voice", &g(&vo, "state", 69)?);
        p.line("voice URL", &g(&vo, "publicUrl", 70)?);
        let turn = g(&vo, "turnHost", 71)?;
        if t(&turn) {
            p.line_s(
                "TURN",
                &format!("{}:5349 (node {})", sv(&turn), sv(&g(&vo, "nodeIp", 71)?)),
            );
        }
        let c = sub(&vo, "cert", 72)?;
        let dl = g(&c, "daysLeft", 73)?;
        if !matches!(dl, Value::Null) {
            p.line_s("TURN cert", &format!("{} days left", sv(&dl)));
        }
        let tls = sub(&vo, "turnTls", 75)?;
        p.line("TURN-TLS check", &g(&tls, "served", 76)?);
        let pr = sub(&vo, "progress", 77)?;
        let res = g(&pr, "result", 78)?;
        if is(&res, "running") || is(&res, "error") {
            p.line_s(
                "voice step",
                &format!("{} ({})", sv(&g(&pr, "step", 79)?), sv(&res)),
            );
        }
        p.line("voice error", &g(&vo, "lastError", 80)?);
        let ex = sub(&vo, "exposure", 81)?;
        if t(&g(&ex, "note", 82)?) {
            p.line("exposure", &g(&ex, "note", 83)?);
        }
    }
    Ok(())
}

fn recording_status(p: &mut Py, v: &Value) -> R<()> {
    let state = if t(&g(v, "installed", 85)?) {
        if t(&g(v, "enabled", 85)?) {
            "on"
        } else {
            "off"
        }
    } else {
        "not installed"
    };
    p.line_s("recording", state);
    let ver = sub(v, "version", 86)?;
    p.line("recorder", &g(&ver, "recorder", 87)?);
    p.line("transcriber", &g(&ver, "transcriber", 88)?);
    p.line("model", &g(v, "model", 89)?);
    model_step(p, v, 90)?;
    let pol = sub(v, "policies", 93)?;
    let mut parts = Vec::new();
    for k in sorted_keys(&pol, 94)? {
        let x = ix(&pol, &k, 94)?;
        parts.push(format!("{k}={}", sew::dumps_default(&x)));
    }
    p.line_s("policies", &parts.join(", "));
    let fl = sub(v, "flags", 95)?;
    let mut on = Vec::new();
    for k in sorted_keys(&fl, 96)? {
        if t(&ix(&fl, &k, 96)?) {
            on.push(k);
        }
    }
    let on = on.join(", ");
    p.line_s(
        "Sew flags",
        if on.is_empty() {
            "none of the Sew 0.9.0 recording flags"
        } else {
            &on
        },
    );
    let pr = sub(v, "progress", 97)?;
    let res = g(&pr, "result", 98)?;
    if is(&res, "running") || is(&res, "error") {
        p.line_s(
            "step",
            &format!("{} ({})", sv(&g(&pr, "step", 99)?), sv(&res)),
        );
    }
    p.line("last error", &g(v, "lastError", 100)?);
    let r = sub(v, "ready", 101)?;
    if matches!(g(&r, "ok", 102)?, Value::Bool(false)) {
        p.line_s(
            "not ready",
            &format!("{}: {}", sv(&g(&r, "code", 103)?), sv(&g(&r, "hint", 103)?)),
        );
    }
    Ok(())
}

/// `ms = x.get("modelStep") or {}` at `at`, and the "speech model" line
/// on the two lines after it when the step has a state.
fn model_step(p: &mut Py, x: &Value, at: u32) -> R<()> {
    let ms = sub(x, "modelStep", at)?;
    if t(&g(&ms, "state", at + 1)?) {
        let how = if is(&ix(&ms, "state", at + 2)?, "pending") {
            "update pending, retried"
        } else {
            "update failed, not retried"
        };
        let why = g(&ms, "reason", at + 2)?;
        p.line_s("speech model", &format!("{how}: {}", sv(&why)));
    }
    Ok(())
}

fn recording_change(p: &mut Py, v: &Value, verb: &str) -> R<()> {
    let installing = |line| -> R<bool> { Ok(is(&g(v, "state", line)?, "installing")) };
    let busy = format!("installing ({CLI_NAME} hostchat recording status)");
    match verb {
        "recording-install" => {
            p.line_s(
                "recorder",
                if installing(106)? { &busy } else { "installed" },
            );
            let on = if t(&g(v, "enabled", 107)?) {
                "on"
            } else {
                "off"
            };
            p.line_s("recording", on);
            p.line("version", &g(v, "version", 108)?);
            p.line("model", &g(v, "model", 109)?);
            p.line("next", &g(v, "next", 110)?);
        }
        "recording-enable" => {
            p.line_s("recording", if installing(112)? { &busy } else { "on" });
            p.line("version", &g(v, "version", 113)?);
            p.line("model", &g(v, "model", 114)?);
            p.line("next", &g(v, "next", 115)?);
        }
        _ => {
            let gone = if t(&g(v, "installed", 117)?) {
                "off"
            } else {
                "removed"
            };
            p.line_s("recording", gone);
            p.line("kept", &g(v, "kept", 118)?);
            for w in each(g(v, "warnings", 119)?, 119)? {
                p.line("warning", &w);
            }
        }
    }
    Ok(())
}

fn app_spaces(p: &mut Py, v: &Value) -> R<()> {
    let rows = or(g(v, "spaces", 142)?, Value::Array(Vec::new()));
    if !t(&rows) {
        p.print("(no App Spaces bound)");
    }
    for r in py_iter(&rows, 145)? {
        let m = sub(&r, "members", 146)?;
        let mut gov = String::new();
        if t(&g(&r, "governance", 148)?) {
            let conf = g(&r, "governanceConfirmed", 149)?;
            let want = ix(&r, "governance", 150)?;
            gov = format!(
                "; governed by: {}{}",
                sv(&want),
                if ops::py_eq(&conf, &want) {
                    ""
                } else {
                    " (sending to Sew)"
                }
            );
        }
        let n = |k: &str| gd(&m, k, Value::Int("0".into()), 151);
        p.print(&format!(
            "{} {} added {}, held {}, pending {}{}",
            ljust(&sv(&g(&r, "appId", 151)?), 24),
            ljust(&sv(&g(&r, "spaceId", 151)?), 28),
            sv(&n("added")?),
            sv(&n("held")?),
            sv(&n("pending")?),
            gov
        ));
    }
    let gone = or(g(v, "unbound", 152)?, Value::Array(Vec::new()));
    if t(&gone) {
        p.print("Unbound Spaces (an App removed, or app-space unbind; Sew keeps each one read-only for its old App; history and export still work;");
        p.print("  to reuse one for another App, the Sew install owner releases it in Sew first):");
    }
    for r in py_iter(&gone, 156)? {
        let state = if t(&g(&r, "doneAt", 157)?) {
            "read-only in Sew"
        } else {
            "waiting: sent once Sew can unbind (Sew 0.5.0+)"
        };
        p.print(&format!(
            "  {} {} {}",
            ljust(&sv(&g(&r, "appId", 158)?), 24),
            ljust(&sv(&g(&r, "spaceId", 158)?), 28),
            state
        ));
    }
    if t(&g(v, "note", 159)?) {
        p.eprint(&sv(&ix(v, "note", 160)?));
    }
    Ok(())
}

fn rollback(p: &mut Py, v: &Value) -> R<()> {
    p.line("Chat / Voice Hosting", &g(v, "state", 166)?);
    p.line("version", &g(v, "version", 167)?);
    let m = sub(v, "media", 168)?;
    let state = g(&m, "state", 169)?;
    if t(&state) {
        let (from, to) = (g(&m, "from", 171)?, g(&m, "to", 171)?);
        let tail = if t(&from) && t(&to) {
            format!(" ({} -> {})", sv(&from), sv(&to))
        } else {
            String::new()
        };
        p.line_s("voice engine", &cat_r(&state, &tail, 171)?);
    } else if t(&g(&m, "result", 172)?) {
        p.line_s(
            "voice engine",
            &format!(
                "{} (sew-media {})",
                sv(&g(&m, "result", 173)?),
                sv(&g(&m, "to", 173)?)
            ),
        );
    }
    if t(&g(v, "mediaCommand", 174)?) {
        p.print("Voice engine NOT rolled back. Run this once on the box, as root:");
        p.print(&cat("  ", &ix(v, "mediaCommand", 176)?, 176)?);
        p.print(&format!(
            "The rollback itself is done: do not run {CLI_NAME} hostchat rollback again."
        ));
    } else if t(&g(v, "mediaNote", 178)?) {
        p.print(&sv(&ix(v, "mediaNote", 179)?));
    }
    for w in each(g(v, "warnings", 180)?, 180)? {
        p.line("warning", &w);
    }
    let d = sub(v, "doctor", 182)?;
    if t(&d) {
        p.line_s(
            "sew doctor",
            if t(&g(&d, "ok", 184)?) {
                "voice engine ok"
            } else {
                "voice engine checks fail (see --json)"
            },
        );
    }
    p.line("error", &g(v, "error", 185)?);
    Ok(())
}

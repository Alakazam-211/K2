//! The helper's control pipe (PRD 6.9 step 2; T8d): K5's app writes one
//! JSON object per line on the helper's stdin, `{"verb":"start"}`,
//! `{"verb":"write-vault"}` or `{"verb":"abort"}`, nothing else and no
//! payload; the helper answers each with one JSON line on its stdout. No
//! answer ever carries a secret: names, counts, the server list, the served
//! session's SHA-256.
//!
//! The helper ends after `write-vault` succeeded, after `abort`, after a
//! refusal that ends the run, or when its stdin closes (the app quit or
//! crashed); a run that hadn't written the vault key is undone then.
//!
//! [`HelperClient`] is the app's side (the takeover engine's steps 2 and 6).

use std::io::{BufRead, Write};

use serde_json::{json, Value};

use super::{Aborted, Received, Receiver, Refused, VaultWritten};

/// The three verbs (T8d: nothing else).
pub const START: &str = "start";
pub const WRITE_VAULT: &str = "write-vault";
pub const ABORT: &str = "abort";
/// The longest control line read.
pub const MAX_LINE: usize = 256;
/// The most of an overlong line skipped before the run ends.
pub const MAX_SKIP: u64 = 64 * 1024;

/// One request, parsed: exactly `{"verb": "<one of the three>"}`.
pub fn parse(line: &str) -> Result<&'static str, Refused> {
    let v: Value = serde_json::from_str(line.trim()).map_err(|_| Refused { reason: "bad-request".into(), detail: "a control line isn't JSON".into() })?;
    let Value::Object(map) = v else {
        return Err(Refused { reason: "bad-request".into(), detail: "a control line isn't an object".into() });
    };
    let verb = map.get("verb").and_then(Value::as_str).unwrap_or("");
    let verb = [START, WRITE_VAULT, ABORT].into_iter().find(|v| *v == verb).ok_or_else(|| Refused {
        reason: "verb-not-allowed".into(),
        detail: format!("verb {:?}", verb.chars().take(32).collect::<String>()),
    })?;
    if map.len() != 1 {
        // `write-vault` takes no key, ever (T49); neither do the others.
        return Err(Refused { reason: "payload-not-allowed".into(), detail: format!("{verb} carries nothing but its verb") });
    }
    Ok(verb)
}

fn ok(verb: &str, body: Value) -> Value {
    let mut out = json!({"ok": true, "verb": verb});
    if let (Value::Object(o), Value::Object(b)) = (&mut out, body) {
        o.extend(b);
    }
    out
}

fn no(verb: &str, r: &Refused) -> Value {
    json!({"ok": false, "verb": verb, "reason": r.reason, "detail": r.detail})
}

/// Refusals after which a run can go on: the engine asks again.
fn retryable(r: &Refused) -> bool {
    matches!(r.reason.as_str(), "k2-still-running" | "verb-not-allowed" | "payload-not-allowed" | "bad-request" | "line-too-long")
}

/// Serve the control pipe until the run ends. Returns the helper's exit
/// code: 0 when the vault key was written or the run was aborted as asked,
/// 1 when it ended refused or the pipe closed early.
pub fn serve<R: BufRead, W: Write>(receiver: &mut Receiver<'_>, input: &mut R, output: &mut W) -> i32 {
    let mut line = String::new();
    loop {
        line.clear();
        let n = std::io::Read::take(&mut *input, MAX_LINE as u64 + 1).read_line(&mut line).unwrap_or_default();
        if n == 0 {
            // The app's end of the pipe closed.
            receiver.end();
            return if receiver.done() { 0 } else { 1 };
        }
        if line.len() > MAX_LINE || !line.ends_with('\n') {
            let r = Refused { reason: "line-too-long".into(), detail: format!("a control line is at most {MAX_LINE} bytes") };
            if answer(output, no("", &r)).is_err() {
                receiver.end();
                return 1;
            }
            // Skip the rest of the overlong line, up to MAX_SKIP bytes; a
            // line longer than that (or one the pipe ends inside) ends the run.
            let mut rest = Vec::new();
            let _ = std::io::Read::take(&mut *input, MAX_SKIP).read_until(b'\n', &mut rest);
            if !rest.ends_with(b"\n") {
                receiver.end();
                return if receiver.done() { 0 } else { 1 };
            }
            continue;
        }
        let verb = match parse(&line) {
            Ok(v) => v,
            Err(r) => {
                if answer(output, no("", &r)).is_err() {
                    receiver.end();
                    return 1;
                }
                continue;
            }
        };
        let (reply, end, code) = match verb {
            START => match receiver.start() {
                Ok(r) => (ok(verb, json!({"received": r})), false, 0),
                Err(r) => (no(verb, &r), true, 1),
            },
            WRITE_VAULT => match receiver.write_vault() {
                Ok(w) => (ok(verb, json!({"vault": w})), true, 0),
                Err(r) => {
                    let end = !retryable(&r) && r.reason != "write-vault-again" && r.reason != "write-vault-before-bundle";
                    (no(verb, &r), end, 1)
                }
            },
            _ => {
                let a = receiver.abort();
                (ok(verb, json!({"aborted": a})), true, 0)
            }
        };
        let sent = answer(output, reply).is_ok();
        if end || !sent {
            // A run that ended without its vault key written takes back what
            // it wrote (a refused write-vault leaves the sign-ins it saved at
            // start otherwise).
            if !receiver.done() {
                receiver.end();
            }
            return code;
        }
    }
}

fn answer(out: &mut dyn Write, v: Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(&v).map_err(std::io::Error::other)?;
    line.push(b'\n');
    out.write_all(&line)?;
    out.flush()
}

/// No core file may ever hold the bundle (PRD 6.5): the core size limit
/// goes to zero, its ceiling too (nothing in this process can raise it
/// again), and is read back.
#[cfg(unix)]
pub fn no_core_dumps() -> Result<(), String> {
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: a valid rlimit for this process.
    if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
        return Err(format!("setrlimit: {}", std::io::Error::last_os_error()));
    }
    let mut now = libc::rlimit { rlim_cur: 1, rlim_max: 1 };
    // SAFETY: a valid out pointer.
    if unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut now) } != 0 || now.rlim_cur != 0 || now.rlim_max != 0 {
        return Err("the core limit didn't stay at zero".into());
    }
    Ok(())
}

/// The helper's `main` on a Mac: no core dumps, the real system, the
/// control pipe on stdin and stdout. Returns the exit code.
#[cfg(target_os = "macos")]
pub fn helper_main() -> i32 {
    if let Err(e) = no_core_dumps() {
        let _ = answer(&mut std::io::stdout(), json!({"ok": false, "verb": "", "reason": "no-core-limit", "detail": format!("can't turn core dumps off ({e})")}));
        return 1;
    }
    let env = match super::mac_env::MacEnv::this_process() {
        Ok(e) => e,
        Err(r) => {
            let _ = answer(&mut std::io::stdout(), no("", &r));
            return 1;
        }
    };
    let mut receiver = Receiver::new(&env);
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut output = std::io::stdout().lock();
    serve(&mut receiver, &mut input, &mut output)
}

/// The app's side of the pipe: start the helper inside K5.app and drive it.
#[derive(Debug)]
pub struct HelperClient {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

/// One answer from the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer<T> {
    Ok(T),
    Refused(Refused),
}

impl HelperClient {
    /// Start the helper at `exe` (`K5.app/Contents/Helpers/K5 Handover.app/
    /// Contents/MacOS/k5-handover`). Its environment is cleared but for
    /// `HOME` (the user record's, for the system's own libraries) and a
    /// plain `PATH`: the helper decides nothing from either, and nothing of
    /// the app's leaks into it.
    pub fn spawn(exe: &std::path::Path) -> std::io::Result<HelperClient> {
        let mut cmd = std::process::Command::new(exe);
        cmd.env_clear().env("PATH", "/usr/bin:/bin");
        if let Some(home) = super::super::real_home::real_user_home() {
            cmd.env("HOME", home);
        }
        let mut child = cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = std::io::BufReader::new(child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?);
        Ok(HelperClient { child, stdin, stdout })
    }

    fn ask(&mut self, verb: &str) -> std::io::Result<Value> {
        let w = self.stdin.as_mut().ok_or_else(|| std::io::Error::other("the pipe is closed"))?;
        w.write_all(format!("{{\"verb\":\"{verb}\"}}\n").as_bytes())?;
        w.flush()?;
        let mut line = String::new();
        if self.stdout.read_line(&mut line)? == 0 {
            return Err(std::io::Error::other("the helper ended without an answer"));
        }
        serde_json::from_str(&line).map_err(std::io::Error::other)
    }

    fn decode<T: serde::de::DeserializeOwned>(v: Value, key: &str) -> std::io::Result<Answer<T>> {
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            let body = v.get(key).cloned().ok_or_else(|| std::io::Error::other(format!("no {key} in the answer")))?;
            return serde_json::from_value(body).map(Answer::Ok).map_err(std::io::Error::other);
        }
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        Ok(Answer::Refused(Refused { reason: s("reason"), detail: s("detail") }))
    }

    pub fn start(&mut self) -> std::io::Result<Answer<Received>> {
        let v = self.ask(START)?;
        Self::decode(v, "received")
    }

    pub fn write_vault(&mut self) -> std::io::Result<Answer<VaultWritten>> {
        let v = self.ask(WRITE_VAULT)?;
        Self::decode(v, "vault")
    }

    pub fn abort(&mut self) -> std::io::Result<Answer<Aborted>> {
        let v = self.ask(ABORT)?;
        Self::decode(v, "aborted")
    }

    /// Close the pipe and wait for the helper (it undoes a run that hadn't
    /// written the vault key).
    pub fn finish(mut self) -> std::io::Result<std::process::ExitStatus> {
        drop(self.stdin.take());
        self.child.wait()
    }
}

impl Drop for HelperClient {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

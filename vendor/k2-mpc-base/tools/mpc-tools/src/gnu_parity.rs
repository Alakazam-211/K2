//! `gnu-parity [CORPUS]`: the golden tool corpus against the real GNU tools
//! (tools/tests/gnu-parity.sh, on Linux with GNU coreutils, grep, sed, diffutils and patch in
//! PATH, in a UTF-8 locale; the corpus defaults to crates/base/tests/golden/tools.golden).
//!
//! For every case marked `gnu: same` it writes the doc to `notes.md` (or the case's `name`) in
//! a temp folder, runs the GNU tool the verb mirrors, and compares stdout (or, for edit verbs,
//! the file afterwards and patch's report) and the exit code. Cases marked otherwise (`gnu:
//! k2`: K2-specific) are skipped. Exit 1 on any mismatch, listing each one with the bytes as
//! Python prints them (`b'..'`), or when the corpus can't be read.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::json;

use crate::py::{is_space, repr_bytes, repr_str, strip};
use crate::{Ctx, Fail, Report, ERROR, OK};

#[derive(clap::Args)]
pub struct Args {
    /// The corpus (default: crates/base/tests/golden/tools.golden)
    corpus: Option<PathBuf>,
}

/// One case's fields, as the corpus gives them.
#[derive(Default)]
struct Case {
    id: String,
    line: usize,
    argv: Option<Vec<String>>,
    text: Option<String>,
    file: Option<String>,
    stdin: String,
    name: Option<String>,
    out: Option<String>,
    say: Option<String>,
    exit: Option<i128>,
    gnu: String,
}

fn stop(msg: impl Into<String>) -> Fail {
    Fail::error(format!("gnu-parity: {}", msg.into()))
}

/// The quoted strings of a field's value (escapes \n \t \r \\ \" and \u{HEX}).
fn strings(s: &str, line: usize) -> Result<Vec<String>, Fail> {
    let s: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let end = || {
        stop(format!(
            "line {line}: a string runs past the end of the line"
        ))
    };
    loop {
        while i < s.len() && is_space(s[i]) {
            i += 1;
        }
        if i == s.len() {
            return Ok(out);
        }
        if s[i] != '"' {
            return Err(Fail::error(format!(
                "line {line}: expected a quoted string"
            )));
        }
        i += 1;
        let mut v = String::new();
        loop {
            let c = *s.get(i).ok_or_else(end)?;
            i += 1;
            if c == '"' {
                break;
            }
            if c != '\\' {
                v.push(c);
                continue;
            }
            let e = *s.get(i).ok_or_else(end)?;
            i += 1;
            match e {
                'u' => {
                    let j = (i..s.len())
                        .find(|&j| s[j] == '}')
                        .ok_or_else(|| stop(format!("line {line}: \\u without a closing brace")))?;
                    let hex: String = s.get(i + 1..j).unwrap_or(&[]).iter().collect();
                    let n = hex_int(&hex).ok_or_else(|| {
                        stop(format!("line {line}: \\u{{{hex}}} is not hexadecimal"))
                    })?;
                    let c = u32::try_from(n)
                        .ok()
                        .and_then(char::from_u32)
                        .ok_or_else(|| {
                            stop(format!("line {line}: \\u{{{hex}}} is not a character"))
                        })?;
                    v.push(c);
                    i = j + 1;
                }
                'n' => v.push('\n'),
                't' => v.push('\t'),
                'r' => v.push('\r'),
                '\\' => v.push('\\'),
                '"' => v.push('"'),
                other => return Err(stop(format!("line {line}: unknown escape \\{other}"))),
            }
        }
        out.push(v);
    }
}

/// Python's `int(s, 16)`: spaces around, a sign, an optional 0x, `_` between digits.
fn hex_int(s: &str) -> Option<i128> {
    let t = strip(s);
    let (neg, t) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (prefixed, t) = match t.get(..2) {
        Some("0x") | Some("0X") => (true, &t[2..]),
        _ => (false, t),
    };
    let t = if prefixed {
        t.strip_prefix('_').unwrap_or(t)
    } else {
        t
    };
    if t.is_empty()
        || t.starts_with('_')
        || t.ends_with('_')
        || t.contains("__")
        || !t.chars().all(|c| c.is_ascii_hexdigit() || c == '_')
    {
        return None;
    }
    let n = i128::from_str_radix(&t.replace('_', ""), 16).ok()?;
    Some(if neg { -n } else { n })
}

fn one(val: &str, line: usize, key: &str) -> Result<String, Fail> {
    let mut v = strings(val, line)?;
    if v.len() != 1 {
        return Err(stop(format!(
            "line {line}: `{key}` takes one string, not {}",
            v.len()
        )));
    }
    Ok(v.pop().expect("one"))
}

fn corpus(text: &str) -> Result<Vec<Case>, Fail> {
    let mut cases: Vec<Case> = Vec::new();
    for (n, raw) in text.split('\n').enumerate() {
        let n = n + 1;
        if strip(raw).is_empty() || raw.starts_with('#') {
            continue;
        }
        if let Some(rest) = raw.strip_prefix("=== ") {
            cases.push(Case {
                id: strip(rest).to_string(),
                line: n,
                gnu: "same".into(),
                ..Case::default()
            });
            continue;
        }
        let (key, val) = raw
            .split_once(':')
            .ok_or_else(|| stop(format!("line {n}: no `:` after a field name")))?;
        let c = cases
            .last_mut()
            .ok_or_else(|| stop(format!("line {n}: a field before the first case")))?;
        match key {
            "argv" => c.argv = Some(strings(val, n)?),
            "exit" => {
                c.exit = Some(
                    crate::py::int(val)
                        .ok_or_else(|| stop(format!("line {n}: exit {val:?} is not an integer")))?,
                )
            }
            "gnu" => c.gnu = strip(val).to_string(),
            "err" => {}
            "text" => c.text = Some(one(val, n, key)?),
            "file" => c.file = Some(one(val, n, key)?),
            "stdin" => c.stdin = one(val, n, key)?,
            "name" => c.name = Some(one(val, n, key)?),
            "out" => c.out = Some(one(val, n, key)?),
            "say" => c.say = Some(one(val, n, key)?),
            _ => {
                one(val, n, key)?;
            }
        }
    }
    Ok(cases)
}

// grep's options that take a value (GNU grep 3.11): short letters, and the long names
// (matched by unambiguous prefix, as getopt_long does, when given without `=VALUE`)
const GREP_SHORT_ARG: &str = "efmABCdD";
const GREP_LONG_ARG: [&str; 15] = [
    "regexp",
    "file",
    "max-count",
    "after-context",
    "before-context",
    "context",
    "label",
    "binary-files",
    "devices",
    "directories",
    "exclude",
    "exclude-from",
    "exclude-dir",
    "include",
    "group-separator",
];

/// True when grep's arguments name a pattern (an operand, `-e`/`-f` or their long forms).
/// With no pattern, GNU grep exits 2 with its usage message, and the doc path must not be
/// added: grep would take it as the pattern and read stdin (case `grep-no-pattern`).
fn grep_has_pattern(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            return i + 1 < args.len();
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, eq) = match long.split_once('=') {
                Some((n, _)) => (n, true),
                None => (long, false),
            };
            let hits: Vec<&str> = if name.is_empty() {
                Vec::new()
            } else {
                GREP_LONG_ARG
                    .iter()
                    .copied()
                    .filter(|o| o.starts_with(name))
                    .collect()
            };
            let exact = GREP_LONG_ARG.contains(&name);
            if hits.len() == 1 || exact {
                let full = if exact { name } else { hits[0] };
                if full == "regexp" || full == "file" {
                    return true;
                }
                if !eq {
                    i += 1;
                }
            }
        } else if a.starts_with('-') && a != "-" {
            let chars: Vec<char> = a.chars().collect();
            for (j, ch) in chars.iter().enumerate().skip(1) {
                if GREP_SHORT_ARG.contains(*ch) {
                    if *ch == 'e' || *ch == 'f' {
                        return true;
                    }
                    if j == chars.len() - 1 {
                        i += 1; // the value is the next argument
                    }
                    break; // the rest of the cluster is the value
                }
            }
        } else {
            return true;
        }
        i += 1;
    }
    false
}

/// Runs a command in `dir` with `stdin`: its stdout and exit code (minus the signal, as
/// Python's returncode), or why it didn't start, as Python words it.
fn run(cmd: &[String], dir: &Path, stdin: &[u8], ctx: &Ctx) -> Result<(Vec<u8>, i32), String> {
    let mut child = Command::new(&cmd[0])
        .args(&cmd[1..])
        .current_dir(dir)
        .envs(&ctx.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("[Errno 2] No such file or directory: {}", repr_str(&cmd[0]))
            }
            std::io::ErrorKind::PermissionDenied => {
                format!("[Errno 13] Permission denied: {}", repr_str(&cmd[0]))
            }
            _ => e.to_string(),
        })?;
    if let Some(mut w) = child.stdin.take() {
        // a tool that exits without reading its stdin is not an error here
        let _ = w.write_all(stdin);
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let code = out.status.code().unwrap_or_else(|| {
        use std::os::unix::process::ExitStatusExt;
        -out.status.signal().unwrap_or(0)
    });
    Ok((out.stdout, code))
}

/// One case's stdout (None for an in-place sed), exit code and the file afterwards (edit verbs).
type Ran = (Option<Vec<u8>>, i32, Option<Vec<u8>>);

fn check(c: &Case, ctx: &Ctx) -> Result<Ran, String> {
    let argv = c.argv.as_ref().ok_or("'argv'")?;
    let verb = argv.first().ok_or("list index out of range")?.as_str();
    let args = &argv[1..];
    let data = match (&c.file, &c.text) {
        (Some(f), _) => f,
        (None, Some(t)) => t,
        (None, None) => return Err("'text'".into()),
    };
    let name = c.name.as_deref().unwrap_or("notes.md");
    let d = temp_dir(ctx)?;
    let res = check_in(c, verb, args, data, name, &d, ctx);
    let _ = std::fs::remove_dir_all(&d);
    res
}

fn temp_dir(ctx: &Ctx) -> Result<PathBuf, String> {
    let base = ctx
        .var("TMPDIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    for n in 0..1000u32 {
        let p = base.join(format!("gnu_parity_{}_{n}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Err(format!("no free temp folder under {}", base.display()))
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn check_in(
    c: &Case,
    verb: &str,
    args: &[String],
    data: &str,
    name: &str,
    d: &Path,
    ctx: &Ctx,
) -> Result<Ran, String> {
    let path = d.join(name);
    let io = |p: &Path, e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => format!(
            "[Errno 2] No such file or directory: {}",
            repr_str(&p.display().to_string())
        ),
        _ => format!("{}: {e}", p.display()),
    };
    std::fs::write(&path, data.as_bytes()).map_err(|e| io(&path, e))?;
    let stdin = c.stdin.as_bytes();
    let in_place = args
        .iter()
        .any(|a| a == "-i" || a.starts_with("--in-place"));
    let mut cmd: Vec<String> = vec![verb.to_string()];
    cmd.extend(args.iter().cloned());
    if matches!(verb, "cat" | "head" | "tail" | "wc" | "grep") || (verb == "sed" && !in_place) {
        // grep with no pattern takes no file: GNU grep would read the path as the pattern
        if verb != "grep" || grep_has_pattern(args) {
            cmd.push(name.to_string());
        }
        let (out, code) = run(&cmd, d, b"", ctx)?;
        return Ok((Some(out), code, None));
    }
    match verb {
        "view" => {
            let last = args.last().ok_or("list index out of range")?;
            let spec = last.split_once('=').map_or(last.as_str(), |(_, rest)| rest);
            let (a, b) = spec.split_once(',').unwrap_or((spec, ""));
            let b = if b.is_empty() { a } else { b };
            let range = format!("{a},{b}p");
            let cmd = s(&["sed", "-n", range.as_str(), name]);
            let (out, code) = run(&cmd, d, b"", ctx)?;
            Ok((Some(out), code, None))
        }
        "diff" => {
            let old = d.join("old");
            std::fs::write(&old, stdin).map_err(|e| io(&old, e))?;
            let mut cmd = s(&["diff"]);
            cmd.extend(args.iter().cloned());
            if !args.iter().any(|a| a == "--label") {
                cmd.extend(s(&["--label", name, "--label", name]));
            }
            cmd.extend(s(&["old", name]));
            let (out, code) = run(&cmd, d, b"", ctx)?;
            Ok((Some(out), code, None))
        }
        "sed" => {
            cmd.push(name.to_string());
            let (_, code) = run(&cmd, d, b"", ctx)?;
            let after = std::fs::read(&path).map_err(|e| io(&path, e))?;
            Ok((None, code, Some(after)))
        }
        "patch" => {
            // GNU names the file as given on the command line
            cmd.push(name.to_string());
            let (out, code) = run(&cmd, d, stdin, ctx)?;
            let after = std::fs::read(&path).map_err(|e| io(&path, e))?;
            Ok((Some(out), code, Some(after)))
        }
        _ => Err(format!("no GNU mapping for {verb}")),
    }
}

pub fn run_corpus(a: &Args, ctx: &Ctx) -> Result<Report, Fail> {
    let path = ctx.path(
        a.corpus
            .as_deref()
            .unwrap_or_else(|| Path::new("crates/base/tests/golden/tools.golden")),
    );
    let bytes = std::fs::read(&path).map_err(|e| Fail::io(&path, e))?;
    let text = String::from_utf8(bytes)
        .map_err(|e| stop(format!("{}: not UTF-8: {e}", path.display())))?;
    let cases = corpus(&crate::py::universal_newlines(&text))?;
    let mut bad: Vec<String> = Vec::new();
    let mut ran = 0;
    for c in &cases {
        if c.gnu != "same" {
            continue;
        }
        ran += 1;
        let head = format!("{} (line {})", c.id, c.line);
        let (out, code, after) = match check(c, ctx) {
            Ok(r) => r,
            Err(e) => {
                bad.push(format!("{head}: {e}"));
                continue;
            }
        };
        let want_exit = c.exit.ok_or_else(|| stop(format!("{head}: no `exit`")))?;
        let mut problems = Vec::new();
        if i128::from(code) != want_exit {
            problems.push(format!("exit {code}, want {want_exit}"));
        }
        match after {
            None => {
                if want_exit != 2 {
                    let want = c
                        .out
                        .as_ref()
                        .ok_or_else(|| stop(format!("{head}: no `out`")))?;
                    let out = out.unwrap_or_default();
                    if out != want.as_bytes() {
                        problems.push(format!(
                            "stdout {}, want {}",
                            repr_bytes(&out),
                            repr_bytes(want.as_bytes())
                        ));
                    }
                }
            }
            Some(after) => {
                if let Some(want) = &c.out {
                    if after != want.as_bytes() {
                        problems.push(format!(
                            "file {}, want {}",
                            repr_bytes(&after),
                            repr_bytes(want.as_bytes())
                        ));
                    }
                }
                if let (Some(say), Some(out)) = (&c.say, &out) {
                    if out != say.as_bytes() {
                        problems.push(format!(
                            "report {}, want {}",
                            repr_bytes(out),
                            repr_bytes(say.as_bytes())
                        ));
                    }
                }
            }
        }
        if !problems.is_empty() {
            bad.push(format!("{head}: {}", problems.join("; ")));
        }
    }
    let mut text = format!(
        "gnu-parity: {ran} cases compared, {} mismatches\n",
        bad.len()
    );
    for b in &bad {
        text.push_str(&format!("  {b}\n"));
    }
    Ok(Report::new(
        if bad.is_empty() { OK } else { ERROR },
        text,
        json!({ "compared": ran, "mismatches": bad }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_as_python_reads_it() {
        assert_eq!(hex_int("41"), Some(0x41));
        assert_eq!(hex_int(" 0x1F600 "), Some(0x1F600));
        assert_eq!(hex_int("1_f"), Some(0x1f));
        assert_eq!(hex_int("zz"), None);
        assert_eq!(hex_int(""), None);
    }

    #[test]
    fn grep_patterns() {
        let has = |a: &[&str]| grep_has_pattern(&s(a));
        assert!(has(&["-e", "a"]));
        assert!(has(&["--reg", "a"]));
        assert!(!has(&["-A", "2"]));
        assert!(has(&["-A2", "a"]));
        assert!(!has(&["--"]));
        assert!(has(&["--", "a"]));
        assert!(!has(&[]));
        assert!(has(&["-"]));
    }
}

//! The mutant sweep: each mutant removes one check, and the tests must fail. How to run it:
//! `tools/README.md`. The rules, all enforced here:
//!  - a pattern that doesn't match the source is STALE, and fails the sweep;
//!  - a mutant that doesn't build is BUILD-FAILED, and fails the sweep;
//!  - a catch must fail at a line that counts by the written rule in `src/catch.rs`, at the first
//!    failure or at any other failing test: with none, it's NO-ASSERT, and fails the sweep. A
//!    script's or the JavaScript checker's own FAILED line is its catch when it names the planted
//!    case;
//!  - a survivor fails it, unless the list's `equivalent` names it with why;
//!  - only a mutant the list's `expect_abort` names may end in a signal, and that is counted
//!    apart.
//!
//! It edits the checkout's sources while it runs and puts each file back after its mutant's run.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::Path;
use std::process::{Child, Command, ExitCode, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use k2_mpc_board_sweep::catch;
use k2_mpc_board_sweep::list::{self, List, Row};
use k2_mpc_board_sweep::plan::{self, Read, Run};
use k2_mpc_board_sweep::repr;
use regex::Regex;

/// How long one command may run.
const TIMEOUT: Duration = Duration::from_secs(600);

/// The counts a sweep ends with, in the order its result line gives them.
const COUNTS: &[&str] = &[
    "caught",
    "survived",
    "equivalent",
    "stale",
    "build_failed",
    "no_assert",
    "aborts_expected",
];

/// Stop with a message and exit 1, before any mutant runs.
fn refuse(message: &str) -> ExitCode {
    eprintln!("{message}");
    ExitCode::from(1)
}

fn code_of(status: ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return -signal;
        }
    }
    -1
}

/// End a command that ran too long, and what it started: on Unix it leads its own process group.
fn stop(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Run a command from the repo root: its exit and its output (stdout, then stderr), or none when
/// it ran past [`TIMEOUT`]. A command that can't start exits 127, saying why.
fn attempt(cmd: &[String]) -> Option<(i32, String)> {
    let mut command = Command::new(&cmd[0]);
    command
        .args(&cmd[1..])
        .env("CARGO_TERM_COLOR", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => return Some((127, format!("could not run {}: {e}", cmd[0]))),
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out = thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let err = thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(s) = stderr.as_mut() {
            let _ = s.read_to_end(&mut b);
        }
        b
    });
    let deadline = Instant::now() + TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            _ => {
                stop(&mut child);
                break None;
            }
        }
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    let status = status?;
    let mut text = String::from_utf8_lossy(&out).into_owned();
    text.push_str(&String::from_utf8_lossy(&err));
    Some((code_of(status), text))
}

/// A file as lines, read after the mutant's edit is put back, so it's the run's own commit.
fn source(path: &str) -> Vec<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => text.split('\n').map(str::to_string).collect(),
        Err(_) => Vec::new(),
    }
}

/// The first `n` characters.
fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The last `n` characters.
fn tail(s: &str, n: usize) -> String {
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// Every failure, in order, with the kind that counts there or why it doesn't: (test, where,
/// kind, why). `under`: the bridge's workspace folder, whose paths cargo prints from there.
/// `mutated`: the mutated files' text by path, kept from before the restore, which is what the
/// run's lines are.
fn kinds(
    out: &str,
    under: &str,
    mutated: &BTreeMap<String, String>,
) -> Vec<(String, String, Option<&'static str>, &'static str)> {
    catch::locations(out, under)
        .into_iter()
        .map(|f| {
            let lines = catch::run_lines(&f.path, mutated, source);
            let (kind, why) = catch::classify(&f.path, f.line, f.col, &lines);
            (
                f.test,
                format!("{}:{}:{}", f.path, f.line, f.col),
                kind,
                why,
            )
        })
        .collect()
}

/// The catch in a failing run's output, or none: `[kind] where message` for a cargo test log,
/// `[script] line` for a script's.
fn assertion(out: &str, read: Read, mutated: &BTreeMap<String, String>) -> Option<String> {
    let lines: Vec<&str> = out.split('\n').collect();
    let under = match read {
        Read::Script => {
            return lines
                .iter()
                .find(|l| catch::script_case(l).is_some())
                .map(|l| format!("[script] {}", head(l, 230)));
        }
        Read::Rust { under } => under,
    };
    for (_, place, kind, _) in kinds(out, under, mutated) {
        let Some(kind) = kind else { continue };
        let shown = match place.strip_prefix(under) {
            Some(rest) if !under.is_empty() => rest.to_string(),
            _ => place.clone(),
        };
        let at = lines
            .iter()
            .position(|l| {
                l.contains(&format!(" panicked at {shown}:"))
                    || l.contains(&format!(" panicked at {place}:"))
            })
            .unwrap_or(0);
        let message: Vec<&str> = lines[(at + 1).min(lines.len())..(at + 6).min(lines.len())]
            .iter()
            .filter(|x| !x.trim().is_empty() && !x.starts_with("note:"))
            .map(|x| x.trim())
            .collect();
        return Some(format!(
            "[{kind}] {place} {}",
            head(&message.join(" "), 230)
        ));
    }
    None
}

/// Every test that failed and where, with what counts there: one line each, read test by test.
fn print_failing(name: &str, out: &str, under: &str, mutated: &BTreeMap<String, String>) {
    for (test, place, kind, why) in kinds(out, under, mutated) {
        match kind {
            Some(kind) => println!("    FAILS {name} {test} {place} [{kind}]"),
            None => println!("    FAILS {name} {test} {place} (not counted: {why})"),
        }
    }
}

fn signal_line(out: &str) -> Option<String> {
    static CELL: OnceLock<Regex> = OnceLock::new();
    let re = CELL.get_or_init(|| Regex::new(r"signal: (\d+)[^)]*").expect("a fixed pattern"));
    re.find(out).map(|m| m.as_str().to_string())
}

/// The lines of a failed build that say why.
fn build_errors(out: &str) -> Vec<String> {
    out.split('\n')
        .filter(|l| l.starts_with("error"))
        .take(2)
        .map(str::to_string)
        .collect()
}

/// Put a file back as it was; a sweep that can't stops at once, naming it.
fn restore(path: &str, text: &str) {
    if let Err(e) = std::fs::write(path, text) {
        eprintln!("could not put {path} back: {e}; restore it from git before anything else");
        std::process::exit(1);
    }
}

fn write_mutant(path: &str, text: &str) {
    if let Err(e) = std::fs::write(path, text) {
        eprintln!("could not write the mutant to {path}: {e}");
        std::process::exit(1);
    }
}

/// The index of the `nth` (0-based) match of `old` in `src`, each search starting one character
/// after the last match's start.
fn nth_match(src: &str, old: &str, nth: usize) -> Option<usize> {
    let mut from = 0;
    let mut at = None;
    for _ in 0..=nth {
        let i = from + src[from..].find(old)?;
        at = Some(i);
        from = i + src[i..].chars().next().map_or(1, char::len_utf8);
        if from > src.len() {
            return None;
        }
    }
    at
}

struct Sweep {
    list: List,
    only: BTreeSet<String>,
    counts: BTreeMap<&'static str, u64>,
    problems: Vec<String>,
}

enum Ran {
    BuildFailed(Vec<String>),
    Done(i32, String),
}

impl Sweep {
    fn count(&mut self, key: &'static str) {
        *self.counts.entry(key).or_default() += 1;
    }

    fn problem(&mut self, key: &'static str, name: &str) {
        self.count(key);
        self.problems.push(name.to_string());
    }

    fn skip(&self, name: &str) -> bool {
        !self.only.is_empty() && !self.only.contains(name)
    }

    fn run_tests(cmd: &[String], build: bool) -> Ran {
        if build {
            let mut b = cmd.to_vec();
            b.push("--no-run".to_string());
            match attempt(&b) {
                None => return Ran::BuildFailed(vec!["timed out".to_string()]),
                Some((rc, out)) if rc != 0 => return Ran::BuildFailed(build_errors(&out)),
                Some(_) => {}
            }
        }
        match attempt(cmd) {
            Some((rc, out)) => Ran::Done(rc, out),
            None => Ran::Done(124, "timed out".to_string()),
        }
    }

    fn one(&mut self, row: &Row, run: &Run, cmd: &[String]) {
        let Row::One { name, edit, nth } = row else {
            return;
        };
        let (path, old, new) = (edit.path.as_str(), edit.old.as_str(), edit.new.as_str());
        let src = std::fs::read_to_string(path).unwrap_or_default();
        let n = if src.is_empty() && !Path::new(path).is_file() {
            0
        } else {
            src.matches(old).count()
        };
        let stale = n == 0 || nth.map_or(n != 1, |k| k >= n);
        if stale {
            println!("MUTANT={name} STALE: pattern found {n} times");
            self.problem("stale", name);
            return;
        }
        let mutated = match nth {
            None => src.replacen(old, new, 1),
            Some(k) => match nth_match(&src, old, *k) {
                Some(i) => format!("{}{new}{}", &src[..i], &src[i + old.len()..]),
                None => {
                    println!("MUTANT={name} STALE: pattern found {n} times");
                    self.problem("stale", name);
                    return;
                }
            },
        };
        write_mutant(path, &mutated);
        println!("MUTANT={name} applied to {path}");
        let ran = Sweep::run_tests(cmd, run.build);
        restore(path, &src);
        let (rc, out) = match ran {
            Ran::BuildFailed(e) => {
                println!("  BUILD-FAILED {name}: {}", repr::list(&e));
                self.problem("build_failed", name);
                return;
            }
            Ran::Done(rc, out) => (rc, out),
        };
        if rc == 0 {
            if let Some(why) = self.list.equivalent.get(name.as_str()) {
                println!("  EQUIVALENT {name}: {why}");
                self.count("equivalent");
            } else {
                println!("  SURVIVED {name}");
                self.problem("survived", name);
            }
            return;
        }
        let under = match run.read {
            Read::Rust { under } => under,
            Read::Script => "",
        };
        let mutated = BTreeMap::from([(path.to_string(), mutated)]);
        if let Some(hit) = assertion(&out, run.read, &mutated) {
            println!("  CAUGHT {name}: {hit}");
            self.count("caught");
            print_failing(name, &out, under, &mutated);
            return;
        }
        if let Some(signal) = signal_line(&out) {
            if let Some(why) = self.list.expect_abort.get(name.as_str()) {
                println!("  ABORT-EXPECTED {name}: {signal}: {why}");
                self.count("aborts_expected");
                return;
            }
        }
        let shown: Vec<&str> = out.split('\n').filter(|l| !l.trim().is_empty()).collect();
        let last = &shown[shown.len().saturating_sub(3)..];
        println!("  NO-ASSERT {name}: rc={rc} {}", repr::list(last));
        self.problem("no_assert", name);
        print_failing(name, &out, under, &mutated);
    }

    fn both(&mut self, row: &Row, cmd: &[String]) {
        let Row::Both { name, edits, want } = row else {
            return;
        };
        let sources: BTreeMap<String, String> = edits
            .iter()
            .map(|e| {
                let text = std::fs::read_to_string(&e.path).unwrap_or_default();
                (e.path.clone(), text)
            })
            .collect();
        let counts: Vec<usize> = edits
            .iter()
            .map(|e| sources[&e.path].matches(e.old.as_str()).count())
            .collect();
        if counts.iter().any(|n| *n != 1) {
            println!("MUTANT={name} STALE: patterns found {counts:?} times");
            self.problem("stale", name);
            return;
        }
        let mut mutated = BTreeMap::new();
        for e in edits {
            let now = std::fs::read_to_string(&e.path).unwrap_or_default();
            let changed = now.replacen(e.old.as_str(), &e.new, 1);
            write_mutant(&e.path, &changed);
            mutated.insert(e.path.clone(), changed);
        }
        let paths: Vec<&String> = sources.keys().collect();
        println!(
            "MUTANT={name} applied to {}, wanting vector {want}",
            repr::list(&paths)
        );
        let ran = Sweep::run_tests(cmd, true);
        for (path, text) in &sources {
            restore(path, text);
        }
        let (rc, out) = match ran {
            Ran::BuildFailed(e) => {
                println!("  BUILD-FAILED {name}: {}", repr::list(&e));
                self.problem("build_failed", name);
                return;
            }
            Ran::Done(rc, out) => (rc, out),
        };
        if rc == 0 {
            println!("  SURVIVED {name}");
            self.problem("survived", name);
            return;
        }
        let hit = assertion(&out, Read::Rust { under: "" }, &mutated);
        let at = out.find(&format!("\"{want}\""));
        match (hit, at) {
            (Some(hit), Some(at)) => {
                let near: String = out[at..].chars().take(90).collect();
                let near: Vec<&str> = near.split_whitespace().collect();
                println!("  CAUGHT {name}: {} ... {}", head(&hit, 80), near.join(" "));
                self.count("caught");
            }
            _ => {
                println!("  NO-ASSERT {name}: rc={rc}, {want} isn't in the failure text");
                self.problem("no_assert", name);
            }
        }
    }
}

fn main() -> ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if let Err(e) = std::env::set_current_dir(&root) {
        return refuse(&format!("no repo root at {}: {e}", root.display()));
    }
    let list = match List::load(&list::default_path()) {
        Ok(list) => list,
        Err(e) => return refuse(&e),
    };
    match list.parts_line() {
        Ok(line) => println!("{line}"),
        Err(e) => return refuse(&e),
    }
    let mut only = BTreeSet::new();
    for arg in std::env::args().skip(1) {
        match list.part(&arg) {
            Some(rows) => only.extend(rows.iter().map(|r| r.name().to_string())),
            None => {
                only.insert(arg);
            }
        }
    }
    if list.names_shared() {
        return refuse("two mutants share a name");
    }
    let known: BTreeSet<String> = list.all().iter().map(|r| r.name().to_string()).collect();
    let unknown: Vec<&String> = only.difference(&known).collect();
    if !unknown.is_empty() {
        return refuse(&format!(
            "no mutant by these names: {}",
            repr::list(&unknown)
        ));
    }
    let unrouted = plan::unrouted(&list);
    if !unrouted.is_empty() {
        return refuse(&format!(
            "mutants that no step of the plan runs, or two do: {}",
            repr::list(&unrouted)
        ));
    }
    // A backstop to reading catches against the mutated text: no mutant moves a test file's lines.
    let mut moved = Vec::new();
    let rows = list.all();
    let in_order = rows
        .iter()
        .filter(|r| matches!(r, Row::One { .. }))
        .chain(rows.iter().filter(|r| matches!(r, Row::Both { .. })));
    for row in in_order {
        for e in row.edits() {
            let text = std::fs::read_to_string(&e.path).unwrap_or_default();
            if catch::moves_test_lines(&e.path, &text, &e.old, &e.new) {
                moved.push(row.name().to_string());
            }
        }
    }
    if !moved.is_empty() {
        return refuse(&format!(
            "mutants that change the line count of a file with test code (keep it): {}",
            repr::list(&moved)
        ));
    }
    for name in plan::CONTROLS {
        let (rc, out) = attempt(&plan::command(name)).unwrap_or((124, "timed out".to_string()));
        println!("control {name} exit {rc}");
        if rc != 0 {
            println!("{}", tail(&out, 2000));
            return ExitCode::from(2);
        }
    }
    let mut sweep = Sweep {
        list: list.clone(),
        only,
        counts: BTreeMap::new(),
        problems: Vec::new(),
    };
    for run in plan::PLAN {
        let cmd = plan::command(run.tests);
        for row in list.group(run.group) {
            if !row.name().starts_with(run.prefix) || sweep.skip(row.name()) {
                continue;
            }
            match row {
                Row::One { .. } => sweep.one(row, run, &cmd),
                Row::Both { .. } => sweep.both(row, &cmd),
            }
        }
    }
    let counts: Vec<(&str, u64)> = COUNTS
        .iter()
        .map(|k| (*k, sweep.counts.get(k).copied().unwrap_or(0)))
        .collect();
    let (lines, code) = catch::verdict(&counts, &sweep.problems);
    for line in lines {
        println!("{line}");
    }
    ExitCode::from(code as u8)
}

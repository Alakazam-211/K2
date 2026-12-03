//! The shell's two gates on a page line ([`k5_cli::front_gate`]) against
//! the shell's own text, run by bash:
//!
//! - `the_port_decides_every_case_as_bash_does`: one table of command
//!   lines, each with and without a port and a token, the guard on and
//!   off, and air-gap on for the lines that check it, run through the
//!   shell's text (`cli/src/cli-tools-policy.sh`, from `_skip_conn_gate=0`
//!   to the connection gate) and through [`front_gate::decide`]: the same
//!   exit (3 the guard, 1 `Cannot connect`, 4 the air-gap refusal, 0 both
//!   pass) and the same lines, on every case. Then, on its own, every
//!   case bash refuses (exit 3) is refused by the port too.
//! - `the_guard_reads_the_setting_as_bash_does`: `NO_OWNER_FALLBACK`'s
//!   values and names, through the prelude's own `_envn` and through
//!   [`front_gate::no_owner`].
//! - `a_refused_page_reads_no_token_and_sends_nothing`: the binary and
//!   `cli/k2` themselves, for every line of the table the guard refuses
//!   and the front answers as a page, with the owner token files as
//!   FIFOs (a read of one blocks, and the run is killed and fails) and a
//!   stub daemon that must get nothing. Both refuse, exit 3, byte for
//!   byte the same; the binary with no `python3` on `PATH`, so a line it
//!   handed to the shell would show as exit 69.

#![cfg(unix)]

mod common;

use k5_cli::front::{self, Route};
use k5_cli::front_gate::{self, Verdict};
use k5_cli::offline::Env;
use k5_cli::prelude::Gate;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_k5-cli");
/// [`a_refused_page_reads_no_token_and_sends_nothing`] runs `cli/k2` on
/// one refused line in this many.
const BASH_EVERY: usize = 25;

fn policy() -> String {
    let p = common::cli_src().join("cli-tools-policy.sh");
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// The shell's gates, as `cli/src/cli-tools-policy.sh` has them.
fn gates_text() -> String {
    let text = policy();
    let start = text
        .find("_skip_conn_gate=0\n")
        .expect("the skip rules' start");
    let end = text[start..]
        .find("\nunset _skip_conn_gate\n")
        .map(|e| start + e)
        .expect("the connection gate's end");
    text[start..end].to_string()
}

/// The prelude's `_envn_into` and `_envn`, and its guard setting.
fn envn_text() -> String {
    let prelude = common::prelude();
    let guard = "_k2_no_owner_fallback=\"\"\nif [ \"$(_envn NO_OWNER_FALLBACK)\" = \"1\" ]; then\n    _k2_no_owner_fallback=1\nfi\n";
    assert!(prelude.contains(guard), "the prelude's guard setting moved");
    format!(
        "{}\n{}\n{guard}",
        common::block(&prelude, "_envn_into() {", "}"),
        common::block(&prelude, "_envn() {", "}")
    )
}

/// Every first word the gates read (`"${1:-}" = "<word>"` and the arms
/// of their `case "${1:-}"`), as their text spells it.
fn gate_words(gates: &str) -> Vec<String> {
    let mut words = std::collections::BTreeSet::new();
    for (at, _) in gates.match_indices("\"${1:-}\" = \"") {
        let rest = &gates[at + "\"${1:-}\" = \"".len()..];
        words.insert(rest[..rest.find('"').unwrap()].to_string());
    }
    let mut rest = gates;
    while let Some(at) = rest.find("case \"${1:-}\" in") {
        let block = &rest[at..];
        let first = block.lines().next().unwrap();
        if let Some(arms) = first.strip_prefix("case \"${1:-}\" in ") {
            // On one line: the guard's.
            let pats = arms.split(')').next().unwrap();
            for w in pats.split('|') {
                words.insert(w.trim_matches('"').to_string());
            }
            rest = &block[first.len()..];
            continue;
        }
        let esac = block.find("\nesac\n").expect("the case's esac");
        for line in block[..esac].lines().skip(1) {
            let arm = line.trim_start();
            if line.len() - arm.len() != 4 || arm.starts_with('#') {
                continue;
            }
            if let Some((pats, _)) = arm.split_once(')') {
                for w in pats.split('|') {
                    words.insert(w.trim_matches('"').to_string());
                }
            }
        }
        rest = &block[esac..];
    }
    words.into_iter().collect()
}

/// The words after the first, for each first word.
const TAILS: &[&[&str]] = &[
    &[],
    &[""],
    &["help"],
    &["-h"],
    &["--help"],
    &["-H"],
    &["--HELP"],
    &["Help"],
    &["x"],
    &["x", "-h"],
    &["x", "--help"],
    &["x", "help"],
    &["x", "--", "-h"],
    &["x", "--", "--help"],
    &["x", "--", "help"],
    &["--", "--help"],
    &["install"],
    &["install", "--help"],
    &["emit"],
    &["spawn"],
    &["create"],
    &["create", "-h"],
    &["create", "--", "-h"],
    &["subdomain"],
    &["subdomain", "claim"],
    &["subdomain", "unclaim"],
    &["subdomain", "create"],
    &["subdomain", "list"],
    &["subdomain", "rm", "--help"],
    &["status"],
    &["chat", "on"],
    &["chat", "true"],
    &["chat", "off"],
    &["guide"],
    &["widget"],
    &["widget", "grant"],
    &["widgets", "revoke"],
    &["widget", "x"],
    &["widget", "x", "-h"],
    &["tokens"],
    &["tokens", "-h"],
    &["accounts", "x"],
    &["token", "x", "--help"],
    &["hire"],
    &["hire", "--help"],
    &["template"],
    &["templates", "x"],
    &["template", "x", "-h"],
    &["recording", "--help"],
    &["recordings", "x"],
    &["recording", "--", "-h"],
    &["secret"],
    &["secrets", "x"],
    &["secret", "x", "--help"],
    &["--cli"],
    &["--list", "--cli"],
    &["--cli", "--app"],
    &["--app", "--cli"],
    &["--cli", "--", "-h"],
    &["--cli", "--", "--list"],
    &["verify"],
    &["verify", "--help"],
    &["show"],
    &["key-id"],
    &["send"],
    &["route"],
    &["adopt"],
    &["login"],
    &["login", "--help"],
    &["enable"],
    &["enable", "-h"],
    &["exec", "a", "-h"],
    &["exec", "-h"],
    &["exec", "a", "ls", "-h"],
    &["exec", "--timeout", "5", "-h"],
    &["exec", "--", "-h"],
    &["shell", "--help"],
    &["shell", "a", "help"],
    &["media", "--help"],
    &["team", "help"],
    // 0.47.1: `server-login agents-nopasswd on` without --yes or -y.
    &["agents-nopasswd", "on"],
    &["agents-nopasswd", "on", "--yes"],
    &["agents-nopasswd", "on", "-y"],
    &["agents-nopasswd", "on", "--", "--yes"],
    &["agents-nopasswd", "off"],
    &["agents-nopasswd", "--yes", "on"],
];

/// First words beyond the gates' own: the probe's page lines, case
/// variants, and words no gate reads.
const MORE_WORDS: &[&str] = &[
    "help",
    "--help",
    "-h",
    "",
    "--schema",
    "version",
    "--version",
    "agents",
    "msg",
    "done",
    "who",
    "nope",
    "chat",
    "setup",
    "help-advanced",
    "help-internal",
    "help-deprecated",
    "tunnel",
    "agentic",
    "whatsnew",
    "Help",
    "HELP",
    "STUDY",
    "Study",
    "Hostchat",
    "--Help",
    "-H",
    "APP",
];

/// The table's lines.
fn lines() -> Vec<Vec<String>> {
    let mut firsts = gate_words(&gates_text());
    assert!(firsts.len() > 40, "only read {firsts:?}");
    for w in MORE_WORDS {
        if !firsts.iter().any(|f| f == w) {
            firsts.push((*w).to_string());
        }
    }
    let mut out = Vec::new();
    for first in &firsts {
        for tail in TAILS {
            let mut line = vec![first.clone()];
            line.extend(tail.iter().map(|w| (*w).to_string()));
            out.push(line);
        }
    }
    out
}

/// One case: the line, the guard's setting, the shell's `PORT` and
/// `TOKEN` set, and air-gap on.
#[derive(Debug, Clone)]
struct Case {
    words: Vec<String>,
    no_owner: bool,
    port: bool,
    token: bool,
    air: bool,
}

/// What bash did with a case: its exit and stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ran {
    code: i32,
    stderr: String,
}

/// Runs every case through the shell's text in one bash: each in its own
/// `$( … )` with the CLI's `set -euo pipefail`, `PORT` and `TOKEN` as
/// the prelude leaves them, and `_k2_refuse_if_airgap` as a stand-in that
/// exits 4 when the case has air-gap on.
fn bash_runs(cases: &[Case], guard: &str) -> Vec<Ran> {
    let script = format!(
        r#"{envn}
_k2_refuse_if_airgap() {{ if [ "${{_T_AIR:-0}}" = 1 ]; then exit 4; fi; return 0; }}
_t_case() {{
{gates}
echo GO
}}
while IFS=$'\x1f' read -r -d $'\x1e' -a _t_f; do
    PORT="${{_t_f[0]}}"; TOKEN="${{_t_f[1]}}"; _T_AIR="${{_t_f[2]}}"
    _t_err=$(set -euo pipefail; _t_case "${{_t_f[@]:3}}" 2>&1 >/dev/null) && _t_code=0 || _t_code=$?
    printf '%s %s\n%s' "$_t_code" "${{#_t_err}}" "$_t_err"
done
"#,
        envn = envn_text(),
        gates = gates_text()
    );
    let mut input = Vec::new();
    for c in cases {
        // The record's fields end with the separator, so an empty last
        // word is a field too.
        let fields = [
            if c.port { "4100" } else { "" },
            if c.token { "tok-1" } else { "" },
            if c.air { "1" } else { "0" },
            "",
        ];
        input.extend_from_slice(fields[0].as_bytes());
        for f in fields.iter().skip(1).take(2) {
            input.push(0x1f);
            input.extend_from_slice(f.as_bytes());
        }
        for w in &c.words {
            input.push(0x1f);
            input.extend_from_slice(w.as_bytes());
        }
        input.push(0x1f);
        input.push(0x1e);
    }
    let mut cmd = Command::new("bash");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").expect("a PATH"))
        .env("LC_ALL", "C")
        .arg("-c")
        .arg(&script)
        .arg("k2")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !guard.is_empty() {
        cmd.env("K2_NO_OWNER_FALLBACK", guard);
    }
    let mut child = cmd.spawn().expect("run bash");
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        use std::io::Write;
        stdin.write_all(&input).expect("write the cases to bash");
    });
    let out = child.wait_with_output().expect("bash's output");
    writer.join().unwrap();
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "bash failed ({}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let text = out.stdout;
    let mut at = 0;
    let mut runs = Vec::new();
    while at < text.len() {
        let nl = at + text[at..].iter().position(|b| *b == b'\n').unwrap();
        let head = std::str::from_utf8(&text[at..nl]).unwrap();
        let (code, len) = head.split_once(' ').unwrap();
        let len: usize = len.parse().unwrap();
        let err = &text[nl + 1..nl + 1 + len];
        runs.push(Ran {
            code: code.parse().unwrap(),
            stderr: String::from_utf8(err.to_vec()).unwrap(),
        });
        at = nl + 1 + len;
    }
    assert_eq!(
        runs.len(),
        cases.len(),
        "bash ran some cases twice or not at all"
    );
    runs
}

fn os(words: &[String]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

/// The port's answer, as bash's exit and lines.
fn port_runs(c: &Case) -> Ran {
    let args = os(&c.words);
    let words: Vec<&str> = c.words.iter().map(String::as_str).collect();
    let (code, gate) = match front_gate::decide(&args, &words, c.no_owner, c.port, c.token, c.air) {
        Verdict::Stop(g @ Gate::VirtualDesktop) => (3, Some(g)),
        Verdict::Stop(g @ Gate::CannotConnect) => (1, Some(g)),
        Verdict::AirGap => (4, None),
        Verdict::Pass => (0, None),
    };
    Ran {
        code,
        stderr: gate.map(|g| g.lines().join("\n")).unwrap_or_default(),
    }
}

/// The default brand: the gates' lines are the shell's own.
fn default_brand() -> bool {
    k2_client::cli_name!() == "k2" && k2_client::product_name!() == "K2"
}

#[test]
fn the_port_decides_every_case_as_bash_does() {
    let mut cases = Vec::new();
    for words in lines() {
        let air_line =
            front_gate::air_gap_line(&words.iter().map(String::as_str).collect::<Vec<_>>())
                || matches!(
                    words[0].as_str(),
                    "connect" | "publish" | "daemon" | "tunnel"
                );
        for no_owner in [true, false] {
            for (port, token) in [(true, true), (true, false), (false, true), (false, false)] {
                for air in [false, true] {
                    if air && !air_line {
                        continue;
                    }
                    cases.push(Case {
                        words: words.clone(),
                        no_owner,
                        port,
                        token,
                        air,
                    });
                }
            }
        }
    }
    let (on, off): (Vec<Case>, Vec<Case>) = cases.into_iter().partition(|c| c.no_owner);
    let on_runs = std::thread::spawn({
        let on = on.clone();
        move || bash_runs(&on, "1")
    });
    let off_runs = bash_runs(&off, "");
    let on_runs = on_runs.join().unwrap();
    let all: Vec<(Case, Ran)> = on
        .into_iter()
        .zip(on_runs)
        .chain(off.into_iter().zip(off_runs))
        .collect();
    let mut differ = Vec::new();
    let mut seen = std::collections::BTreeMap::new();
    for (c, bash) in &all {
        let port = port_runs(c);
        *seen.entry(bash.code).or_insert(0) += 1;
        let same = bash.code == port.code && (!default_brand() || bash.stderr == port.stderr);
        if !same {
            differ.push(format!("{c:?}: bash {bash:?}, the port {port:?}"));
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} cases differ:\n{}",
        differ.len(),
        all.len(),
        differ
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    // Every outcome came up.
    for code in [0, 1, 3, 4] {
        assert!(
            seen.get(&code).is_some_and(|n| *n > 0),
            "no case exits {code}: {seen:?}"
        );
    }
    // Fail closed: each case bash refuses, the port refuses too.
    let slipped: Vec<String> = all
        .iter()
        .filter(|(_, bash)| bash.code == 3)
        .filter(|(c, _)| port_runs(c).code != 3)
        .map(|(c, _)| format!("{c:?}"))
        .collect();
    assert!(
        slipped.is_empty(),
        "{} cases bash refuses that the port lets by:\n{}",
        slipped.len(),
        slipped.join("\n")
    );
}

#[test]
fn the_guard_reads_the_setting_as_bash_does() {
    let script = format!("{}\nprintf '%s' \"$_k2_no_owner_fallback\"", envn_text());
    let values = [
        "1", "0", "", "yes", "true", " 1", "1 ", "01", "Y", "on", "1\n", "\t1", "11",
    ];
    let mut envs: Vec<Vec<(&str, &str)>> = Vec::new();
    envs.push(vec![]);
    for v in values {
        for name in [
            "K5_NO_OWNER_FALLBACK",
            "K2_NO_OWNER_FALLBACK",
            "K2SO_NO_OWNER_FALLBACK",
        ] {
            envs.push(vec![(name, v)]);
        }
    }
    envs.extend([
        vec![("K5_NO_OWNER_FALLBACK", ""), ("K2_NO_OWNER_FALLBACK", "1")],
        vec![("K5_NO_OWNER_FALLBACK", "0"), ("K2_NO_OWNER_FALLBACK", "1")],
        vec![
            ("K2_NO_OWNER_FALLBACK", ""),
            ("K2SO_NO_OWNER_FALLBACK", "1"),
        ],
        vec![
            ("K2_NO_OWNER_FALLBACK", "yes"),
            ("K2SO_NO_OWNER_FALLBACK", "1"),
        ],
        // Names in another case, or without a prefix, are not read.
        vec![("k2_no_owner_fallback", "1")],
        vec![("K2_No_Owner_Fallback", "1")],
        vec![("NO_OWNER_FALLBACK", "1")],
    ]);
    for env in &envs {
        let bash = common::bash(&script, "k2", env) == "1";
        assert_eq!(front_gate::no_owner(&Env::of(env)), bash, "{env:?}");
    }
}

/// A scratch machine for the binary and `cli/k2`: a home whose K2 home
/// has the stub's port and the two owner token files as FIFOs, a project
/// folder, and a secrets folder.
struct Machine {
    dir: PathBuf,
    home: PathBuf,
    proj: PathBuf,
    secrets: PathBuf,
    no_python3: String,
    stub: common::stub::Stub,
}

fn fifo(p: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid NUL-terminated path and a plain mode.
    assert_eq!(
        unsafe { libc::mkfifo(c.as_ptr(), 0o600) },
        0,
        "mkfifo {}",
        p.display()
    );
}

impl Machine {
    fn new() -> Machine {
        let dir = std::env::temp_dir().join(format!("k5-fgate-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let home = dir.join("home");
        let k2home = common::brand_home(&home);
        let proj = dir.join("proj");
        let secrets = dir.join("secrets");
        for d in [&k2home, &proj, &secrets] {
            std::fs::create_dir_all(d).unwrap();
        }
        let stub = common::stub::Stub::start(&dir.join("s.sock"));
        std::fs::write(k2home.join("heartbeat.port"), format!("{}\n", stub.port)).unwrap();
        fifo(&k2home.join("heartbeat.token"));
        fifo(&k2home.join("daemon.token"));
        let no_python3 = common::path_without_python3(&dir);
        Machine {
            dir,
            home,
            proj,
            secrets,
            no_python3,
            stub,
        }
    }

    /// Runs `program` with `args` there, killed after the deadline (a
    /// run blocked on a token FIFO never ends on its own).
    fn run(
        &self,
        program: &[&str],
        args: &[String],
        env: &[(&str, String)],
        path: &str,
    ) -> (i32, Vec<u8>, Vec<u8>) {
        let mut cmd = Command::new(program[0]);
        cmd.args(&program[1..])
            .args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", &self.home)
            .env("TMPDIR", &self.dir)
            .envs(env.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.proj)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("start the CLI");
        let mut so = child.stdout.take().unwrap();
        let mut se = child.stderr.take().unwrap();
        let ro = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = so.read_to_end(&mut b);
            b
        });
        let re = std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = se.read_to_end(&mut b);
            b
        });
        let start = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            if start.elapsed() > Duration::from_secs(20) {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "{program:?} {args:?} {env:?} still ran after 20 s: it opened an owner token file (a FIFO here) or hung"
                );
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let code = status.code().expect("an exit code, not a signal");
        (code, ro.join().unwrap(), re.join().unwrap())
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The probe's own refused page lines (`native_bar`'s `front:help-gate`
/// rows), each run on both CLIs.
const PROBE_LINES: &[&[&str]] = &[
    &["agents", "create"],
    &["agent", "team", "help"],
    &["app", "auth", "help"],
    &["chat", "help"],
    &["setup", "help"],
    &["help-advanced"],
    &["who"],
    &["nope"],
    &["workspace", "mobile-tab", "help"],
];

/// The routes the front answers with a page, gates and all.
fn page_route(args: &[OsString]) -> bool {
    matches!(
        front::route(args),
        Route::Help(_) | Route::Daily | Route::Composed(_) | Route::Unknown | Route::Study(_)
    )
}

#[test]
fn a_refused_page_reads_no_token_and_sends_nothing() {
    let m = Machine::new();
    // A healed passport on disk counts only beside a passport: none here.
    std::fs::write(m.secrets.join(".k2-passport"), "sessA.secret7373\n").unwrap();
    let envs: Vec<Vec<(&str, String)>> = vec![
        vec![("K2_NO_OWNER_FALLBACK", "1".into())],
        vec![
            ("K5_NO_OWNER_FALLBACK", "".into()),
            ("K2_NO_OWNER_FALLBACK", "1".into()),
            ("K2_SECRETS_DIR", m.secrets.to_string_lossy().into_owned()),
        ],
        vec![
            ("K2SO_NO_OWNER_FALLBACK", "1".into()),
            (
                "K2_SECRETS_DIR",
                m.dir.join("nothing-here").to_string_lossy().into_owned(),
            ),
        ],
    ];
    let cases: Vec<Case> = lines()
        .into_iter()
        .map(|words| Case {
            words,
            no_owner: true,
            port: true,
            token: false,
            air: false,
        })
        .collect();
    let refused: Vec<Vec<String>> = cases
        .iter()
        .zip(bash_runs(&cases, "1"))
        .filter(|(_, r)| r.code == 3)
        .map(|(c, _)| c.words.clone())
        .filter(|w| page_route(&os(w)))
        .collect();
    assert!(
        refused.len() > 100,
        "only {} refused page lines",
        refused.len()
    );
    let mut refused = refused;
    for l in PROBE_LINES {
        let words: Vec<String> = l.iter().map(|w| (*w).to_string()).collect();
        assert!(page_route(&os(&words)), "{words:?} is no page line");
        if !refused.contains(&words) {
            refused.push(words);
        }
    }
    let want: Vec<u8> = Gate::VirtualDesktop
        .lines()
        .iter()
        .flat_map(|l| format!("{l}\n").into_bytes())
        .collect();
    let shell = common::parity::shell_cli();
    let shell = shell.to_str().unwrap();
    let path = std::env::var("PATH").expect("a PATH");
    // `cli/k2` is a large script (a run takes a good part of a second):
    // it runs on the first setting, for one line in each `BASH_EVERY`
    // and the probe's own page lines.
    let mut wrong = Vec::new();
    for (e, env) in envs.iter().enumerate() {
        for (i, words) in refused.iter().enumerate() {
            let k5 = m.run(&[BIN], words, env, &m.no_python3);
            if k5 != (3, Vec::new(), want.clone()) {
                wrong.push(format!(
                    "k5 {words:?} {env:?}: exit {}, stdout {:?}, stderr {:?}",
                    k5.0,
                    String::from_utf8_lossy(&k5.1),
                    String::from_utf8_lossy(&k5.2)
                ));
            }
            let sent = m.stub.take_log();
            assert!(
                sent.is_empty(),
                "k5 {words:?} {env:?} sent {} requests",
                sent.len()
            );
            let probe = PROBE_LINES.iter().any(|l| l.iter().eq(words.iter()));
            if e != 0 || !(probe || i % BASH_EVERY == 0) {
                continue;
            }
            let sh = m.run(&["bash", shell], words, env, &path);
            if default_brand() && sh != k5 {
                wrong.push(format!(
                    "cli/k2 {words:?} {env:?}: exit {}, stderr {:?}; k5 exit {}, stderr {:?}",
                    sh.0,
                    String::from_utf8_lossy(&sh.2),
                    k5.0,
                    String::from_utf8_lossy(&k5.2)
                ));
            }
            let sent = m.stub.take_log();
            assert!(
                sent.is_empty(),
                "cli/k2 {words:?} {env:?} sent {} requests",
                sent.len()
            );
        }
    }
    assert!(
        wrong.is_empty(),
        "{} runs are not the refusal:\n{}",
        wrong.len(),
        wrong
            .iter()
            .take(40)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

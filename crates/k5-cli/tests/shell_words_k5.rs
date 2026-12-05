//! K5's copy of the shell CLI says K5's words (0.47.0).
//!
//! Brand k5 ships the shell CLI as `scripts/build-cli.sh --brand k5`
//! writes it: the k5-bridge stand-in, then the brand's words
//! (`k2_brand::bridge::shell_words`: `K2` the product, `k2` the command,
//! where a person reads them). So whatever a K5 user meets of the shell, a
//! help page it prints or a line the k5 program hands it, says K5 and k5:
//! no `K2` or `k2` word is left that the rule would still change (the
//! exclusions stay: values such as `k2|standalone` or `k2:owner`, names a
//! program reads such as `~/.k2` or `K2_TOKEN`, hosts, the credits, and a
//! line about the move from K2 to K5).
//!
//! Every brand's suite runs it on K5's copy (built here, with K5's names),
//! so brand k2's suite holds it too. In a brand k5 build the k5 program's
//! own hand-offs are run as well. The bite: the same pages from brand k2's
//! copy (`cli/k2`, K2's words) fail the check, each one.
//!
//! Hermetic: `env -i` with a temp HOME holding a port and a token (so the
//! shell's connection gate lets a help page through), no daemon, no
//! network.

#![cfg(unix)]

mod common;

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_k5-cli");

/// The help pages and forms the shell answers itself, sampled across the
/// families the k5 program still hands to it or carries as captured pages.
const FORMS: &[&[&str]] = &[
    &["help"],
    &["help", "--advanced"],
    &["mail", "--help"],
    &["hostmail", "--help"],
    &["dns", "--help"],
    &["domain", "--help"],
    &["cert", "--help"],
    &["study"],
    &["study", "what"],
    &["study", "apps"],
    &["app", "--help"],
    &["compute", "--help"],
    &["vault", "--help"],
    &["connect", "--help"],
    &["tunnel", "--help"],
    &["sessions", "--help"],
    &["workspace", "--help"],
    &["agent", "--help"],
    &["hostchat", "--help"],
    &["voice", "--help"],
    &["thread", "--help"],
    &["msg", "--help"],
    &["inbox", "--help"],
    &["heartbeat", "--help"],
    &["skills", "--help"],
    &["users", "--help"],
    &["permission", "--help"],
    &["send-feedback", "--help"],
    &["help-deprecated"],
    &["who"],
    &["nosuchverb"],
];

struct Rig {
    dir: PathBuf,
}

impl Rig {
    fn new(tag: &str) -> Rig {
        let dir = std::env::temp_dir().join(format!("k5-shell-words-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // A port and a token in each brand's home (a fresh K5 machine's
        // ~/.k5, K2's ~/.k2), so the gate lets a help page through;
        // nothing listens on the port.
        for (user, home) in [("home5", ".k5"), ("home2", ".k2")] {
            let h = dir.join(user).join(home);
            std::fs::create_dir_all(&h).unwrap();
            std::fs::write(h.join("heartbeat.port"), "1\n").unwrap();
            std::fs::write(h.join("heartbeat.token"), "test-token\n").unwrap();
        }
        Rig { dir }
    }

    /// K5's copy of the shell CLI, built here with K5's names.
    fn k5_copy(&self) -> PathBuf {
        let out = self.dir.join("k5-copy");
        let run = Command::new("bash")
            .arg(common::cli_src().join("../../scripts/build-cli.sh"))
            .args(["--brand", "k5", "--out"])
            .arg(&out)
            .output()
            .expect("run scripts/build-cli.sh");
        assert!(
            run.status.success(),
            "build-cli --brand k5: {}",
            String::from_utf8_lossy(&run.stderr)
        );
        out
    }

    /// `program args`, hermetic; stdout and stderr together.
    fn run(&self, program: &Path, shell: bool, args: &[OsString], home: &Path) -> String {
        let mut cmd = if shell {
            let mut c = Command::new("bash");
            c.arg(program);
            c
        } else {
            Command::new(program)
        };
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").expect("a PATH"))
            .env("HOME", home)
            .args(args)
            .stdin(Stdio::null());
        let o = cmd.output().unwrap_or_else(|e| panic!("run {program:?} {args:?}: {e}"));
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn args(words: &[&str]) -> Vec<OsString> {
    words.iter().map(OsString::from).collect()
}

/// The lines of `text` with a `K2` or `k2` word K5's words would still
/// change: what a K5 user should never read.
fn leaks(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| k2_brand::bridge::shell_words(l, "K5", "k5") != *l)
        .map(str::to_string)
        .collect()
}

/// Every sampled page from K5's copy says K5's words; each one is a page
/// (it names the k5 command), not a one-line refusal.
#[test]
fn k5_s_shell_says_k5_s_words() {
    let rig = Rig::new("k5");
    let copy = rig.k5_copy();
    let home = rig.dir.join("home5");
    let mut bad = Vec::new();
    for form in FORMS {
        let out = rig.run(&copy, true, &args(form), &home);
        assert!(out.contains("k5 "), "{form:?}: not a page that names k5:\n{out}");
        for l in leaks(&out) {
            bad.push(format!("{form:?}: {l}"));
        }
    }
    assert!(bad.is_empty(), "K2 words in K5's shell:\n{}", bad.join("\n"));
}

/// In a brand k5 build, the k5 program's own hand-offs to its shell (an
/// unknown verb, a family line the shell still answers) say K5's words.
#[test]
fn k5_s_hand_offs_say_k5_s_words() {
    if k2_client::brand::BRAND_ID != "k5" {
        // Brand k2's program hands off to K2's own shell (its words are
        // K2's); K5's copy is checked above in every brand.
        return;
    }
    let rig = Rig::new("handoff");
    let home = rig.dir.join("home5");
    let forms = [
        vec![
            OsString::from("nosuchverb"),
            OsString::from_vec(b"x\xff".to_vec()),
        ],
        args(&["mail", "create", "x", "--help"]),
        args(&["nosuchverb"]),
    ];
    let mut bad = Vec::new();
    for form in &forms {
        let out = rig.run(Path::new(BIN), false, form, &home);
        assert!(out.contains("k5"), "{form:?}: {out}");
        for l in leaks(&out) {
            bad.push(format!("{form:?}: {l}"));
        }
    }
    assert!(bad.is_empty(), "K2 words in K5's hand-offs:\n{}", bad.join("\n"));
}

/// The bite: brand k2's copy (`cli/k2`, K2's own words) fails the check
/// on every sampled page.
#[test]
fn k2_s_shell_fails_the_check() {
    let rig = Rig::new("bite");
    let home = rig.dir.join("home2");
    let cli_k2 = common::cli_src().join("../k2");
    for form in FORMS {
        let out = rig.run(&cli_k2, true, &args(form), &home);
        assert!(
            !leaks(&out).is_empty(),
            "{form:?}: K2's own page passed the check:\n{out}"
        );
    }
}

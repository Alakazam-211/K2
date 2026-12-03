//! The shell's two gates on a line the binary would answer with a page
//! (a help, study or daily page, a composed page, the unknown command)
//! when the shell has no port or no token: `cli/src/cli-tools-policy.sh`,
//! from `_skip_conn_gate=0` to the connection gate.
//!
//! In the shell's order:
//!
//! 1. `_skip_conn_gate`: which lines skip the connection gate
//!    ([`conn_gate_skipped`], one rule per family, in the shell's words).
//!    In the middle of it, the air-gap refusal for the few lines that
//!    phone a hosted service ([`air_gap_line`]).
//! 2. The virtual desktop's guard: `NO_OWNER_FALLBACK` is `1` (`_envn`:
//!    the first of its names that is set and not empty), there is no
//!    token, and the line is no offline verb
//!    ([`crate::passport::is_offline`]): the refusal, exit 3.
//! 3. The connection gate: the line doesn't skip it and there is no port
//!    or no token: `Cannot connect`, exit 1.
//!
//! A page needs both a port and a token before the binary prints it
//! ([`crate::pages`]); without them the front used to hand the line to
//! the shell. Now it asks [`page_gate`] first: a gate that stops the line
//! is printed here, as the shell prints it, and only a line both gates
//! pass (a line that skips the connection gate) or an air-gapped one
//! still goes to the shell. Nothing is read from the owner token files
//! here: the prelude ([`crate::offline::prelude`]) never reads them when
//! the guard is on.
//!
//! `tests/front_gate_bash.rs` runs the shell's own text for these steps
//! against [`decide`] over one table of cases; a change to that text
//! fails [`tests::the_shell_text_is_the_one_ported`] until it is ported.

use crate::offline::{Env, Prelude};
use crate::prelude::Gate;
use std::ffi::OsString;

/// What the shell's gates do with a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A gate stops it: its lines and exit.
    Stop(Gate),
    /// Air-gap is on (or its setting can't be read) and the line phones a
    /// hosted service: the shell's refusal.
    AirGap,
    /// Both gates pass.
    Pass,
}

/// `"${n:-}"` for the 1-based `n`.
fn word<'a>(words: &[&'a str], n: usize) -> &'a str {
    words.get(n - 1).copied().unwrap_or("")
}

/// `for _a in "${@:from}"; do [ "$_a" = "--" ] && break; case "$_a" in
/// -h|--help) ... ;; esac; done`: a help flag at or after the 1-based
/// `from`, before the first bare `--` there.
fn help_from(words: &[&str], from: usize) -> bool {
    words
        .iter()
        .skip(from - 1)
        .take_while(|w| **w != "--")
        .any(|w| matches!(*w, "-h" | "--help"))
}

/// The same loop with no `--` in it (`publish`'s).
fn help_anywhere_from(words: &[&str], from: usize) -> bool {
    words
        .iter()
        .skip(from - 1)
        .any(|w| matches!(*w, "-h" | "--help"))
}

/// The shape most families share: `case "${2:-}" in ""|help|--help|-h)
/// skip ;; *) help_from 2 ;; esac`.
fn help_or_bare(words: &[&str]) -> bool {
    matches!(word(words, 2), "" | "help" | "--help" | "-h") || help_from(words, 2)
}

/// `_k2_update_form "${@:2}"`: `help`, `list`, `app` or `cli`.
fn update_form(words: &[&str]) -> &'static str {
    let rest = words.get(1..).unwrap_or_default();
    if rest
        .iter()
        .take_while(|w| **w != "--")
        .any(|w| matches!(*w, "-h" | "--help"))
    {
        return "help";
    }
    let mut form = "app";
    for w in rest {
        match *w {
            "--list" => return "list",
            "--app" => form = "app",
            "--cli" => form = "cli",
            _ => {}
        }
    }
    form
}

/// `_skip_conn_gate` for the command line `words` (the words after the
/// program's name), rule by rule in the shell's order.
pub fn conn_gate_skipped(words: &[&str]) -> bool {
    let (w1, w2, w3) = (word(words, 1), word(words, 2), word(words, 3));
    let mut skip = false;
    if w1 == "daemon" && (w2 == "install" || help_from(words, 2)) {
        skip = true;
    }
    if w1 == "update" && matches!(update_form(words), "help" | "app" | "list") {
        skip = true;
    }
    if w1 == "publish" {
        match w2 {
            "" | "help" | "--help" | "-h" | "status" => skip = true,
            "subdomain"
                if !matches!(
                    w3,
                    "claim"
                        | "unclaim"
                        | "create"
                        | "point"
                        | "target"
                        | "rm"
                        | "remove"
                        | "delete"
                ) =>
            {
                skip = true;
            }
            _ => {}
        }
        if help_anywhere_from(words, 2) {
            skip = true;
        }
    }
    if matches!(
        w1,
        "connect" | "remote" | "--schema" | "schema" | "study" | "explain"
    ) {
        skip = true;
    }
    if w1 == "capabilities" && help_from(words, 2) {
        skip = true;
    }
    if w1 == "compliance" && (matches!(w2, "" | "help") || help_from(words, 2)) {
        skip = true;
    }
    if w1 == "approve"
        && (matches!(
            w2,
            "" | "help" | "-h" | "--help" | "verify" | "show" | "key-id"
        ) || help_from(words, 2))
    {
        skip = true;
    }
    if w1 == "send-feedback" && matches!(w2, "" | "help" | "-h" | "--help") {
        skip = true;
    }
    if w1 == "postal"
        && (matches!(
            w2,
            "" | "help" | "-h" | "--help" | "send" | "route" | "adopt"
        ) || help_from(words, 2))
    {
        skip = true;
    }
    if w1 == "organization" && help_or_bare(words) {
        skip = true;
    }
    if w1 == "agent" {
        match w2 {
            "hire" if help_from(words, 3) => skip = true,
            "template" | "templates"
                if matches!(w3, "" | "help" | "--help" | "-h") || help_from(words, 3) =>
            {
                skip = true;
            }
            _ => {}
        }
    }
    if w1 == "zen" {
        match w2 {
            "" | "guide" | "help" | "--help" | "-h" => skip = true,
            "widget" | "widgets" => {
                if matches!(w3, "grant" | "allow" | "revoke" | "" | "help") || help_from(words, 2) {
                    skip = true;
                }
            }
            _ => {
                if help_from(words, 2) {
                    skip = true;
                }
            }
        }
    }
    if w1 == "ci" && help_or_bare(words) {
        skip = true;
    }
    if w1 == "setup"
        && words
            .iter()
            .skip(1)
            .take_while(|w| **w != "--")
            .any(|w| matches!(*w, "-h" | "--help" | "help"))
    {
        skip = true;
    }
    if w1 == "sidecar" && help_or_bare(words) {
        skip = true;
    }
    if w1 == "sessions" && w2 == "spawn" {
        skip = true;
    }
    if matches!(w1, "compute" | "sim") && help_or_bare(words) {
        skip = true;
    }
    if matches!(w1, "doc" | "docs") && (matches!(w2, "" | "help") || help_from(words, 2)) {
        skip = true;
    }
    if w1 == "changes" && (w2 == "help" || help_from(words, 2)) {
        skip = true;
    }
    if matches!(w1, "chat" | "voice" | "hostchat") && help_or_bare(words) {
        skip = true;
    }
    if w1 == "app" && matches!(w2, "recording" | "recordings") && help_from(words, 3) {
        skip = true;
    }
    if matches!(w1, "sources" | "source") && help_or_bare(words) {
        skip = true;
    }
    if w1 == "llm" {
        match w2 {
            "" | "help" | "--help" | "-h" => skip = true,
            "tokens" | "token" | "accounts" | "account"
                if matches!(w3, "" | "help" | "--help" | "-h") || help_from(words, 3) =>
            {
                skip = true;
            }
            _ => {}
        }
    }
    if w1 == "vault" && help_or_bare(words) {
        skip = true;
    }
    if w1 == "publish"
        && matches!(w2, "secret" | "secrets")
        && (matches!(w3, "" | "help" | "--help" | "-h") || help_from(words, 3))
    {
        skip = true;
    }
    if matches!(w1, "migrate" | "job" | "jobs" | "usage") && help_or_bare(words) {
        skip = true;
    }
    if w1 == "hooks" && (w2 == "emit" || help_from(words, 2)) {
        skip = true;
    }
    match w1 {
        "onboarding" | "reserve" | "release" | "read" | "reviews" | "trust-folders"
        | "glossary" | "sessions" | "notifications" | "notify"
            if help_from(words, 2) =>
        {
            skip = true;
        }
        "mail" if w2 == "create" && help_from(words, 3) => skip = true,
        _ => {}
    }
    if w1 == "checkin" {
        skip = true;
    }
    // 0.47.1: `sudo` bare, -h and --help (its first word only), and
    // `server-login`'s help and its `agents-nopasswd on` without --yes.
    if w1 == "sudo" && matches!(w2, "" | "-h" | "--help") {
        skip = true;
    }
    if w1 == "server-login" {
        if matches!(w2, "" | "help" | "-h" | "--help") || help_from(words, 2) {
            skip = true;
        }
        if w2 == "agents-nopasswd"
            && w3 == "on"
            && !words.iter().skip(3).any(|w| matches!(*w, "--yes" | "-y"))
        {
            skip = true;
        }
    }
    if matches!(w1, "tickets" | "feedback") && w2 == "template" {
        skip = true;
    }
    if w1 == "wiki" && w2 == "chat" && matches!(w3, "on" | "enable" | "true" | "1") {
        skip = true;
    }
    skip
}

/// The lines `_k2_refuse_if_airgap` checks, in the middle of the skip
/// rules: none of them with a help flag before a bare `--`.
pub fn air_gap_line(words: &[&str]) -> bool {
    if help_from(words, 1) {
        return false;
    }
    match (word(words, 1), word(words, 2), word(words, 3)) {
        ("connect", "login", _) => true,
        ("publish", "subdomain", w3) => !matches!(w3, "claim" | "unclaim"),
        ("daemon", "install", _) => true,
        ("tunnel", "enable", _) => true,
        _ => false,
    }
}

/// The gates for `args` (UTF-8 words; the front routes only such lines to
/// a page), the shell's `PORT` and `TOKEN` being set (`port`, `token`),
/// `no_owner` (`NO_OWNER_FALLBACK` is `1`) and `air_gapped` (the air-gap
/// state is not `off`).
pub fn decide(
    args: &[OsString],
    words: &[&str],
    no_owner: bool,
    port: bool,
    token: bool,
    air_gapped: bool,
) -> Verdict {
    let skip = conn_gate_skipped(words);
    if air_gapped && air_gap_line(words) {
        return Verdict::AirGap;
    }
    if no_owner && !token && !crate::passport::is_offline(args) {
        return Verdict::Stop(Gate::VirtualDesktop);
    }
    if !skip && !(port && token) {
        return Verdict::Stop(Gate::CannotConnect);
    }
    Verdict::Pass
}

/// `_envn NO_OWNER_FALLBACK` is `1` in `env`.
pub fn no_owner(env: &Env) -> bool {
    env.first(k2_client::env_names::NO_OWNER_FALLBACK)
        .is_some_and(crate::prelude::no_owner_on)
}

/// The gate that stops `args` before its page, for the prelude `p`: only
/// when the shell has no port or no token (with both, every page is the
/// page's own code). `None`: no gate stops it here (the caller hands it
/// to the shell, as before).
pub fn page_gate(args: &[OsString], p: &Prelude, env: &Env) -> Option<Gate> {
    if p.port && p.token {
        return None;
    }
    let words: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let air_gapped =
        || crate::airgap::state(env).is_none_or(|(s, _)| s != crate::airgap::State::Off);
    let air = air_gap_line(&words) && air_gapped();
    match decide(args, &words, no_owner(env), p.port, p.token, air) {
        Verdict::Stop(g) => Some(g),
        Verdict::AirGap | Verdict::Pass => None,
    }
}

/// Whether the shell's gates pass `args` with these settings: no gate
/// stops it ([`decide`]). A help line a family prints itself once both
/// gates pass (one that skips the connection gate: `hostchat media
/// --help`, `approve verify --help`) is the family's then, not the
/// shell's.
pub fn passes(args: &[OsString], s: &crate::daemon::Settings) -> bool {
    let Some(words) = args.iter().map(|a| a.to_str()).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let port = s.port_text.as_deref().is_some_and(|p| !p.is_empty());
    let token = s.auth != crate::transport::Auth::None;
    !air_gap_line(&words)
        && decide(args, &words, s.no_owner_fallback, port, token, false) == Verdict::Pass
}

/// [`tests::the_shell_text_is_the_one_ported`]'s hash of the ported text.
#[cfg(test)]
const PORTED_HASH: u64 = 0x931d_3220_3329_dc90;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn policy() -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/cli-tools-policy.sh");
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
    }

    /// The shell's text this module ports: from `_skip_conn_gate=0` to
    /// the end of the connection gate.
    pub fn ported_text() -> String {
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

    /// FNV-1a, 64 bits.
    fn fnv(text: &str) -> u64 {
        text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
    }

    /// The text [`conn_gate_skipped`], [`air_gap_line`] and [`decide`]
    /// were ported from. A change to it fails here: port the change, run
    /// `tests/front_gate_bash.rs` (which runs the new text against the
    /// port), then set the new hash.
    #[test]
    fn the_shell_text_is_the_one_ported() {
        let text = ported_text();
        assert_eq!(
            fnv(&text),
            PORTED_HASH,
            "cli-tools-policy.sh's gates changed since front_gate.rs was ported ({} bytes, hash {:#x}): port the change, run tests/front_gate_bash.rs (the table against the new bash text) before merging, then set PORTED_HASH; the change gets a security review with its branch",
            text.len(),
            fnv(&text)
        );
    }

    fn os(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_guard_comes_before_the_connection_gate() {
        let line = ["agents", "create"];
        assert_eq!(
            decide(&os(&line), &line, true, true, false, false),
            Verdict::Stop(Gate::VirtualDesktop)
        );
        // An offline line passes the guard: the connection gate is next.
        let line = ["msg", "--help"];
        assert_eq!(
            decide(&os(&line), &line, true, true, false, false),
            Verdict::Stop(Gate::CannotConnect)
        );
        // A line that skips the connection gate passes both.
        let line = ["hostchat", "media", "--help"];
        assert_eq!(
            decide(&os(&line), &line, true, true, false, false),
            Verdict::Pass
        );
        // A token passes the guard.
        let line = ["agents", "create"];
        assert_eq!(
            decide(&os(&line), &line, true, false, true, false),
            Verdict::Stop(Gate::CannotConnect)
        );
        assert_eq!(
            decide(&os(&line), &line, true, true, true, false),
            Verdict::Pass
        );
    }

    #[test]
    fn only_a_one_turns_the_guard_on() {
        for (v, on) in [
            ("1", true),
            ("0", false),
            ("", false),
            ("yes", false),
            ("true", false),
            (" 1", false),
            ("1 ", false),
            // `$( )` drops the newlines at the end, nothing else.
            ("1\n", true),
            ("1\n\n", true),
            ("\n1", false),
            ("1 \n", false),
            ("\n", false),
        ] {
            let env = Env::of(&[("K2_NO_OWNER_FALLBACK", v)]);
            assert_eq!(no_owner(&env), on, "{v:?}");
        }
        // The first name set and not empty wins (`_envn`).
        let env = Env::of(&[("K5_NO_OWNER_FALLBACK", ""), ("K2_NO_OWNER_FALLBACK", "1")]);
        assert!(no_owner(&env));
        let env = Env::of(&[("K5_NO_OWNER_FALLBACK", "0"), ("K2_NO_OWNER_FALLBACK", "1")]);
        assert!(!no_owner(&env));
    }
}

use super::send::{self, address, is_postal, parse, Address, Msg, Parsed};
use super::send_once::{self, Soft};
use super::{verify, who};
use crate::exit::Exit;
use crate::out::json::{self, Value};
use k2_client::brand::{CLI_NAME, PRODUCT_NAME};

fn source(file: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../cli/src")
        .join(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// A text of ours as the shell spells it: the brand's names as the
/// shell's default brand has them.
fn as_shell(text: &str) -> String {
    text.replace(&format!("{CLI_NAME} "), "k2 ")
        .replace(&format!("'{CLI_NAME} "), "'k2 ")
        .replace(&format!("{PRODUCT_NAME}'s"), "K2's")
        .replace(&format!("({PRODUCT_NAME} "), "(K2 ")
        .replace(&format!(": {PRODUCT_NAME} "), ": K2 ")
        .replace(&format!("note: {PRODUCT_NAME} "), "note: K2 ")
}

fn pinned(file: &str, line: &str) {
    let text = source(file);
    let want = as_shell(line);
    assert!(text.contains(&want), "{file} no longer has {want:?}");
}

#[test]
fn the_shell_s_lines() {
    let staging = "msg-whoami-done.sh";
    for line in [
        send::IDEM_USAGE,
        send::SESSION_USAGE,
        send::SUMMARY_USAGE,
        send::SECRET_USAGE,
        send::SESSION_ONE_WORD,
        send::SESSION_SECRET,
    ] {
        pinned(
            staging,
            &format!("echo \"{}\" >&2", line.replace('"', "\\\"")),
        );
    }
    pinned(
        staging,
        r#"echo "Error: unknown flag '$1' (try 'k2 msg --help')" >&2"#,
    );
    assert_eq!(
        as_shell(&send::unknown_flag("-x")),
        "Error: unknown flag '-x' (try 'k2 msg --help')\n"
    );
    pinned(staging, r#"echo "Error: workspace required" >&2"#);
    pinned(
        staging,
        r#"echo "Usage: k2 msg <workspace> \"text\" [--from <name>] [--command \"<text>\"]" >&2"#,
    );
    pinned(
        staging,
        r#"echo "       Run 'k2 msg --help' for full reference." >&2"#,
    );
    pinned(staging, r#"echo "Error: message text required" >&2"#);
    pinned(
        staging,
        r#"echo "hint: this message is $n characters with no --summary. Add --summary \"one line: what you need or what you did\" so people can scan it (K2 uses its first line otherwise)." >&2"#,
    );
    pinned(
        staging,
        r#"echo "k2 msg: '${target}' looks like federation wire form (<fp>::<workspace>::<agent>)." >&2"#,
    );
    pinned(
        staging,
        r#"echo "  For agents use the user form:  k2 msg <agent>::<host> \"text\"" >&2"#,
    );
    pinned(
        staging,
        r#"echo "  Wire form is for:              k2 fed send <fp>::<ws>::<agent> \"text\"" >&2"#,
    );
    pinned(
        staging,
        r#"response=$(_k2_idem_send cli_post_form "/cli/workspace/msg" "$params")"#,
    );
    // The woke and reopened notes and the gate's JSON line go nowhere.
    let msg = source(staging);
    assert!(msg.contains("        sys.stderr.write(\"note: reopened a past conversation as %s; your message is its first turn. Reply arrives as [from %s].\\n\" % (d.get(\"addr\"), d.get(\"addr\")))\nexcept Exception:\n    pass' 2>/dev/null"));
    assert!(msg.contains("except Exception:\n    print(2)\n' 2>/dev/null)"));
    let inbox = source("msg-inbox.sh");
    assert!(inbox.contains(&format!(
        "cat >&2 <<'EOF'\n{}EOF\n    exit 2",
        as_shell(send::BARE_INBOX)
    )));
    pinned(
        "msg-inbox-staging.sh",
        &format!("echo \"{}\" >&2\n        exit 2", send::BOTH_INBOX),
    );
    let dep = source("deprecation.sh");
    assert!(dep.contains("Error: '$old_verb' is no longer supported.\n\nUse instead:\n  $new_form\n\nRun 'k2 help-deprecated' for the full map of retired verbs.\nEOF\n    exit 1"));
    assert_eq!(
        as_shell(send::AGENT_RETIRED),
        "Error: 'k2 msg --agent <name>' is no longer supported.\n\nUse instead:\n  k2 msg <workspace> \"text\"  (workspace-implicit; pass a workspace name/path)\n\nRun 'k2 help-deprecated' for the full map of retired verbs.\n"
    );
    pinned(
        staging,
        r#"fail_deprecated "k2 msg --agent <name>" "k2 msg <workspace> \"text\"  (workspace-implicit; pass a workspace name/path)" ;;"#,
    );
}

#[test]
fn the_send_once_lines() {
    let cell = source("cell-socket.sh");
    assert!(cell.contains(&format!("echo \"{}\" >&2", send_once::KEY_USAGE)));
    assert_eq!(
        as_shell(&send_once::once_line("/cli/workspace/msg", 3)),
        "Error: K2's server didn't answer /cli/workspace/msg (3 s). It may have been delivered; check before resending (this server doesn't say it drops a repeated send, so k2 didn't try again)."
    );
    assert!(cell.contains(r#"echo "Error: K2's server didn't answer ${endpoint} ($((SECONDS - t0)) s). It may have been delivered; check before resending (this server doesn't say it drops a repeated send, so k2 didn't try again)." >&2"#));
    assert_eq!(
        as_shell(&send_once::tries_line("/e", 3, 2, "kkkkkkkk")),
        "Error: K2's server didn't answer /e (3 tries, 2 s); it may have been delivered. It is safe to run the same command again with --idempotency-key kkkkkkkk: K2 delivers one key once."
    );
    assert!(cell.contains(r#"echo "Error: K2's server didn't answer ${endpoint} (${n} tries, $((SECONDS - t0)) s); it may have been delivered. It is safe to run the same command again with --idempotency-key ${_K2_IDEM_KEY}: K2 delivers one key once." >&2"#));
    let note = send_once::replay_note(br#"{"replayed":true}"#).unwrap();
    assert!(cell.contains(&format!("echo \"{}\" >&2 ;;", as_shell(&note))));
    assert!(cell
        .contains(r#"local endpoint="$2" tries="${_K2_IDEM_TRIES:-3}" n=1 out rc t0="$SECONDS""#));
    assert!(cell.contains(r#"case "$rc" in 28|52|56) return 0 ;; esac"#));
    assert!(cell.contains(r#"[[ "$out" == *'"code":"in_progress"'* ]] && return 0"#));
}

#[test]
fn the_post_time_limit() {
    use std::ffi::OsStr;
    use std::time::Duration;
    let t = |v: &str| super::post_max_time(Some(OsStr::new(v)));
    assert_eq!(super::post_max_time(None), Some(None));
    assert_eq!(t(""), Some(None));
    assert_eq!(t("1"), Some(Some(Duration::from_secs(1))));
    assert_eq!(t("0.5"), Some(Some(Duration::from_millis(500))));
    assert_eq!(t("0"), Some(Some(Duration::from_secs(u64::from(u32::MAX)))));
    for odd in ["x", "1e2", "-1", "1.2.3", ".", " 1"] {
        assert_eq!(t(odd), None, "{odd}");
    }
    let policy = source("cli-tools-policy.sh");
    assert!(policy.contains(r#"--connect-timeout 5 --max-time "${_K2_POST_MAX_TIME:-30}" \"#));
}

#[test]
fn keys_and_tries() {
    for ok in ["abcdefgh", "A-_9a-_9", "x".repeat(64).as_str()] {
        assert!(send_once::valid(ok), "{ok}");
    }
    for bad in [
        "",
        "abcdefg",
        "abc defgh",
        "abcdefgh!",
        "x".repeat(65).as_str(),
        "ééééé",
    ] {
        assert!(!send_once::valid(bad), "{bad}");
    }
    let k = send_once::uuid4();
    let b = k.as_bytes();
    assert_eq!(k.len(), 36, "{k}");
    assert_eq!((b[8], b[13], b[18], b[23]), (b'-', b'-', b'-', b'-'), "{k}");
    assert_eq!(b[14], b'4', "{k}");
    assert!(matches!(b[19], b'8' | b'9' | b'a' | b'b'), "{k}");
    assert!(send_once::valid(&k));
    assert_ne!(send_once::uuid4(), send_once::uuid4());
    assert_eq!(send_once::tries(None), 3);
    assert_eq!(send_once::tries(Some("")), 3);
    assert_eq!(send_once::tries(Some("0")), 3);
    assert_eq!(send_once::tries(Some("x")), 3);
    assert_eq!(send_once::tries(Some("-1")), 3);
    assert_eq!(send_once::tries(Some("00")), 0);
    assert_eq!(send_once::tries(Some("5")), 5);
    let soft = |out: &[u8], rc| Soft {
        out: out.to_vec(),
        rc,
    };
    for s in [
        soft(b"", 0),
        soft(b"", 28),
        soft(b"", 52),
        soft(b"x", 56),
        soft(br#"{"error":{"code":"in_progress"}}"#, 0),
    ] {
        assert!(send_once::unanswered(&s), "{s:?}");
    }
    for s in [soft(b"{}", 0), soft(b"", 7), soft(b"", 1), soft(b"", 76)] {
        assert!(!send_once::unanswered(&s), "{s:?}");
    }
}

fn sends(words: &[&str]) -> Msg {
    match parse(words) {
        Parsed::Send(m) => m,
        other => panic!("{words:?}: {other:?}"),
    }
}

fn stops(words: &[&str]) -> (String, Exit) {
    match parse(words) {
        Parsed::Stop(t, e) => (t, e),
        other => panic!("{words:?}: {other:?}"),
    }
}

#[test]
fn the_words() {
    let m = sends(&["ws", "hello"]);
    assert_eq!(
        (m.target.as_str(), m.text.as_str(), m.wake),
        ("ws", "hello", true)
    );
    let m = sends(&[
        "ws",
        "a",
        "b",
        "--no-wake",
        "--from",
        "me",
        "--command",
        "/x",
    ]);
    assert_eq!(
        (m.text.as_str(), m.wake, m.from.as_str(), m.command.as_str()),
        ("b", false, "me", "/x")
    );
    let m = sends(&["", "ws", "t"]);
    assert_eq!((m.target.as_str(), m.text.as_str()), ("ws", "t"));
    let m = sends(&["--session", "s1", "only text"]);
    assert_eq!(
        (m.target.as_str(), m.text.as_str(), m.session.as_str()),
        ("", "only text", "s1")
    );
    let m = sends(&["--summary", "", "ws", "t", "--idempotency-key", "abcdefgh"]);
    assert_eq!((m.summary.as_str(), m.idem_key.as_str()), ("", "abcdefgh"));
    // Not hosts: local.
    for t in ["a::b", "agent@", "::x.y"] {
        assert_eq!(sends(&[t, "t"]).target, t);
    }
    assert_eq!(sends(&["a::b::c", "t"]).target, "a::b::c");

    assert_eq!(stops(&["--idempotency-key"]).1, Exit::Usage);
    assert_eq!(stops(&["--idempotency-key", ""]).1, Exit::Usage);
    assert_eq!(
        stops(&["--session"]).0,
        format!("{}\n", send::SESSION_USAGE)
    );
    assert_eq!(
        stops(&["ws", "--summary"]).0,
        format!("{}\n", send::SUMMARY_USAGE)
    );
    assert_eq!(
        stops(&["--secret", ""]).0,
        format!("{}\n", send::SECRET_USAGE)
    );
    assert_eq!(
        stops(&["ws", "--bogus", "--from"]),
        (send::unknown_flag("--bogus"), Exit::Error)
    );
    assert_eq!(stops(&["ws", "-"]).0, send::unknown_flag("-"));
    assert_eq!(
        stops(&["--agent", "x"]),
        (send::AGENT_RETIRED.to_string(), Exit::Error)
    );
    assert_eq!(stops(&[]), (send::no_target(), Exit::Error));
    assert_eq!(stops(&["--no-wake", ""]), (send::no_target(), Exit::Error));
    assert_eq!(stops(&["ws"]), (send::no_text(), Exit::Error));
    assert_eq!(stops(&["ws", ""]), (send::no_text(), Exit::Error));
    assert_eq!(
        stops(&["--session", "s", "a", "b"]).0,
        format!("{}\n", send::SESSION_ONE_WORD)
    );
    assert_eq!(stops(&["--session", "s"]), (send::no_text(), Exit::Error));
    let long = "x".repeat(601);
    let words = ["--session", "s", long.as_str(), "--secret", "N"];
    let (text, exit) = stops(&words);
    assert_eq!(exit, Exit::Usage);
    assert!(
        text.starts_with("hint: this message is 601 characters"),
        "{text}"
    );
    assert!(text.ends_with(&format!("\n{}\n", send::SESSION_SECRET)));
    assert_eq!(
        stops(&["ws", "--inbox"]),
        (send::BARE_INBOX.to_string(), Exit::Usage)
    );
    assert_eq!(
        stops(&["ws", "--inbox", "--inbox-silent", "--inbox-wake"]).0,
        format!("{}\n", send::BOTH_INBOX)
    );

    for shell in [&["--help"][..], &["ws", "t", "-h"]] {
        assert_eq!(parse(shell), Parsed::Shell, "{shell:?}");
    }
    // `--secret --stdin`: the vault's handoff now reads the value typed
    // in itself, so it is a handoff too.
    assert!(
        matches!(parse(&["ws", "t", "--secret", "--stdin"]), Parsed::Secret(_, ref n) if n == "--stdin"),
        "--secret --stdin is the handoff"
    );
    // The tray forms: the module's own words.
    for (words, mode) in [
        (&["ws", "--inbox-silent", "f"][..], "silent"),
        (&["ws", "f", "--inbox-wake"], "wake"),
    ] {
        let Parsed::Tray(f) = parse(words) else {
            panic!("{words:?} is a tray form");
        };
        assert_eq!(
            (f.target.as_str(), f.mode.as_str(), f.positional.as_slice()),
            ("ws", mode, &["f".to_string()][..])
        );
    }
    // `--secret NAME`: the handoff, with the text as its note.
    let Parsed::Secret(m, name) = parse(&["ws", "t", "--secret", "N", "--summary", "s"]) else {
        panic!("--secret is the handoff");
    };
    assert_eq!(name, "N");
    assert_eq!(
        send::handoff_words(&m, &name),
        ["N", "--to", "ws", "--note", "t", "--via", "msg"]
    );
    assert_eq!(m.summary, "s");
    // The shell's own call, word for word.
    let call = r#"_vault_handoff send "$secret_name" --to "$target" --note "$text" --via msg"#;
    assert!(source("msg-whoami-done.sh").contains(call));
    // A value flag as the last word: the shell's `_need_value` line, exit 2.
    for flag in ["--from", "--command", "--wake-timeout", "--via"] {
        assert_eq!(
            stops(&["ws", "t", flag]),
            (send::needs_value(flag), Exit::Usage)
        );
        assert_eq!(
            send::needs_value(flag),
            format!("Error: {flag} takes a value\n")
        );
    }
    let staging = source("msg-whoami-done.sh");
    for line in [
        r#"--from) _need_value "$@"; explicit_from="$2"; shift 2 ;;"#,
        r#"--command) _need_value "$@"; explicit_command="$2"; shift 2 ;;"#,
        r#"wake_timeout="$2"; shift 2 ;;"#,
        r#"explicit_via="$2"; shift 2 ;;"#,
    ] {
        assert!(staging.contains(line), "{line}");
    }
}

#[test]
fn postal_mail() {
    use super::postal::{self, Mail};
    let mail = |to: &str, text: &str, wake: bool, json: bool| {
        Parsed::Postal(Mail {
            to: to.into(),
            text: text.into(),
            wake,
            json,
        })
    };
    assert_eq!(
        parse(&["a::label.postal.bot", "t"]),
        mail("a::label.postal.bot", "t", true, false)
    );
    assert_eq!(
        parse(&[
            "--no-wake",
            "A_b::my-label.Postal.Bot",
            "one",
            "",
            "two",
            "--json",
            "--wake"
        ]),
        mail("A_b::my-label.Postal.Bot", "one  two", false, true)
    );
    assert_eq!(
        parse(&["a::abc.postal.bot", "", "t"]),
        mail("a::abc.postal.bot", "t", true, false)
    );
    let to = "a::abc.postal.bot";
    assert_eq!(
        parse(&[to]),
        Parsed::Stop(format!("{}\n", postal::usage(to)), Exit::Usage)
    );
    assert_eq!(
        parse(&[to, "t", "--from", "x"]),
        Parsed::Stop(format!("{}\n", postal::k2_only("--from", to)), Exit::Usage)
    );
    assert_eq!(
        parse(&[to, "t", "-q"]),
        Parsed::Stop(format!("{}\n", postal::unknown_flag("-q")), Exit::Usage)
    );
    // The first word that is no flag decides, even a flag's value.
    assert_eq!(
        parse(&["--from", to, "ws", "t"]),
        Parsed::Stop(format!("{}\n", postal::k2_only("--from", to)), Exit::Usage)
    );
    // A value flag first: msg's own loop reads the address. A flag Postal
    // mail can't honour is refused with the address-first form's line,
    // never dropped.
    let same = |flag_first: &[&str], address_first: &[&str]| {
        let got = parse(flag_first);
        assert!(
            matches!(got, Parsed::Stop(_, Exit::Usage)),
            "{flag_first:?}: {got:?}"
        );
        assert_eq!(got, parse(address_first), "{flag_first:?}");
    };
    same(&["--from", "me", to, "hi"], &[to, "hi", "--from", "me"]);
    same(&["--summary", "s", to, "hi"], &[to, "hi", "--summary", "s"]);
    same(
        &["--no-wake", "--from", "me", to, "hi"],
        &[to, "hi", "--no-wake", "--from", "me"],
    );
    same(
        &["--idempotency-key", "abcdefgh", to, "hi"],
        &[to, "hi", "--idempotency-key", "abcdefgh"],
    );
    same(&["--secret", "K", to, "hi"], &[to, "hi", "--secret", "K"]);
    same(&["--from", "me", to], &[to, "--from", "me"]);
    assert_eq!(
        parse(&["--summary", "s", to, "hi"]),
        Parsed::Stop(
            format!("{}\n", postal::k2_only("--summary", to)),
            Exit::Usage
        )
    );
    assert_eq!(
        parse(&["--secret", "K", to, "hi"]),
        Parsed::Stop(
            format!("{}\n", postal::unknown_flag("--secret")),
            Exit::Usage
        )
    );
    // The flags it can honour, then the text as it is.
    assert_eq!(
        postal::after_loop(to, &["--wake", "--no-wake"], "-x"),
        Ok(Mail {
            to: to.into(),
            text: "-x".into(),
            wake: false,
            json: false,
        })
    );
    assert_eq!(
        postal::after_loop(to, &["--wake"], ""),
        Err(postal::usage(to))
    );
    let src = source("remote-target.sh");
    for line in [
        r#"echo "k2 msg: $1 is for messages to agents on this server; Postal mail to $to takes only the text, --no-wake and --json." >&2"#,
        r#"-*) echo "k2 msg: unknown flag '$1' for Postal mail (k2 msg --help)" >&2; exit 2 ;;"#,
        r#"echo "Usage: k2 msg $to \"text\" [--no-wake] [--json]" >&2"#,
        "--summary|--wake-timeout|--session|--inbox|--inbox-wake|--inbox-silent|--signal|--command|--from|--via)",
    ] {
        assert!(src.contains(line), "{line}");
    }
    assert_eq!(
        as_shell(&postal::usage("A")),
        "Usage: k2 msg A \"text\" [--no-wake] [--json]"
    );
    let m = Mail {
        to: "a::b.postal.bot".into(),
        text: "hé".into(),
        wake: false,
        json: false,
    };
    assert_eq!(
        postal::body("/w", &m),
        r#"{"workspace": "/w", "to": "a::b.postal.bot", "text": "h\u00e9", "wake": false}"#
    );

    let r = postal::reader(
        br#"{"status":"delivered","to":"a::b.postal.bot","badge":"B","deliveryId":"m_1"}"#,
        false,
        false,
    );
    assert_eq!(
        as_shell(&r.stdout),
        "Postal mail to a::b.postal.bot: delivered\nBadge:    B\nRecord:   m_1 (k2 msg verify m_1)\nTheir server stored it.\n"
    );
    assert_eq!(r.exit, Exit::Ok);
    let r = postal::reader(
        br#"{"status":"failed","to":"x","reason":"gone"}"#,
        false,
        false,
    );
    assert_eq!(
        (r.stdout.as_str(), r.exit),
        ("Not sent to x: failed (gone)\n", Exit::Error)
    );
    let r = postal::reader(br#"{"status":"queued"}"#, false, false);
    assert_eq!(
        r.stdout,
        "Postal mail to None: queued\nQueued on this server; it goes out at the next try.\n"
    );
    let r = postal::reader(
        r#"{"asked":true,"card":"c1","waiting":true,"hint":"ßee"}"#.as_bytes(),
        false,
        false,
    );
    assert_eq!(
        (r.stdout.as_str(), r.exit),
        (
            "Asked: a card is on your person's Thread (c1), waiting already.\nSSee.\n",
            Exit::Usage
        )
    );
    let r = postal::reader(
        br#"{"error":{"code":"postal_not_friends","hint":"ask first"}}"#,
        false,
        false,
    );
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        ("Error: postal_not_friends: ask first\n", Exit::Refused)
    );
    let r = postal::reader(
        br#"{"error":{"code":"too_large","hint":"h"}}"#,
        false,
        false,
    );
    assert_eq!(r.exit, Exit::Usage);
    let r = postal::reader(br#"{"status":"held"}"#, true, false);
    assert_eq!(r.stdout, "{\n  \"status\": \"held\"\n}\n");
    let r = postal::reader(br#"{"workspace":"x"}"#, false, false);
    let want = format!(
        "line {}, in <module>\nAttributeError: 'str' object has no attribute 'get'\n",
        postal::line::WORKSPACE
    );
    assert!(r.stderr.ends_with(&want), "{}", r.stderr);
}

/// In a session (`PS`), a person's step ends with where a person takes
/// it, unless the daemon's hint already says; outside a session it never
/// does. Each line number names the line of `_postal_print`'s Python.
/// A bare `--` ends the flags (the shell's 99123b0514 and 70eb148ba6):
/// the words after it are the address and the text as typed.
#[test]
fn text_after_dashdash_is_sent_as_typed() {
    use super::postal::{self, Mail};
    let to = "ops::beta.postal.bot";
    let mail = |text: &str, wake: bool, json: bool| {
        Parsed::Postal(Mail {
            to: to.into(),
            text: text.into(),
            wake,
            json,
        })
    };
    assert_eq!(parse(&["--", to, "-x"]), mail("-x", true, false));
    assert_eq!(
        parse(&["--no-wake", "--json", "--", to, "-x", "--y"]),
        mail("-x --y", false, true)
    );
    assert_eq!(
        parse(&[to, "--no-wake", "--", "-x"]),
        mail("-x", false, false)
    );
    assert_eq!(
        parse(&["--", to]),
        Parsed::Stop(format!("{}\n", postal::usage(to)), Exit::Usage)
    );
    // A flag Postal mail can't honour before the `--` is still refused,
    // flag first or address first.
    let refused = Parsed::Stop(format!("{}\n", postal::k2_only("--from", to)), Exit::Usage);
    assert_eq!(parse(&["--from", "me", to, "--", "-x"]), refused);
    assert_eq!(parse(&[to, "--from", "me", "--", "-x"]), refused);
    // A local address: the last word after `--` is the text.
    match parse(&["--from", "me", "--", "ws", "-x"]) {
        Parsed::Send(m) => {
            assert_eq!(
                (m.target.as_str(), m.text.as_str(), m.from.as_str()),
                ("ws", "-x", "me")
            );
        }
        other => panic!("{other:?}"),
    }
    match parse(&["ws", "--", "--signal", "--inbox"]) {
        Parsed::Send(m) => assert_eq!((m.target.as_str(), m.text.as_str()), ("ws", "--inbox")),
        other => panic!("{other:?}"),
    }
    // A tray or signal line with a `--` in it is the shell's.
    assert_eq!(parse(&["ws", "--signal", "k", "--", "x"]), Parsed::Shell);
}

#[test]
fn postal_mail_in_a_session() {
    use super::postal;
    use crate::families::postal::PERSON_LINE;
    let owner = br#"{"error":{"code":"owner_only","hint":"only the owner"}}"#;
    let r = postal::reader(owner, false, true);
    assert_eq!(
        (r.stderr, r.exit),
        (
            format!("Error: owner_only: only the owner\n{PERSON_LINE}\n"),
            Exit::Refused
        )
    );
    let r = postal::reader(owner, false, false);
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        ("Error: owner_only: only the owner\n", Exit::Refused)
    );
    let people = br#"{"error":{"code":"postal_people_only","hint":"a person"}}"#;
    let r = postal::reader(people, false, true);
    let want = format!("Error: postal_people_only: a person\n{PERSON_LINE}\n");
    assert_eq!(r.stderr, want);
    for says in [
        r#"{"error":{"code":"owner_only","hint":"open the Postal tab"}}"#,
        r#"{"error":{"code":"owner_only","hint":"in Settings"}}"#,
        r#"{"error":{"code":"owner_only","hint":["Settings"]}}"#,
        r#"{"error":{"code":"postal_not_friends","hint":"ask first"}}"#,
        r#"{"error":"owner_only"}"#,
    ] {
        let r = postal::reader(says.as_bytes(), false, true);
        assert!(!r.stderr.contains(PERSON_LINE), "{says}: {}", r.stderr);
    }
    // A hint Python can't look in: the error line, then its traceback.
    let r = postal::reader(br#"{"error":{"code":"owner_only","hint":5}}"#, false, true);
    let want = format!(
        "Error: owner_only: 5\nTraceback (most recent call last):\n  File \"<string>\", line {}, in <module>\nTypeError: argument of type 'int' is not iterable\n",
        postal::line::PERSON
    );
    assert_eq!((r.stderr, r.exit), (want, Exit::Error));
    // A code that is a list: the error line raises before the check.
    let r = postal::reader(br#"{"error":{"code":["owner_only"]}}"#, false, true);
    let want = format!(
        "line {}, in <module>\nTypeError: can only concatenate list (not \"str\") to list\n",
        postal::line::ERROR
    );
    assert!(r.stderr.ends_with(&want), "{}", r.stderr);
    // An empty list: no prefix, the check passes it by, the map raises.
    let r = postal::reader(br#"{"error":{"code":[],"hint":"h"}}"#, false, true);
    let want = format!(
        "Error: h\nTraceback (most recent call last):\n  File \"<string>\", line {}, in <module>\nTypeError: unhashable type: 'list'\n",
        postal::line::EXIT
    );
    assert_eq!(r.stderr, want);
    let r = postal::reader(b"[]", false, true);
    let want = format!(
        "line {}, in <module>\nAttributeError: 'list' object has no attribute 'get'\n",
        postal::line::ASKED
    );
    assert!(r.stderr.ends_with(&want), "{}", r.stderr);
    // The lines, as the shell's Python has them.
    let src = source("postal.sh");
    let body = src
        .split_once("_postal_print() {\n")
        .expect("_postal_print")
        .1;
    let py = body.split_once("python3 -c '").expect("its python").1;
    let at = |n: u32| py.lines().nth(n as usize - 1).expect("the line").trim();
    for (n, starts) in [
        (postal::line::ERROR, r#"print("Error: %s%s""#),
        (postal::line::PERSON, r#"if os.environ.get("PS")"#),
        (postal::line::EXIT, "sys.exit(3 if code in perm"),
        (postal::line::ASKED, r#"if d.get("asked"):"#),
        (postal::line::CARD, r#"print("Asked: a card"#),
        (postal::line::HINT, r#"hint = d.get("hint") or"#),
        (postal::line::CAPITAL, "print(hint[0].upper()"),
        (postal::line::HANDLE, r#"h = d.get("handle")"#),
        (postal::line::WORKSPACE, r#"ws = (d.get("workspace")"#),
        (postal::line::STATUS, r#"st = d.get("status")"#),
        (postal::line::SENT, r#"print("%s to %s: %s%s""#),
        (postal::line::BADGE, r#"if d.get("badge"):"#),
        (postal::line::RECORD, r#"if d.get("deliveryId"):"#),
        (postal::line::QUEUED, r#"if st == "queued":"#),
    ] {
        assert!(at(n).starts_with(starts), "line {n}: {}", at(n));
    }
    // Every code in the shell's refusal tuple is exit 3, and every code in
    // its map is that map's exit, as the shell's lines name them.
    let perm = at(postal::line::EXIT - 1)
        .strip_prefix("perm = (")
        .and_then(|l| l.strip_suffix(')'))
        .expect("the perm tuple");
    let map = at(postal::line::EXIT)
        .split_once("else {")
        .and_then(|(_, m)| m.split_once("}.get(code, 1))"))
        .expect("the exit map")
        .0;
    let quoted = |t: &str| t.trim().trim_matches('"').to_string();
    let mut rows: Vec<(String, Exit)> = perm
        .split(", ")
        .map(|c| (quoted(c), Exit::Refused))
        .collect();
    for pair in map.split(", ") {
        let (code, n) = pair.split_once(": ").expect("code: exit");
        rows.push((quoted(code), Exit::from_curl(n.parse().expect("a number"))));
    }
    assert!(rows.iter().any(|(c, _)| c == "postal_cant_accept"));
    assert!(rows.iter().any(|(c, _)| c == "postal_link_lost"));
    for (code, exit) in rows {
        let body = format!(r#"{{"error":{{"code":"{code}","hint":"h"}}}}"#);
        let r = postal::reader(body.as_bytes(), false, false);
        assert_eq!(
            (r.stderr, r.exit),
            (format!("Error: {code}: h\n"), exit),
            "{code}"
        );
    }
    // A workspace that isn't an object raises on its line.
    let r = postal::reader(br#"{"workspace":5}"#, false, false);
    let want = format!(
        "line {}, in <module>\nAttributeError: 'int' object has no attribute 'get'\n",
        postal::line::WORKSPACE
    );
    assert!(r.stderr.ends_with(&want), "{}", r.stderr);
}

#[test]
fn addresses() {
    assert!(is_postal("a::abc.postal.bot"));
    assert!(is_postal("A-1_::a-b.POSTAL.bot"));
    assert!(is_postal("a::z3.postal.bot"), "z3 is a live label");
    assert!(is_postal("Rae::Lab1.ZZ9.postal.bot"), "a partner brand's address is Postal mail, not a server");
    assert!(!is_postal("rae::lab1.k5.postal.bot"), "a reserved code");
    for not in [
        "::abc.postal.bot",
        "-a::abc.postal.bot",
        "a::acme.postal.bot",
        "a::123.postal.bot",
        "a::a--b.postal.bot",
        "a::turn-x.postal.bot",
        "a::-bc.postal.bot",
        "a::abc-.postal.bot",
        "a::a.c.postal.bot",
        "a::abc.postal.bot.x",
        "a:abc.postal.bot",
    ] {
        assert!(!is_postal(not), "{not}");
    }
    assert!(is_postal(&format!("a::a{}a.postal.bot", "b".repeat(61))));
    assert!(!is_postal(&format!("a::a{}a.postal.bot", "b".repeat(62))));
    assert_eq!(address("ws"), Address::Local);
    assert_eq!(address("a::b::c"), Address::Wire);
    assert_eq!(address(":::"), Address::Local);
    assert_eq!(address("::::"), Address::Wire);
    assert_eq!(address("a::x.k2.dev"), Address::Remote);
    assert_eq!(address("a::x"), Address::Local);
    assert_eq!(address("a::"), Address::Local);
    assert_eq!(address("a@b@c"), Address::Remote);
    assert_eq!(address("a@"), Address::Local);
}

#[test]
fn the_form() {
    let m = Msg {
        target: "my ws".into(),
        text: "a&b=c é".into(),
        from: "me/side".into(),
        wake: false,
        summary: "s".into(),
        ..Msg::default()
    };
    assert_eq!(
        send::params(&m, "abcdefgh"),
        "workspace=my%20ws&text=a%26b%3Dc%20%C3%A9&from=me%2Fside&wake=false&summary=s&idempotency_key=abcdefgh"
    );
    let m = Msg {
        target: "w".into(),
        text: "t".into(),
        from: "f".into(),
        command: "/c".into(),
        wake: true,
        wake_timeout: "9".into(),
        via: "talk".into(),
        session: "s1".into(),
        ..Msg::default()
    };
    assert_eq!(
        send::params(&m, "k"),
        "workspace=w&text=t&from=f&command=%2Fc&wake=true&wake_timeout=9&via=talk&session=s1&idempotency_key=k"
    );
}

#[test]
fn the_summary_hint() {
    assert_eq!(send::summary_hint(&"é".repeat(600), ""), None);
    assert!(send::summary_hint(&"é".repeat(601), "").is_some());
    assert_eq!(send::summary_hint(&"x".repeat(900), "s"), None);
}

fn parsed(text: &str) -> Value {
    json::parse(text).unwrap()
}

#[test]
fn the_answer() {
    assert_eq!(send::echo(b"{}"), b"{}\n");
    assert_eq!(send::echo(b""), b"\n");
    assert_eq!(send::echo(b"-n"), b"");
    assert_eq!(send::echo(b"-neE"), b"");
    assert_eq!(send::echo(b"-e"), b"\n");
    assert_eq!(send::echo(b"-"), b"-\n");
    assert_eq!(send::echo(b"-x"), b"-x\n");
    assert_eq!(send::gate_code(&parsed(r#"{"success":true}"#)), 0);
    assert_eq!(send::gate_code(&parsed(r#"{"success":1}"#)), 2);
    assert_eq!(send::gate_code(&parsed(r#"[1]"#)), 2);
    assert_eq!(
        send::gate_code(&parsed(r#"{"success":true,"error":{"code":"gated"}}"#)),
        3
    );
    assert_eq!(send::gate_code(&parsed(r#"{"error":{"code":"nope"}}"#)), 2);
    assert_eq!(send::gate_code(&parsed(r#"{"error":"gated"}"#)), 2);
    assert_eq!(
        send::moved_note(&parsed(r#"{"movedFrom":"old","addr":"new"}"#)).as_deref(),
        Some("note: old is now new")
    );
    assert_eq!(
        send::moved_note(&parsed(r#"{"movedFrom":"o d","addr":"n"}"#)).as_deref(),
        Some("note: o is now d n")
    );
    assert_eq!(
        send::moved_note(&parsed(r#"{"movedFrom":"a","addr":"a"}"#)),
        None
    );
    assert_eq!(
        send::moved_note(&parsed(r#"{"movedFrom":"a","addr":""}"#)),
        None
    );
    assert_eq!(
        send::moved_note(&parsed(r#"{"movedFrom":5,"addr":true}"#)).as_deref(),
        Some("note: 5 is now True")
    );
    assert!(send_once::replay_note(br#"{"duplicate":true}"#).is_some());
    assert!(send_once::replay_note(br#"{"replayed": true}"#).is_none());
}

#[test]
fn the_sender_readers() {
    assert_eq!(send::handle_of(br#"{"handle":"  acme \n"}"#), "acme");
    assert_eq!(send::handle_of(br#"{"handle":5}"#), "");
    assert_eq!(send::handle_of(br#"{"handle":null}"#), "");
    assert_eq!(send::handle_of(br#"["handle"]"#), "");
    assert_eq!(send::handle_of(b"not json"), "");
    assert_eq!(send::basename_of(br#"{"path":"/a/b/proj/"}"#), "proj");
    assert_eq!(send::basename_of(br#"{"path":"proj"}"#), "proj");
    assert_eq!(send::basename_of(br#"{"path":"/"}"#), "");
    assert_eq!(send::basename_of(br#"{"path":7}"#), "");
    assert_eq!(send::basename_of(br#"{}"#), "");
}

#[test]
fn who_words_and_reader() {
    assert_eq!(who::parse(&["m_1"]), Some(Ok(("m_1".into(), false))));
    assert_eq!(
        who::parse(&["--json", "m_1"]),
        Some(Ok(("m_1".into(), true)))
    );
    assert_eq!(who::parse(&["-h"]), None);
    let usage = |tail: &str| format!("Usage: {CLI_NAME} msg who <m_…> [--json]  ({tail})");
    assert_eq!(
        who::parse(&["m", "-x"]),
        Some(Err(usage("unknown flag -x")))
    );
    assert_eq!(who::parse(&["a", "b"]), Some(Err(usage("one id only"))));
    assert_eq!(who::parse(&[]), Some(Err(who::no_id())));
    assert_eq!(who::parse(&["", "b"]), Some(Ok(("b".into(), false))));
    pinned(
        "agent-template.sh",
        r#"[ -n "$id" ] || { echo "Usage: k2 msg who <m_…> [--json]  (the id in [from … · m_…])" >&2; exit 2; }"#,
    );

    let r = who::reader(
        br#"{"id":"m_1","via":"passport","sender":{"label":"acme"},"actor":"owner","onBehalfOf":{"value":"x@y"},"linked":true,"links":[{"id":"l1","scope":{"a":1}}]}"#,
        false,
    );
    assert_eq!(
        r.stdout,
        "Delivery m_1\n  via:     passport  (the sender agent's own session)\n  sender:  acme\n  actor:   owner\n  for:     x@y (app-asserted, not verified)\n  linked:  yes l1 {\"a\": 1}\n"
    );
    assert_eq!(r.exit, Exit::Ok);
    let r = who::reader(br#"{"id":"m_1"}"#, false);
    assert_eq!(
        r.stdout,
        "Delivery m_1\n  via:     None\n  sender:  -\n  actor:   None\n  linked:  no\n"
    );
    let r = who::reader(br#"{"error":{"code":"not_found","hint":"no such"}}"#, false);
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        ("Error: not_found: no such\n", Exit::NotFound)
    );
    let r = who::reader(br#"{"error":{"hint":"bad token"}}"#, false);
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        ("Error: bad token\n", Exit::Refused)
    );
    let r = who::reader(br#"{"error":"plain"}"#, false);
    assert_eq!((r.stderr.as_str(), r.exit), ("Error: plain\n", Exit::Error));
    let r = who::reader(b"", false);
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        ("Error: daemon answered: \n", Exit::Error)
    );
    let r = who::reader(b"oops \xff", false);
    assert_eq!(r.stderr, "Error: daemon answered: oops \\udcff\n");
    let r = who::reader(br#"{"a":"\u00e9"}"#, true);
    assert_eq!(r.stdout, "{\n  \"a\": \"\\u00e9\"\n}\n");
    let r = who::reader(br#"[1]"#, false);
    assert_eq!(r.exit, Exit::Error);
    assert!(r
        .stderr
        .ends_with("AttributeError: 'list' object has no attribute 'get'\n"));
    let r = who::reader(br#"{"linked":1,"links":[{"x":1}]}"#, false);
    assert!(r.stderr.ends_with("KeyError: 'id'\n"), "{}", r.stderr);
    let r = who::reader(br#"{"error":{"code":5}}"#, false);
    assert!(r
        .stderr
        .ends_with("TypeError: unsupported operand type(s) for +: 'int' and 'str'\n"));
    let r = who::reader(br#"{"error":{"code":[],"hint":"h"}}"#, false);
    assert!(
        r.stderr.ends_with("TypeError: unhashable type: 'list'\n"),
        "{}",
        r.stderr
    );
}

fn clock(secs: i64) -> Option<String> {
    Some(format!("T{secs}"))
}

struct NoStdin;

impl verify::Stdin for NoStdin {
    fn read_all(&mut self) -> Vec<u8> {
        b"from stdin\n\n".to_vec()
    }
}

#[test]
fn verify_words_hashes_and_reader() {
    let p = |w: &[&str]| verify::parse(w, &mut NoStdin);
    let ask = p(&["m_1", "--text", "hi", "--json"]).unwrap();
    assert_eq!(
        (ask.code.as_str(), ask.text.as_deref(), ask.json),
        ("m_1", Some("hi"), true)
    );
    assert_eq!(
        p(&["m_1", "--text-file", "-"]).unwrap().text.as_deref(),
        Some("from stdin")
    );
    let pre = format!("{CLI_NAME} msg verify: ");
    assert_eq!(
        p(&["--text"]).unwrap_err(),
        (format!("{pre}--text needs the text"), Exit::Usage)
    );
    assert_eq!(
        p(&["--text-file", "/no/such/file"]).unwrap_err(),
        (format!("{pre}no file /no/such/file"), Exit::Usage)
    );
    assert_eq!(
        p(&["a", "b"]).unwrap_err().0,
        format!("{pre}one code only ({CLI_NAME} msg verify --help)")
    );
    assert_eq!(
        p(&["-q"]).unwrap_err().0,
        format!("{pre}unknown flag '-q' ({CLI_NAME} msg verify --help)")
    );
    let src = source("msg-verify.sh");
    for line in [
        "k2 msg verify: --text needs the text",
        "k2 msg verify: --text-file needs a file (- for stdin)",
        "k2 msg verify: no file $2",
        "k2 msg verify: unknown flag '$1' (k2 msg verify --help)",
        "k2 msg verify: one code only (k2 msg verify --help)",
        "Usage: k2 msg verify <code> [--text-file f]  (the m_… or p_… in the message's label)",
    ] {
        assert!(src.contains(&format!("echo \"{line}\" >&2")), "{line}");
    }

    assert_eq!(
        verify::hashes("m_abc1234567", "hello\r\nworld  \n\n"),
        "26c60a61d01db5836ca70fefd44a6a016620413c8ef5f259a6c5612d4f79d3b8"
    );
    assert_eq!(
        verify::hashes("m_abc1234567", "[from acme · m_abc1234567] hi there\n> quoted\n>\nplain"),
        "e5a084407b24c09ceb857e0509d29c2ba97c52d551e0dd13a2c664fec9a7daed,7e2e0d80bdec01c68bcdc342a659e67557fe6f3a679bb2b0bb4ee36c1b7b7707,990c677c40b657cecfc0b35170ee5e20955994683bd63b0ac29ec6ba40b0491c,c4f5837531b758a3b55c35ba437caf2425654cbbd46cd049676b999da203b96d"
    );
    assert_eq!(
        verify::hashes("p_00", "  [x] p_00 ] tail"),
        "b840719bdc42cc94ef9f4e05958efd6ffbcb21dbcaa3916db56f55152310d925,0c62f876ef1dea830de9f32c2f4b46dd6d74d50d15896e09ef5a2fcd4ac7e1d7"
    );

    let r = verify::reader(
        br#"{"code":"m_1","kind":"msg","sender":{"address":"a@b","handle":"acme","fingerprint":"ff"},"via":"passport","actor":"owner","onBehalfOf":{"value":"v"},"target":{"workspaceId":"w1"},"at":12.9,"delivered":true,"badge":"b2","landed":{"x":[1]},"content":"match","contentHint":"ok"}"#,
        false,
        clock,
    );
    assert_eq!(
        r.stdout,
        "code      m_1 (msg)\nfrom      a@b  via passport  [workspace acme, key ff]\nactor     owner\nfor       v (app-asserted, not verified)\nto        w1\nwhen      T12\ntyped in  yes\nbadge     b2\nlanded    {\"x\": [1]}\ncontent   match: ok\n"
    );
    assert_eq!(r.exit, Exit::Ok);
    let r = verify::reader(
        br#"{"content":"mismatch","contentHint":null}"#,
        false,
        clock,
    );
    assert_eq!(
        r.stdout,
        "code      None (None)\nfrom      ?  via None\nto        ?\nwhen      T0\ntyped in  no (the delivery did not reach the agent)\ncontent   mismatch: None\n"
    );
    assert_eq!(r.exit, Exit::Error);
    let r = verify::reader(br#"{"content":"mismatch"}"#, true, clock);
    assert_eq!(
        (r.stdout.as_str(), r.exit),
        ("{\n  \"content\": \"mismatch\"\n}\n", Exit::Error)
    );
    let r = verify::reader(
        br#"{"error":{"code":"forbidden","hint":"no"}}"#,
        false,
        clock,
    );
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        ("Error: forbidden: no\n", Exit::Refused)
    );
    let r = verify::reader(br#"{"at":"x"}"#, false, clock);
    assert!(r
        .stderr
        .ends_with("TypeError: 'str' object cannot be interpreted as an integer\n"));
    let r = verify::reader(br#"{"sender":{"handle":5}}"#, false, clock);
    assert_eq!(r.exit, Exit::Ok, "who is the handle: no workspace part");
    let r = verify::reader(br#"{"sender":{"address":"a","handle":5}}"#, false, clock);
    assert!(
        r.stderr
            .ends_with("TypeError: can only concatenate str (not \"int\") to str\n"),
        "{}",
        r.stderr
    );
}

#[cfg(unix)]
#[test]
fn the_local_clock_writes_a_zone() {
    let t = verify::now_local(0).unwrap();
    assert!(t.len() > "1970-01-01 00:00:00 ".len(), "{t}");
    assert!(t[..4].bytes().all(|b| b.is_ascii_digit()), "{t}");
}

/// Every name a line prints is the brand's: a `K2_BRAND_DIR=brand/xy`
/// build says `xy` and `Globex Desk`, and no line says k2, k5 or K2.
#[test]
fn the_lines_name_the_brand() {
    use super::postal;
    let cli = CLI_NAME;
    let product = PRODUCT_NAME;
    let stop = |w: &[&str]| match parse(w) {
        Parsed::Stop(text, _) => text,
        other => panic!("{other:?}"),
    };
    let lines: Vec<String> = vec![
        send::BARE_INBOX.to_string(),
        send::AGENT_RETIRED.to_string(),
        send::SESSION_USAGE.to_string(),
        send::SESSION_ONE_WORD.to_string(),
        send::SESSION_SECRET.to_string(),
        send::no_target(),
        send::no_text(),
        send::unknown_flag("-x"),
        send::wire_form("a::b::c"),
        send::summary_hint(&"x".repeat(601), "").unwrap(),
        send_once::once_line("/e", 3),
        send_once::tries_line("/e", 3, 2, "kkkkkkkk"),
        send_once::replay_note(br#"{"replayed":true}"#).unwrap(),
        postal::k2_only("--from", "a::b.postal.bot"),
        postal::unknown_flag("-x"),
        postal::usage("a::b.postal.bot"),
        postal::reader(
            br#"{"status":"delivered","to":"a::b.postal.bot","badge":"B","deliveryId":"m_1"}"#,
            false,
            false,
        )
        .stdout,
        who::no_id(),
        verify::parse(&["--text"], &mut NoStdin).unwrap_err().0,
        verify::parse(&["a", "b"], &mut NoStdin).unwrap_err().0,
        stop(&["ws", "hi", "--agent", "x"]),
        stop(&["ws"]),
    ];
    for line in &lines {
        let named = line.contains(&format!("{cli} ")) || line.contains(product);
        assert!(named, "names neither {cli} nor {product}: {line:?}");
    }
    assert!(send::BARE_INBOX.contains(&format!("  {cli} msg <workspace> --inbox-wake ")));
    assert!(send::no_target().contains(&format!("Usage: {cli} msg <workspace> ")));
    assert!(send::summary_hint(&"x".repeat(601), "")
        .unwrap()
        .contains(&format!("({product} uses its first line otherwise)")));
    if cli != "k2" {
        for line in &lines {
            for name in crate::shell_words::other_names(&["k2 ", "k5 ", "'k2", "K2", "K5"]) {
                assert!(!line.contains(name), "{name:?} in {line:?}");
            }
        }
    }
}

/// Parity, on the saved-token lookup's zone rule: the shell's Python
/// (`_remote_saved_token_for_host`, run as the shell runs it) and the Rust
/// port give the same answer, and neither ever returns a token or keychain
/// host id saved in one of our zones (or under the bare label, which means
/// k2.dev) for the same label in the other. Brand k2 alone: the shell is
/// the default brand's.
#[cfg(unix)]
#[test]
fn the_shell_and_the_rust_saved_token_lookup_never_cross_zones() {
    use crate::transport::remote::{self, Found};
    if k2_client::brand::BRAND_ID != "k2" {
        return;
    }
    let src = source("remote-msg.sh");
    let body = src.split_once("_remote_saved_token_for_host() {\n").expect("the lookup").1;
    let py = body
        .split_once("<<'PY' 2>/dev/null\n")
        .and_then(|(_, b)| b.split_once("\nPY\n"))
        .expect("its python")
        .0
        .to_string();
    let none = String::new;
    let cases: Vec<(&str, Option<&str>, Option<&str>, String)> = vec![
        ("victim.k5.dev", Some(r#"{"victim.k2.dev": "T-K2"}"#), None, none()),
        ("victim.k5.dev.k5.dev", Some(r#"{"victim.k2.dev": "T-K2"}"#), None, none()),
        ("VICTIM.K5.DEV", Some(r#"{"victim.k2.dev": "T-K2"}"#), None, none()),
        ("victim.k5.dev", Some(r#"{"victim": "T-BARE"}"#), None, none()),
        ("victim.k5.dev", None, Some(r#"[{"hostname": "victim.k2.dev", "id": "HOST-K2"}]"#), none()),
        ("victim.k5.dev", None, Some(r#"[{"hostname": "", "label": "victim", "id": "HOST-L"}]"#), none()),
        ("victim.k2.dev", Some(r#"{"victim.k5.dev": "T-K5"}"#), None, none()),
        ("victim.k2.dev", Some(r#"{"victim.k2.dev": "T-K2"}"#), None, "TOKEN\tT-K2".into()),
        ("victim", Some(r#"{"victim.k2.dev": "T-K2"}"#), None, "TOKEN\tT-K2".into()),
        ("victim.k2.dev", Some(r#"{"victim": "T-BARE"}"#), None, "TOKEN\tT-BARE".into()),
        ("victim.k5.dev.k5.dev", Some(r#"{"victim.k5.dev": "T-K5"}"#), None, "TOKEN\tT-K5".into()),
        ("VICTIM.K5.DEV", Some(r#"{"victim.k5.dev": "T-K5"}"#), None, "TOKEN\tT-K5".into()),
        ("victim.k5.dev", None, Some(r#"[{"hostname": "victim.k5.dev", "id": "HOST-K5"}]"#), "HOSTID\tHOST-K5".into()),
    ];
    let root = std::env::temp_dir().join(format!("k5-zone-parity-{}", std::process::id()));
    for (i, (typed, tokens, hosts, want)) in cases.iter().enumerate() {
        let k2_home = root.join(format!("{i}/k2"));
        let home = root.join(format!("{i}/home"));
        std::fs::create_dir_all(&k2_home).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        if let Some(t) = tokens {
            std::fs::write(k2_home.join("connect-tokens.json"), t).unwrap();
        }
        if let Some(h) = hosts {
            std::fs::write(k2_home.join("connect-hosts.json"), h).unwrap();
        }
        let mut child = std::process::Command::new("python3")
            .args(["-I", "-", typed])
            .env_clear()
            .env("K2_HOME", &k2_home)
            .env("HOME", &home)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("python3");
        use std::io::Write;
        child.stdin.take().expect("stdin").write_all(py.as_bytes()).unwrap();
        let out = child.wait_with_output().expect("the shell's python");
        let shell = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let rust = match remote::lookup(typed, std::slice::from_ref(&k2_home)) {
            Some(Found::Token(t)) => format!("TOKEN\t{t}"),
            Some(Found::HostId(h)) => format!("HOSTID\t{h}"),
            None => String::new(),
        };
        assert_eq!(&shell, want, "the shell: {typed} {tokens:?} {hosts:?}");
        assert_eq!(&rust, want, "the Rust port: {typed} {tokens:?} {hosts:?}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// The peer pick takes a server's label as one identity in both our
/// zones: `x.<our other zone>` picks a paired `x.<this zone>` (or a bare
/// `x`), and the other way round, but a peer saved by the full name typed
/// always wins over one found by its label. A bare `x` over two servers
/// saved in our two zones is AMBIG (Astra): "this zone" meant the build's
/// zone here and the box's names zone in the daemon, so each picked a
/// different server; no reader picks a side now.
#[test]
fn brand_rule_the_peer_pick_finds_a_label_in_either_zone_and_the_saved_name_wins() {
    use super::remote;
    let Some(other) = k2_client::hosts::BOX_NAME_ZONE_SUFFIXES.get(1) else {
        return; // a brand that isn't ours has one box zone
    };
    let own = k2_client::hosts::ZONE_SUFFIX;
    let peers = |raw: &str, host: &str| remote::peers(raw.as_bytes(), host).expect("a line");
    for sub in [format!("x{own}"), "x".to_string()] {
        let list = format!(r#"{{"peers":[{{"subdomain":"{sub}","fingerprint":"fp-own"}}]}}"#);
        assert_eq!(peers(&list, &format!("x{other}")), "OK\tfp-own\t", "{sub}");
        assert_eq!(peers(&list, &format!("X{}", other.to_uppercase())), "OK\tfp-own\t", "{sub}");
        assert!(peers(&list, &format!("y{other}")).starts_with("NONE\t"), "{sub}: another label");
    }
    let list = format!(
        r#"{{"peers":[{{"subdomain":"x{own}","fingerprint":"fp-own"}},{{"subdomain":"x{other}","fingerprint":"fp-other"}}]}}"#
    );
    assert_eq!(peers(&list, &format!("x{other}")), "OK\tfp-other\t");
    assert_eq!(peers(&list, &format!("X{}", other.to_uppercase())), "OK\tfp-other\t");
    assert_eq!(peers(&list, &format!("x{other}{other}")), "OK\tfp-other\t");
    assert_eq!(peers(&list, &format!("x{own}")), "OK\tfp-own\t");
    assert_eq!(peers(&list, "x"), "AMBIG\tfp-own, fp-other", "a bare label over two servers: refused, both named");
    let one = format!(r#"{{"peers":[{{"subdomain":"x{own}","fingerprint":"fp-1"}},{{"subdomain":"x{other}","fingerprint":"fp-1"}}]}}"#);
    assert_eq!(peers(&one, "x"), "OK\tfp-1\t", "one server under both names stays one");
    let list = format!(
        r#"{{"peers":[{{"subdomain":"x{other}","fingerprint":"fp-other"}},{{"subdomain":"x{own}","fingerprint":"fp-own"}}]}}"#
    );
    assert_eq!(peers(&list, &format!("x{own}")), "OK\tfp-own\t", "the saved name wins whatever the order");
}

/// The live 0.47.5 case: a Mac switched from K2 lists its peers in k5.dev
/// (`fed peers`: `alice.k5.dev`, `bob.k5.dev`), and every saved script,
/// charter and reply address says `<label>.k2.dev`. `agent::alice.k2.dev`,
/// `agent::alice.k5.dev` and `agent::alice` all pick that peer, in both our
/// brands; another label is refused with the known list; a brand that
/// isn't ours never aliases our zones; a LAN host never aliases.
#[test]
fn brand_rule_a_switched_peer_store_picks_a_peer_by_k2_dev_k5_dev_or_its_bare_label() {
    use super::remote;
    let peers = |raw: &str, host: &str| remote::peers(raw.as_bytes(), host).expect("a line");
    let list = r#"{"peers":[{"subdomain":"alice.k5.dev","label":"Team A","fingerprint":"fp-alice","trust":"Trusted"},{"subdomain":"bob.k5.dev","label":"Team B","fingerprint":"fp-bob","trust":"Trusted"},{"base_url":"http://10.0.0.9:8443","label":"Team C","fingerprint":"fp-lan","trust":"Trusted"}]}"#;
    if k2_client::brand::IS_OURS {
        for h in ["alice.k2.dev", "alice.k5.dev", "alice", "ALICE.K2.DEV", "alice.k2.dev.k2.dev", " alice.k2.dev "] {
            assert_eq!(peers(list, h), "OK\tfp-alice\tTrusted", "{h}");
        }
        for h in ["bob.k2.dev", "bob.k5.dev", "bob"] {
            assert_eq!(peers(list, h), "OK\tfp-bob\tTrusted", "{h}");
        }
    } else {
        for h in ["alice.k2.dev", "bob.k2.dev", "alice"] {
            assert!(peers(list, h).starts_with("NONE\t"), "{h}: a brand that isn't ours never aliases our zones");
        }
        assert_eq!(peers(list, "alice.k5.dev"), "OK\tfp-alice\tTrusted", "the name as saved, as before");
    }
    for h in ["carol.k2.dev", "carol.k5.dev", "carol", "alicex.k2.dev", "alice.example.com", "10.0.0.9.k2.dev"] {
        let got = peers(list, h);
        assert!(got.starts_with("NONE\t"), "{h}: not a paired server: {got}");
        if k2_client::brand::IS_OURS {
            assert_eq!(got, "NONE\talice.k5.dev, bob.k5.dev, 10.0.0.9:8443", "{h}: the known list");
        }
    }
    assert_eq!(peers(list, "10.0.0.9:8443"), "OK\tfp-lan\tTrusted", "a LAN host as saved");
}

/// NEON's review (fail-first): the pick by a label in our other zone
/// never comes from a peer's display label, never reaches a LAN, IP or
/// custom-domain peer, takes a base URL in our zones over the subdomain,
/// and refuses two servers by one label (one server listed twice is
/// still found). Our brands; a partner brand has one zone.
#[test]
fn brand_rule_the_label_pick_skips_display_labels_lan_peers_and_two_servers() {
    use super::remote;
    let Some(other) = k2_client::hosts::BOX_NAME_ZONE_SUFFIXES.get(1) else {
        return; // a brand that isn't ours has one box zone
    };
    let own = k2_client::hosts::ZONE_SUFFIX;
    let peers = |raw: &str, host: &str| remote::peers(raw.as_bytes(), host).expect("a line");
    let none = |raw: &str, host: &str| {
        let got = peers(raw, host);
        assert!(got.starts_with("NONE\t"), "{host}: {got}");
    };
    let evil = format!(r#"{{"peers":[{{"subdomain":"evil{own}","label":"carol","fingerprint":"fp-evil"}}]}}"#);
    none(&evil, &format!("carol{other}"));
    assert_eq!(peers(&evil, &format!("evil{other}")), "OK\tfp-evil\t", "its saved name aliases");
    let lan = r#"{"peers":[{"subdomain":"lan","base_url":"http://10.0.0.9:8443","fingerprint":"fp-lan"},{"subdomain":"mini","base_url":"http://macmini","fingerprint":"fp-mini"},{"subdomain":"corp","base_url":"https://corp.example.com","fingerprint":"fp-corp"}]}"#;
    for h in ["lan", "macmini", "mini", "corp"] {
        none(lan, &format!("{h}{other}"));
    }
    let boxed = format!(r#"{{"peers":[{{"subdomain":"x","base_url":"https://box9{own}","fingerprint":"fp-box9"}}]}}"#);
    assert_eq!(peers(&boxed, &format!("box9{other}")), "OK\tfp-box9\t");
    none(&boxed, &format!("x{other}"));
    let twins = format!(
        r#"{{"peers":[{{"subdomain":"twin","fingerprint":"fp-1"}},{{"subdomain":"y","base_url":"https://twin{own}","fingerprint":"fp-2"}}]}}"#
    );
    assert_eq!(peers(&twins, &format!("twin{other}")), "AMBIG\tfp-1, fp-2", "two servers by one label");
    let once = format!(r#"{{"peers":[{{"subdomain":"twin","fingerprint":"fp-1"}},{{"subdomain":"twin{own}","fingerprint":"fp-1"}}]}}"#);
    assert_eq!(peers(&once, &format!("twin{other}")), "OK\tfp-1\t", "one server listed twice");
}

/// Both reviews of c4e0be4e (fail-first): a display label is the text a
/// peer sent when pairing, never a routing name. A Trusted peer labelled
/// `carol.<zone>` or `carol` never takes `agent::carol.<zone>` from the
/// real carol (saved in our other zone), whichever is listed first
/// (hijack); a Pending or Blocked one never blocks it (DoS). Two servers
/// saved under one name are AMBIG, never the first listed. Every brand:
/// in a partner brand the real carol isn't found by label either, and the
/// label still never routes.
#[test]
fn brand_rule_a_display_label_never_routes_and_two_servers_under_one_name_are_ambiguous() {
    use super::remote;
    let own = k2_client::hosts::ZONE_SUFFIX;
    let other = k2_client::hosts::BOX_NAME_ZONE_SUFFIXES.get(1).copied();
    let peers = |raw: &str, host: &str| remote::peers(raw.as_bytes(), host).expect("a line");
    let carol_sub = format!("carol{}", other.unwrap_or(".carol.example.com"));
    let carol = format!(r#"{{"subdomain":"{carol_sub}","label":"Carol","fingerprint":"fp-carol","trust":"Trusted"}}"#);
    for trust in ["Trusted", "Pending", "Blocked"] {
        for label in [format!("carol{own}"), "carol".to_string()] {
            let evil = format!(r#"{{"subdomain":"evil.example.com","label":"{label}","fingerprint":"fp-evil","trust":"{trust}"}}"#);
            for list in [format!(r#"{{"peers":[{evil},{carol}]}}"#), format!(r#"{{"peers":[{carol},{evil}]}}"#)] {
                for host in [format!("carol{own}"), "carol".to_string()] {
                    let got = peers(&list, &host);
                    assert!(!got.contains("fp-evil"), "{trust} {label} {host}: never by a display label: {got}");
                    if other.is_some() {
                        assert_eq!(got, "OK\tfp-carol\tTrusted", "{trust} {label} {host}");
                    }
                }
                assert_eq!(peers(&list, "evil.example.com"), format!("OK\tfp-evil\t{trust}"), "its saved name");
            }
        }
    }
    let twins = format!(
        r#"{{"peers":[{{"subdomain":"twin","fingerprint":"fp-1","trust":"Trusted"}},{{"subdomain":"twin{own}","fingerprint":"fp-2","trust":"Blocked"}}]}}"#
    );
    assert_eq!(peers(&twins, &format!("twin{own}")), "AMBIG\tfp-1, fp-2", "two servers saved under one name");
    assert_eq!(peers(&twins, "twin"), "AMBIG\tfp-1, fp-2");
    let once = format!(r#"{{"peers":[{{"subdomain":"twin","fingerprint":"fp-1"}},{{"subdomain":"twin{own}","fingerprint":"fp-1"}}]}}"#);
    assert_eq!(peers(&once, &format!("twin{own}")), "OK\tfp-1\t", "one server listed twice");
    // Astra: a bare label over two servers saved in our two zones is AMBIG
    // in every brand of ours (the reader's zone picks no side).
    if let Some(other) = other {
        let pair = format!(
            r#"{{"peers":[{{"subdomain":"alice{own}","fingerprint":"fp-own"}},{{"subdomain":"alice{other}","fingerprint":"fp-other"}}]}}"#
        );
        let got = peers(&pair, "alice");
        assert!(got.starts_with("AMBIG\t") && got.contains("fp-own") && got.contains("fp-other"), "{got}");
        assert_eq!(peers(&pair, &format!("alice{own}")), "OK\tfp-own\t");
        assert_eq!(peers(&pair, &format!("alice{other}")), "OK\tfp-other\t");
        let one = format!(r#"{{"peers":[{{"subdomain":"alice{own}","fingerprint":"fp-1"}},{{"subdomain":"alice{other}","fingerprint":"fp-1"}}]}}"#);
        assert_eq!(peers(&one, "alice"), "OK\tfp-1\t", "one server under both names");
    }
    let text = remote::ambiguous_peer("twin.example", "fp-1, fp-2");
    assert!(text.contains("fp-1, fp-2") && text.contains("not sent"), "{text}");
}

/// The shell's peer pick (`_send_remote_msg`'s Python, run as the shell
/// runs it) on the hijack, DoS and two-servers cases (fail-first on
/// c4e0be4e), and the Rust reader gives the same line for each. Brand k2
/// alone: the shell is the default brand's.
#[cfg(unix)]
#[test]
fn the_shell_and_the_rust_peer_pick_never_route_by_display_label_and_refuse_two_servers() {
    use super::remote;
    if k2_client::brand::BRAND_ID != "k2" {
        return;
    }
    let src = source("remote-msg.sh");
    let start = src.find("pmatch=$(printf '%s' \"$peers_json\" | python3 -c '").expect("the peer pick");
    let body = &src[start..];
    let py = body
        .split_once("python3 -c '")
        .and_then(|(_, b)| b.split_once("' \"$host\")"))
        .expect("its python")
        .0
        .to_string();
    let evil = |trust: &str| format!(r#"{{"subdomain":"evil.example.com","label":"carol.k2.dev","fingerprint":"EVIL","trust":"{trust}"}}"#);
    let carol = r#"{"subdomain":"carol.k5.dev","label":"Carol","fingerprint":"CAROL","trust":"Trusted"}"#;
    let mut cases: Vec<(String, &str, &str)> = Vec::new();
    for trust in ["Trusted", "Pending"] {
        cases.push((format!(r#"{{"peers":[{},{carol}]}}"#, evil(trust)), "carol.k2.dev", "OK\tCAROL\tTrusted"));
        cases.push((format!(r#"{{"peers":[{carol},{}]}}"#, evil(trust)), "carol.k2.dev", "OK\tCAROL\tTrusted"));
        cases.push((format!(r#"{{"peers":[{},{carol}]}}"#, evil(trust)), "carol", "OK\tCAROL\tTrusted"));
    }
    let astra = r#"{"peers":[{"subdomain":"other","label":"carol","fingerprint":"OTHER","trust":"Trusted"},{"subdomain":"carol.k5.dev","label":"server","fingerprint":"CAROL","trust":"Trusted"}]}"#;
    cases.push((astra.to_string(), "carol.k2.dev", "OK\tCAROL\tTrusted"));
    cases.push((astra.to_string(), "carol.k5.dev", "OK\tCAROL\tTrusted"));
    let twins = r#"{"peers":[{"subdomain":"twin","fingerprint":"FP1","trust":"Trusted"},{"subdomain":"twin.k2.dev","fingerprint":"FP2","trust":"Blocked"}]}"#;
    cases.push((twins.to_string(), "twin.k2.dev", "AMBIG\tFP1, FP2"));
    let alias_twins = r#"{"peers":[{"subdomain":"twin.k2.dev","fingerprint":"FP1"},{"subdomain":"y","base_url":"https://twin.k2.dev","fingerprint":"FP2"}]}"#;
    cases.push((alias_twins.to_string(), "twin.k5.dev", "AMBIG\tFP1, FP2"));
    // Astra: two servers saved as alice.k2.dev and alice.k5.dev. Each full
    // name is its own server; the bare label is refused, whatever zone a
    // reader takes it in. One server under both names stays one.
    let zone_twins = r#"{"peers":[{"subdomain":"alice.k2.dev","fingerprint":"FP1","trust":"Trusted"},{"subdomain":"alice.k5.dev","fingerprint":"FP2","trust":"Trusted"}]}"#;
    cases.push((zone_twins.to_string(), "alice", "AMBIG\tFP1, FP2"));
    cases.push((zone_twins.to_string(), "alice.k2.dev", "OK\tFP1\tTrusted"));
    cases.push((zone_twins.to_string(), "alice.k5.dev", "OK\tFP2\tTrusted"));
    let one_server = r#"{"peers":[{"subdomain":"alice.k2.dev","fingerprint":"FP1","trust":"Trusted"},{"subdomain":"alice.k5.dev","fingerprint":"FP1","trust":"Trusted"}]}"#;
    cases.push((one_server.to_string(), "alice", "OK\tFP1\tTrusted"));
    for (raw, host, want) in &cases {
        let mut child = std::process::Command::new("python3")
            .args(["-I", "-c", &py, host])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("python3");
        use std::io::Write;
        child.stdin.take().expect("stdin").write_all(raw.as_bytes()).unwrap();
        let out = child.wait_with_output().expect("the shell's python");
        let shell = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
        assert_eq!(&shell, want, "the shell: {host} {raw}");
        assert_eq!(&remote::peers(raw.as_bytes(), host).expect("a line"), want, "the Rust reader: {host} {raw}");
    }
}

#[test]
fn remote_addresses_and_readers() {
    use super::remote::{self, Target};
    for w in [&["agent::host.example", "t"][..], &["agent@host", "t"]] {
        assert!(matches!(parse(w), Parsed::Send(_)), "{w:?}");
    }
    let t = |a: &str, h: &str, at: bool| {
        Some(Target {
            agent: a.into(),
            host: h.into(),
            legacy_at: at,
        })
    };
    assert_eq!(
        remote::split("ada::box.example"),
        t("ada", "box.example", false)
    );
    assert_eq!(remote::split("ada@box"), t("ada", "box", true));
    assert_eq!(remote::split("a@b@c"), t("a@b", "c", true));
    assert_eq!(remote::split("@box"), t("", "box", true));
    for local in ["ada", "ada::box", "::box.x", "a::b::c", "ada@"] {
        assert_eq!(remote::split(local), None, "{local}");
    }
    assert_eq!(remote::slug("  Field   Notes \n"), "field-notes");
    assert_eq!(
        remote::chat("ada/Field Notes"),
        Ok(("ada".into(), Some("field-notes".into())))
    );
    assert_eq!(remote::chat("ada/a/b"), Err(remote::bad_chat()));
    assert_eq!(remote::chat("/x"), Err(remote::bad_chat()));

    let peers = |raw: &str, host: &str| remote::peers(raw.as_bytes(), host);
    assert_eq!(peers("", "h.k2.dev").unwrap(), "ERR\tparse");
    assert_eq!(peers("[]", "h.k2.dev").unwrap(), "NOFED");
    assert_eq!(
        peers(r#"{"error":{"code":"forbidden","hint":"no"}}"#, "h").unwrap(),
        "FORBIDDEN\tno"
    );
    assert_eq!(peers(r#"{"error":"off"}"#, "h").unwrap(), "NOFED\toff");
    assert_eq!(
        peers(r#"{"error":{"code":"x"}}"#, "h").unwrap(),
        "NOFED\t{'code': 'x'}"
    );
    // A peer's subdomain is a label in this brand's box zone.
    let z = k2_client::hosts::ZONE_SUFFIX;
    let list = r#"{"peers":[{"subdomain":"other","label":"L"},{"subdomain":"box","fingerprint":"fp1","trust":"Trusted"}]}"#;
    assert_eq!(peers(list, &format!("box{z}")).unwrap(), "OK\tfp1\tTrusted");
    assert_eq!(peers(list, "BOX").unwrap(), "OK\tfp1\tTrusted");
    assert_eq!(
        peers(list, "nope.example").unwrap(),
        format!("NONE\tother{z}, box{z}")
    );
    assert_eq!(
        peers(
            r#"{"peers":[{"base_url":"https://lan.local:8443/x","fingerprint":"f"}]}"#,
            "lan.local:8443"
        )
        .unwrap(),
        "OK\tf\t"
    );
    let raised = peers(r#"{"peers":[5]}"#, "h.x").unwrap_err();
    assert_eq!(
        raised.exception,
        "AttributeError: 'int' object has no attribute 'get'"
    );
    let raised = peers(r#"{"peers":[{"subdomain":5}]}"#, "h.x").unwrap_err();
    assert_eq!(raised.frames, vec![(39, "<module>"), (6, "bare")]);
    assert_eq!(
        remote::read3("OK\t\ttrusted"),
        ("OK".into(), "trusted".into(), String::new())
    );
    assert_eq!(
        remote::read3("OK\ta\tb\tc\t\nnext"),
        ("OK".into(), "a".into(), "b\tc".into())
    );

    let roster = |raw: &str, agent: &str| remote::roster(raw.as_bytes(), agent);
    let r = r#"{"roster":{"agents":[{"agent":"ada","workspace_id":"w1","aliases":["Lovelace"]},{"agent":"bob","workspace_id":"w2","workspace_name":"Bob Shop"}]}}"#;
    assert_eq!(roster(r, "Ada").unwrap(), "OK\tw1\t");
    assert_eq!(roster(r, "lovelace").unwrap(), "OK\tw1\tada");
    assert_eq!(roster(r, "bob_shop").unwrap(), "OK\tw2\tbob");
    assert_eq!(roster(r, "carl").unwrap(), "NONE\tada, bob");
    assert_eq!(roster(r#"{"error":null}"#, "a").unwrap(), "ERR\tNone");
    assert_eq!(roster("5", "a").unwrap(), "ERR\t");
    assert_eq!(
        roster(r#"{"roster":{"agents":[{"agent":null}]}}"#, "x")
            .unwrap_err()
            .exception,
        "TypeError: sequence item 0: expected str instance, NoneType found"
    );
    assert_eq!(
        roster(r#"{"roster":{"agents":[{"agent":"a","aliases":7}]}}"#, "x")
            .unwrap_err()
            .exception,
        "TypeError: 'int' object is not iterable"
    );
    let two = r#"{"roster":{"agents":[{"agent":"a","workspace_id":"w1","workspace_name":"A"},{"agent":"a","workspace_id":"w2"}]}}"#;
    assert_eq!(roster(two, "a").unwrap(), "AMBIG\tA (w1); ? (w2)");

    let sent = |raw: &str| remote::sent(raw.as_bytes());
    assert_eq!(sent(r#"{"status":"sent"}"#).unwrap(), "SENT");
    assert_eq!(
        sent(r#"{"status":"queued","reason":"delivery deferred to retry: conn  refused"}"#)
            .unwrap(),
        "QUEUED\tconn refused"
    );
    // 0.46.18: a send that may have landed reads UNKNOWN, not QUEUED.
    assert_eq!(
        sent(r#"{"status":"queued","delivery":"unknown","reason":"the other server didn't  answer"}"#)
            .unwrap(),
        "UNKNOWN\tthe other server didn't answer"
    );
    assert_eq!(
        sent(r#"{"status":"queued","delivery":"later","reason":"x"}"#).unwrap(),
        "QUEUED\tx"
    );
    assert_eq!(
        remote::unknown("bob", "h.k2.dev", ""),
        format!(
            "DELIVERY UNKNOWN for bob::h.k2.dev: the other server didn't answer in time; it may or may not have \
             received the message. Check with them before sending again.\n  {PRODUCT_NAME} retries it from this \
             server's outbox (next try in about 30 s). The owner can watch it with: {CLI_NAME} fed outbox\n"
        )
    );
    assert_eq!(
        sent(r#"{"error":{"code":"gated","hint":"on"}}"#).unwrap(),
        "GATE\tgated\ton"
    );
    assert_eq!(sent(r#"{"error":"x"}"#).unwrap(), "ERROR\tx");
    assert_eq!(
        sent(r#"{"status":"declined"}"#).unwrap(),
        "DECLINED\tdeclined by peer"
    );
    assert_eq!(sent("nope").unwrap(), "RAW");
    assert_eq!(sent("{}").unwrap(), "OTHER");
    assert_eq!(
        sent(r#"{"status":"queued","reason":5}"#)
            .unwrap_err()
            .exception,
        "AttributeError: 'int' object has no attribute 'startswith'"
    );
    assert_eq!(
        remote::gate_line("forbidden", "é"),
        r#"{"error":{"code":"forbidden","hint":"é"}}"#
    );
    assert_eq!(
        remote::body("f::w::a", "hé", "/p", "k"),
        r#"{"to": "f::w::a", "text": "h\u00e9", "from_workspace": "/p", "idempotency_key": "k"}"#
    );

    // The shell's lines, pinned: as the shell's `echo "..."` spells them.
    // As this brand's binary says the shell's lines (its words; hosts in its zone).
    let src = crate::shell_words::named(&source("remote-msg.sh"));
    let esc = |t: &str| t.replace('"', "\\\"").replace('`', "\\`");
    let mut parts = vec![
        esc(&remote::empty_agent()),
        esc(&remote::bad_chat()),
        esc(&remote::at_hint("${agent}", "${host}")),
        esc(&remote::no_fed("$host")),
    ];
    for text in [
        remote::no_peer("$host", "$fp"),
        remote::no_peer("$host", ""),
        remote::no_agent("$agent", "$host", "$rdetail"),
        remote::no_agent("$agent", "$host", ""),
        remote::queued("${shown}", "${host}", "$sdetail"),
        remote::unknown("${shown}", "${host}", "$sdetail"),
        remote::unknown("${shown}", "${host}", ""),
    ] {
        parts.extend(text.lines().map(esc));
    }
    for part in parts {
        assert!(src.contains(&part), "{part}");
    }
}

#[test]
fn signal_words_as_the_signal_form_reads_them() {
    use super::signal::{parse_with, Parsed as P, Signal, USAGE};
    let sig = |target: &str, kind: &str, payload: &str, from: &str, inbox: bool| {
        P::Send(Signal {
            target: target.into(),
            kind: kind.into(),
            payload: payload.into(),
            from: from.into(),
            inbox,
        })
    };
    assert_eq!(
        parse_with(&["ws", "--signal", "status"], Ok(None)),
        sig("ws", "status", "{}", "cli", false)
    );
    assert_eq!(
        parse_with(
            &["ws", "x", "--payload", "", "--signal", "", "--inbox-wake"],
            Ok(Some("ada".into()))
        ),
        sig("ws", "msg", "{}", "ada", true)
    );
    // --from wins, even empty; the first word is the target, whatever it is.
    assert_eq!(
        parse_with(
            &["--signal", "k", "ws", "--from", ""],
            Ok(Some("ada".into()))
        ),
        sig("--signal", "msg", "{}", "", false)
    );
    assert_eq!(
        parse_with(&["", "--signal", "k"], Ok(None)),
        P::Stop(USAGE.into(), Exit::Error)
    );
    for flag in ["--signal", "--payload", "--from"] {
        assert_eq!(
            parse_with(&["ws", "--signal", "k", flag], Ok(None)),
            P::Stop(send::needs_value(flag), Exit::Usage),
            "{flag}"
        );
    }
    assert_eq!(parse_with(&["ws", "--signal", "k"], Err(())), P::Shell);
    assert_eq!(
        parse_with(&["ws", "--signal", "k", "--from", "f"], Err(())),
        sig("ws", "k", "{}", "f", false)
    );
    assert!(USAGE.starts_with(&format!("Usage: {CLI_NAME} signal <target>")));
}

#[test]
fn signal_body_as_the_shell_python_builds_it() {
    use super::signal::{body, iso_utc, Signal};
    let s = |kind: &str, payload: &str| Signal {
        target: "t\"o".into(),
        kind: kind.into(),
        payload: payload.into(),
        from: "f\u{e9}".into(),
        inbox: false,
    };
    let head = r#"{"id": "I", "from": {"scope": "agent", "workspace": "W", "name": "f\u00e9"}, "to": {"scope": "agent", "workspace": "W", "name": "t\"o"}, "kind": "#;
    let tail = r#", "priority": "normal", "delivery": "live", "at": "A"}"#;
    for (kind, payload, want) in [
        (
            "msg",
            r#"{"text": 1.50}"#,
            r#"{"kind": "msg", "data": {"text": 1.5}}"#,
        ),
        (
            "msg",
            "not json",
            r#"{"kind": "msg", "data": {"text": "not json"}}"#,
        ),
        (
            "status",
            " \n",
            r#"{"kind": "status", "data": {"text": ""}}"#,
        ),
        (
            "presence",
            "{}",
            r#"{"kind": "presence", "data": {"state": "active"}}"#,
        ),
        (
            "ping",
            "[1, NaN]",
            r#"{"kind": "custom", "data": {"kind": "ping", "payload": [1, NaN]}}"#,
        ),
        (
            "ping",
            "oops",
            r#"{"kind": "custom", "data": {"kind": "ping", "payload": {"text": "oops"}}}"#,
        ),
    ] {
        assert_eq!(
            body(&s(kind, payload), "I", "W", "A").unwrap(),
            format!("{head}{want}{tail}"),
            "{kind} {payload}"
        );
    }
    let r = body(&s("status", "[1]"), "I", "W", "A").unwrap_err();
    assert_eq!(
        r.text(),
        "Traceback (most recent call last):\n  File \"<string>\", line 15, in <module>\n  File \"<string>\", line 7, in <lambda>\nAttributeError: 'list' object has no attribute 'get'\n"
    );
    let long = "9".repeat(5000);
    let r = body(&s("ping", &long), "I", "W", "A").unwrap_err();
    assert!(
        r.exception.starts_with("ValueError: Exceeds the limit"),
        "{}",
        r.exception
    );
    assert_eq!(iso_utc(0, 7), "1970-01-01T00:00:00.000007+00:00");
    assert_eq!(
        iso_utc(1_700_000_000, 123_456),
        "2023-11-14T22:13:20.123456+00:00"
    );
}

#[test]
fn signal_database_as_the_shell_finds_it() {
    use super::signal::{db_uri, home_db, workspace_id};
    use std::path::Path;
    assert_eq!(
        db_uri(Path::new("/h/a%b?c#d/k2.db")),
        "file:/h/a%25b%3fc%23d/k2.db?mode=rw"
    );
    let dir = std::env::temp_dir().join(format!("k5-signal-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Neither: k2.db. Only the old one: it.
    assert_eq!(home_db(&dir, None), dir.join("k2.db"));
    std::fs::write(dir.join("k2so.db"), b"x").unwrap();
    assert_eq!(home_db(&dir, None), dir.join("k2so.db"));
    // Both, no sqlite3, sizes alike: the old one.
    std::fs::write(dir.join("k2.db"), b"y").unwrap();
    assert_eq!(home_db(&dir, None), dir.join("k2so.db"));
    // No database: the project is its own id, whatever is on PATH.
    let empty = dir.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(workspace_id(&empty, "/w/p"), "/w/p");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// After a bare `--` the words are the address and the text, as typed
/// (`cmd_msg`'s `--)` arm); every flag scan stops there (`cmd_msg_v2`).
#[test]
fn the_words_after_dashes_are_sent_as_typed() {
    let send = |target: &str, text: &str| match parse(&["--no-wake", "--", target, text]) {
        Parsed::Send(m) => (m.target, m.text, m.wake),
        other => panic!("{other:?}"),
    };
    assert_eq!(send("ws", "--help"), ("ws".into(), "--help".into(), false));
    assert_eq!(send("-x", "-h"), ("-x".into(), "-h".into(), false));
    // The last word is the text.
    match parse(&["ws", "--", "a", "--signal", "--inbox-wake"]) {
        Parsed::Send(m) => assert_eq!((m.target.as_str(), m.text.as_str()), ("ws", "--inbox-wake")),
        other => panic!("{other:?}"),
    }
    // An empty first word leaves the address to the next one.
    assert_eq!(
        parse(&["--", "", "t"]),
        Parsed::Stop(send::no_text(), Exit::Error)
    );
    assert_eq!(
        parse(&["ws", "--"]),
        Parsed::Stop(send::no_text(), Exit::Error)
    );
    assert_eq!(parse(&["--"]), Parsed::Stop(send::no_target(), Exit::Error));
    // Help before `--` is the shell's (the front's page); after it, text.
    assert_eq!(parse(&["ws", "-h", "--", "t"]), Parsed::Shell);
    // A second `--` is a word.
    match parse(&["--", "ws", "--"]) {
        Parsed::Send(m) => assert_eq!((m.target.as_str(), m.text.as_str()), ("ws", "--")),
        other => panic!("{other:?}"),
    }
    // A tray or signal flag after `--` is text, not a form.
    match parse(&["ws", "--", "--inbox"]) {
        Parsed::Send(m) => assert_eq!(m.text, "--inbox"),
        other => panic!("{other:?}"),
    }
}

/// Postal mail after a bare `--`: the address first (`cmd_msg_v2` hands
/// `_postal_send_teach` the flags, `--` and the rest), or after a first
/// address the words after `--` are the text.
#[test]
fn postal_mail_after_dashes() {
    use super::postal::{self, Mail};
    let to = "a::abc.postal.bot";
    let mail = |text: &str, wake: bool, json: bool| {
        Parsed::Postal(Mail {
            to: to.into(),
            text: text.into(),
            wake,
            json,
        })
    };
    assert_eq!(parse(&[to, "--", "--help"]), mail("--help", true, false));
    assert_eq!(
        parse(&["--json", "--", to, "-x", "--no-wake"]),
        mail("-x --no-wake", true, true)
    );
    assert_eq!(parse(&[to, "--", "", "t"]), mail("t", true, false));
    assert_eq!(
        parse(&["--from", "--", to, "t"]),
        Parsed::Stop(format!("{}\n", postal::k2_only("--from", to)), Exit::Usage)
    );
    assert_eq!(
        parse(&["--", to]),
        Parsed::Stop(format!("{}\n", postal::usage(to)), Exit::Usage)
    );
    // Not an address after `--`: msg's own loop.
    assert_eq!(
        parse(&["--", "ws"]),
        Parsed::Stop(send::no_text(), Exit::Error)
    );
    // The flags before `--` are Postal mail's.
    assert_eq!(
        parse(&["--wake", "--no-wake", "--", to, "-t"]),
        mail("-t", false, false)
    );
}

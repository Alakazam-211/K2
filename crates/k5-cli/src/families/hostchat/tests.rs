use super::*;
use crate::exit::Exit;
use k2_client::brand::PRODUCT_NAME;

fn out(verb: &str, body: &str) -> String {
    let r = print::print(body, verb);
    assert_eq!((r.exit, r.stderr.as_str()), (Exit::Ok, ""), "{verb} {body}");
    r.stdout
}

#[test]
fn status_lines_as_the_shell_prints_them() {
    assert_eq!(
        out("status", r#"{"state":"running","installedVersion":"0.6.0","alarms":["a","b"],"voice":{"cert":{"daysLeft":3}}}"#),
        "Chat / Voice Hosting: running\nversion:         0.6.0\nalarms:          a, b\nTURN cert:       3 days left\n"
    );
    assert_eq!(
        out("status", r#"{"state":"x","pinnedVersion":null}"#),
        "Chat / Voice Hosting: x\nversion:         pin None\n"
    );
    assert_eq!(
        out(
            "job",
            r#"{"ok":true,"a":[],"b":"","c":null,"d":{"e":[1,"\u00e9"]},"f":0}"#
        ),
        "a:               []\nd:               {\"e\": [1, \"\\u00e9\"]}\nf:               0\n"
    );
}

#[test]
fn a_raise_part_way() {
    let r = print::print(
        r#"{"state":"x","mirror":{"kind":"dir","path":3}}"#,
        "status",
    );
    assert_eq!(r.exit, Exit::Error);
    assert!(
        r.stdout.starts_with("Chat / Voice Hosting: x\n"),
        "{}",
        r.stdout
    );
    assert!(
        r.stderr
            .ends_with("TypeError: unsupported operand type(s) for +: 'int' and 'str'\n"),
        "{}",
        r.stderr
    );
}

/// `_compute_json`: a key ending in `Token` first, the rest in order; a
/// value is one field whatever it holds.
#[test]
fn compute_json_puts_a_token_first() {
    assert_eq!(
        cj(&[
            ("phase", Field::S("drop-prev".into())),
            ("confirmToken", Field::S("t1".into()))
        ]),
        r#"{"confirmToken": "t1", "phase": "drop-prev"}"#
    );
    // `Token=` in a value is no secret key: it keeps its place.
    assert_eq!(
        cj(&[
            ("purge", Field::B("1".into())),
            ("keep", Field::B("0".into())),
            ("host", Field::S("aToken=b".into()))
        ]),
        r#"{"purge": true, "keep": false, "host": "aToken=b"}"#
    );
    // A newline in a value never splits it into keys.
    assert_eq!(
        cj(&[("sid", Field::S("own_a\nToken=b".into()))]),
        r#"{"sid": "own_a\nToken=b"}"#
    );
    // An empty secret is left out, as any empty value is.
    assert_eq!(
        cj(&[
            ("confirmToken", Field::S(String::new())),
            ("all", Field::B("1".into()))
        ]),
        r#"{"all": true}"#
    );
}

/// Every line that names the command names it by the brand's name (in a
/// build with `K2_BRAND_DIR=brand/xy` they say `xy`), never a typed `k2`
/// or `k5`.
#[test]
fn the_lines_say_the_brand_s_name() {
    let named = |line: &str| {
        assert!(line.contains(&format!("{CLI_NAME} ")), "{line}");
        if CLI_NAME != "k2" {
            assert!(!line.contains("k2 ") && !line.contains("k5 "), "{line}");
        }
    };
    let lines: &[&[&str]] = &[
        &["nope"],
        &["status", "--x"],
        &["status", "--voice"],
        &["status", "--media-tarball", "m"],
        &["upgrade", "--accept-data-loss"],
        &["act-as"],
        &["config", "--setup-url"],
        &["enable", "--tarball", ""],
        &["purge", "--confirm-hostname", ""],
    ];
    for &words in lines {
        let Plan::Bad(line) = parse(words) else {
            panic!("not a usage line: {words:?}")
        };
        named(&line);
    }
    for plan in [
        media::parse(&["install", "--url", ""]),
        users::parse(&["invite", "ann", "--role", ""]),
        admin::owner_sessions(&["list", "x"]),
        admin::owner_sessions(&["end"]),
        admin::owner_sessions(&["end", "x"]),
        admin::owner_sessions(&["nope"]),
        admin::owner_sessions(&["--x"]),
    ] {
        let Plan::Bad(line) = plan else {
            panic!("not a usage line: {plan:?}")
        };
        named(&line);
    }
    named(&out("status", r#"{"upgradeAvailable":true}"#));
    named(&out("status", r#"{"recoveryKeyInVault":true}"#));
    named(&out("rollback", r#"{"mediaCommand":"x"}"#));
    let tie = out("status", r#"{"mirror":{"tie":{"state":"pending"}}}"#);
    assert!(tie.contains(&format!("{PRODUCT_NAME} retries")), "{tie}");
}

/// `recording policy`'s usage lines name the command by the brand's name
/// (in a build with `K2_BRAND_DIR=brand/xy` they say `xy`), never a typed
/// `k2` or `k5`.
#[test]
fn recording_policy_lines_say_the_brand_s_name() {
    let lines: &[(&[&str], String)] = &[
        (
            &["policy", "x"],
            format!("{CLI_NAME} hostchat recording policy [--json] | {CLI_NAME} hostchat recording policy set KEY VALUE"),
        ),
        (
            &["policy", "--x"],
            format!("unknown flag --x ({CLI_NAME} hostchat recording policy [set KEY VALUE])"),
        ),
        (
            &["policy", "set"],
            format!("{CLI_NAME} hostchat recording policy set KEY VALUE [KEY VALUE \u{2026}] ({CLI_NAME} hostchat recording --help lists the keys)"),
        ),
        (
            &["policy", "set", "dm_enabled"],
            format!("{CLI_NAME} hostchat recording policy set KEY VALUE [KEY VALUE \u{2026}] ({CLI_NAME} hostchat recording --help lists the keys)"),
        ),
    ];
    for (words, hint) in lines {
        let Plan::Bad(line) = recording::parse(words) else {
            panic!("not a usage line: {words:?}")
        };
        assert_eq!(
            line,
            format!("{{\"error\":\"usage\",\"hint\":\"{hint}\"}}"),
            "{words:?}"
        );
        if CLI_NAME != "k2" {
            assert!(!line.contains("k2 ") && !line.contains("k5 "), "{line}");
        }
    }
    // A key error names no command: the same in every brand.
    let Plan::Bad(line) = recording::parse(&["policy", "set", "dm_enabled", "maybe"]) else {
        panic!("not a usage line")
    };
    assert_eq!(
        line,
        r#"{"error": "usage", "hint": "recording.dm_enabled is on or off"}"#
    );
}

/// A value flag as the last word: the shell's `_need_value` line. One
/// with an empty value: one plain line, exit 2, where the shell
/// stops on its own `_need_nonempty_value` line.
#[test]
fn a_value_flag_with_no_value_is_the_d6_line() {
    let want = |flag: &str| {
        Plan::Bad(format!(
            "Error: {flag} needs a value (try '{CLI_NAME} hostchat --help')"
        ))
    };
    let last = |flag: &str| Plan::Bad(format!("Error: {flag} takes a value"));
    assert_eq!(parse(&["enable", "--voice-url"]), last("--voice-url"));
    assert_eq!(parse(&["upgrade", "--tarball", ""]), want("--tarball"));
    // The first flag that has none, in the shell's order.
    assert_eq!(
        parse(&["status", "--public-url", "", "--bogus"]),
        want("--public-url")
    );
    assert_eq!(media::parse(&["probe", "--udp"]), last("--udp"));
    assert_eq!(
        media::parse(&["install", "--voice-url", ""]),
        want("--voice-url")
    );
    assert_eq!(users::parse(&["invite", "ann", "--email"]), last("--email"));
}

/// `owner-sessions`: the words as the shell reads them
/// (`_hostchat_owner_sessions`).
#[test]
fn owner_sessions_words() {
    use admin::Admin;
    let list = |json| Plan::Admin(Admin::OwnerSessions { json });
    assert_eq!(admin::owner_sessions(&[]), list(false));
    assert_eq!(admin::owner_sessions(&[""]), list(false));
    assert_eq!(admin::owner_sessions(&["--json"]), list(true));
    assert_eq!(admin::owner_sessions(&["list", "--json"]), list(true));
    assert_eq!(admin::owner_sessions(&["list", "-h"]), Plan::Shell);
    assert_eq!(
        admin::owner_sessions(&["revoke", "own_1"]),
        Plan::Admin(Admin::OwnerSessionsEnd {
            payload: r#"{"sid": "own_1"}"#.into(),
            label: "End owner chat session own_1".into(),
            json: false,
        })
    );
    assert_eq!(
        admin::owner_sessions(&["end", "--all", "--json"]),
        Plan::Admin(Admin::OwnerSessionsEnd {
            payload: r#"{"all": true}"#.into(),
            label: "End every owner chat session".into(),
            json: true,
        })
    );
    let usage = |hint: &str| Plan::Bad(crate::families::chat::bad_line(hint));
    assert_eq!(
        admin::owner_sessions(&["end", "--all", "own_1"]),
        usage(&format!(
            "{CLI_NAME} hostchat owner-sessions end <own_\u{2026}> | end --all"
        ))
    );
    assert_eq!(
        admin::owner_sessions(&["end", "sid_1"]),
        usage(&format!(
            "an owner session's id starts with own_ ({CLI_NAME} hostchat owner-sessions)"
        ))
    );
    assert_eq!(
        admin::owner_sessions(&["list", "--all"]),
        usage(&format!(
            "{CLI_NAME} hostchat owner-sessions [list] [--json]"
        ))
    );
}

/// `owner-sessions`'s lines name the command and the product by the
/// brand's names (in a build with `K2_BRAND_DIR=brand/xy` they say `xy`),
/// never a typed `k2`, `k5` or `K2`.
#[test]
fn owner_sessions_lines_say_the_brand_s_name() {
    let c = CLI_NAME;
    let usage = |hint: &str| Plan::Bad(crate::families::chat::bad_line(hint));
    let rows: &[(&[&str], String)] = &[
        (
            &["list", "x"],
            format!("{c} hostchat owner-sessions [list] [--json]"),
        ),
        (
            &["end"],
            format!("{c} hostchat owner-sessions end <own_\u{2026}> | end --all"),
        ),
        (
            &["end", "x"],
            format!("an owner session's id starts with own_ ({c} hostchat owner-sessions)"),
        ),
        (
            &["nope"],
            format!("{c} hostchat owner-sessions [list] | end <own_\u{2026}> | end --all"),
        ),
        (
            &["--x"],
            format!("unknown flag --x ({c} hostchat owner-sessions --help)"),
        ),
    ];
    for (words, hint) in rows {
        let plan = admin::owner_sessions(words);
        assert_eq!(plan, usage(hint), "{words:?}");
        let Plan::Bad(line) = plan else {
            unreachable!()
        };
        if c != "k2" {
            assert!(!line.contains("k2 ") && !line.contains("k5 "), "{line}");
        }
    }
    let line = admin::owner_sessions_person_only();
    assert!(
        line.contains(&format!("from a terminal outside {PRODUCT_NAME} (")),
        "{line}"
    );
    if PRODUCT_NAME != "K2" {
        assert!(!line.contains("K2"), "{line}");
    }
}

/// What the printer printed and the traceback it ended on, exit 1.
fn raise_of(verb: &str, body: &str) -> (String, String) {
    let r = print::print(body, verb);
    assert_eq!(r.exit, Exit::Error, "{verb} {body}");
    (r.stdout, r.stderr)
}

/// Python's traceback for a raise at `line` of the printer (Python 3.13
/// and later also print the source line under the frame).
fn tb_at(line: u32, exception: &str) -> String {
    format!(
        "Traceback (most recent call last):\n  File \"<string>\", line {line}, in <module>\n{exception}\n"
    )
}

/// The printer's Python as the shell holds it: line N is `[N - 1]`.
fn printer_python() -> Vec<&'static str> {
    let sh = include_str!("../../../../../cli/src/hostchat-voice.sh");
    let lines: Vec<&str> = sh.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.contains("K2_HC_VERB=\"$verb\" python3 -c '"))
        .expect("the printer's python3 -c");
    let len = lines[start..]
        .iter()
        .position(|l| *l == "'")
        .expect("the program's closing quote");
    lines[start..start + len].to_vec()
}

/// `status`: the recording's model step, after the recording line.
#[test]
fn speech_model_in_status() {
    let head = "Chat / Voice Hosting: x\nversion:         pin None\n";
    assert_eq!(
        out("status", r#"{"state":"x","recording":{"installed":true,"enabled":true,"version":"0.9.0","modelStep":{"state":"pending","reason":"a recording is live"}}}"#),
        format!("{head}recording:       on (recorder 0.9.0)\nspeech model:    update pending, retried: a recording is live\n")
    );
    assert_eq!(
        out(
            "status",
            r#"{"state":"x","recording":{"modelStep":{"state":"failed","reason":"bytes are not the pin"}}}"#
        ),
        format!("{head}speech model:    update failed, not retried: bytes are not the pin\n")
    );
    // No reason: `%s` of None.
    assert_eq!(
        out(
            "status",
            r#"{"state":"x","recording":{"modelStep":{"state":"pending"}}}"#
        ),
        format!("{head}speech model:    update pending, retried: None\n")
    );
    // Any state but "pending" reads as failed; the reason as `%s` prints it.
    assert_eq!(
        out(
            "status",
            r#"{"state":"x","recording":{"modelStep":{"state":"done","reason":3}}}"#
        ),
        format!("{head}speech model:    update failed, not retried: 3\n")
    );
    // No step, or one with no state: no line.
    assert_eq!(
        out(
            "status",
            r#"{"state":"x","recording":{"installed":true,"enabled":false}}"#
        ),
        format!("{head}recording:       off, recorder kept (recorder ?)\n")
    );
    assert_eq!(
        out(
            "status",
            r#"{"state":"x","recording":{"modelStep":{"state":""}}}"#
        ),
        head
    );
    // A step that isn't a dict raises at `if ms.get("state"):`.
    for (step, ty) in [(r#""pending""#, "str"), ("[1]", "list")] {
        let body = format!(r#"{{"state":"x","recording":{{"modelStep":{step}}}}}"#);
        assert_eq!(
            raise_of("status", &body),
            (
                head.to_string(),
                tb_at(
                    65,
                    &format!("AttributeError: '{ty}' object has no attribute 'get'")
                )
            )
        );
    }
    // A line after the step, moved down by it.
    assert_eq!(
        raise_of("status", r#"{"state":"x","voice":5}"#),
        (
            head.to_string(),
            tb_at(69, "AttributeError: 'int' object has no attribute 'get'")
        )
    );
}

/// `recording status`: the model step, after the model line.
#[test]
fn speech_model_in_recording_status() {
    let flags = "Sew flags:       none of the Sew 0.9.0 recording flags\n";
    assert_eq!(
        out("recording-status", r#"{"installed":true,"enabled":true,"model":"m1","modelStep":{"state":"pending","reason":"r"}}"#),
        format!("recording:       on\nmodel:           m1\nspeech model:    update pending, retried: r\n{flags}")
    );
    assert_eq!(
        out("recording-status", r#"{"installed":true,"model":"m1","modelStep":{"state":"failed"}}"#),
        format!("recording:       off\nmodel:           m1\nspeech model:    update failed, not retried: None\n{flags}")
    );
    assert_eq!(
        out("recording-status", r#"{"installed":true,"model":"m1"}"#),
        format!("recording:       off\nmodel:           m1\n{flags}")
    );
    assert_eq!(
        raise_of("recording-status", r#"{"model":"m1","modelStep":7}"#),
        (
            "recording:       not installed\nmodel:           m1\n".to_string(),
            tb_at(91, "AttributeError: 'int' object has no attribute 'get'")
        )
    );
    assert_eq!(
        raise_of(
            "recording-status",
            r#"{"model":"m1","modelStep":{},"ready":5}"#
        ),
        (
            format!("recording:       not installed\nmodel:           m1\n{flags}"),
            tb_at(102, "AttributeError: 'int' object has no attribute 'get'")
        )
    );
    // The lines the port reads are the shell's.
    let py = printer_python();
    for (n, text) in [
        (64, "    ms = rc.get(\"modelStep\") or {}"),
        (90, "    ms = v.get(\"modelStep\") or {}"),
    ] {
        assert_eq!(py[n - 1], text);
        assert_eq!(py[n], "    if ms.get(\"state\"):");
        assert!(
            py[n + 1].contains(r#"line("speech model", "%s: %s" % ("update pending, retried" if ms["state"] == "pending" else "update failed, not retried", ms.get("reason")))"#),
            "{}",
            py[n + 1]
        );
    }
}

/// The change verbs read `state` only on their own lines.
#[test]
fn where_it_raised_in_the_change_verbs() {
    let no_get = |ty: &str| format!("AttributeError: '{ty}' object has no attribute 'get'");
    for (verb, body, line, ty) in [
        ("recording-install", "[1]", 106, "list"),
        ("recording-enable", "5", 112, "int"),
        ("recording-disable", "5", 117, "int"),
        ("recording-uninstall", "5", 117, "int"),
    ] {
        assert_eq!(
            raise_of(verb, body),
            (String::new(), tb_at(line, &no_get(ty))),
            "{verb}"
        );
    }
}

/// Each `"<key>", <n>)` in print.rs (where it raised) names a line of the
/// printer's Python that reads `"<key>"`, so a line the shell adds or
/// drops shows here.
#[test]
fn where_it_raised_is_the_python_s_line() {
    let py = printer_python();
    let rs = include_str!("print.rs");
    let mut found = 0;
    let mut wrong = Vec::new();
    let mut from = 0;
    while let Some(at) = rs[from..].find("\", ") {
        let i = from + at;
        from = i + 1;
        let digits: String = rs[i + 3..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if digits.is_empty() || !rs[i + 3 + digits.len()..].starts_with(')') {
            continue;
        }
        let open = rs[..i].rfind('"').expect("the key's opening quote");
        let key = &rs[open + 1..i];
        let n: usize = digits.parse().expect("a line number");
        found += 1;
        let holds = (1..=py.len()).contains(&n) && py[n - 1].contains(&format!("\"{key}\""));
        if !holds {
            wrong.push(format!("\"{key}\", {n}"));
        }
    }
    assert!(found > 150, "only {found} found");
    assert_eq!(wrong, Vec::<String>::new());
}

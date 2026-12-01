use super::*;
use crate::families::traceback;
use k2_client::brand::{CLI_NAME, PRODUCT_NAME};

/// `text` as this build's brand says it: the command and product names
/// put in for `k2` and `K2`.
fn b(text: &str) -> String {
    text.replace("k2 ", &format!("{CLI_NAME} "))
        .replace("K2", PRODUCT_NAME)
}

fn report(words: &[&str]) -> Result<Report, String> {
    parse_report(words, &mut || b"from stdin".to_vec())
}

#[test]
fn a_report_s_words_and_checks() {
    let r = report(&["--category=bug", "--scope", "cli", "--command", "a x", "hi"]).unwrap();
    assert_eq!(
        (
            r.text.as_slice(),
            r.category.as_str(),
            r.scope.as_str(),
            r.command.as_str()
        ),
        (&b"hi"[..], "bug", "cli", "a x")
    );
    assert_eq!(report(&["-"]).unwrap().text, b"from stdin");
    assert!(report(&["--", "-x", "--json"]).unwrap().json);
    assert_eq!(report(&["--", "-x"]).unwrap().text, b"-x");
    for (words, line) in [
        (
            &["a", "b"][..],
            "usage: one text (quote it): k2 send-feedback \"<text>\"",
        ),
        (&["a", "--", "b"], "usage: one text (quote it)"),
        (
            &["--bogus"],
            "Unknown flag: --bogus (k2 send-feedback --help)",
        ),
        (&["--category"], "usage: --category bug|idea|praise|other"),
        (
            &["--category", "x", "a"],
            "usage: --category is bug, idea, praise or other",
        ),
        (&["--scope=", "a"], "usage: --scope cli|platform"),
        (
            &["--scope", "cli", "a"],
            "usage: --scope cli names the command you ran: --command \"<the command>\"",
        ),
        (
            &["--command", " \t", "a"],
            "usage: --command needs the command you ran",
        ),
        (
            &["--command", "a\nb", "a"],
            "usage: --command is the one line you ran, without a new line",
        ),
        (
            &["--diagnostics", "--diagnostics-preview"],
            "usage: --diagnostics or --diagnostics-preview, not both",
        ),
        (
            &[" \n"],
            "usage: k2 send-feedback \"<text>\" (or - for stdin). k2 send-feedback --help",
        ),
    ] {
        assert_eq!(report(words), Err(b(line)), "{words:?}");
    }
    assert!(report(&["--diagnostics-preview"]).is_ok());
}

#[test]
fn settings_words() {
    assert_eq!(
        parse_settings(&["--enabled", "yes", "--agents", "1", "--json"]),
        Ok(SettingsAsk {
            enabled: Some(true),
            agents: Some("on"),
            json: true,
            ..SettingsAsk::default()
        })
    );
    assert_eq!(
        parse_settings(&["--enabled", "x", "--bogus"]),
        Err("usage: --enabled takes on or off".into())
    );
    assert_eq!(
        parse_settings(&["--agents", "some"]),
        Err("usage: --agents takes off, cli or all".into())
    );
    assert!(parse_settings(&["--attach", " "])
        .unwrap_err()
        .starts_with("usage: --attach <parts"));
    assert!(
        parse_settings(&["--attach", "logs", "--agent-diagnostics", "on"])
            .unwrap_err()
            .ends_with("not both")
    );
}

#[test]
fn the_settings_page() {
    let page = render(br#"{"enabled":true,"agents":true,"agentPlatform":false,"agentsAsked":false,"agentAttach":["logs"],"attachParts":[{"id":"logs","label":"Recent logs"},{"id":"config","label":"Config \u00e9"}],"canSend":true,"message":"","service":{"message":"up"},"pending":2,"endpoint":"https://x"}"#);
    assert_eq!(
        String::from_utf8(page).unwrap(),
        b("Send feedback to K2 on this server\n  enabled:            on\n  agents report:      problems with K2 commands\n  answered:           not asked yet\n  agents may attach:  (the versions always go)\n    on   logs           Recent logs\n    off  config         Config \u{e9}\n  can send now:       yes\n  service:            up\n  waiting to send:    2\n  sends to:           https://x\n")
    );
    let old = render(br#"{"enabled":false,"agents":true,"agentDiagnostics":false,"canSend":false,"message":"off"}"#);
    assert_eq!(
        String::from_utf8(old).unwrap(),
        b("Send feedback to K2 on this server\n  enabled:            off\n  agents:             on\n  agent diagnostics:  off\n  can send now:       no\n    off\n  sends to:           \n")
    );
}

#[test]
fn the_list_and_the_result() {
    let l = list_reader(br#"{"items":[]}"#);
    assert_eq!(l.stdout, b("No feedback to K2 sent from here yet.\n"));
    let bad = list_reader(br#"{"items":[{"createdAt":"x"}]}"#);
    assert_eq!(
        bad.stderr,
        traceback(
            &[(9, "<module>")],
            "TypeError: unsupported operand type(s) for /: 'str' and 'int'"
        )
    );
    let sent =
        result(br#"{"item":{"id":"pf_1","state":"sent","category":"bug","hasDiagnostics":true}}"#);
    assert_eq!(
        sent.stdout,
        b("Sent to Alakazam Labs: pf_1 (bug).\n  The K2 details you approved are included.\n")
    );
    let queued =
        result(br#"{"item":{"id":"pf_1","state":"queued","category":"idea","errorMessage":5}}"#);
    assert_eq!(
        queued.stdout,
        "Saved on this server: pf_1 (idea). It sends when it can.\n"
    );
    assert_eq!(
        queued.stderr,
        traceback(
            &[(12, "<module>")],
            "TypeError: can only concatenate str (not \"int\") to str"
        )
    );
}

#[test]
fn the_replies_page_and_what_mark_read_sends() {
    let none = replies_reader(br#"{"tickets":[],"unread":0}"#, false);
    assert_eq!(none.stdout, b("No replies from the K2 team yet.\n"));
    let none = replies_reader(br#"{"tickets":[]}"#, true);
    assert_eq!(none.stdout, b("No unread replies from the K2 team.\n"));
    let body = br#"{"tickets":[{"ticketId":"t1","clientId":"pf_1","status":"fixed","statusLine":"Fixed in 0.46.21","closed":true,"canReply":false,"unread":1,"feedback":{"text":"The tab   froze when I opened a big log file and it never came back after a minute"},"replies":[{"replyId":"r0","kind":"reply","createdAt":0,"author":"Ada","text":"Looking.","unread":false},{"replyId":"r1","kind":"status","createdAt":0,"author":null,"text":null,"statusLine":"Fixed in 0.46.21","unread":true}],"answers":[{"messageId":"pfm_1","createdAt":0,"text":"Thanks!\nIt works.","state":"sent"}]}],"unread":1}"#;
    let page = replies_reader(body, false);
    let when = p::local_time(&Value::Float(0.0), "%Y-%m-%d %H:%M", 1).unwrap();
    assert_eq!(
        page.stdout,
        b(&format!("t1  Fixed in 0.46.21  your feedback pf_1  (1 unread)\n  you wrote: The tab froze when I opened a big log file and it never c...\n  {when}  Ada\n    Looking.\n  {when}  status: Fixed in 0.46.21  (new)\n  {when}  you answered (sent)\n    Thanks!\n    It works.\n  Still happening? k2 send-feedback \"<what you see now>\" --follows t1\n"))
    );
    assert_eq!(unread_ids(body).unwrap().as_deref(), Some(r#"{"replyIds": ["r1"]}"#));
    assert_eq!(unread_ids(br#"{"tickets":[]}"#).unwrap(), None);
    // An open one offers the answer; no status yet says so.
    let open = replies_reader(br#"{"tickets":[{"ticketId":"t2","clientId":"pf_2","canReply":true,"replies":[]}]}"#, false);
    assert_eq!(
        open.stdout,
        b("t2  no status yet  your feedback pf_2\n  Answer: k2 send-feedback reply pf_2 \"<your answer>\"\n")
    );
    // A reply whose text isn't a string: Python's AttributeError at its line.
    let bad = replies_reader(br#"{"tickets":[{"ticketId":"t","status":"new","clientId":"c","replies":[{"createdAt":0,"author":"x","text":5}]}]}"#, false);
    assert_eq!(bad.stderr, traceback(&[(22, "<module>")], "AttributeError: 'int' object has no attribute 'split'"));
}

#[test]
fn the_list_and_show_carry_the_news() {
    let l = list_reader(br#"{"items":[{"id":"pf_1","createdAt":0,"state":"sent","category":"bug","text":"x","mine":true,"statusLine":"Planned for 0.46.21","replyCount":2,"unreadReplies":1}]}"#);
    let when = p::local_time(&Value::Float(0.0), "%Y-%m-%d %H:%M", 1).unwrap();
    assert_eq!(
        l.stdout,
        format!("pf_1  sent      bug    {when}  x\n    status: Planned for 0.46.21\n    replies: 2  (1 new)\n")
    );
    let s = show_reader(br#"{"item":{"id":"pf_1","state":"sent","category":"bug","text":"x","statusLine":"Needs more from you","canReply":true,"news":[{"kind":"reply","at":0,"author":"Staff","text":"Which version?","unread":true},{"kind":"answer","at":0,"author":"the owner","text":"0.46.20","state":"queued"},{"kind":"status","at":0,"statusLine":"Needs more from you"}]}}"#);
    assert!(
        s.stdout.ends_with(&b(&format!("\nStatus: Needs more from you\n  {when}  Staff  (new)\n    Which version?\n  {when}  answer from the owner (queued)\n    0.46.20\n  {when}  status: Needs more from you\nAnswer it: k2 send-feedback reply pf_1 \"<your answer>\"\n"))),
        "{}",
        s.stdout
    );
    let closed = show_reader(br#"{"item":{"id":"pf_1","state":"sent","category":"bug","text":"x","statusLine":"Won't fix","closed":true,"ticketId":"t1","news":[]}}"#);
    assert!(closed.stdout.ends_with(&b("\nStatus: Won't fix\nStill happening? k2 send-feedback \"<what you see now>\" --follows t1\n")), "{}", closed.stdout);
    let bad = show_reader(br#"{"item":{"id":"pf_1","state":"sent","category":"bug","news":[{"kind":"reply","at":0,"text":5}]}}"#);
    assert_eq!(bad.stderr, traceback(&[(42, "<module>")], "AttributeError: 'int' object has no attribute 'split'"));
}

#[test]
fn a_reply_s_words_and_its_line() {
    let parse = |w: &[&str]| parse_reply(w, &mut || b"from stdin\n".to_vec());
    assert_eq!(parse(&["pf_1", "more detail"]), Ok(("pf_1".into(), b"more detail".to_vec(), false)));
    assert_eq!(parse(&["pf_1", "-", "--json"]), Ok(("pf_1".into(), b"from stdin\n".to_vec(), true)));
    let usage = Err(b("usage: k2 send-feedback reply <id> \"<text>\" (or - for stdin) [--json]"));
    for words in [&[][..], &["pf_1"], &["pf_1", "  "], &["pf_1", "a", "b"], &["-", "x"], &["pf_1", "x", "-"], &["pf_1", "--bogus", "x"]] {
        assert_eq!(parse(words), usage, "{words:?}");
    }
    let r = reply_reader(br#"{"id":"pf_1","messageId":"pfm_1","message":"Saved on this server; your answer goes to them as soon as it can."}"#);
    assert_eq!(
        r.stdout,
        b("Saved on this server; your answer goes to them as soon as it can. (pfm_1)\n  Check it with: k2 send-feedback show pf_1\n")
    );
}

#[test]
fn follows_is_read_like_the_shell() {
    assert_eq!(report(&["--follows", "t-1", "x"]).unwrap().follows, "t-1");
    assert_eq!(report(&["--follows=t-2", "x"]).unwrap().follows, "t-2");
    assert_eq!(report(&["x", "--follows"]), Err(b("usage: --follows <ticket id> (k2 send-feedback replies)")));
}

#[test]
fn surrogateescape() {
    let v = cp::env_text(b"a\xffb\"");
    assert_eq!(
        json::to_string(&v, &Options::default()).unwrap(),
        r#""a\udcffb\"""#
    );
}

/// `_sf_session_token` and `_sf_call` as [`sf_call`] reads them: every
/// request of the family goes through `_sf_call`, whose check comes
/// first.
#[test]
fn the_session_rule_is_the_shell_s() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/send-feedback.sh");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let rule = format!(
        "_sf_session_token() {{\n    [ -n \"$(_hook_sock)\" ] || return 0\n    _cli_skip_uds && return 0\n    if [ -z \"${{SCOPED_TOKEN:-}}\" ]; then\n        echo \"{}\" >&2\n        exit 3\n    fi\n    TOKEN=\"$SCOPED_TOKEN\"\n}}\n",
        NO_PASSPORT.replace(CLI_NAME, "k2")
    );
    assert!(
        text.contains(&rule),
        "send-feedback.sh no longer has {rule:?}"
    );
    assert!(text.contains("_sf_call() {\n    _sf_session_token\n    _compute_call \"$@\"\n}\n"));
    // No product-feedback route goes through `_compute_call` itself.
    for line in text.lines() {
        assert!(
            !(line.contains("_compute_call ") && line.contains("/cli/product-feedback")),
            "{line:?}"
        );
    }
    assert_eq!(text.matches("_sf_call ").count() - 1, 10);
}

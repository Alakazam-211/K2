use super::pair::{a2b_base64, b64url, token_body};
use super::outbox::{dead_reader, drop_reader};
use super::peers::{casefold, outbox_reader, peers_reader};
use super::pubkey::sha256;
use super::*;
use crate::families::shell_python;

fn cps(s: &str) -> Vec<u32> {
    s.chars().map(u32::from).collect()
}

#[test]
fn the_words() {
    assert_eq!(parse(&[]), Form::Usage);
    assert_eq!(parse(&["nope"]), Form::Usage);
    assert_eq!(
        parse(&["send", "a::b::c"]),
        Form::Send {
            to: "a::b::c".into(),
            text: String::new()
        }
    );
    assert_eq!(
        parse(&[
            "pair-start",
            "--label",
            "L",
            "--url=http://h:1",
            "--subdomain=s"
        ]),
        Form::PairStart(Ok(["L".into(), "s".into(), "http://h:1".into()]))
    );
    // A value flag as the last word: the shell's `_need_value` line.
    assert_eq!(
        parse(&["pair-start", "--label"]),
        Form::PairStart(Err((
            Exit::Usage,
            Some("Error: --label takes a value".into())
        )))
    );
    assert_eq!(
        parse(&["pair-start", "--pubkey", "x"]),
        Form::PairStart(Err((
            Exit::Usage,
            Some(format!(
                "{} fed pair-start: unknown arg: --pubkey",
                cli_name!()
            ))
        )))
    );
    assert_eq!(
        parse(&["pair-request", "--pubkey=k.pem", "--base-url", "u"]),
        Form::PairRequest(Ok([
            String::new(),
            String::new(),
            "u".into(),
            "k.pem".into()
        ]))
    );
    assert!(parse(&["pair-join", "-"]).reads_stdin());
    assert!(!parse(&["pair-join", "k2pair1:x"]).reads_stdin());
    assert_eq!(parse(&["enable"]), Form::Switch(true));
    assert_eq!(parse(&["disable", "x"]), Form::Switch(false));
    assert_eq!(parse(&["outbox"]), Form::Outbox(OutboxVerb::List));
    assert_eq!(parse(&["outbox", ""]), Form::Outbox(OutboxVerb::List));
    assert_eq!(parse(&["outbox", "dead", "x"]), Form::Outbox(OutboxVerb::Dead));
    assert_eq!(parse(&["outbox", "drop", "ab12cd34", "x"]), Form::Outbox(OutboxVerb::Drop("ab12cd34".into())));
    assert_eq!(parse(&["outbox", "drop"]), Form::Outbox(OutboxVerb::Drop(String::new())));
    assert_eq!(parse(&["outbox", "nope"]), Form::Outbox(OutboxVerb::Other));
}

#[test]
fn the_owner_s_verbs() {
    for w in [
        "pair-start",
        "pair-join",
        "pair-finish",
        "pair-verify",
        "confirm",
        "outbox",
    ] {
        assert!(parse(&[w]).owner_only().is_some(), "{w}");
    }
    for w in [
        "send",
        "pair-request",
        "pubkey",
        "peers",
        "status",
        "enable",
        "",
    ] {
        assert!(parse(&[w]).owner_only().is_none(), "{w}");
    }
    // 0.47.1: the list and the dead letters are the owner's; a drop goes
    // with the passport (the daemon answers with its card).
    assert!(parse(&["outbox", "dead"]).owner_only().is_some());
    assert!(parse(&["outbox", "nope"]).owner_only().is_some());
    assert!(parse(&["outbox", "drop", "ab12cd34"]).owner_only().is_none());
}

#[test]
fn the_outbox_s_head_dead_letters_and_drop() {
    let raw = br#"{"peers":[{"label":"far","queued":63,"oldest_age_secs":7200,"head":{"msg_uuid":"5678efgh-1","to":"sam","tries":7,"refusals":7,"last_error":"2xx but undelivered: spawn_failed"},"dead":1,"dead_letters":[{"msg_uuid":"1234abcd-1","reason":"not delivered: workspace_not_found","dead_at":"2026-12-07T09:00:00+00:00","to":"Sam"}]},{"fingerprint":"abcdefabcdefabcdef","head":{"msg_uuid":"x","tries":0}}],"total_queued":63}"#;
    assert_eq!(
        outbox_reader(raw).stdout,
        "far: 63 queued (oldest 7200s), 1 dead-lettered\n  head 5678efgh\u{2026} to sam: 7 tries, 7 refused, last error: 2xx but undelivered: spawn_failed\n  dead 1234abcd\u{2026} \u{2014} not delivered: workspace_not_found\nabcdefabcdef: 0 queued, 0 dead-lettered\ntotal queued: 63\n"
    );
    assert_eq!(
        dead_reader(raw).stdout,
        "2026-12-07T09:00:00+00:00  far  to Sam  1234abcd-1\n    not delivered: workspace_not_found\n"
    );
    assert_eq!(dead_reader(br#"{"peers":[]}"#).stdout, "no dead-lettered cross-server messages\n");
    let r = dead_reader(br#"{"error":"off"}"#);
    assert_eq!((r.stderr.as_str(), r.exit), (format!("{} fed outbox dead: off\n", cli_name!()).as_str(), Exit::Error));
    assert_eq!(dead_reader(b"[1]").exit, Exit::Error);

    let r = drop_reader(br#"{"ok":true,"dropped":"5678efgh-1","to":"sam","hint":"dropped"}"#);
    assert_eq!((r.stdout.as_str(), r.exit), ("dropped 5678efgh-1 (to sam): dropped\n", Exit::Ok));
    for (body, exit) in [
        (r#"{"ok":false,"error":{"code":"owner_only","hint":"the owner's"}}"#, Exit::Refused),
        (r#"{"ok":false,"error":{"code":"bad_id","hint":"no"}}"#, Exit::Usage),
        (r#"{"ok":false,"error":{"code":"id_required","hint":"no"}}"#, Exit::Usage),
        (r#"{"ok":false,"error":{"code":"not_found","hint":"no"}}"#, Exit::Error),
        (r#"{"error":"invalid or missing token"}"#, Exit::Error),
        ("", Exit::Error),
    ] {
        assert_eq!(drop_reader(body.as_bytes()).exit, exit, "{body}");
    }
    assert_eq!(
        drop_reader(br#"{"error":"invalid or missing token"}"#).stderr,
        format!("{} fed outbox drop: invalid or missing token\n", cli_name!())
    );
}

#[test]
fn base64_as_cpython_reads_it() {
    assert_eq!(a2b_base64(b"YWJj").unwrap(), b"abc");
    assert_eq!(a2b_base64(b"YWI=").unwrap(), b"ab");
    // Bytes outside the alphabet are skipped; the first full pad ends it.
    assert_eq!(a2b_base64(b"Y W\nJj").unwrap(), b"abc");
    assert_eq!(a2b_base64(b"YWI=YWJj").unwrap(), b"ab");
    assert_eq!(a2b_base64(b"YW").unwrap_err(), "Incorrect padding");
    assert_eq!(
        a2b_base64(b"YWJjZ===").unwrap_err(),
        "Invalid base64-encoded string: number of data characters (5) cannot be 1 more than a multiple of 4"
    );
    assert_eq!(b64url(b"abc"), "YWJj");
    assert_eq!(b64url(b"ab"), "YWI");
    assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
}

#[test]
fn a_token_as_the_shell_s_python_reads_it() {
    let good = format!("k2pair1:{}", b64url(r#"{"a":[1,"é"]}"#.as_bytes()));
    assert_eq!(
        token_body("pair-join", &cps(&format!("  {good}\n"))).unwrap(),
        "{\"offer\": {\"a\": [1, \"\\u00e9\"]}}"
    );
    let err = |step: &str, t: &str| token_body(step, &cps(t)).unwrap_err();
    let e = err("pair-finish", "k2pair1:abc");
    assert_eq!(
        e.stderr,
        format!(
            "{} fed pair-finish: expected a k2pair2:... token (got a k2pair1:... token)\n",
            cli_name!()
        )
    );
    assert_eq!(e.exit, Exit::Usage);
    // A mistyped token: none of what was typed is shown.
    let e = err("pair-join", "  s3cretXYZ-mistyped\n");
    assert_eq!(
        e.stderr,
        format!(
            "{} fed pair-join: expected a k2pair1:... token (got text that isn't a pairing token; not shown)\n",
            cli_name!()
        )
    );
    assert!(!e.stderr.contains("s3cret"), "{}", e.stderr);
    assert_eq!(e.exit, Exit::Usage);
    let e = err("pair-verify", "k2pair3:YWJjZ");
    assert_eq!(
        e.stderr,
        format!("{} fed pair-verify: the token is damaged (Invalid base64-encoded string: number of data characters (5) cannot be 1 more than a multiple of 4)\n", cli_name!())
    );
    let e = err("pair-verify", &format!("k2pair3:{}", b64url(b"nope")));
    assert_eq!(
        e.stderr,
        format!(
            "{} fed pair-verify: the token is damaged (Expecting value: line 1 column 1 (char 0))\n",
            cli_name!()
        )
    );
    let e = err("pair-verify", &format!("k2pair3:{}", b64url(&[0xff])));
    assert!(
        e.stderr
            .contains("('utf-8' codec can't decode byte 0xff in position 0: invalid start byte)"),
        "{}",
        e.stderr
    );
}

#[test]
fn the_pairing_answers() {
    let r = pair::reader("pair-start", br#"{"offer":{"x":1}}"#);
    assert_eq!(
        r.stdout,
        format!("Send this to the other server owner (valid 10 minutes, single use):\nk2pair1:{}\nThey run: {} fed pair-join --token-stdin (and paste it), and send you back a k2pair2: token.\n", b64url(br#"{"x":1}"#), cli_name!())
    );
    let r = pair::reader("pair-verify", br#"{"sas":"12-34","peer_fingerprint":"ab"}"#);
    assert_eq!(
        r.stdout,
        format!(
            "Your pairing code: 12-34\nIf both codes match, run: {} fed confirm ab 12-34\n",
            cli_name!()
        )
    );
    let r = pair::reader("pair-finish", br#"{"reveal":{}}"#);
    assert_eq!(r.exit, Exit::Error);
    assert!(r
        .stderr
        .ends_with("  File \"<string>\", line 24, in <module>\nKeyError: 'sas'\n"));
    let r = pair::reader("pair-join", br#"{"error":"nope"}"#);
    assert_eq!(r.stderr, format!("{} fed pair-join: nope\n", cli_name!()));
    let r = pair::reader("pair-join", b"[1]");
    assert_eq!(r.stderr, format!("{} fed pair-join: [1]\n", cli_name!()));
    let r = pair::reader("pair-join", b"");
    assert_eq!(r.exit, Exit::Error);
    assert!(r.stderr.contains("no answer from the daemon"));
}

#[test]
fn the_switch_readers() {
    let r = switch_reader(br#"{"federationEnabled":true}"#, "");
    assert_eq!(
        r.stdout,
        "Connect agents across servers: on (this server)\n"
    );
    let r = switch_reader(b"{}", " status");
    assert_eq!(
        r.stdout,
        "Connect agents across servers: off (this server)\n"
    );
    let r = switch_reader(b"[]", " status");
    assert_eq!(
        r.stderr,
        format!(
            "{} fed status: unexpected response from /cli/settings/get\n",
            cli_name!()
        )
    );
}

#[test]
fn sha256_vectors() {
    let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    assert_eq!(
        hex(sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(sha256(&[b'a'; 1000])),
        "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
    );
}

#[test]
fn casefold_folds_what_lower_does_not() {
    assert_eq!(casefold("Straße"), "strasse");
    assert_eq!(casefold("ΣΑΣ ς"), "σασ σ");
    assert_eq!(casefold("ﬁle"), "file");
}

#[test]
fn peers_in_order() {
    let raw = br#"{"peers":[{"label":"zeta","subdomain":"z","fingerprint":"0123456789abcdefXYZ","trust":"pinned"},{"subdomain":"Alpha","base_url":"https://a.example/x","repair_recommended":true,"address_notice":{"status":"pending","target":{"subdomain":"new"},"attempts":2,"last_error":"down"}},{"fingerprint":"ffff","address_notice":{"status":"failed","target":{"base_url":"http://b"}}}]}"#;
    let r = peers_reader(raw);
    let cli = cli_name!();
    assert_eq!(r.exit, Exit::Ok);
    assert_eq!(
        r.stdout,
        // The peer's label in this brand's zone.
        crate::shell_words::named(&format!("Peers (3):\n  https://a.example/x  trust=?  fp=\u{2026}\n      older pairing code: messages still work; pairing again recommended (Settings \u{2192} Network \u{2192} Connected Servers \u{2192} Pair again, or {cli} fed pair-start)\n      address notice: pending -> new (attempts 2; last error: down)\n  \u{2014}  trust=?  fp=ffff\u{2026}\n      address notice: FAILED -> http://b (?): \n  z.k2.dev  trust=pinned  fp=0123456789abcdef\u{2026}  label=zeta\n"))
    );
    let r = peers_reader(br#"{"peers":[]}"#);
    assert!(r.stdout.starts_with("No paired servers yet.\n"));
    let r = peers_reader(br#"{"error":{"code":"federation_off"}}"#);
    assert_eq!(r.stderr, format!("{cli} fed peers: federation_off\n"));
    let r = peers_reader(br#"{"peers":["x"]}"#);
    assert_eq!(r.exit, Exit::Error);
    assert!(r.stderr.ends_with("  File \"<string>\", line 27, in <module>\n  File \"<string>\", line 27, in <lambda>\n  File \"<string>\", line 19, in _shown\nAttributeError: 'str' object has no attribute 'get'\n"), "{}", r.stderr);
    let r = peers_reader(br#"{"peers":7}"#);
    assert!(r
        .stderr
        .ends_with("TypeError: 'int' object is not iterable\n"));
    let r = peers_reader(b"nope");
    assert_eq!(
        r.stderr,
        format!("{cli} fed peers: could not parse response\n")
    );
}

/// A peer saved by a bare name is shown under the zone the daemon dials it
/// under, not this build's own.
#[test]
fn a_bare_peer_is_shown_under_the_zone_it_has() {
    let raw = br#"{"peers":[{"label":"a","subdomain":"atlas","host":"atlas.k2.dev","fingerprint":"aa"},{"label":"b","subdomain":"bora","host":"bora.k5.dev","fingerprint":"bb"},{"label":"e","subdomain":"ella","fingerprint":"ee"}]}"#;
    let r = peers_reader(raw);
    assert_eq!(r.exit, Exit::Ok);
    let lines: Vec<&str> = r.stdout.lines().collect();
    assert!(lines[1].starts_with("  atlas.k2.dev  "), "{}", r.stdout);
    assert!(lines[2].starts_with("  bora.k5.dev  "), "{}", r.stdout);
    let own = format!("  ella{}  ", k2_client::hosts::ZONE_SUFFIX);
    assert!(lines[3].starts_with(&own), "a daemon that sends no host: {}", r.stdout);
}

#[test]
fn the_outbox() {
    let raw = br#"{"peers":[{"label":"acme","queued":2,"oldest_age_secs":30,"dead":1,"dead_letters":[{"msg_uuid":"0123456789","reason":"gone"}]},{"fingerprint":"abcdefabcdefabcdef"}],"total_queued":2}"#;
    let r = outbox_reader(raw);
    assert_eq!(
        r.stdout,
        "acme: 2 queued (oldest 30s), 1 dead-lettered\n  dead 01234567\u{2026} \u{2014} gone\nabcdefabcdef: 0 queued, 0 dead-lettered\ntotal queued: 2\n"
    );
    let r = outbox_reader(br#"{"peers":[]}"#);
    assert_eq!(
        r.stdout,
        "outbox: empty (no queued or dead-lettered cross-server messages)\n"
    );
    let r = outbox_reader(br#"{"error":"off"}"#);
    assert_eq!(
        (r.stderr.as_str(), r.exit),
        (
            format!("{} fed outbox: off\n", cli_name!()).as_str(),
            Exit::Error
        )
    );
    let r = outbox_reader(b"7");
    assert!(r.stderr.ends_with(
        "  File \"<string>\", line 6, in <module>\nTypeError: argument of type 'int' is not iterable\n"
    ));
}

/// The lines the tracebacks name are the shell's lines.
#[test]
fn the_traceback_lines_are_the_shell_s() {
    let peers = shell_python("federation.sh", "\"/cli/federation/peers\"");
    for (line, has) in [
        (19, "return ((p.get('label') or '').strip()"),
        (20, "(p.get('fingerprint') or '')[:12]"),
        (22, "b = (p.get('base_url')"),
        (26, "return b.split('/')[0]"),
        (27, "peers = sorted(peers"),
        (34, "sub = (p.get('subdomain') or '').strip()"),
        (35, "base = (p.get('base_url')"),
        (46, "fp = (p.get('fingerprint') or '')[:16]"),
        (53, "st = n.get('status')"),
        (54, "tgt = n.get('target')"),
        (55, "new_addr = (tgt.get('subdomain')"),
    ] {
        assert!(
            peers[line - 1].contains(has),
            "peers line {line}: {}",
            peers[line - 1]
        );
    }
    // The outbox's Python ends on its last line (`…\")"`), so it is cut
    // here: from its `-c "` to the `;;` after it.
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cli/src/federation.sh");
    let text = std::fs::read_to_string(&path).unwrap();
    let body = &text[text.find("/cli/federation/outbox\"").expect("the outbox")..];
    let body = &body[body.find("python3 -c \"").expect("its Python") + "python3 -c \"".len()..];
    let body = &body[..body.find("\n            ;;").expect("its end")];
    let outbox: Vec<&str> = body.split('\n').collect();
    for (line, has) in [
        (6, "if 'error' in d:"),
        (7, "str(d['error'])"),
        (8, "peers = d.get('peers', [])"),
        (12, "for p in peers:"),
        (13, "who = p.get('label')"),
        (14, "p.get('queued',0)"),
        (15, "p.get('oldest_age_secs')"),
        (18, "p.get('dead',0)"),
        (20, "h = p.get('head')"),
        (21, "if h and h.get('tries'):"),
        (22, "h.get('msg_uuid','')[:8]"),
        (23, "p.get('dead_letters', [])[:5]"),
        (24, "dl.get('msg_uuid','')[:8]"),
        (25, "d.get('total_queued',0)"),
    ] {
        assert!(
            outbox[line - 1].contains(has),
            "outbox line {line}: {}",
            outbox[line - 1]
        );
    }
}

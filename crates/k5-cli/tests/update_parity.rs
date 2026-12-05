//! `k5-cli update` against the shell CLI's `cli/k2 update`, on the parity
//! rig ([`common::parity`]): the same requests, stdout, stderr and exit
//! code, and the same programs run with the same arguments.
//!
//! GitHub is never asked: a stub `curl` first on `PATH`, on every side,
//! answers `https://<one of GitHub's hosts>/…`: a redirect when the
//! case's `UPDATE_GH_HOPS` has a line `<url> <where>` for it (it prints
//! <where> as `-w '%{redirect_url}'` does, exit 0), else
//! `UPDATE_GH_BODY` into the `-o` file and exit `UPDATE_GH_RC`. It writes
//! `UPDATE_GH_ERR` on stderr (noise when it is not set), and logs its
//! arguments (the `-o` file as `<body file>`: its folder is random),
//! its folder and the settings curl reads (proxies, CA files, its config
//! file's places) to the rig's tool log, which must be the same on every
//! side. Any other `https://` address is logged as unexpected and
//! refused; anything else (the daemon's `/boot-status`) runs the real
//! curl against the stub daemon.
//!
//! - `--cli [--check|-c]`: the daemon on our version, another one (with a
//!   `v`, Python's whitespace around it, on two lines, a key twice), none
//!   in the answer, not a string, not JSON, a 500 that says one, an empty
//!   reply, a reset, not HTTP, nothing listening, an answer too slow (4 s),
//!   a passport, another host setting (still 127.0.0.1), the bulletin
//!   (no line), the flags in any order, the gates; a port that is no port
//!   goes to the shell.
//! - `update`, `--app`: the newest tag, none (`unknown`), not a string,
//!   with newlines after it, not JSON, a list, nothing, curl failing
//!   (before and after an answer, with curl's message, with none, with
//!   noise), no temp folder for mktemp, the proxy settings passed
//!   through, no daemon (no gate), the virtual desktop's guard, the forms
//!   the words pick; `--help` goes to the shell (which prints the usage
//!   and asks nothing, with or without a daemon).
//! - `--list`: releases (a pre-release, no date, a date that is a list),
//!   none, an object, a raise part way, curl failing (with and without an
//!   answer), not JSON, the flags around it, no daemon.
//! - air-gap (`update`, `--app`, `--list`): on and off by `K2_AIRGAP` (and
//!   it winning over the file), by `settings.json` (true, false, a true
//!   anywhere), the file unreadable (a value that is neither, a key with
//!   no value, a folder, a link to nothing), none; with no daemon too;
//!   `--cli` and `--help` are not refused.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;
use k5_cli::families::update;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

const VERB: &str = "update";

/// What the stub curl writes down for a GitHub call.
const LOGGED: &[&str] = &[
    "HOME",
    "CURL_HOME",
    "XDG_CONFIG_HOME",
    "http_proxy",
    "HTTP_PROXY",
    "https_proxy",
    "HTTPS_PROXY",
    "all_proxy",
    "ALL_PROXY",
    "no_proxy",
    "NO_PROXY",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "CURL_SSL_BACKEND",
    "SSLKEYLOGFILE",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
];

/// A rig whose `PATH` starts with the stub curl.
fn rig(tag: &str) -> Rig {
    let mut rig = Rig::new(VERB, tag);
    // The --cli form's lines name the product and the command by the brand.
    rig.brand_words = true;
    let shim = rig.dir.join("shim");
    std::fs::create_dir_all(&shim).unwrap();
    let path = std::env::var_os("PATH").expect("a PATH to run the tests with");
    let real = std::env::split_paths(&path)
        .map(|d| d.join("curl"))
        .find(|p| p.is_file())
        .expect("a curl on PATH");
    let log = rig.dir.join("tools.log");
    let vars: Vec<String> = LOGGED
        .iter()
        .map(|n| format!("printf '{n}=%s\\n' \"${{{n}-<unset>}}\""))
        .collect();
    let script = format!(
        r#"#!/bin/sh
url=""
for a in "$@"; do
    case "$a" in https://*) url="$a" ;; esac
done
case "$url" in
    "") exec '{real}' "$@" ;;
    https://api.github.com/*|https://github.com/*|https://objects.githubusercontent.com/*|https://release-assets.githubusercontent.com/*)
        out=""
        {{
            printf 'curl'
            prev=""
            for a in "$@"; do
                if [ "$prev" = "-o" ]; then out="$a"; printf ' [<body file>]'; else printf ' [%s]' "$a"; fi
                prev="$a"
            done
            printf '\n'
            printf 'pwd=%s\n' "$(pwd)"
            {vars}
        }} >> '{log}'
        prev=""
        for a in "$@"; do [ "$prev" = "-o" ] && out="$a"; prev="$a"; done
        if [ "${{UPDATE_GH_ERR+x}}" = x ]; then
            printf '%s' "$UPDATE_GH_ERR" >&2
        else
            printf 'curl: noise on stderr\n' >&2
        fi
        to=$(printf '%s\n' "${{UPDATE_GH_HOPS-}}" | while read -r from where; do
            if [ "$from" = "$url" ]; then printf '%s' "$where"; fi
        done)
        if [ -n "$to" ]; then printf '%s' "$to"; exit 0; fi
        if [ -n "$out" ]; then
            printf '%s' "${{UPDATE_GH_BODY-}}" > "$out"
        else
            printf '%s' "${{UPDATE_GH_BODY-}}"
        fi
        exit "${{UPDATE_GH_RC:-0}}"
        ;;
    *)
        printf 'UNEXPECTED %s\n' "$url" >> '{log}'
        exit 97
        ;;
esac
"#,
        real = real.display(),
        log = log.display(),
        vars = vars.join("\n            "),
    );
    let curl = shim.join("curl");
    std::fs::write(&curl, script).unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    rig.path_first = Some(shim);
    rig.tool_log = Some(log);
    rig
}

fn ours() -> &'static str {
    k5_cli::embedded::version()
}

fn version(v: &str) -> Reply {
    ok(&format!(r#"{{"phase":"ready","version":"{v}"}}"#))
}

fn gh(body: &str) -> Vec<(&'static str, String)> {
    vec![("UPDATE_GH_BODY", body.to_string())]
}

fn gh_rc(body: &str, rc: i32) -> Vec<(&'static str, String)> {
    vec![
        ("UPDATE_GH_BODY", body.to_string()),
        ("UPDATE_GH_RC", rc.to_string()),
    ]
}

fn gh_err(body: &str, rc: i32, err: &str) -> Vec<(&'static str, String)> {
    vec![
        ("UPDATE_GH_BODY", body.to_string()),
        ("UPDATE_GH_RC", rc.to_string()),
        ("UPDATE_GH_ERR", err.to_string()),
    ]
}

fn with(env: Vec<(&'static str, String)>, c: Case) -> Case {
    Case { env, ..c }
}

/// No temp folder for mktemp: its error names a random file on macOS, so
/// the two sides' stderr is compared with that name masked.
fn no_tmpdir(c: Case) -> Case {
    Case {
        no_tmpdir: true,
        compare: Compare::MktempName,
        ..c
    }
}

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

/// Whether this brand's shell refuses `c`: every brand but k2's shell
/// refuses the App and list forms, which download from K2's feeds
/// (`_k2_feed_guard`, the k5-bridge section's stand-in).
/// A row a gate answers before the router (exit 2: a port setting that
/// is no port; exit 3: the virtual desktop's guard) is the gate's answer
/// on both sides, in every brand.
fn shell_refuses(c: &Case) -> bool {
    SHELL_REFUSES_FEEDS
        && matches!(update::form(c.args), update::Form::App | update::Form::List)
        && !matches!(c.code, 2 | 3)
}

/// Whether `c` is the help in a brand whose binary has its own page for it
/// (`update::OWN_HELP`: releases not on GitHub, brand k5): the shell's
/// usage names GitHub, the binary's names its own feed
/// (`update::feed_usage`), so there is no shell text to match.
fn own_help(c: &Case) -> bool {
    update::OWN_HELP && update::form(c.args) == update::Form::Help
}

/// The help in a brand with its own page ([`own_help`]): the binary prints
/// `update::feed_usage()` and nothing else, exit 0, with nothing sent and
/// no program run; the shell still prints its own usage (exit 0, nothing
/// sent: help never refuses).
fn check_own_help(rig: &Rig, c: &Case) {
    let name = c.name;
    rig.prepare(Side::Bash, c);
    let shell = rig.run(true, c);
    let sent = rig.read(Side::Bash, false, name);
    assert_eq!(shell.code, Some(0), "{name}: the shell's help: {shell:?}");
    assert!(
        shell.stdout.starts_with(&format!("Usage: {} update ", k2_client::brand::CLI_NAME)),
        "{name}: the shell's help: {shell:?}"
    );
    assert!(sent.is_empty(), "{name}: the shell's help sent a request");
    rig.take_tool_log();
    let (out, sent) = rig.binary(c, false);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (Some(0), update::feed_usage().as_str(), ""),
        "{name}: the binary's own help"
    );
    assert!(sent.is_empty(), "{name}: the binary's help sent {sent:?}");
    assert_eq!(
        rig.take_tool_log(),
        "",
        "{name}: the binary's help ran a program"
    );
    assert!(
        !update::feed_usage().contains("GitHub"),
        "this brand's help names GitHub"
    );
}

/// The binary's run of a form this brand's shell refuses: it answers it
/// itself (never the shell's refusal), and asks only this brand's own feed
/// (`update::LATEST_URL` or `LIST_URL`, which the stub curl doesn't
/// answer: `UNEXPECTED`), never GitHub. Its answers from its own feed are
/// the update family's tests' (src/families/update.rs).
fn binary_keeps_to_its_feed(rig: &Rig, c: &Case) -> String {
    let (out, _) = rig.binary(c, false);
    let log = rig.take_tool_log();
    let name = c.name;
    assert_ne!(
        out.stderr,
        format!("{SHELL_FEED_REFUSAL}\n"),
        "{name}: the binary handed it to the shell"
    );
    assert_ne!(out.code, Some(69), "{name}: handed to the shell: {out:?}");
    for line in log.lines() {
        let url = line
            .strip_prefix("UNEXPECTED ")
            .unwrap_or_else(|| panic!("{name}: the binary asked GitHub: {line}\n{log}"));
        assert!(
            url == update::LATEST_URL || url == update::LIST_URL,
            "{name}: the binary asked {url}, not its own feed\n{log}"
        );
    }
    assert!(
        !update::LATEST_URL.contains("github") && !update::LATEST_URL.contains("k2-feed"),
        "this brand's feed is K2's: {}",
        update::LATEST_URL
    );
    log
}

/// `c` in this brand: brand k2's shell and the binary answer alike
/// ([`Rig::check`]); in every other brand a form the shell refuses is the
/// shell's refusal ([`Rig::check_shell_refuses_feed`]) and the binary
/// keeping to its own feed ([`binary_keeps_to_its_feed`]), and the help is
/// the binary's own page ([`check_own_help`]).
fn check(rig: &Rig, c: &Case) {
    if shell_refuses(c) {
        rig.check_shell_refuses_feed(c);
        binary_keeps_to_its_feed(rig, c);
    } else if own_help(c) {
        check_own_help(rig, c);
    } else {
        rig.check(c);
    }
}

/// The binary answers `c` itself: with no python3 on `PATH` it prints
/// what it prints with one, where a hand-off says Python is missing (69).
fn assert_native(rig: &Rig, c: &Case) {
    let (out, _) = rig.binary(c, true);
    rig.take_tool_log();
    assert_ne!(
        out.code,
        Some(69),
        "{}: handed to the shell: {out:?}",
        c.name
    );
}

#[test]
fn update_cli_answers_as_the_shell_does() {
    let rig = rig("cli");
    let port = PORT.to_string();
    let v = vec![
        // covers: update
        case(
            "--cli, the daemon on our version",
            &["--cli"],
            &[],
            vec![version(ours())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli --check, the daemon on another version",
            &["--cli", "--check"],
            &[],
            vec![version("v0.0.1")],
            owner_and_port,
            0,
            1,
        ),
        case(
            "-c before --cli, another version",
            &["-c", "--cli", "x"],
            &[],
            vec![version("0.0.2")],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--app then --cli",
            &["--app", "--cli"],
            &[],
            vec![version(ours())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, Python's whitespace and a v around it",
            &["--cli"],
            &[],
            vec![ok(r#"{"version":"  v0.0.3 \u001c\n"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, a version on two lines",
            &["--cli"],
            &[],
            vec![ok(r#"{"version":"0.1\n0.2"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, the key twice",
            &["--cli"],
            &[],
            vec![ok(r#"{"version":"0.0.4","version":"0.0.5"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, only a v",
            &["--cli"],
            &[],
            vec![ok(r#"{"version":"v"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, no version in the answer",
            &["--cli"],
            &[],
            vec![ok(r#"{"view":"public","phase":"ready"}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, a version that is not a string",
            &["--cli"],
            &[],
            vec![ok(r#"{"version":46}"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, not JSON",
            &["--cli"],
            &[],
            vec![ok("<html>")],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, a list",
            &["--cli"],
            &[],
            vec![ok(r#"["version"]"#)],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, a 500 that says a version",
            &["--cli"],
            &[],
            vec![Reply::Answer(500, r#"{"version":"0.0.6"}"#.into())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, the bulletin in the answer",
            &["--cli"],
            &[],
            vec![ok(&format!(
                r#"{{"version":"{}","bulletin":{{"day":"2026-11-17","unread":true,"key":"ab12"}}}}"#,
                ours()
            ))],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, an empty reply",
            &["--cli"],
            &[],
            vec![Reply::Close],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, a reset",
            &["--cli", "--check"],
            &[],
            vec![Reply::Reset],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, not HTTP",
            &["--cli"],
            &[],
            vec![Reply::Raw(GARBAGE.to_vec())],
            owner_and_port,
            0,
            1,
        ),
        case(
            "--cli, an answer too slow",
            &["--cli"],
            &[],
            vec![Reply::Hang(Duration::from_secs(5))],
            owner_and_port,
            0,
            1,
        ),
        with(
            vec![("K2_PORT", dead_port())],
            case(
                "--cli -c, nothing listening",
                &["--cli", "-c"],
                &[],
                vec![],
                owner_only,
                0,
                0,
            ),
        ),
        with(
            with_passport(&[]),
            case(
                "--cli, a passport",
                &["--cli"],
                &[],
                vec![version(ours())],
                nothing,
                0,
                1,
            ),
        ),
        with(
            vec![("K2_HOST", "127.0.0.9".into()), ("K2_PORT", port.clone())],
            case(
                "--cli, another host setting: still 127.0.0.1",
                &["--cli"],
                &[],
                vec![version("0.0.7")],
                owner_only,
                0,
                1,
            ),
        ),
        case("--cli, the gate", &["--cli"], &[], vec![], nothing, 1, 0),
        with(
            vec![("K2_NO_OWNER_FALLBACK", "1".into())],
            case(
                "--cli, the virtual desktop's guard",
                &["--cli"],
                &[],
                vec![],
                owner_and_port,
                3,
                0,
            ),
        ),
        shell(with(
            vec![("K2_PORT", "1x".into())],
            case(
                "--cli, a port that is no port",
                &["--cli"],
                &[],
                vec![],
                owner_only,
                2,
                0,
            ),
        )),
    ];
    for c in &v {
        check(&rig, c);
    }
    assert_native(&rig, &v[0]);
}

#[test]
fn update_app_answers_as_the_shell_does() {
    let rig = rig("app");
    let newest = r#"{"tag_name":"v0.46.20","name":"K2 0.46.20","prerelease":false}"#;
    let v = vec![
        with(
            gh(newest),
            case("the newest release", &[], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh(newest),
            case("--app", &["--app"], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh(newest),
            case(
                "--cli then --app, and words skipped",
                &["--cli", "x", "--app", "--check"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        // 0.46.20: another product's tag (0.47.0 is K5) is named, with no
        // download lines.
        with(
            gh(r#"{"tag_name":"v0.47.0","prerelease":false}"#),
            case("another product's release", &[], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh(r#"{"tag_name":"v0.47.0-rc1"}"#),
            case("another product's prerelease", &["--app"], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh(r#"{"message":"API rate limit exceeded"}"#),
            case("no tag: unknown", &[], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh(r#"{"tag_name":null}"#),
            case(
                "a tag that is not a string",
                &[],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh("{\"tag_name\":\"v1 \\u00e9\\n\\n\"}\n\n"),
            case(
                "newlines after the tag",
                &[],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh("<html>"),
            case("not JSON", &[], &[], vec![], owner_and_port, 1, 0),
        ),
        with(
            gh("[1]"),
            case("a list", &[], &[], vec![], owner_and_port, 1, 0),
        ),
        with(
            gh(""),
            case("nothing", &[], &[], vec![], owner_and_port, 1, 0),
        ),
        with(
            gh_rc("", 6),
            case("curl fails", &[], &[], vec![], owner_and_port, 1, 0),
        ),
        with(
            gh_rc(newest, 56),
            case(
                "curl fails after an answer",
                &[],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        with(
            gh_err(
                "<html>404</html>",
                22,
                "curl: (22) The requested URL returned error: 404\nmore\n",
            ),
            case(
                "curl fails with its message",
                &["--app"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        with(
            gh_err("", 28, ""),
            case(
                "curl fails and says nothing",
                &[],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        no_tmpdir(with(
            gh(newest),
            case(
                "no temp folder for mktemp",
                &[],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        )),
        with(
            [
                gh(newest),
                vec![
                    ("https_proxy", "http://127.0.0.1:9".into()),
                    ("NO_PROXY", "example.com".into()),
                    ("CURL_HOME", "/nowhere/curl-home".into()),
                    ("SSL_CERT_FILE", "/nowhere/ca.pem".into()),
                ],
            ]
            .concat(),
            case(
                "curl's settings reach curl",
                &["--app"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh(newest),
            case("no daemon: no gate", &[], &[], vec![], nothing, 0, 0),
        ),
        with(
            [gh(newest), vec![("K2_PORT", "1x".into())]].concat(),
            case(
                "--app, a port that is no port: refused first",
                &["--app"],
                &[],
                vec![],
                owner_only,
                2,
                0,
            ),
        ),
        with(
            [gh(newest), vec![("K2_NO_OWNER_FALLBACK", "1".into())]].concat(),
            case(
                "the virtual desktop's guard",
                &["--app"],
                &[],
                vec![],
                owner_and_port,
                3,
                0,
            ),
        ),
        with(
            gh(newest),
            case(
                "--check alone: the app",
                &["--check"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh(newest),
            case(
                "-c and -l: the app",
                &["-c", "-l"],
                &[],
                vec![],
                nothing,
                0,
                0,
            ),
        ),
        with(
            gh(newest),
            case(
                "--cli, then --app last",
                &["--cli", "-c", "--app"],
                &[],
                vec![],
                nothing,
                0,
                0,
            ),
        ),
        shell(with(
            gh(newest),
            case(
                "--help: the shell's",
                &["--help"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        )),
        shell(with(
            gh(newest),
            case(
                "--cli -h, no daemon: the shell's",
                &["--cli", "-h"],
                &[],
                vec![],
                nothing,
                0,
                0,
            ),
        )),
    ];
    for c in &v {
        check(&rig, c);
    }
    assert_native(&rig, &v[0]);
}

#[test]
fn update_list_answers_as_the_shell_does() {
    let rig = rig("list");
    let releases = r#"[
        {"tag_name":"v0.47.0-rc1","published_at":"2026-11-19T00:00:00Z","prerelease":true},
        {"tag_name":"v0.46.20","published_at":"2026-11-18T01:02:03Z","prerelease":false},
        {"tag_name":"v0.46.19 é","prerelease":0},
        {"published_at":["a",1,2,3,4,5,6,7,8,9,10,11],"prerelease":"yes"}]"#;
    let v = vec![
        with(
            gh(releases),
            case("--list", &["--list"], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh(releases),
            case(
                "--cli --list",
                &["--cli", "--list"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh(releases),
            case(
                "-c, a word, --list, --cli",
                &["-c", "x", "--list", "--cli"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh("[]"),
            case("none", &["--list"], &[], vec![], owner_and_port, 0, 0),
        ),
        with(
            gh("{}"),
            case(
                "an empty object",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                0,
                0,
            ),
        ),
        with(
            gh(r#"{"message":"Not Found"}"#),
            case("an object", &["--list"], &[], vec![], owner_and_port, 1, 0),
        ),
        with(
            gh(r#"[{"tag_name":"a"},{"published_at":null}]"#),
            case(
                "a raise part way",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        with(
            gh_rc("", 6),
            case(
                "curl fails, nothing read",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        with(
            gh_rc(releases, 56),
            case(
                "curl fails after a whole answer",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        with(
            gh_err(
                "",
                7,
                "curl: (7) Failed to connect to api.github.com port 443: Couldn't connect to server\n",
            ),
            case(
                "curl fails with its message",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        ),
        no_tmpdir(with(
            gh(releases),
            case(
                "no temp folder for mktemp",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                1,
                0,
            ),
        )),
        with(
            gh("<html>"),
            case("not JSON", &["--list"], &[], vec![], owner_and_port, 1, 0),
        ),
        with(
            gh(releases),
            case(
                "no daemon: no gate",
                &["--list"],
                &[],
                vec![],
                nothing,
                0,
                0,
            ),
        ),
        with(
            gh(releases),
            case(
                "--app, --list, --cli: the list",
                &["--app", "--list", "--cli"],
                &[],
                vec![],
                nothing,
                0,
                0,
            ),
        ),
        with(
            [gh(releases), vec![("K2_NO_OWNER_FALLBACK", "1".into())]].concat(),
            case(
                "the virtual desktop's guard",
                &["--list"],
                &[],
                vec![],
                owner_and_port,
                3,
                0,
            ),
        ),
    ];
    for c in &v {
        check(&rig, c);
    }
    assert_native(&rig, &v[0]);
}

/// The K2 home's `settings.json`, made as `body` says (`None`: none);
/// what was there before is gone.
fn settings_file(r: &Rig, body: Option<&str>) -> std::path::PathBuf {
    let f = common::brand_home(&r.home).join("settings.json");
    if let Ok(m) = std::fs::symlink_metadata(&f) {
        if m.is_dir() {
            std::fs::remove_dir(&f).unwrap();
        } else {
            std::fs::remove_file(&f).unwrap();
        }
    }
    if let Some(body) = body {
        std::fs::write(&f, body).unwrap();
    }
    f
}

fn no_settings(r: &Rig) {
    owner_and_port(r);
    settings_file(r, None);
}

fn airgap_true(r: &Rig) {
    owner_and_port(r);
    settings_file(
        r,
        Some("{\n  \"theme\": \"dark\",\n  \"airgap\": true\n}\n"),
    );
}

fn airgap_false(r: &Rig) {
    owner_and_port(r);
    settings_file(
        r,
        Some("{\n  \"airgap\": false,\n  \"theme\": \"dark\"\n}\n"),
    );
}

fn airgap_true_somewhere(r: &Rig) {
    owner_and_port(r);
    settings_file(r, Some(r#"{"airgap":false,"x":{"airgap":true}}"#));
}

fn airgap_neither(r: &Rig) {
    owner_and_port(r);
    settings_file(r, Some(r#"{"airgap":"yes"}"#));
}

fn airgap_no_value(r: &Rig) {
    owner_and_port(r);
    settings_file(r, Some(r#"{"airgap":false,"keys":["airgap"]}"#));
}

fn airgap_folder(r: &Rig) {
    owner_and_port(r);
    let f = settings_file(r, None);
    std::fs::create_dir(&f).unwrap();
}

fn airgap_link_to_nothing(r: &Rig) {
    owner_and_port(r);
    let f = settings_file(r, None);
    std::os::unix::fs::symlink(r.dir.join("nowhere.json"), &f).unwrap();
}

fn airgap_true_no_daemon(r: &Rig) {
    settings_file(r, Some(r#"{"airgap":true}"#));
}

#[test]
fn update_under_air_gap_answers_as_the_shell_does() {
    let rig = rig("airgap");
    let newest = r#"{"tag_name":"v0.46.20"}"#;
    let releases = r#"[{"tag_name":"v0.46.20","published_at":"2026-11-18T01:02:03Z"}]"#;
    let env = |pairs: &[(&'static str, &str)], body: &str| -> Vec<(&'static str, String)> {
        let mut v = gh(body);
        v.extend(pairs.iter().map(|(k, v)| (*k, v.to_string())));
        v
    };
    let v = vec![
        with(
            env(&[], newest),
            case(
                "on in the file: update",
                &[],
                &[],
                vec![],
                airgap_true,
                1,
                0,
            ),
        ),
        with(
            env(&[], releases),
            case(
                "on in the file: --list",
                &["--list"],
                &[],
                vec![],
                airgap_true,
                1,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case(
                "on in the file, no daemon: refused, not the gate",
                &["--app"],
                &[],
                vec![],
                airgap_true_no_daemon,
                1,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case(
                "a true anywhere",
                &["--app"],
                &[],
                vec![],
                airgap_true_somewhere,
                1,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case("off in the file", &[], &[], vec![], airgap_false, 0, 0),
        ),
        with(
            env(&[], releases),
            case(
                "no settings file",
                &["--list"],
                &[],
                vec![],
                no_settings,
                0,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case(
                "unreadable: a value that is neither",
                &[],
                &[],
                vec![],
                airgap_neither,
                1,
                0,
            ),
        ),
        with(
            env(&[], releases),
            case(
                "unreadable: a key with no value",
                &["--list"],
                &[],
                vec![],
                airgap_no_value,
                1,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case(
                "unreadable: a folder",
                &["--app"],
                &[],
                vec![],
                airgap_folder,
                1,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case(
                "unreadable: a link to nothing",
                &[],
                &[],
                vec![],
                airgap_link_to_nothing,
                1,
                0,
            ),
        ),
        with(
            env(&[("K2_AIRGAP", "1")], newest),
            case("K2_AIRGAP=1", &[], &[], vec![], no_settings, 1, 0),
        ),
        with(
            env(&[("K2_AIRGAP", "")], releases),
            case(
                "K2_AIRGAP empty is on",
                &["--list"],
                &[],
                vec![],
                airgap_false,
                1,
                0,
            ),
        ),
        with(
            env(&[("K2_AIRGAP", "maybe")], newest),
            case(
                "K2_AIRGAP neither is on",
                &[],
                &[],
                vec![],
                no_settings,
                1,
                0,
            ),
        ),
        with(
            env(&[("K2_AIRGAP", "OFF")], newest),
            case(
                "K2_AIRGAP=OFF wins over the file",
                &["--app"],
                &[],
                vec![],
                airgap_true,
                0,
                0,
            ),
        ),
        with(
            env(&[("K2_AIRGAP", "no\n")], releases),
            case(
                "K2_AIRGAP=no and a newline is off",
                &["--list"],
                &[],
                vec![],
                airgap_neither,
                0,
                0,
            ),
        ),
        with(
            env(&[("K2_AIRGAP", " no")], newest),
            case(
                "K2_AIRGAP with a space is on",
                &[],
                &[],
                vec![],
                no_settings,
                1,
                0,
            ),
        ),
        with(
            env(&[], newest),
            case(
                "--cli is not refused",
                &["--cli"],
                &[],
                vec![version(ours())],
                airgap_true,
                0,
                1,
            ),
        ),
        shell(with(
            env(&[], newest),
            case(
                "--help is not refused",
                &["--help"],
                &[],
                vec![],
                airgap_true,
                0,
                0,
            ),
        )),
    ];
    for c in &v {
        check(&rig, c);
    }
    assert_native(&rig, &v[0]);
}

/// `UPDATE_GH_HOPS` for `hops`, and `body` as the last answer.
fn gh_hops(hops: &[(&str, &str)], body: &str) -> Vec<(&'static str, String)> {
    let lines: Vec<String> = hops.iter().map(|(f, t)| format!("{f} {t}")).collect();
    vec![
        ("UPDATE_GH_HOPS", lines.join("\n")),
        ("UPDATE_GH_BODY", body.to_string()),
    ]
}

/// GitHub's four hosts in turn, `n + 1` URLs.
fn chain(n: usize) -> Vec<String> {
    (0..=n)
        .map(|i| format!("https://{}/c/{i}", update::GITHUB_HOSTS[i % 4]))
        .collect()
}

/// The hops from `start` along `urls`.
fn along<'a>(start: &'a str, urls: &'a [String]) -> Vec<(&'a str, &'a str)> {
    let mut hops = vec![(start, urls[0].as_str())];
    for w in urls.windows(2) {
        hops.push((w[0].as_str(), w[1].as_str()));
    }
    hops
}

/// GitHub's own redirects are followed, one curl per hop; one to any
/// other host, to plain http, or past the cap is refused before it is
/// asked, with one line and exit 1, on both sides alike.
#[test]
fn update_follows_github_s_redirects_only() {
    let rig = rig("redirects");
    let newest = r#"{"tag_name":"v0.46.21"}"#;
    let list = r#"[{"tag_name":"v0.46.21","published_at":"2026-11-20T00:00:00Z"}]"#;
    let moved = "https://api.github.com/repositories/42/releases/latest";
    let moved_list = "https://api.github.com/repositories/42/releases?per_page=10";
    let five = chain(4);
    let six = chain(5);
    // (where, the --app row's name, the --list row's name)
    let off: [(&str, &'static str, &'static str); 7] = [
        (
            "https://evil.example/repos/x/releases/latest",
            "to evil.example",
            "to evil.example: --list",
        ),
        (
            "https://github.com.evil.example/x",
            "to a look-alike host",
            "to a look-alike host: --list",
        ),
        (
            "https://api.github.com@evil.example/x",
            "a name before an @",
            "a name before an @: --list",
        ),
        (
            "https://api.github.com:8443/x",
            "to another port",
            "to another port: --list",
        ),
        (
            "http://api.github.com/repos/x/releases/latest",
            "to http",
            "to http: --list",
        ),
        (
            "http://evil.example/x",
            "to http off GitHub",
            "to http off GitHub: --list",
        ),
        ("ftp://github.com/x", "to ftp", "to ftp: --list"),
    ];
    // (case, curl calls, a URL no call may name)
    let mut v: Vec<(Case, usize, Option<&str>)> = vec![
        (
            with(
                gh_hops(&[(update::LATEST_URL, moved)], newest),
                case(
                    "a moved repository: --app",
                    &["--app"],
                    &[],
                    vec![],
                    owner_and_port,
                    0,
                    0,
                ),
            ),
            2,
            None,
        ),
        (
            with(
                gh_hops(&[(update::LIST_URL, moved_list)], list),
                case(
                    "a moved repository: --list",
                    &["--list"],
                    &[],
                    vec![],
                    owner_and_port,
                    0,
                    0,
                ),
            ),
            2,
            None,
        ),
        (
            with(
                gh_hops(&along(update::LATEST_URL, &five), newest),
                case("five redirects", &[], &[], vec![], owner_and_port, 0, 0),
            ),
            6,
            None,
        ),
        (
            with(
                gh_hops(&along(update::LATEST_URL, &six), newest),
                case(
                    "six redirects",
                    &["--app"],
                    &[],
                    vec![],
                    owner_and_port,
                    1,
                    0,
                ),
            ),
            6,
            Some(six[5].as_str()),
        ),
        (
            with(
                gh_hops(&along(update::LIST_URL, &six), list),
                case(
                    "six redirects: --list",
                    &["--list"],
                    &[],
                    vec![],
                    owner_and_port,
                    1,
                    0,
                ),
            ),
            6,
            Some(six[5].as_str()),
        ),
        (
            with(
                {
                    let mut env = gh_hops(&[(update::LATEST_URL, moved)], "partial");
                    env.push(("UPDATE_GH_RC", "22".into()));
                    env.push((
                        "UPDATE_GH_ERR",
                        "curl: (22) The requested URL returned error: 404\n".into(),
                    ));
                    env
                },
                case(
                    "a redirect, then 404",
                    &["--app"],
                    &[],
                    vec![],
                    owner_and_port,
                    1,
                    0,
                ),
            ),
            2,
            None,
        ),
    ];
    for (to, app, listed) in off {
        v.push((
            with(
                gh_hops(&[(update::LATEST_URL, to)], newest),
                case(app, &["--app"], &[], vec![], owner_and_port, 1, 0),
            ),
            1,
            Some(to),
        ));
        v.push((
            with(
                gh_hops(&[(update::LIST_URL, to)], list),
                case(listed, &["--list"], &[], vec![], owner_and_port, 1, 0),
            ),
            1,
            Some(to),
        ));
    }
    for (c, calls, never) in &v {
        if shell_refuses(c) {
            // Every row is the App or list form: GitHub's hops are brand
            // k2's alone, and this brand never asks GitHub.
            check(&rig, c);
            continue;
        }
        rig.check(c);
        let (out, _) = rig.binary(c, false);
        let log = rig.take_tool_log();
        let asked: Vec<&str> = log.lines().filter(|l| l.starts_with("curl ")).collect();
        assert_eq!(asked.len(), *calls, "{}: {out:?}\n{log}", c.name);
        assert!(!log.contains("UNEXPECTED"), "{}: {log}", c.name);
        if let Some(url) = never {
            assert!(
                !asked.iter().any(|l| l.contains(url)),
                "{}: asked {url}\n{log}",
                c.name
            );
            assert_eq!(out.code, Some(1), "{}: {out:?}", c.name);
            let refused = out.stderr.starts_with("Error: GitHub redirected ");
            assert!(refused, "{}: {out:?}", c.name);
            assert_eq!(out.stderr.lines().count(), 1, "{}: {out:?}", c.name);
        }
    }
}

/// `update --cli` reads this machine's daemon and nothing else, in every
/// brand and on both sides: no curl runs (the stub curl writes down every
/// https call, GitHub's and any other), and the one request is the local
/// daemon's `/boot-status`. So the shell's --cli form needs no feed guard:
/// it never asks K2's release repo, in brand k5 or anywhere.
#[test]
fn update_cli_asks_only_this_machine_s_daemon() {
    let rig = rig("cli-no-feed");
    let forms: [&'static [&'static str]; 3] =
        [&["--cli"], &["--cli", "--check"], &["--app", "--cli"]];
    for args in forms {
        assert!(
            matches!(update::form(args), update::Form::Cli { .. }),
            "{args:?} is the --cli form"
        );
        let c = case(
            "--cli asks no feed",
            args,
            &[],
            vec![version("0.0.9")],
            owner_and_port,
            0,
            1,
        );
        for (bash, side) in [(true, Side::Bash), (false, Side::Rust)] {
            rig.prepare(side, &c);
            let out = rig.run(bash, &c);
            let tools = rig.take_tool_log();
            let sent = rig.read(side, !bash, c.name);
            assert_eq!(out.code, Some(0), "{args:?} ({side:?}): {out:?}");
            assert_eq!(tools, "", "{args:?} ({side:?}) ran curl for a feed");
            assert_eq!(
                sent.len(),
                1,
                "{args:?} ({side:?}) sent {} requests",
                sent.len()
            );
            let request = String::from_utf8_lossy(&sent[0].bytes).into_owned();
            assert!(
                request.starts_with("GET /boot-status HTTP/1.1\r\n")
                    && request.contains("\r\nHost: 127.0.0.1:"),
                "{args:?} ({side:?}): {request:?}"
            );
        }
    }
}

/// The stub curl is the one both sides run: a GitHub call reaches it,
/// and logs what it was given. Neither side leaves its temp file.
#[test]
fn the_stub_curl_answers_for_github() {
    let rig = rig("stub");
    let c = with(
        gh(r#"{"tag_name":"v9"}"#),
        case("stub", &["--app"], &[], vec![], owner_and_port, 0, 0),
    );
    (c.setup)(&rig);
    if shell_refuses(&c) {
        // This brand's shell runs no curl for GitHub (it refuses the form)
        // and the binary asks its own feed: the stub sees that call too.
        rig.check_shell_refuses_feed(&c);
        let log = binary_keeps_to_its_feed(&rig, &c);
        assert_eq!(log, format!("UNEXPECTED {}\n", update::LATEST_URL), "{log}");
        let left: Vec<_> = std::fs::read_dir(rig.dir.join("tmp-rust"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "tmp-rust: {left:?}");
        return;
    }
    for (bash, tmp) in [(true, "tmp-bash"), (false, "tmp-rust")] {
        let out = rig.run(bash, &c);
        assert_eq!(out.code, Some(0), "{out:?}");
        assert!(out.stdout.contains("  Latest:  v9\n"), "{out:?}");
        let log = rig.take_tool_log();
        let mut want = String::from("curl");
        for a in update::CURL_GUARD.iter().chain(update::CURL_ARGS.iter()) {
            want.push_str(&format!(" [{a}]"));
        }
        want.push_str(" [-o] [<body file>]");
        for a in update::CURL_WRITE_OUT.iter().chain([&update::LATEST_URL]) {
            want.push_str(&format!(" [{a}]"));
        }
        assert!(log.starts_with(&format!("{want}\n")), "{log}");
        assert!(!log.contains("UNEXPECTED"), "{log}");
        let left: Vec<_> = std::fs::read_dir(rig.dir.join(tmp))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(left.is_empty(), "{tmp}: {left:?}");
    }
    assert!(Path::new(rig.path_first.as_ref().unwrap())
        .join("curl")
        .is_file());
}

// ── brand k5's GitHub fallback for the feed (the binary alone) ───────
//
// Brand k5 reads its app feed on dl.k5.dev and, only when that gives no
// answer (a connection error, HTTP 404 or 5xx), the same latest.json from
// the K5 repo's GitHub releases (`k2_client::update_fallback`), which must
// then name a K5 version before its tag is shown. The shell has no
// fallback, so these rows are the binary's own. Every other brand has no
// fallback: its feed alone, its words as before.

/// A rig whose stub curl answers the brand's feed from `FB_DL_*` and any
/// GitHub URL from `FB_GH_*` (`_RC` its exit, `_ERR` its stderr, `_BODY`
/// into `-o`), and logs each URL it is asked.
fn fallback_rig(tag: &str) -> Rig {
    let mut rig = Rig::new(VERB, tag);
    rig.brand_words = true;
    let shim = rig.dir.join("shim-fallback");
    std::fs::create_dir_all(&shim).unwrap();
    let log = rig.dir.join("fallback-calls.log");
    let script = format!(
        r#"#!/bin/sh
url=""; out=""; prev=""
for a in "$@"; do
    case "$a" in https://*) url="$a" ;; esac
    if [ "$prev" = "-o" ]; then out="$a"; fi
    prev="$a"
done
printf '%s\n' "$url" >> '{log}'
case "$url" in
    https://github.com/*|https://api.github.com/*) rc="${{FB_GH_RC:-0}}"; err="${{FB_GH_ERR-}}"; body="${{FB_GH_BODY-}}" ;;
    *) rc="${{FB_DL_RC:-0}}"; err="${{FB_DL_ERR-}}"; body="${{FB_DL_BODY-}}" ;;
esac
if [ -n "$err" ]; then printf '%s\n' "$err" >&2; fi
if [ "$rc" = 0 ] && [ -n "$out" ]; then printf '%s' "$body" > "$out"; fi
exit "$rc"
"#,
        log = log.display()
    );
    let curl = shim.join("curl");
    std::fs::write(&curl, script).unwrap();
    std::fs::set_permissions(&curl, std::fs::Permissions::from_mode(0o755)).unwrap();
    rig.path_first = Some(shim);
    rig.tool_log = Some(log);
    rig
}

fn fb_env(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
}

#[test]
fn app_and_list_fall_back_to_github_only_in_brand_k5_and_only_on_no_answer() {
    let rig = fallback_rig("fallback");
    let enabled = k2_client::update_fallback::ENABLED;
    let feed = update::LATEST_URL;
    let mapped = k2_client::update_fallback::fallback_for(feed);
    assert_eq!(mapped.is_some(), enabled, "{feed}");
    let calls = |rig: &Rig| -> Vec<String> { rig.take_tool_log().lines().map(str::to_string).collect() };
    const APP: &[&str] = &["--app"];
    const LIST: &[&str] = &["--list"];
    let k5_body = r#"{"version":"0.47.2"}"#;

    // The feed answers: GitHub's fallback is never asked, in any brand.
    for form in [APP, LIST] {
        // Brand k2's answer is GitHub's API: an object for the newest, a
        // list for --list.
        let dl_body = match (update::OURS, form == LIST) {
            (false, _) => k5_body,
            (true, false) => r#"{"tag_name":"v0.46.12"}"#,
            (true, true) => r#"[{"tag_name":"v0.46.12"}]"#,
        };
        let env = fb_env(&[("FB_DL_BODY", dl_body), ("FB_GH_BODY", dl_body)]);
        let c = with(env, case("fb: the feed answers", form, &[], vec![], owner_and_port, 0, 0));
        let (out, _) = rig.binary(&c, false);
        assert_eq!(out.code, Some(0), "{form:?}: {out:?}");
        let asked = if form == LIST { update::LIST_URL } else { feed };
        assert_eq!(calls(&rig), vec![asked.to_string()], "{form:?}");
    }
    let Some(gh_feed) = mapped else {
        // Every other brand: a feed that doesn't answer is the old error,
        // and nothing else is asked.
        let env = fb_env(&[("FB_GH_RC", "22"), ("FB_GH_ERR", "curl: (22) The requested URL returned error: 404")]);
        let c = with(env, case("fb: no fallback", APP, &[], vec![], owner_and_port, 1, 0));
        let (out, _) = rig.binary(&c, false);
        assert_eq!(out.code, Some(1), "{out:?}");
        assert_eq!(
            out.stderr,
            format!(
                "{}\n",
                String::from_utf8_lossy(&update::unreachable_line(feed, 22, b"The requested URL returned error: 404"))
            )
        );
        assert_eq!(calls(&rig), vec![feed.to_string()]);
        return;
    };

    // No answer from dl.k5.dev: GitHub's latest.json, its K5 tag shown.
    for (name, rc, err) in [
        ("fb: dl 404", "22", "curl: (22) The requested URL returned error: 404"),
        ("fb: dl 500", "22", "curl: (22) The requested URL returned error: 500"),
        ("fb: dl 503", "22", "curl: (22) The requested URL returned error: 503"),
        ("fb: dl unreachable", "7", "curl: (7) Failed to connect to dl.k5.dev port 443"),
        ("fb: dl timed out", "28", "curl: (28) Operation timed out"),
    ] {
        for (form, shown) in [(APP, "  Latest:  v0.47.2\n"), (LIST, "  v0.47.2\n")] {
            let env = fb_env(&[("FB_DL_RC", rc), ("FB_DL_ERR", err), ("FB_GH_BODY", k5_body)]);
            let c = with(env, case(name, form, &[], vec![], owner_and_port, 0, 0));
            let (out, _) = rig.binary(&c, false);
            assert_eq!(out.code, Some(0), "{name} {form:?}: {out:?}");
            assert!(out.stdout.contains(shown), "{name} {form:?}: {out:?}");
            assert!(!out.stderr.contains(err), "{name}: dl's error isn't shown when GitHub answered: {out:?}");
            assert_eq!(calls(&rig), vec![feed.to_string(), gh_feed.clone()], "{name} {form:?}");
        }
    }

    // An answer from dl.k5.dev (403) is never a reason to ask GitHub: the
    // words are what they were.
    let env = fb_env(&[
        ("FB_DL_RC", "22"),
        ("FB_DL_ERR", "curl: (22) The requested URL returned error: 403"),
        ("FB_GH_BODY", k5_body),
    ]);
    let c = with(env, case("fb: dl 403", APP, &[], vec![], owner_and_port, 1, 0));
    let (out, _) = rig.binary(&c, false);
    assert_eq!(out.code, Some(1), "{out:?}");
    assert_eq!(
        out.stderr,
        format!(
            "{}\n",
            String::from_utf8_lossy(&update::unreachable_line(feed, 22, b"The requested URL returned error: 403"))
        )
    );
    assert_eq!(calls(&rig), vec![feed.to_string()]);

    // GitHub's latest.json naming a K2 release is refused before its tag
    // is shown.
    for form in [APP, LIST] {
        let env = fb_env(&[
            ("FB_DL_RC", "22"),
            ("FB_DL_ERR", "curl: (22) The requested URL returned error: 404"),
            ("FB_GH_BODY", r#"{"version":"0.46.20"}"#),
        ]);
        let c = with(env, case("fb: github names K2", form, &[], vec![], owner_and_port, 1, 0));
        let (out, _) = rig.binary(&c, false);
        assert_eq!(out.code, Some(1), "{form:?}: {out:?}");
        assert!(!out.stdout.contains("0.46.20"), "{form:?}: the tag is never shown: {out:?}");
        assert!(
            out.stderr.ends_with(
                "Error: the GitHub fallback names version v0.46.20, below 0.47.0: that is a K2 release, never taken as an update\n"
            ),
            "{form:?}: {out:?}"
        );
        assert_eq!(calls(&rig), vec![feed.to_string(), gh_feed.clone()], "{form:?}");
    }

    // Neither answers: one Error line naming both.
    let env = fb_env(&[
        ("FB_DL_RC", "22"),
        ("FB_DL_ERR", "curl: (22) The requested URL returned error: 502"),
        ("FB_GH_RC", "22"),
        ("FB_GH_ERR", "curl: (22) The requested URL returned error: 404"),
    ]);
    let c = with(env, case("fb: nowhere", APP, &[], vec![], owner_and_port, 1, 0));
    let (out, _) = rig.binary(&c, false);
    assert_eq!(out.code, Some(1), "{out:?}");
    let host = update::asked(feed);
    assert!(
        out.stderr.ends_with(&format!(
            "Error: couldn't reach {host} (curl exit 22: The requested URL returned error: 502); the github fallback {gh_feed} failed too: couldn't reach github.com (curl exit 22: The requested URL returned error: 404)\n"
        )),
        "{out:?}"
    );
    assert_eq!(calls(&rig), vec![feed.to_string(), gh_feed.clone()]);
}

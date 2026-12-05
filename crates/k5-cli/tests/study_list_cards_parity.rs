//! `k2 study`, `k2 study list` and `k2 study --help` with a passport:
//! the shell asks the daemon whether permission cards are on, then whether
//! the K5 Admin Agent's switch reads on (`/boot-status`), and so does the
//! binary ([`k5_cli::pages::LIST_WITH_PASSPORT`],
//! [`k5_cli::admin_agents::STUDY_NATIVE`]). Each probe row
//! ([`common::cards::study_rows`]) on `cli/k2` and the binary: the same
//! requests, the same page. The list as JSON (`study --json`, `study list
//! --json`) asks the same way and is the binary's too: its titles are
//! [`k5_cli::pages::STUDY_TITLES`].

#![cfg(unix)]

mod common;

use common::parity::*;

#[test]
fn the_list_with_a_passport() {
    let rig = Rig::new("study", "list");
    for args in [&[][..], &["list"]] {
        for c in common::cards::study_rows(&rig, args, 0, 0, true) {
            rig.check(&c);
        }
    }
}

#[test]
fn the_usage_with_a_passport() {
    let rig = Rig::new("study", "usage");
    for args in [&["--help"][..], &["-h"], &["errors", "--help"]] {
        for c in common::cards::study_rows(&rig, args, 0, 0, true) {
            rig.check(&c);
        }
    }
}

#[test]
fn the_list_as_json_with_a_passport() {
    let rig = Rig::new("study", "json");
    // native: study --json
    for args in [&["--json"][..], &["list", "--json"], &["--json", "list"]] {
        for c in common::cards::study_rows(&rig, args, 0, 0, true) {
            rig.check(&c);
        }
    }
}

#[test]
fn the_list_as_json_without_a_passport() {
    let rig = Rig::new("study", "json-plain");
    for c in [
        // native: study --json
        case("the list", &["--json"], &[], vec![], owner_and_port, 0, 0),
        case("list", &["list", "--json"], &[], vec![], nothing, 0, 0),
        case(
            "an empty topic",
            &["", "--json"],
            &[],
            vec![],
            nothing,
            0,
            0,
        ),
        case(
            "the virtual desktop's guard",
            &["--json"],
            &[("K2_NO_OWNER_FALLBACK", "1")],
            vec![],
            nothing,
            0,
            0,
        ),
    ] {
        rig.check(&c);
        rig.binary(&c, false);
        assert!(
            !k5_cli::fallthrough::cache_dir(&rig.k2home).exists(),
            "{}: the binary handed the line to the shell",
            c.name
        );
    }
}

#[test]
fn the_list_and_usage_read_the_daemon_itself_without_python3() {
    let rig = Rig::new("study", "list-nopy");
    for args in [
        &[][..],
        &["list"],
        &["--help"],
        &["-h"],
        &["errors", "--help"],
        &["--json"],
        &["list", "--json"],
    ] {
        common::cards::check_study_without_python3(&rig, args, 0, 0, true);
    }
}

/// Under a Latin-1 setting where the shell has python3: the list and a
/// page as JSON, the shell's Python reading the page byte by byte (each
/// byte past 0x7f its own `\u00XX`), and the cards probe with a
/// passport. With no python3 the binary prints the plain JSON
/// (`native-without-python3`), checked against the plain run.
#[test]
fn json_pages_under_a_latin1_setting() {
    let rig = Rig::new("study", "latin1");
    let plain = || {
        case(
            "errors as JSON",
            &["errors", "--json"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        )
    };
    let (plain_out, _) = rig.binary(&plain(), true);
    for (what, env) in latin1_settings() {
        println!("== under {what}");
        check_bytes(
            &rig,
            &under(
                &env,
                case("the list", &["--json"], &[], vec![], owner_and_port, 0, 0),
            ),
            None,
        );
        let page = Case {
            no_python3: NoPython3::Own,
            ..under(&env, plain())
        };
        check_bytes(&rig, &page, None);
        let bash = String::from_utf8(rig.raw(Side::Bash).0).expect("ASCII JSON");
        assert!(
            bash.contains("\\u00e2\\u0080\\u0094"),
            "the dash read byte by byte: {bash}"
        );
        let (out, _) = rig.binary(&page, true);
        assert_eq!(
            (out.code, out.stdout.as_str(), out.stderr.as_str()),
            (
                plain_out.code,
                plain_out.stdout.as_str(),
                plain_out.stderr.as_str()
            ),
            "no python3: the plain page"
        );
        for c in common::cards::study_rows(&rig, &[], 0, 0, true) {
            rig.check(&under(&env, c));
        }
    }
}

/// An encoding the binary doesn't have, where the shell has python3: a
/// JSON page is refused (exit 2, one line; `locale-codec-refused`).
#[test]
fn a_json_page_in_an_encoding_the_binary_lacks() {
    let rig = Rig::new("study", "codec");
    let env = vec![("PYTHONIOENCODING", "koi8-r".to_string())];
    let c = under(
        &env,
        case(
            "errors as JSON",
            &["errors", "--json"],
            &[],
            vec![],
            owner_and_port,
            0,
            0,
        ),
    );
    let (out, log) = rig.binary(&c, false);
    assert_eq!(
        (out.code, out.stdout.as_str(), out.stderr.as_str()),
        (
            Some(2),
            "",
            format!(
                "Error: {} can't read this locale's encoding (koi8-r); use a UTF-8 locale\n",
                k2_client::brand::CLI_NAME
            )
            .as_str()
        ),
    );
    assert!(log.is_empty());
}

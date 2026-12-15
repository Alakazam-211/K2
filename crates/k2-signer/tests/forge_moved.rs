//! The real forge (`/usr/bin/curl` to a fake GitHub API on 127.0.0.1)
//! when the repo has moved (a transfer or rename): GitHub answers 301 with
//! the new place by id. The signer refuses with the new name and what to
//! change, and never reads the release from the new place.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

use k2_signer::ctx::Ctx;
use k2_signer::forge::{Forge, GitHub};
use k2_signer::Fail;

/// A fake API: `routes` is `(path, status, body)`; anything else is 404.
/// Returns its base URL and the paths it was asked for.
fn fake_api(routes: Vec<(&'static str, u16, &'static str)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let mut c = conn.unwrap();
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap() == 0 || h == "\r\n" {
                    break;
                }
            }
            log.lock().unwrap().push(path.clone());
            let (status, body) = routes.iter().find(|(p, _, _)| *p == path).map(|(_, s, b)| (*s, *b)).unwrap_or((404, r#"{"message":"Not Found"}"#));
            let reason = match status {
                200 => "OK",
                301 => "Moved Permanently",
                _ => "Not Found",
            };
            let loc = if status == 301 { "Location: http://127.0.0.1:1/repositories/42/git/ref/tags/v0.47.6\r\n" } else { "" };
            let _ = write!(
                c,
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{loc}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (base, seen)
}

fn test_root() -> std::path::PathBuf {
    let rnd = k2_node_proto::crypto::hex(&k2_node_proto::crypto::random_bytes(8).unwrap());
    let dir = std::env::temp_dir().join(format!("k2-signer-forge-{rnd}"));
    let var = dir.join("var/k2sign");
    std::fs::create_dir_all(&var).unwrap();
    std::fs::set_permissions(&var, std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

#[test]
fn a_moved_repo_is_refused_with_its_new_name_and_never_followed() {
    let moved = r#"{"message":"Moved Permanently","url":"https://api.github.com/repositories/42/git/ref/tags/v0.47.6","documentation_url":"https://docs.github.com/"}"#;
    let (api, seen) = fake_api(vec![
        ("/repos/Alakazam-211/K2/git/ref/tags/v0.47.6", 301, moved),
        ("/repositories/42", 200, r#"{"id":42,"full_name":"AlakazamLabs/K5"}"#),
    ]);
    let root = test_root();
    let ctx = Ctx::for_test(&root, false, 1_800_000_000).with_github_api(&api);
    let gh = GitHub { ctx: &ctx, api: ctx.github_api().unwrap(), token_file: None };
    let got = gh.tag_commit("Alakazam-211/K2", "v0.47.6");
    std::fs::remove_dir_all(&root).unwrap();
    match got {
        Err(Fail::Refused(m)) => {
            assert!(
                m.contains("the repo Alakazam-211/K2 moved to AlakazamLabs/K5: set the project's policy source.repo to AlakazamLabs/K5"),
                "{m}"
            );
            assert!(m.contains("save a GitHub token that reaches AlakazamLabs/K5"), "{m}");
        }
        other => panic!("a moved repo must be refused with its new name, got {other:?}"),
    }
    let asked = seen.lock().unwrap().clone();
    assert_eq!(asked, vec!["/repos/Alakazam-211/K2/git/ref/tags/v0.47.6".to_string(), "/repositories/42".to_string()], "only the name is read, nothing else");
}

#[test]
fn a_moved_repo_whose_new_name_github_wont_say_is_still_refused_clearly() {
    let moved = r#"{"message":"Moved Permanently","url":"https://api.github.com/repositories/42/commits/abc"}"#;
    let (api, _) = fake_api(vec![("/repos/Alakazam-211/K2/commits/abc", 301, moved)]);
    let root = test_root();
    let ctx = Ctx::for_test(&root, false, 1_800_000_000).with_github_api(&api);
    let gh = GitHub { ctx: &ctx, api: ctx.github_api().unwrap(), token_file: None };
    let got = gh.commit("Alakazam-211/K2", "abc");
    std::fs::remove_dir_all(&root).unwrap();
    match got {
        Err(Fail::Refused(m)) => assert!(m.contains("the repo Alakazam-211/K2 moved (GitHub answers Moved Permanently)"), "{m}"),
        other => panic!("a moved repo must be refused, got {other:?}"),
    }
}

//! Every door to a database grant or revoke says who the person is.
//!
//! `sql::ops::grant_access` / `revoke_access` (through `caller_can_manage`)
//! hold a person to Owner or Admin by what the request recorded
//! (`caller_workspace::with_request_person`); a call with nothing recorded
//! is taken as K2's own. So every place that reaches them is listed here,
//! and a new one fails this test until it records the person (or is added
//! here with the reason it needs none).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The daemon's non-test source, file by file (relative path, text). A
/// file's inline `mod tests {` and everything after it is left out, and so
/// are test files (`*_tests.rs`, `tests/`, the real-Postgres smokes).
fn production_sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
            let path = entry.expect("dir entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "tests") {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|x| x == "rs") {
                out.push(path);
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sql_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../k2-sql/src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let daemon_len = files.len();
    assert!(daemon_len > 100, "found the daemon's source: {}", daemon_len);
    walk(&sql_src, &mut files);
    files
        .into_iter()
        .enumerate()
        .filter(|(_, p)| {
            let name = p.file_name().expect("name").to_string_lossy();
            !name.ends_with("_tests.rs") && !name.contains("real_pg") && name != "test_support.rs"
        })
        .map(|(idx, p)| {
            let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            let cut = text.lines().position(|l| l.trim_start() == "mod tests {").unwrap_or(usize::MAX);
            let kept: Vec<&str> = text.lines().take(cut).collect();
            let rel = if idx < daemon_len {
                p.strip_prefix(&src).expect("under src").to_string_lossy().replace('\\', "/")
            } else {
                format!("k2-sql/{}", p.strip_prefix(&sql_src).expect("under k2-sql/src").to_string_lossy().replace('\\', "/"))
            };
            (rel, kept.join("\n"))
        })
        .collect()
}

/// How many times `text` calls `call` as its own name (not the tail of a
/// longer one: `publish_site_routes::handle_revoke(` is not
/// `routes::handle_revoke(`).
fn calls(text: &str, call: &str) -> usize {
    text.match_indices(call)
        .filter(|(i, _)| text[..*i].chars().next_back().is_none_or(|c| !(c.is_alphanumeric() || c == '_')))
        .count()
}

const ENTRY_POINTS: [&str; 4] = ["ops::grant_access(", "ops::revoke_access(", "routes::handle_grant(", "routes::handle_revoke("];

#[test]
fn every_door_to_a_database_grant_or_revoke_records_the_person() {
    let sources = production_sources();
    let mut found: BTreeMap<(String, &str), usize> = BTreeMap::new();
    for (file, text) in &sources {
        for call in ENTRY_POINTS {
            let n = calls(text, call);
            if n > 0 {
                found.insert((file.clone(), call), n);
            }
        }
    }
    let expected: BTreeMap<(String, &str), usize> = [
        // The handlers themselves (extracted to crates/k2-sql).
        ("k2-sql/routes.rs", "ops::grant_access("),
        ("k2-sql/routes.rs", "ops::revoke_access("),
        // `dispatch_post`, which only `dispatch_post_as` calls (below).
        ("sql_routes.rs", "routes::handle_grant("),
        ("sql_routes.rs", "routes::handle_revoke("),
        // The db.read card's Allow: an Owner or Admin answers it (its floor),
        // never an agent's session, so it needs no person recorded.
        ("permission/actions/db_read.rs", "routes::handle_grant("),
        // Thin `init_host()` forwarding wrapper in `sql::routes` (called only
        // by the two reviewed doors above).
        ("sql/mod.rs", "routes::handle_grant("),
    ]
    .into_iter()
    .map(|(f, c)| ((f.to_string(), c), 1))
    .collect();
    assert_eq!(
        found, expected,
        "a new place reaches a database grant or revoke: record the person on its request \
         (sql_routes::dispatch_post_as / caller_workspace::with_request_person) and list it here"
    );

    // `dispatch_post` (grant, revoke and the other db POSTs) is reached only
    // through `dispatch_post_as`, which records the person.
    let (_, routes_text) = sources.iter().find(|(f, _)| f == "sql_routes.rs").expect("sql_routes.rs");
    let as_fn = routes_text.split("pub fn dispatch_post_as(").nth(1).expect("dispatch_post_as");
    let as_body = &as_fn[..as_fn.find("\n}\n").expect("dispatch_post_as ends")];
    assert!(as_body.contains("with_request_person(may_manage"), "dispatch_post_as records the person:\n{as_body}");
    assert!(as_body.contains("dispatch_post(path, body)"), "dispatch_post_as calls dispatch_post:\n{as_body}");
    assert_eq!(calls(routes_text, "dispatch_post("), 2, "dispatch_post is defined once and called once, in dispatch_post_as");
    for (file, text) in &sources {
        assert_eq!(calls(text, "sql_routes::dispatch_post("), 0, "{file} calls sql_routes::dispatch_post: use dispatch_post_as");
    }
    let (_, dispatcher) = sources.iter().find(|(f, _)| f == "routes/dispatcher.rs").expect("dispatcher.rs");
    assert_eq!(calls(dispatcher, "sql_routes::dispatch_post_as("), 1, "the /cli/db/* POST door");
}

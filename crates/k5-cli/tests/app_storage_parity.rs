//! `k5-cli app storage …` against the shell CLI's (`cli/src/app-storage.sh`),
//! on the parity rig ([`common::parity`]): the same requests, stdout,
//! stderr and exit code.
//!
//! - The reads: `status` (on, off, a last import, warnings), `buckets`,
//!   `import-status` (running, none) and `ls|list` (folders, files, empty),
//!   each with `--json`; a refusal; a 404; Python's raise on an answer
//!   that isn't the shape; one large list each for `ls` and `buckets`.
//! - The writes: `enable`, `bucket create|update|rm`, `import`, `verify`
//!   (clean 0, not clean 1) and `key rotate`, each with `--json`; held for
//!   the owner (202, exit 2); a 400 (2) and a 403 (3); `--assign` on the
//!   POST; a session.
//! - Usage: the JSON line and exit 1, a value flag with no value (2),
//!   `--concurrency` that isn't a whole number from 1, the page (`app
//!   storage`, `app storage bucket`). Nothing is sent.
//! - Help never acts; no daemon.

#![cfg(unix)]

mod common;

use common::parity::*;
use common::stub::Reply;

const VERB: &str = "app";

fn traceback(c: Case) -> Case {
    Case {
        compare: Compare::Traceback,
        ..c
    }
}

fn shell(c: Case) -> Case {
    Case {
        compare: Compare::Shell,
        ..c
    }
}

/// One answer with `status`, and the exit it ends with.
fn one(
    name: &'static str,
    args: &'static [&'static str],
    status: u16,
    body: &str,
    code: i32,
) -> Case {
    case(
        name,
        args,
        &[],
        vec![Reply::Answer(status, body.to_string())],
        owner_and_port,
        code,
        1,
    )
}

fn stop(name: &'static str, args: &'static [&'static str], code: i32) -> Case {
    case(name, args, &[], vec![], owner_and_port, code, 0)
}

const STATUS_ON: &str = r#"{"app":"shop","on":true,"database":"shopdb","schema":true,"anon":true,"buckets":[{"id":"logos","public":true,"file_size_limit":52428800},{"id":"avatars é","public":false,"file_size_limit":null},{"id":"docs","file_size_limit":1023.9}],"import":{"from":"https://acme.supabase.co","status":"done","copied":12,"skipped":3,"failed":0,"planned":15},"warnings":["bucket logos is public: anyone with the URL reads it"]}"#;

const HELD: &str = r#"{"status":"held","request":{"id":"w_st1","summary":"storage for shop é"},"diff":{"lines":["create bucket logos"]},"reasons":["an agent asked"],"hint":"the owner approves it","card":{"where":"a permission card w_st1 is on the owner's Thread"}}"#;

const REFUSED: &str = r#"{"error":{"code":"owner_only","hint":"Only the owner."}}"#;

#[test]
fn reads_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "storeads");
    let v = vec![
        // covers: app storage status
        one(
            "status: on, buckets, the last import, a warning",
            &["storage", "status", "shop"],
            200,
            STATUS_ON,
            0,
        ),
        one(
            "status: off",
            &["storage", "status", "shop"],
            200,
            r#"{"app":"shop","on":false,"hint":"turn on the compat layer first é"}"#,
            0,
        ),
        // covers: app storage status --json
        one(
            "status --json",
            &["storage", "status", "--json", "shop"],
            200,
            STATUS_ON,
            0,
        ),
        one(
            "status: a refusal",
            &["storage", "status", "shop"],
            403,
            REFUSED,
            3,
        ),
        one(
            "status: not found",
            &["storage", "status", "nope"],
            404,
            r#"{"error":{"code":"app_not_found","hint":"no App nope"}}"#,
            3,
        ),
        traceback(one(
            "status: an answer that is a list",
            &["storage", "status", "shop"],
            200,
            "[]",
            1,
        )),
        traceback(one(
            "status: a size limit that is not a number",
            &["storage", "status", "shop"],
            200,
            r#"{"app":"shop","on":true,"database":"d","buckets":[{"id":"a","file_size_limit":"50MB"}]}"#,
            1,
        )),
        traceback(one(
            "status: an import with no counts",
            &["storage", "status", "shop"],
            200,
            r#"{"on":false,"import":{"from":"u","status":"s"}}"#,
            1,
        )),
        one(
            "status: the last import's user is shown as ***",
            &["storage", "status", "shop"],
            200,
            r#"{"on":false,"app":"shop","import":{"from":"https://ada:pw@acme.supabase.co/x","status":"done","copied":1,"skipped":0,"failed":0,"planned":1}}"#,
            0,
        ),
        one(
            "import-status: the user is shown as ***",
            &["storage", "import-status", "shop"],
            200,
            r#"{"app":"shop","state":{"from":"https://ada@acme.supabase.co","status":"done","buckets":1,"planned":1,"copied":1,"bytesCopied":null,"skipped":0,"failed":0}}"#,
            0,
        ),
        // covers: app storage buckets
        one(
            "buckets: public and private, types",
            &["storage", "buckets", "shop"],
            200,
            r#"{"buckets":[{"id":"logos","public":true,"file_size_limit":2048,"allowed_mime_types":["image/png","image/jpeg"]},{"id":"raw","file_size_limit":5000000000}]}"#,
            0,
        ),
        one(
            "buckets: none",
            &["storage", "buckets", "shop"],
            200,
            r#"{"buckets":[]}"#,
            0,
        ),
        // covers: app storage buckets --json
        one(
            "buckets --json",
            &["storage", "buckets", "shop", "--json"],
            200,
            r#"{"buckets":[{"id":"logos"}]}"#,
            0,
        ),
        // covers: app storage import-status
        one(
            "import-status: running, with errors",
            &["storage", "import-status", "shop"],
            200,
            r#"{"app":"shop","running":true,"state":{"from":"https://acme.supabase.co","status":"copying","buckets":2,"planned":40,"copied":10,"bytesCopied":1572864,"skipped":5,"failed":1,"errors":["logos/a.png: md5 differs"]}}"#,
            0,
        ),
        one(
            "import-status: none has run",
            &["storage", "import-status", "shop"],
            200,
            r#"{"app":"shop","state":null}"#,
            0,
        ),
        // covers: app storage import-status --json
        one(
            "import-status --json",
            &["storage", "import-status", "shop", "--json"],
            200,
            r#"{"app":"shop","state":null}"#,
            0,
        ),
        // covers: app storage ls
        one(
            "ls: folders and files",
            &["storage", "ls", "shop", "logos"],
            200,
            r#"{"entries":[{"name":"2026","id":null},{"name":"logo é.png","id":"o1","metadata":{"size":123456,"mimetype":"image/png"}},{"name":"blank","id":"o2"}]}"#,
            0,
        ),
        one(
            "list: empty, a prefix and --limit=",
            &["storage", "list", "shop", "logos", "2026/a b", "--limit=5"],
            200,
            r#"{"entries":[]}"#,
            0,
        ),
        // covers: app storage ls --json
        one(
            "ls --json",
            &["storage", "ls", "shop", "logos", "--limit", "2", "--json"],
            200,
            r#"{"entries":[{"name":"a","id":"1"}]}"#,
            0,
        ),
        traceback(one(
            "ls: an entry with no name",
            &["storage", "ls", "shop", "logos"],
            200,
            r#"{"entries":[{"id":null}]}"#,
            1,
        )),
        traceback(one(
            "ls: not JSON",
            &["storage", "ls", "shop", "logos"],
            200,
            "not json",
            1,
        )),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// One large list each: answers above 256 KiB, thousands of rows.
#[test]
fn large_lists_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "stolarge");
    let entries: Vec<String> = (0..5000)
        .map(|i| {
            if i % 50 == 0 {
                format!(r#"{{"name":"folder-{i:05}","id":null}}"#)
            } else {
                format!(
                    r#"{{"name":"photos/image-{i:05} é.png","id":"obj-{i}","metadata":{{"size":{},"mimetype":"image/png"}}}}"#,
                    i * 977
                )
            }
        })
        .collect();
    let ls = format!(r#"{{"entries":[{}]}}"#, entries.join(","));
    assert!(ls.len() > 256 * 1024, "{}", ls.len());
    let buckets: Vec<String> = (0..3000)
        .map(|i| {
            format!(
                r#"{{"id":"bucket-{i:04}","public":{},"file_size_limit":{},"allowed_mime_types":["image/png","image/jpeg"]}}"#,
                i % 7 == 0,
                i * 104_857
            )
        })
        .collect();
    let buckets = format!(r#"{{"buckets":[{}]}}"#, buckets.join(","));
    assert!(buckets.len() > 256 * 1024, "{}", buckets.len());
    let v = vec![
        one(
            "ls: a large list",
            &["storage", "ls", "shop", "photos"],
            200,
            &ls,
            0,
        ),
        one(
            "ls --json: a large list",
            &["storage", "ls", "shop", "photos", "--json"],
            200,
            &ls,
            0,
        ),
        one(
            "buckets: a large list",
            &["storage", "buckets", "shop"],
            200,
            &buckets,
            0,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn writes_answer_as_the_shell_does() {
    let rig = Rig::new(VERB, "stowrites");
    let v = vec![
        // covers: app storage enable
        one(
            "enable: done, with a note",
            &["storage", "enable", "shop"],
            200,
            r#"{"ok":true,"app":"shop","note":"storage schema is in é","warning":""}"#,
            0,
        ),
        // covers: app storage enable --json
        one(
            "enable --json",
            &["storage", "enable", "--json", "shop"],
            200,
            r#"{"ok":true}"#,
            0,
        ),
        one("enable: held", &["storage", "enable", "shop"], 202, HELD, 2),
        one(
            "enable --json: held",
            &["storage", "enable", "shop", "--json"],
            202,
            HELD,
            2,
        ),
        one(
            "enable: a 400",
            &["storage", "enable", "shop"],
            400,
            r#"{"error":{"code":"compat_off","hint":"run k2 app compat on shop --db <db> first"}}"#,
            2,
        ),
        one(
            "enable: a refusal",
            &["storage", "enable", "shop"],
            403,
            REFUSED,
            3,
        ),
        traceback(one(
            "enable: held with no request",
            &["storage", "enable", "shop"],
            202,
            "[1]",
            1,
        )),
        // covers: app storage bucket
        one(
            "bucket create: public, a limit, two types",
            &[
                "storage",
                "bucket",
                "create",
                "shop",
                "logos",
                "--public",
                "--file-size-limit",
                "50MB",
                "--mime",
                "image/png",
                "--mime=image/jpeg",
            ],
            200,
            r#"{"ok":true,"bucket":{"id":"logos","public":true},"warning":"logos is public: anyone with the URL reads it"}"#,
            0,
        ),
        // covers: app storage bucket --json
        one(
            "bucket update --json: private, an empty type",
            &[
                "storage",
                "bucket",
                "update",
                "shop",
                "logos",
                "--private",
                "--mime",
                " ",
                "--json",
            ],
            200,
            r#"{"ok":true}"#,
            0,
        ),
        one(
            "bucket rm",
            &["storage", "bucket", "rm", "shop", "old"],
            200,
            r#"{"ok":true,"removed":"old"}"#,
            0,
        ),
        one(
            "bucket create: held",
            &["storage", "bucket", "create", "shop", "logos"],
            202,
            HELD,
            2,
        ),
        // covers: app storage import
        one(
            "import: started",
            &[
                "storage",
                "import",
                "shop",
                "--from=https://acme.supabase.co",
                "--key-secret=SUPA",
                "--bucket=logos",
                "--bucket",
                "avatars",
                "--concurrency=4",
            ],
            200,
            r#"{"ok":true,"started":true}"#,
            0,
        ),
        one(
            "import: a user name and password in --from are shown as ***",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://ada:pw@x@acme.supabase.co/p@q?r=1",
                "--key-secret",
                "SUPA",
            ],
            200,
            r#"{"ok":true}"#,
            0,
        ),
        // covers: app storage import --json
        one(
            "import --json",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret",
                "SUPA",
                "--json",
            ],
            200,
            r#"{"ok":true,"started":true}"#,
            0,
        ),
        one(
            "import: held",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret",
                "SUPA",
            ],
            202,
            HELD,
            2,
        ),
        one(
            "import: a refusal",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret",
                "SUPA",
            ],
            403,
            REFUSED,
            3,
        ),
        // covers: app storage verify
        one(
            "verify: clean",
            &["storage", "verify", "shop"],
            200,
            r#"{"clean":true,"verify":{"checked":3,"ok":3}}"#,
            0,
        ),
        one(
            "verify: not clean, against the source",
            &[
                "storage",
                "verify",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret=SUPA",
            ],
            200,
            r#"{"clean":false,"verify":{"checked":4,"ok":1,"bad":["logos/a.png"],"missing":["logos/b.png"],"retired":["logos/c.png"],"orphans":["ab/cd"]}}"#,
            1,
        ),
        // covers: app storage verify --json
        one(
            "verify --json: clean",
            &["storage", "verify", "shop", "--json"],
            200,
            r#"{"clean":true,"verify":{"checked":0,"ok":0}}"#,
            0,
        ),
        one(
            "verify --json: not clean",
            &["storage", "verify", "shop", "--json"],
            200,
            r#"{"clean":false,"verify":{"checked":1,"ok":0}}"#,
            1,
        ),
        traceback(one(
            "verify --json: an answer that is a list",
            &["storage", "verify", "shop", "--json"],
            200,
            "[]",
            1,
        )),
        traceback(one(
            "verify: an answer that is a list",
            &["storage", "verify", "shop"],
            200,
            "[]",
            1,
        )),
        // covers: app storage key rotate
        one(
            "key rotate --yes",
            &["storage", "key", "rotate", "shop", "--yes"],
            200,
            r#"{"ok":true,"note":"signed URLs from before stop now"}"#,
            0,
        ),
        // covers: app storage key rotate --json
        one(
            "key rotate --json, -y",
            &["storage", "key", "rotate", "-y", "shop", "--json"],
            200,
            r#"{"ok":true}"#,
            0,
        ),
        one(
            "key rotate: held",
            &["storage", "key", "rotate", "shop"],
            202,
            HELD,
            2,
        ),
        one(
            "enable --assign: rides the POST",
            &["storage", "enable", "shop", "--assign", "ada,owner"],
            202,
            HELD,
            2,
        ),
        one(
            "status --assign: a read sends none",
            &["storage", "status", "shop", "--assign=ada"],
            200,
            r#"{"app":"shop","on":false,"hint":"h"}"#,
            0,
        ),
        Case {
            env: with_passport(&[]),
            ..case(
                "enable: held in a session",
                &["storage", "enable", "shop"],
                &[],
                vec![Reply::Answer(202, HELD.into())],
                port_only,
                2,
                1,
            )
        },
    ];
    for c in v {
        rig.check(&c);
    }
}

#[test]
fn usage_sends_nothing() {
    let rig = Rig::new(VERB, "stousage");
    let v = vec![
        // native: app storage
        stop("the page", &["storage"], 0),
        stop("bucket alone: the page", &["storage", "bucket"], 0),
        stop("an unknown verb", &["storage", "frobnicate", "shop"], 1),
        stop("status: no App", &["storage", "status"], 1),
        stop("status: two Apps", &["storage", "status", "a", "b é"], 1),
        stop("status --json: no App", &["storage", "status", "--json"], 1),
        stop(
            "buckets: an unknown flag",
            &["storage", "buckets", "shop", "--frob"],
            1,
        ),
        stop("buckets: a lone dash", &["storage", "buckets", "-"], 1),
        stop("import-status: no App", &["storage", "import-status"], 1),
        stop("enable: no App", &["storage", "enable", "--json"], 1),
        stop(
            "bucket: an unknown op",
            &["storage", "bucket", "frob", "shop"],
            1,
        ),
        stop("bucket --json: no op", &["storage", "bucket", "--json"], 1),
        stop(
            "bucket create: no bucket",
            &["storage", "bucket", "create", "shop"],
            1,
        ),
        stop(
            "bucket create: three names",
            &["storage", "bucket", "create", "shop", "logos", "x"],
            1,
        ),
        stop(
            "bucket create: an unknown flag",
            &["storage", "bucket", "create", "shop", "logos", "--publik"],
            1,
        ),
        stop(
            "bucket create: --file-size-limit last",
            &[
                "storage",
                "bucket",
                "create",
                "shop",
                "logos",
                "--file-size-limit",
            ],
            2,
        ),
        stop(
            "bucket update: --mime last",
            &["storage", "bucket", "update", "shop", "logos", "--mime"],
            2,
        ),
        stop("ls: no bucket", &["storage", "ls", "shop"], 1),
        stop("ls --json: no App", &["storage", "ls", "--json"], 1),
        stop(
            "ls: four names",
            &["storage", "ls", "shop", "logos", "p", "q"],
            1,
        ),
        stop(
            "ls: --limit last",
            &["storage", "ls", "shop", "logos", "--limit"],
            2,
        ),
        stop(
            "import: no --key-secret",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://acme.supabase.co",
            ],
            1,
        ),
        stop(
            "import --json: nothing",
            &["storage", "import", "--json"],
            1,
        ),
        stop(
            "import: --from last",
            &[
                "storage",
                "import",
                "shop",
                "--key-secret",
                "SUPA",
                "--from",
            ],
            2,
        ),
        stop(
            "import: --bucket last",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://u",
                "--key-secret",
                "SUPA",
                "--bucket",
            ],
            2,
        ),
        stop(
            "import: --concurrency last",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://u",
                "--key-secret",
                "SUPA",
                "--concurrency",
            ],
            2,
        ),
        stop(
            "import: --concurrency eight",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://u",
                "--key-secret",
                "SUPA",
                "--concurrency",
                "eight",
            ],
            1,
        ),
        stop(
            "import: --concurrency 0",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://u",
                "--key-secret",
                "SUPA",
                "--concurrency=0",
            ],
            1,
        ),
        stop(
            "import: --concurrency 2.5",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://u",
                "--key-secret",
                "SUPA",
                "--concurrency",
                "2.5",
            ],
            1,
        ),
        stop(
            "import: --concurrency -3",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://u",
                "--key-secret",
                "SUPA",
                "--concurrency",
                "-3",
            ],
            1,
        ),
        stop(
            "import: an unknown flag before the rest",
            &["storage", "import", "--frob", "shop"],
            1,
        ),
        stop(
            "import: --from that isn't https",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "http://acme.supabase.co",
                "--key-secret",
                "SUPA",
            ],
            1,
        ),
        stop(
            "verify: --from that isn't https",
            &["storage", "verify", "shop", "--from=acme.supabase.co"],
            1,
        ),
        stop(
            "import: --key-secret that looks like a key (sb_)",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret",
                "sb_secret_abc123",
            ],
            2,
        ),
        stop(
            "import: --key-secret that looks like a key (eyJ)",
            &[
                "storage",
                "import",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret=eyJhbGciOiJIUzI1NiJ9",
            ],
            2,
        ),
        stop(
            "verify: --key-secret longer than a vault name",
            &[
                "storage",
                "verify",
                "shop",
                "--from",
                "https://acme.supabase.co",
                "--key-secret",
                "abcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcdefghijabcde",
            ],
            2,
        ),
        stop("verify: no App", &["storage", "verify", "--json"], 1),
        stop(
            "verify: --from last",
            &["storage", "verify", "shop", "--from"],
            2,
        ),
        stop(
            "verify: --key-secret last",
            &["storage", "verify", "shop", "--from", "u", "--key-secret"],
            2,
        ),
        stop("key: not rotate", &["storage", "key", "spin", "shop"], 1),
        stop("key alone", &["storage", "key"], 1),
        stop(
            "key rotate: no App",
            &["storage", "key", "rotate", "--yes"],
            1,
        ),
        stop(
            "key rotate --json: an unknown flag",
            &["storage", "key", "rotate", "shop", "--json", "--force"],
            1,
        ),
    ];
    for c in v {
        rig.check(&c);
    }
}

/// A help row: the front's page where it has one, else the shell's.
fn help_row(args: &'static [&'static str]) -> Case {
    let c = stop("help never acts", args, 0);
    let line: Vec<std::ffi::OsString> = std::iter::once("app")
        .chain(args.iter().copied())
        .map(std::ffi::OsString::from)
        .collect();
    match k5_cli::front::route(&line) {
        k5_cli::front::Route::Help(_) => c,
        _ => shell(c),
    }
}

#[test]
fn help_never_acts() {
    let rig = Rig::new(VERB, "stohelp");
    for args in [
        &["storage", "enable", "-h"][..],
        &["storage", "enable", "shop", "--help"],
        &["storage", "bucket", "create", "--help"],
        &[
            "storage", "bucket", "create", "shop", "logos", "--public", "-h",
        ],
        &["storage", "bucket", "update", "-h", "shop", "logos"],
        &["storage", "bucket", "rm", "shop", "logos", "--help"],
        &[
            "storage", "bucket", "create", "shop", "logos", "--mime", "-h",
        ],
        &["storage", "import", "-h"],
        &[
            "storage",
            "import",
            "shop",
            "--from",
            "u",
            "--key-secret",
            "SUPA",
            "--help",
        ],
        &[
            "storage",
            "import",
            "shop",
            "--from",
            "-h",
            "--key-secret",
            "S",
        ],
        &["storage", "verify", "--help"],
        &["storage", "verify", "shop", "-h"],
        &["storage", "key", "rotate", "-h"],
        &["storage", "key", "rotate", "shop", "--yes", "--help"],
        &["storage", "status", "shop", "-h"],
        &["storage", "ls", "shop", "logos", "--help"],
        &["storage", "--help"],
        &["storage", "help"],
        &["storage", "enable", "shop", "help"],
    ] {
        rig.check(&help_row(args));
    }
}

#[test]
fn no_daemon() {
    let rig = Rig::new(VERB, "stodead");
    let dead = dead_port();
    for args in [
        &["storage", "status", "shop"][..],
        &["storage", "enable", "shop"],
        &["storage", "key", "rotate", "shop", "--yes"],
    ] {
        rig.check(&case(
            "no daemon",
            args,
            &[("K2_PORT", dead.as_str())],
            vec![],
            owner_only,
            3,
            0,
        ));
    }
}

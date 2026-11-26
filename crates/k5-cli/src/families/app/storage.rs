//! `app storage …`, an App's Supabase-compatible file storage, as the
//! shell CLI's `cmd_app_storage` (`cli/src/app-storage.sh`) answers it:
//! `status`, `enable`, `buckets`, `bucket create|update|rm`, `ls|list`,
//! `import`, `import-status`, `verify` and `key rotate`, and the page
//! (`app storage` alone, `app storage bucket` alone).
//!
//! - A usage mistake is `_app_storage_bad`: one JSON line on stderr,
//!   `{"error":"usage","hint":…}` with the hint as Python's `json.dumps`
//!   writes it, exit 1, nothing sent. A value flag as the last word is
//!   `_need_value`'s plain line, exit 2. `--flag=value` is `--flag value`.
//! - The reads (`status`, `buckets`, `import-status`, `ls`) are one
//!   `_compute_call GET`; the writes one `_app_rt_post`, then
//!   `_app_grace_done` (a 202 is held for the owner: its lines, exit 2;
//!   anything but 200 is `_compute_fail`). Their POST takes curl's
//!   `--max-time` from `K2_CP_MAX_TIME` as the shell's does; a value the
//!   binary can't read the same way is the shell's.
//! - `--json` prints the answer as it came; else `_app_storage_print`'s
//!   Python line for line ([`print_lines`]), a 3.12 traceback where it
//!   raises. `import` prints its own line. `verify` exits 1 unless the
//!   answer says `clean`.
//!
//! `--concurrency` takes a whole number from 1 (digits, no leading zero),
//! checked after the required flags. `--bucket` and `--mime` lists go
//! through the shell's `[l.strip() for l in sys.stdin if l.strip()]`
//! ([`listed`]).

use super::call::{Cj, Ctx, Split};
use super::py::{self, Out};
use super::wallet::raw;
use super::{Answer, Stop};
use crate::exit::Exit;
use crate::families::{py_space, Raise, Shown};
use crate::out::json::{self, Options, Text, Value};
use crate::out::py as pyfmt;
use crate::transport::encode::quote;
use k2_client::cli_name;

/// `_app_storage_bad`'s tail on every hint.
const TAIL: &str = concat!(" (", cli_name!(), " app storage --help)");

/// `k2 app storage ` (the hints name the verb after it).
const HEAD: &str = concat!(cli_name!(), " app storage ");

/// A verb `cmd_app_storage` doesn't know.
const VERBS: &str = concat!(
    cli_name!(),
    " app storage status|enable|buckets|bucket|ls|import|import-status|verify|key \u{2026}"
);

/// A `bucket` op that isn't `create|update|rm`.
const BUCKET_OPS: &str = concat!(
    cli_name!(),
    " app storage bucket create|update|rm <app-id> <bucket> \u{2026}"
);

/// `bucket <op>` without the App or the bucket: after the op.
const BUCKET_NEEDS: &str =
    " <app-id> <bucket> [--public|--private] [--file-size-limit 50MB] [--mime TYPE]\u{2026}";

/// `ls` without the App or the bucket.
const LS_NEEDS: &str = concat!(
    cli_name!(),
    " app storage ls <app-id> <bucket> [<prefix>] [--limit N] [--json]"
);

/// `import` without the App, `--from` or `--key-secret`.
const IMPORT_NEEDS: &str = concat!(
    cli_name!(),
    " app storage import <app-id> --from https://<ref>.supabase.co --key-secret <name> [--bucket <id>]\u{2026} [--concurrency N] [--json]"
);

/// `verify` without the App.
const VERIFY_NEEDS: &str = concat!(
    "name the App: ",
    cli_name!(),
    " app storage verify <app-id> [--from <url> --key-secret <name>] [--json]"
);

/// `key` without `rotate`, and `key rotate` without the App (after
/// `name the App: `).
const KEY_ROTATE: &str = concat!(cli_name!(), " app storage key rotate <app-id> --yes");

/// `enable` without the App.
const ENABLE_NEEDS: &str = concat!(
    "name the App: ",
    cli_name!(),
    " app storage enable <app-id> [--json]"
);

/// `"import started for %s from %s; watch it: k2 app storage
/// import-status %s"`, split where the values go.
const STARTED_WATCH: &str = concat!("; watch it: ", cli_name!(), " app storage import-status ");

/// The reads `_app_storage_get` makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    Status,
    Buckets,
    ImportStatus,
}

impl Read {
    fn verb(self) -> &'static str {
        match self {
            Read::Status => "status",
            Read::Buckets => "buckets",
            Read::ImportStatus => "import-status",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Read::Status => "/cli/app/storage/status",
            Read::Buckets => "/cli/app/storage/buckets",
            Read::ImportStatus => "/cli/app/storage/import/status",
        }
    }
}

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// `_app_storage_usage` on stdout, exit 0.
    Page,
    Get {
        read: Read,
        app: String,
        json: bool,
    },
    Enable {
        app: String,
        json: bool,
    },
    Bucket {
        op: String,
        app: String,
        bucket: String,
        /// `true`, `false`, or empty (neither flag).
        public: &'static str,
        limit: String,
        mimes: Vec<String>,
        json: bool,
    },
    Ls {
        app: String,
        bucket: String,
        prefix: String,
        limit: String,
        json: bool,
    },
    Import {
        app: String,
        from: String,
        secret: String,
        buckets: Vec<String>,
        concurrency: String,
        json: bool,
    },
    Verify {
        app: String,
        from: String,
        secret: String,
        json: bool,
    },
    KeyRotate {
        app: String,
        yes: bool,
        json: bool,
    },
}

/// `_app_storage_bad "<msg>"`: the hint is `<msg> (k2 app storage
/// --help)` as Python read it from a pipe (`\r\n` and `\r` are `\n`) and
/// `json.dumps` wrote it; exit 1.
pub fn bad(msg: &str) -> Stop {
    let hint = json::to_string(
        &Value::Str(Text::from(universal(&format!("{msg}{TAIL}")).as_str())),
        &Options::default(),
    )
    .unwrap_or_default();
    Stop {
        line: format!("{{\"error\":\"usage\",\"hint\":{hint}}}"),
        exit: Exit::Error,
    }
}

/// Text as Python's text-mode stdin hands it over: `\r\n` and a lone
/// `\r` are each `\n`.
fn universal(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// `printf '%s\n' "${list[@]}" | python3 -c 'print(json.dumps([l.strip()
/// for l in sys.stdin if l.strip()]))'`: the JSON list, or empty when
/// nothing was given (the key is then left out of the body).
pub fn listed(values: &[String]) -> String {
    if values.is_empty() {
        return String::new();
    }
    let joined: String = values.iter().map(|v| format!("{v}\n")).collect();
    let items: Vec<Value> = universal(&joined)
        .split('\n')
        .map(|l| l.trim_matches(py_space))
        .filter(|l| !l.is_empty())
        .map(|l| Value::Str(Text::from(l)))
        .collect();
    json::to_string(&Value::Array(items), &Options::default()).unwrap_or_default()
}

/// The words after `storage`. `None`: a help form, or a write whose
/// `K2_CP_MAX_TIME` the binary can't read as curl does (the shell's).
pub fn parse(words: &[&str]) -> Option<Result<Ask, Stop>> {
    if words.iter().any(|w| matches!(*w, "-h" | "--help")) {
        return None;
    }
    let sub = words.first().copied().unwrap_or("");
    let rest = words.get(1..).unwrap_or_default();
    let posts = matches!(sub, "enable" | "bucket" | "import" | "verify" | "key");
    if posts
        && crate::families::compute::writes::post_max_time(std::env::var_os("K2_CP_MAX_TIME"))
            .is_none()
    {
        return None;
    }
    Some(match sub {
        "status" => get(Read::Status, rest),
        "enable" => enable(rest),
        "buckets" => get(Read::Buckets, rest),
        "bucket" => bucket(rest),
        "ls" | "list" => ls(rest),
        "import" => import(rest),
        "import-status" => get(Read::ImportStatus, rest),
        "verify" => verify(rest),
        "key" => key(rest),
        "" | "help" => Ok(Ask::Page),
        _ => Err(bad(VERBS)),
    })
}

/// `_need_value "$@"; x="${2:-}"; shift 2`.
fn value<'a>(rest: &[&'a str]) -> Result<&'a str, Stop> {
    rest.get(1)
        .copied()
        .ok_or_else(|| Stop::need_value(rest[0]))
}

/// `--flag=*)`: the word after the first `=` (`${1#*=}`), when `w` is
/// `<flag>=…`.
fn eq_value<'a>(w: &'a str, flag: &str) -> Option<&'a str> {
    w.strip_prefix(flag)?.strip_prefix('=')
}

/// `unknown flag <w>`.
fn unknown(w: &str) -> Stop {
    bad(&format!("unknown flag {w}"))
}

/// `_app_storage_get <verb> <path> "$@"`.
fn get(read: Read, words: &[&str]) -> Result<Ask, Stop> {
    let (mut app, mut json) = (String::new(), false);
    for w in words {
        match *w {
            "--json" => json = true,
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ if app.is_empty() => app = w.to_string(),
            _ => {
                return Err(bad(&format!(
                    "one App at a time: {HEAD}{} <app-id> (got {w} too)",
                    read.verb()
                )))
            }
        }
    }
    if app.is_empty() {
        return Err(bad(&format!(
            "name the App: {HEAD}{} <app-id> [--json]",
            read.verb()
        )));
    }
    Ok(Ask::Get { read, app, json })
}

/// `_app_storage_enable`.
fn enable(words: &[&str]) -> Result<Ask, Stop> {
    let (mut app, mut json) = (String::new(), false);
    for w in words {
        match *w {
            "--json" => json = true,
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ => app = w.to_string(),
        }
    }
    if app.is_empty() {
        return Err(bad(ENABLE_NEEDS));
    }
    Ok(Ask::Enable { app, json })
}

/// `_app_storage_bucket`.
fn bucket(words: &[&str]) -> Result<Ask, Stop> {
    let op = words.first().copied().unwrap_or("");
    match op {
        "create" | "update" | "rm" => {}
        "" => return Ok(Ask::Page),
        _ => return Err(bad(BUCKET_OPS)),
    }
    let (mut app, mut bucket, mut public, mut limit, mut json) =
        (String::new(), String::new(), "", String::new(), false);
    let mut mimes = Vec::new();
    let mut rest = &words[1..];
    while let Some(w) = rest.first().copied() {
        match w {
            "--public" => public = "true",
            "--private" => public = "false",
            "--file-size-limit" => {
                limit = value(rest)?.to_string();
                rest = &rest[2..];
                continue;
            }
            "--mime" => {
                mimes.push(value(rest)?.to_string());
                rest = &rest[2..];
                continue;
            }
            "--json" => json = true,
            _ if eq_value(w, "--file-size-limit").is_some() => {
                limit = eq_value(w, "--file-size-limit")
                    .unwrap_or_default()
                    .to_string()
            }
            _ if eq_value(w, "--mime").is_some() => {
                mimes.push(eq_value(w, "--mime").unwrap_or_default().to_string())
            }
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ if app.is_empty() => app = w.to_string(),
            _ if bucket.is_empty() => bucket = w.to_string(),
            _ => {
                return Err(bad(&format!(
                    "unexpected '{w}': {HEAD}bucket {op} <app-id> <bucket>"
                )))
            }
        }
        rest = &rest[1..];
    }
    if app.is_empty() || bucket.is_empty() {
        return Err(bad(&format!("{HEAD}bucket {op}{BUCKET_NEEDS}")));
    }
    Ok(Ask::Bucket {
        op: op.to_string(),
        app,
        bucket,
        public,
        limit,
        mimes,
        json,
    })
}

/// `_app_storage_ls`.
fn ls(words: &[&str]) -> Result<Ask, Stop> {
    let (mut app, mut bucket, mut prefix, mut limit, mut json) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        false,
    );
    let mut rest = words;
    while let Some(w) = rest.first().copied() {
        match w {
            "--limit" => {
                limit = value(rest)?.to_string();
                rest = &rest[2..];
                continue;
            }
            "--json" => json = true,
            _ if eq_value(w, "--limit").is_some() => {
                limit = eq_value(w, "--limit").unwrap_or_default().to_string()
            }
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ if app.is_empty() => app = w.to_string(),
            _ if bucket.is_empty() => bucket = w.to_string(),
            _ if prefix.is_empty() => prefix = w.to_string(),
            _ => {
                return Err(bad(&format!(
                    "unexpected '{w}': {HEAD}ls <app-id> <bucket> [<prefix>]"
                )))
            }
        }
        rest = &rest[1..];
    }
    if app.is_empty() || bucket.is_empty() {
        return Err(bad(LS_NEEDS));
    }
    Ok(Ask::Ls {
        app,
        bucket,
        prefix,
        limit,
        json,
    })
}

/// `--from` and `--key-secret` (each also as `--flag=value`), the value
/// flags `import` and `verify` share: how many words they took, or
/// `None` for any other word.
fn source_flag(
    rest: &[&str],
    from: &mut String,
    secret: &mut String,
) -> Option<Result<usize, Stop>> {
    let w = rest[0];
    if matches!(w, "--from" | "--key-secret") {
        return Some(value(rest).map(|v| {
            *(if w == "--from" { from } else { secret }) = v.to_string();
            2
        }));
    }
    if let Some(v) = eq_value(w, "--from") {
        *from = v.to_string();
    } else {
        *secret = eq_value(w, "--key-secret")?.to_string();
    }
    Some(Ok(1))
}

/// `_app_storage_import`'s loop and checks.
fn import(words: &[&str]) -> Result<Ask, Stop> {
    let (mut app, mut from, mut secret, mut conc, mut json) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        false,
    );
    let mut buckets = Vec::new();
    let mut rest = words;
    while let Some(w) = rest.first().copied() {
        if let Some(n) = source_flag(rest, &mut from, &mut secret) {
            rest = &rest[n?..];
            continue;
        }
        match w {
            "--bucket" => {
                buckets.push(value(rest)?.to_string());
                rest = &rest[2..];
                continue;
            }
            "--concurrency" => {
                conc = value(rest)?.to_string();
                rest = &rest[2..];
                continue;
            }
            "--json" => json = true,
            _ if eq_value(w, "--bucket").is_some() => {
                buckets.push(eq_value(w, "--bucket").unwrap_or_default().to_string())
            }
            _ if eq_value(w, "--concurrency").is_some() => {
                conc = eq_value(w, "--concurrency").unwrap_or_default().to_string()
            }
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ => app = w.to_string(),
        }
        rest = &rest[1..];
    }
    if app.is_empty() || from.is_empty() || secret.is_empty() {
        return Err(bad(IMPORT_NEEDS));
    }
    https_from(&from)?;
    key_secret_name(&secret)?;
    // `case "$conc" in *[!0-9]*|0*)`: digits only, and no leading zero.
    if !conc.is_empty() && (conc.starts_with('0') || !conc.bytes().all(|b| b.is_ascii_digit())) {
        return Err(bad(&format!(
            "--concurrency takes a whole number from 1, like 8 (got '{conc}')"
        )));
    }
    Ok(Ask::Import {
        app,
        from,
        secret,
        buckets,
        concurrency: conc,
        json,
    })
}

/// `_app_storage_key_secret_name`: `--key-secret` takes a vault secret's
/// name (the vault's name rule: letters, digits, `_ . -`, at most 64),
/// never the key itself. Anything else, or a value that starts like key
/// material (`eyJ`, `sk_`, `sb_`), is a usage line that names nothing of
/// it, exit 2.
fn key_secret_name(secret: &str) -> Result<(), Stop> {
    let looks_like_key = ["eyJ", "sk_", "sb_"].iter().any(|p| secret.starts_with(p));
    let name_rule = secret.len() <= 64
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
    if !looks_like_key && name_rule {
        return Ok(());
    }
    Err(Stop::usage(
        "Error: --key-secret takes the name of a vault secret (letters, digits, _ . -, at most 64), not the secret itself",
    ))
}

/// `_app_storage_https_from`: `--from` must be an `https://` URL.
fn https_from(from: &str) -> Result<(), Stop> {
    if from.starts_with("https://") {
        return Ok(());
    }
    Err(bad(
        "--from is the project's https:// URL, like https://<ref>.supabase.co",
    ))
}

/// `_app_storage_verify`'s loop and checks.
fn verify(words: &[&str]) -> Result<Ask, Stop> {
    let (mut app, mut from, mut secret, mut json) =
        (String::new(), String::new(), String::new(), false);
    let mut rest = words;
    while let Some(w) = rest.first().copied() {
        if let Some(n) = source_flag(rest, &mut from, &mut secret) {
            rest = &rest[n?..];
            continue;
        }
        match w {
            "--json" => json = true,
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ => app = w.to_string(),
        }
        rest = &rest[1..];
    }
    if app.is_empty() {
        return Err(bad(VERIFY_NEEDS));
    }
    if !from.is_empty() {
        https_from(&from)?;
    }
    if !secret.is_empty() {
        key_secret_name(&secret)?;
    }
    Ok(Ask::Verify {
        app,
        from,
        secret,
        json,
    })
}

/// `_app_storage_key`: `rotate` first, then its loop.
fn key(words: &[&str]) -> Result<Ask, Stop> {
    if words.first() != Some(&"rotate") {
        return Err(bad(KEY_ROTATE));
    }
    let (mut app, mut yes, mut json) = (String::new(), false, false);
    for w in &words[1..] {
        match *w {
            "--yes" | "-y" => yes = true,
            "--json" => json = true,
            _ if w.starts_with('-') => return Err(unknown(w)),
            _ => app = w.to_string(),
        }
    }
    if app.is_empty() {
        return Err(bad(&format!("name the App: {KEY_ROTATE}")));
    }
    Ok(Ask::KeyRotate { app, yes, json })
}

/// `_app_storage_usage`: the page the shell printed for `app storage
/// help` (the same heredoc).
fn page() -> String {
    crate::text::captured_form(&["app", "storage", "help"])
        .and_then(|f| f.captured)
        .map(|n| crate::text::render(crate::text::CAPTURED[n].out))
        .unwrap_or_default()
}

/// `_app_rt_post <path> <body>`: curl's `--max-time` is
/// `${K2_CP_MAX_TIME:-120}` ([`parse`] handed any other value to the
/// shell).
fn post(ctx: &mut Ctx, path: &str, body: &str) -> Result<Split, Exit> {
    let max = crate::families::compute::writes::post_max_time(std::env::var_os("K2_CP_MAX_TIME"))
        .flatten();
    let before = std::mem::replace(&mut ctx.client.compute_post_max_time, max);
    let sent = ctx.send(true, path, body, false);
    ctx.client.compute_post_max_time = before;
    sent
}

/// `_app_rt_post`, `_app_grace_done`, `_app_storage_print`: the 200's
/// answer printed, or how the command ended.
fn write(ctx: &mut Ctx, path: &str, body: &str, json: bool) -> Answer {
    let s = post(ctx, path, body)?;
    match super::grace::done(ctx, s, json) {
        Ok(body) => Ok(printed(&body, json)),
        Err(answer) => answer,
    }
}

/// `_app_storage_print "$json_out"`.
pub fn printed(body: &[u8], json: bool) -> Shown {
    super::access::answer(body, json, print_lines)
}

/// Runs it: what it printed, or the exit it ended with.
pub fn run(ctx: &mut Ctx, ask: &Ask) -> Answer {
    match ask {
        Ask::Page => Ok(Shown::out(page())),
        Ask::Get { read, app, json } => {
            let body = ctx.call(false, read.path(), &format!("app={}", quote(app)))?;
            Ok(printed(&body, *json))
        }
        Ask::Enable { app, json } => {
            let body = Cj::new().s("app", app).body();
            write(ctx, "/cli/app/storage/enable", &body, *json)
        }
        Ask::Bucket {
            op,
            app,
            bucket,
            public,
            limit,
            mimes,
            json,
        } => {
            let body = Cj::new()
                .s("app", app)
                .s("op", op)
                .s("id", bucket)
                .j("public", public)
                .s("fileSizeLimit", limit)
                .j("allowedMimeTypes", &listed(mimes))
                .body();
            write(ctx, "/cli/app/storage/bucket", &body, *json)
        }
        Ask::Ls {
            app,
            bucket,
            prefix,
            limit,
            json,
        } => {
            let q = format!(
                "app={}&bucket={}&prefix={}&limit={}",
                quote(app),
                quote(bucket),
                quote(prefix),
                quote(limit)
            );
            let body = ctx.call(false, "/cli/app/storage/ls", &q)?;
            Ok(printed(&body, *json))
        }
        Ask::Import {
            app,
            from,
            secret,
            buckets,
            concurrency,
            json,
        } => {
            let body = Cj::new()
                .s("app", app)
                .s("from", from)
                .s("keySecret", secret)
                .j("buckets", &listed(buckets))
                .n("concurrency", concurrency)
                .body();
            let s = post(ctx, "/cli/app/storage/import", &body)?;
            let body = match super::grace::done(ctx, s, *json) {
                Ok(body) => body,
                Err(answer) => return answer,
            };
            if *json {
                return Ok(raw(&body));
            }
            Ok(Shown::out(format!(
                "import started for {app} from {}{STARTED_WATCH}{app}\n",
                shown_url(from).trim_end_matches('\n')
            )))
        }
        Ask::Verify {
            app,
            from,
            secret,
            json,
        } => {
            let body = Cj::new()
                .s("app", app)
                .s("from", from)
                .s("keySecret", secret)
                .body();
            let s = post(ctx, "/cli/app/storage/verify", &body)?;
            let body = match super::grace::done(ctx, s, *json) {
                Ok(body) => body,
                Err(answer) => return answer,
            };
            let mut shown = printed(&body, *json);
            if shown.exit != Exit::Ok {
                // The printer raised: set -e ends the command there.
                return Ok(shown);
            }
            // `sys.exit(0 if json.load(sys.stdin).get("clean") else 1)`.
            let r = py::load(&body, 1)
                .and_then(|v| py::dget(&v, "clean", 1))
                .map(|c| {
                    if py::truthy(&c) {
                        Exit::Ok
                    } else {
                        Exit::Error
                    }
                });
            let tail = Out::default().done(r);
            shown.stderr.push_str(&tail.stderr);
            shown.exit = tail.exit;
            Ok(shown)
        }
        Ask::KeyRotate { app, yes, json } => {
            let body = Cj::new()
                .s("app", app)
                .b("yes", if *yes { "1" } else { "" })
                .body();
            write(ctx, "/cli/app/storage/key/rotate", &body, *json)
        }
    }
}

/// `shown(u)` (lines 4 to 16): a URL with what's before the last `@` of
/// its authority (after the first `://`, up to the first `/`, `?` or `#`)
/// as `***`; anything else as it is.
fn shown(u: &Value) -> Value {
    match u {
        Value::Str(t) => match t.as_str() {
            Some(text) => Value::Str(Text::from(shown_url(text).as_str())),
            None => u.clone(),
        },
        _ => u.clone(),
    }
}

/// `_app_storage_shown_url` and the printer's `shown` on a string.
pub fn shown_url(u: &str) -> String {
    let Some((scheme, rest)) = u.split_once("://") else {
        return u.to_string();
    };
    let n = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, tail) = rest.split_at(n);
    match auth.rsplit_once('@') {
        Some((_, host)) => format!("{scheme}://***@{host}{tail}"),
        None => u.to_string(),
    }
}

/// `human(n)` (lines 17 to 24), called from line `from`.
fn human(n: &Value, from: u32) -> Result<String, Raise> {
    if *n == Value::Null {
        return Ok("-".to_string());
    }
    let inside = |line: u32, e: String| Raise::inside(from, line, "human", e);
    // `n = float(n)`.
    let mut x = match n {
        Value::Float(f) => *f,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Int(digits) => {
            let f: f64 = digits.parse().unwrap_or(f64::INFINITY);
            if f.is_infinite() {
                return Err(inside(
                    20,
                    "OverflowError: int too large to convert to float".to_string(),
                ));
            }
            f
        }
        Value::Str(_) => {
            let text = pyfmt::str_of(n);
            crate::out::pylib::ops::float(&text).ok_or_else(|| {
                inside(
                    20,
                    format!(
                        "ValueError: could not convert string to float: {}",
                        pyfmt::repr(n)
                    ),
                )
            })?
        }
        other => {
            return Err(inside(
                20,
                format!(
                    "TypeError: float() argument must be a string or a real number, not '{}'",
                    pyfmt::type_name(other)
                ),
            ))
        }
    };
    if x < 1024.0 {
        let d = pyfmt::percent_d(&Value::Float(x)).map_err(|e| inside(23, e))?;
        return Ok(format!("{d} B"));
    }
    for u in ["KiB", "MiB", "GiB"] {
        x /= 1024.0;
        if x < 1024.0 || u == "GiB" {
            return Ok(format!("{} {u}", py::f(x, 0, 1)));
        }
    }
    unreachable!("GiB ends the loop")
}

fn public_word(b: &Value, line: u32) -> Result<&'static str, Raise> {
    Ok(if py::truthy(&py::dget(b, "public", line)?) {
        "PUBLIC "
    } else {
        "private"
    })
}

/// `x.get(key) or []`, walked.
fn listed_in(v: &Value, key: &str, line: u32) -> Result<Vec<Value>, Raise> {
    py::iter(&py::or(py::dget(v, key, line)?, py::empty_list()), line)
}

/// `_app_storage_print`'s Python, line for line.
pub fn print_lines(body: &[u8], o: &mut Out) -> Result<Exit, Raise> {
    let v = py::load(body, 3)?;
    if py::contains(&v, "on", 25)? {
        status_lines(&v, o)?;
    } else if py::contains(&v, "buckets", 37)? {
        let buckets = py::idx(&v, "buckets", 38)?;
        for b in py::iter(&buckets, 38)? {
            let id = py::idx(&b, "id", 39)?;
            let public = public_word(&b, 39)?;
            let limit = human(&py::dget(&b, "file_size_limit", 39)?, 39)?;
            let types = py::join(
                ",",
                &py::or(py::dget(&b, "allowed_mime_types", 39)?, py::empty_list()),
                39,
            )?;
            o.line(&format!(
                "{} {public}  limit {limit}  types {}",
                py::left(&id, 24),
                if types.is_empty() { "any" } else { &types }
            ));
        }
        if !py::truthy(&py::idx(&v, "buckets", 40)?) {
            o.line("no buckets");
        }
    } else if py::contains(&v, "entries", 42)? {
        let entries = py::idx(&v, "entries", 43)?;
        for e in py::iter(&entries, 43)? {
            if py::dget(&e, "id", 44)? == Value::Null {
                o.line(&format!("  {}/", py::s(&py::idx(&e, "name", 45)?)));
            } else {
                let md = py::or(py::dget(&e, "metadata", 47)?, Value::Object(Vec::new()));
                let name = py::idx(&e, "name", 48)?;
                let size = human(&py::dget(&md, "size", 48)?, 48)?;
                let mime = py::or(py::dget(&md, "mimetype", 48)?, py::text(""));
                o.line(&format!(
                    "  {} {}  {}",
                    py::left(&name, 48),
                    py::rjust(&size, 10),
                    py::s(&mime)
                ));
            }
        }
        if !py::truthy(&py::idx(&v, "entries", 49)?) {
            o.line("(empty)");
        }
    } else if py::contains(&v, "state", 51)? {
        import_status_lines(&v, o)?;
    } else if py::contains(&v, "verify", 60)? {
        verify_lines(&v, o)?;
    } else {
        for k in ["warning", "note"] {
            if py::truthy(&py::dget(&v, k, 73)?) {
                o.line(&format!("{k}: {}", py::s(&py::idx(&v, k, 74)?)));
            }
        }
        let Value::Object(pairs) = &v else {
            unreachable!("v.get answered, so v is a dict")
        };
        let rest: Vec<(Text, Value)> = pairs
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), Some("warning" | "note")))
            .cloned()
            .collect();
        o.line(&json::to_string(&Value::Object(rest), &Options::default()).unwrap_or_default());
    }
    Ok(Exit::Ok)
}

/// The `"on" in v` branch (lines 26 to 36).
fn status_lines(v: &Value, o: &mut Out) -> Result<(), Raise> {
    if !py::truthy(&py::idx(v, "on", 26)?) {
        o.line(&format!(
            "storage is off for {}: {}",
            py::s(&py::dget(v, "app", 27)?),
            py::s(&py::dget(v, "hint", 27)?)
        ));
    } else {
        let app = py::idx(v, "app", 29)?;
        let database = py::idx(v, "database", 29)?;
        let schema = if py::truthy(&py::dget(v, "schema", 29)?) {
            "in"
        } else {
            "MISSING"
        };
        let anon = if py::truthy(&py::dget(v, "anon", 29)?) {
            "on"
        } else {
            "off"
        };
        o.line(&format!(
            "storage for {}: database {}, schema {schema}, anon lane {anon}",
            py::s(&app),
            py::s(&database)
        ));
        for b in listed_in(v, "buckets", 30)? {
            let id = py::idx(&b, "id", 31)?;
            let public = public_word(&b, 31)?;
            let limit = human(&py::dget(&b, "file_size_limit", 31)?, 31)?;
            o.line(&format!(
                "  bucket {} {public}  limit {limit}",
                py::left(&id, 24)
            ));
        }
    }
    let imp = py::dget(v, "import", 32)?;
    if py::truthy(&imp) {
        let from = py::idx(&imp, "from", 34)?;
        let status = py::idx(&imp, "status", 34)?;
        let counts: Vec<Value> = ["copied", "skipped", "failed", "planned"]
            .iter()
            .map(|k| py::idx(&imp, k, 34))
            .collect::<Result<_, _>>()?;
        let d: Vec<String> = counts
            .iter()
            .map(|c| py::d(c, 0, 34))
            .collect::<Result<_, _>>()?;
        o.line(&format!(
            "last import from {}: {} ({} copied, {} skipped, {} failed of {})",
            py::s(&shown(&from)),
            py::s(&status),
            d[0],
            d[1],
            d[2],
            d[3]
        ));
    }
    for w in listed_in(v, "warnings", 35)? {
        o.line(&format!("warning: {}", py::s(&w)));
    }
    Ok(())
}

/// The `"state" in v` branch (lines 52 to 59).
fn import_status_lines(v: &Value, o: &mut Out) -> Result<(), Raise> {
    let s = py::dget(v, "state", 52)?;
    if !py::truthy(&s) {
        o.line(&format!(
            "no import has run for {}",
            py::s(&py::dget(v, "app", 54)?)
        ));
        return Ok(());
    }
    let running = if py::truthy(&py::dget(v, "running", 56)?) {
        "running:"
    } else {
        "last"
    };
    let from = py::idx(&s, "from", 56)?;
    let status = py::idx(&s, "status", 56)?;
    o.line(&format!(
        "{running} import from {}: {}",
        py::s(&shown(&from)),
        py::s(&status)
    ));
    // The tuple's items in order (human's own raise before a later
    // KeyError), then each `%d`.
    let buckets = py::idx(&s, "buckets", 57)?;
    let planned = py::idx(&s, "planned", 57)?;
    let copied = py::idx(&s, "copied", 57)?;
    let bytes = human(&py::idx(&s, "bytesCopied", 57)?, 57)?;
    let skipped = py::idx(&s, "skipped", 57)?;
    let failed = py::idx(&s, "failed", 57)?;
    let buckets = py::d(&buckets, 0, 57)?;
    let planned = py::d(&planned, 0, 57)?;
    let copied = py::d(&copied, 0, 57)?;
    let skipped = py::d(&skipped, 0, 57)?;
    let failed = py::d(&failed, 0, 57)?;
    o.line(&format!(
        "  buckets {buckets}, objects {planned}: {copied} copied ({bytes}), {skipped} skipped (unchanged), {failed} failed"
    ));
    for e in listed_in(&s, "errors", 58)? {
        o.line(&format!("  error: {}", py::s(&e)));
    }
    Ok(())
}

/// The `"verify" in v` branch (lines 61 to 70).
fn verify_lines(v: &Value, o: &mut Out) -> Result<(), Raise> {
    let r = py::idx(v, "verify", 61)?;
    let clean = if py::truthy(&py::idx(v, "clean", 62)?) {
        "clean"
    } else {
        "NOT CLEAN"
    };
    let checked = py::idx(&r, "checked", 62)?;
    let ok = py::idx(&r, "ok", 62)?;
    o.line(&format!(
        "{clean}: {} objects checked, {} ok",
        py::d(&checked, 0, 62)?,
        py::d(&ok, 0, 62)?
    ));
    for (key, line, head) in [
        ("bad", 63, "  bad: "),
        ("missing", 65, "  missing here: "),
        ("retired", 67, "  retired, deleted after the grace: "),
        ("orphans", 69, "  bytes no row names (kept): "),
    ] {
        for x in listed_in(&r, key, line)? {
            o.line(&format!("{head}{}", py::s(&x)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(words: &[&str]) -> Result<Ask, String> {
        parse(words)
            .expect("the binary's")
            .map_err(|stop| format!("{} {}", stop.exit.code(), stop.line))
    }

    fn lines(body: &str) -> Result<String, String> {
        let mut o = Out::default();
        match print_lines(body.as_bytes(), &mut o) {
            Ok(_) => Ok(o.stdout),
            Err(e) => Err(e.exception),
        }
    }

    #[test]
    fn a_usage_mistake_is_the_json_line_and_exit_1() {
        assert_eq!(
            ask(&["frob"]).unwrap_err(),
            format!(
                "1 {{\"error\":\"usage\",\"hint\":\"{} app storage status|enable|buckets|bucket|ls|import|import-status|verify|key \\u2026 ({} app storage --help)\"}}",
                cli_name!(),
                cli_name!()
            )
        );
        assert!(ask(&["status", "a", "b"])
            .unwrap_err()
            .contains("one App at a time"));
        assert!(ask(&["ls", "a", "b", "c", "d"])
            .unwrap_err()
            .contains("unexpected 'd'"));
        assert_eq!(
            ask(&["bucket", "create", "a", "--mime"]).unwrap_err(),
            "2 Error: --mime takes a value"
        );
        assert!(ask(&["key", "spin"]).unwrap_err().contains("key rotate"));
        // A carriage return in a word is a newline in the hint.
        assert!(ask(&["status", "a", "b\rc"])
            .unwrap_err()
            .contains("(got b\\nc too)"));
    }

    #[test]
    fn key_secret_takes_a_name_never_the_key() {
        let longest = "a".repeat(64);
        for ok in ["SUPA", "supa_service-key.1", longest.as_str()] {
            let w = ["import", "a", "--from", "https://u", "--key-secret", ok];
            assert!(ask(&w).is_ok(), "{ok}");
        }
        let too_long = "a".repeat(65);
        let bad = [
            "eyJhbGciOi",
            "sk_live_x",
            "sb_secret_x",
            too_long.as_str(),
            "with space",
            "a/b",
            "caf\u{e9}",
        ];
        for value in bad {
            for verb in ["import", "verify"] {
                let w = [verb, "a", "--from", "https://u", "--key-secret", value];
                let e = ask(&w).expect_err(value);
                let want = "2 Error: --key-secret takes the name of a vault secret";
                assert!(e.starts_with(want), "{value}: {e}");
                assert!(!e.contains(value), "{value}: {e}");
            }
        }
    }

    #[test]
    fn concurrency_is_a_whole_number_from_one() {
        let base = ["import", "a", "--from", "https://u", "--key-secret", "s"];
        for bad in ["0", "08", "2.5", "-3", "eight", "\u{0661}"] {
            let mut w = base.to_vec();
            w.extend(["--concurrency", bad]);
            assert!(
                ask(&w).unwrap_err().contains("whole number from 1"),
                "{bad}"
            );
        }
        let mut w = base.to_vec();
        w.push("--concurrency=12");
        assert!(matches!(ask(&w), Ok(Ask::Import { concurrency, .. }) if concurrency == "12"));
        // The required flags come first.
        assert!(ask(&["import", "a", "--concurrency", "x"])
            .unwrap_err()
            .contains("--key-secret <name>"));
    }

    #[test]
    fn from_is_https_and_shown_without_its_user() {
        for w in [
            &[
                "import",
                "a",
                "--from",
                "http://u",
                "--key-secret",
                "s",
                "--concurrency",
                "x",
            ][..],
            &["verify", "a", "--from=ftp://u"],
        ] {
            assert!(ask(w).unwrap_err().contains("https:// URL"), "{w:?}");
        }
        assert!(ask(&["verify", "a"]).is_ok());
        assert_eq!(
            shown_url("https://ada:pw@x@acme.supabase.co/p@q?r#s"),
            "https://***@acme.supabase.co/p@q?r#s"
        );
        assert_eq!(
            shown_url("https://acme.supabase.co/a@b"),
            "https://acme.supabase.co/a@b"
        );
        assert_eq!(shown_url("acme@x"), "acme@x");
        assert_eq!(shown(&Value::Int("1".into())), Value::Int("1".into()));
    }

    #[test]
    fn lists_are_the_shells_stripped_lines() {
        assert_eq!(listed(&[]), "");
        assert_eq!(
            listed(&[" a ".into(), "".into(), "b\rc".into(), "d\u{a0}".into()]),
            r#"["a", "b", "c", "d"]"#
        );
        assert_eq!(listed(&["".into()]), "[]");
    }

    #[test]
    fn the_bucket_body_as_compute_json_writes_it() {
        let Ok(Ask::Bucket {
            public,
            limit,
            mimes,
            ..
        }) = ask(&[
            "bucket",
            "create",
            "shop",
            "logos",
            "--public",
            "--file-size-limit=50MB",
            "--mime=image/png",
            "--mime",
            "image/jpeg",
        ])
        else {
            panic!("a bucket create")
        };
        let body = Cj::new()
            .s("app", "shop")
            .s("op", "create")
            .s("id", "logos")
            .j("public", public)
            .s("fileSizeLimit", &limit)
            .j("allowedMimeTypes", &listed(&mimes))
            .body();
        assert_eq!(
            body,
            r#"{"app": "shop", "op": "create", "id": "logos", "public": true, "fileSizeLimit": "50MB", "allowedMimeTypes": ["image/png", "image/jpeg"]}"#
        );
    }

    #[test]
    fn sizes_read_as_the_shells_human() {
        let h = |v: Value| human(&v, 18);
        assert_eq!(h(Value::Null).unwrap(), "-");
        assert_eq!(h(Value::Int("1023".into())).unwrap(), "1023 B");
        assert_eq!(h(Value::Int("1536".into())).unwrap(), "1.5 KiB");
        assert_eq!(h(Value::Float(-0.5)).unwrap(), "0 B");
        assert_eq!(h(Value::Str(Text::from("5e9"))).unwrap(), "4.7 GiB");
        assert_eq!(h(Value::Float(f64::NAN)).unwrap(), "nan GiB");
        assert!(h(Value::Str(Text::from("50MB")))
            .unwrap_err()
            .exception
            .starts_with("ValueError: could not convert string to float: '50MB'"));
        assert!(h(Value::Float(f64::NEG_INFINITY))
            .unwrap_err()
            .exception
            .starts_with("OverflowError"));
        assert!(h(Value::Array(vec![]))
            .unwrap_err()
            .exception
            .starts_with("TypeError: float() argument"));
    }

    #[test]
    fn the_printer_reads_each_answer_as_the_shell_does() {
        assert_eq!(
            lines(r#"{"on":false,"app":"a","hint":"h"}"#).unwrap(),
            "storage is off for a: h\n"
        );
        assert_eq!(
            lines(r#"{"on":true,"app":"a","database":"d","schema":true,"buckets":[{"id":"logos","public":true,"file_size_limit":2048}],"import":{"from":"u","status":"done","copied":1,"skipped":2,"failed":0,"planned":3},"warnings":["w"]}"#).unwrap(),
            format!(
                "storage for a: database d, schema in, anon lane off\n  bucket {:<24} PUBLIC   limit 2.0 KiB\nlast import from u: done (1 copied, 2 skipped, 0 failed of 3)\nwarning: w\n",
                "logos"
            )
        );
        assert_eq!(lines(r#"{"buckets":[]}"#).unwrap(), "no buckets\n");
        assert_eq!(
            lines(r#"{"entries":[{"name":"dir","id":null},{"name":"f","id":"1","metadata":{"size":10,"mimetype":"text/plain"}}]}"#).unwrap(),
            format!("  dir/\n  {:<48} {:>10}  text/plain\n", "f", "10 B")
        );
        assert_eq!(lines(r#"{"entries":[]}"#).unwrap(), "(empty)\n");
        assert_eq!(
            lines(r#"{"state":null,"app":"a"}"#).unwrap(),
            "no import has run for a\n"
        );
        assert_eq!(
            lines(r#"{"verify":{"checked":2,"ok":1,"bad":["x"]},"clean":false}"#).unwrap(),
            "NOT CLEAN: 2 objects checked, 1 ok\n  bad: x\n"
        );
        assert_eq!(
            lines(r#"{"note":"n é","ok":true,"x":"é"}"#).unwrap(),
            "note: n é\n{\"ok\": true, \"x\": \"\\u00e9\"}\n"
        );
        assert_eq!(
            lines("[]").unwrap_err(),
            "AttributeError: 'list' object has no attribute 'get'"
        );
        assert_eq!(
            lines("3").unwrap_err(),
            "TypeError: argument of type 'int' is not iterable"
        );
        assert_eq!(lines(r#"{"on":true}"#).unwrap_err(), "KeyError: 'app'");
    }
}

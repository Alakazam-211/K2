//! The Supabase-compatible data layer of one App (`cli/src/app-compat.sh`):
//! `app compat on|off|status|set|sync-users` (`cmd_app_compat`), `app
//! identity issuer add|rm, issuers, unlink` (`cmd_app_identity`), each
//! page with no verb, and `app user meta` (`cmd_app_user_meta`, which
//! `cmd_skin` hands its `meta` word to).
//!
//! The exits are the family's own: 0 ok, 1 a usage mistake (one JSON
//! line, `_app_compat_bad`) or a 400 (`_app_db_fail`), 3 refused.
//!
//! - The writes POST once with curl's 300 seconds (`_app_compat_post`),
//!   but `identity unlink` and `user meta`, 60 seconds.
//! - `compat status` and `identity issuers` are GETs.
//! - `--json`: the answer as it came, exit 0. Else the shell's Python
//!   (`_app_compat_print`, unlink's and meta's printers), line for line.
//!
//! Only names and counts are printed, never a password, a key or a URL
//! with credentials.

use super::call::{Cj, Ctx};
use super::py::{self, Out};
use super::{Answer, Stop};
use crate::exit::Exit;
use crate::families::{Raise, Shown};
use crate::out::json::{self, Options, Text, Value};
use crate::transport::encode::quote;
use k2_client::{cli_name, product_name};

/// `_app_compat_usage`'s page.
pub const COMPAT_PAGE: &str = "app/compat";
/// `_app_identity_usage`'s page.
pub const IDENTITY_PAGE: &str = "app/identity";

/// What the words ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// A page, on stdout.
    Page(&'static str),
    /// `_app_compat_post <path> <body>`: the POST, then the print.
    Post {
        path: &'static str,
        body: String,
        json: bool,
    },
    /// A GET of `path?app=<app>`, then the print.
    Read {
        path: &'static str,
        app: String,
        json: bool,
    },
    /// `identity unlink`.
    Unlink { body: String, json: bool },
    /// `user meta`.
    Meta { body: String, json: bool },
}

/// `_app_compat_bad <hint>`: `{"error":"usage","hint":…}`, exit 1.
pub fn bad(hint: &str) -> Stop {
    let hint =
        json::to_string(&Value::Str(Text::from(hint)), &Options::default()).unwrap_or_default();
    Stop {
        line: format!("{{\"error\":\"usage\",\"hint\":{hint}}}"),
        exit: Exit::Error,
    }
}

fn help_in(rest: &[&str]) -> bool {
    rest.iter().any(|w| matches!(*w, "-h" | "--help"))
}

/// The words after `compat`. `None`: a help form (the front's or the
/// shell's).
pub fn parse_compat(rest: &[&str]) -> Option<Result<Ask, Stop>> {
    if help_in(rest) {
        return None;
    }
    let cli = cli_name!();
    let sub = match rest.first().copied().unwrap_or("") {
        s @ ("on" | "off" | "status" | "set" | "sync-users") => s,
        "" | "help" => return Some(Ok(Ask::Page(COMPAT_PAGE))),
        _ => {
            return Some(Err(bad(concat!(
                cli_name!(),
                " app compat on|off|status|set|sync-users <app-id> (",
                cli_name!(),
                " app compat --help)"
            ))))
        }
    };
    let (mut app, mut db, mut json_out, mut pos) =
        (String::new(), String::new(), false, Vec::new());
    let mut words = &rest[1..];
    while let Some(word) = words.first().copied() {
        match word {
            "--json" => json_out = true,
            "--db" => match words.get(1) {
                Some(v) if !v.is_empty() => {
                    db = v.to_string();
                    words = &words[2..];
                    continue;
                }
                _ => return Some(Err(bad("--db needs a value"))),
            },
            _ if word.starts_with("--db=") => db = word["--db=".len()..].to_string(),
            _ if word.starts_with('-') => {
                return Some(Err(bad(&format!(
                    "unknown flag {word} ({cli} app compat --help)"
                ))))
            }
            _ if app.is_empty() => app = word.to_string(),
            _ => pos.push(word.to_string()),
        }
        words = &words[1..];
    }
    if app.is_empty() {
        return Some(Err(bad(&format!(
            "name the App: {cli} app compat {sub} <app-id>"
        ))));
    }
    let post = |path: &'static str, body: Cj| Ask::Post {
        path,
        body: body.body(),
        json: json_out,
    };
    Some(Ok(match sub {
        "on" => {
            if db.is_empty() {
                return Some(Err(bad(&format!(
                    "name the database: {cli} app compat on {app} --db <name> ({cli} db list)"
                ))));
            }
            post("/cli/app/compat/on", Cj::new().s("app", &app).s("db", &db))
        }
        "off" => post("/cli/app/compat/off", Cj::new().s("app", &app)),
        "sync-users" => post("/cli/app/compat/sync-users", Cj::new().s("app", &app)),
        "set" => {
            if pos.len() != 2 {
                return Some(Err(bad(&format!(
                    "{cli} app compat set {app} <setting> <value> ({cli} app compat --help)"
                ))));
            }
            post(
                "/cli/app/compat/set",
                Cj::new()
                    .s("app", &app)
                    .s("key", &pos[0])
                    .s("value", &pos[1]),
            )
        }
        _ => Ask::Read {
            path: "/cli/app/compat/status",
            app,
            json: json_out,
        },
    }))
}

/// The words after `identity`. `None`: a help form (the front's or the
/// shell's).
pub fn parse_identity(rest: &[&str]) -> Option<Result<Ask, Stop>> {
    if help_in(rest) {
        return None;
    }
    let cli = cli_name!();
    let (sub, verb, mut words) = match rest.first().copied().unwrap_or("") {
        "issuer" => match rest.get(1).copied().unwrap_or("") {
            v @ ("add" | "rm") => ("issuer", v, &rest[2..]),
            "help" => return Some(Ok(Ask::Page(IDENTITY_PAGE))),
            _ => {
                return Some(Err(bad(concat!(
                    cli_name!(),
                    " app identity issuer add|rm <app-id> \u{2026} (",
                    cli_name!(),
                    " app identity --help)"
                ))))
            }
        },
        s @ ("issuers" | "unlink") => (s, "", &rest[1..]),
        "" | "help" => return Some(Ok(Ask::Page(IDENTITY_PAGE))),
        _ => {
            return Some(Err(bad(concat!(
                cli_name!(),
                " app identity issuer add|rm, issuers, unlink (",
                cli_name!(),
                " app identity --help)"
            ))))
        }
    };
    let (mut app, mut json_out, mut pos) = (String::new(), false, Vec::new());
    let (mut key, mut iss, mut aud, mut jwks) =
        (String::new(), String::new(), String::new(), String::new());
    while let Some(word) = words.first().copied() {
        match word {
            "--json" => json_out = true,
            "--key" | "--issuer" | "--audience" | "--jwks" => {
                let v = match words.get(1) {
                    Some(v) if !v.is_empty() => v.to_string(),
                    _ => return Some(Err(bad(&format!("{word} needs a value")))),
                };
                match word {
                    "--key" => key = v,
                    "--issuer" => iss = v,
                    "--audience" => aud = v,
                    _ => jwks = v,
                }
                words = &words[2..];
                continue;
            }
            _ if word.starts_with('-') => {
                return Some(Err(bad(&format!(
                    "unknown flag {word} ({cli} app identity --help)"
                ))))
            }
            _ if app.is_empty() => app = word.to_string(),
            _ => pos.push(word.to_string()),
        }
        words = &words[1..];
    }
    if app.is_empty() {
        return Some(Err(bad(concat!(
            "name the App (",
            cli_name!(),
            " app identity --help)"
        ))));
    }
    Some(Ok(match (sub, verb) {
        ("issuer", "add") => {
            if key.is_empty() || iss.is_empty() || aud.is_empty() || jwks.is_empty() {
                return Some(Err(bad(
                    "issuer add needs --key, --issuer, --audience and --jwks",
                )));
            }
            // The key set is fetched over https only.
            if !jwks.starts_with("https://") {
                return Some(Err(bad(concat!(
                    "--jwks must be an https:// URL (",
                    product_name!(),
                    " fetches the key set over https only)"
                ))));
            }
            Ask::Post {
                path: "/cli/app/identity/issuer/add",
                body: Cj::new()
                    .s("app", &app)
                    .s("key", &key)
                    .s("issuer", &iss)
                    .s("audience", &aud)
                    .s("jwks", &jwks)
                    .body(),
                json: json_out,
            }
        }
        ("issuer", _) => {
            if pos.len() != 1 {
                return Some(Err(bad(&format!(
                    "{cli} app identity issuer rm {app} <iss|key>"
                ))));
            }
            Ask::Post {
                path: "/cli/app/identity/issuer/rm",
                body: Cj::new().s("app", &app).s("issuer", &pos[0]).body(),
                json: json_out,
            }
        }
        ("unlink", _) => {
            if pos.len() != 1 {
                return Some(Err(bad(&format!("{cli} app identity unlink {app} <user>"))));
            }
            Ask::Unlink {
                body: Cj::new().s("app", &app).s("user", &pos[0]).body(),
                json: json_out,
            }
        }
        _ => Ask::Read {
            path: "/cli/app/identity/issuers",
            app,
            json: json_out,
        },
    }))
}

/// The words after `user` (`meta` first). `cmd_skin`'s check comes
/// first: `--role` with no `--app` or `--test` is its line, exit 2.
/// `None`: a help form (the front's or the shell's).
pub fn parse_meta(words: &[&str]) -> Option<Result<Ask, Stop>> {
    let has_app = words
        .iter()
        .any(|a| matches!(*a, "--app" | "--test") || a.starts_with("--app="));
    if !has_app && words.contains(&"--role") {
        return Some(Err(Stop::usage(crate::families::skin::USER_ROLE_ERR)));
    }
    let mut rest = words.get(1..).unwrap_or_default();
    if help_in(rest) {
        return None;
    }
    let cli = cli_name!();
    let (mut app, mut user, mut am, mut um, mut json_out) = (
        String::new(),
        String::new(),
        String::new(),
        String::new(),
        false,
    );
    while let Some(word) = rest.first().copied() {
        match word {
            "--json" => json_out = true,
            "--app-metadata" | "--user-metadata" => {
                let Some(v) = rest.get(1) else {
                    return Some(Err(bad(&format!("{word} needs a JSON object"))));
                };
                if word == "--app-metadata" {
                    am = v.to_string();
                } else {
                    um = v.to_string();
                }
                rest = &rest[2..];
                continue;
            }
            _ if word.starts_with('-') => {
                return Some(Err(bad(&format!(
                    "unknown flag {word} ({cli} app user meta --help)"
                ))))
            }
            _ if app.is_empty() => app = word.to_string(),
            _ if user.is_empty() => user = word.to_string(),
            _ => {
                return Some(Err(bad(concat!(
                    cli_name!(),
                    " app user meta <app-id> <user>"
                ))))
            }
        }
        rest = &rest[1..];
    }
    if app.is_empty() || user.is_empty() {
        return Some(Err(bad(concat!(
            cli_name!(),
            " app user meta <app-id> <user> (",
            cli_name!(),
            " app user meta --help)"
        ))));
    }
    // `_compute_json`'s `json.loads` of each value; one it can't read is
    // the usage line.
    let reads = |v: &str| v.is_empty() || crate::out::pylib::json::loads(v).is_ok();
    if !reads(&am) || !reads(&um) {
        return Some(Err(bad(
            "--app-metadata and --user-metadata take JSON objects",
        )));
    }
    let body = Cj::new()
        .s("app", &app)
        .s("user", &user)
        .j("appMetadata", &am)
        .j("userMetadata", &um)
        .body();
    Some(Ok(Ask::Meta {
        body,
        json: json_out,
    }))
}

/// Runs it: what it printed, or the exit it ended with.
pub fn run(ctx: &mut Ctx, ask: &Ask) -> Answer {
    match ask {
        Ask::Page(page) => Ok(Shown::out(crate::text::help(page).unwrap_or_default())),
        Ask::Post { path, body, json } => {
            let s = ctx.post_max(path, body, 300)?;
            if !s.ok() {
                return Err(super::walls::db_fail(ctx, &s));
            }
            Ok(super::access::answer(&s.body, *json, print_lines))
        }
        Ask::Read { path, app, json } => {
            let s = ctx.send(false, path, &format!("app={}", quote(app)), false)?;
            if !s.ok() {
                return Err(super::walls::db_fail(ctx, &s));
            }
            Ok(super::access::answer(&s.body, *json, print_lines))
        }
        Ask::Unlink { body, json } => {
            let s = ctx.post_max("/cli/app/identity/unlink", body, 60)?;
            if !s.ok() {
                return Err(super::walls::db_fail(ctx, &s));
            }
            Ok(super::access::answer(&s.body, *json, unlink_lines))
        }
        Ask::Meta { body, json } => {
            let s = ctx.post_max("/cli/app/user/meta", body, 60)?;
            if !s.ok() {
                return Err(super::walls::db_fail(ctx, &s));
            }
            Ok(super::access::answer(&s.body, *json, meta_lines))
        }
    }
}

fn empty_dict() -> Value {
    Value::Object(Vec::new())
}

fn on_off(v: &Value) -> &'static str {
    if py::truthy(v) {
        "on"
    } else {
        "off"
    }
}

/// `_app_compat_print`'s Python.
pub fn print_lines(body: &[u8], o: &mut Out) -> Result<Exit, Raise> {
    let v = py::load(body, 3)?;
    let c = py::or(py::dget(&v, "compat", 4)?, empty_dict());
    if py::dget(&v, "on", 5)? == Value::Bool(false) {
        let app = py::s(&py::dget(&v, "app", 6)?);
        o.line(&format!(
            "{app}: the Supabase-compatible layer is off ({} app compat on {app} --db <name>)",
            cli_name!()
        ));
        return Ok(Exit::Ok);
    }
    if py::truthy(&c) {
        let (app, database, login) = (
            py::dget(&c, "app", 9)?,
            py::dget(&c, "database", 9)?,
            py::dget(&c, "authenticator", 9)?,
        );
        o.line(&format!(
            "{} \u{2192} {}  door login {}",
            py::s(&app),
            py::s(&database),
            py::s(&login)
        ));
        let (anon, public, sub, unknown) = (
            py::dget(&c, "anon", 11)?,
            py::dget(&c, "serviceKeyPublic", 11)?,
            py::dget(&c, "sub", 11)?,
            py::dget(&c, "unknownEmail", 11)?,
        );
        o.line(&format!(
            "anon {} \u{b7} server key on the public host {} \u{b7} sub {} \u{b7} unknown email {}",
            on_off(&anon),
            on_off(&public),
            py::s(&sub),
            py::s(&unknown)
        ));
        let schemas = py::join(
            ",",
            &py::or(py::dget(&c, "schemas", 12)?, py::empty_list()),
            12,
        )?;
        let mut origins = py::join(
            ",",
            &py::or(py::dget(&c, "origins", 12)?, py::empty_list()),
            12,
        )?;
        if origins.is_empty() {
            origins = "same origin only".to_string();
        }
        let limits = py::or(py::dget(&c, "limits", 12)?, empty_dict());
        let rows = py::dget(&limits, "maxRows", 12)?;
        o.line(&format!(
            "schemas {schemas} \u{b7} origins {origins} \u{b7} max rows {}",
            py::s(&rows)
        ));
    }
    let u = py::dget(&v, "users", 13)?;
    if matches!(u, Value::Object(_)) {
        let (added, changed, removed) = (
            py::dget(&u, "inserted", 15)?,
            py::dget(&u, "updated", 15)?,
            py::dget(&u, "deleted", 15)?,
        );
        o.line(&format!(
            "auth.users: {} added, {} changed, {} removed",
            py::s(&added),
            py::s(&changed),
            py::s(&removed)
        ));
    }
    let issuers = py::or(py::dget(&v, "issuers", 16)?, py::empty_list());
    for i in py::iter(&issuers, 16)? {
        let k = py::or(py::dget(&i, "keys", 17)?, empty_dict());
        let (key, issuer, audience) = (
            py::dget(&i, "key", 18)?,
            py::dget(&i, "issuer", 18)?,
            py::dget(&i, "audience", 18)?,
        );
        let fetched = if py::truthy(&py::dget(&k, "fetched", 18)?) {
            "fetched"
        } else {
            "not fetched yet"
        };
        o.line(&format!(
            "issuer {}  {}  aud {}  keys {fetched}",
            py::s(&key),
            py::s(&issuer),
            py::s(&audience)
        ));
    }
    let warnings = py::or(py::dget(&v, "warnings", 19)?, py::empty_list());
    for w in py::iter(&warnings, 19)? {
        o.line(&format!("warning: {}", py::s(&w)));
    }
    if py::truthy(&py::dget(&v, "note", 21)?) {
        o.line(&format!("note: {}", py::s(&py::idx(&v, "note", 22)?)));
    }
    Ok(Exit::Ok)
}

/// `identity unlink`'s one-liner.
pub fn unlink_lines(body: &[u8], o: &mut Out) -> Result<Exit, Raise> {
    let v = py::load(body, 1)?;
    let (user, cleared) = (py::dget(&v, "user", 1)?, py::dget(&v, "cleared", 1)?);
    o.line(&format!(
        "{}: {} recorded sign-in pair(s) cleared",
        py::s(&user),
        py::s(&cleared)
    ));
    Ok(Exit::Ok)
}

/// `user meta`'s Python.
pub fn meta_lines(body: &[u8], o: &mut Out) -> Result<Exit, Raise> {
    let v = py::load(body, 3)?;
    let (user, id) = (py::dget(&v, "user", 4)?, py::dget(&v, "id", 4)?);
    o.line(&format!("{} ({})", py::s(&user), py::s(&id)));
    let dumps = |x: &Value| json::to_string(x, &Options::default()).unwrap_or_default();
    o.line(&format!(
        "app_metadata  {}",
        dumps(&py::dget(&v, "appMetadata", 5)?)
    ));
    o.line(&format!(
        "user_metadata {}",
        dumps(&py::dget(&v, "userMetadata", 6)?)
    ));
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_read_as_the_shell_reads_them() {
        assert_eq!(parse_compat(&[]), Some(Ok(Ask::Page(COMPAT_PAGE))));
        assert_eq!(parse_compat(&["on", "a", "--db", "-h"]), None);
        let Some(Ok(Ask::Post { path, body, json })) =
            parse_compat(&["set", "", "acme", "anon", "on", "--json"])
        else {
            panic!("set")
        };
        assert_eq!(path, "/cli/app/compat/set");
        assert_eq!(body, r#"{"app": "acme", "key": "anon", "value": "on"}"#);
        assert!(json);
        let Some(Err(stop)) = parse_compat(&["on", "acme", "--db="]) else {
            panic!("no db")
        };
        assert_eq!(stop.exit, Exit::Error);
        assert!(stop.line.contains("name the database"), "{}", stop.line);
        let Some(Err(stop)) = parse_identity(&["issuer"]) else {
            panic!("no verb")
        };
        assert!(stop.line.contains("\\u2026"), "{}", stop.line);
        let Some(Ok(Ask::Read { path, .. })) = parse_identity(&["issuers", "acme", "x"]) else {
            panic!("issuers")
        };
        assert_eq!(path, "/cli/app/identity/issuers");
        let Some(Err(stop)) = parse_identity(&["unlink", "acme", "--key="]) else {
            panic!("--key=")
        };
        assert!(stop.line.contains("unknown flag --key="), "{}", stop.line);
    }

    #[test]
    fn meta_reads_as_the_shell_reads_it() {
        let Some(Ok(Ask::Meta { body, json })) = parse_meta(&[
            "meta",
            "acme",
            "zoe",
            "--app-metadata",
            r#"{"plan": 1E2, "a": 1, "a": 2}"#,
            "--user-metadata",
            "",
        ]) else {
            panic!("meta")
        };
        assert_eq!(
            body,
            r#"{"app": "acme", "user": "zoe", "appMetadata": {"plan": 100.0, "a": 2}}"#
        );
        assert!(!json);
        let Some(Err(stop)) = parse_meta(&["meta", "acme", "zoe", "--role", "x"]) else {
            panic!("--role")
        };
        assert_eq!(stop.exit, Exit::Usage);
        let Some(Err(stop)) = parse_meta(&["meta", "acme", "zoe", "--user-metadata", "{"]) else {
            panic!("bad JSON")
        };
        assert_eq!(stop.exit, Exit::Error);
        assert_eq!(parse_meta(&["meta", "acme", "-h"]), None);
    }

    #[test]
    fn a_compat_answer_prints_as_the_shell_does() {
        let mut o = Out::default();
        let r = print_lines(
            br#"{"compat":{"app":"acme","database":"acme_main","authenticator":"auth_x","anon":true,"sub":"id","unknownEmail":"refuse","schemas":["public","api"],"limits":{"maxRows":1000}},"users":{"inserted":1,"updated":0,"deleted":2},"issuers":[{"key":"k","issuer":"https://i","audience":"a","keys":{"fetched":true}}],"warnings":["w"],"note":"n"}"#,
            &mut o,
        );
        assert_eq!(r.unwrap(), Exit::Ok);
        assert_eq!(
            o.stdout,
            "acme \u{2192} acme_main  door login auth_x\nanon on \u{b7} server key on the public host off \u{b7} sub id \u{b7} unknown email refuse\nschemas public,api \u{b7} origins same origin only \u{b7} max rows 1000\nauth.users: 1 added, 0 changed, 2 removed\nissuer k  https://i  aud a  keys fetched\nwarning: w\nnote: n\n"
        );
    }
}

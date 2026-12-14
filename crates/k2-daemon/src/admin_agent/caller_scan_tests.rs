//! T-C4 / T-L5 (E6): the K5 Admin Agent caller never reaches an owner-only
//! branch. A static scan of the daemon's source finds every match arm (and
//! `if let`) on `Caller::AdminAgent` / `Answerer::AdminAgent` and fails if
//! one yields an owner or login caller. It runs in the normal suite, while
//! the feature is off too. Bite: map any arm to `Caller::Owner` and the
//! scan goes red, naming the file and line.

use std::path::{Path, PathBuf};

/// What an admin-agent arm may never produce (C-4.1).
const OWNER_OR_LOGIN: &[&str] = &[
    // Any path or alias to an owner or login variant.
    "::Owner",
    "::Login",
    "Caller::Owner",
    "Caller::Login",
    "Caller::OwnerToken",
    "Answerer::OwnerToken",
    "Answerer::Login",
    "Who::Owner",
    "Who::OwnerLogin",
    "Who::Login",
    "Who::Admin",
    "Who::Human",
    "SettingsActor::Owner",
    "SettingsActor::Admin",
    "Actor::Owner",
    "Actor::Login",
    "Actor::Person",
    "Viewer::OwnerToken",
    "Role::Owner",
    "Role::Admin",
    "OwnerWho::Admin",
    "DocCaller::Person",
    "DataWho::Owner",
    "DataWho::Login",
    "Approver::owner_token",
    "Approver::login",
    "Self::owner_token",
    "Self::login",
    "Grantor::Person",
];

/// Daemon source files, test files left out.
fn sources() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
            let p = e.expect("dir entry").path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let name = p.file_name().expect("name").to_string_lossy().to_string();
                if !(name.ends_with("_tests.rs") || name == "tests.rs" || name.starts_with("tests_")) {
                    out.push(p);
                }
            }
        }
    }
    let mut out = Vec::new();
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for root in [
        "k2-daemon/src",
        "k2-daemon-ctx/src",
        "k2-docs/src",
        "k2-sql/src",
        "k2-desktop/src",
    ] {
        walk(&crates.join(root), &mut out);
    }
    out.sort();
    out
}

/// The source up to its first `#[cfg(test)]` module (inline test modules
/// sit at the end of a file here).
fn without_tests(src: &str) -> &str {
    for (i, _) in src.match_indices("#[cfg(test)]") {
        let after = src[i + "#[cfg(test)]".len()..].trim_start();
        if after.starts_with("mod ") || after.starts_with("pub mod ") || after.starts_with("pub(crate) mod ") || after.starts_with("#[path") {
            return &src[..i];
        }
    }
    src
}

/// Where the bracket that encloses the start of `s` closes, if it does.
fn enclosing_close(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth == 0 => return Some(i),
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// A tuple pattern (`(Caller::AdminAgent(_), _) =>`): the arm's body, if
/// the bracket around `s` closes into `=>`.
fn tuple_arm(s: &str) -> Option<String> {
    let close = enclosing_close(s)?;
    let after = s[close + 1..].trim_start();
    after.strip_prefix("=>").map(body_at)
}

/// One arm (or `if let` body) on an admin-agent variant.
#[derive(Debug)]
pub(super) struct Arm {
    pub line: usize,
    pub body: String,
}

/// The body starting at `s` (after `=>` or the `if let` expression): a
/// balanced block, or the expression up to its `,` at depth 0.
fn body_at(s: &str) -> String {
    let t = s.trim_start();
    let b = t.as_bytes();
    let mut depth = 0i32;
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'{' | b'(' | b'[' => depth += 1,
            b'}' | b')' | b']' => {
                depth -= 1;
                if depth < 0 {
                    return t[..i].to_string();
                }
                if depth == 0 && i > 0 && b[0] == b'{' {
                    return t[..=i].to_string();
                }
            }
            b',' if depth == 0 => return t[..i].to_string(),
            _ => {}
        }
    }
    t.to_string()
}

/// Every arm on an `AdminAgent` variant in `src`, by any path or alias
/// (`Caller::AdminAgent`, `Answerer::AdminAgent`, `S::AdminAgent`).
pub(super) fn arms(src: &str) -> Vec<Arm> {
    let mut out = Vec::new();
    {
        let needle = "::AdminAgent";
        for (at, _) in src.match_indices(needle) {
            let rest = &src[at + needle.len()..];
            if rest.bytes().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_') {
                continue;
            }
            let b = rest.as_bytes();
            let mut depth = 0i32;
            let mut i = 0;
            let mut found = None;
            while i < b.len() {
                match b[i] {
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => {
                        depth -= 1;
                        if depth < 0 {
                            found = tuple_arm(&rest[i..]);
                            break;
                        }
                    }
                    b',' if depth == 0 => {
                        found = tuple_arm(&rest[i..]);
                        break;
                    }
                    b';' if depth == 0 => break,
                    b'=' if depth == 0 && b.get(i + 1) == Some(&b'>') => {
                        found = Some(body_at(&rest[i + 2..]));
                        break;
                    }
                    b'=' if depth == 0 && b.get(i + 1) != Some(&b'=') && (i == 0 || !matches!(b[i - 1], b'=' | b'!' | b'<' | b'>')) => {
                        // `if let <pattern> = <expr> { body }`: the block after the expression.
                        let tail = &rest[i + 1..];
                        if let Some(open) = tail.find('{') {
                            found = Some(body_at(&tail[open..]));
                        }
                        break;
                    }
                    _ => {}
                }
                i += 1;
            }
            if let Some(body) = found {
                out.push(Arm { line: src[..at].matches('\n').count() + 1, body });
            }
        }
    }
    out
}

/// The owner or login caller an arm yields, if any.
pub(super) fn yields_owner(arm: &Arm) -> Option<&'static str> {
    OWNER_OR_LOGIN.iter().copied().find(|t| arm.body.contains(t))
}

/// T-C4 / T-L5: no admin-agent arm in the daemon yields an owner or login
/// caller, and the scan really sees the arms (not a vacuous pass).
#[test]
fn no_admin_agent_arm_yields_an_owner_or_login_caller() {
    let mut seen = 0;
    let mut bad = Vec::new();
    for p in sources() {
        let src = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
        for arm in arms(without_tests(&src)) {
            seen += 1;
            if let Some(t) = yields_owner(&arm) {
                bad.push(format!("{}:{}: {t} in `{}`", p.display(), arm.line, arm.body.trim()));
            }
        }
    }
    assert!(bad.is_empty(), "an admin-agent arm yields an owner or login caller:\n{}", bad.join("\n"));
    assert!(seen >= 60, "the scan saw only {seen} admin-agent arms: it no longer reads the source it should");
}

/// The scanner itself: it flags an owner-yielding arm in every form and
/// passes the refusing ones.
#[test]
fn the_scanner_flags_each_form() {
    let bad = [
        "match c { Caller::AdminAgent(_) => Caller::Owner, _ => x }",
        "match c { Caller::Shell { .. } | Caller::AdminAgent(_) => { let y = 1; Who::Owner } }",
        "match a { Answerer::AdminAgent(a) => Answerer::OwnerToken }",
        "if let Caller::AdminAgent(a) = caller { return Caller::Login { username: a.stamp() }; }",
        "let s = match w { crate::permission::actions::Answerer::AdminAgent(_) => SettingsActor::Owner, };",
        "match (c, x) { (Caller::WrongCredential | Caller::AdminAgent(_), _) => Caller::Owner, }",
    ];
    for src in bad {
        let a = arms(src);
        assert_eq!(a.len(), 1, "{src}: {a:?}");
        assert!(yields_owner(&a[0]).is_some(), "{src}: {a:?}");
    }
    let good = [
        "match c { Caller::Owner | Caller::AdminAgent(_) | Caller::Invalid => Err(CliResponse::forbidden()), }",
        "match a { Answerer::AdminAgent(a) => crate::sidecar_routes::Caller::AdminAgent(a.clone()), }",
    ];
    for src in good {
        let a = arms(src);
        assert!(!a.is_empty(), "{src}");
        assert!(a.iter().all(|x| yields_owner(x).is_none()), "{src}: {a:?}");
    }
    assert!(arms("let c = Caller::AdminAgent(x);").is_empty(), "constructing one is not an arm");
    assert!(arms("f(Caller::AdminAgent(x), y);").is_empty(), "nor passing one");
    assert!(arms("matches!(c, Caller::AdminAgent(_))").is_empty(), "nor a matches! test");
    assert!(arms("use crate::admin_agent::AdminAgentCaller; fn f(a: AdminAgentCaller) {}").is_empty(), "nor the type");
    let aliased = arms("match c { S::Shell { .. } | S::AdminAgent(_) => S::Owner, }");
    assert!(aliased.len() == 1 && yields_owner(&aliased[0]).is_some(), "an alias is seen too: {aliased:?}");
}

/// C-4.2 / C-4.3: the owner predicates and the people's writers refuse an
/// admin agent outright, even if the guard were bypassed.
#[test]
fn the_owner_checks_and_the_peoples_writers_refuse_it() {
    use crate::permission::actions::{switches, Answerer};
    let me = super::AdminAgentCaller { workspace_id: "w-admin".into(), session_id: "s-1".into() };
    let caller = crate::sidecar_routes::Caller::AdminAgent(me.clone());
    assert!(!crate::sidecar_routes::caller_is_owner(&caller));
    let v = crate::vault::actor::from_caller(caller.clone(), Some("s-1".into())).expect_err("the vault refuses it");
    assert_eq!(v.code, k2_core::admin_agent::codes::PERSON_ONLY);
    let a = Answerer::AdminAgent(me.clone());
    assert!(!switches::owner_or_admin(&a));
    assert!(switches::route_floor(&a, "/cli/agent-access/set").is_err());
    assert_eq!(switches::as_caller(&a), caller, "a card runs as the admin agent, never a person");
    for floor in [
        k2_core::permission::catalog::Floor::GardenOwner,
        k2_core::permission::catalog::Floor::Admin,
        k2_core::permission::catalog::Floor::Owner,
    ] {
        assert!(!crate::permission::present::meets_floor(floor, &a), "{floor:?}");
    }
    assert_eq!(a.stamp(), "admin-agent:w-admin");
    let pa = super::person_only_applied();
    assert!(matches!(pa, crate::permission::actions::Applied::Refused { ref code, .. } if code == k2_core::admin_agent::codes::PERSON_ONLY));
    assert_eq!(caller.passport_project(), Some("w-admin"), "scoped to its own workspace, never unscoped");
}

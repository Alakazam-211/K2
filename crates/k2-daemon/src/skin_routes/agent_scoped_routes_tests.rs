//! The documented route lists of [`super::agent_scoped`] stay equal to the
//! routes it actually wraps (Kessel Steward, 0.47.1).
//!
//! Every production call of the guard with an agent workspace (its first
//! argument is not `None`: those are owner-approved applies) names one
//! route. Those routes, minus [`super::AGENT_SCOPED_PASS_ROUTES`] and
//! [`super::AGENT_SCOPED_ROLE_ROUTES`], are exactly
//! [`super::AGENT_SCOPED_ROUTES`]; and every listed route is wrapped.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// `(path under src/, text)` of every production source file: test files
/// (`*_tests.rs`, `tests/`) and inline `mod tests` bodies left out, and
/// `//` comment lines blanked.
fn production_sources(src: &Path) -> Vec<(String, String)> {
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
    let mut files = Vec::new();
    walk(src, &mut files);
    assert!(files.len() > 100, "found the daemon's source: {}", files.len());
    files
        .into_iter()
        .filter(|p| !p.file_name().expect("name").to_string_lossy().ends_with("_tests.rs"))
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
            let cut = text.lines().position(|l| l.trim_start() == "mod tests {").unwrap_or(usize::MAX);
            let kept: Vec<&str> = text
                .lines()
                .take(cut)
                .map(|l| if l.trim_start().starts_with("//") { "" } else { l })
                .collect();
            (p.strip_prefix(src).expect("under src").to_string_lossy().replace('\\', "/"), kept.join("\n"))
        })
        .collect()
}

/// The top-level arguments of the call whose `(` ends at `open` in `text`.
fn call_args(text: &str, open: usize) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut depth = 0usize;
    let mut chars = text[open..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                cur.push(c);
                while let Some(s) = chars.next() {
                    cur.push(s);
                    if s == '\\' {
                        cur.push(chars.next().expect("escape in a string"));
                    } else if s == '"' {
                        break;
                    }
                }
            }
            '(' | '[' | '{' => {
                depth += 1;
                cur.push(c);
            }
            ')' | ']' | '}' if depth == 0 => {
                // A trailing comma leaves nothing after it.
                if !cur.trim().is_empty() {
                    args.push(cur.trim().to_string());
                }
                return args;
            }
            ')' | ']' | '}' => {
                depth -= 1;
                cur.push(c);
            }
            ',' if depth == 0 => args.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    panic!("unclosed call at byte {open}");
}

/// The `&str` value of `const NAME` declared in `text`, if any.
fn const_value(text: &str, name: &str) -> Option<String> {
    let decl = format!("const {name}: &str = \"");
    let at = text.find(&decl)? + decl.len();
    let end = text[at..].find('"').expect("const string closes");
    Some(text[at..at + end].to_string())
}

/// The route a call's second argument names: a string literal, a const in
/// the same file, or `crate::<module>::<CONST>`. Anything else panics, so a
/// new call shape is looked at rather than skipped.
fn route_of(arg: &str, file: &str, sources: &[(String, String)]) -> String {
    if let Some(lit) = arg.strip_prefix('"').and_then(|a| a.strip_suffix('"')) {
        return lit.to_string();
    }
    fn in_file(sources: &[(String, String)], f: &str, name: &str) -> Option<String> {
        sources.iter().find(|(p, _)| p.as_str() == f).and_then(|(_, t)| const_value(t, name))
    }
    let segs: Vec<&str> = arg.split("::").collect();
    let found = match segs.as_slice() {
        [name] => in_file(sources, file, name),
        ["crate", module @ .., name] if !module.is_empty() => {
            let m = module.join("/");
            in_file(sources, &format!("{m}.rs"), name).or_else(|| in_file(sources, &format!("{m}/mod.rs"), name))
        }
        _ => None,
    };
    found.unwrap_or_else(|| panic!("{file}: can't read the route of agent_scoped's argument `{arg}`"))
}

/// Every route a production call of the guard wraps for an agent.
fn wrapped_routes() -> BTreeSet<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = production_sources(&src);
    let needle = concat!("agent_scoped", "(");
    let mut routes = BTreeSet::new();
    for (file, text) in &sources {
        for (i, _) in text.match_indices(needle) {
            let before = &text[..i];
            if before.chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            if before.trim_end().ends_with("fn") {
                continue;
            }
            let args = call_args(text, i + needle.len());
            assert_eq!(args.len(), 5, "{file}: agent_scoped takes 5 arguments: {args:?}");
            if args[0] == "None" {
                continue;
            }
            routes.insert(route_of(&args[1], file, &sources));
        }
    }
    routes
}

#[test]
fn agent_scoped_route_lists_equal_the_routes_it_wraps() {
    let wrapped = wrapped_routes();
    for known in ["/cli/skin/users/password", "/cli/skin-tokens", "/cli/skin/roles/room", "/cli/skin/roles/from-template"] {
        assert!(wrapped.contains(known), "the scan finds {known}: {wrapped:?}");
    }
    let set = |l: &[&str]| -> BTreeSet<String> {
        let s: BTreeSet<String> = l.iter().map(|r| r.to_string()).collect();
        assert_eq!(s.len(), l.len(), "no route listed twice: {l:?}");
        s
    };
    let users = set(super::AGENT_SCOPED_ROUTES);
    let pass = set(super::AGENT_SCOPED_PASS_ROUTES);
    let role = set(super::AGENT_SCOPED_ROLE_ROUTES);
    assert!(users.is_disjoint(&pass) && users.is_disjoint(&role) && pass.is_disjoint(&role), "each route on one list");

    let not_wrapped: Vec<_> = users.iter().chain(&pass).chain(&role).filter(|r| !wrapped.contains(*r)).collect();
    assert!(not_wrapped.is_empty(), "listed but never wrapped by agent_scoped: {not_wrapped:?}");
    let rest: BTreeSet<String> = wrapped.iter().filter(|r| !pass.contains(*r) && !role.contains(*r)).cloned().collect();
    assert_eq!(rest, users, "AGENT_SCOPED_ROUTES must equal the wrapped routes outside the pass and role lists");
}

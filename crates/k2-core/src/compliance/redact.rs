//! Framework-level redaction (pack §2.5). Collectors redact before the blob
//! is written; these are the shared pieces:
//!
//! - [`allow_fields`]: a JSON field allow-list, never a drop-list (R-4,
//!   R-10). Everything not named is dropped and listed (R-7).
//! - [`redact_path`] / [`home_to_tilde`]: a path under a workspace is stored
//!   relative to it, a path under the home folder as `~/…`, and an absolute
//!   path naming an OS user is never stored (R-4).
//! - [`longest_component_prefix`]: whole folder components, never a string
//!   prefix (`/srv/app` matches `/srv/app/x` but not `/srv/app2`; C-d).
//! - [`lint_sql`]: collectors select named columns; `SELECT *` fails (R-6).

use std::collections::BTreeSet;
use std::path::{Component, Path};

use serde_json::{Map, Value};

/// Keep only the allow-listed fields of `src`.
///
/// Paths are dot-separated (`upstream.hash`); `[]` steps into every element
/// of an array (`findings[].level`). Naming an object keeps all of it.
/// Returns the kept value and the sorted, de-duplicated paths that were
/// dropped. A scalar root with no `""` entry is dropped whole (`$`).
pub fn allow_fields(src: &Value, allowed: &[&str]) -> (Value, Vec<String>) {
    let mut dropped = BTreeSet::new();
    if allowed.contains(&"") {
        return (src.clone(), Vec::new());
    }
    let kept = keep(src, "", allowed, &mut dropped).unwrap_or_else(|| {
        dropped.insert("$".to_string());
        Value::Null
    });
    (kept, dropped.into_iter().collect())
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{prefix}.{key}")
    }
}

fn is_parent(path: &str, allowed: &[&str]) -> bool {
    allowed.iter().any(|a| {
        a.strip_prefix(path).is_some_and(|rest| rest.starts_with('.') || rest.starts_with("[]"))
    })
}

fn keep(v: &Value, path: &str, allowed: &[&str], dropped: &mut BTreeSet<String>) -> Option<Value> {
    match v {
        Value::Object(obj) => {
            let mut out = Map::new();
            for (k, child) in obj {
                let p = join(path, k);
                if allowed.contains(&p.as_str()) {
                    out.insert(k.clone(), child.clone());
                } else if is_parent(&p, allowed) {
                    match keep(child, &p, allowed, dropped) {
                        Some(c) => {
                            out.insert(k.clone(), c);
                        }
                        None => {
                            dropped.insert(p);
                        }
                    }
                } else {
                    dropped.insert(p);
                }
            }
            Some(Value::Object(out))
        }
        Value::Array(items) => {
            let p = format!("{path}[]");
            if allowed.contains(&p.as_str()) {
                return Some(v.clone());
            }
            if !is_parent(&p, allowed) {
                return None;
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match keep(item, &p, allowed, dropped) {
                    Some(c) => out.push(c),
                    None => {
                        dropped.insert(p.clone());
                    }
                }
            }
            Some(Value::Array(out))
        }
        // A scalar where an object or array was expected: not named, so dropped.
        _ => None,
    }
}

/// Whether `path` starts with `root` by whole components. `Path::starts_with`
/// already compares components; this names the rule.
pub fn under(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

/// The id whose root is the longest whole-component prefix of `path`.
pub fn longest_component_prefix<'a, T: Copy>(
    path: &Path,
    roots: impl IntoIterator<Item = (T, &'a Path)>,
) -> Option<T> {
    let mut best: Option<(usize, T)> = None;
    for (id, root) in roots {
        if root.as_os_str().is_empty() || !under(path, root) {
            continue;
        }
        let depth = root.components().count();
        if best.is_none_or(|(d, _)| depth > d) {
            best = Some((depth, id));
        }
    }
    best.map(|(_, id)| id)
}

/// `path` as stored in evidence when it isn't under a workspace: under
/// `home` it is `~/…`; under another user's home folder (`/Users/<x>` or
/// `/home/<x>`) the user name is replaced by `…`; anything else is kept.
pub fn home_to_tilde(path: &Path, home: &Path) -> String {
    if !home.as_os_str().is_empty() && under(path, home) {
        let rest = path.strip_prefix(home).unwrap_or(Path::new(""));
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", slash(rest))
        };
    }
    let comps: Vec<Component> = path.components().collect();
    if comps.len() >= 3 {
        if let (Component::RootDir, Component::Normal(top)) = (comps[0], comps[1]) {
            if top == "Users" || top == "home" {
                let rest: std::path::PathBuf = comps[3..].iter().collect();
                let top = top.to_string_lossy();
                return if rest.as_os_str().is_empty() {
                    format!("/{top}/…")
                } else {
                    format!("/{top}/…/{}", slash(&rest))
                };
            }
        }
    }
    if comps.len() >= 2 {
        if let (Component::RootDir, Component::Normal(top)) = (comps[0], comps[1]) {
            if top == "root" {
                let rest: std::path::PathBuf = comps[2..].iter().collect();
                return if rest.as_os_str().is_empty() { "/root".to_string() } else { format!("/root/{}", slash(&rest)) };
            }
        }
    }
    slash(path)
}

fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// A path for evidence (R-4): `(workspace id, stored path)`. Under a
/// workspace root (longest whole-component prefix) it is relative to that
/// root; otherwise [`home_to_tilde`] and no workspace.
pub fn redact_path<'a>(
    path: &Path,
    home: &Path,
    workspaces: impl IntoIterator<Item = (&'a str, &'a Path)>,
) -> (Option<String>, String) {
    let roots: Vec<(&str, &Path)> = workspaces.into_iter().collect();
    if let Some(id) = longest_component_prefix(path, roots.iter().copied()) {
        let root = roots.iter().find(|(i, _)| *i == id).map(|(_, r)| *r).unwrap_or(Path::new(""));
        let rel = path.strip_prefix(root).unwrap_or(path);
        let rel = if rel.as_os_str().is_empty() { ".".to_string() } else { slash(rel) };
        return (Some(id.to_string()), rel);
    }
    (None, home_to_tilde(path, home))
}

/// The `SELECT *` lint failed (R-6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SqlLintError {
    /// Byte offset of the `*` in the query.
    pub at: usize,
}

impl std::fmt::Display for SqlLintError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "select-star at byte {}: name the columns", self.at)
    }
}

/// R-6: refuse a query that selects `*` or `table.*`. A `*` is refused when
/// the token before it is `SELECT`, `DISTINCT`, `ALL`, `,` or `.`;
/// `count(*)` and `a * b` pass. String literals, quoted identifiers and
/// comments are skipped.
pub fn lint_sql(sql: &str) -> Result<(), SqlLintError> {
    let b = sql.as_bytes();
    let mut i = 0;
    // The last significant token: a word (lowercased) or a punctuation byte.
    let mut prev = String::new();
    while i < b.len() {
        let c = b[i];
        match c {
            b'\'' | b'"' | b'`' => {
                i += 1;
                while i < b.len() {
                    if b[i] == c {
                        if i + 1 < b.len() && b[i + 1] == c {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
                prev = "lit".to_string();
            }
            b'[' => {
                while i < b.len() && b[i] != b']' {
                    i += 1;
                }
                i += 1;
                prev = "lit".to_string();
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i += 2;
            }
            b'*' => {
                if matches!(prev.as_str(), "select" | "distinct" | "all" | "," | ".") {
                    return Err(SqlLintError { at: i });
                }
                prev = "*".to_string();
                i += 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let start = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                prev = sql[start..i].to_ascii_lowercase();
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                prev = (c as char).to_string();
                i += 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn allow_list_keeps_named_fields_and_lists_the_rest() {
        let src = json!({
            "keyHome": "keychain",
            "tamper": false,
            "secret": "CANARY",
            "upstream": {"hash": "h", "provider": "ovh", "token": "CANARY"},
            "findings": [
                {"level": "warn", "code": "env_file", "path": "/x/.env", "message": "API_KEY=CANARY"},
                {"level": "info", "code": "cli_credential_file", "path": "/y", "message": "m"}
            ]
        });
        let (kept, dropped) = allow_fields(
            &src,
            &["keyHome", "tamper", "upstream.hash", "upstream.provider", "findings[].level", "findings[].code", "findings[].path"],
        );
        assert_eq!(
            kept,
            json!({
                "keyHome": "keychain",
                "tamper": false,
                "upstream": {"hash": "h", "provider": "ovh"},
                "findings": [
                    {"level": "warn", "code": "env_file", "path": "/x/.env"},
                    {"level": "info", "code": "cli_credential_file", "path": "/y"}
                ]
            })
        );
        assert_eq!(dropped, vec!["findings[].message", "secret", "upstream.token"]);
        assert!(!kept.to_string().contains("CANARY"));
    }

    #[test]
    fn allow_list_drops_a_scalar_where_an_object_was_named() {
        let (kept, dropped) = allow_fields(&json!({"upstream": "CANARY"}), &["upstream.hash"]);
        assert_eq!(kept, json!({}));
        assert_eq!(dropped, vec!["upstream"]);
        let (kept, dropped) = allow_fields(&json!("CANARY"), &["a"]);
        assert_eq!(kept, Value::Null);
        assert_eq!(dropped, vec!["$"]);
    }

    #[test]
    fn longest_prefix_is_by_whole_components() {
        let roots = [("app", Path::new("/srv/app")), ("deep", Path::new("/srv/app/x")), ("app2", Path::new("/srv/app2"))];
        assert_eq!(longest_component_prefix(Path::new("/srv/app/x/.env"), roots), Some("deep"));
        assert_eq!(longest_component_prefix(Path::new("/srv/app/y/.env"), roots), Some("app"));
        assert_eq!(longest_component_prefix(Path::new("/srv/app2/.env"), roots), Some("app2"));
        assert_eq!(longest_component_prefix(Path::new("/srv/app22/.env"), roots), None);
        assert_eq!(longest_component_prefix(Path::new("/srv/ap"), roots), None);
    }

    /// T-RED-3 (framework part): home paths become `~/…`, another user's
    /// home loses the user name, the OS user name is nowhere.
    #[test]
    fn paths_never_keep_the_os_user_name() {
        let home = PathBuf::from("/Users/zorblax");
        let ws = [("ws_a", Path::new("/Users/zorblax/code/a"))];
        assert_eq!(redact_path(Path::new("/Users/zorblax/code/a/.env"), &home, ws), (Some("ws_a".into()), ".env".into()));
        assert_eq!(redact_path(Path::new("/Users/zorblax/code/a"), &home, ws), (Some("ws_a".into()), ".".into()));
        assert_eq!(redact_path(Path::new("/Users/zorblax/code/ab/.env"), &home, ws), (None, "~/code/ab/.env".into()));
        assert_eq!(redact_path(Path::new("/Users/zorblax/.aws/credentials"), &home, ws), (None, "~/.aws/credentials".into()));
        assert_eq!(home_to_tilde(Path::new("/home/qwimby/.netrc"), &home), "/home/…/.netrc");
        assert_eq!(home_to_tilde(Path::new("/Users/qwimby"), &home), "/Users/…");
        assert_eq!(home_to_tilde(Path::new("/srv/app/.env"), &home), "/srv/app/.env");
        assert_eq!(home_to_tilde(Path::new("/Users/zorblax"), &home), "~");
        for p in ["/Users/zorblax/x", "/home/zorblax/y", "/Users/zorblaxx/z"] {
            let (_, s) = redact_path(Path::new(p), &home, ws);
            assert!(!s.contains("zorblax"), "{p} -> {s}");
        }
    }

    /// T-RED-2: `SELECT *` fails the lint; named columns and `count(*)` pass.
    #[test]
    fn select_star_fails_the_lint() {
        let star = "*";
        for bad in [
            format!("SELECT {star} FROM permission_requests"),
            format!("select\n  {star} from t"),
            format!("SELECT id, {star} FROM t"),
            format!("SELECT t.{star} FROM t"),
            format!("SELECT DISTINCT {star} FROM t"),
            format!("SELECT a FROM (SELECT {star} FROM t)"),
        ] {
            assert!(lint_sql(&bad).is_err(), "{bad}");
        }
        for good in [
            "SELECT id, workspace_id, action, state FROM permission_requests WHERE state='approved'",
            "SELECT count(*) FROM t",
            "SELECT a * b AS c FROM t",
            "SELECT id FROM t WHERE note = 'select *'",
            "SELECT id FROM t -- select *\n",
            "fn LocalVault::verify_audit_chain()",
            "cmd fdesetup status",
        ] {
            assert_eq!(lint_sql(good), Ok(()), "{good}");
        }
    }
}

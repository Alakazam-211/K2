//! Publish hygiene: the crate's files (code, README, vectors, fuzz targets,
//! scripts) must not name internal products or paths. The patterns are
//! assembled at run time so this file doesn't match itself. Private names
//! (people, machines) are never written here, not even assembled: they come
//! from the private list outside the tree, read by the repository's
//! private-names gate (`no_private_names` below).
//!
//! This is the repository's own check; it stays out of the package (see
//! `include` in Cargo.toml).

use std::path::{Path, PathBuf};

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("read dir") {
        let e = e.expect("entry");
        let p = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            "target" | "corpus" | "artifacts" | "coverage"
        ) || name.starts_with('.')
        {
            continue;
        }
        if p.is_dir() {
            files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The product names, which a neutral protocol crate never uses.
fn products() -> [String; 2] {
    [["K", "2"].concat(), ["K", "5"].concat()]
}

fn banned() -> Vec<String> {
    let mut out = Vec::new();
    for k in products() {
        let l = k.to_lowercase();
        out.extend([
            format!("{k}_"),
            format!("{l}_"),
            format!("{l}-"),
            format!("{l}::"),
            format!("{l}.dev"),
            format!(".{l}/"),
            format!("{l}n"),
        ]);
    }
    out.extend([
        repository_owner(),
        format!(".{}/", "claude"),
        format!("work{}", "tree"),
    ]);
    out
}

/// The repository's URL, from the manifest's `repository` field. Links into
/// it (the homepage, the issue form, the security policy) may name the
/// organisation and the product; nothing else.
fn repository_url() -> String {
    env!("CARGO_PKG_REPOSITORY")
        .trim_end_matches('/')
        .to_string()
}

/// The organisation in the repository's URL: outside a link it is a hit.
fn repository_owner() -> String {
    let url = repository_url();
    let mut parts = url.rsplit('/');
    let _repo = parts.next().expect("repository URL has a repository name");
    let owner = parts.next().expect("repository URL has an owner");
    assert!(
        !owner.is_empty() && !owner.contains(':'),
        "repository URL {url:?} has no owner"
    );
    owner.to_string()
}

/// `pattern` at the start of a word (when it starts with a letter or
/// digit), so it is not found on the tail of a longer name.
fn has_pattern(line: &str, pattern: &str) -> bool {
    let word_start = pattern.starts_with(|c: char| c.is_ascii_alphanumeric());
    line.match_indices(pattern).any(|(at, _)| {
        !word_start
            || !line[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The line with every link into the repository taken out.
fn without_repository_links(line: &str) -> String {
    let url = repository_url();
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(&url) {
        out.push_str(&rest[..at]);
        let tail = &rest[at + url.len()..];
        // The URL itself, or a path under it; never a longer name.
        let end = match tail.chars().next() {
            None => 0,
            Some('/') => tail
                .find(|c: char| c.is_whitespace() || matches!(c, ')' | '>' | '"' | '\''))
                .unwrap_or(tail.len()),
            Some(c) if c.is_whitespace() || matches!(c, ')' | '>' | '"' | '\'') => 0,
            Some(_) => {
                out.push_str(&url);
                rest = tail;
                continue;
            }
        };
        out.push_str("<repository>");
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

fn line_hits(line: &str, banned: &[String]) -> Vec<String> {
    let line = without_repository_links(line);
    let mut hits: Vec<String> = banned
        .iter()
        .filter(|b| has_pattern(&line, b))
        .map(|b| format!("{b:?}"))
        .collect();
    for k in products() {
        if line
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == k)
        {
            hits.push(format!("the word {k:?}"));
        }
    }
    hits
}

#[test]
fn no_internal_names() {
    let banned = banned();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    files(root, &mut all);
    assert!(all.len() > 15, "found only {} files", all.len());
    let mut hits = Vec::new();
    for f in &all {
        let text = std::fs::read_to_string(f)
            .unwrap_or_else(|e| panic!("{}: not UTF-8 text: {e}", f.display()));
        for (i, line) in text.lines().enumerate() {
            for hit in line_hits(line, &banned) {
                hits.push(format!("{}:{}: {hit}", f.display(), i + 1));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "internal names found:\n{}",
        hits.join("\n")
    );
}

#[test]
fn only_links_into_the_repository_are_exempt() {
    let banned = banned();
    let url = repository_url();
    assert!(line_hits(&format!("see <{url}/security>."), &banned).is_empty());
    assert!(line_hits(&format!("homepage = \"{url}/tree/main/crates/x\""), &banned).is_empty());
    assert!(line_hits(&format!("[issues]({url}/issues/new?labels=x)"), &banned).is_empty());
    // The same names outside a link, or a longer repository name, are caught.
    let k = &products()[0];
    assert!(!line_hits(&format!("see {url} and {k}"), &banned).is_empty());
    assert!(!line_hits(&format!("{url}x/issues"), &banned).is_empty());
    assert!(!line_hits(&repository_owner(), &banned).is_empty());
    // A pattern on the tail of a longer word is not a hit.
    let lower = k.to_lowercase();
    assert!(line_hits(&format!("blo{lower}-x"), &banned).is_empty());
    assert!(!line_hits(&format!("use {lower}-x"), &banned).is_empty());
}

/// Private names (people, machines, boxes) come from the private list kept
/// outside the tree; the repository's private-names gate reads it (plain or
/// salted) and never prints a name. Run here on this crate's folder. Outside
/// the repository (a standalone copy has no scripts/) or without the list
/// (public CI), it says so on stderr and checks nothing.
#[test]
fn no_private_names() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gate = root.join("../../scripts/private-names-gate.py");
    if !gate.is_file() {
        eprintln!(
            "SKIPPED no_private_names: {} is not here (not in the repository); the repository's gate checks this crate",
            gate.display()
        );
        return;
    }
    let out = std::process::Command::new("python3")
        .arg(&gate)
        .arg(root)
        .output()
        .unwrap_or_else(|e| panic!("python3 {}: {e}", gate.display()));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success(),
        "private-names gate on {}:\n{text}",
        root.display()
    );
    if text.contains("not present; skipped") {
        eprintln!(
            "SKIPPED no_private_names: no private name list on this machine ({})",
            text.trim()
        );
    }
}

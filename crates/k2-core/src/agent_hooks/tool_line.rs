//! The one-line tool description a hook envelope may carry
//! (prd-daemon-activity-and-thread-working-v1 TW8, DA5).
//!
//! Built in the daemon from `tool_name` + `tool_input` at parse time, then
//! the raw input is dropped. The line is redacted BEFORE it is cut, has
//! control characters stripped, and is at most [`MAX_LINE_CHARS`] long.
//! Paths show basenames only. Tool output is never read.
//!
//! The line only ever reaches Member-floor Thread subscribers (S6). It is
//! not stored, logged, or put on the session-events bus.

use serde_json::Value;

/// Hard cap on the finished line, in characters.
pub const MAX_LINE_CHARS: usize = 80;

/// Literal marker that replaces a redacted value.
const REDACTED: &str = "***";

/// Other services' token prefixes that mark a secret; K2's own are
/// [`crate::token_prefixes::ALL`] (see [`secret_prefixes`]). Matched at a
/// word start only, so `task-list` never trips `sk-`.
const VENDOR_SECRET_PREFIXES: &[&str] = &[
    "sk-",
    "ghp_",
    "gho_",
    "github_pat_",
    "xoxa-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    // 0.46.5 (review F4): Stripe secret / restricted keys (`sk_live_`,
    // `rk_test_`), JWTs, Google API keys, GitLab tokens, Slack session.
    "sk_",
    "rk_",
    "eyJ",
    "AIza",
    "glpat-",
    "xoxs-",
    "xoxr-",
];

/// Every prefix that marks a secret: each K2 token prefix, then the
/// vendors'.
fn secret_prefixes() -> impl Iterator<Item = &'static str> {
    crate::token_prefixes::ALL.iter().chain(VENDOR_SECRET_PREFIXES).copied()
}

/// Words that make a `key=value` / `key: value` / `--key value` a secret
/// (matched inside the lowercased key, 0.46.5): `api_key=`, `--auth-token`,
/// `"password":`.
const SECRET_KEY_WORDS: &[&str] = &["key", "token", "secret", "password", "passwd", "pwd", "auth", "credential"];

/// A run of `[A-Za-z0-9_-]` this long with upper, lower and digits is
/// treated as a secret (0.46.5, review F4: the generic high-entropy rule).
const ENTROPY_MIN_CHARS: usize = 20;

/// A lowercase-hex run this long (with digits) is treated as a secret.
const HEX_MIN_CHARS: usize = 32;

/// Flags whose following argument (or `=value`) is a secret. `-u` /
/// `--user` carry curl's `user:password` (URL userinfo by another name).
const SECRET_FLAGS: &[&str] = &["--password", "--token", "--secret", "-p", "-u", "--user"];

/// Hard cap on a [`short_label`], in characters.
pub const MAX_LABEL_CHARS: usize = 48;

/// A short name for a background child (a subagent's type such as
/// `Explore`, a task type such as `monitor` or `dream`): control
/// characters stripped, whitespace folded, secrets redacted, at most
/// [`MAX_LABEL_CHARS`]. `None` when nothing is left.
pub fn short_label(s: &str) -> Option<String> {
    let c = clean(&redact(s));
    if c.is_empty() {
        return None;
    }
    if c.chars().count() > MAX_LABEL_CHARS {
        let keep: String = c.chars().take(MAX_LABEL_CHARS - 1).collect();
        return Some(format!("{keep}…"));
    }
    Some(c)
}

/// Describe one tool call as a short, redacted line.
pub fn describe(tool_name: &str, input: &Value) -> String {
    let field = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    let line = match tool_name {
        "Bash" => {
            let first = field("command").lines().next().unwrap_or("");
            wrap("Running `", &redact(first), "`")
        }
        "Read" => wrap("Reading `", &basename(field("file_path")), "`"),
        "Edit" | "MultiEdit" | "Write" => wrap("Editing `", &basename(field("file_path")), "`"),
        "Grep" | "Glob" => wrap("Searching `", &redact(field("pattern")), "`"),
        "WebFetch" => wrap("Fetching ", &url_host(field("url")), ""),
        "WebSearch" => "Searching the web".to_string(),
        "Task" | "Agent" => "Starting a subagent".to_string(),
        "TodoWrite" => "Updating the task list".to_string(),
        other => match other.strip_prefix("mcp__").and_then(|r| r.split_once("__")) {
            Some((server, tool)) => {
                wrap("Using ", &format!("{} / {}", clean(server), clean(tool)), "")
            }
            None => wrap("Using ", &clean(other), ""),
        },
    };
    clean(&line)
}

/// `prefix + inner + suffix`, with `inner` cut so the whole line fits
/// [`MAX_LINE_CHARS`] (an ellipsis marks the cut; the wrapper survives).
fn wrap(prefix: &str, inner: &str, suffix: &str) -> String {
    let inner = clean(inner);
    let budget = MAX_LINE_CHARS
        .saturating_sub(prefix.chars().count())
        .saturating_sub(suffix.chars().count());
    let inner = if inner.chars().count() > budget {
        let keep: String = inner.chars().take(budget.saturating_sub(1)).collect();
        format!("{keep}…")
    } else {
        inner
    };
    let out = format!("{prefix}{inner}{suffix}");
    // Belt: never past the cap, whatever the wrapper length.
    out.chars().take(MAX_LINE_CHARS).collect()
}

/// Strip control characters and fold every whitespace run to one space.
fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !last_space && !out.is_empty() {
                out.push(' ');
            }
            last_space = true;
        } else if c.is_control() {
            continue;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out.trim_end().to_string()
}

/// The last path segment (either separator). Empty input stays empty.
fn basename(p: &str) -> String {
    let trimmed = p.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_string()
}

/// The host of a URL, with any userinfo and port dropped.
fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host);
    host.to_string()
}

/// Redact secrets from free text (a shell command, a search pattern).
///
/// Works token by token on whitespace boundaries, so spacing folds to
/// single spaces (the line is a display string, never re-executed).
pub fn redact(text: &str) -> String {
    if let Some(at) = text.find("-----BEGIN") {
        // A PEM block: drop it and everything after it.
        let head = redact(&text[..at]);
        return if head.is_empty() {
            REDACTED.to_string()
        } else {
            format!("{head} {REDACTED}")
        };
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        // `Bearer <x>`: keep the word, drop the credential.
        if tok.trim_start_matches(['"', '\'']).eq_ignore_ascii_case("bearer") && i + 1 < tokens.len() {
            out.push(format!("{tok} {REDACTED}"));
            i += 2;
            continue;
        }
        // `-H "X-Api-Key: v"` / `--header 'Name:v'`: the value is a secret
        // (0.46.5); `Bearer` keeps its word.
        if (tok == "-H" || tok == "--header") && i + 1 < tokens.len() {
            let name = tokens[i + 1];
            if let Some((k, v)) = name.split_once(':') {
                out.push(tok.to_string());
                if !v.trim_matches(['"', '\'']).is_empty() {
                    out.push(format!("{k}:{REDACTED}{}", closing_quote(name)));
                    i += 2;
                    continue;
                }
                out.push(name.to_string());
                match tokens.get(i + 2) {
                    Some(v) if v.trim_start_matches(['"', '\'']).eq_ignore_ascii_case("bearer") && i + 3 < tokens.len() => {
                        out.push(format!("{v} {REDACTED}"));
                        i += 4;
                    }
                    Some(v) => {
                        out.push(format!("{REDACTED}{}", closing_quote(v)));
                        i += 3;
                    }
                    None => i += 2,
                }
                continue;
            }
        }
        // `-pS3cret` (mysql's attached password, 0.46.5); `find`'s
        // `-print` / `-perm` / `-path` / `-prune` are words, not secrets.
        if tok.len() > 2
            && tok.starts_with("-p")
            && !tok.starts_with("--")
            && !matches!(tok, "-print" | "-print0" | "-printf" | "-perm" | "-path" | "-prune")
        {
            out.push(format!("-p{REDACTED}"));
            i += 1;
            continue;
        }
        // `--password x`, `--token=x`, `-p x`, and any `--*key*` /
        // `--*token*` / `--*secret*` flag (0.46.5).
        let generic_flag = tok.starts_with("--") && !tok.contains('=') && secretish_key(tok);
        if let Some(flag) = SECRET_FLAGS.iter().copied().find(|f| tok == *f).or(generic_flag.then_some(tok)) {
            match tokens.get(i + 1) {
                Some(next) if !next.starts_with('-') => {
                    out.push(format!("{flag} {REDACTED}"));
                    i += 2;
                }
                _ => {
                    out.push(tok.to_string());
                    i += 1;
                }
            }
            continue;
        }
        if let Some(flag) = SECRET_FLAGS
            .iter()
            .filter(|f| f.starts_with("--"))
            .find(|f| tok.starts_with(&format!("{f}=")))
        {
            out.push(format!("{flag}={REDACTED}"));
            i += 1;
            continue;
        }
        // `--api-key=x` and other secret-ish `--flag=value` (0.46.5).
        if let Some((flag, v)) = tok.split_once('=') {
            if flag.starts_with("--") && !v.is_empty() && secretish_key(flag) {
                out.push(format!("{flag}={REDACTED}"));
                i += 1;
                continue;
            }
        }
        out.push(redact_token(tok));
        i += 1;
    }
    out.join(" ")
}

/// Redact one whitespace-free token: env assignments, URL userinfo and
/// query strings, secret prefixes, and absolute home paths.
fn redact_token(tok: &str) -> String {
    // `NAME=value` env assignment (never a `--flag=value`).
    if let Some((name, _)) = tok.split_once('=') {
        if is_env_name(name) {
            return format!("{name}={REDACTED}");
        }
    }
    // `'token=abc'`, `{"api_key":"abc"}`, `password:abc` (0.46.5): a key
    // naming a secret, then a value. A URL is left to the rules below.
    if !tok.contains("://") {
        for sep in ['=', ':'] {
            if let Some((k, v)) = tok.split_once(sep) {
                if secretish_key(k) && !v.trim_matches(['"', '\'', ',', '}', '{']).is_empty() {
                    return format!("{k}{sep}{REDACTED}{}", closing_quote(tok));
                }
            }
        }
    }
    let mut t = tok.to_string();
    // URLs: userinfo and query string.
    if let Some(scheme_end) = t.find("://") {
        let (head, rest) = t.split_at(scheme_end + 3);
        let mut rest = rest.to_string();
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(at) = rest[..authority_end].rfind('@') {
            rest = format!("{REDACTED}@{}", &rest[at + 1..]);
        }
        if let Some(q) = rest.find('?') {
            rest = format!("{}?{REDACTED}", &rest[..q]);
        }
        t = format!("{head}{rest}");
    }
    t = redact_prefixed_secrets(&t);
    redact_high_entropy(&home_to_tilde(&t))
}

/// `"` or `'` when `s` ends with one (kept after a redacted value).
fn closing_quote(s: &str) -> &'static str {
    if s.ends_with('"') {
        "\""
    } else if s.ends_with('\'') {
        "'"
    } else {
        ""
    }
}

/// The key (lowercased, quotes, dashes and braces trimmed) names a secret.
fn secretish_key(k: &str) -> bool {
    let k = k.trim_matches(|c: char| matches!(c, '"' | '\'' | '-' | '{' | '}' | ' ')).to_ascii_lowercase();
    !k.is_empty() && SECRET_KEY_WORDS.iter().any(|w| k.contains(w))
}

/// Replace each run of `[A-Za-z0-9_-]` that looks like a credential: at
/// least [`ENTROPY_MIN_CHARS`] long with upper, lower and digits, or a
/// lowercase-hex run of [`HEX_MIN_CHARS`] or more with digits.
fn redact_high_entropy(t: &str) -> String {
    let is_run = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let mut out = String::with_capacity(t.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut String| {
        if looks_random(run) {
            out.push_str(REDACTED);
        } else {
            out.push_str(run);
        }
        run.clear();
    };
    for c in t.chars() {
        if is_run(c) {
            run.push(c);
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A credential-looking run. Word structure means a name, not a key: a
/// run with `_` or `-` in it (`thread_activity_integration`) is never
/// "random", and `.` / `/` already split runs (paths, file names). Letters
/// only (`PermissionCardsOffIsTodayByteForByte`) is never random either:
/// the mixed rule needs a digit AND both cases. A lowercase-hex run of
/// [`HEX_MIN_CHARS`]+ with digits stays a secret, full git SHAs included
/// (classic GitHub tokens were 40 hex).
fn looks_random(run: &str) -> bool {
    if run.contains(['_', '-']) {
        return false;
    }
    let n = run.chars().count();
    let upper = run.chars().any(|c| c.is_ascii_uppercase());
    let lower = run.chars().any(|c| c.is_ascii_lowercase());
    let digits = run.chars().filter(char::is_ascii_digit).count();
    if n >= ENTROPY_MIN_CHARS && upper && lower && digits > 0 {
        return true;
    }
    n >= HEX_MIN_CHARS && digits > 0 && run.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Replace every secret-prefixed run (prefix at a word start, up to the
/// next quote, comma or separator) with the marker.
fn redact_prefixed_secrets(t: &str) -> String {
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    'scan: while !rest.is_empty() {
        for (idx, _) in rest.char_indices() {
            let at_word_start = idx == 0
                || !rest[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !at_word_start {
                continue;
            }
            if let Some(p) = secret_prefixes().find(|p| rest[idx..].starts_with(p)) {
                let after = &rest[idx + p.len()..];
                let run = after
                    .find(|c: char| matches!(c, '"' | '\'' | ',' | ';' | '&' | '|' | ')' | '('))
                    .unwrap_or(after.len());
                if run == 0 {
                    continue;
                }
                out.push_str(&rest[..idx]);
                out.push_str(REDACTED);
                rest = &after[run..];
                continue 'scan;
            }
        }
        out.push_str(rest);
        break;
    }
    out
}

/// `/Users/<u>` and `/home/<u>` (and `C:\Users\<u>`) → `~`.
fn home_to_tilde(t: &str) -> String {
    let mut out = t.to_string();
    for root in ["/Users/", "/home/", "C:\\Users\\", "c:\\users\\"] {
        while let Some(start) = out.find(root) {
            let after = &out[start + root.len()..];
            let user_len = after.find(['/', '\\', '"', '\'']).unwrap_or(after.len());
            if user_len == 0 {
                break;
            }
            out = format!("{}~{}", &out[..start], &after[user_len..]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bash(cmd: &str) -> String {
        describe("Bash", &json!({ "command": cmd }))
    }

    /// T-S1e — the TW8 redaction table. Each row: input → exact line.
    #[test]
    fn redaction_table() {
        let rows: Vec<(String, &str)> = vec![
            (bash("cargo test --workspace"), "Running `cargo test --workspace`"),
            (bash("GITHUB_TOKEN=ghp_x cargo test"), "Running `GITHUB_TOKEN=*** cargo test`"),
            (bash("curl -u a:b https://h/x?k=v"), "Running `curl -u *** https://h/x?***`"),
            (bash("curl https://user:pw@example.com/path?q=1"), "Running `curl https://***@example.com/path?***`"),
            (bash("psql --password hunter2"), "Running `psql --password ***`"),
            (bash("psql --password=hunter2 -h db"), "Running `psql --password=*** -h db`"),
            (bash("mysql -u root -p s3cret"), "Running `mysql -u *** -p ***`"),
            (bash("tool --token abc123 run"), "Running `tool --token *** run`"),
            (bash("tool --secret=xyz"), "Running `tool --secret=***`"),
            (bash("tool --token --verbose"), "Running `tool --token --verbose`"),
            (bash("cat /Users/r/.env"), "Running `cat ~/.env`"),
            (bash("ls /home/someone/project/src"), "Running `ls ~/project/src`"),
            (bash("echo sk-abcdef123456"), "Running `echo ***`"),
            (bash("echo task-list"), "Running `echo task-list`"),
            (bash("echo \"k2skn_deadbeef\""), "Running `echo \"***\"`"),
            (bash("curl -H 'Authorization: Bearer abc.def' https://example.com"), "Running `curl -H 'Authorization: Bearer *** https://example.com`"),
            (bash("export AWS_KEY=AKIAABCDEFGHIJKL"), "Running `export AWS_KEY=***`"),
            (bash("echo AKIAABCDEFGHIJKL"), "Running `echo ***`"),
            (bash("git push https://ghp_abc@github.com/o/r"), "Running `git push https://***@github.com/o/r`"),
            (bash("echo github_pat_11AAA"), "Running `echo ***`"),
            (bash("slack xoxb-1-2-3"), "Running `slack ***`"),
            (bash("echo -----BEGIN PRIVATE KEY----- abc"), "Running `echo ***`"),
            (bash("npm run build\nnpm test"), "Running `npm run build`"),
            (bash("printf 'a\tb'"), "Running `printf 'a b'`"),
            (describe("Read", &json!({"file_path": "/Users/r/ai/sew/src/main.rs"})), "Reading `main.rs`"),
            (describe("Edit", &json!({"file_path": "/home/u/x/lib.rs"})), "Editing `lib.rs`"),
            (describe("Grep", &json!({"pattern": "TODO k2sk_live"})), "Searching `TODO ***`"),
            (describe("WebFetch", &json!({"url": "https://a:b@docs.example.com:8443/x?y=z"})), "Fetching docs.example.com"),
            (describe("mcp__github__create_issue", &json!({})), "Using github / create_issue"),
            (describe("TodoWrite", &json!({"todos": ["secret plan"]})), "Updating the task list"),
            (describe("Task", &json!({"prompt": "do the private thing"})), "Starting a subagent"),
            (describe("WebSearch", &json!({"query": "private"})), "Searching the web"),
            (describe("SomeNewTool", &json!({"x": 1})), "Using SomeNewTool"),
        ];
        for (got, want) in &rows {
            assert_eq!(got, want);
        }
        assert!(rows.len() >= 30, "TW8 table has {} rows", rows.len());
    }

    /// 0.46.5 (review F4): the forms the deny list used to miss.
    #[test]
    fn redaction_table_0465() {
        let rows: Vec<(String, &str)> = vec![
            (bash("stripe login --api-key sk_live_51Habc"), "Running `stripe login --api-key ***`"),
            (bash("echo sk_live_51Habc"), "Running `echo ***`"),
            (bash("echo rk_test_abc"), "Running `echo ***`"),
            (bash("curl -H 'Authorization: Bearer eyJhbGciOi.eyJzdWIi.sig' x"), "Running `curl -H 'Authorization: Bearer *** x`"),
            (bash("echo eyJhbGciOiJIUzI1NiJ9.e30.abc"), "Running `echo ***`"),
            (bash("gcloud --key AIzaSyA1b2c3"), "Running `gcloud --key ***`"),
            (bash("echo AIzaSyA1b2c3"), "Running `echo ***`"),
            (bash("glab auth glpat-abc123"), "Running `glab auth ***`"),
            (bash("slack xoxs-1-2"), "Running `slack ***`"),
            (bash("mysql -u root -pS3cret db"), "Running `mysql -u *** -p*** db`"),
            (bash("curl -H \"X-Api-Key: abc123\" https://h/x"), "Running `curl -H \"X-Api-Key: ***\" https://h/x`"),
            (bash("curl -H 'X-Api-Key:abc123' https://h/x"), "Running `curl -H 'X-Api-Key:***' https://h/x`"),
            (bash("curl --header 'X-Token: abc' https://h"), "Running `curl --header 'X-Token: ***' https://h`"),
            (bash("tool --api-key=xyz run"), "Running `tool --api-key=*** run`"),
            (bash("tool --auth-token xyz run"), "Running `tool --auth-token *** run`"),
            (bash("curl -d 'token=abc' https://h"), "Running `curl -d 'token=***' https://h`"),
            (bash("echo {\"api_key\":\"abc\"}"), "Running `echo {\"api_key\":***`"),
            (bash("echo password:hunter2"), "Running `echo password:***`"),
            (bash("deploy --with Zq3xW9pLm2Rt8vKs1Yb4"), "Running `deploy --with ***`"),
            (bash("echo 0123456789abcdef0123456789abcdef"), "Running `echo ***`"),
            // Not secrets: kept.
            // (A bare `-p x` was already redacted before 0.46.5, `cargo
            // -p` included; that rule is unchanged.)
            (bash("cargo test --lib thread_activity"), "Running `cargo test --lib thread_activity`"),
            (bash("cat prd-daemon-activity-and-thread-working-v1.md"), "Running `cat prd-daemon-activity-and-thread-working-v1.md`"),
            (bash("find . -name x -print"), "Running `find . -name x -print`"),
            (bash("git log --oneline -5"), "Running `git log --oneline -5`"),
            (bash("echo keyboard monkey"), "Running `echo keyboard monkey`"),
            // Real-looking names are not secrets (0.46.5 review): type and
            // test names, snake_case, paths, a short SHA.
            (bash("rg ZenConversationWidget src"), "Running `rg ZenConversationWidget src`"),
            (bash("cargo test --test thread_activity_integration"), "Running `cargo test --test thread_activity_integration`"),
            (bash("cargo test PermissionCardsOffIsTodayByteForByte"), "Running `cargo test PermissionCardsOffIsTodayByteForByte`"),
            (
                bash("cat src/renderer/components/Zen/widgets/ZenGardenOne.test.tsx"),
                "Running `cat src/renderer/components/Zen/widgets/ZenGardenOne.test.tsx`",
            ),
            (bash("git show 4ee5c5e"), "Running `git show 4ee5c5e`"),
            (bash("rg Base64_Encoder_2024_Version_Number"), "Running `rg Base64_Encoder_2024_Version_Number`"),
            (bash("cat k2-daemon-v0-46-5-Release2026Notes.md"), "Running `cat k2-daemon-v0-46-5-Release2026Notes.md`"),
            // A full SHA stays redacted (classic GitHub tokens were 40 hex).
            (bash("git show 4ee5c5e61d0a8b2f7c3e9a1b5d6f8e0c2a4b6d8f"), "Running `git show ***`"),
        ];
        for (got, want) in &rows {
            assert_eq!(got, want);
        }
    }

    /// 0.46.5 (review F4 (d)): one corpus of secret forms, through both
    /// `describe` (owner lines) and `short_label` (child labels): none of
    /// the secret survives.
    #[test]
    fn secret_corpus_never_survives_a_line_or_a_label() {
        let corpus = [
            "k2skn_deadbeefcafe",
            "k2sk_deadbeefcafe",
            "k2rs_deadbeefcafe",
            "sk-proj-abcdef123456",
            "sk_live_51HabcDEF",
            "sk_test_51HabcDEF",
            "rk_live_51HabcDEF",
            "ghp_abcdefghij123",
            "gho_abcdefghij123",
            "github_pat_11AAAAbbbb",
            "xoxa-1-abcdef",
            "xoxb-1-abcdef",
            "xoxp-1-abcdef",
            "xoxs-1-abcdef",
            "xoxr-1-abcdef",
            "AKIAABCDEFGHIJKLMNOP",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.sigsig",
            "AIzaSyA1b2c3d4e5f6",
            "glpat-abcdef123456",
            "Zq3xW9pLm2Rt8vKs1Yb4",
            "0123456789abcdef0123456789abcdef",
        ];
        let wrapped = [
            "echo {s}",
            "curl -H 'Authorization: Bearer {s}' https://h",
            "curl -H \"X-Api-Key: {s}\" https://h",
            "tool --token {s}",
            "tool --api-key={s}",
            "API_KEY={s} run",
            "curl https://u:{s}@h/x",
            "curl https://h/x?key={s}",
            "mysql -p{s}",
            "echo '{{\"token\":\"{s}\"}}'",
        ];
        let mut checked = 0;
        for secret in corpus {
            for w in wrapped {
                let cmd = w.replace("{s}", secret);
                let line = bash(&cmd);
                assert!(!line.contains(secret), "{cmd:?} leaked into {line:?}");
                let label = short_label(&cmd).unwrap_or_default();
                assert!(!label.contains(secret), "{cmd:?} leaked into the label {label:?}");
                checked += 1;
            }
            let label = short_label(secret).unwrap_or_default();
            assert!(!label.contains(secret), "{secret:?} leaked into the label {label:?}");
        }
        assert!(checked >= 200, "the corpus ran: {checked}");
    }

    #[test]
    fn long_command_is_cut_to_the_cap_with_the_wrapper_kept() {
        let cmd = format!("echo {}", "x".repeat(200));
        let line = bash(&cmd);
        assert_eq!(line.chars().count(), MAX_LINE_CHARS, "{line}");
        assert!(line.starts_with("Running `echo xxx"), "{line}");
        assert!(line.ends_with("…`"), "{line}");
    }

    #[test]
    fn control_characters_never_survive() {
        let line = bash("echo \u{1b}[31mred\u{7}");
        assert!(!line.chars().any(char::is_control), "{line:?}");
    }

    #[test]
    fn redaction_runs_before_the_cut() {
        // A secret that straddles the cut point must not leak its head.
        let cmd = format!("{} GH=ghp_{}", "a".repeat(60), "b".repeat(40));
        let line = bash(&cmd);
        assert!(!line.contains("ghp_"), "{line}");
    }

    /// Every K2 token prefix in the registry is redacted, in a command line,
    /// in free text and in a child's label.
    #[test]
    fn every_k2_token_prefix_is_redacted() {
        for p in crate::token_prefixes::ALL {
            let s = crate::token_prefixes::sample(p);
            for (what, out) in [
                ("redact", redact(&format!("curl -d {s} https://x"))),
                ("line", bash(&format!("echo {s}"))),
                ("label", short_label(&format!("job {s}")).expect("a label")),
            ] {
                assert!(!out.contains("deadbeef1234") && !out.contains(p), "{p} survives {what}: {out}");
            }
        }
    }
}

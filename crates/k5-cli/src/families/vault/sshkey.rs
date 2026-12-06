//! `vault ssh-key new|import|list|public` and `vault ssh-config`, as the
//! shell's `_vault_ssh_key` and `_vault_ssh_config` answer them
//! (`cli/src/vault.sh`, vault-ssh-passport). The key rides the request
//! body only, read from the file here; the file is removed only after the
//! daemon's ok, and only with `--remove-file` or a yes at the prompt.

use super::py::{get, get_or, idx, items, or_list, render, s, t, text, Lines, R};
use super::verbs::{b64, kv, merge, obj, print_body, scope_json};
use super::Ctx;
use crate::confirm::Split;
use crate::exit::Exit;
use crate::out;
use crate::out::json::{Text, Value};
use k2_client::brand::CLI_NAME as CLI;

/// The verbs this module answers.
pub const VERBS: &[&str] = &["ssh-key", "ssh-config"];

fn usage(line: String) -> Exit {
    out::stderr_line(&line);
    Exit::Usage
}

/// The verb. Called for `ssh-key` and `ssh-config`.
pub fn run(ctx: &mut Ctx, sub: &str, rest: &[&str]) -> Exit {
    let r = if sub == "ssh-config" { config(ctx, rest) } else { key(ctx, rest) };
    match r {
        Ok(e) | Err(e) => e,
    }
}

fn shown(json: bool, sp: &Split, f: impl FnOnce(&Value, &mut Lines) -> R<i32>) -> Exit {
    if json {
        print_body(sp)
    } else {
        render(&sp.body, f).print()
    }
}

/// `_vault_ssh_key`.
fn key(ctx: &mut Ctx, rest: &[&str]) -> Result<Exit, Exit> {
    let (verb, args) = match rest.split_first() {
        Some((v, a)) => (*v, a),
        None => ("", rest),
    };
    match verb {
        "" | "help" => return Ok(super::help_page("vault/ssh-key")),
        "new" | "import" | "list" | "ls" | "public" | "bind" => {}
        _ => return Err(usage(format!("usage: {CLI} vault ssh-key new|import|list|public|bind ({CLI} vault ssh-key --help)"))),
    }
    let (mut name, mut scope, mut comment, mut from, mut hosts) = (String::new(), String::new(), String::new(), String::new(), String::new());
    let (mut remove_file, mut json, mut any) = (false, false, false);
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let w = args[i];
        match w {
            "--json" => {
                json = true;
                seen.push(w);
                i += 1;
            }
            "--remove-file" => {
                remove_file = true;
                seen.push(w);
                i += 1;
            }
            "--any" => {
                any = true;
                seen.push(w);
                i += 1;
            }
            "--comment" | "--from" | "--scope" | "--hosts" => {
                let v = args.get(i + 1).copied().unwrap_or("");
                if v.is_empty() {
                    return Err(usage(format!("usage: {w} needs a value")));
                }
                match w {
                    "--comment" => comment = v.to_string(),
                    "--from" => from = v.to_string(),
                    "--hosts" => hosts = v.to_string(),
                    _ => scope = v.to_string(),
                }
                seen.push(w);
                i += 2;
            }
            _ if w == "--value" || w.starts_with("--value=") || w.starts_with("--secret-value") || w == "--key" || w.starts_with("--key=") => {
                return Err(usage(format!(
                    "value_on_argv: a key is never an argument; import reads it from a file ({CLI} vault ssh-key import NAME --from <file>)"
                )));
            }
            _ if w.starts_with("--") => return Err(usage(format!("usage: unknown flag '{w}' ({CLI} vault ssh-key --help)"))),
            _ => {
                if !name.is_empty() {
                    return Err(usage(format!("usage: one NAME ({CLI} vault ssh-key --help)")));
                }
                name = w.to_string();
                i += 1;
            }
        }
    }
    let takes = match verb {
        "new" => "--comment --scope --json",
        "import" => "--from --remove-file --comment --scope --json",
        "list" | "ls" => "--json",
        "bind" => "--hosts --any --scope --json",
        _ => "--scope --json",
    };
    for f in &seen {
        if !takes.split(' ').any(|x| x == *f) {
            return Err(usage(format!(
                "usage: {CLI} vault ssh-key {verb} doesn't take {f} (it takes: {}; {CLI} vault ssh-key --help)",
                takes.replace(' ', ", ")
            )));
        }
    }
    let sj = scope_json(&scope)?;
    match verb {
        "list" | "ls" => {
            if !name.is_empty() {
                return Err(usage(format!("usage: {CLI} vault ssh-key list [--json]")));
            }
            let r = ctx.call(false, "ssh-key/list", "")?;
            Ok(shown(json, &r, list_printer))
        }
        "bind" => {
            let use_line = format!("usage: {CLI} vault ssh-key bind NAME --hosts <pattern>[,<pattern>…] | --any");
            if name.is_empty() {
                return Err(usage(use_line));
            }
            if any && !hosts.is_empty() {
                return Err(usage("usage: give --hosts or --any, not both".into()));
            }
            if !any && hosts.is_empty() {
                return Err(usage(use_line));
            }
            let list: Vec<Value> = hosts.split(',').map(str::trim).filter(|h| !h.is_empty()).map(text).collect();
            let nj = vec![kv("name", text(&name)), kv("hosts", Value::Array(list))];
            let r = ctx.call(true, "ssh-key/bind", &obj(merge(&[&sj, &nj])))?;
            Ok(shown(json, &r, |v, l| {
                let h = get(v, "hosts")?;
                let what = match &h {
                    Value::Array(a) => format!("only for {}", a.iter().map(s).collect::<Vec<_>>().join(", ")),
                    _ => "for any host".into(),
                };
                l.p(format!("{}: signs {what}", s(&get_or(v, "name", text(""))?)));
                Ok(0)
            }))
        }
        "public" => {
            if name.is_empty() {
                return Err(usage(format!("usage: {CLI} vault ssh-key public NAME [--scope <s>]")));
            }
            let nj = vec![kv("name", text(&name))];
            let r = ctx.call(false, "ssh-key/public", &super::py::urlencode(&merge(&[&sj, &nj])))?;
            Ok(shown(json, &r, |v, l| {
                l.p(s(&idx(v, "publicKey")?));
                l.e(format!("# {}", s(&get_or(v, "fingerprint", text(""))?)));
                Ok(0)
            }))
        }
        _ => made(ctx, verb, &name, &comment, &from, remove_file, json, &sj),
    }
}

/// `new` and `import`.
#[allow(clippy::too_many_arguments)]
fn made(ctx: &mut Ctx, verb: &str, name: &str, comment: &str, from: &str, remove_file: bool, json: bool, sj: &[(Text, Value)]) -> Result<Exit, Exit> {
    if name.is_empty() {
        let tail = if verb == "import" { " --from <file>" } else { "" };
        return Err(usage(format!("usage: {CLI} vault ssh-key {verb} NAME{tail} [--comment <text>]")));
    }
    let mut nj = vec![kv("name", text(name))];
    if !comment.is_empty() {
        nj.push(kv("comment", text(comment)));
    }
    let mut body = merge(&[sj, &nj]);
    if verb == "import" {
        if from.is_empty() {
            return Err(usage(format!("usage: {CLI} vault ssh-key import NAME --from <file> [--remove-file]")));
        }
        let path = std::path::Path::new(from);
        if std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(usage(format!(
                "usage: {from} is a link; import the file it points to (removing a link would leave the key there)"
            )));
        }
        let bytes = match std::fs::metadata(path) {
            Ok(m) if m.is_file() => std::fs::read(path).ok(),
            _ => None,
        };
        let Some(bytes) = bytes else {
            return Err(usage(format!("usage: no readable file at {from}")));
        };
        if bytes.iter().all(|b| b.is_ascii_whitespace()) {
            return Err(usage(format!("usage: {from} is empty")));
        }
        // The key goes file → this process → the request body; never argv.
        body.push(kv("valueB64", text(&b64(&bytes))));
    }
    let r = ctx.call(true, &format!("ssh-key/{verb}"), &obj(body))?;
    let e = if json {
        print_body(&r)
    } else {
        render(&r.body, |v, l| {
            l.p(s(&idx(v, "publicKey")?));
            l.e(format!(
                "# {}  {} (in the vault: agent use only, never shown)",
                s(&get_or(v, "fingerprint", text(""))?),
                s(&get_or(v, "name", text(""))?)
            ));
            l.e(format!("# {}", s(&get_or(v, "use", text(""))?)));
            Ok(0)
        })
        .print()
    };
    if verb != "import" || e != Exit::Ok {
        return Ok(e);
    }
    let mut rm_it = remove_file;
    if !rm_it && crate::prompt::stdin_is_tty() && crate::prompt::stderr_is_tty() {
        let ans = crate::prompt::ask(&format!("The vault has the key and it test-signed. Remove {from} now? [y/N] "));
        rm_it = matches!(ans.expose(), b"y" | b"Y" | b"yes" | b"YES");
    }
    if !rm_it {
        out::stderr_line(&format!(
            "# {from} is still there: remove it once you're sure ({CLI} vault ssh-key import … --remove-file removes it after the test sign)"
        ));
        return Ok(Exit::Ok);
    }
    // Overwritten, then removed (an SSD or a snapshot may still hold the
    // old blocks; the vault's copy is the one to keep).
    let wiped = (|| -> std::io::Result<()> {
        use std::io::Write;
        let n = std::fs::metadata(from)?.len() as usize;
        let mut f = std::fs::OpenOptions::new().write(true).open(from)?;
        f.write_all(&vec![0u8; n])?;
        f.flush()?;
        f.sync_all()?;
        drop(f);
        std::fs::remove_file(from)
    })();
    match wiped {
        Ok(()) => {
            out::stderr_line(&format!("# removed {from} (its .pub, if any, stays)"));
            Ok(Exit::Ok)
        }
        Err(_) => {
            out::stderr_line(&format!("remove_failed: the key is in the vault, but {from} is still there; remove it yourself"));
            Ok(Exit::Error)
        }
    }
}

/// `str.ljust(w)`.
fn ljust(x: &str, w: usize) -> String {
    let n = x.chars().count();
    if n >= w {
        x.to_string()
    } else {
        format!("{x}{}", " ".repeat(w - n))
    }
}

/// The list's printer, line for line from the shell's.
fn list_printer(v: &Value, l: &mut Lines) -> R<i32> {
    let keys = items(&or_list(get(v, "keys")?))?;
    if keys.is_empty() {
        l.p(format!("no ssh keys yet: {CLI} vault ssh-key new NAME (made in the vault) or import NAME --from <file>"));
    } else {
        let mut rows: Vec<[String; 5]> = vec![["NAME".into(), "FINGERPRINT".into(), "SCOPE".into(), "HOSTS".into(), "LAST USE".into()]];
        for k in &keys {
            let sc = get(k, "scope")?;
            let scope = match &sc {
                Value::Object(_) => s(&get_or(&sc, "kind", text(""))?),
                x if !t(x) => String::new(),
                x => s(x),
            };
            let lu = get(k, "lastUse")?;
            let last = if !t(&lu) {
                "never".to_string()
            } else {
                let host = get(&lu, "host")?;
                let at = if t(&host) { format!(" at {}", s(&idx(&lu, "host")?)) } else { String::new() };
                format!("{} by {}{at}", s(&get_or(&lu, "at", text(""))?), s(&get_or(&lu, "by", text(""))?))
            };
            let fp = get(k, "fingerprint")?;
            let fp = if t(&fp) { s(&fp) } else { "(public half unreadable)".into() };
            let h = get(k, "hosts")?;
            let hosts = match &h {
                Value::Array(a) => a.iter().map(s).collect::<Vec<_>>().join(","),
                x if super::py::is(x, "untrusted") => "signs for no host (set it again)".into(),
                _ => "any".into(),
            };
            rows.push([s(&get_or(k, "name", text(""))?), fp, scope, hosts, last]);
        }
        let w: Vec<usize> = (0..4).map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0)).collect();
        for r in &rows {
            let cols: Vec<String> = (0..4).map(|i| ljust(&r[i], w[i])).collect();
            l.p(format!("{}  {}", cols.join("  "), r[4]));
        }
    }
    let sock = get(v, "agentSocket")?;
    l.p(format!("passport agent: {}", if t(&sock) { s(&sock) } else { "not running on this daemon".into() }));
    Ok(0)
}

/// `_vault_ssh_config`.
fn config(ctx: &mut Ctx, rest: &[&str]) -> Result<Exit, Exit> {
    let (mut json, mut mode) = (false, "");
    let use_line = || usage(format!("usage: {CLI} vault ssh-config [on|off|auto] [--json]"));
    for w in rest {
        match *w {
            "--json" => json = true,
            "on" | "off" | "auto" => {
                if !mode.is_empty() {
                    return Err(use_line());
                }
                mode = w;
            }
            _ => return Err(use_line()),
        }
    }
    let r = if mode.is_empty() {
        ctx.call(false, "ssh-config", "")?
    } else {
        ctx.call(true, "ssh-config/set", &obj(vec![kv("mode", text(mode))]))?
    };
    Ok(shown(json, &r, |v, l| {
        let on = t(&get(v, "on")?);
        let m = get(v, "mode")?;
        l.p(format!(
            "{} (mode {}): {}",
            if on { "on" } else { "off" },
            if t(&m) { s(&m) } else { "-".into() },
            s(&get_or(v, "why", text(""))?)
        ));
        if t(&get(v, "file")?) {
            l.p(format!("file: {}{}", s(&idx(v, "file")?), if on { "" } else { " (not written)" }));
        }
        if on {
            l.p(format!(
                "keys: {} · Include in ~/.ssh/config: {}",
                s(&get_or(v, "keys", Value::Int("0".into()))?),
                if t(&get(v, "included")?) { "yes" } else { "no" }
            ));
        }
        if t(&get(v, "agentSocket")?) {
            l.p(format!("passport agent: {}", s(&idx(v, "agentSocket")?)));
        }
        if t(&get(v, "problem")?) {
            l.p(format!("problem: {}", s(&idx(v, "problem")?)));
            return Ok(1);
        }
        Ok(0)
    }))
}

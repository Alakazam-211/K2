//! `pack-check`: the pack template's checks (docs/PACK_TEMPLATE.md), run from a pack's root.
//!
//! - `engine-free [ROOT]`: a type pack never depends on or imports a CRDT engine. Fails on a
//!   Cargo dependency (direct, any target) on an engine crate in any of the pack's crates; a JS
//!   dependency on an engine package in any package.json (outside node_modules); a source
//!   import or use of an engine in .rs/.ts/.tsx/.js/.mjs/.cjs files.
//! - `carrier-row [ROOT]`: a pack whose source (outside tests/, target/ and the fuzz crate)
//!   implements `Pack::wants_carrier` with a body other than a plain `false` keeps a carrier,
//!   and must call `k2_mpc_base::session::test_support::carrier_judge` over its corpus in a test
//!   under a `tests/` folder.
//!
//! Exit 0 clean, 1 findings. Paths print as `./<path>` from ROOT; folders are walked in name
//! order. Files are read as Python's text mode read them (bytes that aren't UTF-8 replaced,
//! `\r\n` and a lone `\r` as `\n`), as the scripts this replaces did.
//!
//! Two more take what they check from the pack, in a settings file (`--config FILE`, `-` for
//! stdin): `KEY VALUE` lines, the value the rest of the line after the first space, a list's
//! key repeated one value a line; blank lines and lines starting `#` are skipped. A missing
//! setting a check needs, an unknown one or one given twice is bad usage (exit 2).
//!
//! - `deps [ROOT] --config FILE [--metadata FILE]`: a crate's dependencies. Settings: `crate`
//!   (its package name), `allow` (each direct dependency it may have), `forbid` (a name prefix
//!   no package in the lock may start with; the crate and the separate crate aside), `separate`
//!   (a crate kept in a workspace of its own: never in the lock, never a workspace member
//!   (a member's id holding its name), never a dependency of the crate unless allowed),
//!   `separate-called` (the words the findings use for it; default its name),
//!   `separate-manifest` (its manifest, from ROOT, which must hold a line starting
//!   `[workspace]`; read before cargo runs) and `label` (the start of the output line; default
//!   `deps`). It runs `cargo metadata --format-version 1 --locked` in ROOT, or reads
//!   `--metadata FILE` (and the manifest isn't read then). One line: `LABEL: clean (N
//!   packages; ...)`, exit 0, or `LABEL: ` and the findings joined by `; `, exit 1; metadata
//!   that isn't cargo's shape is an error (exit 1, nothing on stdout).
//! - `credit [ROOT] --config FILE`: a credit owed to a source travels with what came from it.
//!   Settings: `credit` (the credit line), `ported` (each file ported from the source: its
//!   header, the comment lines it starts with and blank ones between, holds the credit, read
//!   with the comment marks taken off and the lines joined by a space), `generated` (each file
//!   generated from ported data: holds the credit, its lines joined by a space), `notice` (the
//!   file holding the full licence notice) with each `notice-line` it must hold and `licence`
//!   (its name, for the finding), `pointer` (a file that must name the notice file and the
//!   source), `source` (the source's name), `names-source` (a regular expression, the regex
//!   crate's syntax, matched ignoring case: the phrases that name the source as where a file
//!   came from; searched in each file ending in a `scan` extension, its comment marks taken off
//!   and its lines joined, unless the file is ported or a `skip`), and `label` (default
//!   `credit`). The files read: git's tracked files when ROOT is a checkout tracking any, else
//!   every file under ROOT, leaving out folders below it whose names start `target` or `.git`.
//!   Each finding is a line `FAILED <path>: <why>` (exit 1, the count on stderr), or one line
//!   `LABEL: clean (...)` (exit 0). A ROOT that isn't a folder, or one with no files, is bad
//!   usage (exit 2); a file it reads that isn't UTF-8 is an error (exit 1, nothing on stdout).
//!   Files are read as Python's strict text mode reads them: UTF-8, `\r\n` and a lone `\r` as
//!   `\n`.

use std::path::{Path, PathBuf};
use std::process::Command;

use regex::Regex;
use serde_json::{json, Value};

use crate::{Ctx, Fail, Report, ERROR, OK};

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// A type pack never depends on or imports a CRDT engine
    EngineFree {
        /// The pack's root (default: the current folder)
        root: Option<PathBuf>,
        /// Read this `cargo metadata --no-deps` output instead of running cargo
        #[arg(long, value_name = "FILE")]
        metadata: Option<PathBuf>,
    },
    /// A pack that keeps a carrier runs the kit's byte-exact row
    CarrierRow {
        /// The pack's root (default: the current folder)
        root: Option<PathBuf>,
    },
    /// A crate's dependencies: only the allowed ones direct, no forbidden name in the lock, and a
    /// crate kept in a workspace of its own out of both
    Deps {
        /// The pack's root (default: the current folder)
        root: Option<PathBuf>,
        /// The pack's settings for the check (`-`: read them from stdin)
        #[arg(long, value_name = "FILE")]
        config: PathBuf,
        /// Read this `cargo metadata` output instead of running cargo (the separate crate's
        /// manifest isn't read then)
        #[arg(long, value_name = "FILE")]
        metadata: Option<PathBuf>,
    },
    /// A credit owed to a source travels with what came from it
    Credit {
        /// The pack's root (default: the current folder)
        root: Option<PathBuf>,
        /// The pack's settings for the check (`-`: read them from stdin)
        #[arg(long, value_name = "FILE")]
        config: PathBuf,
    },
}

const RUST: &[&str] = &[
    "yrs",
    "y-sync",
    "yrs-warp",
    "loro",
    "loro-internal",
    "automerge",
    "autosurgeon",
    "diamond-types",
];
const JS: &[&str] = &[
    "yjs",
    "y-protocols",
    "y-codemirror.next",
    "y-prosemirror",
    "y-monaco",
    "y-websocket",
    "lib0",
    "loro-crdt",
    "loro-codemirror",
    "@automerge/automerge",
    "@automerge/automerge-repo",
];
const SECTIONS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

pub fn run(cmd: &Cmd, ctx: &Ctx) -> Result<Report, Fail> {
    match cmd {
        Cmd::EngineFree { root, metadata } => {
            let root = folder(ctx, root.as_deref())?;
            let meta = match metadata {
                Some(m) => {
                    let p = ctx.path(m);
                    std::fs::read(&p).map_err(|e| Fail::io(&p, e))?
                }
                None => cargo_metadata(&root, ctx, "engine-free", &["--no-deps"])?,
            };
            let meta: Value = serde_json::from_slice(&meta)
                .map_err(|e| Fail::error(format!("engine-free: cargo metadata: {e}")))?;
            engine_free(&root, &meta)
        }
        Cmd::CarrierRow { root } => carrier_row(&folder(ctx, root.as_deref())?),
        Cmd::Deps {
            root,
            config,
            metadata,
        } => deps_run(ctx, root.as_deref(), config, metadata.as_deref()),
        Cmd::Credit { root, config } => credit_run(ctx, root.as_deref(), config),
    }
}

fn folder(ctx: &Ctx, root: Option<&Path>) -> Result<PathBuf, Fail> {
    let p = ctx.path(root.unwrap_or(Path::new(".")));
    if p.is_dir() {
        Ok(p)
    } else {
        Err(Fail::not_found(format!(
            "pack-check: no folder {}",
            p.display()
        )))
    }
}

/// `cargo metadata --format-version 1` and `extra` in `root`: its stdout; `what` starts its
/// errors.
fn cargo_metadata(root: &Path, ctx: &Ctx, what: &str, extra: &[&str]) -> Result<Vec<u8>, Fail> {
    let cargo = ctx.var("CARGO").unwrap_or("cargo");
    let out = Command::new(cargo)
        .current_dir(root)
        .args(["metadata", "--format-version", "1"])
        .args(extra)
        .output()
        .map_err(|e| Fail::error(format!("{what}: {cargo}: {e}")))?;
    if !out.status.success() {
        return Err(Fail::error(format!(
            "{what}: cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(out.stdout)
}

/// Every file under `root` (as `./a/b`), in name order, skipping folders named in `skip`; with
/// each file, whether a folder on its way is named `tests`.
fn walk(root: &Path, skip: &[&str]) -> Result<Vec<(String, PathBuf, bool)>, Fail> {
    fn go(
        dir: &Path,
        shown: &str,
        in_tests: bool,
        skip: &[&str],
        out: &mut Vec<(String, PathBuf, bool)>,
    ) -> Result<(), Fail> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| Fail::io(dir, e))?
            .collect::<Result<_, _>>()
            .map_err(|e| Fail::io(dir, e))?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let p = e.path();
            let shown_p = format!("{shown}/{name}");
            if e.file_type().map_err(|err| Fail::io(&p, err))?.is_dir() {
                if !skip.contains(&name.as_str()) {
                    go(&p, &shown_p, in_tests || name == "tests", skip, out)?;
                }
            } else {
                out.push((shown_p, p, in_tests));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    go(root, ".", false, skip, &mut out)?;
    Ok(out)
}

fn read_text(p: &Path) -> Result<String, Fail> {
    let bytes = std::fs::read(p).map_err(|e| Fail::io(p, e))?;
    Ok(crate::py::read_text_lossy(&bytes))
}

/// The JS names a package.json section lists, as Python iterates the value; `Err` where Python
/// would stop with an error.
fn section_names(v: &Value) -> Result<Vec<String>, ()> {
    match v {
        Value::Object(m) => Ok(m.keys().cloned().collect()),
        Value::Array(a) => a
            .iter()
            .map(|x| match x {
                Value::String(s) => Ok(s.clone()),
                Value::Number(_) | Value::Bool(_) | Value::Null => Ok(String::new()),
                _ => Err(()),
            })
            .collect(),
        Value::String(s) => Ok(s.chars().map(|c| c.to_string()).collect()),
        _ => Err(()),
    }
}

pub fn engine_free(root: &Path, meta: &Value) -> Result<Report, Fail> {
    let mut bad = Vec::new();
    let packages = meta
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| Fail::error("engine-free: not `cargo metadata` output"))?;
    for p in packages {
        let pname = p.get("name").and_then(Value::as_str).unwrap_or("");
        for d in p
            .get("dependencies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let dname = d.get("name").and_then(Value::as_str).unwrap_or("");
            if RUST.contains(&dname) {
                bad.push(format!(
                    "{pname}: Cargo dependency on engine crate `{dname}`"
                ));
            }
        }
    }
    let src = Regex::new(
        r#"(?m)(?:^\s*(?:pub\s+)?use\s+|extern\s+crate\s+|\byrs::|\bloro::|\bautomerge::)(yrs|loro|automerge)\b|(?:from\s+|require\(\s*|import\s*\(\s*|import\s+)['"]((?:@automerge/)?[\w.\-]+)"#,
    )
    .expect("a fixed pattern");
    for (shown, path, _) in walk(root, &["node_modules", "target", ".git"])? {
        let file = shown.rsplit('/').next().unwrap_or("");
        if file == "package.json" {
            let text = read_text(&path)?;
            let pkg: Value = serde_json::from_str(&text)
                .map_err(|e| Fail::error(format!("engine-free: {shown}: {e}")))?;
            let obj = pkg
                .as_object()
                .ok_or_else(|| Fail::error(format!("engine-free: {shown}: not a JSON object")))?;
            for section in SECTIONS {
                let Some(v) = obj.get(*section) else { continue };
                let names = section_names(v).map_err(|_| {
                    Fail::error(format!(
                        "engine-free: {shown}: `{section}` is not a list of names"
                    ))
                })?;
                for name in names {
                    if JS.contains(&name.as_str()) {
                        bad.push(format!("{shown}: {section} on engine package `{name}`"));
                    }
                }
            }
        } else if [".rs", ".ts", ".tsx", ".js", ".mjs", ".cjs"]
            .iter()
            .any(|x| file.ends_with(x))
        {
            let text = read_text(&path)?;
            for c in src.captures_iter(&text) {
                let m = c.get(0).expect("the whole match");
                let name = c.get(1).or_else(|| c.get(2)).map_or("", |g| g.as_str());
                if RUST.contains(&name) || JS.contains(&name) {
                    let line = text[..m.start()].matches('\n').count() + 1;
                    bad.push(format!("{shown}:{line}: imports engine `{name}`"));
                }
            }
        }
    }
    if bad.is_empty() {
        return Ok(Report::new(
            OK,
            "engine-free: ok\n".into(),
            json!({ "ok": true, "findings": [] }),
        ));
    }
    let mut text =
        "A type pack must not touch the CRDT engine (use the kit's primitives and JS client):\n"
            .to_string();
    for b in &bad {
        text += &format!("  {b}\n");
    }
    Ok(Report::new(
        ERROR,
        text,
        json!({ "ok": false, "findings": bad }),
    ))
}

pub fn carrier_row(root: &Path) -> Result<Report, Fail> {
    let imp =
        Regex::new(r"fn\s+wants_carrier\s*\(\s*&\s*self\s*\)\s*->\s*bool\s*\{(?P<body>[^}]*)\}")
            .expect("a fixed pattern");
    let (mut keeps, mut judged) = (Vec::new(), Vec::new());
    for (shown, path, in_tests) in walk(root, &["node_modules", "target", ".git", "fuzz"])? {
        if !shown.ends_with(".rs") {
            continue;
        }
        let text = read_text(&path)?;
        if in_tests {
            if text.contains("carrier_judge(") {
                judged.push(shown);
            }
            continue;
        }
        for c in imp.captures_iter(&text) {
            if crate::py::strip(&c["body"]) != "false" {
                keeps.push(shown.clone());
            }
        }
    }
    keeps.sort();
    keeps.dedup();
    judged.sort();
    let doc = json!({ "carrier": !keeps.is_empty(), "keeps": keeps, "rows": judged });
    if !keeps.is_empty() && judged.is_empty() {
        let text = format!(
            "carrier-row: the pack keeps a carrier (wants_carrier in {}) but no test under tests/ calls test_support::carrier_judge over its corpus\n",
            keeps.join(", ")
        );
        return Ok(Report::new(ERROR, text, doc));
    }
    let text = if keeps.is_empty() {
        "carrier-row: ok (no carrier)\n".to_string()
    } else {
        format!(
            "carrier-row: ok (carrier pack; the row runs in {})\n",
            judged.join(", ")
        )
    };
    Ok(Report::new(OK, text, doc))
}

// ---- deps and credit: a pack's settings ----------------------------------------------------

/// A pack's settings for a check: `KEY VALUE` lines, the value the rest of the line after the
/// first space (a list's key repeats, one value a line); blank lines and lines starting `#` are
/// skipped. `-` reads them from stdin.
struct Settings {
    what: &'static str,
    pairs: Vec<(usize, String, String)>,
}

impl Settings {
    fn read(ctx: &Ctx, path: &Path, what: &'static str, keys: &[&str]) -> Result<Settings, Fail> {
        let bytes = if path == Path::new("-") {
            ctx.read_stdin()?
        } else {
            let p = ctx.path(path);
            std::fs::read(&p).map_err(|e| Fail::io(&p, e))?
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| Fail::usage(format!("{what}: the settings are not UTF-8 text")))?;
        let mut pairs = Vec::new();
        for (i, line) in text.split('\n').enumerate() {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let lead = line.trim_start();
            if lead.is_empty() || lead.starts_with('#') {
                continue;
            }
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            if !keys.contains(&key) {
                return Err(Fail::usage(format!(
                    "{what}: settings line {}: no setting `{key}` (the settings: {})",
                    i + 1,
                    keys.join(", ")
                )));
            }
            if value.is_empty() {
                return Err(Fail::usage(format!(
                    "{what}: settings line {}: `{key}` has no value",
                    i + 1
                )));
            }
            pairs.push((i + 1, key.to_string(), value.to_string()));
        }
        Ok(Settings { what, pairs })
    }

    fn list(&self, key: &str) -> Vec<String> {
        self.pairs
            .iter()
            .filter(|(_, k, _)| k == key)
            .map(|(_, _, v)| v.clone())
            .collect()
    }

    /// A setting given once at most.
    fn one(&self, key: &str) -> Result<Option<String>, Fail> {
        let mut found = self.pairs.iter().filter(|(_, k, _)| k == key);
        let first = found.next();
        if let Some((line, _, _)) = found.next() {
            return Err(Fail::usage(format!(
                "{}: settings line {line}: `{key}` is given twice",
                self.what
            )));
        }
        Ok(first.map(|(_, _, v)| v.clone()))
    }

    fn needed(&self, key: &str) -> Result<String, Fail> {
        self.one(key)?
            .ok_or_else(|| Fail::usage(format!("{}: the settings need `{key}`", self.what)))
    }
}

// ---- deps ------------------------------------------------------------------------------------

/// `pack-check deps`'s settings.
struct DepsSettings {
    label: String,
    krate: String,
    allow: Vec<String>,
    forbid: Vec<String>,
    separate: Option<String>,
    called: String,
    manifest: Option<String>,
}

const DEPS_KEYS: &[&str] = &[
    "label",
    "crate",
    "allow",
    "forbid",
    "separate",
    "separate-called",
    "separate-manifest",
];

impl DepsSettings {
    fn from(s: &Settings) -> Result<DepsSettings, Fail> {
        let separate = s.one("separate")?;
        let called = s.one("separate-called")?;
        let manifest = s.one("separate-manifest")?;
        if separate.is_none() && (called.is_some() || manifest.is_some()) {
            return Err(Fail::usage(
                "deps: `separate-called` and `separate-manifest` need `separate`",
            ));
        }
        Ok(DepsSettings {
            label: s.one("label")?.unwrap_or_else(|| "deps".to_string()),
            krate: s.needed("crate")?,
            allow: s.list("allow"),
            forbid: s.list("forbid"),
            called: called.or_else(|| separate.clone()).unwrap_or_default(),
            separate,
            manifest,
        })
    }
}

/// The items Python's `for x in v` gives: a list's items, an object's keys, a string's
/// characters; `Err` where Python stops with an error.
fn py_items(v: &Value) -> Result<Vec<Value>, ()> {
    match v {
        Value::Array(a) => Ok(a.clone()),
        Value::Object(m) => Ok(m.keys().map(|k| Value::String(k.clone())).collect()),
        Value::String(s) => Ok(s.chars().map(|c| Value::String(c.to_string())).collect()),
        _ => Err(()),
    }
}

/// `v[key]` on an object; `Err` where Python stops with an error.
fn py_get<'a>(v: &'a Value, key: &str) -> Result<&'a Value, ()> {
    v.as_object().and_then(|m| m.get(key)).ok_or(())
}

/// Whether `[workspace]` starts a line of the file (unreadable or missing: no).
fn has_workspace(p: &Path) -> bool {
    std::fs::read(p).is_ok_and(|b| {
        b.split(|c| *c == b'\n')
            .any(|l| l.starts_with(b"[workspace]"))
    })
}

fn deps_run(
    ctx: &Ctx,
    root: Option<&Path>,
    config: &Path,
    metadata: Option<&Path>,
) -> Result<Report, Fail> {
    let s = DepsSettings::from(&Settings::read(ctx, config, "deps", DEPS_KEYS)?)?;
    let root = folder(ctx, root)?;
    let meta = match metadata {
        Some(m) => {
            let p = ctx.path(m);
            std::fs::read(&p).map_err(|e| Fail::io(&p, e))?
        }
        None => {
            if let Some(man) = &s.manifest {
                if !has_workspace(&root.join(man)) {
                    let f = format!("{man} has no [workspace] of its own");
                    return Ok(Report::new(
                        ERROR,
                        format!("{}: {f}\n", s.label),
                        json!({ "ok": false, "findings": [f] }),
                    ));
                }
            }
            cargo_metadata(&root, ctx, "deps", &["--locked"])?
        }
    };
    let meta: Value = serde_json::from_slice(&meta)
        .map_err(|e| Fail::error(format!("{}: cargo metadata: {e}", s.label)))?;
    deps(&s, &meta).map_err(|()| Fail::error(format!("{}: cargo metadata: not its shape", s.label)))
}

fn deps(s: &DepsSettings, meta: &Value) -> Result<Report, ()> {
    let mut bad = Vec::new();
    let mut seen = false;
    let packages = py_get(meta, "packages")?;
    for p in py_items(packages)? {
        let name = py_get(&p, "name")?;
        if name.as_str() == Some(s.krate.as_str()) {
            seen = true;
            for d in py_items(py_get(&p, "dependencies")?)? {
                let d = py_get(&d, "name")?.as_str().ok_or(())?;
                if !s.allow.iter().any(|a| a == d) {
                    bad.push(format!("direct dependency: {d}"));
                }
            }
        } else if s.separate.is_some() && name.as_str() == s.separate.as_deref() {
            bad.push(format!("{} is in the lock", s.called));
        } else {
            let name = name.as_str().ok_or(())?;
            if s.forbid.iter().any(|f| name.starts_with(f.as_str())) {
                bad.push(format!("in the lock: {name}"));
            }
        }
    }
    if let Some(sep) = &s.separate {
        let members = match meta.get("workspace_members") {
            Some(m) => py_items(m)?,
            None => Vec::new(),
        };
        for m in members {
            match &m {
                Value::String(m) => {
                    if m.contains(sep.as_str()) {
                        bad.push(format!("{} is a workspace member: {m}", s.called));
                    }
                }
                // Python's `in` on a list or an object's keys; then `str + list` stops it
                Value::Array(a) => {
                    if a.iter().any(|x| x.as_str() == Some(sep.as_str())) {
                        return Err(());
                    }
                }
                Value::Object(o) => {
                    if o.contains_key(sep.as_str()) {
                        return Err(());
                    }
                }
                _ => return Err(()),
            }
        }
    }
    if !seen {
        bad.push(format!("no {} package in the metadata", s.krate));
    }
    if !bad.is_empty() {
        return Ok(Report::new(
            ERROR,
            format!("{}: {}\n", s.label, bad.join("; ")),
            json!({ "ok": false, "findings": bad }),
        ));
    }
    let n = packages.as_array().map_or(0, Vec::len);
    let text = match &s.separate {
        Some(_) => format!(
            "{}: clean ({n} packages; {} is outside the workspace)\n",
            s.label, s.called
        ),
        None => format!("{}: clean ({n} packages)\n", s.label),
    };
    Ok(Report::new(OK, text, json!({ "ok": true, "findings": [] })))
}

// ---- credit ----------------------------------------------------------------------------------

/// `pack-check credit`'s settings.
struct CreditSettings {
    label: String,
    credit: String,
    ported: Vec<String>,
    generated: Vec<String>,
    notice: Option<String>,
    licence: Option<String>,
    lines: Vec<String>,
    pointer: Option<String>,
    source: Option<String>,
    names_source: Option<Regex>,
    scan: Vec<String>,
    skip: Vec<String>,
}

const CREDIT_KEYS: &[&str] = &[
    "label",
    "credit",
    "ported",
    "generated",
    "notice",
    "licence",
    "notice-line",
    "pointer",
    "source",
    "names-source",
    "scan",
    "skip",
];

impl CreditSettings {
    fn from(s: &Settings) -> Result<CreditSettings, Fail> {
        let notice = s.one("notice")?;
        let lines = s.list("notice-line");
        let pointer = s.one("pointer")?;
        let source = s.one("source")?;
        let names_source = s.one("names-source")?;
        if notice.is_none() && (!lines.is_empty() || pointer.is_some()) {
            return Err(Fail::usage(
                "credit: `notice-line` and `pointer` need `notice`",
            ));
        }
        if source.is_none() && (pointer.is_some() || names_source.is_some()) {
            return Err(Fail::usage(
                "credit: `pointer` and `names-source` need `source`",
            ));
        }
        let names_source = names_source
            .map(|p| {
                regex::RegexBuilder::new(&p)
                    .case_insensitive(true)
                    .build()
                    .map_err(|e| Fail::usage(format!("credit: `names-source`: {e}")))
            })
            .transpose()?;
        Ok(CreditSettings {
            label: s.one("label")?.unwrap_or_else(|| "credit".to_string()),
            credit: s.needed("credit")?,
            ported: s.list("ported"),
            generated: s.list("generated"),
            notice,
            licence: s.one("licence")?,
            lines,
            pointer,
            source,
            names_source,
            scan: s.list("scan"),
            skip: s.list("skip"),
        })
    }
}

/// A file's text as Python's strict text-mode read gives it: `Ok(None)` when it can't be read
/// (missing, a folder), `Err` when it isn't UTF-8.
fn read_strict(p: &Path) -> Result<Option<String>, ()> {
    match std::fs::read(p) {
        Err(_) => Ok(None),
        Ok(b) => String::from_utf8(b)
            .map(|t| Some(crate::py::universal_newlines(&t)))
            .map_err(|_| ()),
    }
}

/// The files the check reads: git's list of the tracked ones when ROOT is a checkout that
/// tracks any, else every file under ROOT in name order, leaving out folders below ROOT whose
/// names start `target` or `.git` (and what they hold).
fn credit_files(root: &Path) -> Vec<String> {
    let listed = Command::new("git")
        .args(["-c", "safe.directory=*", "-c", "core.quotePath=true"])
        .arg("-C")
        .arg(root)
        .arg("ls-files")
        .output();
    if let Ok(out) = listed {
        if out.status.success() {
            let files: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .split('\n')
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .collect();
            if !files.is_empty() {
                return files;
            }
        }
    }
    fn go(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        let mut dirs = Vec::new();
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let shown = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let Ok(ft) = e.file_type() else { continue };
            let is_dir = ft.is_dir() || (ft.is_symlink() && e.path().is_dir());
            if !is_dir {
                out.push(shown);
            } else if ft.is_dir() && !name.starts_with("target") && !name.starts_with(".git") {
                dirs.push((e.path(), shown));
            }
        }
        for (p, shown) in dirs {
            go(&p, &shown, out);
        }
    }
    let mut out = Vec::new();
    go(root, "", &mut out);
    out
}

fn credit_run(ctx: &Ctx, root: Option<&Path>, config: &Path) -> Result<Report, Fail> {
    let s = CreditSettings::from(&Settings::read(ctx, config, "credit", CREDIT_KEYS)?)?;
    let given = root.unwrap_or(Path::new("."));
    let root = ctx.path(given);
    if !root.is_dir() {
        return Err(Fail::usage(format!(
            "{}: no directory {}",
            s.label,
            given.display()
        )));
    }
    let files = credit_files(&root);
    if files.is_empty() {
        return Err(Fail::usage(format!(
            "{}: no files in {}",
            s.label,
            given.display()
        )));
    }
    let read = |path: &str| {
        read_strict(&root.join(path))
            .map_err(|()| Fail::error(format!("{}: {path}: not UTF-8 text", s.label)))
    };
    let comment =
        Regex::new(r"^[\s\x1c-\x1f]*(?://[/!]?|#)[\s\x1c-\x1f]?").expect("a fixed pattern");
    let flat = |text: &str| -> String {
        text.split('\n')
            .map(|l| crate::py::strip(&comment.replace(l, "")).to_string())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let header = |text: &str| -> String {
        let mut lines = Vec::new();
        for l in text.split('\n') {
            let lead = l.trim_start_matches(crate::py::is_space);
            if crate::py::strip(l).is_empty() || (comment.is_match(l) && !lead.starts_with("#[")) {
                lines.push(l);
            } else {
                break;
            }
        }
        flat(&lines.join("\n"))
    };
    let mut found: Vec<(String, String)> = Vec::new();
    for path in &s.ported {
        match read(path.as_str())? {
            None => found.push((path.clone(), "a ported file on the list is missing".into())),
            Some(t) if !header(&t).contains(&s.credit) => {
                found.push((path.clone(), format!("its header lacks \"{}\"", s.credit)))
            }
            Some(_) => {}
        }
    }
    for path in &s.generated {
        match read(path.as_str())? {
            None => found.push((path.clone(), "a generated file is missing".into())),
            Some(t) if !t.replace('\n', " ").contains(&s.credit) => found.push((
                path.clone(),
                format!("generated from ported data, and it lacks \"{}\"", s.credit),
            )),
            Some(_) => {}
        }
    }
    if let Some(notice) = &s.notice {
        let text = read(notice.as_str())?.unwrap_or_default();
        if let Some(line) = s.lines.iter().find(|l| !text.contains(l.as_str())) {
            let what = match &s.licence {
                Some(l) => format!("the {l} notice"),
                None => "the notice".to_string(),
            };
            let start: String = line.chars().take(40).collect();
            found.push((notice.clone(), format!("{what} lacks \"{start}\"")));
        }
        if let (Some(pointer), Some(source)) = (&s.pointer, &s.source) {
            let text = read(pointer.as_str())?.unwrap_or_default();
            if !text.contains(notice.as_str()) || !text.contains(source.as_str()) {
                found.push((
                    pointer.clone(),
                    format!("it doesn't point to {notice} for {source}"),
                ));
            }
        }
    }
    if let (Some(names), Some(source)) = (&s.names_source, &s.source) {
        for path in &files {
            if s.skip.contains(path)
                || s.ported.contains(path)
                || !s.scan.iter().any(|x| path.ends_with(x.as_str()))
            {
                continue;
            }
            if let Some(t) = read(path.as_str())? {
                if names.is_match(&flat(&t)) {
                    found.push((
                        path.clone(),
                        format!("it names {source} as a source, and it is not on the list of ported files"),
                    ));
                }
            }
        }
    }
    let doc = json!({
        "ok": found.is_empty(),
        "findings": found.iter().map(|(p, w)| json!({ "path": p, "why": w })).collect::<Vec<_>>(),
        "ported": s.ported.len(),
        "generated": s.generated.len(),
        "files": files.len(),
    });
    if found.is_empty() {
        let text = format!(
            "{}: clean ({} ported, {} generated, {} files checked)\n",
            s.label,
            s.ported.len(),
            s.generated.len(),
            files.len()
        );
        return Ok(Report::new(OK, text, doc));
    }
    let mut text = String::new();
    for (p, w) in &found {
        text += &format!("FAILED {p}: {w}\n");
    }
    let mut r = Report::new(ERROR, text, doc);
    r.notices.push(format!(
        "{}: {} finding(s) ({} files checked)",
        s.label,
        found.len(),
        files.len()
    ));
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(stdin: &str, cwd: &Path) -> Ctx {
        Ctx {
            stdin: Some(stdin.as_bytes().to_vec()),
            env: Default::default(),
            cwd: cwd.to_path_buf(),
        }
    }

    fn temp(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mpc-tools-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// `--config -` reads the settings from stdin; with no `separate`, deps checks the crate and
    /// the lock alone, and its clean line names no separate crate
    #[test]
    fn deps_settings_from_stdin_with_no_separate_crate() {
        let root = temp("deps-stdin");
        std::fs::write(
            root.join("m.json"),
            r#"{"packages":[{"name":"p","dependencies":[{"name":"a"}]},{"name":"q-side"}],"workspace_members":["q-side 0.1.0 (path+file:///r/q)"]}"#,
        )
        .unwrap();
        let settings = "# the crate\ncrate p\nallow a\n\nforbid x-\n";
        let r = deps_run(
            &ctx(settings, &root),
            None,
            Path::new("-"),
            Some(Path::new("m.json")),
        )
        .unwrap();
        assert_eq!(
            (r.code, r.text.as_str()),
            (OK, "deps: clean (2 packages)\n")
        );
        let r = deps_run(
            &ctx("crate p\nforbid q-\nlabel nk\n", &root),
            None,
            Path::new("-"),
            Some(Path::new("m.json")),
        )
        .unwrap();
        assert_eq!(
            (r.code, r.text.as_str()),
            (ERROR, "nk: direct dependency: a; in the lock: q-side\n")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A setting the check doesn't know, one given twice, one with no value, one it needs
    /// missing, or a pattern that isn't one: bad usage, before anything is read
    #[test]
    fn bad_settings_are_bad_usage() {
        let root = temp("settings");
        for (settings, says) in [
            (
                "crate p\ncrates q\n",
                "settings line 2: no setting `crates`",
            ),
            (
                "crate p\ncrate q\n",
                "settings line 2: `crate` is given twice",
            ),
            ("crate\n", "settings line 1: `crate` has no value"),
            ("allow a\n", "the settings need `crate`"),
            ("crate p\nseparate-called it\n", "need `separate`"),
        ] {
            let f = deps_run(&ctx(settings, &root), None, Path::new("-"), None).unwrap_err();
            assert_eq!(f.code, crate::USAGE, "{settings:?}: {}", f.message);
            assert!(f.message.contains(says), "{settings:?}: {}", f.message);
        }
        for (settings, says) in [
            ("ported a.rs\n", "the settings need `credit`"),
            ("credit c\nnotice-line x\n", "need `notice`"),
            ("credit c\nnames-source x\n", "need `source`"),
            ("credit c\nsource s\nnames-source (\n", "`names-source`"),
        ] {
            let f = credit_run(&ctx(settings, &root), None, Path::new("-")).unwrap_err();
            assert_eq!(f.code, crate::USAGE, "{settings:?}: {}", f.message);
            assert!(f.message.contains(says), "{settings:?}: {}", f.message);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// carrier-row skips the fuzz crate's folder (its pin table's rows use neutral folder
    /// names, as a public cut drops that folder and paths into it): a carrier there is no carrier
    #[test]
    fn carrier_row_skips_the_fuzz_folder() {
        let root = std::env::temp_dir().join(format!("mpc-tools-carrier-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("fuzz").join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("lib.rs"),
            "fn wants_carrier(&self) -> bool { true }\n",
        )
        .unwrap();
        let r = carrier_row(&root).unwrap();
        assert_eq!(
            (r.code, r.text.as_str()),
            (OK, "carrier-row: ok (no carrier)\n")
        );
        let other = root.join("fz").join("src");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("lib.rs"),
            "fn wants_carrier(&self) -> bool { true }\n",
        )
        .unwrap();
        let r = carrier_row(&root).unwrap();
        assert_eq!(r.code, ERROR, "{}", r.text);
        let _ = std::fs::remove_dir_all(&root);
    }
}

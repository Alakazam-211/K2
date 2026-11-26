//! `mpc-tools targets`: every test target, test-only feature and `#[ignore]` of a repo is
//! accounted for in its targets list, and each gate part named there really runs what it is
//! named for. Text only: the manifests, the sources and the gate's scripts are read, nothing is
//! built. The kit's `tools/check-targets.sh` and every pack's `scripts/check-targets.sh` run it
//! with their settings (tools/README.md, "The targets list").
//!
//! Two gate shapes, which differ in these only:
//! - the kit's part runner (`--runner FILE`): a part is a `case ${PART...}` arm of FILE, its
//!   commands include the runner's own `tests` (nextest, no doc examples), a file it sources is
//!   under `tools/`, and a missing part is named as missing from FILE;
//! - a pack's part scripts (`--part NAME=PATH`, any number, none included): a part is a script,
//!   a file it sources is under `scripts/` or `tools/`, and a missing part is named as missing
//!   from PARTS.
//!
//! Everything else is read one way in both: a command's `--exclude`, `--no-default-features`
//! and a root manifest (`--manifest-path Cargo.toml`: the root package, or the workspace's
//! members) are read; a dependency's `default-features = false` is kept; a doc attribute
//! (`doc = ...`) that ends on its line with no code fence and no included file is not a doc
//! example; of the fence tags that start `should_`, only rustdoc's own
//! ([`EXPECTED_FAILURE_TAG`]) leaves a block one rustdoc runs; a feature row may be
//! `excluded: REASON`; and an extra manifest may be `PATH?PACKAGE` (a crate a release cut leaves
//! out: when PATH is missing, PACKAGE's rows are set aside).
//!
//! Output: `check-targets: landing mode L (1: pending rows are findings)`, the template's md5
//! line when `--template` is given, each finding as `check-targets: KIND: WHAT` and a summary
//! line. Exit 0 clean, 1 findings, 2 no targets list.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::py;
use crate::{Ctx, Fail, Report, ERROR, OK, USAGE};

/// Whether the test-only plant `name` is installed (`MPC_TOOLS_PLANT=name`; tools/tests/full.sh,
/// PART=plants): in the tools binary's own unit tests only, never in a build.
#[cfg(test)]
fn planted(name: &str) -> bool {
    std::env::var("MPC_TOOLS_PLANT").as_deref() == Ok(name)
}

/// Outside the unit tests: nothing is planted.
#[cfg(not(test))]
#[inline]
fn planted(_: &str) -> bool {
    false
}

/// `mpc-tools targets`'s arguments.
#[derive(clap::Args, Debug)]
pub struct Args {
    /// The repo's root
    pub root: PathBuf,
    /// The targets list, from the root (tools/targets.txt, scripts/targets.txt)
    #[arg(long, value_name = "PATH", required_unless_present = "first_member")]
    pub rows: Option<String>,
    /// The kit's part runner, from the root: its `case ${PART...}` arms are the parts
    #[arg(long, value_name = "PATH", conflicts_with = "part")]
    pub runner: Option<String>,
    /// A pack's part, NAME=PATH (PATH from the root): PATH's commands are part NAME's
    #[arg(long = "part", value_name = "NAME=PATH")]
    pub part: Vec<String>,
    /// A manifest outside the workspace whose targets count too, from the root (repeatable;
    /// a pack's may be PATH?PACKAGE)
    #[arg(long = "extra", value_name = "PATH")]
    pub extra: Vec<String>,
    /// The package metadata key that makes a crate's bins fuzz targets (none: no such crates)
    #[arg(long, value_name = "KEY")]
    pub fuzz_key: Option<String>,
    /// The landing mode: 1 makes pending rows findings; printed as given (default 0)
    #[arg(long, value_name = "VALUE", allow_hyphen_values = true)]
    pub landing: Option<String>,
    /// Print the md5 line of this shared script (without its EXTRA_MANIFESTS= and PARTS= lines)
    #[arg(long, value_name = "FILE")]
    pub template: Option<PathBuf>,
    /// The self-test whose md5 the md5 line names too (`none` when it isn't a file)
    #[arg(long, value_name = "FILE", requires = "template")]
    pub self_test: Option<PathBuf>,
    /// Print the first workspace member's directory and package name, and nothing else
    #[arg(long, conflicts_with_all = ["rows", "runner", "part", "extra", "template"])]
    pub first_member: bool,
}

const KINDS: [&str; 7] = [
    "lib", "doctest", "bin", "test", "example", "bench", "fuzz-bin",
];
const VALUED: [&str; 26] = [
    "-p",
    "--package",
    "--manifest-path",
    "--features",
    "-F",
    "--test",
    "--bin",
    "--example",
    "--bench",
    "--exclude",
    "--profile",
    "--cargo-profile",
    "-j",
    "--jobs",
    "--target",
    "--target-dir",
    "--color",
    "--message-format",
    "--config",
    "-Z",
    "--partition",
    "--retries",
    "--test-threads",
    "--run-ignored",
    "-E",
    "--filter-expr",
];

/// The fence tag of a doc example that must fail at run time: rustdoc runs it.
pub const EXPECTED_FAILURE_TAG: &str = stringify!(should_panic);

/// Whether a doc example's fence tag leaves it one rustdoc runs. Of the tags that start
/// `should_`, rustdoc knows only its own ([`EXPECTED_FAILURE_TAG`]): the rustdoc book,
/// "Documentation tests", "Attributes" (a block is Rust unless it names `rust` or "something
/// that isn't an attribute"), and rustdoc's `LangString::parse`
/// (src/librustdoc/html/markdown.rs), whose only `should_` arm is that tag while any other
/// unknown token sets `seen_other_tags`, which leaves `rust` false. So `should_fail` is another
/// language, not a doc example.
fn fence_tag_runs(x: &str) -> bool {
    matches!(x, "rust" | "no_run" | "compile_fail" | EXPECTED_FAILURE_TAG)
        || x.starts_with("edition")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// the kit's part runner
    Runner,
    /// a pack's part scripts
    Scripts,
}

pub fn run(a: &Args, ctx: &Ctx) -> Result<Report, Fail> {
    let root = ctx.path(&a.root);
    let root_s = root.to_string_lossy().into_owned();
    if a.first_member {
        return first_member(&root_s, &ctx.cwd.to_string_lossy());
    }
    let mut c = Check::new(a, ctx, root_s)?;
    c.check()
}

// ---- reading -------------------------------------------------------------------------------

fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        b.to_string()
    } else if a.is_empty() || a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

fn dirname(p: &str) -> &str {
    match p.rfind('/') {
        Some(0) => "/",
        Some(i) => {
            let d = &p[..i];
            let t = d.trim_end_matches('/');
            if t.is_empty() {
                "/"
            } else {
                t
            }
        }
        None => "",
    }
}

fn basename(p: &str) -> &str {
    match p.rfind('/') {
        Some(i) => &p[i + 1..],
        None => p,
    }
}

fn read_text(path: &str) -> Result<String, Fail> {
    let bytes = std::fs::read(path).map_err(|e| Fail::io(Path::new(path), e))?;
    let s = String::from_utf8(bytes).map_err(|_| Fail::error(format!("{path}: not UTF-8 text")))?;
    Ok(py::universal_newlines(&s))
}

fn is_file(p: &str) -> bool {
    Path::new(p).is_file()
}

fn is_dir(p: &str) -> bool {
    Path::new(p).is_dir()
}

fn lexists(p: &str) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// Python's sorted `os.listdir`.
fn listdir(p: &str) -> Vec<String> {
    let mut v: Vec<String> = match std::fs::read_dir(p) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort();
    v
}

fn toml_table(text: &str, path: &str) -> Result<toml::Table, Fail> {
    text.parse::<toml::Table>()
        .map_err(|e| Fail::error(format!("{path}: {e}")))
}

/// Python's truth value of a TOML value.
fn truthy(v: &toml::Value) -> bool {
    match v {
        toml::Value::Boolean(b) => *b,
        toml::Value::String(s) => !s.is_empty(),
        toml::Value::Integer(i) => *i != 0,
        toml::Value::Float(f) => *f != 0.0,
        toml::Value::Array(a) => !a.is_empty(),
        toml::Value::Table(t) => !t.is_empty(),
        toml::Value::Datetime(_) => true,
    }
}

fn get_truthy(t: &toml::Table, key: &str, default: bool) -> bool {
    t.get(key).map(truthy).unwrap_or(default)
}

fn str_list(v: Option<&toml::Value>) -> Vec<String> {
    match v {
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|x| match x {
                toml::Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

// ---- glob and fnmatch, as Python's -------------------------------------------------------

fn has_magic(s: &str) -> bool {
    s.contains(['*', '?', '['])
}

/// Python's `fnmatch.fnmatchcase` on a name.
fn fnmatch(name: &[char], pat: &[char]) -> bool {
    if pat.is_empty() {
        return name.is_empty();
    }
    match pat[0] {
        '*' => (0..=name.len()).any(|i| fnmatch(&name[i..], &pat[1..])),
        '?' => !name.is_empty() && fnmatch(&name[1..], &pat[1..]),
        '[' => match set_end(pat) {
            None => !name.is_empty() && name[0] == '[' && fnmatch(&name[1..], &pat[1..]),
            Some(end) => {
                !name.is_empty()
                    && in_set(name[0], &pat[1..end])
                    && fnmatch(&name[1..], &pat[end + 1..])
            }
        },
        c => !name.is_empty() && name[0] == c && fnmatch(&name[1..], &pat[1..]),
    }
}

/// The index of the `]` closing a set opened at pat[0], as fnmatch.translate finds it.
fn set_end(pat: &[char]) -> Option<usize> {
    let mut j = 1;
    if j < pat.len() && pat[j] == '!' {
        j += 1;
    }
    if j < pat.len() && pat[j] == ']' {
        j += 1;
    }
    while j < pat.len() && pat[j] != ']' {
        j += 1;
    }
    (j < pat.len()).then_some(j)
}

fn in_set(c: char, body: &[char]) -> bool {
    let (neg, body) = match body.first() {
        Some('!') => (true, &body[1..]),
        _ => (false, body),
    };
    let mut hit = false;
    let mut i = 0;
    while i < body.len() {
        if i + 2 < body.len() && body[i + 1] == '-' {
            if body[i] <= c && c <= body[i + 2] {
                hit = true;
            }
            i += 3;
        } else {
            if body[i] == c {
                hit = true;
            }
            i += 1;
        }
    }
    hit != neg
}

/// Python's `glob.glob(pathname)` (not recursive), unsorted.
fn glob(pathname: &str) -> Vec<String> {
    if !has_magic(pathname) {
        if pathname.ends_with('/') {
            return if is_dir(pathname) {
                vec![pathname.to_string()]
            } else {
                Vec::new()
            };
        }
        return if lexists(pathname) {
            vec![pathname.to_string()]
        } else {
            Vec::new()
        };
    }
    let (dir, base) = match pathname.rfind('/') {
        Some(i) => {
            let head = &pathname[..i + 1];
            let t = head.trim_end_matches('/');
            (if t.is_empty() { head } else { t }, &pathname[i + 1..])
        }
        None => ("", pathname),
    };
    let dirs: Vec<String> = if dir.is_empty() {
        vec![String::new()]
    } else if dir != pathname && has_magic(dir) {
        glob(dir)
    } else {
        vec![dir.to_string()]
    };
    let mut out = Vec::new();
    for d in dirs {
        let names: Vec<String> = if has_magic(base) {
            let listed = if d.is_empty() { "." } else { d.as_str() };
            if !is_dir(listed) {
                continue;
            }
            let pat: Vec<char> = base.chars().collect();
            let hidden_ok = base.starts_with('.');
            listdir(listed)
                .into_iter()
                .filter(|n| hidden_ok || !n.starts_with('.'))
                .filter(|n| fnmatch(&n.chars().collect::<Vec<_>>(), &pat))
                .collect()
        } else if base.is_empty() {
            if is_dir(&d) {
                vec![String::new()]
            } else {
                Vec::new()
            }
        } else if lexists(&join(&d, base)) {
            vec![base.to_string()]
        } else {
            Vec::new()
        };
        for n in names {
            out.push(if d.is_empty() { n } else { join(&d, &n) });
        }
    }
    out
}

// ---- the packages --------------------------------------------------------------------------

#[derive(Clone)]
struct Target {
    kind: &'static str,
    name: String,
    req: BTreeSet<String>,
    test: bool,
}

struct Pkg {
    name: String,
    dir: String,
    toml: toml::Table,
    member: bool,
    fuzz_bins: bool,
    features: toml::Table,
    targets: Vec<Target>,
}

struct Row {
    line: usize,
    text: String,
    pkg: String,
    kind: String,
    name: String,
    feats: BTreeSet<String>,
    parts: String,
    pending: bool,
}

#[derive(Default, Clone)]
struct Cmd {
    sub: String,
    pkgs: Vec<String>,
    exclude: BTreeSet<String>,
    manifest: Option<String>,
    nodefault: bool,
    feats: BTreeSet<String>,
    all: bool,
    flags: BTreeSet<String>,
    named: BTreeMap<&'static str, BTreeSet<String>>,
    norun: bool,
    list: bool,
}

struct Check {
    shape: Shape,
    root: String,
    cwd: String,
    targets_path: String,
    runner: String,
    parts_spec: Vec<(String, String)>,
    extra: Vec<String>,
    fuzz_key: Option<String>,
    landing_text: String,
    landing: bool,
    template: Option<String>,
    self_test: Option<String>,
    out: Vec<String>,
    members: Vec<String>,
    pkgs: Vec<Pkg>,
    by_name: HashMap<String, usize>,
    by_dir: HashMap<String, String>,
    absent: HashSet<String>,
    parts: HashMap<String, (Vec<Cmd>, Option<String>)>,
}

impl Check {
    fn new(a: &Args, ctx: &Ctx, root: String) -> Result<Check, Fail> {
        let shape = if a.runner.is_some() {
            Shape::Runner
        } else {
            Shape::Scripts
        };
        let mut parts_spec = Vec::new();
        for p in &a.part {
            match p.split_once('=') {
                Some((n, path)) => parts_spec.push((n.to_string(), path.to_string())),
                None => return Err(Fail::usage(format!("--part {p}: want NAME=PATH"))),
            }
        }
        let landing_text = a.landing.clone().unwrap_or_else(|| "0".to_string());
        Ok(Check {
            shape,
            root,
            cwd: ctx.cwd.to_string_lossy().into_owned(),
            targets_path: a.rows.clone().unwrap_or_default(),
            runner: a.runner.clone().unwrap_or_default(),
            parts_spec,
            extra: a
                .extra
                .iter()
                .flat_map(|e| py::split(e))
                .map(str::to_string)
                .collect(),
            fuzz_key: a.fuzz_key.clone().filter(|k| !k.is_empty()),
            landing: landing_text == "1",
            landing_text,
            template: a
                .template
                .as_ref()
                .map(|p| ctx.path(p).to_string_lossy().into_owned()),
            self_test: a
                .self_test
                .as_ref()
                .map(|p| ctx.path(p).to_string_lossy().into_owned()),
            out: Vec::new(),
            members: Vec::new(),
            pkgs: Vec::new(),
            by_name: HashMap::new(),
            by_dir: HashMap::new(),
            absent: HashSet::new(),
            parts: HashMap::new(),
        })
    }

    fn finding(&mut self, kind: &str, what: String) {
        self.out.push(format!("check-targets: {kind}: {what}"));
    }

    fn at(&self, p: &str) -> String {
        join(&self.root, p)
    }

    fn rd(&self, p: &str) -> Result<String, Fail> {
        read_text(&self.at(p))
    }

    fn exists(&self, p: &str) -> bool {
        is_file(&self.at(p))
    }

    fn pkg(&self, name: &str) -> Option<&Pkg> {
        self.by_name.get(name).map(|&i| &self.pkgs[i])
    }

    fn check(&mut self) -> Result<Report, Fail> {
        let mut head = vec![format!(
            "check-targets: landing mode {} (1: pending rows are findings)",
            self.landing_text
        )];
        if let Some(t) = &self.template {
            let st = self.self_test.clone();
            head.push(md5_line(t, st.as_deref())?);
        }
        self.load_packages()?;
        if !self.exists(&self.targets_path.clone()) {
            let mut r = Report::new(USAGE, lines(&head), serde_json::Value::Null);
            r.notices
                .push(format!("check-targets: no {}", self.targets_path));
            return Ok(r);
        }
        let rows = self.read_rows()?;
        self.read_parts()?;
        self.new_and_stale(&rows);
        self.selection(&rows)?;
        self.ignores(&rows)?;
        let pending: Vec<&Row> = rows.iter().filter(|r| r.pending).collect();
        if self.landing {
            let tp = self.targets_path.clone();
            for r in &pending {
                self.finding("pending", format!("{tp}:{}: {}", r.line, r.text));
            }
        }
        let ntargets: usize = self.pkgs.iter().map(|p| p.targets.len()).sum();
        let mut text = head;
        text.extend(self.out.iter().cloned());
        let code = if self.out.is_empty() {
            text.push(format!(
                "check-targets: clean ({ntargets} targets, {} rows, {} pending)",
                rows.len(),
                pending.len()
            ));
            OK
        } else {
            text.push(format!(
                "check-targets: {} findings ({ntargets} targets, {} rows, {} pending)",
                self.out.len(),
                rows.len(),
                pending.len()
            ));
            ERROR
        };
        let json = serde_json::json!({
            "findings": self.out,
            "targets": ntargets,
            "rows": rows.len(),
            "pending": pending.len(),
        });
        Ok(Report::new(code, lines(&text), json))
    }

    // ---- packages and their targets ----------------------------------------------------

    fn load_packages(&mut self) -> Result<(), Fail> {
        let root_toml = toml_table(&self.rd("Cargo.toml")?, "Cargo.toml")?;
        if let Some(toml::Value::Table(ws)) = root_toml.get("workspace") {
            if let Some(toml::Value::Array(ms)) = ws.get("members") {
                for m in ms {
                    let pat = match m {
                        toml::Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    let mut found: Vec<String> = glob(&join(&self.root, &pat))
                        .into_iter()
                        .map(|p| py::relpath(&p, &self.root, &self.cwd))
                        .collect();
                    found.sort();
                    self.members.extend(found);
                }
            }
        }
        for m in self.members.clone() {
            self.load(&m, true)?;
        }
        for e in self.extra.clone() {
            let (m, cut) = match e.split_once('?') {
                Some((m, c)) => (m.to_string(), c.to_string()),
                None => (e.clone(), String::new()),
            };
            if self.exists(&m) {
                let d = dirname(&m);
                self.load(if d.is_empty() { "." } else { d }, false)?;
            } else if !cut.is_empty() {
                self.absent.insert(cut);
            } else {
                self.finding(
                    "format",
                    format!("EXTRA_MANIFESTS names {m}, which is missing"),
                );
            }
        }
        for i in 0..self.pkgs.len() {
            let t = self.discover(&self.pkgs[i]);
            self.pkgs[i].targets = t;
        }
        Ok(())
    }

    fn load(&mut self, d: &str, member: bool) -> Result<(), Fail> {
        let mpath = if d != "." {
            join(d, "Cargo.toml")
        } else {
            "Cargo.toml".to_string()
        };
        let t = toml_table(&self.rd(&mpath)?, &mpath)?;
        let pk = match t.get("package") {
            Some(toml::Value::Table(pk)) => pk.clone(),
            _ => return Err(Fail::error(format!("{mpath}: no [package]"))),
        };
        let name = match pk.get("name") {
            Some(toml::Value::String(s)) => s.clone(),
            _ => return Err(Fail::error(format!("{mpath}: no package name"))),
        };
        let fuzz_bins = match &self.fuzz_key {
            Some(k) => match pk.get("metadata") {
                Some(toml::Value::Table(md)) => md.get(k.as_str()).map(truthy).unwrap_or(false),
                _ => false,
            },
            None => false,
        };
        let features = match t.get("features") {
            Some(toml::Value::Table(f)) => f.clone(),
            _ => toml::Table::new(),
        };
        let dir = py::normpath(d);
        let p = Pkg {
            name: name.clone(),
            dir: dir.clone(),
            toml: t,
            member,
            fuzz_bins,
            features,
            targets: Vec::new(),
        };
        match self.by_name.get(&name) {
            Some(&i) => self.pkgs[i] = p,
            None => {
                self.by_name.insert(name.clone(), self.pkgs.len());
                self.pkgs.push(p);
            }
        }
        self.by_dir.insert(dir, name);
        Ok(())
    }

    fn files(&self, d: &str, sub: &str) -> Vec<(String, String)> {
        let base = join(&self.at(d), sub);
        if !is_dir(&base) {
            return Vec::new();
        }
        let mut r = Vec::new();
        for e in listdir(&base) {
            if e.ends_with(".rs") && is_file(&join(&base, &e)) {
                let stem: String = {
                    let cs: Vec<char> = e.chars().collect();
                    cs[..cs.len() - 3].iter().collect()
                };
                r.push((stem, join(sub, &e)));
            } else if is_file(&join(&join(&base, &e), "main.rs")) {
                r.push((e.clone(), join(&join(sub, &e), "main.rs")));
            }
        }
        r
    }

    fn discover(&self, p: &Pkg) -> Vec<Target> {
        let t = &p.toml;
        let d = p.dir.as_str();
        let pk = match t.get("package") {
            Some(toml::Value::Table(pk)) => pk,
            _ => unreachable!("loaded packages have a [package]"),
        };
        let mut tg = Vec::new();
        let lib = t.get("lib");
        if lib.is_some() || self.exists(&join(d, "src/lib.rs")) {
            let empty = toml::Table::new();
            let lib = match lib {
                Some(toml::Value::Table(l)) => l,
                _ => &empty,
            };
            let name = match lib.get("name") {
                Some(toml::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => p.name.replace('-', "_"),
            };
            tg.push(Target {
                kind: "lib",
                name: name.clone(),
                req: BTreeSet::new(),
                test: get_truthy(lib, "test", true),
            });
            if get_truthy(lib, "doctest", true) {
                tg.push(Target {
                    kind: "doctest",
                    name,
                    req: BTreeSet::new(),
                    test: true,
                });
            }
        }
        let pkname = p.name.clone();
        let mut bin_autos = Vec::new();
        if self.exists(&join(d, "src/main.rs")) {
            bin_autos.push((pkname.clone(), "src/main.rs".to_string()));
        }
        bin_autos.extend(self.files(d, "src/bin"));
        let bin_default = |n: &str| {
            if n == pkname {
                "src/main.rs".to_string()
            } else {
                format!("src/bin/{n}.rs")
            }
        };
        let bk = if p.fuzz_bins { "fuzz-bin" } else { "bin" };
        section(
            &mut tg,
            t,
            pk,
            bk,
            "bin",
            "autobins",
            bin_autos,
            true,
            &bin_default,
        );
        section(
            &mut tg,
            t,
            pk,
            "test",
            "test",
            "autotests",
            self.files(d, "tests"),
            true,
            &|n| format!("tests/{n}.rs"),
        );
        section(
            &mut tg,
            t,
            pk,
            "example",
            "example",
            "autoexamples",
            self.files(d, "examples"),
            false,
            &|n| format!("examples/{n}.rs"),
        );
        section(
            &mut tg,
            t,
            pk,
            "bench",
            "bench",
            "autobenches",
            self.files(d, "benches"),
            false,
            &|n| format!("benches/{n}.rs"),
        );
        tg
    }

    // ---- the rows ---------------------------------------------------------------------

    fn read_rows(&mut self) -> Result<Vec<Row>, Fail> {
        let tp = self.targets_path.clone();
        let text = self.rd(&tp)?;
        let mut rows = Vec::new();
        let mut keys: HashMap<(String, String, String, BTreeSet<String>), usize> = HashMap::new();
        for (i0, line) in text.split('\n').enumerate() {
            let i = i0 + 1;
            let s = py::strip(line);
            if s.is_empty() || s.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = s.split('|').collect();
            let kind_ok =
                f.len() == 5 && (KINDS.contains(&f[1]) || f[1] == "feature" || f[1] == "ignore");
            if f.len() != 5 || !kind_ok || f[0].is_empty() || f[2].is_empty() || f[4].is_empty() {
                self.finding("format", format!("{tp}:{i}: {s}"));
                continue;
            }
            let feats: Vec<&str> = f[3].split(',').filter(|x| !x.is_empty()).collect();
            let set: BTreeSet<String> = feats.iter().map(|x| x.to_string()).collect();
            let sorted: Vec<&str> = set.iter().map(String::as_str).collect();
            if feats != sorted {
                self.finding(
                    "format",
                    format!("{tp}:{i}: features not sorted or repeated: {s}"),
                );
            }
            let r = Row {
                line: i,
                text: s.to_string(),
                pkg: f[0].to_string(),
                kind: f[1].to_string(),
                name: f[2].to_string(),
                feats: set.clone(),
                parts: f[4].to_string(),
                pending: f[4].contains("pending ruling"),
            };
            let k = (r.pkg.clone(), r.kind.clone(), r.name.clone(), set);
            if let Some(first) = keys.get(&k) {
                self.finding(
                    "format",
                    format!(
                        "{tp}:{i}: a second row for {}|{}|{}|{} (first at line {first})",
                        f[0], f[1], f[2], f[3]
                    ),
                );
                continue;
            }
            keys.insert(k, i);
            if !self.absent.contains(&r.pkg) {
                rows.push(r);
            }
        }
        Ok(rows)
    }

    // ---- the parts' commands ----------------------------------------------------------

    fn read_parts(&mut self) -> Result<(), Fail> {
        match self.shape {
            Shape::Runner => {
                let runner = self.runner.clone();
                let arms = if self.exists(&runner) {
                    parse_arms(&self.rd(&runner)?)
                } else {
                    Vec::new()
                };
                for (n, ls) in arms {
                    let c = self.commands(&ls)?;
                    self.parts.insert(n, c);
                }
            }
            Shape::Scripts => {
                for (n, path) in self.parts_spec.clone() {
                    if self.exists(&path) {
                        let text = self.rd(&path)?;
                        let ls: Vec<String> = text.split('\n').map(str::to_string).collect();
                        let c = self.commands(&ls)?;
                        self.parts.insert(n, c);
                    } else {
                        self.finding(
                            "format",
                            format!("PARTS names {path} (part {n}), which is missing"),
                        );
                    }
                }
            }
        }
        Ok(())
    }

    fn commands(&self, lines: &[String]) -> Result<(Vec<Cmd>, Option<String>), Fail> {
        let keep = |l: &&String| !py::strip(l).starts_with('#');
        let base: String = lines
            .iter()
            .filter(keep)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        let mut text = base.clone();
        let dirs: &[&str] = match self.shape {
            Shape::Runner => &["tools/"],
            Shape::Scripts => &["scripts/", "tools/"],
        };
        for src in sourced(&base, dirs) {
            if !self.exists(&src) {
                return Ok((
                    Vec::new(),
                    Some(format!("it sources {src}, which is missing")),
                ));
            }
            let body = self.rd(&src)?;
            let kept: Vec<&str> = body
                .split('\n')
                .filter(|l| !py::strip(l).starts_with('#'))
                .collect();
            text.push('\n');
            text.push_str(&kept.join("\n"));
        }
        let text = text.replace("\\\n", " ");
        let mut env: Vec<(String, String)> = Vec::new();
        for (name, pat) in test_lists(&text) {
            let mut fs = glob(&join(&self.root, py::strip(&pat)));
            fs.sort();
            let val = fs
                .iter()
                .map(|x| {
                    let b: Vec<char> = basename(x).chars().collect();
                    let stem: String = b[..b.len().saturating_sub(3)].iter().collect();
                    format!("--test {stem}")
                })
                .collect::<Vec<_>>()
                .join(" ");
            match env.iter_mut().find(|(k, _)| *k == name) {
                Some(e) => e.1 = val,
                None => env.push((name, val)),
            }
        }
        let mut cmds = Vec::new();
        let mut err: Option<String> = None;
        for m in find_cmds(&text, self.shape == Shape::Runner) {
            let sub = collapse_ws(m.sub.as_deref().unwrap_or("tests"));
            let rest = &text[m.end..];
            let args_raw = &rest[..cut_at(rest)];
            let mut args = args_raw.to_string();
            for (v, val) in &env {
                args = subst_var(&args, v, val);
            }
            let group1 = &text[m.start..m.end];
            if args.contains('$') {
                if err.is_none() {
                    err = Some(format!(
                        "a command it can't read: {group1}{}",
                        py::rstrip(&args)
                    ));
                }
                continue;
            }
            let toks = match shlex(&args) {
                Ok(t) => t,
                Err(e) => {
                    if err.is_none() {
                        err = Some(format!(
                            "a command it can't read ({e}): {group1}{}",
                            py::rstrip(&args)
                        ));
                    }
                    continue;
                }
            };
            cmds.push(self.parse_cmd(sub, toks));
        }
        Ok((cmds, err))
    }

    fn parse_cmd(&self, sub: String, mut toks: Vec<String>) -> Cmd {
        let mut c = Cmd {
            sub,
            ..Cmd::default()
        };
        for k in ["test", "bin", "example", "bench"] {
            c.named.insert(k, BTreeSet::new());
        }
        let mut k = 0;
        let mut harness = false;
        while k < toks.len() {
            let a = toks[k].clone();
            if harness {
                if a == "--list" {
                    c.list = true;
                }
                k += 1;
                continue;
            }
            if a == "--" {
                harness = true;
            } else if let Some((name, v)) = a.split_once('=').filter(|(n, _)| VALUED.contains(n)) {
                let (name, v) = (name.to_string(), v.to_string());
                toks.splice(k..k + 1, [name, v]);
                continue;
            } else if VALUED.contains(&a.as_str()) {
                let v = toks.get(k + 1).cloned().unwrap_or_default();
                k += 1;
                match a.as_str() {
                    "-p" | "--package" => c.pkgs.push(v),
                    "--exclude" => {
                        c.exclude.insert(v);
                    }
                    "--manifest-path" => {
                        let d = dirname(&v);
                        c.manifest = Some(py::normpath(if d.is_empty() { "." } else { d }));
                    }
                    "--features" | "-F" => {
                        for x in v.split([' ', ',']) {
                            if !x.is_empty() {
                                c.feats.insert(x.to_string());
                            }
                        }
                    }
                    _ => {
                        if let Some(set) = a.get(2..).and_then(|n| c.named.get_mut(n)) {
                            set.insert(v);
                        }
                    }
                }
            } else if a == "--all-features" {
                c.all = true;
            } else if a == "--no-default-features" {
                c.nodefault = true;
            } else if a == "--no-run" {
                c.norun = true;
            } else if matches!(
                a.as_str(),
                "--lib"
                    | "--doc"
                    | "--bins"
                    | "--tests"
                    | "--examples"
                    | "--benches"
                    | "--all-targets"
            ) {
                c.flags.insert(a[2..].to_string());
            }
            k += 1;
        }
        c
    }

    fn selected(&self, c: &Cmd) -> Vec<String> {
        if !c.pkgs.is_empty() {
            return c
                .pkgs
                .iter()
                .filter(|p| self.by_name.contains_key(*p))
                .cloned()
                .collect();
        }
        if let Some(m) = c.manifest.as_ref().filter(|m| *m != ".") {
            return self.by_dir.get(m).cloned().into_iter().collect();
        }
        if c.sub == "fuzz build" {
            return self
                .pkgs
                .iter()
                .filter(|p| p.fuzz_bins)
                .map(|p| p.name.clone())
                .collect();
        }
        if c.manifest.as_deref() == Some(".")
            && self.by_dir.contains_key(".")
            && self.members.is_empty()
        {
            return vec![self.by_dir["."].clone()];
        }
        self.pkgs
            .iter()
            .filter(|p| p.member && !c.exclude.contains(&p.name))
            .map(|p| p.name.clone())
            .collect()
    }

    fn is_test_sub(&self, sub: &str) -> bool {
        sub == "test" || sub == "nextest run" || (self.shape == Shape::Runner && sub == "tests")
    }

    fn runs(&self, c: &Cmd) -> bool {
        self.is_test_sub(&c.sub) && !c.norun && !c.list
    }

    fn testish(&self, c: &Cmd) -> bool {
        self.is_test_sub(&c.sub)
            || c.flags.contains("tests")
            || c.flags.contains("all-targets")
            || ["test", "bench", "example"]
                .iter()
                .any(|x| !c.named[x].is_empty())
    }

    /// (package, key, features, default-features, optional) for each workspace dependency
    fn dep_edges(&self, p: &Pkg, dev: bool) -> Vec<(String, String, Vec<String>, bool, bool)> {
        let t = &p.toml;
        let empty = toml::Table::new();
        let tab = |t: &toml::Table, k: &str| -> toml::Table {
            match t.get(k) {
                Some(toml::Value::Table(x)) => x.clone(),
                _ => empty.clone(),
            }
        };
        let mut tables = vec![tab(t, "dependencies"), tab(t, "build-dependencies")];
        if dev {
            tables.push(tab(t, "dev-dependencies"));
        }
        if let Some(toml::Value::Table(targets)) = t.get("target") {
            for (_, tt) in targets {
                if let toml::Value::Table(tt) = tt {
                    tables.push(tab(tt, "dependencies"));
                    tables.push(tab(tt, "build-dependencies"));
                    if dev {
                        tables.push(tab(tt, "dev-dependencies"));
                    }
                } else {
                    tables.push(empty.clone());
                    tables.push(empty.clone());
                }
            }
        }
        let mut r = Vec::new();
        for tb in &tables {
            for (key, spec) in tb {
                let spec = match spec {
                    toml::Value::Table(s) if s.contains_key("path") => s,
                    _ => continue,
                };
                let path = match spec.get("path") {
                    Some(toml::Value::String(s)) => s.clone(),
                    Some(other) => other.to_string(),
                    None => continue,
                };
                let d = py::normpath(&join(&p.dir, &path));
                if let Some(n) = self.by_dir.get(&d) {
                    r.push((
                        n.clone(),
                        key.clone(),
                        str_list(spec.get("features")),
                        get_truthy(spec, "default-features", true),
                        get_truthy(spec, "optional", false),
                    ));
                }
            }
        }
        r
    }

    fn has_feature(&self, pkg: &str, f: &str) -> bool {
        self.pkg(pkg)
            .map(|p| p.features.contains_key(f))
            .unwrap_or(false)
    }

    fn activate(
        &self,
        name: &str,
        dev: bool,
        default: bool,
        seen: &mut HashSet<(String, bool, bool)>,
        work: &mut Vec<(String, String)>,
    ) {
        if !seen.insert((name.to_string(), dev, default)) {
            return;
        }
        let p = match self.pkg(name) {
            Some(p) => p,
            None => return,
        };
        if default && p.features.contains_key("default") {
            work.push((name.to_string(), "default".to_string()));
        }
        for (dn, _key, fs, dflt, opt) in self.dep_edges(p, dev) {
            if opt {
                continue;
            }
            self.activate(&dn, false, dflt, seen, work);
            work.extend(fs.iter().map(|f| (dn.clone(), f.clone())));
        }
    }

    fn keyed(&self, p: &str, key: &str) -> Option<String> {
        let pk = self.pkg(p)?;
        self.dep_edges(pk, true)
            .into_iter()
            .find(|e| e.1 == key)
            .map(|e| e.0)
    }

    /// every (package, feature) a command turns on
    fn enabled(&self, c: &Cmd) -> HashSet<(String, String)> {
        let mut on = HashSet::new();
        let mut seen = HashSet::new();
        let mut work: Vec<(String, String)> = Vec::new();
        for name in self.selected(c) {
            self.activate(&name, self.testish(c), !c.nodefault, &mut seen, &mut work);
            let p = match self.pkg(&name) {
                Some(p) => p,
                None => continue,
            };
            let req: Vec<String> = if c.all {
                p.features.keys().cloned().collect()
            } else {
                c.feats.iter().cloned().collect()
            };
            for f in req {
                match f.split_once('/') {
                    Some((dp, ff)) => {
                        if self.by_name.contains_key(dp) {
                            work.push((dp.to_string(), ff.to_string()));
                        }
                    }
                    None => work.push((name.clone(), f)),
                }
            }
        }
        while let Some((p, f)) = work.pop() {
            if on.contains(&(p.clone(), f.clone())) || !self.has_feature(&p, &f) {
                continue;
            }
            on.insert((p.clone(), f.clone()));
            let items = str_list(self.pkg(&p).and_then(|pk| pk.features.get(&f)));
            for item in items {
                if item.starts_with("dep:") {
                    continue;
                }
                match item.split_once('/') {
                    Some((dk, ff)) => {
                        if let Some(dn) = self
                            .keyed(&p, dk.trim_end_matches('?'))
                            .filter(|d| !d.is_empty())
                        {
                            self.activate(&dn, false, true, &mut seen, &mut work);
                            work.push((dn, ff.to_string()));
                        }
                    }
                    None => work.push((p.clone(), item)),
                }
            }
        }
        on
    }

    /// what command c does with target t of package p: Some("run" | "build") or None
    fn picks(
        &self,
        c: &Cmd,
        p: &Pkg,
        t: &Target,
        on: &HashSet<(String, String)>,
    ) -> Option<&'static str> {
        if !t.req.is_empty()
            && !t
                .req
                .iter()
                .all(|f| on.contains(&(p.name.clone(), f.clone())))
        {
            return None;
        }
        let fl = &c.flags;
        let explicit = !fl.is_empty() || c.named.values().any(|s| !s.is_empty());
        let sub = c.sub.as_str();
        if sub == "fuzz build" {
            return (t.kind == "fuzz-bin").then_some("build");
        }
        if t.kind == "doctest" {
            if sub == "test" && (fl.contains("doc") || !explicit) {
                return Some(if c.norun || c.list { "build" } else { "run" });
            }
            return None;
        }
        if fl.contains("doc") {
            return None;
        }
        let tk = match t.kind {
            "lib" => "lib",
            "bin" | "fuzz-bin" => "bin",
            "test" => "test",
            "example" => "example",
            _ => "bench",
        };
        let named = tk != "lib" && c.named[tk].contains(&t.name);
        let hit = if explicit {
            (tk == "lib" && fl.contains("lib"))
                || (tk == "bin" && fl.contains("bins"))
                || ((tk == "example" || tk == "bench") && fl.contains(&format!("{tk}s")))
                || fl.contains("all-targets")
                || (fl.contains("tests") && t.test)
                || named
        } else if self.is_test_sub(sub) {
            matches!(tk, "lib" | "bin" | "test" | "example") || (tk == "bench" && t.test)
        } else {
            tk == "lib" || tk == "bin"
        };
        if !hit {
            return None;
        }
        // cargo runs a test or bench target a command names (`--test NAME`, `--bench NAME`),
        // whatever its `test` flag says: the flag only keeps it out of an unnamed `cargo test`
        let by_name =
            named && matches!(tk, "test" | "bench") && !planted("named-test-false-as-build");
        if self.runs(c) && (t.test || by_name) {
            return Some("run");
        }
        Some("build")
    }

    /// runnable doc-comment code blocks in the package's src
    fn doc_examples(&self, p: &Pkg) -> Result<usize, Fail> {
        let mut n = 0;
        let mut files = Vec::new();
        walk_all(&join(&self.at(&p.dir), "src"), &mut files);
        for f in files {
            if !f.ends_with(".rs") {
                continue;
            }
            let text = read_text(&f)?;
            let mut block = false;
            for l in text.split_inclusive('\n') {
                if has_doc_attr(l) {
                    let t = py::strip(l);
                    if !t.ends_with(']') || t.contains("```") || t.contains("include_str") {
                        n += 1;
                    }
                }
                let s = match doc_comment(l) {
                    Some(s) => py::strip(s),
                    None => {
                        block = false;
                        continue;
                    }
                };
                if let Some(rest) = s.strip_prefix("```") {
                    if !block {
                        let runs = rest
                            .split(',')
                            .map(py::strip)
                            .filter(|x| !x.is_empty())
                            .all(fence_tag_runs);
                        if runs {
                            n += 1;
                        }
                        block = true;
                    } else {
                        block = false;
                    }
                }
            }
        }
        Ok(n)
    }

    // ---- (a) new, (b) stale -------------------------------------------------------------

    fn new_and_stale(&mut self, rows: &[Row]) {
        let have: HashSet<(String, String, String)> = rows
            .iter()
            .map(|r| (r.pkg.clone(), r.kind.clone(), r.name.clone()))
            .collect();
        let mut real: BTreeSet<(String, String, String)> = BTreeSet::new();
        for p in &self.pkgs {
            for t in &p.targets {
                real.insert((p.name.clone(), t.kind.to_string(), t.name.clone()));
            }
            for f in p.features.keys() {
                real.insert((p.name.clone(), "feature".to_string(), f.clone()));
            }
        }
        let tp = self.targets_path.clone();
        let new: Vec<_> = real
            .iter()
            .filter(|k| !have.contains(*k))
            .cloned()
            .collect();
        for k in new {
            self.finding("new", format!("{}|{}|{} (no row in {tp})", k.0, k.1, k.2));
        }
        for r in rows {
            if r.kind != "ignore"
                && !real.contains(&(r.pkg.clone(), r.kind.clone(), r.name.clone()))
            {
                self.finding(
                    "stale",
                    format!("{tp}:{}: {} (no such {})", r.line, r.text, r.kind),
                );
            }
        }
    }

    // ---- (c) unselected, (d) feature --------------------------------------------------

    fn part_cmds(&mut self, r: &Row, name: &str) -> Option<Vec<Cmd>> {
        match self.parts.get(name) {
            Some((c, _)) => Some(c.clone()),
            None => {
                let whence = match self.shape {
                    Shape::Runner => self.runner.clone(),
                    Shape::Scripts => "PARTS".to_string(),
                };
                let tp = self.targets_path.clone();
                self.finding(
                    "unselected",
                    format!("{tp}:{}: {} (no part {name} in {whence})", r.line, r.text),
                );
                None
            }
        }
    }

    fn miss(&mut self, r: &Row, name: &str, kind: &str, what: String) {
        let tp = self.targets_path.clone();
        match self.parts[name].1.clone() {
            Some(err) => self.finding(
                "unreadable",
                format!("{tp}:{}: {} (part {name}: {err})", r.line, r.text),
            ),
            None => self.finding(kind, format!("{tp}:{}: {} ({what})", r.line, r.text)),
        }
    }

    fn selection(&mut self, rows: &[Row]) -> Result<(), Fail> {
        for r in rows {
            let k = r.kind.as_str();
            if k == "ignore" || !self.by_name.contains_key(&r.pkg) {
                continue;
            }
            if k == "feature" {
                let skip = r.parts.starts_with("product:")
                    || r.parts.starts_with("excluded:")
                    || r.pending;
                if skip {
                    continue;
                }
                let names = part_names(&r.parts);
                if names.is_empty() {
                    let tp = self.targets_path.clone();
                    self.finding(
                        "feature",
                        format!("{tp}:{}: {} (no part enables it)", r.line, r.text),
                    );
                }
                for n in names {
                    if let Some(cmds) = self.part_cmds(r, &n) {
                        let key = (r.pkg.clone(), r.name.clone());
                        if !cmds.iter().any(|c| self.enabled(c).contains(&key)) {
                            self.miss(r, &n, "feature", format!("part {n} doesn't enable it"));
                        }
                    }
                }
                continue;
            }
            let pi = self.by_name[&r.pkg];
            let t = match self.pkgs[pi]
                .targets
                .iter()
                .find(|t| t.kind == k && t.name == r.name)
            {
                Some(t) => t.clone(),
                None => continue,
            };
            let spec = r.parts.clone();
            if spec.starts_with("excluded:") {
                if k == "doctest" {
                    let n = self.doc_examples(&self.pkgs[pi])?;
                    if n > 0 {
                        let tp = self.targets_path.clone();
                        self.finding(
                            "unselected",
                            format!(
                                "{tp}:{}: {} (excluded, but {}'s docs have {n} doc examples)",
                                r.line, r.text, r.pkg
                            ),
                        );
                    }
                }
                continue;
            }
            let (names, want): (Vec<String>, &[&str]) = match spec.strip_prefix("built-only:") {
                Some(rest) => (
                    vec![py::strip(rest.split_once(':').map(|x| x.0).unwrap_or(rest)).to_string()],
                    &["build", "run"],
                ),
                None => (part_names(&spec), &["run"]),
            };
            for n in names {
                let cmds = match self.part_cmds(r, &n) {
                    Some(c) => c,
                    None => continue,
                };
                let mut ok = false;
                for c in &cmds {
                    let norm: BTreeSet<String> = if c.all {
                        ["all".to_string()].into_iter().collect()
                    } else {
                        c.feats.clone()
                    };
                    if norm != r.feats || !self.selected(c).contains(&r.pkg) {
                        continue;
                    }
                    let on = self.enabled(c);
                    if let Some(x) = self.picks(c, &self.pkgs[pi], &t, &on) {
                        if want.contains(&x) {
                            ok = true;
                            break;
                        }
                    }
                }
                if !ok {
                    let how = if want.len() == 2 { "build" } else { "run" };
                    let feats = if r.feats.is_empty() {
                        "no features".to_string()
                    } else {
                        r.feats.iter().cloned().collect::<Vec<_>>().join(",")
                    };
                    self.miss(
                        r,
                        &n,
                        "unselected",
                        format!("part {n} doesn't {how} it with {feats}"),
                    );
                }
            }
        }
        Ok(())
    }

    // ---- (e) ignore ---------------------------------------------------------------------

    fn names_test(&self, path: &str, fname: &str) -> Result<bool, Fail> {
        let path = path.trim_end_matches(['.', ',', ';', ':', ')']);
        if !self.exists(path) {
            return Ok(false);
        }
        Ok(word_in(&self.rd(path)?, fname, true))
    }

    fn ignores(&mut self, rows: &[Row]) -> Result<(), Fail> {
        let tp = self.targets_path.clone();
        let mut pending_ignores: Vec<((String, String), usize)> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            if r.kind == "ignore" {
                let key = (r.pkg.clone(), r.name.clone());
                match pending_ignores.iter_mut().find(|(k, _)| *k == key) {
                    Some(e) => e.1 = i,
                    None => pending_ignores.push((key, i)),
                }
            }
        }
        for r in rows {
            if r.kind == "ignore" && !r.pending {
                self.finding(
                    "format",
                    format!(
                        "{tp}:{}: {} (an ignore row is a pending ruling only)",
                        r.line, r.text
                    ),
                );
            }
        }
        let mut seen: HashSet<(String, String)> = HashSet::new();
        for pi in 0..self.pkgs.len() {
            let pdir = self.at(&self.pkgs[pi].dir);
            let pname = self.pkgs[pi].name.clone();
            let pd = self.pkgs[pi].dir.clone();
            let mut files = Vec::new();
            walk_sorted(&pdir, ".", &mut files);
            for (rel_dp, f) in files {
                if !f.ends_with(".rs") {
                    continue;
                }
                let rel = py::normpath(&join(&rel_dp, &f));
                let text = read_text(&join(&join(&pdir, &rel_dp), &f))?;
                let lines: Vec<&str> = text.split('\n').collect();
                for (i, l) in lines.iter().enumerate() {
                    let s = py::strip(l);
                    if !(s.starts_with("#[ignore")
                        || (s.starts_with("#[cfg_attr") && word_in(s, "ignore", false)))
                    {
                        continue;
                    }
                    let reason = ignore_reason(s);
                    let name = lines[i + 1..lines.len().min(i + 12)]
                        .iter()
                        .find_map(|x| fn_name(x));
                    let wher = format!("{pd}/{rel}:{}", i + 1);
                    let name = match name {
                        Some(n) if reason.is_some() || s == "#[ignore]" => n,
                        _ => {
                            self.finding(
                                "ignore",
                                format!("{wher}: an #[ignore] this check can't read: {s}"),
                            );
                            continue;
                        }
                    };
                    let reason = reason.unwrap_or_default();
                    let key = (pname.clone(), format!("{rel}::{name}"));
                    seen.insert(key.clone());
                    let mut ok = false;
                    for x in scripts_in(&reason).into_iter().chain(run_by_name(&reason)) {
                        if self.names_test(&x, &name)? {
                            ok = true;
                            break;
                        }
                    }
                    let pr = pending_ignores.iter().find(|(k, _)| *k == key).map(|e| e.1);
                    match (ok, pr) {
                        (true, Some(ri)) => {
                            self.finding(
                                "stale",
                                format!(
                                    "{tp}:{}: {} (its #[ignore] names its runner now)",
                                    rows[ri].line, rows[ri].text
                                ),
                            );
                        }
                        (false, None) => {
                            let why = if reason.is_empty() {
                                "no reason".to_string()
                            } else {
                                reason.clone()
                            };
                            self.finding("ignore", format!("{wher}: {name}: the reason names no runner that names it ({why})"));
                        }
                        _ => {}
                    }
                }
            }
        }
        for (key, ri) in &pending_ignores {
            if !seen.contains(key) {
                self.finding(
                    "stale",
                    format!(
                        "{tp}:{}: {} (no such #[ignore])",
                        rows[*ri].line, rows[*ri].text
                    ),
                );
            }
        }
        Ok(())
    }
}

fn lines(v: &[String]) -> String {
    let mut s = String::new();
    for l in v {
        s.push_str(l);
        s.push('\n');
    }
    s
}

#[allow(clippy::too_many_arguments)]
fn section(
    tg: &mut Vec<Target>,
    t: &toml::Table,
    pk: &toml::Table,
    kind: &'static str,
    key: &str,
    auto_key: &str,
    autos: Vec<(String, String)>,
    deftest: bool,
    default_path: &dyn Fn(&str) -> String,
) {
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(toml::Value::Array(expl)) = t.get(key) {
        for e in expl {
            let e = match e {
                toml::Value::Table(e) => e,
                _ => continue,
            };
            let name = match e.get("name") {
                Some(toml::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => continue,
            };
            let path = match e.get("path") {
                Some(toml::Value::String(s)) if !s.is_empty() => s.clone(),
                _ => default_path(&name),
            };
            seen.insert(name.clone());
            seen.insert(py::normpath(&path));
            let req: BTreeSet<String> = str_list(e.get("required-features")).into_iter().collect();
            tg.push(Target {
                kind,
                name,
                req,
                test: get_truthy(e, "test", deftest),
            });
        }
    }
    if get_truthy(pk, auto_key, true) {
        for (n, path) in autos {
            if !seen.contains(&n) && !seen.contains(&py::normpath(&path)) {
                tg.push(Target {
                    kind,
                    name: n,
                    req: BTreeSet::new(),
                    test: deftest,
                });
            }
        }
    }
}

fn part_names(spec: &str) -> Vec<String> {
    spec.split(',')
        .map(py::strip)
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// The arms of a part runner's `case ${PART...}`: (name, lines), in order.
fn parse_arms(text: &str) -> Vec<(String, Vec<String>)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let start = lines.iter().position(|l| {
        let t = l.trim_start_matches(py::is_space);
        t.starts_with("case ${PART")
    });
    let mut arms: Vec<(String, Vec<String>)> = Vec::new();
    fn put(arms: &mut Vec<(String, Vec<String>)>, name: String, cur: Vec<String>) {
        match arms.iter_mut().find(|a| a.0 == name) {
            Some(a) => a.1 = cur,
            None => arms.push((name, cur)),
        }
    }
    let start = match start {
        Some(s) => s,
        None => return arms,
    };
    let mut name: Option<String> = None;
    let mut cur: Vec<String> = Vec::new();
    for l in &lines[start + 1..] {
        match &name {
            None => {
                let t = l.trim_start_matches(py::is_space);
                if t.starts_with("esac") && !t[4..].chars().next().map(is_word).unwrap_or(false) {
                    break;
                }
                if let Some((n, rest)) = arm_head(l) {
                    if !py::strip(l).starts_with('#') {
                        if py::rstrip(&rest).ends_with(";;") {
                            put(&mut arms, n, vec![rest]);
                        } else {
                            name = Some(n);
                            cur = vec![rest];
                        }
                    }
                }
            }
            Some(n) => {
                cur.push(l.to_string());
                if py::rstrip(l).ends_with(";;") && !py::strip(l).starts_with('#') {
                    put(&mut arms, n.clone(), std::mem::take(&mut cur));
                    name = None;
                }
            }
        }
    }
    arms
}

/// `\s+([a-z0-9][a-z0-9-]*)\)\s?(.*)$` matched at a line's start
fn arm_head(l: &str) -> Option<(String, String)> {
    let t = l.trim_start_matches(py::is_space);
    if t.len() == l.len() {
        return None;
    }
    let n: String = t
        .chars()
        .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
        .collect();
    if n.is_empty() || n.starts_with('-') {
        return None;
    }
    let after = &t[n.len()..];
    let rest = after.strip_prefix(')')?;
    let rest = match rest.chars().next() {
        Some(c) if py::is_space(c) => &rest[c.len_utf8()..],
        _ => rest,
    };
    Some((n, rest.to_string()))
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '.' | '-')
}

/// The longest prefix of a path-character run that ends in `.sh` after one character or more.
fn sh_path(run: &str) -> Option<usize> {
    let mut end = run.len();
    while end >= 4 {
        if run[..end].ends_with(".sh") {
            return Some(end);
        }
        end -= 1;
        while !run.is_char_boundary(end) {
            end -= 1;
        }
    }
    None
}

fn run_len(s: &str) -> usize {
    s.char_indices()
        .find(|(_, c)| !path_char(*c))
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// The files a part's text sources: `(?:^|\s)\.\s+(DIR[path chars]+\.sh)`
fn sourced(text: &str, dirs: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i <= text.len() {
        if !text.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let mut tries: Vec<usize> = Vec::new();
        if i == 0 {
            tries.push(0);
        }
        if let Some(c) = text[i..].chars().next() {
            if py::is_space(c) {
                tries.push(i + c.len_utf8());
            }
        }
        let mut hit = None;
        for j in tries {
            if !text[j..].starts_with('.') {
                continue;
            }
            let k = j + 1;
            let ws = text[k..]
                .chars()
                .take_while(|c| py::is_space(*c))
                .map(char::len_utf8)
                .sum::<usize>();
            if ws == 0 {
                continue;
            }
            let p = k + ws;
            for d in dirs {
                if text[p..].starts_with(d) {
                    let rs = p + d.len();
                    let run = &text[rs..rs + run_len(&text[rs..])];
                    if let Some(e) = sh_path(run) {
                        hit = Some((text[p..rs + e].to_string(), rs + e));
                        break;
                    }
                }
            }
            if hit.is_some() {
                break;
            }
        }
        match hit {
            Some((m, end)) => {
                out.push(m);
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

/// `NAME=$(for f in GLOB; do printf ' --test %s' "$(basename "$f" .rs)"; done)`: (NAME, GLOB)
fn test_lists(text: &str) -> Vec<(String, String)> {
    const MID: &str = "=$(for f in ";
    const TAIL: &str = "; do printf ' --test %s' \"$(basename \"$f\" .rs)\"; done)";
    let mut out = Vec::new();
    let mut i = 0;
    let b = text.as_bytes();
    while i < b.len() {
        if !b[i].is_ascii_uppercase() {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && (b[j].is_ascii_uppercase() || b[j].is_ascii_digit() || b[j] == b'_') {
            j += 1;
        }
        let name = &text[i..j];
        if text[j..].starts_with(MID) {
            let g0 = j + MID.len();
            if let Some(semi) = text[g0..].find(';') {
                if semi > 0 && text[g0 + semi..].starts_with(TAIL) {
                    out.push((name.to_string(), text[g0..g0 + semi].to_string()));
                    i = g0 + semi + TAIL.len();
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

struct CmdMatch {
    start: usize,
    end: usize,
    sub: Option<String>,
}

const SUBS: [&[&str]; 6] = [
    &["test"],
    &["nextest", "run"],
    &["build"],
    &["check"],
    &["clippy"],
    &["fuzz", "build"],
];

fn ws_len(s: &str) -> usize {
    s.chars()
        .take_while(|c| py::is_space(*c))
        .map(char::len_utf8)
        .sum()
}

/// One cargo subcommand at `s`'s start, followed by whitespace: its length.
fn sub_at(s: &str) -> Option<usize> {
    for words in SUBS {
        let mut p = 0;
        let mut ok = true;
        for (wi, w) in words.iter().enumerate() {
            if wi > 0 {
                let n = ws_len(&s[p..]);
                if n == 0 {
                    ok = false;
                    break;
                }
                p += n;
            }
            if !s[p..].starts_with(w) {
                ok = false;
                break;
            }
            p += w.len();
        }
        if ok && s[p..].chars().next().map(py::is_space).unwrap_or(false) {
            return Some(p);
        }
    }
    None
}

/// The cargo commands (and, for the part runner, its `tests`) in a part's text.
fn find_cmds(text: &str, runner: bool) -> Vec<CmdMatch> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut prev: Option<char> = None;
    while i < text.len() {
        let c = text[i..].chars().next().unwrap();
        let behind_ok = match prev {
            None => true,
            Some(p) => py::is_space(p) || matches!(p, ';' | '&' | '|' | '(' | '\'' | '"'),
        };
        if behind_ok {
            if let Some(m) = cmd_at(text, i, runner) {
                prev = text[..m.end].chars().next_back();
                i = m.end;
                out.push(m);
                continue;
            }
        }
        prev = Some(c);
        i += c.len_utf8();
    }
    out
}

fn cmd_at(text: &str, i: usize, runner: bool) -> Option<CmdMatch> {
    let s = &text[i..];
    if let Some(after) = s.strip_prefix("cargo") {
        let n = ws_len(after);
        if n > 0 {
            let mut p = 5 + n;
            if s[p..].starts_with('+') {
                let nonspace: usize = s[p + 1..]
                    .chars()
                    .take_while(|c| !py::is_space(*c))
                    .map(char::len_utf8)
                    .sum();
                if nonspace > 0 {
                    let w = ws_len(&s[p + 1 + nonspace..]);
                    if w > 0 {
                        p += 1 + nonspace + w;
                    }
                }
            }
            if let Some(len) = sub_at(&s[p..]) {
                return Some(CmdMatch {
                    start: i,
                    end: i + p + len,
                    sub: Some(s[p..p + len].to_string()),
                });
            }
        }
    }
    if runner && s.starts_with("tests") && s[5..].chars().next().map(py::is_space).unwrap_or(false)
    {
        return Some(CmdMatch {
            start: i,
            end: i + 5,
            sub: None,
        });
    }
    None
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for c in s.chars() {
        if py::is_space(c) {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}

/// Where a command's arguments end: a newline, `&&`, `|`, `;`, a quote or `)`.
fn cut_at(rest: &str) -> usize {
    let b = rest.as_bytes();
    for (i, &c) in b.iter().enumerate() {
        match c {
            b'\n' | b';' | b'|' | b'\'' | b'"' | b')' => return i,
            b'&' if b.get(i + 1) == Some(&b'&') => return i,
            _ => {}
        }
    }
    rest.len()
}

/// `re.sub(r"\$\{?V\}?(?![A-Za-z0-9_])", val, args)`
fn subst_var(args: &str, v: &str, val: &str) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < args.len() {
        if args[i..].starts_with('$') {
            let mut j = i + 1;
            if args[j..].starts_with('{') {
                j += 1;
            }
            if args[j..].starts_with(v) {
                let k = j + v.len();
                let next = args[k..].chars().next();
                let end = if next == Some('}')
                    && !args[k + 1..]
                        .chars()
                        .next()
                        .map(is_ascii_word)
                        .unwrap_or(false)
                {
                    Some(k + 1)
                } else if !next.map(is_ascii_word).unwrap_or(false) {
                    Some(k)
                } else {
                    None
                };
                if let Some(e) = end {
                    out.push_str(val);
                    i = e;
                    continue;
                }
            }
        }
        let c = args[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Python's `shlex.split` (POSIX mode, no comments), its two errors as Python words them.
fn shlex(s: &str) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                if in_word {
                    out.push(std::mem::take(&mut cur));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match it.next() {
                        None => return Err("No closing quotation"),
                        Some('\'') => break,
                        Some(x) => cur.push(x),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match it.next() {
                        None => return Err("No closing quotation"),
                        Some('"') => break,
                        Some('\\') => {
                            let x = it.next().ok_or("No escaped character")?;
                            if !matches!(x, '\\' | '"') {
                                cur.push('\\');
                            }
                            cur.push(x);
                        }
                        Some(x) => cur.push(x),
                    }
                }
            }
            '\\' => {
                in_word = true;
                cur.push(it.next().ok_or("No escaped character")?);
            }
            x => {
                in_word = true;
                cur.push(x);
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    Ok(out)
}

/// `#!?\[doc\s*=` anywhere in the line
fn has_doc_attr(l: &str) -> bool {
    let mut from = 0;
    while let Some(i) = l[from..].find('#') {
        let s = &l[from + i + 1..];
        let s = s.strip_prefix('!').unwrap_or(s);
        if let Some(rest) = s.strip_prefix("[doc") {
            if rest.trim_start_matches(py::is_space).starts_with('=') {
                return true;
            }
        }
        from += i + 1;
    }
    false
}

/// `\s*//[/!]\s?(.*)$` matched at the line's start (a line keeps its `\n`): the text after.
fn doc_comment(l: &str) -> Option<&str> {
    let t = l.trim_start_matches(py::is_space);
    let rest = t.strip_prefix("//")?;
    let rest = rest.strip_prefix('/').or_else(|| rest.strip_prefix('!'))?;
    let body = rest.strip_suffix('\n').unwrap_or(rest);
    // `.` stops at a newline: one inside the line (none here) would end the match early
    Some(match body.find('\n') {
        Some(i) => &body[..i],
        None => body,
    })
}

/// The reason of `#[ignore = "..."]` (the whole stripped line): `#\[ignore\s*=\s*"(.*)"\]\s*$`
fn ignore_reason(s: &str) -> Option<String> {
    let rest = s.strip_prefix("#[ignore")?;
    let rest = rest.trim_start_matches(py::is_space).strip_prefix('=')?;
    let rest = rest.trim_start_matches(py::is_space).strip_prefix('"')?;
    let body = rest.trim_end_matches(py::is_space).strip_suffix("\"]")?;
    if body.contains('\n') {
        return None;
    }
    Some(body.to_string())
}

/// `\s*(?:pub\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)` at a line's start
fn fn_name(l: &str) -> Option<String> {
    let t = l.trim_start_matches(py::is_space);
    let after_word = |s: &str, w: &str| -> Option<usize> {
        let r = s.strip_prefix(w)?;
        let n = ws_len(r);
        (n > 0).then_some(w.len() + n)
    };
    let mut starts = Vec::new();
    if let Some(n) = after_word(t, "pub") {
        let s = &t[n..];
        if let Some(m) = after_word(s, "async") {
            starts.push(n + m);
        }
        starts.push(n);
    }
    if let Some(m) = after_word(t, "async") {
        starts.push(m);
    }
    starts.push(0);
    for s in starts {
        if let Some(n) = after_word(&t[s..], "fn") {
            let name: String = t[s + n..]
                .chars()
                .take_while(|c| is_ascii_word(*c))
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// WORD anywhere in text with no word character on either side: ASCII ones
/// (`(?<![A-Za-z0-9_])WORD(?![A-Za-z0-9_])`), or Unicode ones (`\bWORD\b`, WORD all word
/// characters)
fn word_in(text: &str, w: &str, ascii: bool) -> bool {
    let wc = |c: char| if ascii { is_ascii_word(c) } else { is_word(c) };
    let mut from = 0;
    while let Some(i) = text[from..].find(w) {
        let s = from + i;
        let before = text[..s].chars().next_back();
        let after = text[s + w.len()..].chars().next();
        if !before.map(wc).unwrap_or(false) && !after.map(wc).unwrap_or(false) {
            return true;
        }
        from = s + w.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    false
}

/// `(?:tools|scripts)/[path chars]+\.sh`, every match
fn scripts_in(reason: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < reason.len() {
        if !reason.is_char_boundary(i) {
            i += 1;
            continue;
        }
        let mut hit = None;
        for d in ["tools/", "scripts/"] {
            if reason[i..].starts_with(d) {
                let rs = i + d.len();
                let run = &reason[rs..rs + run_len(&reason[rs..])];
                if let Some(e) = sh_path(run) {
                    hit = Some(rs + e);
                    break;
                }
            }
        }
        match hit {
            Some(end) => {
                out.push(reason[i..end].to_string());
                i = end;
            }
            None => i += 1,
        }
    }
    out
}

/// `run by name: ([path chars]+)`, every match
fn run_by_name(reason: &str) -> Vec<String> {
    const P: &str = "run by name: ";
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = reason[from..].find(P) {
        let s = from + i + P.len();
        let n = run_len(&reason[s..]);
        if n > 0 {
            out.push(reason[s..s + n].to_string());
            from = s + n;
        } else {
            from = from + i + 1;
        }
    }
    out
}

/// Every file under `dir`, at any depth (os.walk's order doesn't matter to its caller).
fn walk_all(dir: &str, out: &mut Vec<String>) {
    for e in listdir(dir) {
        let p = join(dir, &e);
        let meta = std::fs::symlink_metadata(&p);
        if is_dir(&p) {
            if meta.map(|m| !m.file_type().is_symlink()).unwrap_or(false) {
                walk_all(&p, out);
            }
        } else {
            out.push(p);
        }
    }
}

/// os.walk top-down with each folder's subfolders sorted and pruned (no `target`, no folder
/// holding a Cargo.toml) and its files sorted: (the folder relative to the top, file name).
fn walk_sorted(top: &str, rel: &str, out: &mut Vec<(String, String)>) {
    let dir = if rel == "." {
        top.to_string()
    } else {
        join(top, rel)
    };
    let mut dirs = Vec::new();
    for e in listdir(&dir) {
        let p = join(&dir, &e);
        if is_dir(&p) {
            if e != "target" && !is_file(&join(&p, "Cargo.toml")) {
                dirs.push(e);
            }
        } else {
            out.push((rel.to_string(), e));
        }
    }
    for d in dirs {
        let p = join(&dir, &d);
        let link = std::fs::symlink_metadata(&p)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(true);
        if !link {
            let r = if rel == "." { d } else { join(rel, &d) };
            walk_sorted(top, &r, out);
        }
    }
}

// ---- the md5 line ------------------------------------------------------------------------

fn md5_of_text(path: &str, drop: &[&str]) -> Result<String, Fail> {
    let text = read_text(path)?;
    let kept: Vec<&str> = text
        .split('\n')
        .filter(|l| !drop.iter().any(|d| l.starts_with(d)))
        .collect();
    Ok(md5_hex(kept.join("\n").as_bytes()))
}

fn md5_line(template: &str, self_test: Option<&str>) -> Result<String, Fail> {
    let t = md5_of_text(template, &["EXTRA_MANIFESTS=", "PARTS="])?;
    let s = match self_test {
        Some(p) if is_file(p) => md5_of_text(p, &[])?,
        _ => "none".to_string(),
    };
    Ok(format!(
        "check-targets: template md5 {t}, self-test md5 {s}"
    ))
}

/// MD5 (RFC 1321) as hex.
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) =
        (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f2 = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f2.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    [a0, b0, c0, d0]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ---- the first member ----------------------------------------------------------------------

fn first_member(root: &str, cwd: &str) -> Result<Report, Fail> {
    let t = toml_table(&read_text(&join(root, "Cargo.toml"))?, "Cargo.toml")?;
    let first = match t
        .get("workspace")
        .and_then(|w| w.get("members"))
        .and_then(|m| m.get(0))
    {
        Some(toml::Value::String(s)) => s.clone(),
        _ => return Err(Fail::error("Cargo.toml: no workspace member")),
    };
    let mut found = glob(&join(root, &first));
    found.sort();
    let d = found
        .first()
        .ok_or_else(|| Fail::error(format!("no directory matches the member {first}")))?;
    let mt = toml_table(&read_text(&join(d, "Cargo.toml"))?, "Cargo.toml")?;
    let name = match mt.get("package").and_then(|p| p.get("name")) {
        Some(toml::Value::String(s)) => s.clone(),
        _ => return Err(Fail::error(format!("{d}/Cargo.toml: no package name"))),
    };
    let rel = py::relpath(d, root, cwd);
    Ok(Report::new(
        OK,
        format!("{rel} {name}\n"),
        serde_json::json!({ "dir": rel, "package": name }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_tags_rustdoc_runs() {
        assert!(fence_tag_runs(EXPECTED_FAILURE_TAG));
        assert!(fence_tag_runs("edition2021"));
        assert!(!fence_tag_runs("ignore"));
        assert!(!fence_tag_runs("text"));
        assert!(!fence_tag_runs("should_x"));
    }

    #[test]
    fn md5_known_values() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            ),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    #[test]
    fn fnmatch_sets() {
        let m = |n: &str, p: &str| {
            fnmatch(
                &n.chars().collect::<Vec<_>>(),
                &p.chars().collect::<Vec<_>>(),
            )
        };
        assert!(m("abc", "a*"));
        assert!(m("abc", "a?c"));
        assert!(m("abc", "[a-c]bc"));
        assert!(!m("abc", "[!a]bc"));
        assert!(m("[x", "[x"));
        assert!(m("]", "[]]"));
    }

    #[test]
    fn sourced_files() {
        assert_eq!(
            sourced(". tools/a.sh.sh x", &["tools/"]),
            vec!["tools/a.sh.sh"]
        );
        assert_eq!(
            sourced("x . scripts/b.sh\n. tools/c.sh", &["scripts/", "tools/"]),
            vec!["scripts/b.sh", "tools/c.sh"]
        );
        assert!(sourced("x. tools/a.sh", &["tools/"]).is_empty());
    }

    #[test]
    fn commands_found() {
        let m = find_cmds(
            "cargo +nightly test -q\n(cargo  nextest\trun x)\ntests -p a\ncargo testx\n",
            true,
        );
        let subs: Vec<Option<String>> = m.iter().map(|c| c.sub.clone()).collect();
        assert_eq!(
            subs,
            vec![Some("test".into()), Some("nextest\trun".into()), None]
        );
    }

    // ---- a target a command names: cargo runs it, whatever its `test` flag says ----------

    /// A pack of one package `pk-a` (a lib with no doc examples, and `extra`: its other target
    /// tables), its gate part `check` (these commands) and its rows (the lib's and these): the
    /// targets check's exit and output.
    fn pack(tag: &str, extra: &str, cmds: &str, rows: &str) -> (i32, String) {
        let dir = std::env::temp_dir().join(format!(
            "mpc-tools-targets-named-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.join("root");
        let put = |p: &str, text: &str| {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().expect("a parent")).expect("a folder");
            std::fs::write(f, text).expect("a file");
        };
        put("Cargo.toml", "[workspace]\nmembers = [\"crates/a\"]\n");
        put(
            "crates/a/Cargo.toml",
            &format!(
                "[package]\nname = \"pk-a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n{extra}"
            ),
        );
        put("crates/a/src/lib.rs", "pub fn a() {}\n");
        if extra.contains("[[test]]") {
            put("crates/a/tests/m.rs", "#[test]\nfn m() {}\n");
        }
        if extra.contains("[[bench]]") {
            put("crates/a/benches/b.rs", "fn main() {}\n");
        }
        put(
            "scripts/check.sh",
            &format!("#!/bin/sh\nset -eu\ncargo test -q --locked -p pk-a --lib\n{cmds}"),
        );
        put(
            "scripts/targets.txt",
            &format!("pk-a|lib|pk_a||check\npk-a|doctest|pk_a||excluded: no doc examples\n{rows}"),
        );
        let ctx = Ctx {
            stdin: Some(Vec::new()),
            env: BTreeMap::new(),
            cwd: dir.clone(),
        };
        let args = [
            "mpc-tools",
            "targets",
            "root",
            "--rows",
            "scripts/targets.txt",
            "--part",
            "check=scripts/check.sh",
        ];
        let out = crate::run(args, &ctx);
        let _ = std::fs::remove_dir_all(&dir);
        (out.code, String::from_utf8_lossy(&out.stdout).into_owned())
    }

    const TEST_FALSE: &str = "[[test]]\nname = \"m\"\npath = \"tests/m.rs\"\ntest = false\n";

    #[test]
    fn a_test_false_target_named_by_test_is_run() {
        let (code, out) = pack(
            "test",
            TEST_FALSE,
            "cargo test -q --locked -p pk-a --test m\n",
            "pk-a|test|m||check\n",
        );
        assert!(
            out.contains("check-targets: clean ") && code == 0,
            "a test = false target named by --test is run (exit {code}):\n{out}"
        );
    }

    #[test]
    fn a_test_false_target_under_an_unnamed_cargo_test_is_built() {
        let (code, out) = pack(
            "unnamed",
            TEST_FALSE,
            "cargo test -q --locked -p pk-a\n",
            "pk-a|test|m||built-only:check: test = false, not run by an unnamed cargo test\n",
        );
        assert!(
            out.contains("check-targets: clean ") && code == 0,
            "a test = false target under an unnamed cargo test is built (exit {code}):\n{out}"
        );
        let (code, out) = pack(
            "unnamed-run",
            TEST_FALSE,
            "cargo test -q --locked -p pk-a\n",
            "pk-a|test|m||check\n",
        );
        assert!(
            out.contains(
                "unselected: scripts/targets.txt:3: pk-a|test|m||check (part check doesn't run it"
            ) && code == 1,
            "and is not run there (exit {code}):\n{out}"
        );
    }

    #[test]
    fn a_bench_false_target_named_by_bench_is_run() {
        let (code, out) = pack(
            "bench",
            "[[bench]]\nname = \"b\"\npath = \"benches/b.rs\"\nbench = false\n",
            "cargo test -q --locked -p pk-a --bench b\n",
            "pk-a|bench|b||check\n",
        );
        assert!(
            out.contains("check-targets: clean ") && code == 0,
            "a bench target (bench = false, test off by default) named by --bench is run (exit {code}):\n{out}"
        );
    }
}

//! `quint`: guards against Quint -> TLA+ export bugs (tools/quint/lint.sh, tools/undo/job.sh).
//!
//! Apalache's TLA+ printer hoists the LET that binds a lambda argument (Quint `foldl`, `select`,
//! set `fold`, `range`, any user operator called with a lambda) to wrap the whole call, without
//! parentheses. When that call is the right operand of an infix operator and something follows
//! it, the LET body swallows what follows: `a == l.foldl(..) and c` exports as
//! `a = LET L IN Fold(..) /\ c`, which SANY reads as `a = (Fold(..) /\ c)`.
//!
//! - `quint lint FILE.qnt...`: runs `quint parse` and flags every such expression (no Java).
//! - `quint export-check FILE.qnt MODULE...`: compiles MODULE (an instance with every constant
//!   bound) to the JSON IR and to TLA+, reads both back through Apalache's parser and compares
//!   every definition, after normalising what the printer may change without changing meaning
//!   (the associative nesting of /\ and \/, `::` in names, `_` binders, `x' := e` in init).
//!
//! Exit codes, as the old tools and their callers (tools/undo/job.sh retries a tool error,
//! never a finding): 0 clean, 1 findings, 2 a tool error (Quint, Java or Apalache failed) or
//! bad usage. Quint and Java are commands, split as a shell would: `--quint`/`$QUINT` (default
//! `quint`, e.g. `npx quint`), `--java`/`$JAVA` (default `java`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use regex::Regex;
use serde_json::{json, Map, Value};

use crate::py::{normpath, relpath, repr_str, shlex_split, splitlines, strip};
use crate::pyjson::dumps_sorted;
use crate::{Ctx, Fail, Report};

/// Exit code: a definition differs, or the lint found an expression.
const FINDINGS: i32 = 1;
/// Exit code: Quint, Java or Apalache failed.
const TOOL_ERROR: i32 = 2;

#[derive(clap::Subcommand)]
pub enum Cmd {
    /// Flag every expression the TLA+ printer would emit as a swallowing `LET ... IN`
    Lint(LintArgs),
    /// Compare each definition of a module's TLA+ export with the Quint IR
    ExportCheck(ExportArgs),
}

#[derive(clap::Args)]
pub struct LintArgs {
    /// The Quint command (default: $QUINT, else `quint`)
    #[arg(long, value_name = "CMD")]
    quint: Option<String>,
    /// Definitions not to check, comma-separated (may repeat)
    #[arg(long, value_name = "A,B")]
    allow: Vec<String>,
    /// The .qnt files
    #[arg(required = true)]
    files: Vec<String>,
}

#[derive(clap::Args)]
pub struct ExportArgs {
    /// The Quint command (default: $QUINT, else `quint`)
    #[arg(long, value_name = "CMD")]
    quint: Option<String>,
    /// Apalache's jar (default: $APALACHE_JAR, else the newest one `quint verify` downloaded)
    #[arg(long, value_name = "JAR")]
    apalache_jar: Option<String>,
    /// The java command (default: $JAVA, else `java`); -Xss32m is added
    #[arg(long, value_name = "CMD")]
    java: Option<String>,
    /// Keep the intermediate files (.qnt.json, .tla, parsed IR) in this folder
    #[arg(long, value_name = "DIR")]
    keep: Option<String>,
    /// Definitions to report reachability for (default: the invariants, steps and init)
    #[arg(long, value_name = "A,B")]
    roots: Option<String>,
    /// The init action; the printer writes its `x' := e` as `x = e`
    #[arg(long, value_name = "NAME", default_value = "init")]
    init: String,
    /// Check exactly these invariants (default: every nullary boolean val/def)
    #[arg(long, value_name = "A,B")]
    invariants: Option<String>,
    /// Reach exactly these actions (default: every nullary action but init)
    #[arg(long, value_name = "A,B")]
    steps: Option<String>,
    /// Print only the per-module verdict and the differing definitions
    #[arg(long)]
    quiet: bool,
    /// The .qnt file, then the modules to check
    #[arg(required = true, num_args = 2.., value_name = "FILE.qnt MODULE")]
    pos: Vec<String>,
}

pub fn run(cmd: &Cmd, ctx: &Ctx) -> Result<Report, Fail> {
    match cmd {
        Cmd::Lint(a) => lint(a, ctx),
        Cmd::ExportCheck(a) => export_check(a, ctx),
    }
}

fn list(s: &str) -> Vec<String> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

fn command(
    flag: &Option<String>,
    var: &str,
    default: &str,
    ctx: &Ctx,
) -> Result<Vec<String>, Fail> {
    let text = match flag {
        Some(s) => s.clone(),
        None => ctx.var(var).unwrap_or(default).to_string(),
    };
    match shlex_split(&text) {
        Some(v) if !v.is_empty() => Ok(v),
        _ => Err(Fail::usage(format!("not a command: {text:?}"))),
    }
}

fn cwd(ctx: &Ctx) -> String {
    ctx.cwd.to_string_lossy().into_owned()
}

/// Python's `os.path.abspath`.
fn abspath(p: &str, ctx: &Ctx) -> String {
    if p.starts_with('/') {
        normpath(p)
    } else {
        normpath(&format!("{}/{p}", cwd(ctx)))
    }
}

/// Python's `os.path.dirname` of a normalised path.
fn dirname(p: &str) -> String {
    match p.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => p[..i].to_string(),
        None => String::new(),
    }
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// A folder of this run's own under the temp folder ($TMPDIR, as Python's tempfile).
fn temp_dir(prefix: &str, ctx: &Ctx) -> Result<PathBuf, Fail> {
    let base = ctx
        .var("TMPDIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    for n in 0..1000u32 {
        let p = base.join(format!("{prefix}{}_{nanos:x}_{n}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(Fail::io(&p, e)),
        }
    }
    Err(Fail::error(format!(
        "no free temp folder under {}",
        base.display()
    )))
}

/// The last `n` characters of `s`.
fn tail(s: &str, n: usize) -> &str {
    let count = s.chars().count();
    if count <= n {
        return s;
    }
    let skip = count - n;
    let i = s.char_indices().nth(skip).map_or(s.len(), |(i, _)| i);
    &s[i..]
}

fn load_json(p: &Path) -> Result<Value, String> {
    let text = std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_slice(&text).map_err(|e| format!("{}: not JSON: {e}", p.display()))
}

/// `str(x)` of an IR id: a number's digits, a string as it is.
fn key(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Null) | None => "None".to_string(),
        Some(x) => x.to_string(),
    }
}

fn s<'a>(e: &'a Value, k: &str) -> Option<&'a str> {
    e.get(k).and_then(Value::as_str)
}

fn arr<'a>(e: &'a Value, k: &str) -> &'a [Value] {
    e.get(k)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

// ---------------------------------------------------------------- lint

/// TLA+ precedence of the infix operators Quint prints (higher binds tighter).
fn prec(op: &str) -> Option<u8> {
    Some(match op {
        "implies" => 1,
        "iff" => 2,
        "and" | "or" | "actionAll" | "actionAny" => 3,
        "eq" | "neq" | "ilt" | "ilte" | "igt" | "igte" | "in" | "contains" | "subseteq" => 5,
        "union" | "intersect" | "exclude" => 8,
        "iadd" | "imod" => 10,
        "isub" => 11,
        "imul" | "idiv" | "concat" => 13,
        "ipow" => 14,
        _ => return None,
    })
}

fn junction(op: &str) -> &str {
    match op {
        "and" | "actionAll" => "and",
        "or" | "actionAny" => "or",
        x => x,
    }
}

fn show_op(op: &str) -> &str {
    match op {
        "eq" => "==",
        "neq" => "!=",
        "ilt" => "<",
        "ilte" => "<=",
        "igt" => ">",
        "igte" => ">=",
        "iadd" => "+",
        "isub" => "-",
        "imul" => "*",
        "idiv" => "/",
        "imod" => "%",
        "ipow" => "^",
        "actionAll" => "all {}",
        "actionAny" => "any {}",
        x => x,
    }
}

/// Printed as `LET L IN Op(L, ..)` with the LET in front.
const HOIST: [&str; 4] = ["foldl", "fold", "select", "range"];
/// Postfix uses that keep a LET-led base in front: the base is args[0].
const POSTFIX: [&str; 4] = ["nth", "get", "item", "field"];

fn opcode(e: &Value) -> &str {
    s(e, "opcode").unwrap_or("")
}

fn is_app(e: &Value) -> bool {
    s(e, "kind") == Some("app")
}

fn is_infix(e: &Value) -> bool {
    is_app(e) && prec(opcode(e)).is_some()
}

/// The operands of an infix app in printed order (contains(S, x) prints `x \in S`).
fn printed_operands(app: &Value) -> Vec<&Value> {
    let a = arr(app, "args");
    if opcode(app) == "contains" && a.len() == 2 {
        vec![&a[1], &a[0]]
    } else {
        a.iter().collect()
    }
}

/// Does the printer put parentheses around infix child `c` of infix parent `p`? Every infix
/// child that does not bind strictly tighter, the same operator included; an n-ary `and` is
/// one node, its conjuncts siblings.
fn parenthesised(c: &Value, p: &Value) -> bool {
    if !is_infix(c) {
        return false;
    }
    prec(opcode(c)) <= prec(opcode(p))
}

fn describe(e: &Value) -> String {
    if !is_app(e) {
        return s(e, "kind").unwrap_or("?").to_string();
    }
    let op = opcode(e);
    let infix = prec(op).is_some();
    if POSTFIX.contains(&op) || infix {
        let inner = if infix {
            printed_operands(e).first().copied()
        } else {
            arr(e, "args").first()
        };
        let inner = inner.map_or_else(|| "?".to_string(), describe);
        return format!("{op} on {inner}");
    }
    format!("{op}(...)")
}

struct Linter<'a> {
    table: &'a Map<String, Value>,
    smap: &'a Map<String, Value>,
    index: &'a Map<String, Value>,
    here: String,
    findings: Vec<String>,
}

type Stack<'a> = Vec<(&'a Value, Option<usize>)>;

impl<'a> Linter<'a> {
    fn user_op(&self, e: &Value) -> bool {
        self.table
            .get(&key(e.get("id")))
            .is_some_and(|t| s(t, "kind") == Some("def"))
    }

    fn let_led(&self, e: &Value) -> bool {
        if !is_app(e) {
            return false;
        }
        let op = opcode(e);
        if HOIST.contains(&op) {
            return true;
        }
        let args = arr(e, "args");
        if self.user_op(e) && args.iter().any(|a| s(a, "kind") == Some("lambda")) {
            return true;
        }
        if POSTFIX.contains(&op) && !args.is_empty() {
            return self.let_led(&args[0]);
        }
        if prec(op).is_some() {
            return match printed_operands(e).first() {
                Some(first) => self.let_led(first) && !parenthesised(first, e),
                None => false,
            };
        }
        false
    }

    fn place(&self, e: &Value) -> String {
        let m = self.smap.get(&key(e.get("id")));
        let m = match m.and_then(Value::as_array) {
            Some(m) if !m.is_empty() => m,
            _ => return "?:?:?".to_string(),
        };
        let file = self
            .index
            .get(&key(m.first()))
            .and_then(Value::as_str)
            .unwrap_or("?");
        let path = relpath(file, &self.here, &self.here);
        let at = |k: &str| {
            m.get(1)
                .and_then(|x| x.get(k))
                .and_then(Value::as_i64)
                .map_or_else(|| "?".to_string(), |n| (n + 1).to_string())
        };
        format!("{path}:{}:{}", at("line"), at("col"))
    }

    fn walk(&mut self, e: &'a Value, stack: &mut Stack<'a>, defname: &str) {
        match s(e, "kind") {
            Some("app") => {
                if is_infix(e) {
                    let ops = printed_operands(e);
                    for (i, r) in ops.iter().enumerate().skip(1) {
                        if self.let_led(r) && !parenthesised(r, e) {
                            self.check(e, i, r, stack, defname);
                        }
                    }
                    for (i, a) in ops.into_iter().enumerate() {
                        stack.push((e, Some(i)));
                        self.walk(a, stack, defname);
                        stack.pop();
                    }
                } else {
                    for a in arr(e, "args") {
                        stack.push((e, None));
                        self.walk(a, stack, defname);
                        stack.pop();
                    }
                }
            }
            Some("lambda") => {
                if let Some(x) = e.get("expr") {
                    stack.push((e, None));
                    self.walk(x, stack, defname);
                    stack.pop();
                }
            }
            Some("let") => {
                for x in [e.get("opdef").and_then(|d| d.get("expr")), e.get("expr")]
                    .into_iter()
                    .flatten()
                {
                    stack.push((e, None));
                    self.walk(x, stack, defname);
                    stack.pop();
                }
            }
            _ => {}
        }
    }

    /// `r` (LET-led) is printed operand `i` > 0 of infix `p`: does anything follow it?
    fn check(&mut self, p: &'a Value, i: usize, r: &Value, stack: &Stack<'a>, defname: &str) {
        let nops = printed_operands(p).len();
        let mut crossed = vec![opcode(p).to_string()];
        let mut follows: Option<String> = None;
        if i < nops - 1 {
            follows = Some(opcode(p).to_string());
        } else {
            let mut child = p;
            for (parent, idx) in stack.iter().rev() {
                // a bracket, call, quantifier, IF, LET or lambda: the group closes
                let Some(idx) = idx else { break };
                if !is_app(parent) || !is_infix(parent) {
                    break;
                }
                if parenthesised(child, parent) {
                    break;
                }
                let n = printed_operands(parent).len();
                if *idx < n - 1 {
                    follows = Some(opcode(parent).to_string());
                    break;
                }
                crossed.push(opcode(parent).to_string());
                child = *parent;
            }
        }
        let Some(follows) = follows else { return };
        // harmless: one associative junction all the way (a and F and c)
        let fam: BTreeSet<&str> = crossed
            .iter()
            .chain(std::iter::once(&follows))
            .map(|o| junction(o))
            .collect();
        if fam.len() == 1 && fam.iter().all(|f| *f == "and" || *f == "or") {
            return;
        }
        self.findings.push(format!(
            "{}: {defname}: right operand of `{}` is printed as LET ... IN ({}) and swallows the rest of the enclosing `{}`",
            self.place(r),
            show_op(opcode(p)),
            describe(r),
            show_op(&follows)
        ));
    }
}

/// Runs a command in `dir`: its exit code, stdout and stderr, or why it didn't start.
fn spawn(
    cmd: &[String],
    dir: &str,
    ctx: &Ctx,
    stdout_to: Option<&Path>,
) -> Result<(i32, String, String), String> {
    let mut c = Command::new(&cmd[0]);
    c.args(&cmd[1..])
        .current_dir(dir)
        .envs(&ctx.env)
        .stdin(Stdio::null());
    if let Some(p) = stdout_to {
        let f = std::fs::File::create(p).map_err(|e| format!("{}: {e}", p.display()))?;
        c.stdout(f);
    }
    let out = c
        .output()
        .map_err(|e| format!("can't run {}: {e}", cmd[0]))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

/// One file's findings, or the parse failure's message.
fn lint_file(
    path: &str,
    quint: &[String],
    allow: &BTreeSet<String>,
    ctx: &Ctx,
) -> Result<Vec<String>, String> {
    let tmp = temp_dir("qnt_lint_", ctx).map_err(|f| f.message)?;
    let out = tmp.join("p.json");
    let sm = tmp.join("m.json");
    let abs = abspath(path, ctx);
    let mut cmd = quint.to_vec();
    cmd.push("parse".into());
    cmd.push(format!("--out={}", out.display()));
    cmd.push(format!("--source-map={}", sm.display()));
    cmd.push(abs.clone());
    let res = spawn(&cmd, &dirname(&abs), ctx, None);
    let failed = |o: &str, e: &str| {
        format!(
            "qnt_lint: quint parse failed on {path}:\n{}{}",
            tail(o, 2000),
            tail(e, 2000)
        )
    };
    let docs = match res {
        Err(e) => Err(failed("", &format!("{e}\n"))),
        Ok((code, o, e)) => {
            if code != 0 || !out.exists() {
                Err(failed(&o, &e))
            } else {
                load_json(&out)
                    .and_then(|ir| load_json(&sm).map(|m| (ir, m)))
                    .map_err(|e| format!("qnt_lint: {path}: {e}"))
            }
        }
    };
    let _ = std::fs::remove_dir_all(&tmp);
    let (ir, smap_doc) = docs?;
    let obj = |v: Option<&Value>| v.and_then(Value::as_object).cloned().unwrap_or_default();
    let table = obj(ir.get("table"));
    let smap = obj(smap_doc.get("map"));
    let index = obj(smap_doc.get("sourceIndex"));
    let mut l = Linter {
        table: &table,
        smap: &smap,
        index: &index,
        here: cwd(ctx),
        findings: Vec::new(),
    };
    let mut seen = BTreeSet::new();
    for m in arr(&ir, "modules") {
        for d in arr(m, "declarations") {
            if s(d, "kind") != Some("def") {
                continue;
            }
            let Some(expr) = d.get("expr") else { continue };
            if s(d, "name").is_some_and(|n| allow.contains(n)) {
                continue;
            }
            if !seen.insert(key(d.get("id"))) {
                continue;
            }
            let defname = format!(
                "{}::{}",
                s(m, "name").unwrap_or("None"),
                s(d, "name").unwrap_or("None")
            );
            let mut stack = Vec::new();
            l.walk(expr, &mut stack, &defname);
        }
    }
    // one module's findings can repeat through imports: dedupe, keep order
    let mut uniq: Vec<String> = Vec::new();
    for f in l.findings {
        if !uniq.contains(&f) {
            uniq.push(f);
        }
    }
    Ok(uniq)
}

fn lint(a: &LintArgs, ctx: &Ctx) -> Result<Report, Fail> {
    let quint = command(&a.quint, "QUINT", "quint", ctx)?;
    let allow: BTreeSet<String> = a.allow.iter().flat_map(|x| list(x)).collect();
    let mut text = String::new();
    let mut notices = Vec::new();
    let mut found = Vec::new();
    let (mut bad, mut err) = (0usize, false);
    for f in &a.files {
        match lint_file(f, &quint, &allow, ctx) {
            Err(msg) => {
                notices.push(msg);
                err = true;
            }
            Ok(r) => {
                for line in &r {
                    text.push_str(line);
                    text.push('\n');
                }
                bad += r.len();
                found.extend(r);
            }
        }
    }
    text.push_str(&format!(
        "qnt_lint: {bad} finding(s) in {} file(s){}\n",
        a.files.len(),
        if err { " (and a parse error)" } else { "" }
    ));
    let code = if err {
        TOOL_ERROR
    } else if bad > 0 {
        FINDINGS
    } else {
        0
    };
    let mut r = Report::new(
        code,
        text,
        json!({ "findings": found, "files": a.files.len(), "parse_error": err }),
    );
    r.notices = notices;
    Ok(r)
}

// ---------------------------------------------------------------- export check

/// A normalised definition body.
#[derive(Clone, Debug, PartialEq)]
enum T {
    Decl(Vec<(String, String)>, Box<T>),
    Op(String, Vec<T>),
    Name(String),
    Val(Value, String),
    Param(Value),
    Raw(Value, String),
}

/// A stop with exit 2 and one message: the tool failed.
struct Die(String);

type R<X> = Result<X, Die>;

fn canon_name(n: &str) -> String {
    thread_local! {
        static ID_UNDERSCORE: Regex = Regex::new(r"(^|_)id__(\d+)$").expect("a regex");
    }
    let n = n.replace("::", "_");
    ID_UNDERSCORE.with(|re| re.replace(&n, "${1}__${2}").into_owned())
}

fn strip_ir(x: &Value) -> Value {
    match x {
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(k, _)| *k != "type" && *k != "source")
                .map(|(k, v)| (k.clone(), strip_ir(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(strip_ir).collect()),
        x => x.clone(),
    }
}

/// Normalises one definition body; LET-bound operators go to `lets` (name -> body).
#[derive(Default)]
struct Norm {
    lets: BTreeMap<String, T>,
}

impl Norm {
    fn decl(&mut self, d: &Value) -> T {
        let params = arr(d, "formalParams")
            .iter()
            .map(|p| {
                let arity = p
                    .get("arity")
                    .map_or_else(|| "0".to_string(), |a| key(Some(a)));
                (canon_name(s(p, "name").unwrap_or("")), arity)
            })
            .collect();
        let body = d
            .get("body")
            .map_or(T::Raw(Value::Null, "null".into()), |b| self.expr(b));
        T::Decl(params, Box::new(body))
    }

    fn expr(&mut self, e: &Value) -> T {
        match s(e, "kind") {
            Some("LetInEx") => {
                for d in arr(e, "decls") {
                    let nd = self.decl(d);
                    let dn = canon_name(s(d, "name").unwrap_or(""));
                    if self.lets.get(&dn).is_some_and(|prev| *prev != nd) {
                        // the same LET name bound twice with different bodies (an inner `val`
                        // reused across scopes): keep both under distinct keys
                        let mut i = 2;
                        while self
                            .lets
                            .get(&format!("{dn}#{i}"))
                            .is_some_and(|x| *x != nd)
                        {
                            i += 1;
                        }
                        self.lets.insert(format!("{dn}#{i}"), nd);
                    } else {
                        self.lets.insert(dn, nd);
                    }
                }
                match e.get("body") {
                    Some(b) => self.expr(b),
                    None => T::Raw(Value::Null, "null".into()),
                }
            }
            Some("OperEx") => {
                let op = s(e, "oper").unwrap_or("").to_string();
                let args: Vec<T> = arr(e, "args").iter().map(|a| self.expr(a)).collect();
                if op == "AND" || op == "OR" {
                    let mut flat = Vec::new();
                    for a in args {
                        match a {
                            T::Op(o, inner) if o == op => flat.extend(inner),
                            x => flat.push(x),
                        }
                    }
                    if flat.len() == 1 {
                        return flat.pop().expect("one");
                    }
                    return T::Op(op, flat);
                }
                T::Op(op, args)
            }
            Some("NameEx") => T::Name(canon_name(s(e, "name").unwrap_or(""))),
            Some("ValEx") => {
                let v = e.get("value").unwrap_or(&Value::Null);
                T::Val(
                    v.get("kind").cloned().unwrap_or(Value::Null),
                    dumps_sorted(v.get("value").unwrap_or(&Value::Null)),
                )
            }
            Some("OperParam") => T::Param(e.get("name").cloned().unwrap_or(Value::Null)),
            // anything else: compare it verbatim, minus types and source ids
            _ => T::Raw(
                e.get("kind").cloned().unwrap_or(Value::Null),
                dumps_sorted(&strip_ir(e)),
            ),
        }
    }
}

/// `x' := e` -> `x = e` (how the printer writes init).
fn unprime(t: &T) -> T {
    match t {
        T::Op(op, args) => {
            if op.ends_with(":=") && args.len() == 2 {
                if let T::Op(p, la) = &args[0] {
                    if p == "PRIME" {
                        if let Some(x) = la.first() {
                            return T::Op("EQ".into(), vec![x.clone(), unprime(&args[1])]);
                        }
                    }
                }
            }
            T::Op(op.clone(), args.iter().map(unprime).collect())
        }
        T::Decl(p, b) => T::Decl(p.clone(), Box::new(unprime(b))),
        x => x.clone(),
    }
}

fn names_in(t: &T, acc: &mut BTreeSet<String>) {
    match t {
        T::Name(n) => {
            acc.insert(n.clone());
        }
        T::Op(_, args) => args.iter().for_each(|a| names_in(a, acc)),
        T::Decl(_, b) => names_in(b, acc),
        _ => {}
    }
}

fn short(op: &str) -> &str {
    op.rsplit('!').next().unwrap_or(op)
}

/// A compact rendering of a normalised tree (for diagnostics).
fn show(t: &T, depth: usize) -> String {
    match t {
        T::Name(n) => n.clone(),
        T::Val(_, v) => v.clone(),
        T::Op(op, args) => {
            let op = short(op);
            if depth > 6 {
                return format!("{op}(..)");
            }
            let inner: Vec<String> = args.iter().map(|a| show(a, depth + 1)).collect();
            format!("{op}({})", inner.join(", "))
        }
        T::Decl(p, b) => {
            let names: Vec<String> = p.iter().map(|(n, _)| repr_str(n)).collect();
            format!("decl[{}] = {}", names.join(", "), show(b, depth))
        }
        T::Param(_) => "param".into(),
        T::Raw(..) => "raw".into(),
    }
}

/// Python's `str` of a parameter tuple: `(('x', 0), ('y', 1))`, `(('x', 0),)`, `()`.
fn params_repr(p: &[(String, String)]) -> String {
    let items: Vec<String> = p
        .iter()
        .map(|(n, a)| format!("({}, {a})", repr_str(n)))
        .collect();
    match items.len() {
        0 => "()".into(),
        1 => format!("({},)", items[0]),
        _ => format!("({})", items.join(", ")),
    }
}

fn first_diff<'t>(a: &'t T, b: &'t T, path: &[String]) -> Option<(Vec<String>, &'t T, &'t T)> {
    if a == b {
        return None;
    }
    if let (T::Op(oa, xa), T::Op(ob, xb)) = (a, b) {
        if oa == ob && xa.len() == xb.len() {
            for (i, (x, y)) in xa.iter().zip(xb).enumerate() {
                let mut p = path.to_vec();
                p.push(format!("{}#{i}", short(oa)));
                if let Some(d) = first_diff(x, y, &p) {
                    return Some(d);
                }
            }
        }
    }
    Some((path.to_vec(), a, b))
}

fn conjuncts(t: &T) -> Vec<&T> {
    match t {
        T::Op(op, args) if op == "AND" => args.iter().collect(),
        x => vec![x],
    }
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n).collect();
        out.push_str(" ...");
        out
    }
}

fn body(t: &T) -> &T {
    match t {
        T::Decl(_, b) => b,
        x => x,
    }
}

fn params(t: &T) -> &[(String, String)] {
    match t {
        T::Decl(p, _) => p,
        _ => &[],
    }
}

/// (start of `module MOD {`, index of its closing brace) in `text`, by brace matching.
fn module_span(text: &str, module: &str) -> R<(usize, usize)> {
    let re = Regex::new(&format!(r"\bmodule\s+{}\s*\{{", regex::escape(module)))
        .map_err(|e| Die(format!("module {module}: {e}")))?;
    let m = re
        .find(text)
        .ok_or_else(|| Die(format!("module {module} not found")))?;
    let b = text.as_bytes();
    let n = b.len();
    let (mut i, mut depth) = (m.end(), 1);
    while i < n {
        if b[i..].starts_with(b"//") {
            i = b[i..].iter().position(|&c| c == b'\n').map_or(n, |j| i + j);
            continue;
        }
        if b[i..].starts_with(b"/*") {
            i = b[i + 2..]
                .windows(2)
                .position(|w| w == b"*/")
                .map_or(n, |j| i + 2 + j + 2);
            continue;
        }
        let c = b[i];
        if c == b'"' {
            let mut j = i + 1;
            while j < n && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            i = j + 1;
            continue;
        }
        if c == b'{' {
            depth += 1;
        } else if c == b'}' {
            depth -= 1;
            if depth == 0 {
                return Ok((m.start(), i));
            }
        }
        i += 1;
    }
    Err(Die(format!("module {module}: no closing brace")))
}

fn nullary(d: &Value) -> bool {
    s(d, "kind") == Some("def") && d.get("expr").and_then(|x| s(x, "kind")) != Some("lambda")
}

/// The nullary actions and vals/defs visible unqualified in `module`.
fn candidates(parse_ir: &Value, module: &str) -> R<(Vec<String>, Vec<String>)> {
    let mut mods: BTreeMap<&str, &Value> = BTreeMap::new();
    for m in arr(parse_ir, "modules") {
        mods.insert(s(m, "name").unwrap_or(""), m);
    }
    let Some(main) = mods.get(module) else {
        return Err(Die(format!("module {module} not in the parse output")));
    };
    let mut visible = vec![*main];
    for d in arr(main, "declarations") {
        let kind = s(d, "kind");
        if !matches!(kind, Some("import") | Some("instance")) {
            continue;
        }
        let Some(proto) = s(d, "protoName").and_then(|p| mods.get(p)) else {
            continue;
        };
        let truthy = |v: Option<&Value>| match v {
            None | Some(Value::Null) => false,
            Some(Value::String(x)) => !x.is_empty(),
            Some(Value::Bool(b)) => *b,
            Some(_) => true,
        };
        if kind == Some("instance") && truthy(d.get("qualifiedName")) {
            continue;
        }
        if kind == Some("import") {
            match d.get("defName") {
                None | Some(Value::Null) => {}
                Some(Value::String(x)) if x == "*" => {}
                Some(_) => continue,
            }
        }
        visible.push(*proto);
    }
    let (mut acts, mut vals): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for m in visible {
        for d in arr(m, "declarations") {
            if !nullary(d) {
                continue;
            }
            let name = s(d, "name").unwrap_or("").to_string();
            match s(d, "qualifier") {
                Some("action") if !acts.contains(&name) => acts.push(name),
                Some("val" | "def" | "pureval" | "puredef") if !vals.contains(&name) => {
                    vals.push(name)
                }
                _ => {}
            }
        }
    }
    Ok((acts, vals))
}

struct Tools<'c> {
    quint: Vec<String>,
    java: Vec<String>,
    jar: String,
    ctx: &'c Ctx,
}

impl Tools<'_> {
    /// Runs `cmd` in `cwd` (stdout to `out_path` when given); a failure stops the check.
    fn run(&self, cmd: Vec<String>, out_path: Option<&Path>, cwd: &str) -> R<()> {
        let (code, out, err) = spawn(&cmd, cwd, self.ctx, out_path).map_err(Die)?;
        if code != 0 {
            let msg = if out_path.is_some() { err } else { err + &out };
            let lines: Vec<&str> = splitlines(&msg)
                .into_iter()
                .filter(|l| !l.to_lowercase().contains("protobuf") && !strip(l).is_empty())
                .collect();
            let last = &lines[lines.len().saturating_sub(25)..];
            return Err(Die(format!(
                "failed ({code}): {}\n{}",
                cmd.join(" "),
                last.join("\n")
            )));
        }
        Ok(())
    }

    fn quint(&self, args: &[&str]) -> Vec<String> {
        let mut v = self.quint.clone();
        v.extend(args.iter().map(|x| x.to_string()));
        v
    }

    fn apalache_parse(&self, src: &str, out_json: &str, workdir: &str) -> R<Value> {
        let mut cmd = self.java.clone();
        cmd.extend(["-Xss32m", "-jar", self.jar.as_str(), "parse"].map(String::from));
        cmd.push(format!("--output={out_json}"));
        cmd.push(src.to_string());
        self.run(cmd, None, workdir)?;
        load_json(Path::new(out_json)).map_err(Die)
    }
}

fn read_text(p: &Path) -> R<String> {
    let b = std::fs::read(p).map_err(|e| Die(format!("{}: {e}", p.display())))?;
    Ok(crate::py::read_text_lossy(&b))
}

fn write_text(p: &Path, text: &str) -> R<()> {
    std::fs::write(p, text).map_err(|e| Die(format!("{}: {e}", p.display())))
}

struct Prepared {
    wq: String,
    wsrc: String,
    flags: Vec<String>,
    steps: Vec<String>,
    invs: Vec<String>,
}

/// Copies the sources, adds the step wrapper; the file in `work` and the compile flags.
fn prepare(qnt: &str, module: &str, t: &Tools, work: &str, o: &ExportArgs) -> R<Prepared> {
    let src_dir = dirname(&abspath(qnt, t.ctx));
    let wsrc = format!("{work}/src");
    std::fs::create_dir_all(&wsrc).map_err(|e| Die(format!("{wsrc}: {e}")))?;
    let entries = std::fs::read_dir(if src_dir.is_empty() {
        "."
    } else {
        src_dir.as_str()
    })
    .map_err(|e| Die(format!("{src_dir}: {e}")))?;
    for ent in entries.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !name.ends_with(".qnt") || !ent.path().is_file() {
            continue;
        }
        let text = read_text(&ent.path())?;
        write_text(&Path::new(&wsrc).join(&name), &text)?;
    }
    let wq = format!("{wsrc}/{}", basename(qnt));
    let pj = format!("{work}/{module}.parse.json");
    let out = format!("--out={pj}");
    t.run(t.quint(&["parse", out.as_str(), wq.as_str()]), None, &wsrc)?;
    let (acts, vals) = candidates(&load_json(Path::new(&pj)).map_err(Die)?, module)?;
    let steps: Vec<String> = match &o.steps {
        Some(x) => list(x),
        None => acts.into_iter().filter(|a| *a != o.init).collect(),
    };
    let mut flags = vec![format!("--main={module}"), format!("--init={}", o.init)];
    if !steps.is_empty() {
        let text = read_text(Path::new(&wq))?;
        let (_, close) = module_span(&text, module)?;
        let text = format!(
            "{}\n  action __ec_step = any {{ {} }}\n{}",
            &text[..close],
            steps.join(", "),
            &text[close..]
        );
        write_text(Path::new(&wq), &text)?;
        flags.push("--step=__ec_step".into());
    }
    let invs = match &o.invariants {
        Some(x) => list(x),
        None => {
            // keep the boolean ones: compile once with all of them and read their types
            let tj = format!("{work}/{module}.types.json");
            let mut cmd = t.quint(&["compile", "--target", "json"]);
            cmd.extend(flags.iter().cloned());
            cmd.push(format!("--invariant={}", vals.join(",")));
            cmd.push(wq.clone());
            t.run(cmd, Some(Path::new(&tj)), &wsrc)?;
            let ir = load_json(Path::new(&tj)).map_err(Die)?;
            let types = ir.get("types");
            let mut bools = BTreeSet::new();
            for m in arr(&ir, "modules") {
                for d in arr(m, "declarations") {
                    let ty = types
                        .and_then(|ts| ts.get(key(d.get("id"))))
                        .and_then(|x| x.get("type"))
                        .and_then(|x| s(x, "kind"));
                    if s(d, "kind") == Some("def") && ty == Some("bool") {
                        let n = s(d, "name").unwrap_or("");
                        bools.insert(n.rsplit("::").next().unwrap_or(n).to_string());
                    }
                }
            }
            vals.into_iter().filter(|v| bools.contains(v)).collect()
        }
    };
    if !invs.is_empty() {
        flags.push(format!("--invariant={}", invs.join(",")));
    }
    Ok(Prepared {
        wq,
        wsrc,
        flags,
        steps,
        invs,
    })
}

/// The top-level operator declarations of a parsed module set, by normalised name.
fn top_decls(ir: &Value) -> BTreeMap<String, &Value> {
    let mut out = BTreeMap::new();
    for m in arr(ir, "modules") {
        for d in arr(m, "declarations") {
            if s(d, "kind") == Some("TlaOperDecl") {
                out.insert(canon_name(s(d, "name").unwrap_or("")), d);
            }
        }
    }
    out
}

struct Problem {
    place: String,
    path: String,
    intended: String,
    parsed: String,
    lost: Option<(Vec<String>, usize, usize)>,
}

fn reach(r: &str, uses: &BTreeMap<String, BTreeSet<String>>, seen: &mut BTreeSet<String>) {
    if seen.contains(r) {
        return;
    }
    let Some(us) = uses.get(r) else { return };
    seen.insert(r.to_string());
    for u in us {
        reach(u, uses, seen);
    }
}

type Normed = (T, BTreeMap<String, T>);

/// One module: its report lines go to `text`; whether any definition differs.
fn check_module(
    qnt: &str,
    module: &str,
    t: &Tools,
    work: &str,
    o: &ExportArgs,
    text: &mut String,
) -> R<bool> {
    let base = format!("{work}/{module}");
    let p = prepare(qnt, module, t, work, o)?;
    let mut cmd = t.quint(&["compile", "--target", "json"]);
    cmd.extend(p.flags.iter().cloned());
    cmd.push(p.wq.clone());
    t.run(cmd, Some(Path::new(&format!("{base}.qnt.json"))), &p.wsrc)?;
    let mut cmd = t.quint(&["compile", "--target", "tlaplus"]);
    cmd.extend(p.flags.iter().cloned());
    cmd.push(p.wq.clone());
    t.run(cmd, Some(Path::new(&format!("{base}.tla"))), &p.wsrc)?;
    // Apalache names the TLA+ module after the file; the .tla must be MODULE <mod>.tla
    let want = t.apalache_parse(
        &format!("{base}.qnt.json"),
        &format!("{base}.intended.json"),
        work,
    )?;
    let got = t.apalache_parse(&format!("{base}.tla"), &format!("{base}.parsed.json"), work)?;
    let (w, g) = (top_decls(&want), top_decls(&got));
    let mut nw: BTreeMap<String, Normed> = BTreeMap::new();
    let mut ng: BTreeMap<String, Normed> = BTreeMap::new();
    for (name, d) in &w {
        let mut n = Norm::default();
        let b = n.decl(d);
        nw.insert(name.clone(), (b, n.lets));
        if let Some(gd) = g.get(name) {
            let mut n = Norm::default();
            let b = n.decl(gd);
            ng.insert(name.clone(), (b, n.lets));
        }
    }
    let missing: Vec<&String> = w.keys().filter(|k| !g.contains_key(*k)).collect();
    // the call graph (intended), for reachability
    let mut uses: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, (b, lets)) in &nw {
        let mut acc = BTreeSet::new();
        names_in(b, &mut acc);
        for v in lets.values() {
            names_in(v, &mut acc);
        }
        uses.insert(name.clone(), acc);
    }
    let used: BTreeSet<String> = uses.values().flatten().cloned().collect();
    // definitions used only under init: the printer unprimes their assignments
    let mut from_init = BTreeSet::new();
    reach(&o.init, &uses, &mut from_init);
    reach("q_init", &uses, &mut from_init);
    let mut others = BTreeSet::new();
    for r in nw.keys() {
        if !from_init.contains(r) && !used.contains(r) {
            reach(r, &uses, &mut others);
        }
    }
    for name in from_init.difference(&others) {
        if let Some((b, lets)) = nw.get_mut(name) {
            *b = unprime(b);
            for v in lets.values_mut() {
                *v = unprime(v);
            }
        }
    }
    let want_roots: Vec<String> = match o.roots.as_deref().map(list) {
        Some(r) if !r.is_empty() => r,
        _ => p
            .invs
            .iter()
            .chain(&p.steps)
            .cloned()
            .chain(std::iter::once(o.init.clone()))
            .collect(),
    };
    let roots: Vec<&String> = nw
        .keys()
        .filter(|n| {
            want_roots
                .iter()
                .any(|r| *n == r || n.ends_with(&format!("_{r}")))
        })
        .collect();

    let mut bad: BTreeMap<&String, Vec<Problem>> = BTreeMap::new();
    for (name, (wb, wl)) in &nw {
        let Some((gb, gl)) = ng.get(name) else {
            continue;
        };
        let mut problems = Vec::new();
        if wb != gb {
            let (wbody, gbody) = (body(wb), body(gb));
            match first_diff(wbody, gbody, &[]) {
                Some((path, a, b)) => {
                    let (cw, cg) = (conjuncts(wbody), conjuncts(gbody));
                    let lost: Vec<String> = cw
                        .iter()
                        .filter(|c| !cg.contains(c))
                        .map(|c| show(c, 0))
                        .collect();
                    problems.push(Problem {
                        place: "body".into(),
                        path: path.join("/"),
                        intended: show(a, 0),
                        parsed: show(b, 0),
                        lost: Some((lost, cw.len(), cg.len())),
                    });
                }
                // the same body, other parameters (the old tool stopped with a traceback here)
                None => problems.push(Problem {
                    place: "body (parameters)".into(),
                    path: String::new(),
                    intended: params_repr(params(wb)),
                    parsed: params_repr(params(gb)),
                    lost: None,
                }),
            }
        }
        let names: BTreeSet<&String> = wl.keys().chain(gl.keys()).collect();
        for ln in names {
            let (Some(a), Some(b)) = (wl.get(ln), gl.get(ln)) else {
                // a LET that moved between definitions is not a meaning change unless its
                // body differs
                continue;
            };
            if a == b {
                continue;
            }
            match first_diff(body(a), body(b), &[]) {
                None => problems.push(Problem {
                    place: format!("LET {ln} (parameters)"),
                    path: String::new(),
                    intended: params_repr(params(a)),
                    parsed: params_repr(params(b)),
                    lost: None,
                }),
                Some((path, x, y)) => problems.push(Problem {
                    place: format!("LET {ln}"),
                    path: path.join("/"),
                    intended: show(x, 0),
                    parsed: show(y, 0),
                    lost: None,
                }),
            }
        }
        if !problems.is_empty() {
            bad.insert(name, problems);
        }
    }

    // who reaches the differing definitions
    let mut affected: Vec<(&String, Vec<&String>)> = Vec::new();
    for r in &roots {
        let mut seen = BTreeSet::new();
        reach(r, &uses, &mut seen);
        let hit: Vec<&String> = bad.keys().copied().filter(|b| seen.contains(*b)).collect();
        if !hit.is_empty() {
            affected.push((*r, hit));
        }
    }

    text.push_str(&format!(
        "== {qnt} {module}: {} definitions compared ({} actions as steps, {} invariants), {} differ{}\n",
        ng.len(),
        p.steps.len(),
        p.invs.len(),
        bad.len(),
        if missing.is_empty() {
            String::new()
        } else {
            format!(", {} missing from the TLA+", missing.len())
        }
    ));
    for (name, probs) in &bad {
        text.push_str(&format!("  DIFFERS {name}\n"));
        for p in probs {
            let at = if p.path.is_empty() { "(top)" } else { &p.path };
            text.push_str(&format!("    in {} at {at}\n", p.place));
            text.push_str(&format!("      intended: {}\n", clip(&p.intended, 400)));
            text.push_str(&format!("      parsed:   {}\n", clip(&p.parsed, 400)));
            if let Some((lost, nw_, ng_)) = &p.lost {
                text.push_str(&format!(
                    "      top-level conjuncts intended/parsed: {nw_}/{ng_}; intended conjuncts not found: {}\n",
                    lost.len()
                ));
                for c in lost.iter().take(6) {
                    text.push_str(&format!("        lost: {}\n", clip(c, 240)));
                }
            }
        }
    }
    if !bad.is_empty() && !o.quiet {
        text.push_str("  roots reaching a differing definition:\n");
        for (r, hit) in &affected {
            let hit: Vec<&str> = hit.iter().map(|h| h.as_str()).collect();
            text.push_str(&format!("    {r} -> {}\n", hit.join(", ")));
        }
    }
    if !missing.is_empty() && !o.quiet {
        let m: Vec<&str> = missing.iter().take(20).map(|m| m.as_str()).collect();
        text.push_str(&format!(
            "  (in the IR but not the TLA+: {})\n",
            m.join(", ")
        ));
    }
    Ok(!bad.is_empty())
}

fn find_jar(o: &ExportArgs, ctx: &Ctx) -> R<String> {
    if let Some(j) = &o.apalache_jar {
        return Ok(j.clone());
    }
    if let Some(j) = ctx.var("APALACHE_JAR").filter(|j| !j.is_empty()) {
        return Ok(j.to_string());
    }
    let home = ctx.var("HOME").unwrap_or("");
    let dir = PathBuf::from(home).join(".quint");
    let mut jars: Vec<String> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("apalache-dist-"))
                .map(|n| dir.join(n).join("apalache/lib/apalache.jar"))
                .filter(|p| p.exists())
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    jars.sort();
    jars.pop().ok_or_else(|| {
        Die(
            "no Apalache jar: pass --apalache-jar, set APALACHE_JAR, or run `quint verify` once"
                .into(),
        )
    })
}

fn export_check(o: &ExportArgs, ctx: &Ctx) -> Result<Report, Fail> {
    let quint = command(&o.quint, "QUINT", "quint", ctx)?;
    let java = command(&o.java, "JAVA", "java", ctx)?;
    let (qnt, mods) = (&o.pos[0], &o.pos[1..]);
    let mut text = String::new();
    let stopped = |text: String, Die(msg): Die| {
        let mut r = Report::new(TOOL_ERROR, text, json!({ "error": msg.clone() }));
        r.notices.push(format!("export_check: {msg}"));
        r
    };
    let jar = match find_jar(o, ctx) {
        Ok(j) => j,
        Err(d) => return Ok(stopped(text, d)),
    };
    let tools = Tools {
        quint,
        java,
        jar,
        ctx,
    };
    let (work, temp) = match &o.keep {
        Some(k) => {
            let w = abspath(k, ctx);
            std::fs::create_dir_all(&w).map_err(|e| Fail::io(Path::new(&w), e))?;
            (w, None)
        }
        None => {
            let t = temp_dir("export_check_", ctx)?;
            (t.to_string_lossy().into_owned(), Some(t))
        }
    };
    let mut any_bad = Vec::new();
    let mut result = Ok(());
    for m in mods {
        let mw = format!("{work}/{m}");
        if let Err(e) = std::fs::create_dir_all(&mw) {
            result = Err(Die(format!("{mw}: {e}")));
            break;
        }
        match check_module(qnt, m, &tools, &mw, o, &mut text) {
            Ok(true) => any_bad.push(m.clone()),
            Ok(false) => {}
            Err(d) => {
                result = Err(d);
                break;
            }
        }
    }
    if let Some(t) = temp {
        let _ = std::fs::remove_dir_all(t);
    }
    if let Err(d) = result {
        return Ok(stopped(text, d));
    }
    text.push_str(if any_bad.is_empty() {
        "export_check: OK (the TLA+ export matches the Quint IR)\n"
    } else {
        "export_check: FAIL (the TLA+ export changes the meaning of the definitions above)\n"
    });
    Ok(Report::new(
        if any_bad.is_empty() { 0 } else { FINDINGS },
        text,
        json!({ "modules": mods, "differ": any_bad }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_as_the_printer_writes_them() {
        assert_eq!(canon_name("a::b"), "a_b");
        assert_eq!(canon_name("id__12"), "__12");
        assert_eq!(canon_name("q_id__3"), "q___3");
        assert_eq!(canon_name("xid__3"), "xid__3");
    }

    #[test]
    fn parameter_tuples_as_python_prints_them() {
        assert_eq!(params_repr(&[]), "()");
        assert_eq!(params_repr(&[("x".into(), "0".into())]), "(('x', 0),)");
        assert_eq!(
            params_repr(&[("x".into(), "0".into()), ("f".into(), "1".into())]),
            "(('x', 0), ('f', 1))"
        );
    }

    #[test]
    fn module_span_skips_comments_and_strings() {
        let t = "module a {\n  // }\n  /* } */ val s = \"}\\\"}\"\n  x\n}\nmodule b {}\n";
        let (s0, close) = module_span(t, "a").ok().expect("found");
        assert_eq!(s0, 0);
        assert_eq!(&t[close..close + 1], "}");
        assert_eq!(&t[close - 3..close], " x\n");
        assert!(module_span(t, "c").is_err());
    }
}

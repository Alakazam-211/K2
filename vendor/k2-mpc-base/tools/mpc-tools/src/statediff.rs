//! `undo statediff TLC_DUMP ENUM_DUMP [PIDS] [RESTARTS]`: compare TLC's state set (a `-dump`
//! file of an `undo` instance) with undo_enum's (a `bfs --dump` file of canonical JSON lines,
//! bounded::View::json) exactly: how many states each side has that the other hasn't, and the
//! first four of each (tools/undo/diff.sh).
//!
//! Each TLC state's `_st` value is read as TLC prints it (sequences `<<..>>`, records
//! `[a |-> ..]`, sets `{..}`, functions `(k :> v @@ ..)`, strings, TRUE/FALSE, integers) and
//! written as the enumerator's line. PIDS (default 2) is the number of authors; RESTARTS > 0
//! adds the authors and lost flags. The values keep the old tool's Python meaning where the
//! two can differ (a function on 1..n printed as a sequence, `"ab"[-1]`, set membership), so
//! the lines are byte for byte the ones it wrote. Exit 0 with the counts; 1 when a dump can't
//! be read as one.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::PathBuf;

use regex::Regex;
use serde_json::json;

use crate::{Ctx, Fail, Report, OK};

#[derive(clap::Args)]
pub struct Args {
    /// TLC's `-dump` file
    tlc: PathBuf,
    /// undo_enum's `bfs --dump` file
    #[arg(value_name = "ENUM")]
    enum_dump: PathBuf,
    /// The number of authors (default 2)
    #[arg(allow_hyphen_values = true)]
    pids: Option<String>,
    /// Restarts; above 0 adds the authors and lost flags
    #[arg(allow_hyphen_values = true)]
    restarts: Option<String>,
}

/// A TLC value as the old tool held it in Python.
#[derive(Clone, Debug)]
enum V {
    Int(i128),
    Bool(bool),
    Str(String),
    List(Vec<V>),
    /// a dict: a record (string keys), or a function's items
    Dict(Vec<(V, V)>),
    /// a set: the tuple ("set", [items])
    Set(Vec<V>),
    /// a function: the tuple ("fun", {items})
    Fun(Vec<(V, V)>),
}

type R<X> = Result<X, String>;

fn num(v: &V) -> Option<i128> {
    match v {
        V::Int(i) => Some(*i),
        V::Bool(b) => Some(i128::from(*b)),
        _ => None,
    }
}

/// Python's `==`.
fn eq(a: &V, b: &V) -> bool {
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return x == y;
    }
    match (a, b) {
        (V::Str(x), V::Str(y)) => x == y,
        (V::List(x), V::List(y)) | (V::Set(x), V::Set(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| eq(p, q))
        }
        (V::Dict(x), V::Dict(y)) | (V::Fun(x), V::Fun(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| get_key(y, k).is_some_and(|w| eq(v, w)))
        }
        _ => false,
    }
}

fn type_name(v: &V) -> &'static str {
    match v {
        V::Int(_) => "int",
        V::Bool(_) => "bool",
        V::Str(_) => "str",
        V::List(_) => "list",
        V::Dict(_) => "dict",
        V::Set(_) | V::Fun(_) => "tuple",
    }
}

/// The items of a tuple value, as Python sees it.
fn tuple_items(v: &V) -> Option<Vec<V>> {
    match v {
        V::Set(x) => Some(vec![V::Str("set".into()), V::List(x.clone())]),
        V::Fun(d) => Some(vec![V::Str("fun".into()), V::Dict(d.clone())]),
        _ => None,
    }
}

fn cmp_seq(a: &[V], b: &[V]) -> R<Ordering> {
    for (x, y) in a.iter().zip(b) {
        if !eq(x, y) {
            return cmp(x, y);
        }
    }
    Ok(a.len().cmp(&b.len()))
}

/// Python's ordering (`<`), or the TypeError it raises.
fn cmp(a: &V, b: &V) -> R<Ordering> {
    if let (Some(x), Some(y)) = (num(a), num(b)) {
        return Ok(x.cmp(&y));
    }
    match (a, b) {
        (V::Str(x), V::Str(y)) => Ok(x.cmp(y)),
        (V::List(x), V::List(y)) => cmp_seq(x, y),
        _ => match (tuple_items(a), tuple_items(b)) {
            (Some(x), Some(y)) => cmp_seq(&x, &y),
            _ => Err(format!(
                "'<' not supported between instances of '{}' and '{}'",
                type_name(a),
                type_name(b)
            )),
        },
    }
}

fn sorted(mut v: Vec<V>) -> R<Vec<V>> {
    let mut err = None;
    v.sort_by(|a, b| {
        cmp(a, b).unwrap_or_else(|e| {
            err.get_or_insert(e);
            Ordering::Equal
        })
    });
    match err {
        Some(e) => Err(e),
        None => Ok(v),
    }
}

fn hashable(k: &V) -> R<()> {
    match k {
        V::Int(_) | V::Bool(_) | V::Str(_) => Ok(()),
        x => Err(format!("unhashable type: '{}'", type_name(x))),
    }
}

fn get_key<'a>(d: &'a [(V, V)], k: &V) -> Option<&'a V> {
    d.iter().find(|(x, _)| eq(x, k)).map(|(_, v)| v)
}

/// `d[k] = v`: a key already there keeps its place.
fn put(d: &mut Vec<(V, V)>, k: V, v: V) -> R<()> {
    hashable(&k)?;
    match d.iter_mut().find(|(x, _)| eq(x, &k)) {
        Some(slot) => slot.1 = v,
        None => d.push((k, v)),
    }
    Ok(())
}

/// Python's iteration (`for x in v`).
fn iter(v: &V) -> R<Vec<V>> {
    match v {
        V::List(x) => Ok(x.clone()),
        V::Dict(d) => Ok(d.iter().map(|(k, _)| k.clone()).collect()),
        V::Str(s) => Ok(s.chars().map(|c| V::Str(c.to_string())).collect()),
        V::Set(_) | V::Fun(_) => Ok(tuple_items(v).expect("a tuple")),
        x => Err(format!("'{}' object is not iterable", type_name(x))),
    }
}

fn index<T: Clone>(items: &[T], k: &V) -> R<T> {
    let i = num(k).ok_or_else(|| format!("indices must be integers, not {}", type_name(k)))?;
    let n = items.len() as i128;
    let j = if i < 0 { i + n } else { i };
    if j < 0 || j >= n {
        return Err("index out of range".into());
    }
    Ok(items[j as usize].clone())
}

/// Python's `v[k]`.
fn item(v: &V, k: &V) -> R<V> {
    match v {
        V::Dict(d) => {
            hashable(k)?;
            get_key(d, k)
                .cloned()
                .ok_or_else(|| format!("KeyError: {}", show(k)))
        }
        V::List(x) => index(x, k),
        V::Str(s) => {
            let cs: Vec<char> = s.chars().collect();
            index(&cs, k).map(|c| V::Str(c.to_string()))
        }
        V::Set(_) | V::Fun(_) => index(&tuple_items(v).expect("a tuple"), k),
        x => Err(format!("'{}' object is not subscriptable", type_name(x))),
    }
}

fn field(v: &V, name: &str) -> R<V> {
    item(v, &V::Str(name.into()))
}

/// Python's `k in v`.
fn contains(v: &V, k: &V) -> R<bool> {
    match v {
        V::List(x) => Ok(x.iter().any(|y| eq(y, k))),
        V::Dict(d) => {
            hashable(k)?;
            Ok(get_key(d, k).is_some())
        }
        V::Set(_) | V::Fun(_) => Ok(tuple_items(v).expect("a tuple").iter().any(|y| eq(y, k))),
        V::Str(s) => match k {
            V::Str(t) => Ok(s.contains(t.as_str())),
            x => Err(format!(
                "'in <string>' requires string as left operand, not {}",
                type_name(x)
            )),
        },
        x => Err(format!(
            "argument of type '{}' is not iterable",
            type_name(x)
        )),
    }
}

/// `v[1] if isinstance(v, tuple) else v`.
fn members(v: V) -> V {
    match v {
        V::Set(x) => V::List(x),
        V::Fun(d) => V::Dict(d),
        x => x,
    }
}

/// A function value as a dict (TLC prints a function on 1..n as a sequence).
fn fun(v: &V) -> R<Vec<(V, V)>> {
    match v {
        V::Fun(d) => Ok(d.clone()),
        V::List(x) => Ok(x
            .iter()
            .enumerate()
            .map(|(i, x)| (V::Int(i as i128 + 1), x.clone()))
            .collect()),
        V::Dict(d) if d.is_empty() => Ok(Vec::new()),
        x => Err(format!("not a function: {}", show(x))),
    }
}

fn show(v: &V) -> String {
    let mut s = String::new();
    dump(v, &mut s);
    s
}

/// `json.dumps(v, separators=(",", ":"))`.
fn dump(v: &V, out: &mut String) {
    let seq = |items: &[V], out: &mut String| {
        out.push('[');
        for (i, x) in items.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            dump(x, out);
        }
        out.push(']');
    };
    let dict = |d: &[(V, V)], out: &mut String| {
        out.push('{');
        for (i, (k, x)) in d.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let key = match k {
                V::Str(s) => s.clone(),
                V::Bool(b) => if *b { "true" } else { "false" }.to_string(),
                V::Int(n) => n.to_string(),
                other => show(other),
            };
            crate::pyjson::string(&key, out);
            out.push(':');
            dump(x, out);
        }
        out.push('}');
    };
    match v {
        V::Int(n) => out.push_str(&n.to_string()),
        V::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        V::Str(s) => crate::pyjson::string(s, out),
        V::List(x) => seq(x, out),
        V::Dict(d) => dict(d, out),
        V::Set(x) => {
            out.push_str("[\"set\",");
            seq(x, out);
            out.push(']');
        }
        V::Fun(d) => {
            out.push_str("[\"fun\",");
            dict(d, out);
            out.push(']');
        }
    }
}

/// TLC's value syntax, from a position in a block.
struct P<'a> {
    s: &'a [u8],
    text: &'a str,
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }

    fn at(&self, t: &str) -> bool {
        self.s[self.i.min(self.s.len())..].starts_with(t.as_bytes())
    }

    fn near(&self) -> String {
        let end = (self.i + 40).min(self.s.len());
        String::from_utf8_lossy(&self.s[self.i.min(end)..end]).into_owned()
    }

    fn eat(&mut self, t: &str) -> R<()> {
        self.ws();
        if !self.at(t) {
            return Err(format!("{t:?} expected at {}: {:?}", self.i, self.near()));
        }
        self.i += t.len();
        Ok(())
    }

    fn peek(&mut self, t: &str) -> bool {
        self.ws();
        self.at(t)
    }

    /// Items separated by `sep` up to `close` (none when `close` comes first).
    fn items(&mut self, close: &str) -> R<Vec<V>> {
        let mut out = Vec::new();
        if !self.peek(close) {
            loop {
                out.push(self.val()?);
                if self.peek(",") {
                    self.eat(",")?;
                    continue;
                }
                break;
            }
        }
        self.eat(close)?;
        Ok(out)
    }

    fn val(&mut self) -> R<V> {
        self.ws();
        if self.at("<<") {
            self.i += 2;
            return Ok(V::List(self.items(">>")?));
        }
        let Some(&c) = self.s.get(self.i) else {
            return Err("string index out of range".into());
        };
        match c {
            b'[' => {
                self.i += 1;
                let mut out = Vec::new();
                if !self.peek("]") {
                    loop {
                        self.ws();
                        let start = self.i;
                        let mut j = start;
                        while j < self.s.len()
                            && (self.s[j].is_ascii_alphabetic()
                                || self.s[j] == b'_'
                                || (j > start && self.s[j].is_ascii_digit()))
                        {
                            j += 1;
                        }
                        if j == start {
                            return Err(format!("a field name at {}: {:?}", self.i, self.near()));
                        }
                        let name = self.text[start..j].to_string();
                        self.i = j;
                        self.eat("|->")?;
                        let v = self.val()?;
                        put(&mut out, V::Str(name), v)?;
                        if self.peek(",") {
                            self.eat(",")?;
                            continue;
                        }
                        break;
                    }
                }
                self.eat("]")?;
                Ok(V::Dict(out))
            }
            b'{' => {
                self.i += 1;
                Ok(V::Set(self.items("}")?))
            }
            b'(' => {
                self.i += 1;
                let mut out = Vec::new();
                loop {
                    let k = self.val()?;
                    self.eat(":>")?;
                    let v = self.val()?;
                    put(&mut out, k, v)?;
                    if self.peek("@@") {
                        self.eat("@@")?;
                        continue;
                    }
                    break;
                }
                self.eat(")")?;
                Ok(V::Fun(out))
            }
            b'"' => {
                let j = self.s[self.i + 1..]
                    .iter()
                    .position(|&b| b == b'"')
                    .map(|j| self.i + 1 + j)
                    .ok_or("substring not found")?;
                let v = self.text[self.i + 1..j].to_string();
                self.i = j + 1;
                Ok(V::Str(v))
            }
            _ if self.at("TRUE") => {
                self.i += 4;
                Ok(V::Bool(true))
            }
            _ if self.at("FALSE") => {
                self.i += 5;
                Ok(V::Bool(false))
            }
            _ => {
                let start = self.i;
                let mut j = start;
                if self.s.get(j) == Some(&b'-') {
                    j += 1;
                }
                let digits = j;
                while j < self.s.len() && self.s[j].is_ascii_digit() {
                    j += 1;
                }
                if j == digits {
                    return Err(format!("a value at {}: {:?}", self.i, self.near()));
                }
                self.i = j;
                self.text[start..j]
                    .parse::<i128>()
                    .map(V::Int)
                    .map_err(|e| format!("{e}"))
            }
        }
    }
}

fn letters(v: &V) -> R<String> {
    let ab = V::Str("ab".into());
    let mut out = String::new();
    for c in iter(v)? {
        if let V::Str(s) = item(&ab, &c)? {
            out.push_str(&s);
        }
    }
    Ok(out)
}

fn hunks(hs: &V) -> R<V> {
    let mut out = Vec::new();
    for h in iter(hs)? {
        out.push(V::List(vec![
            field(&h, "s")?,
            field(&h, "e")?,
            V::Str(letters(&field(&h, "ins")?)?),
        ]));
    }
    Ok(V::List(out))
}

fn region(r: &V) -> R<V> {
    Ok(V::List(vec![
        field(r, "start")?,
        field(r, "end")?,
        V::Str(letters(&field(r, "before")?)?),
        V::Str(letters(&field(r, "after")?)?),
        hunks(&field(r, "ours")?)?,
        V::List(iter(&field(r, "br")?)?),
        V::List(iter(&field(r, "ar")?)?),
        field(r, "tainted")?,
        field(r, "bdn")?,
        field(r, "erased")?,
    ]))
}

fn batches(v: &V) -> R<V> {
    let mut out = Vec::new();
    for b in iter(v)? {
        let mut regions = Vec::new();
        for r in iter(&b)? {
            regions.push(region(&r)?);
        }
        out.push(V::List(regions));
    }
    Ok(V::List(out))
}

fn dict_item(d: &[(V, V)], k: &V) -> R<V> {
    get_key(d, k)
        .cloned()
        .ok_or_else(|| format!("KeyError: {}", show(k)))
}

/// The enumerator's line for one `_st` value.
fn canon(st: &V, pids: i128, track: bool) -> R<String> {
    let stacks = fun(&field(st, "stacks")?)?;
    let events = fun(&field(st, "events")?)?;
    let records = fun(&field(st, "records")?)?;
    let viol = members(field(st, "viol")?);
    let ab = V::Str("ab".into());
    let mut doc = Vec::new();
    for e in iter(&field(st, "doc")?)? {
        doc.push(V::List(vec![
            item(&ab, &field(&e, "ch")?)?,
            field(&e, "au")?,
            field(&e, "rt")?,
        ]));
    }
    let ps: Vec<V> = (1..=pids).map(V::Int).collect();
    let mut stk = Vec::new();
    for p in &ps {
        let s = dict_item(&stacks, p)?;
        stk.push(V::List(vec![
            batches(&field(&s, "undo")?)?,
            batches(&field(&s, "redo")?)?,
            field(&s, "cleared")?,
        ]));
    }
    let mut recs = Vec::new();
    for k in sorted(records.iter().map(|(k, _)| k.clone()).collect())? {
        let r = dict_item(&records, &k)?;
        let mut regions = Vec::new();
        for x in iter(&field(&r, "regions")?)? {
            regions.push(region(&x)?);
        }
        let mut edges = Vec::new();
        for e in iter(&field(&r, "edges")?)? {
            edges.push(V::List(vec![
                field(&e, "s")?,
                field(&e, "e")?,
                field(&e, "ts")?,
                field(&e, "te")?,
            ]));
        }
        recs.push(V::List(vec![
            k.clone(),
            field(&r, "author")?,
            V::List(regions),
            V::List(edges),
        ]));
    }
    let mut ev = Vec::new();
    for p in &ps {
        ev.push(dict_item(&events, p)?);
    }
    let flags = |name: &str| -> R<V> {
        if !track {
            return Ok(V::List(Vec::new()));
        }
        // read once per author, as the old tool did: no authors, no lookup
        let mut out = Vec::new();
        for p in &ps {
            out.push(V::Bool(contains(&members(field(st, name)?), p)?));
        }
        Ok(V::List(out))
    };
    let v = V::List(vec![
        V::List(doc),
        V::List(stk),
        V::List(recs),
        field(st, "head")?,
        V::List(ev),
        field(st, "undos")?,
        field(st, "reverts")?,
        field(st, "restarts")?,
        flags("authors")?,
        flags("lost")?,
        V::List(sorted(iter(&viol)?)?),
    ]);
    Ok(show(&v))
}

fn read_text(p: &std::path::Path) -> Result<String, Fail> {
    let b = std::fs::read(p).map_err(|e| Fail::io(p, e))?;
    let s = String::from_utf8(b)
        .map_err(|e| Fail::error(format!("undo statediff: {}: not UTF-8: {e}", p.display())))?;
    Ok(crate::py::universal_newlines(&s))
}

pub fn run(a: &Args, ctx: &Ctx) -> Result<Report, Fail> {
    let arg = |v: &Option<String>, what: &str| -> Result<Option<i128>, Fail> {
        match v {
            None => Ok(None),
            Some(s) => crate::py::int(s).map(Some).ok_or_else(|| {
                Fail::error(format!("undo statediff: {what} {s:?} is not an integer"))
            }),
        }
    };
    let pids = arg(&a.pids, "PIDS")?.unwrap_or(2);
    let track = arg(&a.restarts, "RESTARTS")?.is_some_and(|r| r > 0);
    let tlc_path = ctx.path(&a.tlc);
    let text = read_text(&tlc_path)?;
    let split = Regex::new(r"\nState \d+:\n").expect("a regex");
    let whole = format!("\n{text}");
    let mut tlc = BTreeSet::new();
    for block in split.split(&whole) {
        let Some(at) = block.find("_st = ") else {
            continue;
        };
        let mut p = P {
            s: block.as_bytes(),
            text: block,
            i: at + "_st = ".len(),
        };
        let line = p
            .val()
            .and_then(|st| canon(&st, pids, track))
            .map_err(|e| Fail::error(format!("undo statediff: {}: {e}", a.tlc.display())))?;
        tlc.insert(line);
    }
    let enum_text = read_text(&ctx.path(&a.enum_dump))?;
    let en: BTreeSet<String> = enum_text
        .split('\n')
        .map(crate::py::strip)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let only_tlc: Vec<&String> = tlc.difference(&en).collect();
    let only_enum: Vec<&String> = en.difference(&tlc).collect();
    let mut out = format!(
        "statediff: tlc {} states, enum {} states; only tlc {}, only enum {}\n",
        tlc.len(),
        en.len(),
        only_tlc.len(),
        only_enum.len()
    );
    for s in only_tlc.iter().take(4) {
        out.push_str(&format!("ONLY TLC  {s}\n"));
    }
    for s in only_enum.iter().take(4) {
        out.push_str(&format!("ONLY ENUM {s}\n"));
    }
    Ok(Report::new(
        OK,
        out,
        json!({
            "tlc": tlc.len(),
            "enum": en.len(),
            "only_tlc": only_tlc.len(),
            "only_enum": only_enum.len(),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_compare_as_python() {
        assert!(eq(&V::Bool(true), &V::Int(1)));
        assert!(cmp(&V::Int(1), &V::Str("a".into())).is_err());
        let l = |v: Vec<V>| V::List(v);
        assert_eq!(
            cmp(&l(vec![V::Int(1), V::Int(2)]), &l(vec![V::Int(1)])).ok(),
            Some(Ordering::Greater)
        );
        assert_eq!(
            item(&V::Str("ab".into()), &V::Int(-1))
                .ok()
                .map(|v| show(&v)),
            Some("\"b\"".into())
        );
        assert!(item(&V::Str("ab".into()), &V::Int(2)).is_err());
    }
}

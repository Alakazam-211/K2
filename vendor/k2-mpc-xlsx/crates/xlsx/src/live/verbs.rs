//! The agent's verbs on a live workbook, as the kit's structured verbs: each computes ops by
//! key on the live store under the session lock, and the kit applies them as one change with
//! its guards (an agent's edit needs `--base` or `--if-version`; a facet written since the
//! base by someone else is refused, by name).
//!
//! | Verb | Ops |
//! |---|---|
//! | `sheet list [--after @sheet:ID] [--limit N]` | read: one line per sheet, counts only; at most 500 a page |
//! | `cells @sheet:ID RANGE` | read: every written cell of an A1 range, with its place, its address by keys, type, value, A1 formula and what the value is (`cached`, `stale`, `none`, `-`); at most 10,000 cells |
//! | `rows @sheet:ID FROM:TO` | read: the same, by rows |
//! | `cell set @sheet:ID (A1 \| @row:rN/col:cN) (--value V \| --text T \| --formula F \| --clear)` | one cell register set (or removed); keys minted for positions not keyed yet (list inserts and gaps) |
//! | `rows insert @sheet:ID (AT \| --after @row:rN) [--count N]` | N list inserts, the gaps around them, the structure facet |
//! | `rows delete @sheet:ID (AT \| @row:rN) [--count N]` | list deletes, the gap below, the structure facet, every stored range end on a deleted row moved to the surviving row inside its range |
//! | `cols insert`, `cols delete` | the same on columns (`AT` in letters); a delete also removes the columns' cell registers |
//! | `range set @sheet:ID (A1 \| @row:rN/col:cN)` (values on stdin) | up to 10,000 cell registers, one change; A1 checked as `cell set`'s |
//! | `sheet add NAME` | an insert in `sheets` and its fields |
//! | `sheet hide @sheet:ID [--very \| --show]` | `state` and `hidden`; the last visible sheet is refused |
//! | `sheet rename @sheet:ID NAME` | one field |
//!
//! **A1 addresses and the structure facet.** Every row and column insert and delete
//! writes its sheet's `struct` field in its own change. A verb given an A1 address (a cell, a
//! row number, column letters) declares it ([`k2_mpc_base::tools::PackVerb::positional`]), so
//! the kit hands it the doc at the version its `--base` names; when the sheet's `struct` there
//! isn't the live one, the A1 address may name another cell now, and the verb is refused
//! (`xlsx_structure_moved`) with the read to repeat. A key address (`@row:rN/col:cN`) is
//! immune to shifts.
//!
//! **Mixed inserts and deletes.** The order of a sheet's row inserts and deletes between
//! two syncs can't be recovered from the doc by key, and the positions only the file holds
//! (conditional formats, validations, hyperlinks, autofilters) depend on it. So a row delete
//! on a sheet whose last row insert isn't written yet is refused (`xlsx_flush_first`, `next:
//! flush`), and the reverse; columns the same. "Written" is the structure facet's last op
//! against the doc's sync point (`VerbCtx::synced`); a doc with no sync point counts every op
//! as unwritten. A delete also moves every stored range end on a deleted row (or column) to the
//! surviving neighbour inside its range, in its own change, as a spreadsheet app does; a
//! reference whose cells all go becomes `#REF!`.
//!
//! **Formula values are cached, never computed.** The pack never recalculates: a formula
//! cell's value is the result the file cached when an app last calculated it. `cells` and
//! `rows` say so in a sixth column: `cached`; `stale` once the doc holds a recalculation mark
//! (an edit since may have changed it: every verb that writes a cell or moves rows or columns
//! sets one, as does a file that asks to be recalculated when opened; [`super::model`]); `none`
//! for a formula with no cached result (one a verb wrote); `-` for a cell with no formula. The
//! app's next calculation and save refreshes them.
//!
//! **Refusals are typed:** `refused: <code>: <why>` and a `next:` line naming a verb, exit 2;
//! nothing applies. A missing sheet, row or column exits 4.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use k2_mpc_base::elem::{Anchor, Key, ListOp, Value};
use k2_mpc_base::parity::PersonAction;
use k2_mpc_base::tools::exit::{NOT_FOUND, OK, USAGE};
use k2_mpc_base::tools::{PackVerb, StructEdit, StructOutput, ToolError, VerbCtx};

use super::doc::{Batch, Book, Placed};
use super::keyed::{self, Corner, Piece, Token};
use super::model::{
    cell_key, f, parse_cell_key, parse_key, prop, sheet_key, Ax, Entry, Op, Parsed, Reg, Struct,
    BOOK, CELLS, SHEETS, SHEET_PROPS, TEXT_MAX,
};
use crate::addr::{col_from_letters, col_letters, Area, CellRef, MAX_COL, MAX_ROW};
use crate::drawing::AnchorMode;
use crate::formula::{self, SheetRef};
use crate::mutant;
use crate::read::{number_ok, sheet_name_ok};
use crate::verbs::READ_CELLS_MAX;
use crate::XlsxLimits;

/// Sheets per `sheet list` page: the default and the most.
pub const LIST_DEFAULT: usize = 100;
pub const LIST_MAX: usize = 500;
/// The most rows or columns one insert or delete moves.
pub const SHIFT_MAX: u32 = 10_000;
/// A value or formula in a read, in bytes.
pub const READ_TEXT_CUT: usize = 1024;

const EXITS: &[u8] = &[OK, USAGE, NOT_FOUND];

/// The verbs, as the kit routes them.
pub const VERBS: &[PackVerb] = &[
    PackVerb::structured_read(
        "sheet list",
        "[--after @sheet:ID] [--limit N] (each sheet: address, position, name, state, kind, rows, columns, cells, shift; at most 500 a page)",
        &[PersonAction::ViewRange],
        EXITS,
        parse_sheet_list,
    ),
    PackVerb::structured_read(
        "cells",
        "@sheet:ID RANGE (an A1 cell or range: every written cell, at most 10,000)",
        &[PersonAction::ViewRange],
        EXITS,
        parse_cells,
    ),
    PackVerb::structured_read(
        "rows",
        "@sheet:ID FROM:TO (rows by number: every written cell, at most 10,000)",
        &[PersonAction::ViewRange],
        EXITS,
        parse_rows,
    ),
    PackVerb::structured_edit(
        "cell set",
        "@sheet:ID (A1 | @row:rN/col:cN) (--value V | --text T | --formula F | --clear) (A1 is checked against the structure at --base)",
        &[PersonAction::TypeOver],
        EXITS,
        parse_cell_set,
    )
    .positional(find_a1_second),
    PackVerb::structured_edit(
        "range set",
        "@sheet:ID (A1 | @row:rN/col:cN) (the values on stdin from that corner: a row a line, tab-separated; empty clears, =... is a formula, a leading ' keeps text; \\t \\n \\\\ escapes; at most 10,000 cells)",
        &[PersonAction::Paste],
        EXITS,
        parse_range_set,
    )
    .positional(find_a1_second),
    PackVerb::structured_edit(
        "rows insert",
        "@sheet:ID (AT | --after @row:rN) [--count N] (refused with unwritten row deletes: flush first)",
        &[PersonAction::RowInsert],
        EXITS,
        parse_rows_insert,
    )
    .positional(find_a1_second),
    PackVerb::structured_edit(
        "rows delete",
        "@sheet:ID (AT | @row:rN) [--count N] (refused with unwritten row inserts: flush first)",
        &[PersonAction::RowDelete],
        EXITS,
        parse_rows_delete,
    )
    .positional(find_a1_second),
    PackVerb::structured_edit(
        "cols insert",
        "@sheet:ID (AT | --after @col:cN) [--count N] (AT in letters; refused with unwritten column deletes)",
        &[PersonAction::ColInsert],
        EXITS,
        parse_cols_insert,
    )
    .positional(find_a1_second),
    PackVerb::structured_edit(
        "cols delete",
        "@sheet:ID (AT | @col:cN) [--count N] (AT in letters; refused with unwritten column inserts)",
        &[PersonAction::ColDelete],
        EXITS,
        parse_cols_delete,
    )
    .positional(find_a1_second),
    PackVerb::structured_edit(
        "sheet add",
        "NAME (an empty worksheet, last)",
        &[PersonAction::RowInsert],
        EXITS,
        parse_sheet_add,
    ),
    PackVerb::structured_edit(
        "sheet hide",
        "@sheet:ID [--very | --show] (hidden, very hidden, or shown again; the last visible sheet stays)",
        &[PersonAction::Format],
        EXITS,
        parse_sheet_hide,
    ),
    PackVerb::structured_edit(
        "sheet rename",
        "@sheet:ID NAME",
        &[PersonAction::Rename],
        EXITS,
        parse_sheet_rename,
    ),
];

// ---------- arguments and outputs ----------

type R = Result<StructOutput, ToolError>;

fn usage(m: impl Into<String>) -> ToolError {
    ToolError::usage(m)
}

/// A typed refusal: nothing applies, exit 2.
fn refuse(code: &str, why: &str, next: &str) -> R {
    Ok(StructOutput::new(
        Vec::new(),
        format!("refused: {code}: {why}\nnext: {next}\n").into_bytes(),
        USAGE,
    ))
}

fn not_found(addr: &str) -> R {
    Ok(StructOutput::new(
        Vec::new(),
        format!("not found: {addr}\nnext: sheet list\n").into_bytes(),
        NOT_FOUND,
    ))
}

fn done(b: Batch, out: String) -> R {
    Ok(StructOutput::new(b.edits(), out.into_bytes(), OK))
}

fn nothing(out: &str) -> R {
    Ok(StructOutput::new(Vec::new(), out.as_bytes().to_vec(), OK))
}

/// The recalculation mark a change that may move a formula's inputs writes ([`super::model`]):
/// `recalc/<n>`, `n` the version the verb runs on, so each change writes its own key, once.
fn mark_recalc(ctx: &VerbCtx<'_>, batch: &mut Batch) {
    batch.set(
        BOOK,
        format!("{}{}", f::RECALC, ctx.version().unwrap_or(0)),
        "1",
    );
}

/// Whether the read's formula values are marked stale ([`Book::recalc_marked`]).
fn stale_values(b: &Book<'_>) -> bool {
    b.recalc_marked() && !mutant::active("StaleMarkDropped")
}

/// What a formula cell's value is, as a read shows it: `cached`, `stale`, `none` (a formula
/// with no cached result) or `-` (no formula).
fn value_word(r: &Reg, stale: bool) -> &'static str {
    match (&r.f, r.v.as_deref()) {
        (None, _) => "-",
        (Some(_), None | Some("")) => "none",
        (Some(_), Some(_)) if stale => "stale",
        (Some(_), Some(_)) => "cached",
    }
}

struct Args {
    pos: Vec<String>,
    vals: BTreeMap<String, String>,
    switches: Vec<String>,
}

fn parse_args(args: &[String], with_value: &[&str], switches: &[&str]) -> Result<Args, ToolError> {
    let mut a = Args {
        pos: Vec::new(),
        vals: BTreeMap::new(),
        switches: Vec::new(),
    };
    let mut i = 0;
    while i < args.len() {
        let x = &args[i];
        if with_value.contains(&x.as_str()) {
            let v = args
                .get(i + 1)
                .ok_or_else(|| usage(format!("{x} needs a value")))?;
            if a.vals.insert(x.clone(), v.clone()).is_some() {
                return Err(usage(format!("{x} given twice")));
            }
            i += 2;
        } else if switches.contains(&x.as_str()) {
            a.switches.push(x.clone());
            i += 1;
        } else if x.starts_with("--") {
            return Err(usage(format!("unknown flag {x}")));
        } else {
            a.pos.push(x.clone());
            i += 1;
        }
    }
    Ok(a)
}

impl Args {
    fn has(&self, s: &str) -> bool {
        self.switches.iter().any(|x| x == s)
    }
    fn val(&self, k: &str) -> Option<&str> {
        self.vals.get(k).map(String::as_str)
    }
}

/// The positional address of a call (the kit counts it in the `--base` version): the second
/// bare word, when it isn't a key address. Flags that take a value are skipped with it.
fn find_a1_second(args: &[String]) -> Option<String> {
    let mut bare = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let x = &args[i];
        if x.starts_with("--") {
            i += if matches!(x.as_str(), "--clear") {
                1
            } else {
                2
            };
            continue;
        }
        bare.push(x.clone());
        i += 1;
    }
    let one = bare.get(1)?;
    (!one.starts_with('@')).then(|| one.clone())
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

fn sheet_addr(s: &str) -> Result<u32, ToolError> {
    s.strip_prefix("@sheet:")
        .and_then(num)
        .ok_or_else(|| usage(format!("{s:?} isn't a sheet (@sheet:ID)")))
}

/// Where a write lands.
#[derive(Debug, Clone, Copy)]
enum At {
    A1(CellRef),
    Keys(u64, u64),
}

fn key_part(s: &str, head: &str) -> Option<u64> {
    num(s.strip_prefix(head)?)
}

fn cell_addr(s: &str) -> Result<At, ToolError> {
    if let Some(rest) = s.strip_prefix('@') {
        let (r, c) = rest
            .split_once('/')
            .ok_or_else(|| usage(format!("{s:?} isn't a cell (@row:rN/col:cN)")))?;
        let r = key_part(r, "row:r");
        let c = key_part(c, "col:c");
        return match (r, c) {
            (Some(r), Some(c)) => Ok(At::Keys(r, c)),
            _ => Err(usage(format!("{s:?} isn't a cell (@row:rN/col:cN)"))),
        };
    }
    CellRef::parse(&s.replace('$', ""))
        .map(At::A1)
        .ok_or_else(|| usage(format!("{s:?} isn't a cell (B5, or @row:rN/col:cN)")))
}

/// `@sheet:3 B5`, `@sheet:3 @row:r1/col:c2` or `@sheet:3/row:r1/col:c2`.
fn sheet_and_cell(pos: &[String]) -> Result<(u32, At), ToolError> {
    match pos {
        [one] => {
            let (s, rest) = one
                .strip_prefix("@sheet:")
                .and_then(|r| r.split_once('/'))
                .ok_or_else(|| usage("give @sheet:ID and a cell"))?;
            Ok((
                sheet_addr(&format!("@sheet:{s}"))?,
                cell_addr(&format!("@{rest}"))?,
            ))
        }
        [s, c] => Ok((sheet_addr(s)?, cell_addr(c)?)),
        _ => Err(usage("give @sheet:ID and a cell")),
    }
}

fn limit(a: &Args, default: usize, max: usize) -> Result<usize, ToolError> {
    match a.val("--limit") {
        None => Ok(default),
        Some(v) => match v.parse::<usize>() {
            Ok(n) if (1..=max).contains(&n) => Ok(n),
            _ => Err(usage(format!("--limit is 1 to {max}"))),
        },
    }
}

fn count(a: &Args) -> Result<u32, ToolError> {
    match a.val("--count") {
        None => Ok(1),
        Some(v) => match v.parse::<u32>() {
            Ok(n) if (1..=SHIFT_MAX).contains(&n) => Ok(n),
            _ => Err(usage(format!("--count is 1 to {SHIFT_MAX}"))),
        },
    }
}

/// One line of text: `\`, newline and tab escaped, cut.
fn one_line(s: &str) -> String {
    let s = crate::live::cut(s, READ_TEXT_CUT);
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

// ---------- checks every verb shares ----------

/// The sheet is live and holds cells, or the refusal.
fn worksheet(b: &Book<'_>, sid: u32) -> Option<R> {
    if b.sheet_position(sid).is_none() {
        return Some(not_found(&format!("@sheet:{sid}")));
    }
    if b.sheet_field(sid, f::EDIT) != Some("1") {
        return Some(refuse(
            "xlsx_no_cells",
            "a chart or dialog sheet holds no cells",
            "sheet list",
        ));
    }
    None
}

/// An A1 address names the cell it named at `--base` only while the sheet's structure
/// is the same.
fn a1_check(ctx: &VerbCtx<'_>, sid: u32) -> Option<R> {
    if mutant::active("A1ResolvedLive") {
        return None;
    }
    let base = Book::of(ctx.positions_view());
    let live = Book::of(ctx.view());
    if base.sheet_field(sid, f::STRUCT) != live.sheet_field(sid, f::STRUCT) {
        return Some(refuse(
            "xlsx_structure_moved",
            &format!(
                "rows or columns of @sheet:{sid} were inserted or deleted after the version this \
                 call names (its struct facet moved): an A1 address may name another cell now"
            ),
            &format!(
                "cells @sheet:{sid} RANGE (read again and use the version it reports), or \
                 address the cell by key (@row:rN/col:cN)"
            ),
        ));
    }
    None
}

/// The mix rule: an op of kind `op` on `ax`, refused while the last op there is the other kind
/// and not written yet.
fn mix_check(ctx: &VerbCtx<'_>, b: &Book<'_>, sid: u32, ax: Ax, op: Op) -> Option<R> {
    if mutant::active("MixUnrefused") {
        return None;
    }
    let last = b.structure(sid).last(ax);
    let other = match op {
        Op::Insert => Op::Delete,
        _ => Op::Insert,
    };
    if last.op == other && last.unwritten(ctx.synced()) {
        let (what, verb) = match (ax, other) {
            (Ax::Row, Op::Insert) => ("row inserts", "rows"),
            (Ax::Row, _) => ("row deletes", "rows"),
            (Ax::Col, Op::Insert) => ("column inserts", "cols"),
            (Ax::Col, _) => ("column deletes", "cols"),
        };
        return Some(refuse(
            "xlsx_flush_first",
            &format!(
                "@sheet:{sid} has {what} the file doesn't hold yet: the order of mixed inserts and \
                 deletes between two writes can't be kept, so {verb} {} waits for the write",
                if op == Op::Insert { "insert" } else { "delete" }
            ),
            "flush",
        ));
    }
    None
}

fn shift_check(b: &Book<'_>, sid: u32) -> Option<R> {
    if b.sheet_field(sid, f::SHIFT) != Some("1") {
        return Some(refuse(
            "xlsx_shift_blocked",
            "the sheet holds positions this pack can't move yet (its comments or pivot tables, \
             a pivot cache over it, slicers or timelines, extension formulas, page breaks, a \
             shape's text linked to a cell, a data table, or a formula kept as text): its rows \
             and columns can't be inserted or deleted live",
            "sheet list",
        ));
    }
    None
}

/// A keyed area's corners in positions (a token body: `s3|r1,c1|r4,c2`), when all are live.
fn area_positions(b: &Book<'_>, body: &str) -> Option<(u32, Area)> {
    let t = match keyed::pieces(&format!("\u{1}\u{1f}{body}\u{2}"))?.pop()? {
        Piece::Ref(t) => t,
        Piece::Text(_) => return None,
    };
    let last = t.last?;
    let rows = b.axis(t.sheet, Ax::Row);
    let cols = b.axis(t.sheet, Ax::Col);
    let p = |c: &Corner| -> Option<CellRef> {
        Some(CellRef {
            row: rows.pos_of(c.row?.0)?,
            col: cols.pos_of(c.col?.0)?,
        })
    };
    Some((
        t.sheet,
        Area {
            first: p(&t.first)?,
            last: p(&last)?,
        },
    ))
}

/// Every array formula's and data table's area on sheet `sid`, in positions.
fn arrays(b: &Book<'_>, sid: u32) -> Vec<Area> {
    if b.sheet_field(sid, f::ARRAYS) != Some("1") {
        return Vec::new();
    }
    let rows = b.axis(sid, Ax::Row);
    let cols = b.axis(sid, Ax::Col);
    let mut out = Vec::new();
    for e in &rows.entries {
        for (c, r) in b.row_cells(&e.key) {
            let Some(fk) = &r.fk else { continue };
            let Some(cp) = cols.pos_of(c) else { continue };
            let at = CellRef {
                row: e.pos,
                col: cp,
            };
            if fk == "dtable" {
                out.push(Area {
                    first: at,
                    last: at,
                });
            } else if let Some(body) = fk.strip_prefix("array:") {
                match area_positions(b, body) {
                    Some((_, a)) => out.push(a),
                    // an area kept as A1 text: the sheet can't shift, so its text holds
                    None => out.extend(Area::parse(body)),
                }
            }
        }
    }
    out
}

// ---------- reads ----------

fn parse_sheet_list(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &["--after", "--limit"], &[])?;
    if !a.pos.is_empty() {
        return Err(usage("sheet list takes no address"));
    }
    let after = a.val("--after").map(sheet_addr).transpose()?;
    let n = limit(&a, LIST_DEFAULT, LIST_MAX)?;
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let b = Book::of(ctx.view());
        let sheets = b.sheets();
        let start = match after {
            None => 0,
            Some(s) => match b.sheet_position(s) {
                Some(p) => p + 1,
                None => return not_found(&format!("@sheet:{s}")),
            },
        };
        let mut out = String::new();
        let page: Vec<&(u32, &str)> = sheets.iter().skip(start).take(n).collect();
        for (i, (sid, kind)) in page.iter().enumerate() {
            let rows = b.axis(*sid, Ax::Row);
            let cols = b.axis(*sid, Ax::Col);
            let cells: usize = rows
                .entries
                .iter()
                .map(|e| {
                    b.row_cells(&e.key)
                        .iter()
                        .filter(|(c, _)| cols.pos_of(*c).is_some())
                        .count()
                })
                .sum();
            out.push_str(&format!(
                "@sheet:{sid}\t{}\t{}\t{}\t{kind}\trows {}\tcols {}\tcells {cells}\tshift {}\n",
                start + i + 1,
                one_line(b.sheet_field(*sid, f::NAME).unwrap_or("")),
                b.sheet_field(*sid, f::STATE).unwrap_or(""),
                rows.last_pos(),
                cols.last_pos(),
                if b.sheet_field(*sid, f::SHIFT) == Some("1") {
                    "ok"
                } else {
                    "blocked"
                }
            ));
        }
        if start + page.len() < sheets.len() {
            if let Some((sid, _)) = page.last() {
                out.push_str(&format!("next: sheet list --after @sheet:{sid}\n"));
            }
        }
        nothing(&out)
    }))
}

/// The written cells of `area` on sheet `sid`, read: one line each, or the refusal past the
/// bound, naming a narrower call.
fn read_area(b: &Book<'_>, sid: u32, area: Area, verb: &str, narrower: String) -> R {
    let stale = stale_values(b);
    let rows = b.axis(sid, Ax::Row);
    let cols = b.axis(sid, Ax::Col);
    let from = rows.first_from(area.first.row);
    let mut hits: Vec<(CellRef, Key, u64, Reg)> = Vec::new();
    let max = if mutant::active("ReadUnbounded") {
        u64::MAX
    } else {
        READ_CELLS_MAX
    };
    let mut n = 0u64;
    for e in rows.entries[from..]
        .iter()
        .take_while(|e| e.pos <= area.last.row)
    {
        for (c, r) in b.row_cells(&e.key) {
            let Some(cp) = cols.pos_of(c) else { continue };
            if cp < area.first.col || cp > area.last.col {
                continue;
            }
            n += 1;
            if n <= max {
                hits.push((
                    CellRef {
                        row: e.pos,
                        col: cp,
                    },
                    e.key.clone(),
                    c,
                    r,
                ));
            }
        }
    }
    if n > max {
        return refuse(
            "over_read_limit",
            &format!("{verb} would read {n} cells, over the limit of {max}"),
            &narrower,
        );
    }
    hits.sort_by_key(|(at, ..)| (at.row, at.col));
    let mut out = String::new();
    for (at, rk, c, r) in hits {
        let Some(Parsed::Axis(_, _, rn)) = parse_key(rk.as_str()) else {
            continue;
        };
        let formula =
            r.f.as_deref()
                .map(|fm| format!("={}", keyed::render(fm, sid, b).unwrap_or_default()));
        out.push_str(&format!(
            "{at}\t@sheet:{sid}/row:r{rn}/col:c{c}\t{}\t{}\t{}\t{}\n",
            r.t.as_deref().unwrap_or("-"),
            one_line(r.v.as_deref().unwrap_or("")),
            formula.map_or_else(|| "-".to_owned(), |x| one_line(&x)),
            value_word(&r, stale),
        ));
    }
    nothing(&out)
}

fn parse_cells(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &[], &[])?;
    let [s, range] = a.pos.as_slice() else {
        return Err(usage("give @sheet:ID and an A1 range"));
    };
    let sid = sheet_addr(s)?;
    let area = Area::parse(&range.replace('$', ""))
        .ok_or_else(|| usage(format!("{range:?} isn't an A1 range (B2:D9)")))?;
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let b = Book::of(ctx.view());
        if let Some(r) = worksheet(&b, sid) {
            return r;
        }
        let half = area.first.row + (area.last.row - area.first.row) / 2;
        let narrower = format!(
            "cells @sheet:{sid} {}:{}",
            area.first,
            CellRef {
                row: half,
                col: area.last.col
            }
        );
        read_area(&b, sid, area, "cells", narrower)
    }))
}

fn parse_rows(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &[], &[])?;
    let [s, span] = a.pos.as_slice() else {
        return Err(usage("give @sheet:ID and FROM:TO"));
    };
    let sid = sheet_addr(s)?;
    let (x, y) = span
        .split_once(':')
        .map_or((span.as_str(), span.as_str()), |(x, y)| (x, y));
    let (Some(first), Some(last)) = (num::<u32>(x), num::<u32>(y)) else {
        return Err(usage(format!("{span:?} isn't FROM:TO (rows by number)")));
    };
    if first == 0 || first > last || last > MAX_ROW {
        return Err(usage(format!("{span:?} isn't FROM:TO in the sheet")));
    }
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let b = Book::of(ctx.view());
        if let Some(r) = worksheet(&b, sid) {
            return r;
        }
        let area = Area {
            first: CellRef { row: first, col: 1 },
            last: CellRef {
                row: last,
                col: MAX_COL,
            },
        };
        let narrower = format!("rows @sheet:{sid} {first}:{}", first + (last - first) / 2);
        read_area(&b, sid, area, "rows", narrower)
    }))
}

// ---------- cell set and range set ----------

#[derive(Debug, Clone)]
enum Content {
    Value(String),
    Text(String),
    Formula(String),
    Clear,
}

/// Check what an agent gives before the doc is touched: text within the limit, a formula that
/// scans, without `=` and with no control character.
fn checked(content: Content) -> Result<Content, ToolError> {
    let limits = XlsxLimits::default();
    Ok(match content {
        Content::Text(t) | Content::Value(t) if t.len() > TEXT_MAX => {
            return Err(usage(format!(
                "the text is {} bytes, over the live limit of {TEXT_MAX}",
                t.len()
            )))
        }
        Content::Text(t) | Content::Value(t) if t.contains('\0') => {
            return Err(usage("the text holds a NUL"))
        }
        Content::Formula(fm) => {
            let t = fm.strip_prefix('=').unwrap_or(&fm).trim().to_owned();
            if t.is_empty() || t.len() > limits.max_formula_bytes {
                return Err(usage("an empty formula, or one over the formula limit"));
            }
            if keyed::holds_control(&t) {
                return Err(usage("the formula holds a control character"));
            }
            formula::parse(&t, limits.max_formula_refs)
                .map_err(|e| usage(format!("a formula that can't be scanned: {e}")))?;
            Content::Formula(t)
        }
        c => c,
    })
}

fn parse_cell_set(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &["--value", "--text", "--formula"], &["--clear"])?;
    let (sid, at) = sheet_and_cell(&a.pos)?;
    let given = [
        a.val("--value").map(|v| Content::Value(v.to_owned())),
        a.val("--text").map(|v| Content::Text(v.to_owned())),
        a.val("--formula").map(|v| Content::Formula(v.to_owned())),
        a.has("--clear").then_some(Content::Clear),
    ];
    let mut given: Vec<Content> = given.into_iter().flatten().collect();
    if given.len() != 1 {
        return Err(usage("give one of --value, --text, --formula, --clear"));
    }
    let content = checked(given.pop().expect("one"))?;
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        write_cells(ctx, sid, Where2::One(at), vec![vec![content.clone()]])
    }))
}

/// The most cells one `range set` writes.
pub const RANGE_CELLS_MAX: usize = 10_000;

/// One field of `range set`'s input: `\\`, `\t` and `\n` undone; empty clears; `=` starts a
/// formula and a leading `'` keeps the rest as text; anything else is read as `--value` is.
fn field(raw: &str) -> Result<Content, ToolError> {
    let mut s = String::with_capacity(raw.len());
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => s.push('\t'),
                Some('n') => s.push('\n'),
                Some('\\') => s.push('\\'),
                Some(o) => {
                    s.push('\\');
                    s.push(o);
                }
                None => s.push('\\'),
            }
        } else {
            s.push(c);
        }
    }
    checked(if s.is_empty() {
        Content::Clear
    } else if let Some(t) = s.strip_prefix('\'') {
        Content::Text(t.to_owned())
    } else if s.starts_with('=') {
        Content::Formula(s)
    } else {
        Content::Value(s)
    })
}

fn parse_range_set(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &[], &[])?;
    let (sid, at) = sheet_and_cell(&a.pos)?;
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let text = std::str::from_utf8(ctx.stdin())
            .map_err(|_| usage("stdin isn't UTF-8 text (tab-separated values)"))?;
        let text = text.strip_suffix('\n').unwrap_or(text);
        if text.is_empty() {
            return Err(usage(
                "give the values on stdin, a row a line, tab-separated",
            ));
        }
        let mut grid: Vec<Vec<Content>> = Vec::new();
        let mut n = 0usize;
        let max = if mutant::active("RangeSetUnbounded") {
            usize::MAX
        } else {
            RANGE_CELLS_MAX
        };
        for line in text.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let row: Vec<&str> = line.split('\t').collect();
            n += row.len();
            if n > max {
                return refuse(
                    "over_range_limit",
                    &format!("range set writes at most {max} cells"),
                    &format!("range set @sheet:{sid} <corner> (fewer rows a call)"),
                );
            }
            grid.push(row.into_iter().map(field).collect::<Result<_, _>>()?);
        }
        write_cells(ctx, sid, Where2::Corner(at), grid)
    }))
}

/// Where a write's cells are: one cell, or a grid from its top-left corner.
#[derive(Debug, Clone, Copy)]
enum Where2 {
    One(At),
    Corner(At),
}

fn write_cells(ctx: &VerbCtx<'_>, sid: u32, at: Where2, grid: Vec<Vec<Content>>) -> R {
    let b = Book::of(ctx.view());
    if let Some(r) = worksheet(&b, sid) {
        return r;
    }
    let rows = b.axis(sid, Ax::Row);
    let cols = b.axis(sid, Ax::Col);
    let (corner, by_key) = match at {
        Where2::One(At::A1(c)) | Where2::Corner(At::A1(c)) => {
            if let Some(r) = a1_check(ctx, sid) {
                return r;
            }
            (c, None)
        }
        Where2::One(At::Keys(r, c)) | Where2::Corner(At::Keys(r, c)) => {
            let (Some(rp), Some(cp)) = (rows.pos_of(r), cols.pos_of(c)) else {
                return not_found(&format!("@sheet:{sid}/row:r{r}/col:c{c}"));
            };
            (CellRef { row: rp, col: cp }, Some((r, c)))
        }
    };
    // every cell's place, in the sheet
    let mut cells: Vec<(CellRef, &Content)> = Vec::new();
    for (i, row) in grid.iter().enumerate() {
        for (j, c) in row.iter().enumerate() {
            let r = u64::from(corner.row) + i as u64;
            let k = u64::from(corner.col) + j as u64;
            if r > u64::from(MAX_ROW) || k > u64::from(MAX_COL) {
                return refuse(
                    "xlsx_off_sheet",
                    "the values reach past the sheet's last row or column",
                    &format!("cells @sheet:{sid} {corner}"),
                );
            }
            cells.push((
                CellRef {
                    row: r as u32,
                    col: k as u32,
                },
                c,
            ));
        }
    }
    let arr = arrays(&b, sid);
    let merges: Vec<Area> = b
        .sheet_fields_with(sid, f::MERGE)
        .into_iter()
        .filter_map(|(_, body)| area_positions(&b, body).map(|(_, a)| a))
        .collect();
    let mut want: BTreeMap<(u32, Ax), BTreeSet<u32>> = BTreeMap::new();
    let mut parsed: Vec<Option<(formula::Parsed, Vec<u32>)>> = Vec::with_capacity(cells.len());
    for (pos, content) in &cells {
        let pos = *pos;
        if arr.iter().any(|a| a.contains(pos)) {
            return refuse(
                "xlsx_array_formula",
                &format!("{pos} is in an array formula or a data table"),
                &format!("cells @sheet:{sid} {pos}"),
            );
        }
        if let Some(m) = merges.iter().find(|m| m.contains(pos) && m.first != pos) {
            return refuse(
                "xlsx_merged",
                &format!("{pos} is hidden by the merged range {m}"),
                &format!("cells @sheet:{sid} {}", m.first),
            );
        }
        // the positions to key: the cell's, and a formula's corners on every sheet it names
        want.entry((sid, Ax::Row)).or_default().insert(pos.row);
        want.entry((sid, Ax::Col)).or_default().insert(pos.col);
        let Content::Formula(t) = content else {
            parsed.push(None);
            continue;
        };
        let p = match formula::parse(t, XlsxLimits::default().max_formula_refs) {
            Ok(p) => p,
            Err(e) => return Err(usage(format!("a formula that can't be scanned: {e}"))),
        };
        let mut targets = Vec::new();
        for r in &p.refs {
            let target = match &r.sheet {
                SheetRef::Here => sid,
                SheetRef::Sheet(name) => match b.sheet_by_name(name) {
                    Some(s) if b.sheet_field(s, f::EDIT) == Some("1") => s,
                    _ => {
                        return refuse(
                            "xlsx_formula_sheet",
                            &format!("the formula names a sheet {name:?} that holds no cells here"),
                            "sheet list",
                        )
                    }
                },
                _ => {
                    return refuse(
                        "xlsx_formula_3d",
                        "a three-dimensional or external reference can't be written live",
                        &format!("cells @sheet:{sid} {pos}"),
                    )
                }
            };
            for e in [&r.first, &r.last] {
                if let Some(c) = e.row {
                    want.entry((target, Ax::Row)).or_default().insert(c.index);
                }
                if let Some(c) = e.col {
                    want.entry((target, Ax::Col)).or_default().insert(c.index);
                }
            }
            targets.push(target);
        }
        parsed.push(Some((p, targets)));
    }
    let mut batch = Batch::default();
    let mut keys: BTreeMap<(u32, Ax), BTreeMap<u32, u64>> = BTreeMap::new();
    for ((s, ax), ps) in &want {
        let ps: Vec<u32> = ps.iter().copied().collect();
        match b.key_positions(&mut batch, *s, *ax, &ps) {
            Ok(m) => {
                keys.insert((*s, *ax), m);
            }
            Err(e) => return refuse("xlsx_no_key", &e, "sheet list"),
        }
    }
    let mut changed = 0usize;
    let mut first_addr = None;
    for ((pos, content), p) in cells.iter().zip(&parsed) {
        let (rn, cn) = match (by_key, cells.len()) {
            (Some(k), 1) => k,
            _ => (
                keys[&(sid, Ax::Row)][&pos.row],
                keys[&(sid, Ax::Col)][&pos.col],
            ),
        };
        let Some(rk) = Ax::Row.key(sid, rn) else {
            return refuse("xlsx_no_key", "a row key too long", "sheet list");
        };
        first_addr.get_or_insert_with(|| (format!("@sheet:{sid}/row:r{rn}/col:c{cn}"), *pos));
        let old = b.reg(&rk, cn).unwrap_or_default();
        let mut reg = Reg {
            s: old.s.clone(),
            ..Reg::default()
        };
        match content {
            Content::Value(v) => {
                if number_ok(v) {
                    reg.t = Some("n".into());
                    reg.v = Some(v.clone());
                } else if v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("false") {
                    reg.t = Some("b".into());
                    let one = v.eq_ignore_ascii_case("true");
                    reg.v = Some(if one { "1" } else { "0" }.into());
                } else {
                    reg.t = Some("s".into());
                    reg.v = Some(v.clone());
                }
            }
            Content::Text(t) => {
                reg.t = Some("s".into());
                reg.v = Some(t.clone());
            }
            Content::Formula(t) => {
                let (p, targets) = p.as_ref().expect("parsed above");
                let mut out = String::with_capacity(t.len() + 24 * p.refs.len());
                let mut from = 0;
                for (r, &target) in p.refs.iter().zip(targets) {
                    out.push_str(&t[from..r.span.start]);
                    let corner = |e: &formula::Endpoint| Corner {
                        row: e.row.map(|c| (keys[&(target, Ax::Row)][&c.index], c.abs)),
                        col: e.col.map(|c| (keys[&(target, Ax::Col)][&c.index], c.abs)),
                    };
                    let tok = Token {
                        prefix: t[r.prefix.clone()].to_owned(),
                        sheet: target,
                        first: corner(&r.first),
                        last: (r.shape != formula::Shape::Cell).then(|| corner(&r.last)),
                    };
                    out.push_str(&tok.encode());
                    from = r.span.end;
                }
                out.push_str(&t[from..]);
                reg.f = Some(out);
            }
            Content::Clear => {}
        }
        let ck = cell_key(rk.as_str(), cn);
        let there = b.cells.contains_key(&ck);
        if reg == old && there {
            continue;
        }
        if reg.is_empty() {
            if there {
                batch.delete(CELLS, ck);
                changed += 1;
            }
        } else {
            batch.set(CELLS, ck, reg.encode());
            changed += 1;
        }
    }
    if changed == 0 {
        return nothing("already so\n");
    }
    mark_recalc(ctx, &mut batch);
    let (addr, pos) = first_addr.expect("a cell");
    match at {
        Where2::One(_) => done(batch, format!("{addr}\t{pos}\n")),
        Where2::Corner(_) => {
            let last = cells.last().map(|(p, _)| *p).unwrap_or(pos);
            done(
                batch,
                format!("@sheet:{sid}\t{pos}:{last}\t{changed} cells written\n"),
            )
        }
    }
}

// ---------- sheet hide ----------

fn parse_sheet_hide(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &[], &["--very", "--show"])?;
    let [s] = a.pos.as_slice() else {
        return Err(usage("give @sheet:ID"));
    };
    let sid = sheet_addr(s)?;
    if a.has("--very") && a.has("--show") {
        return Err(usage("give --very or --show, not both"));
    }
    let state = if a.has("--show") {
        "visible"
    } else if a.has("--very") {
        "veryHidden"
    } else {
        "hidden"
    };
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let b = Book::of(ctx.view());
        if b.sheet_position(sid).is_none() {
            return not_found(&format!("@sheet:{sid}"));
        }
        if b.sheet_field(sid, f::STATE) == Some(state) {
            return nothing("already so\n");
        }
        if state != "visible" {
            let others = b
                .sheets()
                .into_iter()
                .filter(|(s, _)| *s != sid && b.sheet_field(*s, f::STATE) == Some("visible"))
                .count();
            if others == 0 {
                return refuse(
                    "xlsx_last_visible",
                    "a workbook keeps at least one visible sheet",
                    "sheet list",
                );
            }
        }
        let k = format!("s{sid}");
        let mut batch = Batch::default();
        batch.set(SHEET_PROPS, prop(&k, f::STATE), state);
        batch.set(
            SHEET_PROPS,
            prop(&k, f::HIDDEN),
            if state == "visible" { "0" } else { "1" },
        );
        done(batch, format!("@sheet:{sid}\t{state}\n"))
    }))
}

// ---------- rows and columns ----------

fn parse_insert(args: &[String], ax: Ax) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &["--after", "--count"], &[])?;
    let n = count(&a)?;
    let (s, at) = match (a.pos.as_slice(), a.val("--after")) {
        ([s], Some(k)) => (s, Where::AfterKey(axis_key(k, ax)?)),
        ([s, p], None) => (s, Where::A1(axis_pos(p, ax)?)),
        _ => {
            return Err(usage(format!(
                "give @sheet:ID and {} or --after {}",
                if ax == Ax::Row {
                    "a row number"
                } else {
                    "column letters"
                },
                if ax == Ax::Row { "@row:rN" } else { "@col:cN" }
            )))
        }
    };
    let sid = sheet_addr(s)?;
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        insert(ctx, sid, ax, at, n)
    }))
}

fn parse_delete(args: &[String], ax: Ax) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &["--count"], &[])?;
    let n = count(&a)?;
    let [s, p] = a.pos.as_slice() else {
        return Err(usage("give @sheet:ID and where"));
    };
    let at = if p.starts_with('@') {
        Where::Key(axis_key(p, ax)?)
    } else {
        Where::A1(axis_pos(p, ax)?)
    };
    let sid = sheet_addr(s)?;
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        delete(ctx, sid, ax, at, n)
    }))
}

fn parse_rows_insert(args: &[String]) -> Result<StructEdit, ToolError> {
    parse_insert(args, Ax::Row)
}
fn parse_rows_delete(args: &[String]) -> Result<StructEdit, ToolError> {
    parse_delete(args, Ax::Row)
}
fn parse_cols_insert(args: &[String]) -> Result<StructEdit, ToolError> {
    parse_insert(args, Ax::Col)
}
fn parse_cols_delete(args: &[String]) -> Result<StructEdit, ToolError> {
    parse_delete(args, Ax::Col)
}

#[derive(Debug, Clone, Copy)]
enum Where {
    A1(u32),
    Key(u64),
    AfterKey(u64),
}

fn axis_key(s: &str, ax: Ax) -> Result<u64, ToolError> {
    let head = if ax == Ax::Row { "@row:r" } else { "@col:c" };
    key_part(s, head).ok_or_else(|| usage(format!("{s:?} isn't {head}N")))
}

fn axis_pos(s: &str, ax: Ax) -> Result<u32, ToolError> {
    let p = match ax {
        Ax::Row => num::<u32>(s).filter(|n| (1..=MAX_ROW).contains(n)),
        Ax::Col => col_from_letters(s.trim_start_matches('$')),
    };
    p.ok_or_else(|| {
        usage(format!(
            "{s:?} isn't a {}",
            if ax == Ax::Row {
                "row number"
            } else {
                "column's letters"
            }
        ))
    })
}

fn axis_max(ax: Ax) -> u32 {
    match ax {
        Ax::Row => MAX_ROW,
        Ax::Col => MAX_COL,
    }
}

fn place_word(ax: Ax, p: u32) -> String {
    match ax {
        Ax::Row => p.to_string(),
        Ax::Col => col_letters(p),
    }
}

fn shared_checks(ctx: &VerbCtx<'_>, b: &Book<'_>, sid: u32, at: Where) -> Option<R> {
    if let Some(r) = worksheet(b, sid) {
        return Some(r);
    }
    if let Some(r) = shift_check(b, sid) {
        return Some(r);
    }
    if matches!(at, Where::A1(_)) {
        if let Some(r) = a1_check(ctx, sid) {
            return Some(r);
        }
    }
    None
}

/// A drawing object the op can't move exactly ([`crate::drawing`]): refused before anything
/// is written, as the file's write would be.
fn drawing_check(b: &Book<'_>, sid: u32, ax: Ax, op: crate::shift::AxisOp) -> Option<R> {
    if mutant::active("DrawingCutUnrefused") {
        return None;
    }
    for (_, v) in b.sheet_fields_with(sid, f::ANCHOR) {
        let Some((mode, body)) = v.split_once(':') else {
            continue;
        };
        let (Some(mode), Some((_, area))) = (AnchorMode::parse(mode), area_positions(b, body))
        else {
            continue;
        };
        let (a, z, max) = match ax {
            Ax::Row => (area.first.row, area.last.row, MAX_ROW),
            Ax::Col => (area.first.col, area.last.col, MAX_COL),
        };
        if let Err(cut) = crate::drawing::span_step(mode, a, z, op, max) {
            return Some(refuse(
                "xlsx_drawing_cut",
                &format!("{} (the object at {area})", cut.0),
                &format!("sheet list --after @sheet:{sid}"),
            ));
        }
    }
    None
}

/// A comment's note box the op can't move exactly, where the comment's cell stays (a delete
/// through the cell takes the comment with it).
fn notes_check(b: &Book<'_>, sid: u32, ax: Ax, op: crate::shift::AxisOp) -> Option<R> {
    if mutant::active("NoteCutUnrefused") {
        return None;
    }
    let notes: BTreeMap<String, &str> = b.sheet_fields_with(sid, f::NOTE).into_iter().collect();
    for (j, cell) in b.sheet_fields_with(sid, f::NOTECELL) {
        let Some((_, c)) = area_positions(b, cell) else {
            continue;
        };
        let at = if ax == Ax::Row {
            c.first.row
        } else {
            c.first.col
        };
        if let crate::shift::AxisOp::Delete { at: lo, n } = op {
            if at >= lo && u64::from(at) < u64::from(lo) + u64::from(n) {
                continue;
            }
        }
        let Some(v) = notes.get(&j) else { continue };
        let Some((mode, body)) = v.split_once(':') else {
            continue;
        };
        let (Some(mode), Some((_, area))) = (AnchorMode::parse(mode), area_positions(b, body))
        else {
            continue;
        };
        let (x, z, max) = match ax {
            Ax::Row => (area.first.row, area.last.row, MAX_ROW),
            Ax::Col => (area.first.col, area.last.col, MAX_COL),
        };
        if let Err(cut) = crate::drawing::span_step(mode, x, z, op, max) {
            return Some(refuse(
                "xlsx_note_cut",
                &format!("{} (the note box of the comment at {})", cut.0, c.first),
                &format!("cells @sheet:{sid} {}", c.first),
            ));
        }
    }
    None
}

/// A page break the op can't move exactly ([`crate::pagebreak`]).
fn breaks_check(b: &Book<'_>, sid: u32, ax: Ax, op: crate::shift::AxisOp) -> Option<R> {
    if mutant::active("BreakCutUnrefused") {
        return None;
    }
    let (head, max) = match ax {
        Ax::Row => (f::BRK_ROW, MAX_ROW),
        Ax::Col => (f::BRK_COL, MAX_COL),
    };
    let axis = b.axis(sid, ax);
    for (_, v) in b.sheet_fields_with(sid, head) {
        let Some((u, l)) = v.split_once(',') else {
            continue;
        };
        let pos = |k: &str| k.parse::<u64>().ok().and_then(|n| axis.pos_of(n));
        let id = match (pos(u), pos(l)) {
            (Some(p), _) => p,
            (None, Some(q)) => q - 1,
            _ => continue,
        };
        if let Err(cut) = crate::pagebreak::step(id, op, max) {
            return Some(refuse(
                "xlsx_break_cut",
                &format!("{} (the break after {})", cut.0, place_word(ax, id)),
                &format!("sheet list --after @sheet:{sid}"),
            ));
        }
    }
    None
}

/// Write a structural op's journal entry (`j/<n>`, `n` the structure facet's count after it), in
/// its own change, and drop the entries the file already holds (made before the sync point):
/// the splice applies the entries after the sync point, in order, to the file's positions.
fn journal(batch: &mut Batch, ctx: &VerbCtx<'_>, b: &Book<'_>, sid: u32, n: u64, e: &Entry) {
    let k = format!("s{sid}");
    let v = ctx.version().unwrap_or(0);
    batch.set(
        SHEET_PROPS,
        prop(&k, &format!("{}{n}", f::JOURNAL)),
        e.encode(v),
    );
    if let Some(synced) = ctx.synced() {
        for (name, val) in b.sheet_fields_with(sid, f::JOURNAL) {
            if Entry::parse(val).is_some_and(|(_, at)| at < synced) {
                batch.delete(SHEET_PROPS, prop(&k, &format!("{}{name}", f::JOURNAL)));
            }
        }
    }
}

fn table_areas(b: &Book<'_>, sid: u32) -> Vec<(String, Area)> {
    b.sheet_fields_with(sid, f::TABLE)
        .into_iter()
        .filter_map(|(id, body)| Some((id, area_positions(b, body)?.1)))
        .collect()
}

fn insert(ctx: &VerbCtx<'_>, sid: u32, ax: Ax, at: Where, n: u32) -> R {
    let b = Book::of(ctx.view());
    if let Some(r) = shared_checks(ctx, &b, sid, at) {
        return r;
    }
    let axis = b.axis(sid, ax);
    let at = match at {
        Where::A1(p) => p,
        Where::AfterKey(k) | Where::Key(k) => match axis.pos_of(k) {
            Some(p) => p + 1,
            None => {
                return not_found(&format!("@sheet:{sid}/{}{k}", head_of(ax)));
            }
        },
    };
    if let Some(r) = mix_check(ctx, &b, sid, ax, Op::Insert) {
        return r;
    }
    for check in [drawing_check, notes_check, breaks_check] {
        if let Some(r) = check(&b, sid, ax, crate::shift::AxisOp::Insert { at, n }) {
            return r;
        }
    }
    if ax == Ax::Col {
        for (id, t) in table_areas(&b, sid) {
            if at > t.first.col && at <= t.last.col {
                return refuse(
                    "xlsx_table_columns",
                    &format!("columns would move inside table {id}"),
                    &format!("sheet list --after @sheet:{sid}"),
                );
            }
        }
    }
    let last = axis.last_pos().max(at.saturating_sub(1));
    if u64::from(last) + u64::from(n) > u64::from(axis_max(ax)) || at > axis_max(ax) {
        return refuse(
            "xlsx_off_sheet",
            "the insert would push something off the sheet",
            &format!("sheet list --after @sheet:{sid}"),
        );
    }
    let mut after: Vec<Placed> = Vec::with_capacity(axis.entries.len() + n as usize);
    let mut next = b.next_n(sid, ax);
    let mut new_keys = Vec::new();
    let mut placed_new = false;
    for e in &axis.entries {
        if e.pos >= at && !placed_new {
            for i in 0..n {
                after.push(Placed {
                    n: next,
                    new: true,
                    pos: at + i,
                });
                new_keys.push(next);
                next += 1;
            }
            placed_new = true;
        }
        let pos = if e.pos >= at { e.pos + n } else { e.pos };
        after.push(Placed {
            n: e.n,
            new: false,
            pos,
        });
    }
    if !placed_new {
        for i in 0..n {
            after.push(Placed {
                n: next,
                new: true,
                pos: at + i,
            });
            new_keys.push(next);
            next += 1;
        }
    }
    let mut batch = Batch::default();
    if let Err(e) = b.layout(&mut batch, sid, ax, &after) {
        return refuse("xlsx_no_key", &e, "sheet list");
    }
    let st = b
        .structure(sid)
        .bumped(ax, Op::Insert, ctx.version().unwrap_or(0));
    batch.set(
        SHEET_PROPS,
        prop(&format!("s{sid}"), f::STRUCT),
        st.encode(),
    );
    journal(
        &mut batch,
        ctx,
        &b,
        sid,
        st.n,
        &Entry::new(ax, Op::Insert, at, n),
    );
    mark_recalc(ctx, &mut batch);
    let mut out = String::new();
    for (i, k) in new_keys.iter().enumerate() {
        out.push_str(&format!(
            "@sheet:{sid}/{}{k}\t{}\n",
            head_of(ax),
            place_word(ax, at + i as u32)
        ));
    }
    done(batch, out)
}

fn head_of(ax: Ax) -> &'static str {
    match ax {
        Ax::Row => "row:r",
        Ax::Col => "col:c",
    }
}

/// A stored range end that dies with a delete of `[lo, hi]` on `ax` of sheet `sid`, and where it
/// goes: the surviving neighbour inside its range (`hi + 1` for a first corner, `lo - 1` for a
/// last), or `#REF!` when every position of the range goes.
enum Fate {
    Stays,
    Gone,
    Moves(Vec<(usize, u32)>),
}

fn fate(
    t: &Token,
    sid: u32,
    ax: Ax,
    lo: u32,
    hi: u32,
    pos_of: &dyn Fn(u64) -> Option<u32>,
) -> Fate {
    if t.sheet != sid {
        return Fate::Stays;
    }
    let part = |c: &Corner| match ax {
        Ax::Row => c.row,
        Ax::Col => c.col,
    };
    let corners: Vec<&Corner> = t.corners().collect();
    let ps: Vec<Option<u32>> = corners
        .iter()
        .map(|c| part(c).and_then(|(n, _)| pos_of(n)))
        .collect();
    if ps.iter().all(Option::is_none) {
        return Fate::Stays;
    }
    let inside = |p: u32| (lo..=hi).contains(&p);
    if corners.len() == 1 {
        return match ps[0] {
            Some(p) if inside(p) => Fate::Gone,
            _ => Fate::Stays,
        };
    }
    let (Some(a), Some(z)) = (ps[0], ps[1]) else {
        // an end already dangling: left for the reader's #REF!
        return Fate::Stays;
    };
    let (min, max) = (a.min(z), a.max(z));
    if min >= lo && max <= hi {
        return Fate::Gone;
    }
    let mut moves = Vec::new();
    for (i, p) in [a, z].into_iter().enumerate() {
        if inside(p) {
            moves.push((i, if p == min { hi + 1 } else { lo - 1 }));
        }
    }
    if moves.is_empty() {
        Fate::Stays
    } else {
        Fate::Moves(moves)
    }
}

fn delete(ctx: &VerbCtx<'_>, sid: u32, ax: Ax, at: Where, n: u32) -> R {
    let b = Book::of(ctx.view());
    if let Some(r) = shared_checks(ctx, &b, sid, at) {
        return r;
    }
    let axis = b.axis(sid, ax);
    let lo = match at {
        Where::A1(p) => p,
        Where::Key(k) | Where::AfterKey(k) => match axis.pos_of(k) {
            Some(p) => p,
            None => return not_found(&format!("@sheet:{sid}/{}{k}", head_of(ax))),
        },
    };
    if u64::from(lo) + u64::from(n) - 1 > u64::from(axis_max(ax)) {
        return refuse(
            "xlsx_off_sheet",
            "the delete reaches past the sheet's end",
            &format!("sheet list --after @sheet:{sid}"),
        );
    }
    let hi = lo + n - 1;
    if let Some(r) = mix_check(ctx, &b, sid, ax, Op::Delete) {
        return r;
    }
    for check in [drawing_check, notes_check, breaks_check] {
        if let Some(r) = check(&b, sid, ax, crate::shift::AxisOp::Delete { at: lo, n }) {
            return r;
        }
    }
    let cut = |a: Area| -> (bool, bool) {
        let (x, y) = match ax {
            Ax::Row => (a.first.row, a.last.row),
            Ax::Col => (a.first.col, a.last.col),
        };
        let any = x <= hi && y >= lo;
        let all = x >= lo && y <= hi;
        (any, all)
    };
    for a in arrays(&b, sid) {
        let (any, all) = cut(a);
        if any && !all {
            return refuse(
                "xlsx_array_formula",
                &format!("the delete cuts through the array formula or data table at {a}"),
                &format!("cells @sheet:{sid} {a}"),
            );
        }
    }
    for (id, t) in table_areas(&b, sid) {
        let (any, all) = cut(t);
        if (ax == Ax::Col && any) || all {
            return refuse(
                "xlsx_table",
                &format!(
                    "the delete would {} table {id}",
                    if all { "remove" } else { "move columns inside" }
                ),
                &format!("cells @sheet:{sid} {t}"),
            );
        }
    }
    let pos_of = |k: u64| axis.pos_of(k);
    // the stored range ends that die move to the surviving neighbour, in this change
    let mut need: BTreeSet<u32> = BTreeSet::new();
    struct Rewrite {
        key: String,
        root: &'static str,
        text: String,
        host: u32,
        merge: bool,
    }
    let mut rewrites: Vec<(Rewrite, Vec<Option<Fate>>)> = Vec::new();
    let gone_row = |rk: &str| -> bool {
        ax == Ax::Row
            && matches!(parse_key(rk), Some(Parsed::Axis(s, Ax::Row, rn)) if s == sid
                && pos_of(rn).is_some_and(|p| (lo..=hi).contains(&p)))
    };
    if !mutant::active("EndpointLeftDangling") {
        for (ck, reg) in b.keyed_formulas() {
            let Some((rk, cn)) = parse_cell_key(ck) else {
                continue;
            };
            let Some(Parsed::Axis(host, Ax::Row, _)) = parse_key(rk) else {
                continue;
            };
            if gone_row(rk) {
                continue;
            }
            if ax == Ax::Col && host == sid && pos_of(cn).is_some_and(|p| (lo..=hi).contains(&p)) {
                continue;
            }
            let Some(fm) = reg.f.as_deref() else { continue };
            let Some(ps) = keyed::pieces(fm) else {
                continue;
            };
            let fates: Vec<Option<Fate>> = ps
                .iter()
                .map(|p| match p {
                    Piece::Ref(t) => Some(fate(t, sid, ax, lo, hi, &pos_of)),
                    Piece::Text(_) => None,
                })
                .collect();
            if fates.iter().all(|x| matches!(x, None | Some(Fate::Stays))) {
                continue;
            }
            for x in fates.iter().flatten() {
                if let Fate::Moves(m) = x {
                    need.extend(m.iter().map(|(_, p)| *p));
                }
            }
            rewrites.push((
                Rewrite {
                    key: ck.to_owned(),
                    root: CELLS,
                    text: fm.to_owned(),
                    host,
                    merge: false,
                },
                fates,
            ));
        }
        for (head, merge) in [(f::MERGE, true), (f::TABLE, false)] {
            for (name, body) in b.sheet_fields_with(sid, head) {
                let text = format!("\u{1}\u{1f}{body}\u{2}");
                let Some(ps) = keyed::pieces(&text) else {
                    continue;
                };
                let fates: Vec<Option<Fate>> = ps
                    .iter()
                    .map(|p| match p {
                        Piece::Ref(t) => Some(fate(t, sid, ax, lo, hi, &pos_of)),
                        Piece::Text(_) => None,
                    })
                    .collect();
                if fates.iter().all(|x| matches!(x, None | Some(Fate::Stays))) {
                    continue;
                }
                for x in fates.iter().flatten() {
                    if let Fate::Moves(m) = x {
                        need.extend(m.iter().map(|(_, p)| *p));
                    }
                }
                rewrites.push((
                    Rewrite {
                        key: prop(&format!("s{sid}"), &format!("{head}{name}")),
                        root: SHEET_PROPS,
                        text,
                        host: sid,
                        merge,
                    },
                    fates,
                ));
            }
        }
    }
    // the layout: the survivors and the neighbours keyed now, the deleted span gone
    let mut next = b.next_n(sid, ax);
    let mut fresh: BTreeMap<u32, u64> = BTreeMap::new();
    for p in &need {
        if axis.at(*p).is_none() {
            fresh.insert(*p, next);
            next += 1;
        }
    }
    let key_at =
        |p: u32| -> Option<u64> { axis.at(p).map(|e| e.n).or_else(|| fresh.get(&p).copied()) };
    let mut after: Vec<Placed> = axis
        .entries
        .iter()
        .map(|e| (e.n, false, e.pos))
        .chain(fresh.iter().map(|(p, k)| (*k, true, *p)))
        .filter(|(_, _, p)| !(lo..=hi).contains(p))
        .map(|(k, new, p)| Placed {
            n: k,
            new,
            pos: if p > hi { p - n } else { p },
        })
        .collect();
    after.sort_by_key(|p| p.pos);
    let mut batch = Batch::default();
    if let Err(e) = b.layout(&mut batch, sid, ax, &after) {
        return refuse("xlsx_no_key", &e, "sheet list");
    }
    for (rw, fates) in rewrites {
        let Some(ps) = keyed::pieces(&rw.text) else {
            continue;
        };
        let mut out = String::new();
        let mut whole_gone = false;
        for (p, fate) in ps.into_iter().zip(fates) {
            match (p, fate) {
                (Piece::Text(t), _) => out.push_str(t),
                (Piece::Ref(t), Some(Fate::Gone)) => {
                    whole_gone = true;
                    out.push_str(&t.prefix);
                    out.push_str("#REF!");
                }
                (Piece::Ref(mut t), Some(Fate::Moves(m))) => {
                    for (i, p) in m {
                        let Some(k) = key_at(p) else { continue };
                        let c = if i == 0 {
                            &mut t.first
                        } else {
                            t.last.as_mut().expect("two corners")
                        };
                        match ax {
                            Ax::Row => c.row = c.row.map(|(_, a)| (k, a)),
                            Ax::Col => c.col = c.col.map(|(_, a)| (k, a)),
                        }
                    }
                    out.push_str(&t.encode());
                }
                (Piece::Ref(t), _) => out.push_str(&t.encode()),
            }
        }
        if rw.root == CELLS {
            let Some(mut reg) = b
                .cells
                .get(&rw.key)
                .and_then(Value::as_str)
                .and_then(Reg::parse)
            else {
                continue;
            };
            reg.f = Some(out);
            // its cached result was for the old range: the file recalculates it on open
            reg.t = None;
            reg.v = None;
            batch.set(CELLS, rw.key, reg.encode());
        } else if whole_gone && rw.merge {
            batch.delete(SHEET_PROPS, rw.key);
        } else {
            // an area field holds the token's body only
            let body = out
                .strip_prefix("\u{1}\u{1f}")
                .and_then(|x| x.strip_suffix('\u{2}'))
                .unwrap_or(&out)
                .to_owned();
            batch.set(SHEET_PROPS, rw.key, body);
        }
        let _ = rw.host;
    }
    // a column delete removes the columns' cell registers, live rows and deleted ones
    if ax == Ax::Col {
        let gone: HashSet<u64> = axis
            .entries
            .iter()
            .filter(|e| (lo..=hi).contains(&e.pos))
            .map(|e| e.n)
            .collect();
        if !gone.is_empty() {
            let head = format!("s{sid}-r");
            for (k, _) in b
                .cells
                .range(head.clone()..)
                .take_while(|(k, _)| k.starts_with(&head))
            {
                if let Some((_, c)) = parse_cell_key(k) {
                    if gone.contains(&c) {
                        batch.delete(CELLS, k.clone());
                    }
                }
            }
        }
    }
    // a comment whose cell goes, goes with it
    for (j, cell) in b.sheet_fields_with(sid, f::NOTECELL) {
        let Some((_, c)) = area_positions(&b, cell) else {
            continue;
        };
        let at = if ax == Ax::Row {
            c.first.row
        } else {
            c.first.col
        };
        if (lo..=hi).contains(&at) {
            let k = format!("s{sid}");
            batch.delete(SHEET_PROPS, prop(&k, &format!("{}{j}", f::NOTECELL)));
            batch.delete(SHEET_PROPS, prop(&k, &format!("{}{j}", f::NOTE)));
        }
    }
    let st = b
        .structure(sid)
        .bumped(ax, Op::Delete, ctx.version().unwrap_or(0));
    batch.set(
        SHEET_PROPS,
        prop(&format!("s{sid}"), f::STRUCT),
        st.encode(),
    );
    journal(
        &mut batch,
        ctx,
        &b,
        sid,
        st.n,
        &Entry::new(ax, Op::Delete, lo, n),
    );
    mark_recalc(ctx, &mut batch);
    done(
        batch,
        format!(
            "@sheet:{sid} {} {}{}\n",
            if ax == Ax::Row { "rows" } else { "columns" },
            place_word(ax, lo),
            if n > 1 {
                format!(":{}", place_word(ax, hi))
            } else {
                String::new()
            }
        ),
    )
}

// ---------- sheets ----------

fn parse_sheet_add(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &[], &[])?;
    let [name] = a.pos.as_slice() else {
        return Err(usage("give the new sheet's name"));
    };
    if !sheet_name_ok(name) {
        return Err(usage(format!(
            "{name:?} isn't a sheet name the format allows"
        )));
    }
    let name = name.clone();
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let b = Book::of(ctx.view());
        if let Some(s) = b.sheet_by_name(&name) {
            return refuse(
                "xlsx_sheet_name_taken",
                &format!("@sheet:{s} is already named {name:?}"),
                "sheet list",
            );
        }
        if b.sheets().len() >= XlsxLimits::default().max_sheets {
            return refuse(
                "xlsx_sheet_limit",
                "the workbook is at the sheet limit",
                "sheet list",
            );
        }
        let mark: u32 = b
            .book_field("mark/s")
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        let top = b.all_sheet_ids().into_iter().max().unwrap_or(0).max(mark);
        let Some(sid) = top.checked_add(1) else {
            return refuse("xlsx_no_sheet_id", "no sheet id is left", "sheet list");
        };
        let k = sheet_key(sid);
        let mut batch = Batch::default();
        batch.list(
            SHEETS,
            ListOp::Insert {
                key: k.clone(),
                at: Anchor::End,
                value: Value::str("worksheet"),
            },
        );
        for (fld, v) in [
            (f::SID, sid.to_string()),
            (f::NAME, name.clone()),
            (f::STATE, "visible".into()),
            (f::HIDDEN, "0".into()),
            (f::EDIT, "1".into()),
            (f::SHIFT, "1".into()),
            (f::STRUCT, Struct::NEW.encode()),
        ] {
            batch.set(SHEET_PROPS, prop(k.as_str(), fld), v);
        }
        done(batch, format!("@sheet:{sid}\n"))
    }))
}

fn parse_sheet_rename(args: &[String]) -> Result<StructEdit, ToolError> {
    let a = parse_args(args, &[], &[])?;
    let [s, name] = a.pos.as_slice() else {
        return Err(usage("give @sheet:ID and the new name"));
    };
    let sid = sheet_addr(s)?;
    if !sheet_name_ok(name) {
        return Err(usage(format!(
            "{name:?} isn't a sheet name the format allows"
        )));
    }
    let name = name.clone();
    Ok(Box::new(move |ctx: &VerbCtx<'_>| {
        let b = Book::of(ctx.view());
        if b.sheet_position(sid).is_none() {
            return not_found(&format!("@sheet:{sid}"));
        }
        if b.sheet_field(sid, f::NAME) == Some(name.as_str()) {
            return nothing("already so\n");
        }
        if let Some(o) = b.sheet_by_name(&name).filter(|o| *o != sid) {
            return refuse(
                "xlsx_sheet_name_taken",
                &format!("@sheet:{o} is already named {name:?}"),
                "sheet list",
            );
        }
        if b.book_field(&format!("named/{sid}")) == Some("1") {
            return refuse(
                "xlsx_rename_blocked",
                "a defined name, a three-dimensional reference or a formula kept as text names \
                 this sheet: renamed live, they would point at nothing",
                "sheet list",
            );
        }
        let mut batch = Batch::default();
        batch.set(SHEET_PROPS, prop(&format!("s{sid}"), f::NAME), name.clone());
        done(batch, format!("@sheet:{sid}\n"))
    }))
}

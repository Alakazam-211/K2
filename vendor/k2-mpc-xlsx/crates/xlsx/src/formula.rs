//! Formulas as text, and the references in them.
//!
//! The reader keeps a formula's text exactly as the file has it (A1 form, no leading `=`), and
//! finds every cell, area, whole-row and whole-column reference in it ([`parse`]). From those
//! it computes two things:
//!
//! - **The R1C1 normal form** ([`r1c1`]): each reference rewritten relative to the cell that
//!   holds the formula (`R[-1]C`, `R5C[2]`), everything else as written. The format itself
//!   defines two formulas as the same when their R1C1 forms are the same (a shared formula's
//!   members); a row inserted above a cell changes its A1 text and leaves its R1C1 form alone.
//!   It is what a later release aligns rows on (the row hash, [`crate::model::Row::normal_form`]).
//! - **A shifted copy** ([`shifted`]): the A1 text a formula has when copied `d` rows and
//!   columns away, relative parts moved and absolute (`$`) parts kept; a part pushed off the
//!   sheet makes the reference `#REF!`. That is how a shared formula's members get their
//!   text from the group's first cell.
//!
//! **What is a reference** (outside string literals): `[$]COL[$]ROW` (`B5`, `$B$5`), two of
//! them with `:` (`A1:B2`), `[$]COL:[$]COL` (`A:C`), `[$]ROW:[$]ROW` (`1:3`), each optionally
//! after a sheet prefix: `Sheet1!`, `'My sheet'!`, a three-dimensional `Sheet1:Sheet3!`, or an
//! external book's `[1]Sheet1!`. A candidate is a reference only when it is in bounds and the
//! next character can't continue a name or call (`LOG10(` is a function; `A1B` is a name).
//! Everything else is text: functions, defined names, structured references (`Table1[Qty]`,
//! `[@Qty]`, kept whole), numbers, strings, errors, operators and spaces.
//!
//! The scanner is linear and never recurses. A formula it can't scan (an unterminated string,
//! bracket or quoted sheet name) is an error, not a guess.

use std::fmt::Write as _;
use std::ops::Range;

use crate::addr::{col_from_letters, col_letters, row_from_digits, CellRef, MAX_COL, MAX_ROW};

/// One coordinate of an endpoint: a row or column number, and whether it is absolute (`$`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Coord {
    /// From 1, as written (for a shared formula's member: after the shift).
    pub index: u32,
    /// Written with `$`.
    pub abs: bool,
}

/// One corner of a reference: a cell has both parts, a whole-column reference only a column, a
/// whole-row reference only a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub row: Option<Coord>,
    pub col: Option<Coord>,
}

/// What a reference covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shape {
    /// One cell (`B5`).
    Cell,
    /// A rectangle (`A1:B2`).
    Area,
    /// Whole rows (`1:3`).
    Rows,
    /// Whole columns (`A:C`).
    Cols,
}

/// Which sheet a reference is on.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SheetRef {
    /// No prefix: the formula's own sheet (for a defined name: none).
    Here,
    /// One sheet of this workbook, by name (unquoted, `''` undone).
    Sheet(String),
    /// A three-dimensional reference: every sheet from the first to the last, by name.
    Sheets(String, String),
    /// Another workbook, by its index in the external links (`[1]`), and the sheet text as
    /// written after it (none for a book-level name).
    External { book: String, sheet: Option<String> },
}

/// One reference in a formula's text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Reference {
    /// The whole reference in the text, prefix included.
    pub span: Range<usize>,
    /// The sheet prefix with its `!` (empty when there is none).
    pub prefix: Range<usize>,
    pub sheet: SheetRef,
    pub shape: Shape,
    /// The first corner.
    pub first: Endpoint,
    /// The last corner (the first again for a cell).
    pub last: Endpoint,
}

/// Why a formula's text can't be scanned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormulaError {
    /// A string, bracket or quoted sheet name that never ends.
    Unterminated(&'static str),
    /// A quoted name not followed by `!`.
    QuoteWithoutSheet,
    /// More references than the limit.
    TooManyRefs,
}

impl std::fmt::Display for FormulaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FormulaError::Unterminated(what) => write!(f, "an unterminated {what}"),
            FormulaError::QuoteWithoutSheet => f.write_str("a quoted name that is not a sheet"),
            FormulaError::TooManyRefs => f.write_str("too many references"),
        }
    }
}

/// A formula's references, in text order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    pub refs: Vec<Reference>,
}

fn char_at(text: &str, i: usize) -> Option<char> {
    text.get(i..).and_then(|s| s.chars().next())
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\\'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '\\' | '?')
}

/// The end of an identifier starting at `i` (letters, digits, `_`, `.`, `\`, `?`).
fn scan_ident(text: &str, i: usize) -> usize {
    let mut j = i;
    while let Some(c) = char_at(text, j) {
        if is_ident_char(c) {
            j += c.len_utf8();
        } else {
            break;
        }
    }
    j
}

/// After a `"..."` string at `i` (`""` is a quote inside it).
fn skip_string(text: &str, i: usize) -> Result<usize, FormulaError> {
    let b = text.as_bytes();
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'"' {
            if b.get(j + 1) == Some(&b'"') {
                j += 2;
                continue;
            }
            return Ok(j + 1);
        }
        j += 1;
    }
    Err(FormulaError::Unterminated("string"))
}

/// After a `'...'` quoted name at `i` (`''` is a quote inside it).
fn skip_quoted(text: &str, i: usize) -> Result<usize, FormulaError> {
    let b = text.as_bytes();
    let mut j = i + 1;
    while j < b.len() {
        if b[j] == b'\'' {
            if b.get(j + 1) == Some(&b'\'') {
                j += 2;
                continue;
            }
            return Ok(j + 1);
        }
        j += 1;
    }
    Err(FormulaError::Unterminated("quoted sheet name"))
}

/// After a `[...]` group at `i`, nested, with `'` escaping the next character.
fn skip_brackets(text: &str, i: usize) -> Result<usize, FormulaError> {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut j = i;
    while j < b.len() {
        match b[j] {
            b'\'' => {
                j += 2;
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    Err(FormulaError::Unterminated("bracket"))
}

/// After an error literal at `i` (`#REF!`, `#N/A`, `#DIV/0!`, `#NAME?`).
fn skip_error(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let mut j = i + 1;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'/' || b[j] == b'_') {
        j += 1;
    }
    if j < b.len() && (b[j] == b'!' || b[j] == b'?') {
        j += 1;
    }
    j
}

/// After a number at `i` (`12`, `1.5`, `.5`, `1E+10`).
fn skip_number(text: &str, i: usize) -> usize {
    let b = text.as_bytes();
    let mut j = i;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    if j < b.len() && b[j] == b'.' {
        j += 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
    }
    if j < b.len() && (b[j] == b'e' || b[j] == b'E') {
        let mut k = j + 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') {
            k += 1;
        }
        if k < b.len() && b[k].is_ascii_digit() {
            while k < b.len() && b[k].is_ascii_digit() {
                k += 1;
            }
            j = k;
        }
    }
    j.max(i + 1)
}

/// One corner at `i`: `[$]LETTERS[$]DIGITS`, `[$]LETTERS` or `[$]DIGITS`.
fn corner(text: &str, i: usize) -> Option<(Endpoint, usize)> {
    let b = text.as_bytes();
    let mut j = i;
    let mut col = None;
    let mut row = None;
    let col_abs = b.get(j) == Some(&b'$');
    if col_abs {
        j += 1;
    }
    let ls = j;
    while j < b.len() && b[j].is_ascii_alphabetic() {
        j += 1;
    }
    if j > ls {
        col = Some(Coord {
            index: col_from_letters(&text[ls..j])?,
            abs: col_abs,
        });
        let row_abs = b.get(j) == Some(&b'$');
        let ds = if row_abs { j + 1 } else { j };
        let mut k = ds;
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        if k > ds {
            row = Some(Coord {
                index: row_from_digits(&text[ds..k])?,
                abs: row_abs,
            });
            j = k;
        } else if row_abs {
            return None;
        }
    } else {
        // no letters: a row alone, its `$` is the one already read
        let ds = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j == ds {
            return None;
        }
        row = Some(Coord {
            index: row_from_digits(&text[ds..j])?,
            abs: col_abs,
        });
    }
    Some((Endpoint { row, col }, j))
}

/// Whether a reference may end before `j`: the next character can't continue a name, a call,
/// a sheet prefix or a structured reference.
fn ends_at(text: &str, j: usize) -> bool {
    match char_at(text, j) {
        None => true,
        Some(c) => !(is_ident_char(c) || matches!(c, '(' | '!' | '[' | '$' | '\'' | '"')),
    }
}

/// A reference without its prefix at `i`: its shape, corners and end.
fn ref_at(text: &str, i: usize) -> Option<(Shape, Endpoint, Endpoint, usize)> {
    let (a, j) = corner(text, i)?;
    let cell = a.row.is_some() && a.col.is_some();
    if text.as_bytes().get(j) == Some(&b':') {
        if let Some((b, k)) = corner(text, j + 1) {
            let shape = match (a.row, a.col, b.row, b.col) {
                (Some(_), Some(_), Some(_), Some(_)) => Some(Shape::Area),
                (None, Some(_), None, Some(_)) => Some(Shape::Cols),
                (Some(_), None, Some(_), None) => Some(Shape::Rows),
                _ => None,
            };
            if let Some(shape) = shape {
                if ends_at(text, k) {
                    return Some((shape, a, b, k));
                }
            }
        }
    }
    (cell && ends_at(text, j)).then_some((Shape::Cell, a, a, j))
}

/// The sheet a prefix's text names (quotes already removed).
fn sheet_ref_of(inner: &str) -> SheetRef {
    if let Some(rest) = inner.strip_prefix('[') {
        if let Some((book, sheet)) = rest.split_once(']') {
            return SheetRef::External {
                book: book.to_owned(),
                sheet: (!sheet.is_empty()).then(|| sheet.to_owned()),
            };
        }
    }
    match inner.split_once(':') {
        Some((a, b)) => SheetRef::Sheets(a.to_owned(), b.to_owned()),
        None => SheetRef::Sheet(inner.to_owned()),
    }
}

/// `[digits]` at `i`: the index after its `]`.
fn ext_book(text: &str, i: usize) -> Option<usize> {
    let b = text.as_bytes();
    let mut j = i + 1;
    while j < b.len() && b[j].is_ascii_digit() {
        j += 1;
    }
    (j > i + 1 && b.get(j) == Some(&b']')).then_some(j + 1)
}

struct Scan<'t> {
    text: &'t str,
    refs: Vec<Reference>,
    max: usize,
}

impl Scan<'_> {
    /// A prefix `start..bang+1` naming `sheet`, then a reference if one follows: the index to
    /// go on from, and whether a reference was taken.
    fn after_prefix(
        &mut self,
        start: usize,
        bang: usize,
        sheet: SheetRef,
    ) -> Result<(usize, bool), FormulaError> {
        let at = bang + 1;
        match ref_at(self.text, at) {
            Some((shape, first, last, end)) => {
                self.push(Reference {
                    span: start..end,
                    prefix: start..at,
                    sheet,
                    shape,
                    first,
                    last,
                })?;
                Ok((end, true))
            }
            // a sheet-level name or `#REF!` follows: text
            None => Ok((at, false)),
        }
    }

    fn push(&mut self, r: Reference) -> Result<(), FormulaError> {
        if self.refs.len() >= self.max {
            return Err(FormulaError::TooManyRefs);
        }
        self.refs.push(r);
        Ok(())
    }
}

/// Find every reference in `text` (a formula without its `=`), at most `max_refs`.
pub fn parse(text: &str, max_refs: usize) -> Result<Parsed, FormulaError> {
    let mut s = Scan {
        text,
        refs: Vec::new(),
        max: max_refs,
    };
    let b = text.as_bytes();
    let mut i = 0;
    let mut after_ref = false;
    while i < b.len() {
        let Some(c) = char_at(text, i) else {
            break;
        };
        let was_ref = after_ref;
        after_ref = false;
        match c {
            '"' => i = skip_string(text, i)?,
            '\'' => {
                let end = skip_quoted(text, i)?;
                if b.get(end) != Some(&b'!') {
                    return Err(FormulaError::QuoteWithoutSheet);
                }
                let inner = text[i + 1..end - 1].replace("''", "'");
                (i, after_ref) = s.after_prefix(i, end, sheet_ref_of(&inner))?;
            }
            '[' => {
                let mut done = false;
                if let Some(be) = ext_book(text, i) {
                    let mut se = scan_ident(text, be);
                    if b.get(se) == Some(&b':') {
                        // `[1]Jan:Mar!`
                        let s2 = scan_ident(text, se + 1);
                        if s2 > se + 1 {
                            se = s2;
                        }
                    }
                    if b.get(se) == Some(&b'!') {
                        let sheet = sheet_ref_of(&text[i..se]);
                        (i, after_ref) = s.after_prefix(i, se, sheet)?;
                        done = true;
                    }
                }
                if !done {
                    i = skip_brackets(text, i)?;
                }
            }
            '#' => {
                // after a reference, `#` is the spill operator (`A1#`); else an error literal
                i = if was_ref { i + 1 } else { skip_error(text, i) };
            }
            '.' if b.get(i + 1).is_some_and(u8::is_ascii_digit) => i = skip_number(text, i),
            c if c == '$' || c.is_ascii_digit() || is_ident_start(c) => {
                if let Some((shape, first, last, end)) = ref_at(text, i) {
                    s.push(Reference {
                        span: i..end,
                        prefix: i..i,
                        sheet: SheetRef::Here,
                        shape,
                        first,
                        last,
                    })?;
                    i = end;
                    after_ref = true;
                    continue;
                }
                if c == '$' {
                    i += 1;
                    continue;
                }
                if c.is_ascii_digit() {
                    i = skip_number(text, i);
                    continue;
                }
                let end = scan_ident(text, i);
                match b.get(end) {
                    Some(b'!') => {
                        let sheet = SheetRef::Sheet(text[i..end].to_owned());
                        (i, after_ref) = s.after_prefix(i, end, sheet)?;
                    }
                    Some(b':') => {
                        let e2 = scan_ident(text, end + 1);
                        if e2 > end + 1 && b.get(e2) == Some(&b'!') {
                            let sheet = SheetRef::Sheets(
                                text[i..end].to_owned(),
                                text[end + 1..e2].to_owned(),
                            );
                            (i, after_ref) = s.after_prefix(i, e2, sheet)?;
                        } else {
                            i = end;
                        }
                    }
                    // a structured reference: the table's name and its brackets, as text
                    Some(b'[') => i = skip_brackets(text, end)?,
                    _ => i = end,
                }
            }
            c => i += c.len_utf8(),
        }
    }
    Ok(Parsed { refs: s.refs })
}

fn rc_part(out: &mut String, tag: char, c: Coord, host: u32) {
    out.push(tag);
    if c.abs {
        let _ = write!(out, "{}", c.index);
    } else {
        let d = i64::from(c.index) - i64::from(host);
        if d != 0 {
            let _ = write!(out, "[{d}]");
        }
    }
}

fn rc_endpoint(out: &mut String, e: &Endpoint, host: CellRef) {
    if let Some(r) = e.row {
        rc_part(out, 'R', r, host.row);
    }
    if let Some(c) = e.col {
        rc_part(out, 'C', c, host.col);
    }
}

/// The formula with every reference's coordinates taken out: each reference becomes its sheet
/// prefix as written, then a mark for its shape and `$` flags. Inserting or deleting rows or
/// columns anywhere leaves it unchanged (the R1C1 form changes when the insert is between a
/// cell and what it points at), so it is what rows are aligned on across versions.
pub fn skeleton(text: &str, parsed: &Parsed) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let flag = |c: Option<Coord>| match c {
        None => '_',
        Some(c) if c.abs => '$',
        Some(_) => '.',
    };
    for r in &parsed.refs {
        out.push_str(&text[at..r.span.start]);
        out.push_str(&text[r.prefix.clone()]);
        out.push('\u{1}');
        out.push(match r.shape {
            Shape::Cell => 'c',
            Shape::Area => 'a',
            Shape::Rows => 'r',
            Shape::Cols => 'k',
        });
        for e in [&r.first, &r.last] {
            out.push(flag(e.row));
            out.push(flag(e.col));
        }
        at = r.span.end;
    }
    out.push_str(&text[at..]);
    out
}

/// The R1C1 normal form of `text` held at `host`: every reference rewritten relative to
/// `host`, everything else (sheet prefixes included) as written.
pub fn r1c1(text: &str, parsed: &Parsed, host: CellRef) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut at = 0;
    for r in &parsed.refs {
        out.push_str(&text[at..r.span.start]);
        out.push_str(&text[r.prefix.clone()]);
        rc_endpoint(&mut out, &r.first, host);
        if r.shape != Shape::Cell {
            out.push(':');
            rc_endpoint(&mut out, &r.last, host);
        }
        at = r.span.end;
    }
    out.push_str(&text[at..]);
    out
}

fn shift_coord(c: Option<Coord>, d: i64, max: u32) -> Result<Option<Coord>, ()> {
    match c {
        None => Ok(None),
        Some(c) if c.abs => Ok(Some(c)),
        Some(c) => {
            let n = i64::from(c.index) + d;
            if !(1..=i64::from(max)).contains(&n) {
                Err(())
            } else {
                Ok(Some(Coord {
                    index: n as u32,
                    abs: false,
                }))
            }
        }
    }
}

fn a1_endpoint(out: &mut String, e: &Endpoint) {
    if let Some(c) = e.col {
        if c.abs {
            out.push('$');
        }
        out.push_str(&col_letters(c.index));
    }
    if let Some(r) = e.row {
        if r.abs {
            out.push('$');
        }
        let _ = write!(out, "{}", r.index);
    }
}

fn shift_endpoint(e: &Endpoint, drow: i64, dcol: i64) -> Result<Endpoint, ()> {
    Ok(Endpoint {
        row: shift_coord(e.row, drow, MAX_ROW)?,
        col: shift_coord(e.col, dcol, MAX_COL)?,
    })
}

/// The A1 text of `text` copied `drow` rows down and `dcol` columns right: relative parts
/// move, absolute parts stay, and a reference pushed off the sheet becomes `#REF!` (after
/// its sheet prefix).
pub fn shifted(text: &str, parsed: &Parsed, drow: i64, dcol: i64) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut at = 0;
    for r in &parsed.refs {
        out.push_str(&text[at..r.span.start]);
        out.push_str(&text[r.prefix.clone()]);
        match (
            shift_endpoint(&r.first, drow, dcol),
            shift_endpoint(&r.last, drow, dcol),
        ) {
            (Ok(a), Ok(b)) => {
                a1_endpoint(&mut out, &a);
                if r.shape != Shape::Cell {
                    out.push(':');
                    a1_endpoint(&mut out, &b);
                }
            }
            _ => out.push_str("#REF!"),
        }
        at = r.span.end;
    }
    out.push_str(&text[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(text: &str) -> Vec<String> {
        parse(text, 100)
            .unwrap()
            .refs
            .iter()
            .map(|r| text[r.span.clone()].to_owned())
            .collect()
    }

    fn at(s: &str) -> CellRef {
        CellRef::parse(s).unwrap()
    }

    #[test]
    fn finds_cells_areas_rows_and_columns() {
        assert_eq!(refs("A1+B2"), ["A1", "B2"]);
        assert_eq!(refs("SUM($A$1:B$10)"), ["$A$1:B$10"]);
        assert_eq!(refs("SUM(A:A,$C:D)"), ["A:A", "$C:D"]);
        assert_eq!(refs("SUM(1:1,$3:4)"), ["1:1", "$3:4"]);
        assert_eq!(refs("XFD1048576"), ["XFD1048576"]);
    }

    #[test]
    fn finds_prefixed_references() {
        assert_eq!(refs("Sheet2!B3*2"), ["Sheet2!B3"]);
        assert_eq!(
            refs("'My ''best'' sheet'!A1:B2"),
            ["'My ''best'' sheet'!A1:B2"]
        );
        assert_eq!(refs("SUM(Jan:Mar!C4)"), ["Jan:Mar!C4"]);
        assert_eq!(refs("[1]Rates!$B$2"), ["[1]Rates!$B$2"]);
        assert_eq!(refs("'[2]Rate sheet'!C:C"), ["'[2]Rate sheet'!C:C"]);
        let p = parse("'My ''best'' sheet'!A1", 10).unwrap();
        assert_eq!(p.refs[0].sheet, SheetRef::Sheet("My 'best' sheet".into()));
        let p = parse("Jan:Mar!C4", 10).unwrap();
        assert_eq!(
            p.refs[0].sheet,
            SheetRef::Sheets("Jan".into(), "Mar".into())
        );
        let p = parse("[1]Rates!B2", 10).unwrap();
        assert_eq!(
            p.refs[0].sheet,
            SheetRef::External {
                book: "1".into(),
                sheet: Some("Rates".into())
            }
        );
    }

    #[test]
    fn names_functions_strings_and_errors_are_text() {
        for t in [
            "LOG10(100)",
            "\"A1\"&\"B2:C3\"",
            "Total*Rate",
            "_xlfn.XLOOKUP(x,y,z)",
            "F.DIST(1,2,TRUE)",
            "DEC2BIN(5)",
            "Table1[Qty]*2",
            "[@Qty]*Table1[[#This Row],[Price]]",
            "#REF!+#N/A+#DIV/0!",
            "1.5E+10+.5",
            "R1C1",
            "A1B",
            "XFE1",
            "A0",
            "TRUE",
            "{1,2;3,4}",
            "Sheet1!Total",
            "'Q 1'!#REF!",
            "[1]!BookName",
        ] {
            assert_eq!(refs(t), Vec::<String>::new(), "{t}");
        }
        assert_eq!(refs("A1#+1"), ["A1"], "spill");
        assert_eq!(refs("A1:INDEX(B:B,2)"), ["A1", "B:B"]);
    }

    #[test]
    fn unscannable_text_is_an_error() {
        assert_eq!(parse("\"abc", 9), Err(FormulaError::Unterminated("string")));
        assert_eq!(
            parse("'abc!A1", 9),
            Err(FormulaError::Unterminated("quoted sheet name"))
        );
        assert_eq!(parse("T[x", 9), Err(FormulaError::Unterminated("bracket")));
        assert_eq!(parse("'abc'+1", 9), Err(FormulaError::QuoteWithoutSheet));
        assert_eq!(parse("A1+A2+A3", 2), Err(FormulaError::TooManyRefs));
    }

    #[test]
    fn r1c1_is_relative_to_the_host() {
        let t = "A1+$B$2+C$3+$D4+SUM(A:B)+SUM(2:$3)+Other!E5";
        let p = parse(t, 99).unwrap();
        assert_eq!(
            r1c1(t, &p, at("C3")),
            "R[-2]C[-2]+R2C2+R3C+R[1]C4+SUM(C[-2]:C[-1])+SUM(R[-1]:R3)+Other!R[2]C[2]"
        );
        // the same formula moved down a row has the same normal form
        let moved = shifted(t, &p, 1, 0);
        assert_eq!(moved, "A2+$B$2+C$3+$D5+SUM(A:B)+SUM(3:$3)+Other!E6");
        let pm = parse(&moved, 99).unwrap();
        assert_eq!(r1c1(&moved, &pm, at("C4")), r1c1(t, &p, at("C3")));
    }

    #[test]
    fn shifting_off_the_sheet_is_ref_error() {
        let t = "A1+Sheet2!B1+$A$1";
        let p = parse(t, 9).unwrap();
        assert_eq!(shifted(t, &p, -1, 0), "#REF!+Sheet2!#REF!+$A$1");
        assert_eq!(shifted(t, &p, 0, 0), t);
        let t = "XFD1048576";
        let p = parse(t, 9).unwrap();
        assert_eq!(shifted(t, &p, 1, 0), "#REF!");
        assert_eq!(shifted(t, &p, -1, -1), "XFC1048575");
    }
}

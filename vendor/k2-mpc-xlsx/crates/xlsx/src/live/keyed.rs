//! Formulas by keys (the live store's `f`): every reference the pack can key is written as a
//! **token** naming its sheet, rows and columns by key, so a row or column insert changes no
//! stored formula; the A1 text is rendered from the keys at the positions the store gives them.
//!
//! **A token** is `U+0001`, the reference's sheet prefix as the formula wrote it (`Sheet2!`,
//! `'My sheet'!`, or nothing), `U+001F`, the body, `U+0002`. The body is the sheet's key, then
//! one corner (a cell) or two (an area, whole rows, whole columns), each after `|`:
//! `<row>,<col>`, a part being `r<n>` or `c<n>` (the minted key's number in its sheet), `$`
//! before it when the A1 part was absolute, and empty for a whole-row or whole-column
//! reference's absent axis. `B5` on sheet `s3` is `\u{1}\u{1f}s3|r12,c2\u{2}`; `Data!$A:$A` is
//! `\u{1}Data!\u{1f}s5|,$c1|,$c1\u{2}`; `1:3` is `\u{1}\u{1f}s3|r1,|r4,\u{2}`.
//!
//! **No escape is needed:** the three delimiters are control characters
//! XML 1.0 can't hold, so no formula, string literal or array constant read from a file holds
//! one, and the live verbs refuse them in what an agent writes ([`holds_control`]). `{`, `|` and
//! `}` (array constants, text in a string literal) are ordinary formula text.
//!
//! **Rendering** ([`render`]): text as stored; a token's prefix as written while it still names
//! the token's sheet (so an untouched formula renders to its own bytes), else the sheet's name
//! now, quoted as the format needs; then its corners at their positions. A corner whose row or
//! column key isn't live any more renders the reference as `#REF!` (the prefix kept), as the
//! file verbs do for a reference whose cells are gone.

use std::fmt::Write as _;

use crate::addr::col_letters;

/// A token's start.
pub const OPEN: char = '\u{1}';
/// Between a token's prefix and its body.
pub const SEP: char = '\u{1f}';
/// A token's end.
pub const CLOSE: char = '\u{2}';

/// One corner of a keyed reference: its row's and column's key numbers in the token's sheet,
/// each with its `$` flag; an absent axis (a whole-column or whole-row reference) is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Corner {
    pub row: Option<(u64, bool)>,
    pub col: Option<(u64, bool)>,
}

/// A keyed reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Token {
    /// The sheet prefix as the formula wrote it, `!` included (empty when none).
    pub prefix: String,
    /// The `sheetId` of the sheet it points into.
    pub sheet: u32,
    pub first: Corner,
    /// `None` for a single cell.
    pub last: Option<Corner>,
}

/// A stored formula, read: text and tokens in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Ref(Token),
}

/// Whether `s` holds a control character XML 1.0 can't (`U+0000` to `U+001F` but tab, line
/// feed and carriage return): the token delimiters among them. The live verbs refuse such text
/// in a formula.
pub fn holds_control(s: &str) -> bool {
    s.chars()
        .any(|c| (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r'))
}

fn part(out: &mut String, tag: char, p: Option<(u64, bool)>) {
    if let Some((n, abs)) = p {
        if abs {
            out.push('$');
        }
        out.push(tag);
        let _ = write!(out, "{n}");
    }
}

impl Token {
    /// The token as the store holds it.
    pub fn encode(&self) -> String {
        let mut out = String::with_capacity(self.prefix.len() + 24);
        out.push(OPEN);
        out.push_str(&self.prefix);
        out.push(SEP);
        let _ = write!(out, "s{}", self.sheet);
        for c in std::iter::once(&self.first).chain(self.last.as_ref()) {
            out.push('|');
            part(&mut out, 'r', c.row);
            out.push(',');
            part(&mut out, 'c', c.col);
        }
        out.push(CLOSE);
        out
    }

    /// Every corner.
    pub fn corners(&self) -> impl Iterator<Item = &Corner> {
        std::iter::once(&self.first).chain(self.last.as_ref())
    }
}

fn num(s: &str) -> Option<u64> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

fn parse_part(s: &str, tag: char) -> Option<Option<(u64, bool)>> {
    if s.is_empty() {
        return Some(None);
    }
    let (abs, rest) = match s.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, s),
    };
    Some(Some((num(rest.strip_prefix(tag)?)?, abs)))
}

fn parse_corner(s: &str) -> Option<Corner> {
    let (r, c) = s.split_once(',')?;
    let c = Corner {
        row: parse_part(r, 'r')?,
        col: parse_part(c, 'c')?,
    };
    (c.row.is_some() || c.col.is_some()).then_some(c)
}

fn parse_body(prefix: &str, body: &str) -> Option<Token> {
    let mut it = body.split('|');
    let sheet = num(it.next()?.strip_prefix('s')?)?;
    let first = parse_corner(it.next()?)?;
    let last = match it.next() {
        Some(c) => Some(parse_corner(c)?),
        None => None,
    };
    if it.next().is_some() {
        return None;
    }
    // a single corner is a cell: both axes
    if last.is_none() && (first.row.is_none() || first.col.is_none()) {
        return None;
    }
    // two corners have the same axes
    if let Some(l) = &last {
        if l.row.is_some() != first.row.is_some() || l.col.is_some() != first.col.is_some() {
            return None;
        }
    }
    Some(Token {
        prefix: prefix.to_owned(),
        sheet: u32::try_from(sheet).ok()?,
        first,
        last,
    })
}

/// The planted fault `KeySyntaxUnescaped`: tokens read as r0 spelled them, `{body}`, with
/// characters a formula holds, so an array constant or a string literal reads as a reference.
fn unescaped_pieces(f: &str) -> Option<Vec<Piece<'_>>> {
    let mut out = Vec::new();
    let mut rest = f;
    while let Some(i) = rest.find('{') {
        let Some(end) = rest[i..].find('}') else {
            break;
        };
        match parse_body("", &rest[i + 1..i + end]) {
            Some(t) => {
                if i > 0 {
                    out.push(Piece::Text(&rest[..i]));
                }
                out.push(Piece::Ref(t));
            }
            None => out.push(Piece::Text(&rest[..i + end + 1])),
        }
        rest = &rest[i + end + 1..];
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
    Some(out)
}

/// A stored formula's pieces, or `None` when a token doesn't parse (a damaged store).
pub fn pieces(f: &str) -> Option<Vec<Piece<'_>>> {
    let mut out = Vec::new();
    let mut rest = f;
    while let Some(i) = rest.find(OPEN) {
        if i > 0 {
            out.push(Piece::Text(&rest[..i]));
        }
        let after = &rest[i + OPEN.len_utf8()..];
        let end = after.find(CLOSE)?;
        let inner = &after[..end];
        let (prefix, body) = inner.split_once(SEP)?;
        if prefix.contains([OPEN, SEP]) {
            return None;
        }
        out.push(Piece::Ref(parse_body(prefix, body)?));
        rest = &after[end + CLOSE.len_utf8()..];
    }
    if rest.contains([SEP, CLOSE]) {
        return None;
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
    if crate::mutant::active("KeySyntaxUnescaped") {
        let mut all = Vec::new();
        for p in out {
            match p {
                Piece::Text(t) => all.extend(unescaped_pieces(t)?),
                r => all.push(r),
            }
        }
        return Some(all);
    }
    Some(out)
}

/// Whether a stored formula holds a token.
pub fn is_keyed(f: &str) -> bool {
    f.contains(OPEN)
}

/// Pieces back to the stored form.
pub fn join(pieces: &[Piece<'_>]) -> String {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Ref(t) => out.push_str(&t.encode()),
        }
    }
    out
}

/// What rendering reads: the sheets by name and the positions of keys.
pub trait Places {
    /// A live sheet's name by `sheetId`.
    fn name_of(&self, sheet: u32) -> Option<String>;
    /// A live sheet's `sheetId` by name, ignoring case (as the format compares names).
    fn sheet_named(&self, name: &str) -> Option<u32>;
    /// The row (from 1) of a live row key's number in `sheet`.
    fn row_at(&self, sheet: u32, n: u64) -> Option<u32>;
    /// The column (from 1) of a live column key's number in `sheet`.
    fn col_at(&self, sheet: u32, n: u64) -> Option<u32>;
}

/// The sheet a prefix names (`Sheet2!`, `'It''s'!`), unquoted; `None` for an empty prefix or
/// one that isn't a plain sheet's.
pub fn prefix_sheet(prefix: &str) -> Option<String> {
    let p = prefix.strip_suffix('!')?;
    if let Some(q) = p.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        return Some(q.replace("''", "'"));
    }
    (!p.is_empty()).then(|| p.to_owned())
}

/// A sheet name as a prefix: bare when the format allows it (letters, digits, `_` and `.`,
/// starting with a letter or `_`, and not a cell's address), else quoted.
pub fn prefix_of(name: &str) -> String {
    let mut c = name.chars();
    let bare = c.next().is_some_and(|f| f.is_alphabetic() || f == '_')
        && name
            .chars()
            .all(|x| x.is_alphanumeric() || x == '_' || x == '.')
        && crate::addr::CellRef::parse(name).is_none()
        && !looks_r1c1(name);
    if bare {
        format!("{name}!")
    } else {
        format!("'{}'!", name.replace('\'', "''"))
    }
}

/// `R`, `C`, `R1`, `C1`, `R1C1`, `RC`: an R1C1 address, which a bare prefix can't be.
fn looks_r1c1(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if let Some(rest) = u.strip_prefix('R') {
        return match rest.split_once('C') {
            Some((r, c)) => digits(r) && digits(c),
            None => digits(rest),
        };
    }
    u.strip_prefix('C').is_some_and(digits)
}

fn a1_part(out: &mut String, p: Option<(u64, bool)>, at: Option<u32>, col: bool) {
    let (Some((_, abs)), Some(at)) = (p, at) else {
        return;
    };
    if abs {
        out.push('$');
    }
    if col {
        out.push_str(&col_letters(at));
    } else {
        let _ = write!(out, "{at}");
    }
}

/// A token's A1 text (prefix and corners) as `places` give the sheet's name and the keys'
/// positions; `host` is the formula's own sheet.
pub fn render_token(t: &Token, host: u32, places: &dyn Places) -> String {
    let mut out = String::new();
    let named = prefix_sheet(&t.prefix).and_then(|n| places.sheet_named(&n));
    if !t.prefix.is_empty() && named == Some(t.sheet) {
        out.push_str(&t.prefix);
    } else if !(t.prefix.is_empty() && t.sheet == host) {
        match places.name_of(t.sheet) {
            Some(n) => out.push_str(&prefix_of(&n)),
            None => {
                out.push_str("#REF!");
                return out;
            }
        }
    }
    // every corner's positions, or #REF! when a key isn't live
    let mut at: Vec<(Option<u32>, Option<u32>)> = Vec::new();
    for c in t.corners() {
        let r = match c.row {
            Some((n, _)) => match places.row_at(t.sheet, n) {
                Some(p) => Some(p),
                None => {
                    out.push_str("#REF!");
                    return out;
                }
            },
            None => None,
        };
        let k = match c.col {
            Some((n, _)) => match places.col_at(t.sheet, n) {
                Some(p) => Some(p),
                None => {
                    out.push_str("#REF!");
                    return out;
                }
            },
            None => None,
        };
        at.push((r, k));
    }
    for (i, (c, (r, k))) in t.corners().zip(at).enumerate() {
        if i > 0 {
            out.push(':');
        }
        a1_part(&mut out, c.col, k, true);
        a1_part(&mut out, c.row, r, false);
    }
    out
}

/// A stored formula's A1 text (without `=`), or `None` when it doesn't parse.
pub fn render(f: &str, host: u32, places: &dyn Places) -> Option<String> {
    if !is_keyed(f) && !crate::mutant::active("KeySyntaxUnescaped") {
        return Some(f.to_owned());
    }
    let mut out = String::with_capacity(f.len());
    for p in pieces(f)? {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Ref(t) => out.push_str(&render_token(&t, host, places)),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct One;
    impl Places for One {
        fn name_of(&self, s: u32) -> Option<String> {
            match s {
                3 => Some("Data".into()),
                5 => Some("My sheet".into()),
                _ => None,
            }
        }
        fn sheet_named(&self, n: &str) -> Option<u32> {
            match n.to_lowercase().as_str() {
                "data" => Some(3),
                "my sheet" => Some(5),
                _ => None,
            }
        }
        fn row_at(&self, _: u32, n: u64) -> Option<u32> {
            (n < 100).then_some(n as u32 * 2)
        }
        fn col_at(&self, _: u32, n: u64) -> Option<u32> {
            (n < 100).then_some(n as u32)
        }
    }

    #[test]
    fn tokens_round_trip_and_render() {
        let t = Token {
            prefix: "'My sheet'!".into(),
            sheet: 5,
            first: Corner {
                row: Some((1, true)),
                col: Some((2, false)),
            },
            last: Some(Corner {
                row: Some((3, false)),
                col: Some((4, true)),
            }),
        };
        let f = format!("SUM({})+{{1,2;3,4}}&\"{{s3|r1,c1}}\"", t.encode());
        let p = pieces(&f).unwrap();
        assert_eq!(join(&p), f);
        assert_eq!(
            render(&f, 3, &One).unwrap(),
            "SUM('My sheet'!B$2:$D6)+{1,2;3,4}&\"{s3|r1,c1}\""
        );
        let whole = Token {
            prefix: String::new(),
            sheet: 3,
            first: Corner {
                row: None,
                col: Some((1, true)),
            },
            last: Some(Corner {
                row: None,
                col: Some((1, true)),
            }),
        };
        assert_eq!(render(&whole.encode(), 3, &One).unwrap(), "$A:$A");
        assert_eq!(render(&whole.encode(), 5, &One).unwrap(), "Data!$A:$A");
        let gone = Token {
            prefix: "Data!".into(),
            sheet: 3,
            first: Corner {
                row: Some((500, false)),
                col: Some((1, false)),
            },
            last: None,
        };
        assert_eq!(render(&gone.encode(), 5, &One).unwrap(), "Data!#REF!");
        for bad in [
            "\u{1}\u{1f}s3|r1\u{2}",
            "\u{1}\u{1f}s3|,c1\u{2}",
            "\u{1}\u{1f}s3|r1,c1|,c2\u{2}",
            "\u{1}\u{1f}s3|r01,c1\u{2}",
            "\u{1}x\u{2}",
            "a\u{2}",
        ] {
            assert!(pieces(bad).is_none(), "{bad:?}");
        }
        assert_eq!(prefix_of("Data"), "Data!");
        assert_eq!(prefix_of("A1"), "'A1'!");
        assert_eq!(prefix_of("R1C1"), "'R1C1'!");
        assert_eq!(prefix_of("It's"), "'It''s'!");
        assert_eq!(prefix_sheet("'It''s'!").as_deref(), Some("It's"));
        assert!(holds_control("a\u{1}b") && !holds_control("a\tb\n"));
    }
}

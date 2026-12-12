//! A1 cell addresses as the file writes them (`B5`, `A1:C10`): rows from 1 to [`MAX_ROW`],
//! columns from 1 (`A`) to [`MAX_COL`] (`XFD`). Positions live only inside a version's model;
//! what crosses versions is a key ([`crate::keys`]).

use std::fmt;

/// The last row a worksheet has.
pub const MAX_ROW: u32 = 1_048_576;
/// The last column a worksheet has (`XFD`).
pub const MAX_COL: u32 = 16_384;

/// A column's number from its letters (`A` is 1, `XFD` is [`MAX_COL`]), ASCII letters of
/// either case; `None` past the last column or for anything else.
pub fn col_from_letters(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 3 {
        return None;
    }
    let mut n: u32 = 0;
    for b in s.bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        n = n * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1);
    }
    (n <= MAX_COL).then_some(n)
}

/// A column's letters (`1` is `A`). `0` gives an empty string.
pub fn col_letters(mut col: u32) -> String {
    let mut out = Vec::new();
    while col > 0 {
        let r = (col - 1) % 26;
        out.push(b'A' + r as u8);
        col = (col - 1) / 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// A row number from its digits, from 1 to [`MAX_ROW`].
pub fn row_from_digits(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 7 || !s.bytes().all(|b| b.is_ascii_digit()) || s.starts_with('0') {
        return None;
    }
    let n: u32 = s.parse().ok()?;
    (1..=MAX_ROW).contains(&n).then_some(n)
}

/// One cell's position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellRef {
    /// From 1.
    pub row: u32,
    /// From 1.
    pub col: u32,
}

impl CellRef {
    /// `B5` (no `$`), in bounds.
    pub fn parse(s: &str) -> Option<CellRef> {
        let split = s.find(|c: char| c.is_ascii_digit())?;
        let (letters, digits) = s.split_at(split);
        Some(CellRef {
            col: col_from_letters(letters)?,
            row: row_from_digits(digits)?,
        })
    }
}

impl fmt::Display for CellRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", col_letters(self.col), self.row)
    }
}

/// A rectangle of cells, `first` at its top left and `last` at its bottom right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Area {
    pub first: CellRef,
    pub last: CellRef,
}

impl Area {
    /// `A1` or `A1:C10` (no `$`), with the first corner above and left of the last (a single
    /// cell is an area of one).
    pub fn parse(s: &str) -> Option<Area> {
        let (a, b) = match s.split_once(':') {
            Some((a, b)) => (CellRef::parse(a)?, CellRef::parse(b)?),
            None => {
                let a = CellRef::parse(s)?;
                (a, a)
            }
        };
        (a.row <= b.row && a.col <= b.col).then_some(Area { first: a, last: b })
    }

    /// Whether `c` is inside.
    pub fn contains(&self, c: CellRef) -> bool {
        (self.first.row..=self.last.row).contains(&c.row)
            && (self.first.col..=self.last.col).contains(&c.col)
    }

    /// Its width in columns.
    pub fn width(&self) -> u32 {
        self.last.col - self.first.col + 1
    }
}

impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.first == self.last {
            write!(f, "{}", self.first)
        } else {
            write!(f, "{}:{}", self.first, self.last)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_round_trip_at_the_edges() {
        for (s, n) in [
            ("A", 1),
            ("Z", 26),
            ("AA", 27),
            ("AZ", 52),
            ("ZZ", 702),
            ("AAA", 703),
        ] {
            assert_eq!(col_from_letters(s), Some(n), "{s}");
            assert_eq!(col_letters(n), s);
        }
        assert_eq!(col_from_letters("XFD"), Some(MAX_COL));
        assert_eq!(col_from_letters("xfd"), Some(MAX_COL));
        assert_eq!(col_from_letters("XFE"), None);
        assert_eq!(col_from_letters("AAAA"), None);
        assert_eq!(col_from_letters(""), None);
        for n in 1..=MAX_COL {
            assert_eq!(col_from_letters(&col_letters(n)), Some(n));
        }
    }

    #[test]
    fn rows_are_bounded_and_without_leading_zeros() {
        assert_eq!(row_from_digits("1"), Some(1));
        assert_eq!(row_from_digits("1048576"), Some(MAX_ROW));
        for bad in ["0", "01", "1048577", "", "1a", "-1", "99999999"] {
            assert_eq!(row_from_digits(bad), None, "{bad}");
        }
    }

    #[test]
    fn areas_parse_and_print() {
        let a = Area::parse("B2:D5").unwrap();
        assert_eq!(
            (a.first.row, a.first.col, a.last.row, a.last.col),
            (2, 2, 5, 4)
        );
        assert_eq!(a.to_string(), "B2:D5");
        assert_eq!(Area::parse("C3").unwrap().to_string(), "C3");
        assert_eq!(Area::parse("D5:B2"), None, "corners reversed");
        assert_eq!(Area::parse("A1:"), None);
        assert_eq!(Area::parse("$A$1"), None, "no $ in an area attribute");
        assert!(a.contains(CellRef { row: 3, col: 3 }));
        assert!(!a.contains(CellRef { row: 6, col: 3 }));
    }
}

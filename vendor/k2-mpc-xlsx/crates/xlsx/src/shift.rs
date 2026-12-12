//! Row and column inserts and deletes as position maps ([`Shift`]), and what they do to a
//! reference, the way a spreadsheet app does it:
//!
//! - a cell below an insert moves down; a deleted cell is gone (a reference to it is `#REF!`);
//! - a range's corners move separately: an insert inside a range grows it, a delete inside
//!   shrinks it; a corner whose row is deleted moves to the nearest surviving row inside the
//!   range; a range left with nothing is `#REF!`;
//! - an insert at a range's first row moves the whole range down (the new rows are above it).
//!
//! References hold row and column keys across versions ([`crate::keys`]); in one file they
//! are positions, and a shift is how those positions follow an insert or a delete, so a
//! formula still points at the same cells afterwards.

use std::fmt::Write as _;

use crate::addr::{col_letters, Area, CellRef, MAX_COL, MAX_ROW};
use crate::formula::{Coord, Endpoint, Reference, Shape};

/// One insert or delete on an axis, in the coordinates it is applied to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AxisOp {
    /// `n` new rows (columns) at `at`; what was at `at` and after moves `n` on.
    Insert { at: u32, n: u32 },
    /// The `n` rows (columns) from `at` go; what was after moves `n` back.
    Delete { at: u32, n: u32 },
}

/// Where a position goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moved {
    At(u32),
    Deleted,
    /// Pushed past the sheet's last row (column).
    Off,
}

fn step(op: AxisOp, x: u32, max: u32) -> Moved {
    match op {
        AxisOp::Insert { at, n } if x >= at => {
            let y = u64::from(x) + u64::from(n);
            if y > u64::from(max) {
                Moved::Off
            } else {
                Moved::At(y as u32)
            }
        }
        AxisOp::Insert { .. } => Moved::At(x),
        AxisOp::Delete { at, n } if x >= at && u64::from(x) < u64::from(at) + u64::from(n) => {
            Moved::Deleted
        }
        AxisOp::Delete { at, n } if x >= at => Moved::At(x - n),
        AxisOp::Delete { .. } => Moved::At(x),
    }
}

/// A range corner through one op: a deleted first corner moves to what follows the deleted
/// rows, a deleted last corner to what precedes them (it may cross the first: then the
/// range is gone).
fn step_edge(op: AxisOp, x: u32, last: bool, max: u32) -> Option<i64> {
    match (step(op, x, max), op) {
        (Moved::At(y), _) => Some(i64::from(y)),
        (Moved::Off, _) => None,
        (Moved::Deleted, AxisOp::Delete { at, .. }) => Some(if last {
            i64::from(at) - 1
        } else {
            i64::from(at)
        }),
        (Moved::Deleted, _) => None,
    }
}

/// An insert would push something past the sheet's last row or column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffSheet;

/// A coordinate after a shift: `None` gone, else the new one (or none for a whole row or column).
type Slot = Result<Option<Option<Coord>>, OffSheet>;

/// The inserts and deletes on one sheet, in order: each op is in the coordinates left by the
/// ones before it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Shift {
    pub rows: Vec<AxisOp>,
    pub cols: Vec<AxisOp>,
}

fn through(ops: &[AxisOp], x: u32, max: u32) -> Moved {
    let mut x = x;
    for op in ops {
        match step(*op, x, max) {
            Moved::At(y) => x = y,
            other => return other,
        }
    }
    Moved::At(x)
}

fn through_edge(ops: &[AxisOp], x: u32, last: bool, max: u32) -> Option<i64> {
    let mut x = i64::from(x);
    for op in ops {
        if x < 1 || x > i64::from(max) {
            return Some(x);
        }
        x = step_edge(*op, x as u32, last, max)?;
    }
    Some(x)
}

impl Shift {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.cols.is_empty()
    }

    /// Where a row goes.
    pub fn row(&self, x: u32) -> Moved {
        through(&self.rows, x, MAX_ROW)
    }

    /// Where a column goes.
    pub fn col(&self, x: u32) -> Moved {
        through(&self.cols, x, MAX_COL)
    }

    /// Where a cell goes: `None` when deleted; `Err` when pushed off the sheet.
    pub fn cell(&self, c: CellRef) -> Result<Option<CellRef>, OffSheet> {
        match (self.row(c.row), self.col(c.col)) {
            (Moved::Off, _) | (_, Moved::Off) => Err(OffSheet),
            (Moved::At(row), Moved::At(col)) => Ok(Some(CellRef { row, col })),
            _ => Ok(None),
        }
    }

    /// Where a range goes: `None` when nothing of it is left; `Err` when pushed off.
    pub fn area(&self, a: Area) -> Result<Option<Area>, OffSheet> {
        let r0 = through_edge(&self.rows, a.first.row, false, MAX_ROW).ok_or(OffSheet)?;
        let r1 = through_edge(&self.rows, a.last.row, true, MAX_ROW).ok_or(OffSheet)?;
        let c0 = through_edge(&self.cols, a.first.col, false, MAX_COL).ok_or(OffSheet)?;
        let c1 = through_edge(&self.cols, a.last.col, true, MAX_COL).ok_or(OffSheet)?;
        if r0 > r1 || c0 > c1 || r0 < 1 || c0 < 1 {
            return Ok(None);
        }
        Ok(Some(Area {
            first: CellRef {
                row: r0 as u32,
                col: c0 as u32,
            },
            last: CellRef {
                row: r1 as u32,
                col: c1 as u32,
            },
        }))
    }

    /// A reference's text after the shift (its prefix as written, then its corners, or
    /// `#REF!`), and whether it changed. `text` is the formula's text.
    pub fn reference(&self, text: &str, r: &Reference) -> Result<(String, bool), OffSheet> {
        let mut out = text[r.prefix.clone()].to_owned();
        let coord = |c: Option<Coord>, ops: &[AxisOp], last: bool, max: u32| -> Slot {
            // Ok(None): gone; Ok(Some(c)): the new coordinate
            match c {
                None => Ok(Some(None)),
                Some(c) => {
                    let y = if r.shape == Shape::Cell {
                        match through(ops, c.index, max) {
                            Moved::At(y) => i64::from(y),
                            Moved::Deleted => return Ok(None),
                            Moved::Off => return Err(OffSheet),
                        }
                    } else {
                        through_edge(ops, c.index, last, max).ok_or(OffSheet)?
                    };
                    Ok(Some(Some(Coord {
                        index: y.clamp(0, i64::from(u32::MAX)) as u32,
                        abs: c.abs,
                    })))
                }
            }
        };
        let corner = |e: &Endpoint, last: bool| -> Result<Option<Endpoint>, OffSheet> {
            let row = coord(e.row, &self.rows, last, MAX_ROW)?;
            let col = coord(e.col, &self.cols, last, MAX_COL)?;
            Ok(match (row, col) {
                (Some(row), Some(col)) => Some(Endpoint { row, col }),
                _ => None,
            })
        };
        let a = corner(&r.first, false)?;
        let b = corner(&r.last, true)?;
        let ok = match (&a, &b) {
            (Some(a), Some(b)) => {
                let lt = |x: Option<Coord>, y: Option<Coord>| match (x, y) {
                    (Some(x), Some(y)) => x.index <= y.index && x.index >= 1,
                    _ => true,
                };
                lt(a.row, b.row) && lt(a.col, b.col)
            }
            _ => false,
        };
        match (a, b) {
            (Some(a), Some(b)) if ok => {
                write_corner(&mut out, &a);
                if r.shape != Shape::Cell {
                    out.push(':');
                    write_corner(&mut out, &b);
                }
            }
            _ => out.push_str("#REF!"),
        }
        let changed = out != text[r.span.clone()];
        Ok((out, changed))
    }
}

fn write_corner(out: &mut String, e: &Endpoint) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formula::parse;

    fn rows(ops: &[AxisOp]) -> Shift {
        Shift {
            rows: ops.to_vec(),
            cols: Vec::new(),
        }
    }

    fn redo(sh: &Shift, text: &str) -> String {
        let p = parse(text, 64).unwrap();
        crate::emit::rewrite_refs(text, &p, |r| sh.reference(text, r).unwrap().0)
    }

    #[test]
    fn cells_and_ranges_follow_an_insert() {
        let sh = rows(&[AxisOp::Insert { at: 3, n: 2 }]);
        assert_eq!(
            redo(&sh, "A1+A3+$B$5+SUM(A2:A4)+SUM(A3:A9)+SUM(1:1)+S!A3"),
            "A1+A5+$B$7+SUM(A2:A6)+SUM(A5:A11)+SUM(1:1)+S!A5"
        );
    }

    #[test]
    fn deletes_shrink_ranges_and_break_cells() {
        let sh = rows(&[AxisOp::Delete { at: 3, n: 2 }]);
        assert_eq!(
            redo(&sh, "A3+A5+SUM(A1:A10)+SUM(A3:A4)+SUM(A4:A6)+SUM(A2:A3)"),
            "#REF!+A3+SUM(A1:A8)+SUM(#REF!)+SUM(A3:A4)+SUM(A2:A2)"
        );
        assert_eq!(redo(&sh, "Other!A4"), "Other!#REF!");
    }

    #[test]
    fn columns_too_and_ops_compose() {
        let sh = Shift {
            rows: vec![AxisOp::Delete { at: 1, n: 1 }],
            cols: vec![
                AxisOp::Insert { at: 2, n: 1 },
                AxisOp::Delete { at: 5, n: 1 },
            ],
        };
        assert_eq!(
            redo(&sh, "A2+B2+$D$3+SUM(A:F)+E2"),
            "A1+C1+#REF!+SUM(A:F)+E1"
        );
        assert_eq!(sh.row(1), Moved::Deleted);
        assert_eq!(sh.col(2), Moved::At(3));
        let off = rows(&[AxisOp::Insert { at: 1, n: 1 }]);
        assert_eq!(off.row(MAX_ROW), Moved::Off);
        assert!(off.area(Area::parse("A1:A1048576").unwrap()).is_err());
    }
}

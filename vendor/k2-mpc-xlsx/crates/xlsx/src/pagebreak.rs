//! A sheet's manual page breaks (`rowBreaks`, `colBreaks`) and how they move with a row or
//! column insert or delete.
//!
//! A break's `id` is the row (column) it sits above (left of), from 0: so it sits between rows
//! `id` and `id + 1`, counted from 1. Moves that are exact:
//!
//! - an insert at or above row `id`, or a delete wholly above it: the break moves by the count;
//! - an insert or delete wholly below row `id + 1`: nothing moves.
//!
//! An insert at row `id + 1` (between the break and the row below it) and a delete of either row
//! beside the break are refused: which side the app keeps the break on there isn't something
//! the file says. A break over part of the sheet (its `min` and `max` not the whole other axis)
//! refuses every shift of its sheet: those bounds would move too.

use roxmltree::Node;

use crate::drawing::Cut;
use crate::shift::AxisOp;

/// One break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Brk {
    /// From 0: it sits above (left of) this row (column).
    pub id: u32,
    pub min: Option<u32>,
    pub max: Option<u32>,
}

impl Brk {
    /// A `brk` element.
    pub fn of(n: Node<'_, '_>) -> Option<Brk> {
        if n.tag_name().name() != "brk" {
            return None;
        }
        let num = |a: &str| -> Option<Option<u32>> {
            match n.attribute(a) {
                None => Some(None),
                Some(v) => v.parse().ok().map(Some),
            }
        };
        Some(Brk {
            id: num("id")?.unwrap_or(0),
            min: num("min")?,
            max: num("max")?,
        })
    }

    /// The rows (columns) beside it, from 1, that are on the sheet.
    pub fn sides(&self, max: u32) -> Vec<u32> {
        [self.id, self.id.saturating_add(1)]
            .into_iter()
            .filter(|x| (1..=max).contains(x))
            .collect()
    }

    /// Over part of the sheet: `other_max` is the other axis's last (from 1).
    pub fn partial(&self, other_max: u32) -> bool {
        self.min.is_some_and(|m| m > 0) || self.max.is_some_and(|m| m.saturating_add(1) < other_max)
    }
}

/// A sheet's breaks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Breaks {
    pub rows: Vec<Brk>,
    pub cols: Vec<Brk>,
    /// A break that doesn't read: no shift.
    pub unreadable: bool,
}

/// A break's `id` through one op, or why it can't move exactly.
pub fn step(id: u32, op: AxisOp, max: u32) -> Result<u32, Cut> {
    match op {
        AxisOp::Insert { at, n } if at <= id => {
            let y = u64::from(id) + u64::from(n);
            if y >= u64::from(max) {
                Err(Cut(
                    "the insert would push a page break off the sheet".into()
                ))
            } else {
                Ok(y as u32)
            }
        }
        AxisOp::Insert { at, .. } if at == id + 1 => Err(Cut(
            "the insert falls between a page break and the row below it".into(),
        )),
        AxisOp::Insert { .. } => Ok(id),
        AxisOp::Delete { at, n } if u64::from(at) + u64::from(n) <= u64::from(id) => Ok(id - n),
        AxisOp::Delete { at, .. } if at > id + 1 => Ok(id),
        AxisOp::Delete { .. } => Err(Cut("the delete takes a row beside a page break".into())),
    }
}

/// A break's `id` through a list of ops.
pub fn through(id: u32, ops: &[AxisOp], max: u32) -> Result<u32, Cut> {
    let mut x = id;
    for op in ops {
        x = step(x, *op, max)?;
    }
    if crate::mutant::active("BreaksStay") {
        return Ok(id);
    }
    Ok(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_move_where_the_side_is_clear() {
        let ins = |at, n| AxisOp::Insert { at, n };
        let del = |at, n| AxisOp::Delete { at, n };
        let m = 1_048_576;
        assert_eq!(step(10, ins(3, 2), m), Ok(12));
        assert_eq!(step(10, ins(10, 1), m), Ok(11));
        assert!(step(10, ins(11, 1), m).is_err());
        assert_eq!(step(10, ins(12, 1), m), Ok(10));
        assert_eq!(step(10, del(2, 3), m), Ok(7));
        assert!(step(10, del(9, 2), m).is_err());
        assert!(step(10, del(11, 1), m).is_err());
        assert_eq!(step(10, del(12, 5), m), Ok(10));
    }
}

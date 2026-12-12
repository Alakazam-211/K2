//! A sheet's drawing (pictures, charts, shapes placed on its cells) and how its anchors move
//! with a row or column insert or delete, where the move is exact.
//!
//! An anchor names the cells a drawing object sits on, from 0 (`from`, and `to` for a
//! two-cell anchor), each with an offset inside its cell. How a spreadsheet app moves it is set
//! by its `editAs` (`twoCell` by default): **move and size with cells**, **move but don't size**
//! (`oneCell`, and every one-cell anchor), or **don't move** (`absolute`). Only these moves are
//! made, each exactly what the app does, the offsets kept:
//!
//! - an insert or delete wholly after the object's last row (column): nothing moves;
//! - an insert at or before its first row, or a delete wholly before it: the object moves by the
//!   count, both corners;
//! - an insert inside it (after its first row, at or before its last) for a two-cell object that
//!   moves and sizes: its last corner moves, so it grows by the count.
//!
//! Everything else is refused: an insert inside an object that keeps its size (the app keeps
//! its size in pixels, which the rows' heights decide), any delete that cuts it, and any shift
//! before an object that doesn't move (its cells would be the ones under it in pixels). An
//! absolute anchor names no cell and never moves. A shape's cell link (`textlink`, a formula)
//! is rewritten as a cell's formula is, whichever sheet shifts.

use std::ops::Range;

use k2_mpc_opc::Limits;
use roxmltree::Node;

use crate::addr::{CellRef, MAX_COL, MAX_ROW};
use crate::shift::{AxisOp, Shift};

/// How an object moves with its cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnchorMode {
    /// Move and size with cells (a two-cell anchor's default).
    TwoCell,
    /// Move but don't size (a one-cell anchor, or `editAs="oneCell"`).
    OneCell,
    /// Don't move or size (`editAs="absolute"`).
    Absolute,
}

impl AnchorMode {
    pub fn word(self) -> &'static str {
        match self {
            AnchorMode::TwoCell => "two",
            AnchorMode::OneCell => "one",
            AnchorMode::Absolute => "abs",
        }
    }
    pub fn parse(s: &str) -> Option<AnchorMode> {
        Some(match s {
            "two" => AnchorMode::TwoCell,
            "one" => AnchorMode::OneCell,
            "abs" => AnchorMode::Absolute,
            _ => return None,
        })
    }
}

/// One anchored object: its cells, from 1 (`to` is `from` for a one-cell anchor).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Anchor {
    pub mode: AnchorMode,
    pub from: CellRef,
    pub to: CellRef,
}

/// A sheet's drawing part, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Drawing {
    /// The part, as named in the package.
    pub part: String,
    /// Every anchored object, in the part's order (an alternate content's choices each).
    pub anchors: Vec<Anchor>,
    /// A shape's text is linked to a cell: its link is rewritten with every shift.
    pub textlink: bool,
    /// The part didn't read, or an anchor's cells are out of the sheet: no shift.
    pub unreadable: bool,
}

/// A shift that can't move an object exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut(pub String);

fn local<'a>(n: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

fn cell_of(n: Node<'_, '_>) -> Option<CellRef> {
    let num = |x: &str| -> Option<u32> {
        local(n, x)?
            .text()?
            .trim()
            .parse::<u32>()
            .ok()?
            .checked_add(1)
    };
    let (row, col) = (num("row")?, num("col")?);
    (row <= MAX_ROW && col <= MAX_COL).then_some(CellRef { row, col })
}

fn anchor_of(n: Node<'_, '_>) -> Option<Option<Anchor>> {
    match n.tag_name().name() {
        "twoCellAnchor" => {
            let mode = match n.attribute("editAs").unwrap_or("twoCell") {
                "twoCell" => AnchorMode::TwoCell,
                "oneCell" => AnchorMode::OneCell,
                "absolute" => AnchorMode::Absolute,
                _ => return None,
            };
            Some(Some(Anchor {
                mode,
                from: cell_of(local(n, "from")?)?,
                to: cell_of(local(n, "to")?)?,
            }))
        }
        "oneCellAnchor" => {
            let from = cell_of(local(n, "from")?)?;
            Some(Some(Anchor {
                mode: AnchorMode::OneCell,
                from,
                to: from,
            }))
        }
        _ => Some(None),
    }
}

/// A drawing part's anchors.
pub fn read(part: &str, bytes: &[u8], lim: &Limits) -> Drawing {
    let mut d = Drawing {
        part: part.to_owned(),
        ..Drawing::default()
    };
    let Ok(doc) = k2_mpc_opc::xml::parse_part(part, bytes, lim) else {
        d.unreadable = true;
        return d;
    };
    for n in doc.descendants().filter(|n| n.is_element()) {
        if matches!(n.tag_name().name(), "twoCellAnchor" | "oneCellAnchor") {
            match anchor_of(n) {
                Some(Some(a)) => d.anchors.push(a),
                _ => d.unreadable = true,
            }
        }
        if n.attributes()
            .any(|a| a.name() == "textlink" && !a.value().is_empty())
        {
            d.textlink = true;
        }
    }
    d
}

/// One axis of an object's span through one op, or why it can't move exactly. `a..=b` from 1.
pub fn span_step(
    mode: AnchorMode,
    a: u32,
    b: u32,
    op: AxisOp,
    max: u32,
) -> Result<(u32, u32), Cut> {
    let off = |x: u32, n: u32| -> Result<u32, Cut> {
        let y = u64::from(x) + u64::from(n);
        if y > u64::from(max) {
            Err(Cut("the insert would push a drawing off the sheet".into()))
        } else {
            Ok(y as u32)
        }
    };
    match op {
        AxisOp::Insert { at, .. } | AxisOp::Delete { at, .. } if at > b => Ok((a, b)),
        _ if mode == AnchorMode::Absolute => Err(Cut(
            "a drawing that doesn't move with its cells sits after the change: its cells can't \
             be worked out without the rows' heights"
                .into(),
        )),
        AxisOp::Insert { at, n } if at <= a => Ok((off(a, n)?, off(b, n)?)),
        AxisOp::Insert { n, .. } if mode == AnchorMode::TwoCell => Ok((a, off(b, n)?)),
        AxisOp::Insert { .. } => Err(Cut(
            "the insert falls inside a drawing that keeps its size".into()
        )),
        AxisOp::Delete { at, n } if u64::from(at) + u64::from(n) <= u64::from(a) => {
            Ok((a - n, b - n))
        }
        AxisOp::Delete { .. } => Err(Cut("the delete cuts through a drawing".into())),
    }
}

/// An anchor through a sheet's shift, or why it can't move exactly.
pub fn moved(x: &Anchor, sh: &Shift) -> Result<Anchor, Cut> {
    let (mut r0, mut r1) = (x.from.row, x.to.row);
    for op in &sh.rows {
        (r0, r1) = span_step(x.mode, r0, r1, *op, MAX_ROW)?;
    }
    let (mut c0, mut c1) = (x.from.col, x.to.col);
    for op in &sh.cols {
        (c0, c1) = span_step(x.mode, c0, c1, *op, MAX_COL)?;
    }
    Ok(Anchor {
        mode: x.mode,
        from: CellRef { row: r0, col: c0 },
        to: CellRef { row: r1, col: c1 },
    })
}

/// A text link's new formula, or `None` when it stays.
pub type Link<'a> = dyn FnMut(&str) -> Result<Option<String>, String> + 'a;

/// A drawing part's text with every anchor moved by `sh` (when its sheet shifts) and every
/// shape's cell link (`textlink`, a formula) rewritten by `link`: `Ok(None)` when nothing
/// changes.
pub fn rewrite(
    part: &str,
    text: &str,
    sh: Option<&Shift>,
    link: &mut Link<'_>,
    lim: &Limits,
) -> Result<Option<String>, Cut> {
    let doc = k2_mpc_opc::xml::parse_part(part, text.as_bytes(), lim)
        .map_err(|d| Cut(format!("the drawing doesn't read: {d}")))?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        if let Some(t) = n.attributes().find(|a| a.name() == "textlink") {
            if !t.value().is_empty() && !crate::mutant::active("TextlinkStays") {
                if let Some(new) = link(t.value()).map_err(Cut)? {
                    edits.push((t.range_value(), k2_mpc_opc::xml::escape_attr(&new)));
                }
            }
        }
        let Some(sh) = sh else {
            continue;
        };
        let Some(Some(a)) = anchor_of(n) else {
            if matches!(n.tag_name().name(), "twoCellAnchor" | "oneCellAnchor") {
                return Err(Cut("a drawing anchor this pack can't read".into()));
            }
            continue;
        };
        let to = moved(&a, sh)?;
        if crate::mutant::active("AnchorsStay") {
            continue;
        }
        let mut put = |corner: &str, c: CellRef| -> Result<(), Cut> {
            let Some(e) = local(n, corner) else {
                return Ok(());
            };
            for (name, v) in [("row", c.row - 1), ("col", c.col - 1)] {
                let t = local(e, name)
                    .and_then(|x| x.first_child())
                    .filter(|x| x.is_text())
                    .ok_or_else(|| Cut("a drawing anchor without its number".into()))?;
                let now = t.text().unwrap_or("").trim();
                if now != v.to_string() {
                    edits.push((t.range(), v.to_string()));
                }
            }
            Ok(())
        };
        put("from", to.from)?;
        if n.tag_name().name() == "twoCellAnchor" {
            put("to", to.to)?;
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = text.to_owned();
    for (r, v) in edits {
        out.replace_range(r, &v);
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_move_as_the_app_moves_them() {
        use AnchorMode::*;
        let ins = |at, n| AxisOp::Insert { at, n };
        let del = |at, n| AxisOp::Delete { at, n };
        assert_eq!(span_step(TwoCell, 5, 9, ins(10, 2), MAX_ROW), Ok((5, 9)));
        assert_eq!(span_step(TwoCell, 5, 9, ins(5, 2), MAX_ROW), Ok((7, 11)));
        assert_eq!(span_step(TwoCell, 5, 9, ins(7, 2), MAX_ROW), Ok((5, 11)));
        assert!(span_step(OneCell, 5, 9, ins(7, 2), MAX_ROW).is_err());
        assert_eq!(span_step(OneCell, 5, 9, ins(1, 2), MAX_ROW), Ok((7, 11)));
        assert_eq!(span_step(OneCell, 5, 9, del(1, 4), MAX_ROW), Ok((1, 5)));
        assert!(span_step(TwoCell, 5, 9, del(2, 4), MAX_ROW).is_err());
        assert!(span_step(TwoCell, 5, 9, del(9, 1), MAX_ROW).is_err());
        assert_eq!(span_step(Absolute, 5, 9, del(10, 3), MAX_ROW), Ok((5, 9)));
        assert!(span_step(Absolute, 5, 9, ins(1, 1), MAX_ROW).is_err());
        assert!(span_step(TwoCell, 5, MAX_ROW, ins(1, 1), MAX_ROW).is_err());
    }
}

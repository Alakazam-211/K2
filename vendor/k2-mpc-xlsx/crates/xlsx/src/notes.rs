//! A sheet's comments (notes and threaded comments) and how they move with a row or column
//! insert or delete.
//!
//! A comment is held in up to three parts: the comments part (`comment ref="B2"`), the threaded
//! comments part (`threadedComment ref="B2"`, a reply with the same `ref`), and the legacy
//! drawing (VML) whose note shape names the cell (`x:Row`, `x:Column`, from 0) and places its
//! box (`x:Anchor`: left column, offset, top row, offset, right column, offset, bottom row,
//! offset). The box moves as its `x:MoveWithCells` and `x:SizeWithCells` say (both: move and
//! size; move only: keep the size; neither: don't move), by [`crate::drawing`]'s rules.
//!
//! - **The cell moves:** every `ref`, and the shape's row and column, to the cell's new place.
//! - **The cell goes** (a delete through it): the comment goes with it, from every part, as a
//!   spreadsheet app removes it.
//! - **The box** moves exactly or the shift is refused (an insert inside a box that keeps its
//!   size, a delete through a box whose cell stays, a shift before a box that doesn't move).
//!
//! **Form controls** in the same legacy drawing (buttons, check boxes, lists: any other
//! `ObjectType`) are boxes placed by the same `x:Anchor`, moved by the same rules. A control
//! linked to cells (`x:FmlaLink`, `x:FmlaRange`, `x:FmlaTxbx`, `x:FmlaGroup`, `x:FmlaPict`)
//! refuses every shift of its sheet, and so does a legacy drawing that doesn't read.

use std::ops::Range;

use k2_mpc_opc::{name, Limits, OpcPackage};
use roxmltree::Node;

use crate::addr::CellRef;
use crate::drawing::{self, Anchor, AnchorMode, Cut};
use crate::shift::{OffSheet, Shift};

/// The relationship type of threaded comments.
pub const REL_THREADED: &str =
    "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";

/// One comment: its cell, and its note shape's box when it has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    pub cell: CellRef,
    pub shape: Option<Anchor>,
}

/// A sheet's comments, read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Notes {
    /// The parts, by key.
    pub comments: Option<String>,
    pub threaded: Option<String>,
    pub vml: Option<String>,
    /// Every commented cell, each once, with the note shape's box.
    pub notes: Vec<Note>,
    /// A part didn't read: no shift.
    pub unreadable: bool,
    /// The legacy drawing's form controls (shapes that aren't notes): their kind and box.
    pub controls: Vec<(String, Option<Anchor>)>,
    /// The kinds of the controls linked to cells: no shift.
    pub linked: Vec<String>,
}

fn local<'a>(n: Node<'a, 'a>, nm: &str) -> Option<Node<'a, 'a>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name() == nm)
}

fn num(n: Node<'_, '_>, nm: &str) -> Option<u32> {
    local(n, nm)?.text()?.trim().parse().ok()
}

/// What a legacy drawing's shape is.
enum Kind {
    Note(CellRef, Option<Anchor>),
    /// A form control: its kind, box, and whether it is linked to cells.
    Control(String, Option<Anchor>, bool),
}

/// A shape's client data: a note's cell and box, or a control's kind and box; `None` for a
/// shape with no client data; `Err` when it can't be read.
fn note_of(shape: Node<'_, '_>) -> Option<Result<Kind, ()>> {
    let cd = local(shape, "ClientData")?;
    let anchor = match anchor_of(cd) {
        Ok(a) => a,
        Err(()) => return Some(Err(())),
    };
    let kind = cd.attribute("ObjectType").unwrap_or("");
    if kind != "Note" {
        let linked = ["FmlaLink", "FmlaRange", "FmlaTxbx", "FmlaGroup", "FmlaPict"]
            .iter()
            .any(|f| local(cd, f).is_some());
        return Some(Ok(Kind::Control(kind.to_owned(), anchor, linked)));
    }
    let (Some(r), Some(c)) = (num(cd, "Row"), num(cd, "Column")) else {
        return Some(Err(()));
    };
    let cell = CellRef {
        row: r + 1,
        col: c + 1,
    };
    Some(Ok(Kind::Note(cell, anchor)))
}

/// A client data's box, as its flags say it moves.
fn anchor_of(cd: Node<'_, '_>) -> Result<Option<Anchor>, ()> {
    Ok(match local(cd, "Anchor").and_then(|a| a.text()) {
        None => None,
        Some(t) => {
            let v: Vec<u32> = t
                .split(',')
                .map(|x| x.trim().parse())
                .collect::<Result<_, _>>()
                .map_err(|_| ())?;
            if v.len() != 8 {
                return Err(());
            }
            let mode = match (
                local(cd, "MoveWithCells").is_some(),
                local(cd, "SizeWithCells").is_some(),
            ) {
                (true, true) => AnchorMode::TwoCell,
                (true, false) => AnchorMode::OneCell,
                _ => AnchorMode::Absolute,
            };
            Some(Anchor {
                mode,
                from: CellRef {
                    row: v[2] + 1,
                    col: v[0] + 1,
                },
                to: CellRef {
                    row: v[6] + 1,
                    col: v[4] + 1,
                },
            })
        }
    })
}

fn shapes<'a>(doc: &'a roxmltree::Document<'a>) -> impl Iterator<Item = Node<'a, 'a>> {
    doc.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "shape")
}

fn refs(pkg: &OpcPackage<'_>, key: &str, elem: &str, lim: &Limits) -> Result<Vec<CellRef>, ()> {
    let bytes = pkg.content(key).ok_or(())?;
    let doc = k2_mpc_opc::xml::parse_part(key, bytes, lim).map_err(|_| ())?;
    doc.descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == elem)
        .map(|n| CellRef::parse(n.attribute("ref").unwrap_or("")).ok_or(()))
        .collect()
}

/// A sheet's comments, from its part's relationships and its `legacyDrawing`'s.
pub fn read(
    pkg: &OpcPackage<'_>,
    sheet_part: &str,
    legacy_rid: Option<&str>,
    lim: &Limits,
) -> Option<Notes> {
    let rels = pkg.relationships(sheet_part, lim).ok()??;
    let base = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";
    let target = |t: &str| {
        rels.list
            .iter()
            .find(|r| r.rel_type == t)
            .and_then(|r| r.target_key(sheet_part))
    };
    let mut n = Notes {
        comments: target(&format!("{base}comments")),
        threaded: target(REL_THREADED),
        vml: legacy_rid.and_then(|id| {
            rels.list
                .iter()
                .find(|r| r.id == id)
                .and_then(|r| r.target_key(sheet_part))
        }),
        ..Notes::default()
    };
    if n.comments.is_none() && n.threaded.is_none() && n.vml.is_none() {
        return None;
    }
    let mut cells: Vec<CellRef> = Vec::new();
    for (k, e) in [(&n.comments, "comment"), (&n.threaded, "threadedComment")] {
        if let Some(k) = k {
            match refs(pkg, k, e, lim) {
                Ok(v) => cells.extend(v),
                Err(()) => n.unreadable = true,
            }
        }
    }
    let mut boxes: Vec<(CellRef, Anchor)> = Vec::new();
    if let Some(k) = &n.vml {
        match pkg
            .content(k)
            .map(|b| k2_mpc_opc::xml::parse_part(k, b, lim))
        {
            Some(Ok(doc)) => {
                for s in shapes(&doc) {
                    match note_of(s) {
                        None => {}
                        Some(Ok(Kind::Note(cell, a))) => {
                            cells.push(cell);
                            if let Some(a) = a {
                                boxes.push((cell, a));
                            }
                        }
                        Some(Ok(Kind::Control(kind, a, linked))) => {
                            if linked {
                                n.linked.push(kind.clone());
                            }
                            n.controls.push((kind, a));
                        }
                        Some(Err(())) => n.unreadable = true,
                    }
                }
            }
            _ => n.unreadable = true,
        }
    }
    cells.sort_unstable();
    cells.dedup();
    n.notes = cells
        .into_iter()
        .map(|cell| Note {
            cell,
            shape: boxes.iter().find(|(c, _)| *c == cell).map(|(_, a)| *a),
        })
        .collect();
    Some(n)
}

/// Where a commented cell goes: `Ok(None)` when the shift deletes it.
fn moved_cell(c: CellRef, sh: &Shift) -> Result<Option<CellRef>, Cut> {
    sh.cell(c)
        .map_err(|OffSheet| Cut("the insert would push a comment off the sheet".into()))
}

/// Check every comment's move (its box where its cell stays) and every control's box.
pub fn check(n: &Notes, sh: &Shift) -> Result<(), Cut> {
    for (_, a) in &n.controls {
        if let Some(a) = a {
            drawing::moved(a, sh)?;
        }
    }
    for note in &n.notes {
        if moved_cell(note.cell, sh)?.is_some() {
            if let Some(a) = &note.shape {
                drawing::moved(a, sh)?;
            }
        }
    }
    Ok(())
}

fn splice(text: &str, mut edits: Vec<(Range<usize>, String)>) -> String {
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start));
    let mut out = text.to_owned();
    for (r, v) in edits {
        out.replace_range(r, &v);
    }
    out
}

fn ref_part(
    text: &str,
    key: &str,
    elem: &str,
    sh: &Shift,
    lim: &Limits,
) -> Result<Option<String>, Cut> {
    let doc = k2_mpc_opc::xml::parse_part(key, text.as_bytes(), lim)
        .map_err(|d| Cut(format!("{key} doesn't read: {d}")))?;
    let mut edits = Vec::new();
    for e in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == elem)
    {
        let a = e
            .attribute_node("ref")
            .ok_or_else(|| Cut(format!("a {elem} without its cell")))?;
        let c = CellRef::parse(a.value()).ok_or_else(|| Cut(format!("a {elem}'s cell")))?;
        match moved_cell(c, sh)? {
            Some(to) if to != c => edits.push((a.range_value(), to.to_string())),
            Some(_) => {}
            None if crate::mutant::active("CommentOrphaned") => {}
            None => edits.push((e.range(), String::new())),
        }
    }
    Ok((!edits.is_empty()).then(|| splice(text, edits)))
}

/// A number list's items replaced in place (`2, 15, 0, 10`), keeping its spacing.
fn renumber(t: &str, new: &[(usize, u32)]) -> String {
    t.split(',')
        .enumerate()
        .map(|(i, part)| match new.iter().find(|(j, _)| *j == i) {
            Some((_, v)) => {
                let lead = &part[..part.len() - part.trim_start().len()];
                let trail = &part[part.trim_end().len()..];
                format!("{lead}{v}{trail}")
            }
            None => part.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn vml_part(text: &str, key: &str, sh: &Shift, lim: &Limits) -> Result<Option<String>, Cut> {
    let doc = k2_mpc_opc::xml::parse_part(key, text.as_bytes(), lim)
        .map_err(|d| Cut(format!("{key} doesn't read: {d}")))?;
    let mut edits = Vec::new();
    for s in shapes(&doc) {
        let (cell, anchor) = match note_of(s) {
            Some(Ok(Kind::Note(c, a))) => (Some(c), a),
            Some(Ok(Kind::Control(_, a, _))) => (None, a),
            _ => continue,
        };
        let cd = local(s, "ClientData").expect("client data");
        let Some(cell) = cell else {
            // a control: its box only
            if let Some(a) = anchor {
                box_edit(&mut edits, cd, &a, sh)?;
            }
            continue;
        };
        let Some(to) = moved_cell(cell, sh)? else {
            if !crate::mutant::active("CommentOrphaned") {
                edits.push((s.range(), String::new()));
            }
            continue;
        };
        for (nm, v) in [("Row", to.row - 1), ("Column", to.col - 1)] {
            let t = local(cd, nm)
                .and_then(|x| x.first_child())
                .filter(|x| x.is_text())
                .ok_or_else(|| Cut("a note shape without its cell".into()))?;
            if t.text().unwrap_or("").trim() != v.to_string() {
                edits.push((t.range(), v.to_string()));
            }
        }
        if let Some(a) = anchor {
            box_edit(&mut edits, cd, &a, sh)?;
        }
    }
    Ok((!edits.is_empty()).then(|| splice(text, edits)))
}

/// A shape's `x:Anchor` after the shift.
fn box_edit(
    edits: &mut Vec<(Range<usize>, String)>,
    cd: Node<'_, '_>,
    a: &Anchor,
    sh: &Shift,
) -> Result<(), Cut> {
    let b = drawing::moved(a, sh)?;
    if b != *a {
        let t = local(cd, "Anchor")
            .and_then(|x| x.first_child())
            .filter(|x| x.is_text())
            .ok_or_else(|| Cut("a shape's anchor without its numbers".into()))?;
        let new = renumber(
            t.text().unwrap_or(""),
            &[
                (0, b.from.col - 1),
                (2, b.from.row - 1),
                (4, b.to.col - 1),
                (6, b.to.row - 1),
            ],
        );
        edits.push((t.range(), new));
    }
    Ok(())
}

/// Every part of a sheet's comments after its shift, by key (only those that change).
pub fn rewrite(pkg: &OpcPackage<'_>, n: &Notes, sh: &Shift) -> Result<Vec<(String, String)>, Cut> {
    if crate::mutant::active("NotesStay") {
        return Ok(Vec::new());
    }
    let lim = Limits::default();
    let text = |k: &str| -> Result<&str, Cut> {
        let b = pkg
            .content(&name::key(k))
            .ok_or_else(|| Cut(format!("{k} is missing")))?;
        std::str::from_utf8(b).map_err(|_| Cut(format!("{k} isn't UTF-8")))
    };
    let mut out = Vec::new();
    if let Some(k) = &n.comments {
        if let Some(t) = ref_part(text(k)?, k, "comment", sh, &lim)? {
            out.push((k.clone(), t));
        }
    }
    if let Some(k) = &n.threaded {
        if let Some(t) = ref_part(text(k)?, k, "threadedComment", sh, &lim)? {
            out.push((k.clone(), t));
        }
    }
    if let Some(k) = &n.vml {
        if let Some(t) = vml_part(text(k)?, k, sh, &lim)? {
            out.push((k.clone(), t));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_list_keeps_its_spacing() {
        assert_eq!(
            renumber("2, 15, 0, 10, 4, 15, 4, 4", &[(2, 3), (6, 7)]),
            "2, 15, 3, 10, 4, 15, 7, 4"
        );
    }
}

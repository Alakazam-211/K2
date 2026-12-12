//! Why a sheet's rows and columns can't be inserted or deleted, whatever the shift
//! ([`blockers`]): the rules the emitter checks before any shift, and the live import marks
//! (`shift = 0`). A shift's own exactness (a drawing it would cut, columns inside a table) is
//! checked when it is made.
//!
//! - **Parts, scoped to the sheets they concern** ([`concerns`]): pivot tables block the sheet
//!   that owns them; a pivot cache the sheet its source names. Slicers and timelines block every
//!   sheet. Drawings and comments move with their sheet ([`crate::drawing`],
//!   [`crate::notes`]), charts' series references and shapes' cell links are rewritten wherever
//!   they are, and an external link caches another book's cells: none of them blocks.
//! - A drawing, comments or page breaks that don't read; form controls in the legacy drawing; a
//!   page break over part of the sheet ([`crate::pagebreak`]).
//! - A chart formula that can't be scanned (every sheet: the chart may name any).
//! - Extension formulas on any sheet, an element of the sheet this pack doesn't move, a data
//!   table.

use std::collections::{BTreeMap, BTreeSet};

use k2_mpc_opc::{name, Limits, OpcPackage};

use crate::emit::{HELD_PARTS, SHIFT_SAFE};
use crate::formula::SheetRef;
use crate::model::{FormulaKind, SheetKind, Workbook};

/// The category of a held part's key (`part:charts`), when it is one.
pub fn part_category(key: &str) -> Option<String> {
    HELD_PARTS
        .iter()
        .find(|p| key.starts_with(*p))
        .map(|p| format!("part:{}", p.trim_start_matches("xl/").trim_end_matches('/')))
}

/// Whether a part of this category blocks the sheets it concerns (`true`), every sheet (the
/// slicers and timelines), or none (drawings, charts, external links).
fn scoped_blocks(cat: &str) -> Option<bool> {
    match cat {
        "part:pivottables" | "part:pivotcache" => Some(true),
        "part:slicers" | "part:timelines" => Some(false),
        _ => None,
    }
}

fn rel_targets(pkg: &OpcPackage<'_>, source: &str, lim: &Limits) -> Vec<String> {
    match pkg.relationships(source, lim) {
        Ok(Some(r)) => r.list.iter().filter_map(|x| x.target_key(source)).collect(),
        _ => Vec::new(),
    }
}

/// A chart part's series formulas: the sheets they name, or `Err` when one can't be scanned.
pub fn chart_targets(
    pkg: &OpcPackage<'_>,
    wb: &Workbook,
    key: &str,
    lim: &Limits,
) -> Result<BTreeSet<usize>, String> {
    let mut out = BTreeSet::new();
    let Some(bytes) = pkg.content(key) else {
        return Ok(out);
    };
    let doc = k2_mpc_opc::xml::parse_part(key, bytes, lim).map_err(|d| d.to_string())?;
    for n in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "f")
    {
        let text = n.text().unwrap_or("");
        let p = crate::formula::parse(text, 4096).map_err(|e| format!("{key}: {e}"))?;
        for r in p.refs {
            match &r.sheet {
                SheetRef::Sheet(s) => out.extend(wb.sheet_by_name(s)),
                SheetRef::Sheets(..) => out.extend(0..wb.sheets.len()),
                _ => {}
            }
        }
    }
    Ok(out)
}

fn cache_target(pkg: &OpcPackage<'_>, wb: &Workbook, key: &str, lim: &Limits) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let Some(Ok(doc)) = pkg
        .content(key)
        .map(|b| k2_mpc_opc::xml::parse_part(key, b, lim))
    else {
        return (0..wb.sheets.len()).collect();
    };
    for n in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "worksheetSource")
    {
        match n.attribute("sheet") {
            Some(s) => out.extend(wb.sheet_by_name(s)),
            // a source by name or table: any sheet
            None => out.extend(0..wb.sheets.len()),
        }
    }
    out
}

/// Which sheets each held part concerns (by key): the sheets whose relationships name it (and a
/// drawing's charts), and the sheets a chart's formulas or a pivot cache's source name.
pub fn concerns(pkg: &OpcPackage<'_>, wb: &Workbook) -> BTreeMap<String, BTreeSet<usize>> {
    let lim = Limits::default();
    let mut out: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for k in pkg.parts.keys() {
        if part_category(k).is_some() {
            out.entry(k.clone()).or_default();
        }
    }
    for (i, s) in wb.sheets.iter().enumerate() {
        let own = name::key(&s.part);
        for t in rel_targets(pkg, &own, &lim) {
            if part_category(&t).is_some() {
                out.entry(t.clone()).or_default().insert(i);
            }
            if t.starts_with("xl/drawings/") {
                for c in rel_targets(pkg, &t, &lim) {
                    if part_category(&c).is_some() {
                        out.entry(c).or_default().insert(i);
                    }
                }
            }
        }
    }
    let keys: Vec<String> = out.keys().cloned().collect();
    for k in keys {
        let more = if k.starts_with("xl/charts/") {
            chart_targets(pkg, wb, &k, &lim).unwrap_or_default()
        } else if k.starts_with("xl/pivotcache/") {
            cache_target(pkg, wb, &k, &lim)
        } else {
            BTreeSet::new()
        };
        out.entry(k).or_default().extend(more);
    }
    out
}

/// Every sheet's blockers, by category (empty for a sheet whose rows and columns can shift,
/// and for a chart or dialog sheet).
pub fn blockers(pkg: &OpcPackage<'_>, wb: &Workbook) -> Vec<BTreeSet<String>> {
    let lim = Limits::default();
    let n = wb.sheets.len();
    let mut out = vec![BTreeSet::new(); n];
    let held = concerns(pkg, wb);
    let mut global: BTreeSet<String> = BTreeSet::new();
    for k in pkg.parts.keys() {
        if k.starts_with("xl/charts/") && chart_targets(pkg, wb, k, &lim).is_err() {
            global.insert("chart formulas".into());
        }
        if let Some(c) = part_category(k) {
            if scoped_blocks(&c) == Some(false) {
                global.insert(c);
            }
        }
    }
    for s in &wb.sheets {
        if let Some(t) = pkg
            .content(&name::key(&s.part))
            .and_then(|b| std::str::from_utf8(b).ok())
        {
            if t.contains("<xm:f") || t.contains("xm:sqref") {
                global.insert("extension formulas".into());
            }
        }
    }
    for (i, s) in wb.sheets.iter().enumerate() {
        if s.kind != SheetKind::Worksheet {
            continue;
        }
        let b = &mut out[i];
        b.extend(global.iter().cloned());
        for (k, who) in &held {
            let c = part_category(k).expect("a held part");
            if scoped_blocks(&c) == Some(true) && who.contains(&i) {
                b.insert(c);
            }
        }
        if s.drawing.as_ref().is_some_and(|d| d.unreadable) {
            b.insert("drawing unreadable".into());
        }
        if let Some(n) = &s.notes {
            if n.unreadable {
                b.insert("comments unreadable".into());
            }
            for k in &n.linked {
                b.insert(format!("form control linked to cells ({k})"));
            }
        }
        if s.breaks.unreadable {
            b.insert("page breaks unreadable".into());
        }
        let partial = s
            .breaks
            .rows
            .iter()
            .any(|x| x.partial(crate::addr::MAX_COL))
            || s.breaks
                .cols
                .iter()
                .any(|x| x.partial(crate::addr::MAX_ROW));
        if partial {
            b.insert("page break over part of the sheet".into());
        }
        let key = name::key(&s.part);
        match pkg
            .content(&key)
            .map(|bytes| k2_mpc_opc::xml::parse_part(&s.part, bytes, &lim))
        {
            Some(Ok(doc)) => {
                for c in doc.root_element().children().filter(|c| c.is_element()) {
                    let e = c.tag_name().name();
                    if !SHIFT_SAFE.contains(&e) {
                        b.insert(format!("element:{e}"));
                    }
                }
            }
            _ => {
                b.insert("sheet unreadable".into());
            }
        }
        let table = s.rows.iter().flat_map(|r| &r.cells).any(|c| {
            matches!(
                c.formula.as_ref().map(|f| &f.kind),
                Some(FormulaKind::DataTable)
            )
        });
        if table {
            b.insert("data table".into());
        }
    }
    out
}

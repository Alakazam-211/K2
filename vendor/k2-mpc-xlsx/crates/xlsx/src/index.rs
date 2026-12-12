//! The pack: reads one version of a workbook into the kit's structure index ([`IndexDraft`]),
//! as the PSD pack does for layers.
//!
//! **The tree.** A workbook root; under it each sheet in tab order, then the workbook's global
//! defined names. Under a sheet: one `rows` summary, one `cols` summary, the sheet's tables (in
//! its `tableParts` order), then the names scoped to it.
//!
//! **Not one node per cell, or per row.** A sheet can hold a million rows; the kit's index is
//! a tree of a few thousand nodes at most (its default cap is 100,000, and every node is
//! stored per version). Rows and cells are read by verbs from the model ([`mod@crate::read`]); the
//! index carries what a person navigates by and what changed: a sheet's keyed content digest
//! and its rows and columns as two summary nodes.
//!
//! **The node budget** is `1 + 3 × sheets + tables + names`, at most [`NODE_BUDGET`] (and the
//! kit's own cap, if lower). A workbook over it is recorded as not indexed (too many nodes),
//! never cut short.
//!
//! **Keys.** Native, in the kit's address grammar, from the format's own IDs:
//!
//! | Kind | Key | From |
//! |---|---|---|
//! | `workbook` | minted by the kit (there is one) | — |
//! | `sheet` | `@sheet:<sheetId>` | `sheetId`: unique, kept across renames and moves |
//! | `rows`, `cols` | `@sheet:<sheetId>/rows:all`, `@sheet:<sheetId>/cols:all` | the sheet's |
//! | `table` | `@table:<id>` | `table id`: unique in the workbook |
//! | `name` | `@name:<name>`, or `@sheet:<sheetId>/name:<name>` when scoped to a sheet | the name |
//!
//! A key the grammar can't hold (a name too long) is left to the kit to mint.
//!
//! **Hashes.** Raw digests through the kit's [`Digest`], which the kit keys before storing.
//! A sheet's record covers its name, state, kind, column formats, merged ranges and
//! dimension; its content covers every row's position and normal form
//! ([`crate::model::Row::normal_form`]). The `rows` node's record covers the rows' positions
//! and formats, its content their normal forms without positions, so rows that only moved
//! keep it. A table's content covers its range's cells, relative to the table. A name's
//! content covers what it refers to.

use std::io::Read;

use k2_mpc_base::index::{
    cut_text, Digest, DigestStream, DraftNode, IndexDraft, IndexLimits, IndexRefused, IndexSpec,
    IndexVerbs, NodeKey, INDEX_ATTR_VALUE_MAX, INDEX_NAME_MAX, INDEX_TEXT_MAX,
};
use k2_mpc_base::session::{BlobMerge, BlobPack};

use crate::addr::Area;
use crate::error::XlsxError;
use crate::limits::XlsxLimits;
use crate::model::{DefinedName, Sheet, SheetKind, Table, Value, Visibility, Workbook};

/// The pack's name in the index's key.
pub const PACK: &str = "xlsx";
/// The reader's output format: bump when what a file reads to changes, and the kit recomputes.
pub const FORMAT: u32 = 1;
/// The index verbs' names. No per-node export.
pub const VERBS: IndexVerbs = IndexVerbs::new(
    "sheet list",
    "sheet show",
    "sheet diff",
    "sheet blame",
    None,
);
/// The most nodes one workbook's index holds ([`crate::index`]: the budget).
pub const NODE_BUDGET: u32 = 16_384;

/// The pack for xlsx workbooks: the structure index, and the merge of an app's save by row.
/// Agents' whole-file writes stay the kit's tier 0 default (its lease and conflict copy keep
/// them safe); the pack's verbs are what agents use instead.
#[derive(Debug, Clone, Copy, Default)]
pub struct XlsxPack;

impl BlobPack for XlsxPack {
    fn can_merge(&self) -> bool {
        true
    }

    /// The merge of an app's save by row ([`crate::merge`]). Two guards keep it from ever
    /// losing work silently, until the kit has what each needs:
    /// - **the base (the stale save):** the kit's `base` is what the file last held, not
    ///   the version the app opened. When the kit has written since the app last saved (an
    ///   agent's write W1 in the file, a later one W2 pending), an app saving a buffer made
    ///   before W1 lacks W1's change, and a three-way merge from W1 reads that as the person
    ///   undoing it: W1's change would go with no conflict. From these bytes alone the pack
    ///   can't tell whether the kit wrote since the last outside save (`base` may be the kit's
    ///   write or the app's last save; both look the same), and the save's own base is never
    ///   known here, so every save that differs from the kit's version is a conflict: the kit
    ///   keeps both (the save current; the kit's version a version and a conflict copy).
    ///   This is the conservative rule until the kit's outside-editor bridge hands the pack the
    ///   base it knows, where the merge below runs again.
    /// - **held cells:** a merge that holds an agent's cell returns it with the merge
    ///   ([`crate::merge::Merged::conflicts`]); the kit has no store for those yet, so the
    ///   whole save is a conflict instead, and the agent's version stays whole in the kit.
    fn merge3_bytes(&self, base: &[u8], ours: &[u8], theirs: &[u8]) -> BlobMerge {
        if ours == theirs {
            return BlobMerge::Merged(ours.to_vec());
        }
        if !crate::mutant::active("xlsx_no_stale_guard") {
            return BlobMerge::Conflict;
        }
        match crate::merge::merge3(base, ours, theirs, &XlsxLimits::default()) {
            crate::merge::Outcome::Merged(m) if m.conflicts.is_empty() => {
                BlobMerge::Merged(m.bytes)
            }
            crate::merge::Outcome::Merged(_) | crate::merge::Outcome::Conflict(_) => {
                BlobMerge::Conflict
            }
            crate::merge::Outcome::Unsupported(_) => BlobMerge::Unsupported,
        }
    }

    fn index_spec(&self) -> Option<IndexSpec> {
        Some(IndexSpec::new(PACK, FORMAT, &VERBS))
    }

    fn index(
        &self,
        src: &mut dyn Read,
        size: u64,
        limits: &IndexLimits,
    ) -> Result<IndexDraft, IndexRefused> {
        index_xlsx(src, size, limits)
    }
}

fn unreadable(why: &str) -> IndexRefused {
    IndexRefused::Unreadable {
        why: why.to_owned(),
    }
}

/// A read's refusal as the kit's. The reasons are fixed text and stable codes: nothing from the
/// file.
fn refusal(e: XlsxError) -> IndexRefused {
    match e {
        XlsxError::Package(d) if d.code == "encrypted" => IndexRefused::Unsupported,
        XlsxError::Package(d) => IndexRefused::Unreadable {
            why: format!("the package: {}", d.code),
        },
        XlsxError::Macros | XlsxError::NotWorkbook { .. } | XlsxError::Strict => {
            IndexRefused::Unsupported
        }
        XlsxError::Malformed { .. } => unreadable("the workbook breaks a rule of the format"),
        XlsxError::Unknown { .. } => {
            unreadable("the workbook holds something this reader doesn't know")
        }
        XlsxError::OverLimit { what, .. } => IndexRefused::Unreadable {
            why: format!("over a reader limit: {what}"),
        },
    }
}

/// Reads the workbook `src` holds (`size` bytes) into a draft, under `limits`:
/// [`XlsxPack`]'s index.
pub fn index_xlsx(
    src: &mut dyn Read,
    size: u64,
    limits: &IndexLimits,
) -> Result<IndexDraft, IndexRefused> {
    let xl = XlsxLimits::default();
    let max = xl.package.max_file as u64;
    if size > max {
        return Err(unreadable("over a reader limit: the file's size"));
    }
    let mut bytes = Vec::with_capacity(size.min(max) as usize);
    src.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(IndexRefused::Read)?;
    if bytes.len() as u64 > max {
        return Err(unreadable("over a reader limit: the file's size"));
    }
    let wb = crate::read::read_with(&bytes, &xl).map_err(refusal)?;
    draft_of(&wb, limits)
}

/// Length-prefixed fields, for digests that can't run two fields together.
struct Fields(DigestStream);

impl Fields {
    fn new() -> Self {
        Fields(Digest::stream())
    }

    fn put(&mut self, b: &[u8]) -> &mut Self {
        self.0.update(&(b.len() as u64).to_le_bytes());
        self.0.update(b);
        self
    }

    fn num(&mut self, n: u64) -> &mut Self {
        self.put(&n.to_le_bytes())
    }

    fn opt(&mut self, n: Option<u32>) -> &mut Self {
        self.num(n.map_or(u64::MAX, u64::from))
    }

    fn finish(self) -> Digest {
        self.0.finish()
    }
}

fn attr_text(s: &str) -> String {
    cut_text(s, INDEX_ATTR_VALUE_MAX as u32).0.to_owned()
}

fn name_text(s: &str) -> String {
    cut_text(s, INDEX_NAME_MAX as u32).0.to_owned()
}

/// `k` if the kit's grammar holds it as a native key, else `None` (the kit mints one).
fn native(k: String) -> Option<String> {
    NodeKey::parse(&k).is_some().then_some(k)
}

/// The draft for a read workbook, under `limits`.
pub fn draft_of(wb: &Workbook, limits: &IndexLimits) -> Result<IndexDraft, IndexRefused> {
    let count = 1 + 3 * wb.sheets.len() as u64 + wb.tables.len() as u64 + wb.names.len() as u64;
    let cap = NODE_BUDGET.min(limits.max_nodes);
    if count > u64::from(cap) {
        return Err(IndexRefused::TooManyNodes { count, limit: cap });
    }
    if limits.max_depth < 2 {
        return Err(IndexRefused::TooDeep {
            depth: 2,
            limit: limits.max_depth,
        });
    }
    let text_max = limits.max_text_bytes.min(INDEX_TEXT_MAX);
    let mut d = IndexDraft::new("xlsx-1");
    d.attrs.insert("sheets".into(), wb.sheets.len().to_string());
    d.attrs.insert("tables".into(), wb.tables.len().to_string());
    d.attrs.insert("names".into(), wb.names.len().to_string());
    d.attrs
        .insert("shared_strings".into(), wb.shared_strings.len().to_string());
    if let Some(n) = wb.cell_formats {
        d.attrs.insert("cell_formats".into(), n.to_string());
    }
    if wb.date1904 {
        d.attrs.insert("date1904".into(), "1".into());
    }

    // the workbook
    let mut rec = Fields::new();
    rec.num(u64::from(wb.date1904)).opt(wb.cell_formats);
    for s in &wb.sheets {
        rec.put(s.key.as_str().as_bytes());
    }
    let mut root = DraftNode::new("workbook", "workbook", rec.finish());
    root.attrs = d.attrs.clone();
    d.nodes.push(root);

    for (i, s) in wb.sheets.iter().enumerate() {
        let me = d.nodes.len() as u32;
        d.nodes.push(sheet_node(s));
        d.nodes.push(rows_node(s, me));
        d.nodes.push(cols_node(s, me));
        for &t in &s.tables {
            d.nodes.push(table_node(&wb.tables[t], s, me, text_max));
        }
        for n in wb.names.iter().filter(|n| n.scope == Some(i)) {
            d.nodes.push(name_node(n, Some(s), me));
        }
    }
    for n in wb.names.iter().filter(|n| n.scope.is_none()) {
        d.nodes.push(name_node(n, None, 0));
    }
    Ok(d)
}

/// The smallest area holding every cell the sheet writes.
fn used(s: &Sheet) -> Option<Area> {
    let first = s.rows.iter().find(|r| !r.cells.is_empty())?;
    let last = s.rows.iter().rev().find(|r| !r.cells.is_empty())?;
    let min_col = s
        .rows
        .iter()
        .filter_map(|r| r.cells.first())
        .map(|c| c.col)
        .min()?;
    let max_col = s
        .rows
        .iter()
        .filter_map(|r| r.cells.last())
        .map(|c| c.col)
        .max()?;
    Some(Area {
        first: crate::addr::CellRef {
            row: first.index,
            col: min_col,
        },
        last: crate::addr::CellRef {
            row: last.index,
            col: max_col,
        },
    })
}

fn sheet_node(s: &Sheet) -> DraftNode {
    let mut rec = Fields::new();
    rec.put(s.name.as_bytes())
        .num(u64::from(s.sheet_id))
        .put(s.state.as_str().as_bytes())
        .put(s.kind.as_str().as_bytes());
    for c in &s.cols {
        rec.num(u64::from(c.min))
            .num(u64::from(c.max))
            .opt(c.style)
            .put(c.width.as_deref().unwrap_or("").as_bytes())
            .num(u64::from(c.hidden));
    }
    rec.put(b"merges");
    for m in &s.merges {
        rec.put(m.to_string().as_bytes());
    }
    rec.put(s.dimension.as_deref().unwrap_or("").as_bytes());
    let mut n = DraftNode::new("sheet", name_text(&s.name), rec.finish());
    n.key = native(format!("@sheet:{}", s.sheet_id));
    n.parent = Some(0);
    n.visible = s.state == Visibility::Visible;
    if s.state == Visibility::VeryHidden {
        n.flags.insert("very_hidden".into());
    }
    let formulas = s
        .rows
        .iter()
        .flat_map(|r| &r.cells)
        .filter(|c| c.formula.is_some())
        .count();
    let a = &mut n.attrs;
    a.insert("sheet_id".into(), s.sheet_id.to_string());
    a.insert("kind".into(), s.kind.as_str().into());
    a.insert("state".into(), s.state.as_str().into());
    a.insert("rows".into(), s.rows.len().to_string());
    a.insert("cells".into(), s.cell_count().to_string());
    a.insert("formulas".into(), formulas.to_string());
    a.insert("merges".into(), s.merges.len().to_string());
    a.insert("tables".into(), s.tables.len().to_string());
    if let Some(u) = used(s) {
        a.insert("used".into(), u.to_string());
    }
    if let Some(dim) = &s.dimension {
        a.insert("dimension".into(), attr_text(dim));
    }
    if s.kind == SheetKind::Worksheet {
        let mut content = Fields::new();
        for r in &s.rows {
            content.num(u64::from(r.index)).put(&r.normal_form());
        }
        n.content = Some(content.finish());
    }
    n
}

fn rows_node(s: &Sheet, parent: u32) -> DraftNode {
    let mut rec = Fields::new();
    let mut content = Fields::new();
    for r in &s.rows {
        rec.num(u64::from(r.index))
            .opt(r.style)
            .put(r.height.as_deref().unwrap_or("").as_bytes())
            .num(u64::from(r.hidden));
        content.put(&r.normal_form());
    }
    let mut n = DraftNode::new("rows", "rows", rec.finish());
    n.key = native(format!("@sheet:{}/rows:all", s.sheet_id));
    n.parent = Some(parent);
    n.content = Some(content.finish());
    let a = &mut n.attrs;
    a.insert("written".into(), s.rows.len().to_string());
    a.insert("keyed".into(), s.row_axis.len().to_string());
    a.insert("next_key".into(), s.row_axis.next().to_string());
    a.insert(
        "hidden".into(),
        s.rows.iter().filter(|r| r.hidden).count().to_string(),
    );
    a.insert(
        "formatted".into(),
        s.rows
            .iter()
            .filter(|r| r.style.is_some())
            .count()
            .to_string(),
    );
    if let (Some(f), Some(l)) = (s.rows.first(), s.rows.last()) {
        a.insert("first".into(), f.index.to_string());
        a.insert("last".into(), l.index.to_string());
    }
    n
}

fn cols_node(s: &Sheet, parent: u32) -> DraftNode {
    let mut rec = Fields::new();
    for c in &s.cols {
        rec.num(u64::from(c.min))
            .num(u64::from(c.max))
            .opt(c.style)
            .put(c.width.as_deref().unwrap_or("").as_bytes())
            .num(u64::from(c.hidden));
    }
    let mut n = DraftNode::new("cols", "columns", rec.finish());
    n.key = native(format!("@sheet:{}/cols:all", s.sheet_id));
    n.parent = Some(parent);
    let mut with_cells: Vec<u32> = s
        .rows
        .iter()
        .flat_map(|r| r.cells.iter().map(|c| c.col))
        .collect();
    with_cells.sort_unstable();
    with_cells.dedup();
    let a = &mut n.attrs;
    a.insert("with_cells".into(), with_cells.len().to_string());
    a.insert("keyed".into(), s.col_axis.len().to_string());
    a.insert("next_key".into(), s.col_axis.next().to_string());
    a.insert("formats".into(), s.cols.len().to_string());
    if let (Some(f), Some(l)) = (with_cells.first(), with_cells.last()) {
        a.insert("first".into(), crate::addr::col_letters(*f));
        a.insert("last".into(), crate::addr::col_letters(*l));
    }
    n
}

fn table_node(t: &Table, s: &Sheet, parent: u32, text_max: u32) -> DraftNode {
    let mut rec = Fields::new();
    rec.num(u64::from(t.id))
        .put(t.name.as_bytes())
        .put(t.display_name.as_bytes())
        .put(t.area.to_string().as_bytes())
        .num(u64::from(t.header_rows))
        .num(u64::from(t.totals_rows));
    for c in &t.columns {
        rec.num(u64::from(c.id)).put(c.name.as_bytes());
    }
    let mut content = Fields::new();
    for r in s
        .rows
        .iter()
        .filter(|r| (t.area.first.row..=t.area.last.row).contains(&r.index))
    {
        content.num(u64::from(r.index - t.area.first.row));
        for c in r
            .cells
            .iter()
            .filter(|c| (t.area.first.col..=t.area.last.col).contains(&c.col))
        {
            content.num(u64::from(c.col - t.area.first.col));
            content.put(c.value.type_word().as_bytes());
            match &c.value {
                Value::Empty => content.put(b""),
                Value::Number(v) | Value::Error(v) | Value::Date(v) => content.put(v.as_bytes()),
                Value::Text { text, .. } => content.put(text.as_bytes()),
                Value::Bool(b) => content.num(u64::from(*b)),
            };
            content.put(
                c.formula
                    .as_ref()
                    .map_or("", |f| f.r1c1.as_str())
                    .as_bytes(),
            );
        }
    }
    let label = if t.display_name.is_empty() {
        &t.name
    } else {
        &t.display_name
    };
    let mut n = DraftNode::new("table", name_text(label), rec.finish());
    n.key = native(format!("@table:{}", t.id));
    n.parent = Some(parent);
    n.content = Some(content.finish());
    let names: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
    let joined = names.join("\n");
    let (cut, truncated) = cut_text(&joined, text_max);
    n.text = Some(cut.to_owned());
    if truncated {
        n.flags.insert("text_truncated".into());
    }
    let a = &mut n.attrs;
    a.insert("table_id".into(), t.id.to_string());
    a.insert("name".into(), attr_text(&t.name));
    a.insert("ref".into(), t.area.to_string());
    a.insert("columns".into(), t.columns.len().to_string());
    a.insert("header_rows".into(), t.header_rows.to_string());
    a.insert("totals_rows".into(), t.totals_rows.to_string());
    a.insert("part".into(), attr_text(&t.part));
    n
}

fn name_node(d: &DefinedName, scope: Option<&Sheet>, parent: u32) -> DraftNode {
    let mut rec = Fields::new();
    rec.put(d.name.as_bytes())
        .opt(scope.map(|s| s.sheet_id))
        .num(u64::from(d.hidden));
    let mut content = Fields::new();
    content.put(d.text.as_bytes());
    let mut n = DraftNode::new("name", name_text(&d.name), rec.finish());
    n.key = native(match scope {
        Some(s) => format!("@sheet:{}/name:{}", s.sheet_id, d.name),
        None => format!("@name:{}", d.name),
    });
    n.parent = Some(parent);
    n.visible = !d.hidden;
    n.content = Some(content.finish());
    n.attrs.insert("refers_to".into(), attr_text(&d.text));
    n.attrs.insert("r1c1".into(), attr_text(&d.r1c1));
    n
}

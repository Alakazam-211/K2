//! The workbook's view schema for the kit's view index, its addresses, and what the pack
//! derives on the kit's index.
//!
//! - [`VIEW`]: sheets are the containers and rows the units; a row's `@sheet` field holds its
//!   sheet's `sid`; a sheet's title is its name and `hidden` its view flag; a row's kind is its
//!   list value, its `hidden` the `@hidden` field. **No geometry and no page:** a row's place is
//!   its order plus its gap, and a grid has no page. No blob tier: the structure index has no
//!   node per row (a workbook's blob view would be sheets only).
//! - [`address_of`] and [`key_of`]: `@sheet:<sheetId>`, `@sheet:<sheetId>/row:r<n>`,
//!   `@sheet:<sheetId>/col:c<n>`, the read verbs' addresses.
//! - [`derive()`]: each row's `text`, its cells' values left to right, tab-separated (a formula
//!   with no value as `=` and its A1 text), cut to [`VIEW_TEXT_MAX`].
//!
//! **What the view can't show yet** (a kit item: a unit's derived values): a row's
//! number and a formula cell's A1 text by column, without pack code. The field classes are
//! matched by exact name in the kit, so a cell's field (named by its column key, `c4`) is
//! classed `meta`, not `text`: a class by prefix is one more small kit item.

use k2_mpc_base::elem::{Key, KeyedState};
use k2_mpc_base::view_index::{
    ContainerFields, Derived, FieldClass, Src, UnitFields, UnitText, ViewIndex, ViewSchema,
    ViewSource, VIEW_TEXT_MAX,
};

use super::doc::Book;
use super::keyed;
use super::model::{f, parse_key, Ax, Parsed, COLS, ROWS, SHEETS};

/// The workbook's view schema (the live tier only).
pub const VIEW: ViewSchema = ViewSchema {
    containers: SHEETS,
    units: ROWS,
    unit_container_field: f::R_SHEET,
    container_id_field: Some(f::SID),
    native_unit: "cell",
    page: None,
    container_fields: ContainerFields {
        title: Src::Field(f::NAME),
        hidden: Src::Field(f::HIDDEN),
        layout: Src::None,
        ..ContainerFields::NONE
    },
    unit_fields: UnitFields {
        kind: Src::ListValue,
        text: Src::Derived("row_text"),
        hidden: Src::Field(f::R_HIDDEN),
        ..UnitFields::NONE
    },
    geometry: None,
    field_class: &[
        (f::R_HIDDEN, FieldClass::Visibility),
        (f::R_SHEET, FieldClass::Meta),
        (f::R_GAP, FieldClass::Meta),
        (f::R_HT, FieldClass::Style),
        (f::R_STYLE, FieldClass::Style),
        (f::NAME, FieldClass::Meta),
        (f::HIDDEN, FieldClass::Visibility),
        (f::STATE, FieldClass::Visibility),
        (f::STRUCT, FieldClass::Meta),
    ],
    derived: Derived {
        containers: &[],
        units: &["text"],
    },
    blob: None,
    ..ViewSchema::NONE
};

fn id<T: std::str::FromStr>(s: &str) -> Option<T> {
    if s.is_empty() || (s.len() > 1 && s.starts_with('0')) || !s.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    s.parse().ok()
}

/// The address of element `key` of `root`.
pub fn address_of(root: &str, key: &Key) -> String {
    match (root, parse_key(key.as_str())) {
        (SHEETS, Some(Parsed::Sheet(s))) => format!("@sheet:{s}"),
        (ROWS, Some(Parsed::Axis(s, Ax::Row, n))) => format!("@sheet:{s}/row:r{n}"),
        (COLS, Some(Parsed::Axis(s, Ax::Col, n))) => format!("@sheet:{s}/col:c{n}"),
        _ => key.as_str().to_owned(),
    }
}

/// The key of the element of `root` that `address` names ([`address_of`]'s inverse).
pub fn key_of(root: &str, address: &str) -> Option<Key> {
    let rest = address.strip_prefix("@sheet:")?;
    let (s, tail) = match rest.split_once('/') {
        Some((s, t)) => (s, Some(t)),
        None => (rest, None),
    };
    let sid: u32 = id(s)?;
    let axis = |t: &str, head: &str, ax: Ax| -> Option<Key> {
        let n: u64 = id(t.strip_prefix(head)?)?;
        ax.key(sid, n)
    };
    match (root, tail) {
        (SHEETS, None) => Some(super::model::sheet_key(sid)),
        (ROWS, Some(t)) => axis(t, "row:r", Ax::Row),
        (COLS, Some(t)) => axis(t, "col:c", Ax::Col),
        _ => None,
    }
}

/// One row's text for the view: its cells' values, left to right by column position,
/// tab-separated; a formula cell with no value as `=` and its A1 text.
pub fn row_text(book: &Book<'_>, sid: u32, row: &Key) -> String {
    let cols = book.axis(sid, Ax::Col);
    let mut cells: Vec<(u32, String)> = book
        .row_cells(row)
        .into_iter()
        .filter_map(|(c, r)| {
            let at = cols.pos_of(c)?;
            let shown = match (&r.v, &r.f) {
                (Some(v), _) => v.clone(),
                (None, Some(fm)) => {
                    format!("={}", keyed::render(fm, sid, book).unwrap_or_default())
                }
                _ => String::new(),
            };
            Some((at, shown))
        })
        .collect();
    cells.sort_by_key(|(at, _)| *at);
    let mut out = String::new();
    for (i, (_, s)) in cells.iter().enumerate() {
        if i > 0 {
            out.push('\t');
        }
        out.push_str(s);
        if out.len() > VIEW_TEXT_MAX + 4 {
            break;
        }
    }
    out
}

/// The view fields the pack derives: each row's text ([`row_text`]).
pub fn derive(source: ViewSource<'_>, index: &mut ViewIndex) {
    let ViewSource::Live(state, _) = source else {
        return;
    };
    derive_live(state, index);
}

fn derive_live(state: &KeyedState, index: &mut ViewIndex) {
    let book = Book::of_state(state);
    for u in &mut index.units {
        let Some(k) = key_of(ROWS, &u.key) else {
            continue;
        };
        let Some(Parsed::Axis(sid, Ax::Row, _)) = parse_key(k.as_str()) else {
            continue;
        };
        let t = row_text(&book, sid, &k);
        let (kept, cut) = k2_mpc_base::index::cut_text(&t, VIEW_TEXT_MAX as u32);
        u.text = Some(UnitText {
            summary: kept.to_owned(),
            truncated: cut,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_lead_back() {
        for (root, key, addr) in [
            (SHEETS, "s3", "@sheet:3"),
            (ROWS, "s3-r12", "@sheet:3/row:r12"),
            (COLS, "s3-c4", "@sheet:3/col:c4"),
        ] {
            let k = Key::new(key).unwrap();
            assert_eq!(address_of(root, &k), addr);
            assert_eq!(key_of(root, addr), Some(k));
        }
        for bad in [
            "@sheet:03",
            "@sheet:3/row:12",
            "@sheet:3/row:r012",
            "@sheet:3/col:r1",
            "sheet:3",
        ] {
            assert_eq!(key_of(ROWS, bad), None, "{bad}");
            assert_eq!(key_of(SHEETS, bad), None, "{bad}");
        }
        assert_eq!(key_of(SHEETS, "@sheet:3/row:r1"), None);
    }
}

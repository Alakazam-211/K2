//! Carrying keys to the next version: rows and columns keep their keys through inserts,
//! deletes, moves, sorts and edits in place; content-free positions that something references
//! keep theirs; only what pairs with nothing gets a new key, and a key never comes back.

mod support;

use std::collections::BTreeMap;

use k2_mpc_xlsx::addr::CellRef;
use k2_mpc_xlsx::model::{Value, Workbook};
use k2_mpc_xlsx::{carry, read};
use support::*;

/// A one-sheet workbook: each (row, column A text, column B number).
fn book(rows: &[(u32, &str, &str)]) -> Workbook {
    let data: String = rows
        .iter()
        .map(|(r, a, b)| row(*r, &[inline(&format!("A{r}"), a), num(&format!("B{r}"), b)]))
        .collect();
    read(&Book::one(&data).bytes()).unwrap()
}

/// Row key by column A's text.
fn keys(wb: &Workbook) -> BTreeMap<String, String> {
    let s = &wb.sheets[0];
    s.rows
        .iter()
        .filter_map(|r| {
            let c = r.cells.iter().find(|c| c.col == 1)?;
            match &c.value {
                Value::Text { text, .. } => Some((text.clone(), r.key.as_str().to_owned())),
                _ => None,
            }
        })
        .collect()
}

fn carried(prev: &Workbook, mut next: Workbook) -> Workbook {
    carry(prev, &mut next);
    next
}

const BASE: &[(u32, &str, &str)] = &[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "d", "4")];

#[test]
fn the_same_file_keeps_every_key() {
    let p = book(BASE);
    let n = carried(&p, book(BASE));
    assert_eq!(n.sheets[0].row_axis, p.sheets[0].row_axis);
    assert_eq!(n.sheets[0].col_axis, p.sheets[0].col_axis);
}

#[test]
fn inserted_rows_get_new_keys_and_the_rest_keep_theirs() {
    let p = book(BASE);
    let n = carried(
        &p,
        book(&[
            (1, "a", "1"),
            (2, "new", "9"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
            (6, "end", "0"),
        ]),
    );
    let (pk, nk) = (keys(&p), keys(&n));
    for k in ["a", "b", "c", "d"] {
        assert_eq!(pk[k], nk[k], "{k} keeps its key");
    }
    assert_eq!(nk["new"], "r5");
    assert_eq!(nk["end"], "r6");
    assert_eq!(n.sheets[0].row_axis.next(), 7);
}

#[test]
fn a_deleted_rows_key_never_comes_back() {
    let p = book(BASE);
    let n1 = carried(&p, book(&[(1, "a", "1"), (2, "c", "3"), (3, "d", "4")]));
    assert!(!keys(&n1).values().any(|k| k == "r2"), "b's key is gone");
    let n2 = carried(
        &n1,
        book(&[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "d", "4")]),
    );
    assert_eq!(keys(&n2)["b"], "r5", "b again is a new row");
    assert_eq!(keys(&n2)["a"], "r1");
}

#[test]
fn moves_and_sorts_keep_keys() {
    let p = book(BASE);
    let sorted = carried(
        &p,
        book(&[(1, "d", "4"), (2, "c", "3"), (3, "b", "2"), (4, "a", "1")]),
    );
    assert_eq!(keys(&p), keys(&sorted));
    let moved = carried(
        &p,
        book(&[(1, "b", "2"), (2, "c", "3"), (3, "a", "1"), (4, "d", "4")]),
    );
    assert_eq!(keys(&p), keys(&moved));
}

#[test]
fn a_row_edited_in_place_keeps_its_key_beside_an_insert() {
    let p = book(&[(1, "a", "1"), (2, "b", "2"), (3, "c", "3"), (4, "d", "4")]);
    // b edited (its number), and a new row before it in the same stretch
    let data = [
        row(1, &[inline("A1", "a"), num("B1", "1")]),
        row(2, &[inline("A2", "zz"), num("B2", "8"), num("C2", "8")]),
        row(3, &[inline("A3", "b"), num("B3", "20")]),
        row(4, &[inline("A4", "c"), num("B4", "3")]),
        row(5, &[inline("A5", "d"), num("B5", "4")]),
    ]
    .concat();
    let n = carried(&p, read(&Book::one(&data).bytes()).unwrap());
    let (pk, nk) = (keys(&p), keys(&n));
    assert_eq!(pk["b"], nk["b"], "b pairs by what it still shares");
    assert_eq!(nk["zz"], "r5");
}

#[test]
fn an_inserted_column_keeps_rows_paired_and_column_keys_carried() {
    let p = book(BASE);
    let data: String = BASE
        .iter()
        .map(|(r, a, b)| {
            row(
                *r,
                &[
                    inline(&format!("A{r}"), "x"),
                    inline(&format!("B{r}"), a),
                    num(&format!("C{r}"), b),
                ],
            )
        })
        .collect();
    let n = carried(&p, read(&Book::one(&data).bytes()).unwrap());
    let (ps, ns) = (&p.sheets[0], &n.sheets[0]);
    for r in 1..=4 {
        assert_eq!(ps.row_key(r), ns.row_key(r), "row {r}");
    }
    assert_eq!(ps.col_key(1), ns.col_key(2), "A moved to B");
    assert_eq!(ps.col_key(2), ns.col_key(3), "B moved to C");
    assert_eq!(
        ns.col_key(1).map(|k| k.as_str()),
        Some("c3"),
        "the new column"
    );
}

#[test]
fn referenced_empty_rows_keep_their_keys_across_an_insert() {
    let rows = |shift: u32| {
        let mut d = String::new();
        let f = format!("SUM(B{}:B{})", 3 + shift, 100 + shift);
        d.push_str(&row(1, &[fcell("A1", &f, "0")]));
        if shift > 0 {
            d.push_str(&row(2, &[inline("A2", "inserted")]));
        }
        for (i, v) in ["x", "y"].iter().enumerate() {
            let r = 3 + shift + i as u32;
            d.push_str(&row(
                r,
                &[inline(&format!("A{r}"), v), num(&format!("B{r}"), "1")],
            ));
        }
        read(&Book::one(&d).bytes()).unwrap()
    };
    let p = rows(0);
    let n = carried(&p, rows(1));
    let f = |wb: &Workbook| {
        let c = wb.sheets[0].cell(CellRef { row: 1, col: 1 }).unwrap();
        let x = c.formula.as_ref().unwrap().refs[0].clone();
        wb.keyed(&x, Some(0)).unwrap()
    };
    assert_eq!(
        f(&p),
        f(&n),
        "SUM(B3:B100) and SUM(B4:B101) are the same keys"
    );
    assert_eq!(p.sheets[0].row_key(100), n.sheets[0].row_key(101));
}

#[test]
fn keys_carry_through_a_chain_of_versions() {
    let v1 = book(BASE);
    let v2 = carried(
        &v1,
        book(&[
            (1, "a", "1"),
            (2, "x", "0"),
            (3, "b", "2"),
            (4, "c", "3"),
            (5, "d", "4"),
        ]),
    );
    let v3 = carried(
        &v2,
        book(&[(1, "x", "0"), (2, "b", "2"), (3, "d", "4"), (4, "y", "7")]),
    );
    let (k1, k3) = (keys(&v1), keys(&v3));
    assert_eq!(k1["b"], k3["b"]);
    assert_eq!(k1["d"], k3["d"]);
    assert_eq!(keys(&v2)["x"], k3["x"]);
    assert_eq!(k3["y"], "r6", "after r5 (x), never reused");
    assert!(v3.sheets[0].row_axis.next() > 6);
}

#[test]
fn a_new_sheet_keeps_its_own_keys_and_other_sheets_carry() {
    let p = book(BASE);
    let mut b = Book::new(vec![
        SheetSpec::new("Sheet1", 1, &row(1, &[inline("A1", "a"), num("B1", "1")])),
        SheetSpec::new("New", 5, &row(3, &[num("C3", "1")])),
    ]);
    b.sheets[0].data = BASE
        .iter()
        .map(|(r, a, v)| row(*r, &[inline(&format!("A{r}"), a), num(&format!("B{r}"), v)]))
        .collect();
    let mut n = read(&b.bytes()).unwrap();
    let report = carry(&p, &mut n);
    assert_eq!(report.sheets.len(), 1);
    assert_eq!(report.sheets[0].rows_kept, 4);
    assert_eq!(n.sheets[1].row_key(3).map(|k| k.as_str()), Some("r1"));
}

#[test]
fn a_row_emptied_in_place_keeps_its_key() {
    let p = book(BASE);
    // row 2 cleared: no element at all, nothing below moved
    let n = carried(&p, book(&[(1, "a", "1"), (3, "c", "3"), (4, "d", "4")]));
    assert_eq!(n.sheets[0].row_key(2), p.sheets[0].row_key(2));
    assert_eq!(keys(&n)["d"], keys(&p)["d"]);
    assert!(n.sheets[0].rows.iter().all(|r| r.index != 2));
}

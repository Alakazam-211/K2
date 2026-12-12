//! The merge matrix: every pair of one agent edit (ours, through the verbs) and one person edit
//! (theirs, the same verbs standing in for an app's save) on one workbook, with the outcome an
//! oracle written from the merge rules predicts, not from the merge's code.
#![allow(dead_code)]

use k2_mpc_opc::OpcPackage;
use k2_mpc_xlsx::merge::{merge3_with, Origin, Outcome};
use k2_mpc_xlsx::model::{Value, Workbook};
use k2_mpc_xlsx::verbs::{apply, version_of, CellValue, Edit};
use k2_mpc_xlsx::{read, XlsxLimits};

use super::*;

/// One edit, made by either side with that side's own values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Data!B2's value.
    V2,
    /// Data!B3's value.
    V3,
    /// Data!A1's text.
    T1,
    /// A formula in Data!C2.
    F,
    /// A row inserted at 3.
    InsertRow,
    /// Row 4 deleted.
    DeleteRow,
    /// A column inserted at A.
    InsertCol,
    /// A sheet added.
    AddSheet,
    /// Data!B2's number format.
    Format,
}

pub const OPS: &[Op] = &[
    Op::V2,
    Op::V3,
    Op::T1,
    Op::F,
    Op::InsertRow,
    Op::DeleteRow,
    Op::InsertCol,
    Op::AddSheet,
    Op::Format,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Agent,
    Person,
}

impl Who {
    pub fn word(self) -> &'static str {
        match self {
            Who::Agent => "Agent",
            Who::Person => "Person",
        }
    }
    fn n(self) -> &'static str {
        match self {
            Who::Agent => "111",
            Who::Person => "222",
        }
    }
    fn format(self) -> &'static str {
        match self {
            Who::Agent => "0.0",
            Who::Person => "0.000",
        }
    }
}

/// `Data`: A1:A4 `n1`..`n4`, B1:B4 1..4; `Calc`: a sum over Data!B1:B4.
pub fn base() -> Vec<u8> {
    let data: String = (1..=4u32)
        .map(|r| {
            row(
                r,
                &[
                    inline(&format!("A{r}"), &format!("n{r}")),
                    num(&format!("B{r}"), &r.to_string()),
                ],
            )
        })
        .collect();
    Book::new(vec![
        SheetSpec::new("Data", 1, &data),
        SheetSpec::new("Calc", 2, &row(1, &[fcell("A1", "SUM(Data!B1:B4)", "10")])),
    ])
    .bytes()
}

pub fn edit(op: Op, who: Who) -> Edit {
    let d = || "Data".to_owned();
    let n = who.n();
    match op {
        Op::V2 => Edit::SetValue {
            sheet: d(),
            cell: "B2".into(),
            value: CellValue::Number(format!("{n}2")),
        },
        Op::V3 => Edit::SetValue {
            sheet: d(),
            cell: "B3".into(),
            value: CellValue::Number(format!("{n}3")),
        },
        Op::T1 => Edit::SetValue {
            sheet: d(),
            cell: "A1".into(),
            value: CellValue::Text(who.word().into()),
        },
        Op::F => Edit::SetFormula {
            sheet: d(),
            cell: "C2".into(),
            formula: format!("=B2*{n}"),
        },
        Op::InsertRow => Edit::InsertRows {
            sheet: d(),
            at: 3,
            n: 1,
        },
        Op::DeleteRow => Edit::DeleteRows {
            sheet: d(),
            at: 4,
            n: 1,
        },
        Op::InsertCol => Edit::InsertCols {
            sheet: d(),
            at: 1,
            n: 1,
        },
        Op::AddSheet => Edit::AddSheet {
            name: who.word().into(),
        },
        Op::Format => Edit::SetNumberFormat {
            sheet: d(),
            range: "B2".into(),
            format: who.format().into(),
        },
    }
}

/// The base with `op` made by `who`.
pub fn make(op: Op, who: Who) -> Vec<u8> {
    let b = base();
    let e = edit(op, who);
    apply(&b, &version_of(&b), &e, &XlsxLimits::default()).unwrap_or_else(|x| panic!("{e:?}: {x}"))
}

/// What the rules say a pair comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    /// Both edits are in the file.
    Both,
    /// The person's is in the file and the agent's is held, at this cell.
    Held(&'static str),
    /// The kit keeps both, as a version and a conflict copy.
    Whole,
}

/// The oracle ([`k2_mpc_xlsx::merge`]'s rules, read as a person would apply them):
/// - one cell both changed (the same cell's value, text or formula; or a value one side
///   changed and a number format the other did) holds the agent's;
/// - both changing the styles is a whole-file conflict;
/// - the same insert or delete made by both is one save twice: it lands once;
/// - two added sheets with different names, and everything else, both land.
pub fn expect(o: Op, t: Op) -> Expect {
    use Op::*;
    match (o, t) {
        (V2, V2) | (V2, Format) | (Format, V2) => Expect::Held("Data!B2"),
        (V3, V3) => Expect::Held("Data!B3"),
        (T1, T1) => Expect::Held("Data!A1"),
        (F, F) => Expect::Held("Data!C2"),
        (Format, Format) => Expect::Whole,
        _ => Expect::Both,
    }
}

/// The base rows (sheet, row) an edit changes the contents of: a cell's value, formula or
/// style; a deleted row changes `Calc`'s sum (its range's end is another row now).
fn rows_changed(op: Op) -> &'static [(&'static str, u32)] {
    match op {
        Op::V2 | Op::F | Op::Format => &[("Data", 2)],
        Op::V3 => &[("Data", 3)],
        Op::T1 => &[("Data", 1)],
        Op::DeleteRow => &[("Calc", 1)],
        Op::InsertRow | Op::InsertCol | Op::AddSheet => &[],
    }
}

/// The oracle for ours as a whole-file write ([`Origin::Whole`], the ruling "whole-file
/// writes merge whole units"): a row both edits change, to different contents, is a whole-file
/// conflict (the same edit by both changes a row the same way only when it writes no side's
/// own value: the delete); otherwise as [`expect`].
pub fn expect_whole(o: Op, t: Op) -> Expect {
    let same_content = o == t && o == Op::DeleteRow;
    let clash = rows_changed(o).iter().any(|r| rows_changed(t).contains(r));
    if clash && !same_content {
        return Expect::Whole;
    }
    expect(o, t)
}

fn cells(wb: &Workbook) -> Vec<(u32, u32, &k2_mpc_xlsx::model::Cell)> {
    let s = &wb.sheets[0];
    s.rows
        .iter()
        .flat_map(|r| r.cells.iter().map(move |c| (r.index, c.col, c)))
        .collect()
}

fn text_at(wb: &Workbook, t: &str) -> Option<(u32, u32)> {
    cells(wb)
        .into_iter()
        .find(|(_, _, c)| matches!(&c.value, Value::Text { text, .. } if text == t))
        .map(|(r, c, _)| (r, c))
}

/// Whether `op`, as `who` made it, shows in the file.
pub fn shows(bytes: &[u8], op: Op, who: Who) -> bool {
    let wb = read(bytes).expect("the file reads");
    let n = who.n();
    let number = |v: String| {
        cells(&wb)
            .iter()
            .any(|(_, _, c)| c.value == Value::Number(v.clone()))
    };
    match op {
        Op::V2 => number(format!("{n}2")),
        Op::V3 => number(format!("{n}3")),
        Op::T1 => text_at(&wb, who.word()).is_some(),
        Op::F => cells(&wb).iter().any(|(_, _, c)| {
            c.formula
                .as_ref()
                .is_some_and(|f| f.text.ends_with(&format!("*{n}")))
        }),
        Op::InsertRow => match (text_at(&wb, "n2"), text_at(&wb, "n3")) {
            (Some(a), Some(b)) => b.0 - a.0 == 2,
            _ => false,
        },
        Op::DeleteRow => text_at(&wb, "n4").is_none(),
        Op::InsertCol => text_at(&wb, "n2").is_some_and(|(_, c)| c == 2),
        Op::AddSheet => wb.sheets.iter().any(|s| s.name == who.word()),
        Op::Format => {
            // the format is in the styles, and B2 (beside n2, wherever it went) uses a cell
            // format past the four the base has
            let p = OpcPackage::open(bytes, &XlsxLimits::default().package).unwrap();
            let st = String::from_utf8_lossy(p.content("xl/styles.xml").unwrap_or_default())
                .into_owned();
            let used = text_at(&wb, "n2").is_some_and(|(r, c)| {
                wb.sheets[0]
                    .cell(k2_mpc_xlsx::addr::CellRef { row: r, col: c + 1 })
                    .and_then(|x| x.style)
                    .is_some_and(|s| s >= 4)
            });
            used && st.contains(&format!("formatCode=\"{}\"", who.format()))
        }
    }
}

/// The agent's and the person's files, and the merge, ours through the verbs.
pub fn run(o: Op, t: Op) -> (Vec<u8>, Vec<u8>, Outcome) {
    run_as(o, t, Origin::Verbs)
}

/// The agent's and the person's files, and the merge, ours written as `origin` says.
pub fn run_as(o: Op, t: Op, origin: Origin) -> (Vec<u8>, Vec<u8>, Outcome) {
    let ob = make(o, Who::Agent);
    let tb = make(t, Who::Person);
    let out = merge3_with(&base(), &ob, &tb, origin, &XlsxLimits::default());
    (ob, tb, out)
}

//! The merge matrix: every pair of one agent edit and one person edit (9 x 9), checked against
//! the oracle in `support::matrix`: both land, or the person's lands and the agent's is held at
//! the predicted cell, or the kit keeps both. Twice: ours through the verbs (cell by cell), and
//! the same edits as a whole-file write (whole rows: a row both changed keeps both). Every merged
//! result reads, keeps every reference keyed, and indexes; the merge is a pure function.

mod support;

use k2_mpc_base::index::{IndexLimits, IndexOutcome, INDEX_TEXT_MAX};
use k2_mpc_xlsx::index::draft_of;
use k2_mpc_xlsx::merge::{merge3_with, Origin, Outcome};
use k2_mpc_xlsx::{read, XlsxLimits};
use support::matrix::{base, expect, expect_whole, run, run_as, shows, Expect, Op, Who, OPS};

#[test]
fn every_pair_of_edits_merges_as_the_rules_say() {
    let counts = matrix(Origin::Verbs, expect);
    assert!(counts.iter().all(|c| *c > 0));
}

/// The ruling "whole-file writes merge whole units; finer merging only through targeted verbs":
/// the same pairs, ours a whole-file write.
#[test]
fn every_pair_as_a_whole_file_write_merges_whole_rows() {
    let counts = matrix(Origin::Whole, expect_whole);
    assert!(counts[0] > 0 && counts[2] > 0, "{counts:?}");
}

/// Every pair under `origin` against the oracle `want`: [both, held, whole-file conflicts].
fn matrix(origin: Origin, oracle: fn(Op, Op) -> Expect) -> [usize; 3] {
    let mut counts = [0usize; 3];
    let mut failures = Vec::new();
    for &o in OPS {
        for &t in OPS {
            let want = oracle(o, t);
            let (_, _, out) = run_as(o, t, origin);
            let got = match (&want, &out) {
                (Expect::Whole, Outcome::Conflict(_)) => {
                    counts[2] += 1;
                    Ok(())
                }
                (Expect::Both, Outcome::Merged(m)) => {
                    counts[0] += 1;
                    if !m.conflicts.is_empty() {
                        Err(format!(
                            "held {:?}",
                            m.conflicts.iter().map(|c| &c.cell).collect::<Vec<_>>()
                        ))
                    } else if !shows(&m.bytes, o, Who::Agent) {
                        Err("the agent's edit is missing".into())
                    } else if !shows(&m.bytes, t, Who::Person) {
                        Err("the person's edit is missing".into())
                    } else {
                        Ok(())
                    }
                }
                (Expect::Held(cell), Outcome::Merged(m)) => {
                    counts[1] += 1;
                    let held: Vec<&str> = m.conflicts.iter().map(|c| c.cell.as_str()).collect();
                    if held != [*cell] {
                        Err(format!("held {held:?}, not [{cell}]"))
                    } else if !shows(&m.bytes, t, Who::Person) {
                        Err("the person's edit isn't in the file".into())
                    } else if shows(&m.bytes, o, Who::Agent) {
                        Err("the agent's edit is in the file".into())
                    } else {
                        Ok(())
                    }
                }
                (w, Outcome::Merged(_)) => Err(format!("merged, expected {w:?}")),
                (w, Outcome::Conflict(why)) => Err(format!("conflict ({why}), expected {w:?}")),
                (_, Outcome::Unsupported(d)) => Err(format!("unsupported: {d}")),
            };
            if let Outcome::Merged(m) = &out {
                let checked = read(&m.bytes).map_err(|e| e.to_string()).and_then(|wb| {
                    for (i, s) in wb.sheets.iter().enumerate() {
                        for r in &s.rows {
                            for c in &r.cells {
                                for x in c.formula.iter().flat_map(|f| &f.refs) {
                                    if wb.target_sheet(x, Some(i)).is_some()
                                        && wb.keyed(x, Some(i)).is_none()
                                    {
                                        return Err("a reference without keys".into());
                                    }
                                }
                            }
                        }
                    }
                    let il = IndexLimits::new(100_000, 64, 64 << 20, INDEX_TEXT_MAX);
                    let d = draft_of(&wb, &il).map_err(|e| e.to_string())?;
                    IndexOutcome::Draft(d)
                        .to_wire(&il)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                });
                if let Err(e) = checked {
                    failures.push(format!("{o:?} x {t:?}: the result doesn't read: {e}"));
                }
            }
            if let Err(e) = got {
                failures.push(format!("{o:?} x {t:?}: {e}"));
            }
        }
    }
    println!(
        "merge matrix ({origin:?}): {} pairs: {} both land, {} held, {} whole-file conflicts",
        OPS.len() * OPS.len(),
        counts[0],
        counts[1],
        counts[2]
    );
    assert!(
        failures.is_empty(),
        "{} pairs failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    counts
}

#[test]
fn the_merge_is_a_pure_function() {
    for &o in OPS.iter().step_by(2) {
        for &t in OPS.iter().step_by(3) {
            let (ob, tb, first) = run(o, t);
            assert_eq!(
                first,
                merge3_with(&base(), &ob, &tb, Origin::Verbs, &XlsxLimits::default()),
                "{o:?} x {t:?}"
            );
        }
    }
}

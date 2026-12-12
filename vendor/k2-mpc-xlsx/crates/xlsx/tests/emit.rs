//! Every file this pack writes, for the shared external checkers: our generated workbooks, the
//! empty workbooks (`hooks::empty_doc`), each verb's output, a sheet's drawing and chart moved by
//! a shift, live workbooks written back, and every merged result of the merge matrix, written to
//! `XLSX_EMIT_DIR` (a build node then runs `../k2-mpc-ooxml/checkers/run.sh` on the folder: the
//! schema validator and the package reader must pass each one). Skipped without the variable; it
//! still checks that each file reads back.

mod support;

use std::path::PathBuf;

use k2_mpc_xlsx::merge::Outcome;
use k2_mpc_xlsx::read;
use support::matrix::{base, make, run, Who, OPS};
use support::*;

#[test]
fn every_written_file_for_the_checkers() {
    let dir = std::env::var_os("XLSX_EMIT_DIR").map(PathBuf::from);
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut book = Book::one(
        &[
            row(1, &[num("A1", "1"), inline("B1", "x")]),
            row(3, &[fcell("C3", "A1*2", "2")]),
        ]
        .concat(),
    );
    for deflate in [false, true] {
        book.deflate = deflate;
        files.push((format!("generated-{deflate}.xlsx"), book.bytes()));
    }
    files.push(("base.xlsx".into(), base()));
    // the empty workbooks a host's document commands make (hooks::empty_doc)
    files.extend(support::empty_rows::files());
    files.extend(support::shift_rows::files());
    files.extend(support::shift2_rows::files());
    files.extend(support::splice_rows::files());
    for &op in OPS {
        for who in [Who::Agent, Who::Person] {
            files.push((format!("verb-{op:?}-{}.xlsx", who.word()), make(op, who)));
        }
    }
    let mut merged = 0;
    for &o in OPS {
        for &t in OPS {
            if let (_, _, Outcome::Merged(m)) = run(o, t) {
                files.push((format!("merge-{o:?}-{t:?}.xlsx"), m.bytes));
                merged += 1;
            }
        }
    }
    for (name, bytes) in &files {
        read(bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        if let Some(d) = &dir {
            std::fs::write(d.join(name), bytes).unwrap();
        }
    }
    println!(
        "emit: {} files ({merged} merged results){}",
        files.len(),
        if dir.is_some() {
            ", written for the checkers"
        } else {
            ""
        }
    );
}

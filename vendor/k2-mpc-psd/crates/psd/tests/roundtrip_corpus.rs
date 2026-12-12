//! The round-trip gate on the public test corpus (fetched by reference, `scripts/fetch-corpus.sh`):
//! per file, the identity round trip and each edit kind (`gate`), printed as a table, which must
//! equal the committed one (`tests/corpus/roundtrip-table.txt`): a cell that changes either way
//! fails, so a finding stays in view until the writer or the table changes on purpose. Prints
//! layer IDs and counts, never names or content. Fails when `PSD_PUBLIC_CORPUS` is not set; a
//! listed file that is missing fails.
//!
//! - `PSD_RT_PLANT`: a plant's name (`gate::Plant`), or unset: the gate's writer fault for this
//!   run. Echoed first; the run must then fail with every changed cell in the plant's column, at
//!   its check.
//! - `PSD_RT_MAX_LAYERS`: the most layers edited per file and kind (default 64), spread evenly.
//! - `PSD_RT_TABLE_OUT`: a path to write the table to as well.

mod gate;

use std::path::Path;

use gate::{header_line, run_file, Kind, Plant};

#[test]
#[ignore = "the public corpus: scripts/public-corpus.sh runs it"]
fn every_public_corpus_file_round_trips() {
    let plant = std::env::var("PSD_RT_PLANT").ok().filter(|s| !s.is_empty());
    let plant = plant.map(|p| Plant::from_name(&p).unwrap_or_else(|| panic!("unknown plant {p}")));
    match plant {
        Some(p) => eprintln!(
            "plant: {} (kind {}, caught at {})",
            p.name(),
            p.kind().name(),
            p.expect().name()
        ),
        None => eprintln!("plant: none"),
    }
    let cap: usize = std::env::var("PSD_RT_MAX_LAYERS")
        .ok()
        .map(|v| v.parse().expect("PSD_RT_MAX_LAYERS: a number"))
        .unwrap_or(64);
    let dir = std::env::var_os("PSD_PUBLIC_CORPUS")
        .expect("PSD_PUBLIC_CORPUS: the public corpus's folder (scripts/fetch-corpus.sh)");
    let dir = Path::new(&dir);
    let manifest = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/manifest.tsv"
    ))
    .expect("check: the manifest is committed");
    let mut table = vec![header_line()];
    let mut planned = 0;
    for line in manifest.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let name = line
            .split('\t')
            .next()
            .expect("check: a manifest row has fields");
        if !name.ends_with(".psd") && !name.ends_with(".psb") {
            continue; // the one companion file (a PNG a linked smart object points at)
        }
        planned += 1;
        let path = dir.join(name);
        assert!(
            path.is_file(),
            "{name}: listed in the manifest, missing from the corpus directory"
        );
        let bytes = std::fs::read(&path).expect("check: the corpus file reads");
        let started = std::time::Instant::now();
        let row = run_file(name, &bytes, plant, cap);
        for d in &row.details {
            eprintln!("{d}");
        }
        eprintln!(
            "file: {name} bytes={} took_ms={}",
            bytes.len(),
            started.elapsed().as_millis()
        );
        table.push(row.line(name));
    }
    assert_eq!(planned, 18, "every PSD and PSB of the manifest is planned");
    for l in &table {
        eprintln!("table: {l}");
    }
    let printed = table.len() - 1;
    let cells = printed * (Kind::ALL.len() + 1);
    eprintln!(
        "round trip: planned {planned} files, printed {printed}; {cells} cells; plant {}",
        plant.map_or("none", Plant::name)
    );
    assert_eq!(planned, printed, "every planned row printed");
    let text = table.join("\n") + "\n";
    if let Some(out) = std::env::var_os("PSD_RT_TABLE_OUT") {
        std::fs::write(&out, &text).expect("write PSD_RT_TABLE_OUT");
    }

    let committed = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/roundtrip-table.txt"
    ))
    .unwrap_or_default();
    let want: Vec<&str> = committed.lines().collect();
    let columns: Vec<String> = header_line().split(" | ").map(str::to_owned).collect();
    let mut mismatches = 0;
    for (r, got) in table.iter().enumerate() {
        let Some(w) = want.get(r) else {
            eprintln!("mismatch: row {r} is not in the committed table");
            mismatches += 1;
            continue;
        };
        let (gc, wc): (Vec<&str>, Vec<&str>) =
            (got.split(" | ").collect(), w.split(" | ").collect());
        if gc.len() != wc.len() || gc[0] != wc[0] {
            eprintln!("mismatch: row {r}: the committed row is for another file or shape");
            mismatches += 1;
            continue;
        }
        for (c, (g, w)) in gc.iter().zip(&wc).enumerate().skip(1) {
            if g != w {
                eprintln!(
                    "mismatch: file={} column={} want=[{w}] got=[{g}]",
                    gc[0], columns[c]
                );
                mismatches += 1;
            }
        }
    }
    if want.len() != table.len() {
        eprintln!(
            "mismatch: the committed table has {} lines, this run {}",
            want.len(),
            table.len()
        );
        mismatches += 1;
    }
    assert_eq!(
        mismatches, 0,
        "round trip gate: cells differ from the committed table"
    );
    eprintln!("round trip gate: ok, the table equals the committed one");
}

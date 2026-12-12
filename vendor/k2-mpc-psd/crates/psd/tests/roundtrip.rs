//! The round-trip gate on generated files (the vendored test generator): every file round trips
//! byte for byte, every edit kind passes every check on every layer it applies to, and each plant
//! (`gate::Plant`) is caught alone, at its own check, in its own kind's column only.

mod gate;

use gate::{run_file, Kind, Plant};
use photocraft_psd::{testgen, ColorMode, Compression, Version};

fn files() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for version in [Version::Psd, Version::Psb] {
        for (mode, depth, c) in [
            (ColorMode::Rgb, 8, Compression::Rle),
            (ColorMode::Rgb, 16, Compression::Zip),
            (ColorMode::Cmyk, 8, Compression::Raw),
            (ColorMode::Rgb, 32, Compression::ZipPrediction),
            (ColorMode::Grayscale, 8, Compression::ZipPrediction),
        ] {
            let f = testgen::layered(version, mode, depth, c);
            let name = format!("layered {version:?} {mode:?} {depth}bit {c:?}");
            out.push((name, f.to_bytes().expect("generated files serialize")));
        }
        let f = testgen::small(version, Compression::Rle);
        out.push((
            format!("small {version:?}"),
            f.to_bytes().expect("generated files serialize"),
        ));
    }
    out
}

#[test]
fn generated_files_round_trip_and_every_edit_passes() {
    let mut cells = 0;
    for (name, bytes) in files() {
        let row = run_file(&name, &bytes, None, usize::MAX);
        for d in &row.details {
            eprintln!("{d}");
        }
        eprintln!("table: {}", row.line(&name));
        assert_eq!(row.identity, "OK", "{name}: identity");
        for (k, c) in Kind::ALL.iter().zip(&row.cells) {
            assert!(
                !c.starts_with("DIFF") && !c.starts_with("NONE"),
                "{name}: {}: {c}",
                k.name()
            );
            cells += 1;
        }
    }
    assert_eq!(cells, files().len() * Kind::ALL.len(), "every cell checked");
}

/// Runs the gate with `plant` on every generated file: it must turn at least one cell of its own
/// column into a DIFF at its own check, and change no other cell.
fn caught_alone(plant: Plant) {
    let col = Kind::ALL
        .iter()
        .position(|k| *k == plant.kind())
        .expect("a plant's kind is a column");
    let want = format!(" at {} ", plant.expect().name());
    let mut caught = 0;
    for (name, bytes) in files() {
        let clean = run_file(&name, &bytes, None, usize::MAX);
        let planted = run_file(&name, &bytes, Some(plant), usize::MAX);
        assert_eq!(planted.identity, clean.identity, "{name}: identity");
        for (c, (a, b)) in clean.cells.iter().zip(&planted.cells).enumerate() {
            if c != col {
                assert_eq!(a, b, "{name}: {} changed", Kind::ALL[c].name());
                continue;
            }
            if a != b {
                assert!(
                    b.starts_with("DIFF") && b.contains(&want),
                    "{name}: {} caught elsewhere: {b}",
                    plant.name()
                );
                caught += 1;
            }
        }
    }
    eprintln!("plant {}: caught in {caught} files", plant.name());
    assert!(caught > 0, "plant {} not caught", plant.name());
}

#[test]
fn plant_neighbour_flag_is_caught_at_other_records() {
    caught_alone(Plant::NeighbourFlag);
}

#[test]
fn plant_drop_block_is_caught_at_edited_record() {
    caught_alone(Plant::DropBlock);
}

#[test]
fn plant_drop_global_block_is_caught_at_globals() {
    caught_alone(Plant::DropGlobalBlock);
}

#[test]
fn plant_skip_divider_blend_is_caught_at_pack_agrees() {
    caught_alone(Plant::SkipDividerBlend);
}

#[test]
fn plant_neighbour_channel_is_caught_at_other_channels() {
    caught_alone(Plant::NeighbourChannel);
}

#[test]
fn plant_off_by_one_is_caught_at_reads_back() {
    caught_alone(Plant::OffByOne);
}

#[test]
fn plant_also_next_channel_is_caught_at_edited_channels() {
    caught_alone(Plant::AlsoNextChannel);
}

/// The splitter reads what the writer writes: every generated file splits, and its parts cover
/// it from the first byte to the last.
#[test]
fn the_splitter_covers_every_generated_file() {
    for (name, bytes) in files() {
        let s = gate::split::split(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            s.image.end,
            bytes.len(),
            "{name}: the merged image ends the file"
        );
        let l = s.layers.as_ref().expect("generated files have layers");
        assert!(!l.records.is_empty(), "{name}: layers");
        for at in [0, 30, s.lm.start, l.records[0].whole.start, s.image.start] {
            assert_ne!(
                gate::split::locate(&s, at),
                "between sections",
                "{name}: byte {at}"
            );
        }
    }
}

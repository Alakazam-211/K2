//! The round-trip gate through the verbs, on the public test corpus (fetched by reference,
//! `scripts/fetch-corpus.sh`): each cell's edit is made by the pack's real verb, run for an agent
//! through the pack's runner (`command::run`) and the kit's blob-verb path, then read back from
//! the version it made and checked by the gate's own checks. The table must equal the committed
//! one (`tests/corpus/roundtrip-table.txt`), the same table the edit path gives. Two checks come
//! before the gate's: `landed` (the kit or the pack refused the call: its id) and `new-version`
//! (one new version, by the agent, with its verb and its verb log, and the version read kept as it
//! was). After each cell the file is put back as it came (a person's restore). The docs have no
//! file on disk here (the large files would be written back on every version);
//! `tests/verbs_session.rs` runs the verbs on files on disk. Prints layer IDs and counts, never
//! names or content. Fails when `PSD_PUBLIC_CORPUS` is not set.
//!
//! - `PSD_VERB_PLANT`: a plant's name (`k2_mpc_psd::mutant`), or unset. Echoed first. With
//!   `neighbour-touched` the run must fail with every changed cell in `visibility`, at `landed`
//!   (the kit refuses the stray layer, `MPC-E726`).
//! - `PSD_RT_MAX_LAYERS`: the most layers edited per file and kind (default 64), spread evenly.
//! - `PSD_RT_TABLE_OUT`: a path to write the table to as well.
//! - `PSD_VERB_TRACE`: set, one line per cell (its verb, layer ID, outcome and time).

mod gate;
mod kit;

use std::path::Path;

use gate::{header_line, run_file_with, Check, Kind, Orig, Outcome as Cell, Writer};
use k2_mpc_base::index::NodeKey;
use k2_mpc_base::session::{BlobSession, ConnId, ParticipantKind};
use k2_mpc_base::store::VersionId;
use k2_mpc_base::tools::ToolOptions;
use k2_mpc_psd::command::{self, Outcome, Run};
use k2_mpc_psd::edit::LayerEdit;
use k2_mpc_psd::verbs::{base64, blend_name, Verb};

/// The pack's verb for a gate edit of the layer `key`.
fn verb_of(key: &str, edit: &LayerEdit) -> (Verb, Vec<String>) {
    let k = key.to_owned();
    let w = |v: Verb, rest: Vec<String>| {
        let mut a: Vec<String> = v.name().split(' ').map(str::to_owned).collect();
        a.push(k.clone());
        a.extend(rest);
        (v, a)
    };
    match edit {
        LayerEdit::SetVisible(true) => w(Verb::Unhide, vec![]),
        LayerEdit::SetVisible(false) => w(Verb::Hide, vec![]),
        LayerEdit::Rename(n) => w(Verb::Rename, vec!["--".into(), n.clone()]),
        LayerEdit::SetOpacity(o) => w(Verb::Opacity, vec![o.to_string()]),
        LayerEdit::SetBlend(m) => w(Verb::Blend, vec![blend_name(*m)]),
        LayerEdit::Raise => w(Verb::Raise, vec![]),
        LayerEdit::Lower => w(Verb::Lower, vec![]),
        LayerEdit::Offset { dx, dy } => w(Verb::Move, vec!["--by".into(), format!("{dx},{dy}")]),
        LayerEdit::ReplaceChannel { channel, samples } => w(
            Verb::Pixels,
            vec![
                "--channel".into(),
                channel.to_string(),
                "--samples".into(),
                base64(samples),
            ],
        ),
    }
}

/// The gate's writer through the verbs: the agent claims the layer, runs the verb on the
/// current version (the file as it came), and the cell reads the version it made.
struct VerbWriter<'a> {
    s: &'a BlobSession,
    agent: ConnId,
    person: ConnId,
    original: VersionId,
}

impl VerbWriter<'_> {
    fn call(
        &self,
        _o: &Orig<'_>,
        key: &str,
        verb: Verb,
        argv: Vec<String>,
    ) -> Result<Vec<u8>, Cell> {
        let s = self.s;
        let base = kit::head(s);
        let id = s
            .claim_nodes(
                self.agent,
                &[NodeKey::parse(key).expect("a key")],
                None,
                None,
            )
            .map_err(|e| Cell::Diff(Check::Landed, format!("the claim: {e}")))?
            .id;
        let ran = command::run(
            s,
            self.agent,
            base,
            &[argv],
            &Run::new(),
            &ToolOptions::new(),
        );
        let _ = s.release_claim(self.agent, Some(id));
        let (output, log) = match ran {
            Ok(Outcome::Ran { output, log }) => (output, log),
            Ok(other) => return Err(Cell::Diff(Check::Landed, kit::outcome(&other))),
            Err(e) => return Err(Cell::Diff(Check::Landed, format!("the runner: {e}"))),
        };
        if let Some(id) = kit::err_id(&output) {
            let why = kit::err_message(&output);
            return Err(if id == "PSD-E003" {
                Cell::Unsupported(why)
            } else {
                Cell::Diff(Check::Landed, format!("{id}: {why}"))
            });
        }
        let Some(v) = output.version_made() else {
            return Err(Cell::Diff(
                Check::NewVersion,
                format!("the call made no version; the file is at v{}", kit::head(s)),
            ));
        };
        if v != base + 1 {
            return Err(Cell::Diff(
                Check::NewVersion,
                format!("v{v}, not v{}", base + 1),
            ));
        }
        let versions = s.versions(self.person).expect("versions");
        let by = versions
            .iter()
            .find(|(id, _)| *id == v)
            .map(|(_, b)| (b.author.clone(), b.verb.clone()));
        if by != Some(("agent".to_owned(), Some(verb.name().to_owned()))) {
            return Err(Cell::Diff(
                Check::NewVersion,
                format!("v{v} is {by:?}, not the agent's {}", verb.name()),
            ));
        }
        let blob_of = |id: VersionId| versions.iter().find(|(x, _)| *x == id).map(|(_, b)| b.blob);
        if blob_of(base).is_none() || blob_of(base) != blob_of(self.original) {
            return Err(Cell::Diff(
                Check::NewVersion,
                "the version read changed".into(),
            ));
        }
        match &log {
            Some(l)
                if l.version == v && l.agent == "agent" && l.base == base && l.ran_on == base => {}
            other => {
                return Err(Cell::Diff(
                    Check::NewVersion,
                    format!("the verb log: {other:?}"),
                ))
            }
        }
        Ok(kit::bytes_at(s, self.person, v))
    }
}

impl Writer for VerbWriter<'_> {
    fn write(
        &mut self,
        o: &Orig<'_>,
        _kind: Kind,
        _i: usize,
        lyid: u32,
        edit: &LayerEdit,
    ) -> Result<Vec<u8>, Cell> {
        let key = format!("@lyid:{lyid}");
        let (verb, argv) = verb_of(&key, edit);
        let base = kit::head(self.s);
        let trace = std::env::var_os("PSD_VERB_TRACE").is_some();
        let t0 = std::time::Instant::now();
        if trace {
            eprintln!("cell: {} {key} start", verb.name());
        }
        let got = self.call(o, &key, verb, argv);
        let ran_ms = t0.elapsed().as_millis();
        // the file as it came, for the next cell
        if kit::head(self.s) != base {
            self.s
                .restore(self.person, self.original)
                .expect("the person's restore");
            kit::index(self.s);
        }
        if trace {
            eprintln!(
                "cell: {} {key} {} ran_ms={ran_ms} total_ms={}",
                verb.name(),
                match &got {
                    Ok(_) => "ok".to_owned(),
                    Err(Cell::Unsupported(_)) => "unsupported".to_owned(),
                    Err(Cell::Diff(c, _)) => format!("diff at {}", c.name()),
                    Err(Cell::Ok) => "ok?".to_owned(),
                },
                t0.elapsed().as_millis()
            );
        }
        got
    }
}

#[test]
#[ignore = "the public corpus: scripts/public-corpus.sh runs it"]
fn every_public_corpus_file_round_trips_through_the_verbs() {
    kit::planted(run_corpus);
}

fn run_corpus() {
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
        eprintln!("start: {name}");
        let f = kit::fx("corpus");
        let doc = if name.ends_with(".psb") {
            "file.psb"
        } else {
            "file.psd"
        };
        let s = f.open_mem(doc, &bytes);
        let agent = f.join(&s, "agent", ParticipantKind::Agent);
        let person = f.join(&s, "person", ParticipantKind::Person);
        let mut w = VerbWriter {
            s: &s,
            agent,
            person,
            original: kit::head(&s),
        };
        let row = run_file_with(name, &bytes, cap, &mut w);
        for d in &row.details {
            eprintln!("{d}");
        }
        eprintln!(
            "file: {name} bytes={} versions={} took_ms={}",
            bytes.len(),
            kit::head(&s),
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
    eprintln!("verb round trip: planned {planned} files, printed {printed}; {cells} cells");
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
        "verb round trip: cells differ from the committed table"
    );
    eprintln!("verb round trip: ok, the table equals the committed one");
}

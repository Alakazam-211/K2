//! Switching a doc's engine (the standard engine and the native engine, a Beta): the
//! **re-mint**, the one code path that rebuilds a doc's live text on the other engine with its
//! blame kept (`docs/SESSIONS.md`, "Switching a doc's engine"). The switch uses it
//! ([`remint`]), and so does a revert's carry of the edits made since the switch ([`carry`]):
//! one path, not a second merge.
//!
//! **What it builds.** For each text root, the source's live text as runs (the engine's blame
//! runs, each with the provenance root the store's rows give it) is inserted, in order, into a
//! doc on the target engine, each run by a **fresh client per source client**, so blame can
//! still tell the authors apart. A client's runs go in one change per root (cut into changes of
//! at most [`CHANGE_HUNKS`] hunks and about [`CHANGE_BYTES`] inserted bytes, inside the native
//! engine's per-update limits). A native target is then cut, so its records are a checkpoint of
//! its text, as every stored native doc's first generation is. Nothing is written: the store
//! layer writes what [`Reminted`] holds, in its one transaction.
//!
//! **Units.** The standard engine counts a clock step per UTF-16 unit, the native engine per
//! scalar ([`crate::engine::Units`]), so a run's clocks differ between them wherever it holds an
//! astral character. Every mapping here goes through the run's own text: a source clock maps
//! to the target clock of the same character (an [`IdMap`] segment keeps, per run, the source
//! clocks of the characters whose units differ, so a lookup inside a run is a count of those
//! before it). ZWJ sequences and combining marks are several scalars, each its own element on
//! both engines.
//!
//! **The rows blame reads, rebuilt** ([`Reminted::rows`]):
//! - `change_clocks`: each inserted run's target clocks → the change its source clocks name (a
//!   restored run's: the restoring change; its root's: the change that first inserted it);
//! - `clients`: each fresh client → the source client's owner;
//! - `provenance`: each restored run's target clocks → its root, mapped as below;
//! - the revert window's records, their roots mapped as below, with their index and totals
//!   re-counted for the records' new sizes.
//!
//! **Roots (the choice, and why).** Blame names a restored character by its root's insert, and
//! a revert record names the elements each hunk inserted and deleted by their roots. A root is
//! either a live element (its own root: it maps to the element the re-mint made for it) or an
//! element not live now (text deleted before the switch, or the root of a restoration). The
//! second kind is mapped to a **phantom**: a target ID on a fresh client per source root client,
//! laid out in target units over the text the source rows give for it (a restored run's live
//! text, a record hunk's inserted or deleted text), with `change_clocks` rows that name the same
//! change as the source root's and a `clients` row for the same owner. A phantom is never an
//! element of the target doc, as the root it stands for is never live in the source: the
//! target's provenance index ([`crate::session::prov`]) holds a phantom live exactly when the
//! source held its root live (a restoration of it), so a later revert of a pre-switch change
//! acts as it would have on the source, by root, never laxer and never stricter. The same
//! mapping serves provenance and records, so the two always agree. The alternative, clearing
//! the roots of text deleted before the switch, would make most records with a deletion revert
//! by the older rules, would leave a record half known when only some of its hunks' roots were
//! deleted (one step's regions on a root must be all known or all unknown), and would lose the
//! original author of text a later revert puts back. Only a hunk a purge redacted has its roots
//! cleared: its text is blank, so its roots can't be laid out, and a revert never reads them
//! (it reports the hunk erased).
//!
//! **The carry** ([`carry`]): the old copy a revert puts back is the doc as the switch read it.
//! The switch is replayed from it with the clients it minted ([`ClientMap`], which its marker
//! keeps): the same target IDs, so each current character the switch made is known as the old
//! element it came from. Those survive; every other old character is deleted, and every current
//! run the switch didn't make is inserted by the same code as a switch inserts runs, with its
//! current blame. The current doc's records made after the switch are mapped back the same way.
//!
//! **Checks.** The engine's IDs after the build are compared with the map (every run where the
//! map says it is). The text and the file bytes are checked by [`decode_check`], on a decode of
//! exactly the state the store layer will write (the store's own reads see no uncommitted row,
//! so the check can't go through them). Blame is checked after the commit, through the real
//! session load.

// called by its rows here and by the session layer's switch and revert
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, BTreeSet};

use super::super::pack::Pack;
use super::super::prov::{live_runs, ElemId, IdRun, Ids, Run};
use super::text_cap;
use crate::doc::{ClientId, Doc, DocError, Edit, Neutral};
use crate::engine::Units;
use crate::schema::Kind;
use crate::session::error::{Result, SessionError};
use crate::store::{
    BlameRows, HunkRoots, RecordHunk, RecordRoot, RevertRecord, RevertStats, RootRuns, Seq,
    StoreError,
};
use crate::text::diff::Hunk;

/// At most this many hunks in one change the re-mint makes (the native engine counts at most
/// 65,536 runs and segments in an update).
pub(crate) const CHANGE_HUNKS: usize = 1024;
/// About this many inserted bytes in one change at most (the native engine's update frame is
/// 4 MiB; a run is at most 4,096 bytes, so a change goes past this by less than one run).
pub(crate) const CHANGE_BYTES: usize = 1 << 20;

/// The engine a re-mint builds on.
pub(crate) enum Target {
    /// The standard engine (Yrs).
    Standard,
    /// The native engine, under the doc's keys (the host's).
    #[cfg(feature = "native")]
    Native(crate::NativeKeys),
}

/// The target clients a re-mint used, by source client: what the switch's marker keeps, so a
/// revert's carry can replay the switch exactly ([`carry`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ClientMap {
    /// Per source client with live text, the fresh client that inserted its runs.
    pub live: BTreeMap<ClientId, ClientId>,
    /// Per source client whose roots aren't live text, the fresh client its phantoms are on.
    pub roots: BTreeMap<ClientId, ClientId>,
}

/// [`ClientMap`]'s stored layout's version.
const CLIENT_MAP_V1: u8 = 1;

impl ClientMap {
    /// The stored layout: version 1, then each map as a count and `(source, target)` pairs, in
    /// source order, little-endian.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut w = crate::store::enc::W::default();
        w.u8(CLIENT_MAP_V1);
        for m in [&self.live, &self.roots] {
            w.u32(m.len() as u32);
            for (&s, &t) in m {
                w.u64(s).u64(t);
            }
        }
        w.0
    }

    /// [`ClientMap::encode`]'s layout, read back; anything else is damage.
    pub(crate) fn decode(b: &[u8]) -> std::result::Result<Self, StoreError> {
        let mut r = crate::store::enc::R::new(b, "switch clients");
        if r.u8()? != CLIENT_MAP_V1 {
            return Err(StoreError::Corrupt("switch clients version"));
        }
        let mut out = ClientMap::default();
        for m in [&mut out.live, &mut out.roots] {
            let n = r.u32()? as usize;
            if n > b.len() {
                return Err(StoreError::Corrupt("switch clients"));
            }
            for _ in 0..n {
                let (s, t) = (r.u64()?, r.u64()?);
                m.insert(s, t);
            }
        }
        r.end()?;
        Ok(out)
    }
}

/// Where a re-mint's fresh clients come from.
pub(crate) enum Fresh<'a> {
    /// Drawn as the session mints clients, none for which this is true (the caller's: a client
    /// the doc's `clients` rows already hold), none named anywhere in the source or its rows,
    /// and none twice.
    Mint(&'a dyn Fn(ClientId) -> bool),
    /// Exactly these: a replay of an earlier build (the carry's).
    Given(&'a ClientMap),
}

/// One run of a root's live text on both engines, in text order: `bytes` of text whose
/// character `k` source units in has source ID `source + k`, and `k'` target units in, target ID
/// `target + k'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RunMap {
    pub bytes: u32,
    pub source: ElemId,
    /// In the source engine's units.
    pub source_units: u64,
    pub target: ElemId,
    /// In the target engine's units.
    pub target_units: u64,
}

/// What a re-mint counted (the switch's report).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Counts {
    /// Runs inserted on the target.
    pub runs: u64,
    /// Fresh clients for live text.
    pub clients: u64,
    /// Fresh clients for phantom roots.
    pub root_clients: u64,
    /// Record root runs mapped onto live text.
    pub roots_live: u64,
    /// Record root runs mapped onto phantoms (text not live now).
    pub roots_phantom: u64,
    /// Record hunks whose roots were cleared (redacted by a purge).
    pub roots_cleared: u64,
    /// The carry's: old characters kept, and old characters deleted (bytes).
    pub kept_bytes: u64,
    pub deleted_bytes: u64,
}

/// The target's state, as the store layer writes it.
pub(crate) enum Built {
    /// The standard engine: the snapshot at the head (the log after it empty).
    Standard { snapshot: Vec<u8> },
    /// The native engine: generation 0, the doc's records (`cut` of them, from the first, its
    /// cut: all of them), the writer's config, the position the cut stands for, and the key the
    /// generation row is sealed with.
    #[cfg(feature = "native")]
    Native {
        records: Vec<Vec<u8>>,
        cut: usize,
        writer: Vec<u8>,
        base: u64,
        gens: crate::store::GensKey,
    },
}

/// A re-mint's result ([`remint`], [`carry`]). Not yet checked: the store layer runs
/// [`decode_check`] on it before its transaction commits.
pub(crate) struct Reminted {
    /// The doc on the target engine (the carry's: the old copy, with the edits since carried).
    pub doc: Doc,
    /// Per text root, its runs on both engines, in text order (the carry's: the old copy's
    /// characters it kept, then mapped to the old IDs, and the runs it inserted).
    pub map: Vec<(&'static str, Vec<RunMap>)>,
    /// The fresh clients, by source client (the switch's marker keeps them).
    pub clients: ClientMap,
    /// The doc's rows after the switch (or the revert): `spans`, `prov`, `records`, `index`,
    /// `stats` and `pending` are the doc's whole rows in those tables (what replaces them);
    /// `owners` holds only the `clients` rows to add (the fresh clients and the phantoms'; the
    /// doc's other rows there are kept).
    pub rows: BlameRows,
    /// The target's state, to write.
    pub state: Built,
    pub counts: Counts,
}

/// What [`decode_check`] found different.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    /// A text root's text.
    Text,
    /// The file the pack renders from the doc.
    File,
}

impl Check {
    /// Its name, as a refusal's `check` detail gives it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Check::Text => "text",
            Check::File => "file",
        }
    }
}

/// A [`decode_check`] difference: the check and its root (`None`: the file).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mismatch {
    pub check: Check,
    pub root: Option<&'static str>,
}

/// Rebuild `source`'s live text on `target`, with its blame kept (module docs). `rows` are the
/// source's rows as the store holds them ([`crate::store::DocStore::blame_rows`]). Text roots
/// only; to the native engine, a live text past the native text cap is refused first
/// ([`SessionError::NativeTextCap`], `MPC-E909`), nothing built.
pub(crate) fn remint(
    source: &Doc,
    rows: &BlameRows,
    target: Target,
    fresh: Fresh<'_>,
) -> Result<Reminted> {
    let schema = *source.schema();
    let make = move || -> Result<Doc> {
        Ok(match target {
            Target::Standard => Doc::new(schema)?,
            #[cfg(feature = "native")]
            Target::Native(keys) => Doc::new_native_detached(schema, keys)?.0,
        })
    };
    let out = switch_build(source, rows, make, fresh)?;
    assemble(out, None, rows, BTreeMap::new())
}

/// The switch's build: `source` onto an empty doc `make` makes.
fn switch_build(
    source: &Doc,
    rows: &BlameRows,
    make: impl FnOnce() -> Result<Doc>,
    fresh: Fresh<'_>,
) -> Result<Out> {
    let src = Source::of(source, rows)?;
    let mut doc = make()?;
    check_cap(&doc, &src)?;
    let present = src
        .roots
        .iter()
        .map(|r| vec![false; r.runs.len()])
        .collect();
    let mut avoid = BTreeSet::new();
    src.clients_named(&mut avoid);
    let clients = match fresh {
        Fresh::Mint(taken) => Clients::Mint { taken, avoid },
        Fresh::Given(m) => Clients::Given(m),
    };
    let records: Vec<(Seq, &RevertRecord)> = rows.records.iter().map(|(s, r)| (*s, r)).collect();
    build(
        &src,
        &mut doc,
        Placed {
            present,
            known: Vec::new(),
        },
        clients,
        &records,
        false,
    )
    .map(|b| Out { doc, b })
}

/// An empty doc on `current`'s engine and schema, the replay's base: for a native doc, a detached
/// native doc under its keys; else a new doc of its schema.
fn empty_like(current: &Doc) -> Result<Doc> {
    #[cfg(feature = "native")]
    if current.is_native() {
        return Ok(current.native_detached_like()?.0);
    }
    Ok(Doc::new(*current.schema())?)
}

/// A revert's carry (module docs): `old` is the old copy the revert puts back (decoded from the
/// parked rows; a native one with [`Doc::native_from_records`], its records in memory), with its
/// rows as parked (`old_rows`); `switched` the clients the switch minted; `current` the doc now
/// (on the engine the switch moved it to) with its rows (`cur_rows`); `since` the head at the
/// switch (the changes after it are the ones carried). Returns `old` with the current text,
/// every carried run blamed as now, and the rows after the revert.
pub(crate) fn carry(
    mut old: Doc,
    old_rows: &BlameRows,
    switched: &ClientMap,
    current: &Doc,
    cur_rows: &BlameRows,
    since: Seq,
    fresh: &dyn Fn(ClientId) -> bool,
) -> Result<Reminted> {
    // the switch again, from the old copy, with its own clients: the same IDs it made
    let make = || empty_like(current);
    let replay = switch_build(&old, old_rows, make, Fresh::Given(switched))?;
    let known_live = replay.b.ids.inverse();
    let known_roots = replay.b.phantom.inverse();
    drop(replay);
    let src = Source::of(current, cur_rows)?;
    // back to the native engine, the carried text within its cap first
    check_cap(&old, &src)?;
    let ou = old.units();
    // which of the current runs the switch made: survivors, as the old elements they came from
    let mut present = Vec::with_capacity(src.roots.len());
    let mut kept: BTreeMap<(ClientId, u64), u64> = BTreeMap::new();
    let made: BTreeSet<ClientId> = switched.live.values().copied().collect();
    for r in &src.roots {
        let mut p = Vec::with_capacity(r.runs.len());
        for (i, run) in r.runs.iter().enumerate() {
            let t = r.text_of(i);
            let subs = split(&[&known_live], src.su, run.id, t);
            let mapped = subs.iter().filter(|s| s.target.is_some()).count();
            if mapped == 0 {
                if made.contains(&run.id.client) {
                    return Err(malformed("a run the switch made isn't in its map"));
                }
                p.push(false);
                continue;
            }
            if mapped != subs.len() {
                return Err(malformed("a run the switch made is only partly in its map"));
            }
            for s in &subs {
                let to = s.target.expect("mapped");
                kept.insert((to.client, to.clock), to.clock + ou.of(&t[s.lo..s.hi]));
            }
            p.push(true);
        }
        present.push(p);
    }
    // every old character the switch made no survivor of is deleted, in one change
    let mut avoid = BTreeSet::new();
    src.clients_named(&mut avoid);
    avoid.extend(switched.live.values().copied());
    avoid.extend(switched.roots.values().copied());
    old_rows_clients(old_rows, &mut avoid);
    let deleter = draw(fresh, &mut avoid);
    let mut counts = Counts::default();
    let mut dels: Vec<Edit> = Vec::new();
    for r in &src.roots {
        let text = old.text(r.name)?;
        let blame = old.blame_runs(r.name)?;
        let mut hunks: Vec<Hunk> = Vec::new();
        let mut at = 0usize;
        for b in &blame {
            let mut clock = b.clock;
            let piece = text
                .get(at..at + b.bytes)
                .ok_or_else(|| malformed("the old copy's runs don't fit its text"))?;
            for (o, ch) in piece.char_indices() {
                let (s, e) = (at + o, at + o + ch.len_utf8());
                if covered(&kept, b.client, clock) {
                    counts.kept_bytes += (e - s) as u64;
                } else {
                    counts.deleted_bytes += (e - s) as u64;
                    match hunks.last_mut() {
                        Some(h) if h.end == s => h.end = e,
                        _ => hunks.push(Hunk {
                            start: s,
                            end: e,
                            insert: String::new(),
                        }),
                    }
                }
                clock += ou.of_char(ch);
            }
            at += b.bytes;
        }
        if at != text.len() {
            return Err(malformed("the old copy's runs don't cover its text"));
        }
        if !hunks.is_empty() {
            dels.push(Edit::Text {
                root: r.name.to_owned(),
                hunks,
            });
        }
    }
    delete_in_chunks(&mut old, deleter, dels)?;
    // what is left is the switch's text the current doc still holds, in order
    for (r, p) in src.roots.iter().zip(&present) {
        let mut want = String::new();
        for (i, keep) in p.iter().enumerate() {
            if *keep {
                want.push_str(r.text_of(i));
            }
        }
        if old.text(r.name)? != want {
            return Err(malformed(
                "the old copy doesn't hold the text the switch made from it",
            ));
        }
    }
    // the changes since: their records mapped back; earlier records as the old copy kept them
    let records: Vec<(Seq, &RevertRecord)> = cur_rows
        .records
        .iter()
        .filter(|(s, _)| **s > since || !old_rows.records.contains_key(*s))
        .map(|(s, r)| (*s, r))
        .collect();
    let mut b = build(
        &src,
        &mut old,
        Placed {
            present,
            known: vec![known_live, known_roots],
        },
        Clients::Mint {
            taken: fresh,
            avoid,
        },
        &records,
        true,
    )?;
    b.counts.kept_bytes = counts.kept_bytes;
    b.counts.deleted_bytes = counts.deleted_bytes;
    let kept_records: BTreeMap<Seq, RevertRecord> = cur_rows
        .records
        .keys()
        .filter(|s| **s <= since)
        .filter_map(|s| old_rows.records.get(s).map(|r| (*s, r.clone())))
        .collect();
    // the rows the carry adds go beside the old copy's own; the window is the current one
    assemble(Out { doc: old, b }, Some(old_rows), cur_rows, kept_records)
}

/// Delete `dels` (text edits of deletions only, on the doc's texts now) as `client`, in
/// changes of at most [`CHANGE_HUNKS`] hunks, the last hunks first (so an earlier chunk's
/// positions stay as they are).
fn delete_in_chunks(doc: &mut Doc, client: ClientId, dels: Vec<Edit>) -> Result<()> {
    for e in dels {
        let Edit::Text { root, hunks } = e else {
            continue;
        };
        let mut rest = hunks;
        while !rest.is_empty() {
            let cut = rest.len().saturating_sub(CHANGE_HUNKS);
            let chunk = rest.split_off(cut);
            doc.edit_made(
                client,
                &[Edit::Text {
                    root: root.clone(),
                    hunks: chunk,
                }],
            )?;
        }
    }
    Ok(())
}

/// Every client `rows` name (as a key, a root, an owner, a record's root), into `out`.
fn old_rows_clients(rows: &BlameRows, out: &mut BTreeSet<ClientId>) {
    out.extend(rows.spans.keys().map(|k| k.0));
    out.extend(rows.prov.keys().map(|k| k.0));
    out.extend(rows.prov.values().map(|v| v.1 .0));
    out.extend(rows.owners.keys().copied());
    for rec in rows.records.values() {
        for r in &rec.roots {
            for h in &r.hunks {
                if let Some(x) = &h.roots {
                    out.extend(x.inserted.iter().chain(&x.deleted).map(|r| r.2));
                }
            }
        }
    }
}

/// Whether `kept` (merged clock ranges by `(client, start)`, valued their end) covers `client`'s
/// clock `clock`.
fn covered(kept: &BTreeMap<(ClientId, u64), u64>, client: ClientId, clock: u64) -> bool {
    kept.range(..=(client, clock))
        .next_back()
        .is_some_and(|((c, s), e)| *c == client && *s <= clock && clock < *e)
}

/// Check what `built` is about to have written by decoding exactly that state (the snapshot
/// through [`Doc::from_store`] over an in-memory load; the native records through the engine's
/// own record load of them in memory): each text root's text against `want` (the source's), and
/// the file `pack` renders from each (with `codec`, the doc's). `None`: equal. The first check
/// that differs, with its root, otherwise; never content.
pub(crate) fn decode_check(
    built: &Reminted,
    want: &[(&'static str, String)],
    pack: &dyn Pack,
    codec: &[u8],
) -> Result<Option<Mismatch>> {
    let schema = *built.doc.schema();
    let decoded = match &built.state {
        Built::Standard { snapshot } => Doc::from_store(
            schema,
            &crate::store::Loaded {
                snapshot: Some((0, snapshot.clone())),
                updates: Vec::new(),
            },
        )?,
        #[cfg(feature = "native")]
        Built::Native {
            records,
            cut,
            writer,
            base,
            ..
        } => built
            .doc
            .native_from_records_like(records, writer, *base, *cut)?,
    };
    for (root, text) in want {
        if decoded.text(root)? != *text {
            return Ok(Some(Mismatch {
                check: Check::Text,
                root: Some(root),
            }));
        }
    }
    let content: Vec<(String, Neutral)> = schema
        .roots
        .iter()
        .map(|(r, _)| {
            let t = want
                .iter()
                .find(|(w, _)| w == r)
                .map(|(_, t)| t.clone())
                .unwrap_or_default();
            ((*r).to_owned(), Neutral::Text(t))
        })
        .collect();
    let file = pack.encode(&content, codec)?;
    let got = pack.encode(&decoded.export_neutral()?, codec);
    if got.as_deref().ok() != Some(file.as_slice()) {
        return Ok(Some(Mismatch {
            check: Check::File,
            root: None,
        }));
    }
    Ok(None)
}

// ------------------------------------------------------------------------------------------
// The build

/// A source doc as runs: per text root, its text and its live runs (the engine's blame runs
/// with each element's root, `crate::session::prov`'s), in the source's units.
struct Source<'a> {
    rows: &'a BlameRows,
    su: Units,
    roots: Vec<SrcRoot>,
}

struct SrcRoot {
    name: &'static str,
    text: String,
    runs: Vec<Run>,
    /// Each run's first byte in `text`.
    offs: Vec<usize>,
}

impl SrcRoot {
    fn text_of(&self, i: usize) -> &str {
        let at = self.offs[i];
        &self.text[at..at + self.runs[i].bytes as usize]
    }
}

impl<'a> Source<'a> {
    fn of(doc: &Doc, rows: &'a BlameRows) -> Result<Self> {
        let schema = *doc.schema();
        if let Some((_, k)) = schema.roots.iter().find(|(_, k)| *k != Kind::Text) {
            return Err(DocError::Unsupported(*k).into());
        }
        let su = doc.units();
        let mut roots = Vec::with_capacity(schema.roots.len());
        for &(name, _) in schema.roots {
            let text = doc.text(name)?;
            let blame = doc.blame_runs(name)?;
            let mut provs = Vec::with_capacity(blame.len());
            let mut at = 0usize;
            for b in &blame {
                let t = text
                    .get(at..at + b.bytes)
                    .ok_or_else(|| malformed("the engine's runs don't fit the text"))?;
                provs.push(rows.prov_meeting(b.client, b.clock, b.clock + su.of(t)));
                at += b.bytes;
            }
            if at != text.len() {
                return Err(malformed("the engine's runs don't cover the text"));
            }
            let runs = live_runs(su, &text, &blame, &provs);
            let mut offs = Vec::with_capacity(runs.len());
            let mut at = 0usize;
            for r in &runs {
                offs.push(at);
                at += r.bytes as usize;
            }
            roots.push(SrcRoot {
                name,
                text,
                runs,
                offs,
            });
        }
        Ok(Source { rows, su, roots })
    }

    /// Every client the source's runs and rows name, into `out`.
    fn clients_named(&self, out: &mut BTreeSet<ClientId>) {
        for r in &self.roots {
            for run in &r.runs {
                out.insert(run.id.client);
                if let Some(x) = run.root {
                    out.insert(x.client);
                }
            }
        }
        old_rows_clients(self.rows, out);
    }
}

/// Refuse a live text past the native text cap (`MPC-E909`) before anything is built.
fn check_cap(doc: &Doc, src: &Source<'_>) -> Result<()> {
    let empty: Vec<(&'static str, crate::SharedText)> = src
        .roots
        .iter()
        .map(|r| (r.name, crate::SharedText::new(String::new())))
        .collect();
    let edits: Vec<Edit> = src
        .roots
        .iter()
        .map(|r| Edit::Text {
            root: r.name.to_owned(),
            hunks: vec![Hunk {
                start: 0,
                end: 0,
                insert: r.text.clone(),
            }],
        })
        .collect();
    text_cap::check_text_cap(doc, &empty, &edits)
}

/// Where the fresh clients come from, inside a build.
enum Clients<'a> {
    Mint {
        taken: &'a dyn Fn(ClientId) -> bool,
        avoid: BTreeSet<ClientId>,
    },
    Given(&'a ClientMap),
}

impl Clients<'_> {
    /// The fresh client for source client `c`: live text's (`roots: false`) or a phantom's.
    fn get(&mut self, c: ClientId, roots: bool) -> Result<ClientId> {
        match self {
            Clients::Mint { taken, avoid } => Ok(draw(*taken, avoid)),
            Clients::Given(m) => (if roots { &m.roots } else { &m.live })
                .get(&c)
                .copied()
                .ok_or_else(|| malformed("the switch's clients don't name a client of the doc")),
        }
    }
}

/// A client drawn as the session mints them: none `taken` says is, none in `avoid` (which it
/// joins).
fn draw(taken: &dyn Fn(ClientId) -> bool, avoid: &mut BTreeSet<ClientId>) -> ClientId {
    loop {
        let c = super::mint_client_id();
        if !taken(c) && avoid.insert(c) {
            return c;
        }
    }
}

/// What the target holds before a build: per root, per source run, whether it is there
/// already (the carry's survivors), and the maps from source IDs to target IDs it knows of
/// already (the carry's: the inverse of the switch).
struct Placed {
    present: Vec<Vec<bool>>,
    known: Vec<IdMap>,
}

/// A build's result, before its rows are assembled.
struct Built0 {
    map: Vec<(&'static str, Vec<RunMap>)>,
    clients: ClientMap,
    spans: BTreeMap<(ClientId, u64), (u64, Seq)>,
    prov: BTreeMap<(ClientId, u64), (u64, (ClientId, u64))>,
    owners: BTreeMap<ClientId, String>,
    records: BTreeMap<Seq, RevertRecord>,
    counts: Counts,
    /// Every inserted run's source IDs → its target IDs.
    ids: IdMap,
    /// Phantom roots: source root IDs → their phantoms.
    phantom: IdMap,
}

struct Out {
    doc: Doc,
    b: Built0,
}

/// Target units, with the plant `switch-units-as-bytes` (a run's length taken as its bytes),
/// read once per build.
#[derive(Clone, Copy)]
struct Tu {
    u: Units,
    bytes: bool,
}

impl Tu {
    fn of(self, s: &str) -> u64 {
        if self.bytes {
            s.len() as u64
        } else {
            self.u.of(s)
        }
    }
}

/// Insert `src`'s runs that `placed` doesn't hold into `doc` (module docs), then rebuild the
/// rows blame reads for them and map `records`' roots. `carry`: the carry's build (its plant).
fn build(
    src: &Source<'_>,
    doc: &mut Doc,
    placed: Placed,
    mut clients: Clients<'_>,
    records: &[(Seq, &RevertRecord)],
    carry: bool,
) -> Result<Built0> {
    let su = src.su;
    let tu = Tu {
        u: doc.units(),
        bytes: crate::beta_plant::planted("switch-units-as-bytes"),
    };
    let Placed { present, known } = placed;
    let mut fen: Vec<Fenwick> = src
        .roots
        .iter()
        .zip(&present)
        .map(|(r, p)| {
            let mut f = Fenwick::new(r.runs.len());
            for (i, keep) in p.iter().enumerate() {
                if *keep {
                    f.add(i, u64::from(r.runs[i].bytes));
                }
            }
            f
        })
        .collect();
    let mut target: Vec<Vec<Option<ElemId>>> =
        src.roots.iter().map(|r| vec![None; r.runs.len()]).collect();
    // the groups: one per source client, in order of its first run (the plant
    // `switch-blames-import`: one group, as if one client had written all of it)
    let one = crate::beta_plant::planted("switch-blames-import");
    let mut skip = carry && crate::beta_plant::planted("revert-carry-drops-run");
    let mut order: Vec<ClientId> = Vec::new();
    let mut members: BTreeMap<ClientId, Vec<(usize, usize)>> = BTreeMap::new();
    for (ri, r) in src.roots.iter().enumerate() {
        for (i, run) in r.runs.iter().enumerate() {
            if present[ri][i] {
                continue;
            }
            if skip {
                // the plant: the carry leaves this run out
                skip = false;
                continue;
            }
            let g = match order.first() {
                Some(&first) if one => first,
                _ => run.id.client,
            };
            members
                .entry(g)
                .or_insert_with(|| {
                    order.push(g);
                    Vec::new()
                })
                .push((ri, i));
        }
    }
    let mut map_clients = ClientMap::default();
    let mut counts = Counts::default();
    for g in &order {
        let client = clients.get(*g, false)?;
        map_clients.live.insert(*g, client);
        counts.clients += 1;
        let mut chunk = Chunk::default();
        for &(ri, i) in &members[g] {
            let r = &src.roots[ri];
            let t = r.text_of(i);
            if chunk.full(t.len()) {
                chunk.flush(doc, client, src, &mut fen, &mut target, tu)?;
            }
            let pos = fen[ri].prefix(i) as usize;
            chunk.push(ri, pos, i, t);
            counts.runs += 1;
        }
        chunk.flush(doc, client, src, &mut fen, &mut target, tu)?;
    }
    // the maps: each inserted run's IDs, and the live own roots among them
    let mut ids = IdMap::new(su, tu.u);
    let mut own = IdMap::new(su, tu.u);
    let known_refs: Vec<&IdMap> = known.iter().collect();
    let mut map = Vec::with_capacity(src.roots.len());
    for (ri, r) in src.roots.iter().enumerate() {
        let mut m = Vec::with_capacity(r.runs.len());
        for (i, run) in r.runs.iter().enumerate() {
            let t = r.text_of(i);
            if present[ri][i] {
                // a survivor: the old elements it came from
                for s in split(&known_refs, su, run.id, t) {
                    if let Some(to) = s.target {
                        let piece = &t[s.lo..s.hi];
                        m.push(RunMap {
                            bytes: piece.len() as u32,
                            source: s.source,
                            source_units: su.of(piece),
                            target: to,
                            target_units: tu.u.of(piece),
                        });
                    }
                }
                continue;
            }
            let Some(to) = target[ri][i] else { continue };
            ids.add(run.id, t, to);
            if run.root.is_none() {
                own.add(run.id, t, to);
            }
            m.push(RunMap {
                bytes: run.bytes,
                source: run.id,
                source_units: run.units,
                target: to,
                target_units: tu.u.of(t),
            });
        }
        map.push((r.name, m));
    }
    // the engine's IDs are the map's
    for (name, m) in &map {
        let text = doc.text(name)?;
        let mut want = Ids::default();
        for x in m {
            want.push(IdRun {
                bytes: x.bytes,
                units: x.target_units,
                start: x.target,
            });
        }
        let mut got = Ids::default();
        let mut at = 0usize;
        for b in doc.blame_runs(name)? {
            let piece = text
                .get(at..at + b.bytes)
                .ok_or_else(|| malformed("the target's runs don't fit its text"))?;
            got.push(IdRun {
                bytes: b.bytes as u32,
                units: tu.u.of(piece),
                start: ElemId::new(b.client, b.clock),
            });
            at += b.bytes;
        }
        if got != want {
            return Err(SessionError::Doc(DocError::Apply(format!(
                "switching the engine: the target's IDs on root {name:?} aren't the ones its map names"
            ))));
        }
    }
    // phantoms: every root no map places, laid out per source root client
    let mut maps: Vec<&IdMap> = known.iter().collect();
    maps.push(&own);
    let mut pieces: BTreeMap<ClientId, Vec<(u64, String)>> = BTreeMap::new();
    let mut unplaced = |start: ElemId, text: &str| {
        for s in split(&maps, su, start, text) {
            if s.target.is_none() {
                pieces
                    .entry(s.source.client)
                    .or_default()
                    .push((s.source.clock, text[s.lo..s.hi].to_owned()));
            }
        }
    };
    for (ri, r) in src.roots.iter().enumerate() {
        for (i, run) in r.runs.iter().enumerate() {
            if let (Some(root), Some(_)) = (run.root, target[ri][i]) {
                unplaced(root, r.text_of(i));
            }
        }
    }
    for (_, rec) in records {
        for_each_root_run(rec, |start, text| unplaced(start, text))?;
    }
    let phantom = layout(pieces, su, tu, &mut clients, &mut map_clients, &mut counts)?;
    maps.push(&phantom);
    // the rows blame reads
    let mut spans = BTreeMap::new();
    let mut prov = BTreeMap::new();
    let drop_prov = crate::beta_plant::planted("switch-drops-provenance");
    for (ri, r) in src.roots.iter().enumerate() {
        for (i, run) in r.runs.iter().enumerate() {
            let Some(to) = target[ri][i] else { continue };
            let t = r.text_of(i);
            let meets =
                src.rows
                    .spans_meeting(run.id.client, run.id.clock, run.id.clock + run.units);
            for p in span_pieces(su, tu, run.id.clock, t, &meets) {
                spans.insert(
                    (to.client, to.clock + p.toff),
                    (to.clock + p.toff + p.tlen, p.seq),
                );
            }
            let Some(root) = run.root else { continue };
            if drop_prov {
                continue;
            }
            for s in split(&maps, su, root, t) {
                let rt = s
                    .target
                    .ok_or_else(|| malformed("a restored run's root has no place"))?;
                let off = tu.of(&t[..s.lo]);
                let len = tu.of(&t[s.lo..s.hi]);
                prov.insert(
                    (to.client, to.clock + off),
                    (to.clock + off + len, (rt.client, rt.clock)),
                );
            }
        }
    }
    // the plant `switch-stand-in-wrong-change`: each stand-in root's span names the change
    // after the right one (its IDs stay where they are)
    let wrong_change = crate::beta_plant::planted("switch-stand-in-wrong-change");
    for seg in phantom.pieces.iter() {
        let meets = src
            .rows
            .spans_meeting(seg.source.client, seg.source.clock, seg.end);
        for p in span_pieces(su, tu, seg.source.clock, &seg.text, &meets) {
            let seq = if wrong_change { p.seq + 1 } else { p.seq };
            spans.insert(
                (seg.target.client, seg.target.clock + p.toff),
                (seg.target.clock + p.toff + p.tlen, seq),
            );
        }
    }
    let spans = joined(spans);
    // the fresh clients' owners: their source clients'
    let mut owners = BTreeMap::new();
    for (s, t) in map_clients.live.iter().chain(&map_clients.roots) {
        if let Some(pid) = src.rows.owners.get(s) {
            owners.insert(*t, pid.clone());
        }
    }
    if crate::beta_plant::planted("switch-swaps-run-authors") {
        // the plant: the first two fresh clients with different owners swap them (their IDs
        // stay where they are)
        let live: Vec<ClientId> = map_clients.live.values().copied().collect();
        let pair = live.iter().enumerate().find_map(|(k, a)| {
            live[k + 1..]
                .iter()
                .find(|b| {
                    owners.contains_key(a)
                        && owners.contains_key(*b)
                        && owners.get(a) != owners.get(*b)
                })
                .map(|b| (*a, *b))
        });
        if let Some((a, b)) = pair {
            let (pa, pb) = (owners[&a].clone(), owners[&b].clone());
            owners.insert(a, pb);
            owners.insert(b, pa);
        }
    }
    // the records, their roots mapped the same way
    let mut out_records = BTreeMap::new();
    for (seq, rec) in records {
        out_records.insert(*seq, remap_record(rec, &maps, su, tu, &mut counts)?);
    }
    Ok(Built0 {
        map,
        clients: map_clients,
        spans,
        prov,
        owners,
        records: out_records,
        counts,
        ids,
        phantom,
    })
}

/// The rows after a build: `base`'s spans and provenance (the carry's old copy's; `None` for a
/// switch) with the build's, the build's owners, and the revert window: `kept` (records the
/// old copy kept as they were) and the build's mapped records, with `window`'s index and totals
/// re-counted for their sizes.
fn assemble(
    out: Out,
    base: Option<&BlameRows>,
    window: &BlameRows,
    kept: BTreeMap<Seq, RevertRecord>,
) -> Result<Reminted> {
    let Out { mut doc, b } = out;
    let (mut spans, mut prov) = match base {
        Some(base) => (base.spans.clone(), base.prov.clone()),
        None => (BTreeMap::new(), BTreeMap::new()),
    };
    spans.extend(b.spans);
    prov.extend(b.prov);
    let mut records = kept;
    records.extend(b.records);
    let (index, stats) = window_rows(window, &records)?;
    let rows = BlameRows {
        spans,
        prov,
        owners: b.owners,
        records,
        index,
        stats,
        pending: window.pending.clone(),
    };
    let state = finish(&mut doc)?;
    Ok(Reminted {
        doc,
        map: b.map,
        clients: b.clients,
        rows,
        state,
        counts: b.counts,
    })
}

/// The revert window's index and totals for `records` (the window's records after): each
/// record's index row with its new size, and the totals moved by each record's size change (a
/// pending one's in the pending bytes too). Index rows of records not given stay as they are.
fn window_rows(
    window: &BlameRows,
    records: &BTreeMap<Seq, RevertRecord>,
) -> Result<(WindowIndex, RevertStats)> {
    let mut index = window.index.clone();
    let (mut bytes, mut pending) = (0i128, 0i128);
    for (seq, rec) in records {
        let Some((at, old)) = window.index.get(seq).copied() else {
            continue;
        };
        let n = BlameRows::record_bytes(rec)?;
        index.insert(*seq, (at, n));
        let d = i128::from(n) - i128::from(old);
        bytes += d;
        if window.pending.contains(seq) {
            pending += d;
        }
    }
    let moved = |v: u64, d: i128| u64::try_from((i128::from(v) + d).max(0)).unwrap_or(u64::MAX);
    let mut stats = window.stats;
    stats.bytes = moved(stats.bytes, bytes);
    stats.pending_bytes = moved(stats.pending_bytes, pending);
    Ok((index, stats))
}

/// The revert window's index: change → `(at_ms, the record's bytes)`.
type WindowIndex = BTreeMap<Seq, (u64, u64)>;

/// The target's state to write: a native doc cut (its records a checkpoint of its text), a
/// standard doc's snapshot.
fn finish(doc: &mut Doc) -> Result<Built> {
    #[cfg(feature = "native")]
    if doc.is_native() {
        let base = doc.native_recut_detached()?;
        return Ok(Built::Native {
            records: doc.native_first_records()?,
            cut: doc.native_first_cut()?,
            writer: doc.native_writer_config()?,
            base,
            gens: doc.native_gens_key()?,
        });
    }
    Ok(Built::Standard {
        snapshot: doc.encode_state()?,
    })
}

/// One change's worth of inserts by one client, per root, being gathered.
#[derive(Default)]
struct Chunk {
    /// Per root in it: the root, its hunks, and each hunk's source runs.
    roots: Vec<(usize, Vec<Hunk>, Vec<Vec<usize>>)>,
    hunks: usize,
    bytes: usize,
}

impl Chunk {
    /// Whether `more` bytes (a new hunk at most) would take it past a change's limits.
    fn full(&self, more: usize) -> bool {
        self.hunks > 0 && (self.hunks >= CHANGE_HUNKS || self.bytes + more > CHANGE_BYTES)
    }

    /// Run `i` of root `ri` (text `t`), inserted at `pos` of the root's text before the change:
    /// joined to the root's last hunk when that inserts at the same place (no run between them
    /// is there yet).
    fn push(&mut self, ri: usize, pos: usize, i: usize, t: &str) {
        self.bytes += t.len();
        let entry = match self.roots.iter_mut().position(|e| e.0 == ri) {
            Some(k) => &mut self.roots[k],
            None => {
                self.roots.push((ri, Vec::new(), Vec::new()));
                self.roots.last_mut().expect("just pushed")
            }
        };
        match entry.1.last_mut() {
            Some(h) if h.start == pos => {
                h.insert.push_str(t);
                entry.2.last_mut().expect("in step").push(i);
            }
            _ => {
                entry.1.push(Hunk {
                    start: pos,
                    end: pos,
                    insert: t.to_owned(),
                });
                entry.2.push(vec![i]);
                self.hunks += 1;
            }
        }
    }

    /// Apply the gathered inserts as one change by `client`, and note each run's target IDs
    /// (from the engine's own: each hunk's first inserted clock).
    fn flush(
        &mut self,
        doc: &mut Doc,
        client: ClientId,
        src: &Source<'_>,
        fen: &mut [Fenwick],
        target: &mut [Vec<Option<ElemId>>],
        tu: Tu,
    ) -> Result<()> {
        if self.roots.is_empty() {
            return Ok(());
        }
        let edits: Vec<Edit> = self
            .roots
            .iter()
            .map(|(ri, hunks, _)| Edit::Text {
                root: src.roots[*ri].name.to_owned(),
                hunks: hunks.clone(),
            })
            .collect();
        let made = doc.edit_made(client, &edits)?;
        for ((ri, hunks, runs), firsts) in self.roots.iter().zip(&made.firsts) {
            if firsts.len() != hunks.len() {
                return Err(malformed(
                    "the engine's firsts don't match the change's hunks",
                ));
            }
            let r = &src.roots[*ri];
            for (h_runs, first) in runs.iter().zip(firsts) {
                let mut clock = *first;
                for &i in h_runs {
                    target[*ri][i] = Some(ElemId::new(client, clock));
                    clock += tu.of(r.text_of(i));
                    fen[*ri].add(i, u64::from(r.runs[i].bytes));
                }
            }
        }
        *self = Chunk::default();
        Ok(())
    }
}

/// Byte prefix sums over a root's runs (those already in the target).
struct Fenwick(Vec<u64>);

impl Fenwick {
    fn new(n: usize) -> Self {
        Fenwick(vec![0; n + 1])
    }

    fn add(&mut self, i: usize, v: u64) {
        let mut k = i + 1;
        while k < self.0.len() {
            self.0[k] += v;
            k += k & k.wrapping_neg();
        }
    }

    /// The sum over runs `0..i`.
    fn prefix(&self, i: usize) -> u64 {
        let (mut k, mut s) = (i, 0);
        while k > 0 {
            s += self.0[k];
            k -= k & k.wrapping_neg();
        }
        s
    }
}

// ------------------------------------------------------------------------------------------
// ID maps

/// One segment of an [`IdMap`]: source clocks `start..end` of one client, the target ID of its
/// first character, and the source clocks of the characters whose units differ between the
/// engines (astral ones), in order.
#[derive(Debug, Clone)]
struct Seg {
    end: u64,
    target: ElemId,
    odd: Vec<u64>,
}

/// A map from source element IDs to target ones, by segments of consecutive characters.
#[derive(Debug, Clone)]
struct IdMap {
    su: Units,
    tu: Units,
    segs: BTreeMap<(ClientId, u64), Seg>,
    /// A phantom layout's pieces, with their text ([`layout`]).
    pieces: Vec<Piece>,
}

/// A phantom layout's piece: source root IDs from `source` to `end` (source units), their text,
/// and the first phantom ID.
#[derive(Debug, Clone)]
struct Piece {
    source: ElemId,
    end: u64,
    text: String,
    target: ElemId,
}

/// A character whose units differ between the two engines (any astral one).
const ASTRAL: char = '\u{1F389}';

impl IdMap {
    fn new(su: Units, tu: Units) -> Self {
        IdMap {
            su,
            tu,
            segs: BTreeMap::new(),
            pieces: Vec::new(),
        }
    }

    /// The characters of `text` from source ID `src` on map to target IDs from `target` on.
    fn add(&mut self, src: ElemId, text: &str, target: ElemId) {
        let mut odd = Vec::new();
        let mut k = src.clock;
        for ch in text.chars() {
            if self.su.of_char(ch) != self.tu.of_char(ch) {
                odd.push(k);
            }
            k += self.su.of_char(ch);
        }
        if k > src.clock {
            self.segs.insert(
                (src.client, src.clock),
                Seg {
                    end: k,
                    target,
                    odd,
                },
            );
        }
    }

    /// Per character whose units differ, the target's units less the source's.
    fn delta(&self) -> i64 {
        self.tu.of_char(ASTRAL) as i64 - self.su.of_char(ASTRAL) as i64
    }

    /// The segment holding source ID `id` (a character's first unit): the segment's end, and
    /// `id`'s target ID.
    fn find(&self, id: ElemId) -> Option<(u64, ElemId)> {
        let ((c, s), seg) = self.segs.range(..=(id.client, id.clock)).next_back()?;
        if *c != id.client || id.clock >= seg.end {
            return None;
        }
        let odd = seg.odd.partition_point(|&x| x < id.clock) as i64;
        let t = seg.target.clock as i64 + (id.clock - s) as i64 + self.delta() * odd;
        Some((seg.end, ElemId::new(seg.target.client, t.max(0) as u64)))
    }

    /// The map the other way: target IDs to source IDs.
    fn inverse(&self) -> IdMap {
        let mut out = IdMap::new(self.tu, self.su);
        for (&(c, s), seg) in &self.segs {
            let src = ElemId::new(c, s);
            let len = (seg.end - s) as i64 + self.delta() * seg.odd.len() as i64;
            let odd = seg
                .odd
                .iter()
                .filter_map(|&k| self.find(ElemId::new(c, k)).map(|(_, t)| t.clock))
                .collect();
            out.segs.insert(
                (seg.target.client, seg.target.clock),
                Seg {
                    end: seg.target.clock + len.max(0) as u64,
                    target: src,
                    odd,
                },
            );
        }
        out
    }
}

/// A piece of a run as `maps` place it: bytes `lo..hi` of its text, its first source ID, and
/// its first target ID (`None`: no map places it).
#[derive(Debug, Clone, Copy)]
struct Sub {
    lo: usize,
    hi: usize,
    source: ElemId,
    target: Option<ElemId>,
    /// Which map placed it.
    by: usize,
}

/// The run of `text` from source ID `start` on, cut where `maps` (the first that places a
/// character wins) place it: each piece within one segment of one map, or placed by none.
fn split(maps: &[&IdMap], su: Units, start: ElemId, text: &str) -> Vec<Sub> {
    let mut out: Vec<Sub> = Vec::new();
    let mut clock = start.clock;
    let mut seg_end: Option<u64> = None;
    for (b, ch) in text.char_indices() {
        let e = b + ch.len_utf8();
        let id = ElemId::new(start.client, clock);
        match (out.last_mut(), seg_end) {
            (Some(l), Some(end)) if l.target.is_some() && clock < end => l.hi = e,
            _ => match maps
                .iter()
                .enumerate()
                .find_map(|(k, m)| m.find(id).map(|x| (k, x)))
            {
                Some((by, (end, t))) => {
                    seg_end = Some(end);
                    out.push(Sub {
                        lo: b,
                        hi: e,
                        source: id,
                        target: Some(t),
                        by,
                    });
                }
                None => {
                    seg_end = None;
                    match out.last_mut() {
                        Some(l) if l.target.is_none() => l.hi = e,
                        _ => out.push(Sub {
                            lo: b,
                            hi: e,
                            source: id,
                            target: None,
                            by: usize::MAX,
                        }),
                    }
                }
            },
        }
        clock += su.of_char(ch);
    }
    out
}

/// The phantoms: per source root client, its pieces merged where they meet or overlap (two
/// records naming the same roots), each laid out on the client's phantom client in target
/// units, one unit apart.
fn layout(
    pieces: BTreeMap<ClientId, Vec<(u64, String)>>,
    su: Units,
    tu: Tu,
    clients: &mut Clients<'_>,
    map: &mut ClientMap,
    counts: &mut Counts,
) -> Result<IdMap> {
    let mut out = IdMap::new(su, tu.u);
    for (rc, mut ps) in pieces {
        ps.sort_by_key(|p| p.0);
        let mut merged: Vec<(u64, u64, String)> = Vec::new();
        for (s, t) in ps {
            let e = s + su.of(&t);
            match merged.last_mut() {
                Some(m) if s <= m.1 => {
                    if e > m.1 {
                        // the part of `t` past the merged piece's end
                        let mut k = s;
                        let mut at = None;
                        for (b, ch) in t.char_indices() {
                            if k == m.1 {
                                at = Some(b);
                                break;
                            }
                            k += su.of_char(ch);
                        }
                        let at = at.ok_or(SessionError::Store(StoreError::Corrupt(
                            "revert record roots",
                        )))?;
                        m.2.push_str(&t[at..]);
                        m.1 = e;
                    }
                }
                _ => merged.push((s, e, t)),
            }
        }
        let client = clients.get(rc, true)?;
        map.roots.insert(rc, client);
        counts.root_clients += 1;
        let mut cursor = 0u64;
        for (s, e, text) in merged {
            let target = ElemId::new(client, cursor);
            out.add(ElemId::new(rc, s), &text, target);
            cursor += tu.of(&text) + 1;
            out.pieces.push(Piece {
                source: ElemId::new(rc, s),
                end: e,
                text,
                target,
            });
        }
    }
    Ok(out)
}

/// A piece of a run's text inside one change's clock span: its target offset and length (target
/// units) and the change.
struct SpanPiece {
    toff: u64,
    tlen: u64,
    seq: Seq,
}

/// The pieces of `text` (source clocks from `start` on) each change span of `spans` (clock
/// order, as [`BlameRows::spans_meeting`] gives them) covers, as target offsets and lengths.
fn span_pieces(
    su: Units,
    tu: Tu,
    start: u64,
    text: &str,
    spans: &[crate::store::SpanOf],
) -> Vec<SpanPiece> {
    let mut out: Vec<SpanPiece> = Vec::new();
    let (mut k, mut clock, mut toff) = (0usize, start, 0u64);
    let mut last_end: Option<u64> = None;
    for ch in text.chars() {
        while k < spans.len() && spans[k].1 <= clock {
            k += 1;
        }
        let n = tu.of(ch.encode_utf8(&mut [0; 4]));
        if let Some(&(_, _, seq)) = spans.get(k).filter(|s| s.0 <= clock) {
            match out.last_mut() {
                Some(l) if l.seq == seq && last_end == Some(toff) => l.tlen += n,
                _ => out.push(SpanPiece { toff, tlen: n, seq }),
            }
            last_end = Some(toff + n);
        }
        toff += n;
        clock += su.of_char(ch);
    }
    out
}

/// Spans keyed `(client, start)`, those that continue each other with the same change joined.
fn joined(spans: BTreeMap<(ClientId, u64), (u64, Seq)>) -> BTreeMap<(ClientId, u64), (u64, Seq)> {
    let mut out: BTreeMap<(ClientId, u64), (u64, Seq)> = BTreeMap::new();
    let mut last: Option<(ClientId, u64)> = None;
    for ((c, s), (e, seq)) in spans {
        if let Some(k) = last {
            let v = out.get_mut(&k).expect("the last key");
            if k.0 == c && v.0 == s && v.1 == seq {
                v.0 = e;
                continue;
            }
        }
        out.insert((c, s), (e, seq));
        last = Some((c, s));
    }
    out
}

/// `f(first root, text)` for every root run of `rec`'s hunks whose roots a revert reads (a
/// redacted hunk's aren't), each with the text it is aligned with. A run that doesn't fit its
/// text is damage.
fn for_each_root_run(rec: &RevertRecord, mut f: impl FnMut(ElemId, &str)) -> Result<()> {
    for root in &rec.roots {
        for h in root.hunks.iter().filter(|h| !h.redacted) {
            let Some(x) = &h.roots else { continue };
            for (runs, text) in [(&x.inserted, &h.insert), (&x.deleted, &h.deleted)] {
                let mut at = 0usize;
                for &(bytes, _, client, clock) in runs {
                    let e = at + bytes as usize;
                    let t = text
                        .get(at..e)
                        .ok_or(SessionError::Store(StoreError::Corrupt(
                            "revert record roots",
                        )))?;
                    f(ElemId::new(client, clock), t);
                    at = e;
                }
                if at != text.len() {
                    return Err(SessionError::Store(StoreError::Corrupt(
                        "revert record roots",
                    )));
                }
            }
        }
    }
    Ok(())
}

/// `rec` with its roots mapped through `maps` (module docs): a redacted hunk's cleared.
fn remap_record(
    rec: &RevertRecord,
    maps: &[&IdMap],
    su: Units,
    tu: Tu,
    counts: &mut Counts,
) -> Result<RevertRecord> {
    let phantom = maps.len() - 1;
    let mut map_runs = |runs: &RootRuns, text: &str| -> Result<RootRuns> {
        let mut out: RootRuns = Vec::new();
        let mut at = 0usize;
        for &(bytes, _, client, clock) in runs {
            let e = at + bytes as usize;
            let t = text
                .get(at..e)
                .ok_or(SessionError::Store(StoreError::Corrupt(
                    "revert record roots",
                )))?;
            for s in split(maps, su, ElemId::new(client, clock), t) {
                let to = s
                    .target
                    .ok_or_else(|| malformed("a record's root has no place"))?;
                if s.by == phantom {
                    counts.roots_phantom += 1;
                } else {
                    counts.roots_live += 1;
                }
                let piece = &t[s.lo..s.hi];
                let units = tu.of(piece);
                match out.last_mut() {
                    Some(l) if l.2 == to.client && l.3 + l.1 == to.clock => {
                        l.0 += piece.len() as u32;
                        l.1 += units;
                    }
                    _ => out.push((piece.len() as u32, units, to.client, to.clock)),
                }
            }
            at = e;
        }
        Ok(out)
    };
    let mut roots = Vec::with_capacity(rec.roots.len());
    for r in &rec.roots {
        let mut hunks = Vec::with_capacity(r.hunks.len());
        for h in &r.hunks {
            let roots = match &h.roots {
                None => None,
                Some(_) if h.redacted => {
                    counts.roots_cleared += 1;
                    None
                }
                Some(x) => Some(HunkRoots {
                    inserted: map_runs(&x.inserted, &h.insert)?,
                    deleted: map_runs(&x.deleted, &h.deleted)?,
                }),
            };
            hunks.push(RecordHunk { roots, ..h.clone() });
        }
        roots.push(RecordRoot {
            root: r.root.clone(),
            empty_after: r.empty_after,
            hunks,
        });
    }
    Ok(RevertRecord {
        roots,
        ..rec.clone()
    })
}

fn malformed(what: &str) -> SessionError {
    SessionError::Doc(DocError::Malformed(format!("switching the engine: {what}")))
}

/// Test builds: per live character of each text root, what blame resolves it to through `rows`
/// (the rule of [`super::blame`]): the author, the root's change and, for a restored character,
/// the restorer and the restoring change. `info` gives a change's summary (the store's).
#[cfg(test)]
pub(super) fn attribution(
    doc: &Doc,
    rows: &BlameRows,
    info: &dyn Fn(Seq) -> Option<crate::store::ChangeInfo>,
) -> Result<Vec<(&'static str, Vec<Attr>)>> {
    let src = Source::of(doc, rows)?;
    let u = src.su;
    let pid = |client: ClientId, seq: Option<Seq>| -> String {
        rows.owners
            .get(&client)
            .cloned()
            .or_else(|| seq.and_then(info).map(|i| i.author))
            .unwrap_or_else(|| crate::session::UNKNOWN_PID.to_owned())
    };
    let mut out = Vec::new();
    for r in &src.roots {
        let mut attrs = Vec::with_capacity(r.text.len());
        for (i, run) in r.runs.iter().enumerate() {
            let mut k = 0u64;
            for ch in r.text_of(i).chars() {
                let id = run.id.plus(k);
                let root = run.root.map(|x| x.plus(k)).unwrap_or(id);
                let root_seq = rows.change_at(root.client, root.clock);
                let restored = run.root.map(|_| {
                    let seq = rows.change_at(id.client, id.clock);
                    (pid(id.client, seq), seq)
                });
                attrs.push(Attr {
                    ch,
                    author: pid(root.client, root_seq),
                    change: root_seq,
                    restored,
                });
                k += u.of_char(ch);
            }
        }
        out.push((r.name, attrs));
    }
    Ok(out)
}

/// One live character's blame ([`attribution`]).
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Attr {
    pub ch: char,
    pub author: String,
    pub change: Option<Seq>,
    /// The restorer and the restoring change, for a restored character.
    pub restored: Option<(String, Option<Seq>)>,
}

/// One record root character as blame and revert see it: its change, and whether it is live.
#[cfg(test)]
pub(super) type RootSeen = (Option<Seq>, bool);

/// Test builds: the root mapping of `rows`' records as blame and revert see it, per root run
/// character: the root's change and whether the root is live (its own element, or a restoration
/// of it). Equal on the source and the target when the records' roots map as they should.
#[cfg(test)]
pub(super) fn record_roots(doc: &Doc, rows: &BlameRows) -> Result<Vec<(Seq, Vec<RootSeen>)>> {
    let src = Source::of(doc, rows)?;
    let u = src.su;
    let mut live: BTreeSet<ElemId> = BTreeSet::new();
    for r in &src.roots {
        for (i, run) in r.runs.iter().enumerate() {
            let mut k = 0u64;
            for ch in r.text_of(i).chars() {
                live.insert(run.root.unwrap_or(run.id).plus(k));
                k += u.of_char(ch);
            }
        }
    }
    let mut out = Vec::new();
    for (seq, rec) in &rows.records {
        let mut chars = Vec::new();
        for_each_root_run(rec, |start, text| {
            let mut k = 0u64;
            for ch in text.chars() {
                let id = start.plus(k);
                chars.push((rows.change_at(id.client, id.clock), live.contains(&id)));
                k += u.of_char(ch);
            }
        })?;
        out.push((*seq, chars));
    }
    Ok(out)
}

/// Test builds: `r`'s target with its last character dropped (a test's corrupted target),
/// its state made again from it.
#[cfg(test)]
pub(super) fn drop_last_char(r: &mut Reminted, client: ClientId) -> Result<()> {
    let root = r.doc.schema().roots[0].0;
    let text = r.doc.text(root)?;
    let last = text
        .char_indices()
        .last()
        .ok_or_else(|| malformed("an empty target"))?;
    r.doc.edit_made(
        client,
        &[Edit::Text {
            root: root.to_owned(),
            hunks: vec![Hunk {
                start: last.0,
                end: text.len(),
                insert: String::new(),
            }],
        }],
    )?;
    r.state = finish(&mut r.doc)?;
    Ok(())
}

/// Test builds: each character of text root `root`'s bytes `lo..hi`, its root (its own ID when
/// it isn't restored) and its units, through `rows`.
#[cfg(test)]
pub(super) fn roots_in(
    doc: &Doc,
    rows: &BlameRows,
    root: &str,
    lo: usize,
    hi: usize,
) -> Result<Vec<(ElemId, u64)>> {
    let src = Source::of(doc, rows)?;
    let u = src.su;
    let r = src
        .roots
        .iter()
        .find(|r| r.name == root)
        .ok_or_else(|| malformed("no such root"))?;
    let mut out = Vec::new();
    for (i, run) in r.runs.iter().enumerate() {
        let mut k = 0u64;
        for (b, ch) in r.text_of(i).char_indices() {
            let at = r.offs[i] + b;
            if (lo..hi).contains(&at) {
                out.push((run.root.unwrap_or(run.id).plus(k), u.of_char(ch)));
            }
            k += u.of_char(ch);
        }
    }
    Ok(out)
}

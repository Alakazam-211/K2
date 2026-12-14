//! **Switching a stored doc's engine** (the standard engine, Yrs, and the native engine, a
//! Beta): the session layer, driven by [`crate::session::SessionManager::switch_to_standard`],
//! `switch_to_native`, `revert_switch` and `confirm_switch`; the contract is in
//! `docs/SESSIONS.md`, "Switching a doc's engine". The kit doesn't check who asks: the host
//! checks the owner.
//!
//! **A switch** runs under the doc's session lock, held from its first check through its
//! verification, never under the pool's lock:
//!
//! 1. checks, nothing read or written: the engine differs (else a no-op, `already`); to the
//!    native engine, the Beta is on (`MPC-E196`), text roots only (`MPC-E162`), not a pack with
//!    a carrier (the `not_text` decline), the live text within the native engine's cap
//!    (`MPC-E909`); no switch pending (`MPC-E193`); the keys (`MPCE-E566`); and not busy
//!    (`MPC-E191`: another live instance holds the native doc);
//! 2. the flush: an outside save waiting is taken in (an ordinary change), the live text is
//!    written back so the file is synced at the head, and a barrier (`MPC-E191` when the file
//!    can't be written there);
//! 3. the re-mint (`remint.rs`) builds the doc on the other engine, blame kept, and the text and
//!    the file are checked on a decode of exactly the state to be written (`MPC-E192`, nothing
//!    written);
//! 4. the plan's rows, built once from the re-mint, are committed in one store transaction
//!    (the old engine's rows parked, the marker unverified), read back by key, byte for byte,
//!    and the doc is loaded through the ordinary load and checked: every root's text, the file,
//!    blame's porcelain, the log, the versions, the approvals and the next position. A
//!    difference restores the old copy byte for byte (`MPC-E192`, the doc on its old engine,
//!    its session open);
//! 5. the marker is marked verified, and the session closes (`engine_switched`): roster
//!    subscriptions get [`RosterEvent::Closed`] last, claims end as `left`, the host gets
//!    [`AuditEvent::SessionClosed`] and [`AuditEvent::EngineSwitched`], and later calls fail with
//!    [`SessionError::Closed`]. The next open loads the new engine.
//!
//! **A revert** puts the old copy back: byte for byte when nothing changed since the switch,
//! else with the edits since carried by the same re-mint (`remint::carry`). It keeps the
//! switch's guarantee: the carry is checked on a decode before anything is written, and after
//! its one transaction (which keeps the rows it replaced) the rows are read back and the doc is
//! loaded and checked against the doc as it was before the revert; a difference undoes the
//! revert (`MPC-E192`, the doc still switched, its old copy still parked).
//!
//! **An open** that finds a switch not yet verified (an abrupt stop between its commit and its check)
//! restores the old copy before it serves the doc, through the revert path, so edits made
//! since (by a release that doesn't know the switch) are carried, never lost.

use std::time::Instant;

use super::remint::{self, Built, ClientMap, Fresh, Reminted, Target};
use super::*;
use crate::session::DocEngine;
use crate::store::{
    DocId, DocKey, DocMeta, DocStore, EntryBody, LogEntry, Marker, RowKey, Seq, SwitchCheck,
    SwitchPlan, SwitchRow, VersionId, VersionReason, PENDING_SLOT, SYNCED_SLOT,
};

/// The reason a switch (or a revert) closes the doc's session with ([`SessionError::Closed`],
/// [`RosterEvent::Closed`], [`AuditEvent::SessionClosed`]).
pub const ENGINE_SWITCHED: &str = "engine_switched";

/// Who restores a doc whose switch wasn't verified, at its open: the kit itself.
pub const SWITCH_RESTORE_PID: &str = "kit:switch-restore";

/// How a switch runs ([`crate::session::SessionManager::switch_to_standard`]). Start from
/// [`SwitchOptions::new`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SwitchOptions {
    /// Refuse the switch (`MPC-E191`) while anyone is joined to the doc, instead of closing
    /// their session. Not offered to hosts yet.
    pub(crate) alone_only: bool,
}

impl SwitchOptions {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Returned by [`crate::session::SessionManager::switch_to_standard`] and `switch_to_native`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Switched {
    pub key: DocKey,
    pub from: DocEngine,
    pub to: DocEngine,
    /// The doc was on `to` already: nothing changed, and the rest is empty.
    pub already: bool,
    /// The version the switch cut at the head ("Before the engine switch"): it stays.
    pub version: VersionId,
    /// The connections that were in the doc's session (gone with it): tell their tabs.
    pub connections: Vec<(ConnId, String)>,
    /// The rows written for the new engine, and the old engine's rows parked (the old copy,
    /// kept until the switch is confirmed) with their bytes.
    pub rebuilt_rows: u64,
    pub parked_rows: u64,
    pub parked_bytes: u64,
    /// Runs of live text rebuilt, and fresh clients minted for them and for revert roots.
    pub runs: u64,
    pub clients_minted: u64,
    /// Revert roots mapped onto live text, onto stand-ins (text not live now), and cleared
    /// (hunks a purge redacted).
    pub roots_live: u64,
    pub roots_stand_in: u64,
    pub roots_cleared: u64,
    /// How long the doc's lock was held, in milliseconds (the host's own clock is not used:
    /// this is wall time).
    pub lock_ms: u64,
}

impl Switched {
    fn already(key: DocKey, engine: DocEngine) -> Self {
        Self {
            key,
            from: engine,
            to: engine,
            already: true,
            version: 0,
            connections: Vec::new(),
            rebuilt_rows: 0,
            parked_rows: 0,
            parked_bytes: 0,
            runs: 0,
            clients_minted: 0,
            roots_live: 0,
            roots_stand_in: 0,
            roots_cleared: 0,
            lock_ms: 0,
        }
    }
}

/// Returned by [`crate::session::SessionManager::confirm_switch`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Confirmed {
    pub key: DocKey,
    /// No switch was pending: nothing changed.
    pub already: bool,
    /// The old copy's rows dropped, and their bytes.
    pub dropped_rows: u64,
    pub dropped_bytes: u64,
}

/// Returned by [`crate::session::SessionManager::revert_switch`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Reverted {
    pub key: DocKey,
    /// The engine the doc was switched to, and the one it is back on.
    pub from: DocEngine,
    pub to: DocEngine,
    /// The changes made since the switch, carried onto the old copy (0: it was put back byte
    /// for byte).
    pub carried_changes: u64,
    /// The connections that were in the doc's session (gone with it).
    pub connections: Vec<(ConnId, String)>,
}

/// Returned by [`crate::session::SessionManager::engine_info`] (no load: the doc's meta and its
/// switch's marker).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EngineInfo {
    /// The doc's engine; `None` for the native engine on a build without it.
    pub engine: Option<DocEngine>,
    /// Its switch, while one is pending (until confirmed or reverted).
    pub pending: Option<PendingSwitch>,
}

/// A pending switch ([`EngineInfo::pending`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PendingSwitch {
    /// The engine of the old copy (`None`: the native engine on a build without it).
    pub from: Option<DocEngine>,
    /// When, by the host's clock, and by whom (the acting pid).
    pub at_ms: u64,
    pub by: String,
    /// The doc's head at the switch, and the changes made since.
    pub head_at_switch: Seq,
    pub changes_since: u64,
    /// The old copy's bytes.
    pub parked_bytes: u64,
    /// The switch's checks passed. An open restores a switch that isn't verified.
    pub verified: bool,
}

/// The engine a stamp names, as this build reads it (`None`: the native engine on a build
/// without it, or another engine).
pub(crate) fn engine_of(engine: &str, format: u32) -> Option<DocEngine> {
    if crate::engine::reads_stamp(engine, format) {
        return Some(DocEngine::Standard);
    }
    #[cfg(feature = "native")]
    if crate::engine::native_stamp(engine) {
        return Some(DocEngine::Native);
    }
    None
}

/// The engine a switch goes to (a build without the native engine refuses a switch to it
/// first, [`Session::switch_engine`]).
fn target_engine(to_native: bool) -> DocEngine {
    #[cfg(feature = "native")]
    if to_native {
        return DocEngine::Native;
    }
    let _ = to_native;
    DocEngine::Standard
}

/// The engine of a doc in memory.
fn engine_of_doc(doc: &Doc) -> DocEngine {
    #[cfg(feature = "native")]
    if doc.is_native() {
        return DocEngine::Native;
    }
    let _ = doc;
    DocEngine::Standard
}

/// What a switch compares before and after it: the doc as people read it.
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    texts: Vec<(&'static str, String)>,
    file: Vec<u8>,
    blame: Vec<(&'static str, String)>,
    log: Vec<String>,
    versions: Vec<(VersionId, String)>,
    approvals: Vec<String>,
    next: Seq,
}

impl Seen {
    /// The first check on which `self` (after) differs from `want` (before), with its root.
    fn differs(&self, want: &Seen) -> Option<(SwitchCheck, Option<String>)> {
        let per_root = |a: &[(&'static str, String)], b: &[(&'static str, String)]| {
            if a.len() != b.len() {
                return Some(None);
            }
            a.iter()
                .zip(b)
                .find(|(x, y)| x != y)
                .map(|(x, _)| Some(x.0.to_owned()))
        };
        if let Some(root) = per_root(&self.texts, &want.texts) {
            return Some((SwitchCheck::Text, root));
        }
        if self.file != want.file {
            return Some((SwitchCheck::File, None));
        }
        if let Some(root) = per_root(&self.blame, &want.blame) {
            return Some((SwitchCheck::Blame, root));
        }
        if self.log != want.log {
            return Some((SwitchCheck::Log, None));
        }
        if self.versions != want.versions {
            return Some((SwitchCheck::Versions, None));
        }
        if self.approvals != want.approvals {
            return Some((SwitchCheck::Approvals, None));
        }
        if self.next != want.next {
            return Some((SwitchCheck::Position, None));
        }
        None
    }

    /// Without version `vid` (the one a switch cuts: the doc after has it, the doc before not).
    fn without_version(mut self, vid: VersionId) -> Self {
        self.versions.retain(|(id, _)| *id != vid);
        self
    }
}

fn mismatch(check: SwitchCheck, root: Option<String>) -> SessionError {
    SessionError::EngineSwitchMismatch { check, root }
}

fn busy(why: &str) -> SessionError {
    SessionError::EngineSwitchBusy {
        why: why.to_owned(),
    }
}

/// The re-mint's decode check's difference as the switch's refusal.
fn decode_mismatch(m: remint::Mismatch) -> SessionError {
    let check = match m.check {
        remint::Check::Text => SwitchCheck::Text,
        remint::Check::File => SwitchCheck::File,
    };
    mismatch(check, m.root.map(str::to_owned))
}

/// The points between a switch's steps (a test build's hook stops a switch there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchPoint {
    /// After the flush, before the re-mint reads the doc (the build window).
    Build,
    /// After the commit, before the checks mark it verified.
    Committed,
}

/// A test fixture's change to a switch's target before it is checked ([`SWITCH_CORRUPT`]).
#[cfg(test)]
// some of its changes serve only the native build's rows
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Corrupt {
    /// The target's last character dropped (its state made again).
    DropLastChar,
    /// Two fresh clients' owners swapped: ids well formed, blame wrong.
    SwapOwners,
}

#[cfg(test)]
type Hook = Box<dyn FnMut(SwitchPoint) -> bool>;

#[cfg(test)]
thread_local! {
    /// Test builds only: called on this thread's switch at each [`SwitchPoint`]; `true` stops
    /// the switch there, as an abrupt stop would (nothing more written, the session left unusable).
    pub(crate) static SWITCH_HOOK: std::cell::RefCell<Option<Hook>> =
        const { std::cell::RefCell::new(None) };
    /// Test builds only: this thread's next switch's target is changed so before its checks.
    pub(crate) static SWITCH_CORRUPT: std::cell::Cell<Option<Corrupt>> =
        const { std::cell::Cell::new(None) };
    /// Test builds only: this thread's opens act as a kit from before the switch, which
    /// doesn't know its marker: no restore on open (a row's stand-in for the previous release;
    /// tools/n1/n1.sh `node-switch-standard` runs the release itself).
    pub(crate) static AS_OLDER_KIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread's test hook stops the switch at `at`.
#[cfg(test)]
fn hook(at: SwitchPoint) -> bool {
    SWITCH_HOOK.with(|h| h.borrow_mut().as_mut().is_some_and(|f| f(at)))
}

/// What a switch's checks asked for: the doc's keys (switching from or to the native engine),
/// and the store's salt they were asked under when the store had none (written with the
/// switch, in its own transaction).
#[cfg(feature = "native")]
#[derive(Default)]
struct Asked {
    keys: Option<crate::NativeKeys>,
    salt: Option<[u8; 16]>,
}

/// What a switch's checks asked for in a build without the native engine: nothing (no doc is
/// switched to or from it there).
#[cfg(not(feature = "native"))]
#[derive(Default)]
struct Asked {}

/// What a store's doc needs to be read and written outside a session's own state (a revert's
/// core, which an open also runs).
struct Ctx<'a> {
    host: &'a Arc<dyn Host>,
    config: &'a Arc<Config>,
    pack: &'a Arc<dyn Pack>,
    store: &'a Arc<DocStore>,
    id: DocId,
    // read only by the native build (a native doc's keys are asked by it)
    #[allow(dead_code)]
    key: &'a DocKey,
    keys: &'a KeysSource,
    codec: &'a [u8],
}

impl Session {
    /// Switch this doc to the native engine (`to_native`) or to the standard engine (module
    /// docs), by `by` (the acting pid). On success the session is closed; on any refusal the
    /// doc is as it was (at most an outside save taken in), and the session open.
    pub(crate) fn switch_engine(
        &self,
        to_native: bool,
        by: &str,
        opts: &SwitchOptions,
    ) -> Result<Switched> {
        let mut g = self.lock()?;
        let started = Instant::now();
        let now = self.now();
        // a build without the native engine has its Beta off, always
        #[cfg(not(feature = "native"))]
        if to_native {
            return Err(SessionError::EngineSwitchBetaOff);
        }
        let from = engine_of_doc(&g.doc);
        let to = target_engine(to_native);
        if from == to {
            return Ok(Switched::already(g.key.clone(), to));
        }
        #[allow(unused_mut)]
        let mut asked = self.switch_checks(&mut g, to_native, opts)?;
        let store = self.store(&g)?.clone();
        self.switch_take_in(&mut g, now)?;
        // the plant: the write-back before the build and its check, as it once was (a refusal
        // there then follows a write)
        let early = crate::beta_plant::planted("switch-check-after-write-back");
        if early {
            self.switch_write_back(&mut g, &store, now)?;
        }
        let mut g = self.switch_pause(g, SwitchPoint::Build)?;
        let st = &mut *g;
        let head = store.switch_head(self.doc_id)?;
        let before = self.seen(st)?;
        let rows = store.blame_rows(self.doc_id, st.doc.max_clock())?;
        let target = self.switch_target(&mut asked, to_native)?;
        // nor one a connection goes by: its client would take that writer's changes for its own
        let taken = |c: ClientId| rows.owners.contains_key(&c) || Self::id_taken(st, c);
        #[allow(unused_mut)]
        let mut r = remint::remint(&st.doc, &rows, target, Fresh::Mint(&taken))?;
        #[cfg(test)]
        corrupt(&mut r)?;
        if !crate::beta_plant::planted("switch-verify-skipped") {
            if let Some(m) = remint::decode_check(&r, &before.texts, &*self.pack, &st.codec)? {
                return Err(decode_mismatch(m));
            }
        }
        if !early {
            self.switch_write_back(st, &store, now)?;
        }
        // the plan: one buffer, built once from the re-mint, written as it is
        let stamp = native::stamp(to_native);
        let snap = self.snapshot(st)?;
        let version = Self::version_of(st, head, VersionReason::Named, None, snap, now);
        let mut plan = SwitchPlan::switch(by, now, head, version.authors, version.content);
        plan.set_client_map(r.clients.encode());
        #[cfg(feature = "native")]
        if let Some(salt) = asked.salt {
            plan.set_salt(salt);
        }
        let head_entry = head_entry(&store, self.doc_id, head, &rows)?;
        fill_plan(
            &mut plan,
            &store,
            self.doc_id,
            &r,
            store.meta(self.doc_id)?,
            (stamp.0, stamp.1),
            head,
            &head_entry,
        )?;
        // the plant: the transaction never runs, while the switch reports success
        if crate::beta_plant::planted("switch-skips-commit") {
            let connections = self.close_switched(st, now);
            return Ok(self.switched(st, from, to, 0, &r, connections, started, None));
        }
        let committed = store.switch_commit(self.doc_id, &plan)?;
        st.last_version_seq = head;
        let mut g = self.switch_pause(g, SwitchPoint::Committed)?;
        let st = &mut *g;
        // read back by key, byte for byte; then the doc through the ordinary load
        if store.switch_read_back(self.doc_id, &plan)?.is_err() {
            store.switch_restore_raw(self.doc_id)?;
            return Err(mismatch(SwitchCheck::Commit, None));
        }
        let after = Self::load_raw(
            self.host.clone(),
            self.config.clone(),
            self.pack.clone(),
            store.clone(),
            self.doc_id,
            &self.keys,
        )
        .and_then(|s| {
            let mut g = s.lock()?;
            s.seen(&mut g)
        });
        let after = match after {
            Ok(a) => a.without_version(committed.version),
            Err(e) => {
                store.switch_restore_raw(self.doc_id)?;
                return Err(e);
            }
        };
        if let Some((check, root)) = after.differs(&before) {
            store.switch_restore_raw(self.doc_id)?;
            return Err(mismatch(check, root));
        }
        store.switch_mark_verified(self.doc_id)?;
        let connections = self.close_switched(st, now);
        self.emit(AuditEvent::EngineSwitched {
            key: st.key.clone(),
            from,
            to,
            by: by.to_owned(),
            connections: connections.clone(),
        });
        Ok(self.switched(
            st,
            from,
            to,
            committed.version,
            &r,
            connections,
            started,
            Some(&committed),
        ))
    }

    /// A switch's result.
    #[allow(clippy::too_many_arguments)]
    fn switched(
        &self,
        st: &State,
        from: DocEngine,
        to: DocEngine,
        version: VersionId,
        r: &Reminted,
        connections: Vec<(ConnId, String)>,
        started: Instant,
        committed: Option<&crate::store::SwitchCommitted>,
    ) -> Switched {
        let c = &r.counts;
        Switched {
            key: st.key.clone(),
            from,
            to,
            already: false,
            version,
            connections,
            rebuilt_rows: committed.map_or(0, |c| c.written_rows),
            parked_rows: committed.map_or(0, |c| c.parked_rows),
            parked_bytes: committed.map_or(0, |c| c.parked_bytes),
            runs: c.runs,
            clients_minted: c.clients + c.root_clients,
            roots_live: c.roots_live,
            roots_stand_in: c.roots_phantom,
            roots_cleared: c.roots_cleared,
            lock_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }

    /// Step 1's checks (module docs): nothing read from the file, nothing written.
    fn switch_checks(
        &self,
        st: &mut State,
        to_native: bool,
        opts: &SwitchOptions,
    ) -> Result<Asked> {
        let gate = !crate::beta_plant::planted("switch-gate-ignored");
        if to_native && gate && !self.config.native_beta {
            return Err(SessionError::EngineSwitchBetaOff);
        }
        #[cfg(feature = "native")]
        if to_native && gate {
            crate::engine::native_roots(&self.schema)?;
        }
        if self.structured || self.pack.wants_carrier() {
            return Err(SessionError::Declined(Declined {
                code: "not_text",
                message: format!(
                    "a {} doc isn't plain text: only a text doc's engine is switched",
                    self.schema.name
                ),
            }));
        }
        let store = self.store(st)?.clone();
        if store.switch_marker(self.doc_id)?.is_some() {
            return Err(SessionError::EngineSwitchPending);
        }
        // every check that needs no keys first, the keys last: asking for them may make the
        // store's salt (a write), and a refused switch writes nothing
        // the plants: the cap checked after the keys, under them, as it once was; the busy
        // checks after the keys
        let cap_after_keys = crate::beta_plant::planted("switch-cap-after-keys");
        let busy_after_keys = crate::beta_plant::planted("switch-busy-after-keys");
        #[cfg(feature = "native")]
        if to_native && gate && !cap_after_keys {
            Self::check_switch_cap(st, text_cap::new_native_text_cap())?;
        }
        if !busy_after_keys {
            self.switch_busy(st, opts)?;
        }
        #[allow(unused_mut)]
        let mut asked = Asked::default();
        #[cfg(feature = "native")]
        if st.doc.is_native() || to_native {
            let (keys, salt, made) =
                self.keys
                    .keys_for_switch(&self.schema, &store, &st.key, self.doc_id)?;
            if to_native && gate && cap_after_keys {
                let again = self
                    .keys
                    .keys_under(&self.schema, &st.key, self.doc_id, salt)?;
                let (empty, _) = Doc::new_native_detached(self.schema, again)?;
                Self::check_switch_cap(st, text_cap::text_cap(&empty).unwrap_or(usize::MAX))?;
            }
            asked = Asked {
                keys: Some(keys),
                salt: made.then_some(salt),
            };
        }
        if busy_after_keys {
            self.switch_busy(st, opts)?;
        }
        let _ = (gate, cap_after_keys);
        Ok(asked)
    }

    /// `MPC-E191` while another live instance holds the native doc (its cut or purge may be
    /// running), or, with `alone_only`, while anyone is joined to it.
    fn switch_busy(&self, st: &State, opts: &SwitchOptions) -> Result<()> {
        #[cfg(feature = "native")]
        if st.doc.native_open_elsewhere()
            && !crate::beta_plant::planted("switch-open-check-skipped")
        {
            return Err(busy("another live instance holds it"));
        }
        if opts.alone_only && !st.members.is_empty() {
            return Err(busy("someone is joined to it"));
        }
        Ok(())
    }

    /// `MPC-E909` when the doc's live text (every text root's together) is over `cap`.
    #[cfg(feature = "native")]
    fn check_switch_cap(st: &State, cap: usize) -> Result<()> {
        let live: usize = st.texts.iter().map(|(_, t)| t.len()).sum();
        if live > cap {
            return Err(SessionError::NativeTextCap {
                limit: cap,
                would_be: live,
            });
        }
        Ok(())
    }

    /// Step 2, its first half (module docs): an outside save waiting is taken in, an ordinary
    /// change by `kit:external` (the one write a refused switch may leave: it isn't the
    /// switch's). `MPC-E191` when the doc's file is attached and can't be read.
    fn switch_take_in(&self, st: &mut State, now: u64) -> Result<()> {
        if st.disk.is_some() && self.disk_check(st, now, true).is_err() {
            return Err(busy("its file couldn't be written"));
        }
        Ok(())
    }

    /// Step 2, its second half (module docs), after the target is built and checked on its
    /// decode, so nothing is written before a refusal there: the live text written back so the
    /// file is synced at the head, and a barrier. `MPC-E191` when the doc's file is attached and
    /// can't be written, or isn't synced at the head after it (which only a write-back that
    /// wrote nothing can leave), or a write is still in flight. (A doc with no file attached
    /// keeps its sync point where it is: the switch rebuilds it there, [`fill_plan`].)
    fn switch_write_back(&self, st: &mut State, store: &Arc<DocStore>, now: u64) -> Result<()> {
        let attached = st.disk.is_some();
        if attached && self.write_back(st, now).is_err() {
            return Err(busy("its file couldn't be written"));
        }
        store.flush_barrier("switch")?;
        let (synced, pending) = store.sync_states(self.doc_id)?;
        let head = store.switch_head(self.doc_id)?;
        if pending.is_some() || (attached && synced.is_some_and(|s| s.seq != head)) {
            return Err(busy("its file isn't written at its head"));
        }
        Ok(())
    }

    /// The re-mint's target: the standard engine, or the native engine under the doc's keys
    /// the checks asked for (the same keys a load of the doc asks for: the doc's native id is
    /// kept).
    fn switch_target(&self, asked: &mut Asked, to_native: bool) -> Result<Target> {
        #[cfg(feature = "native")]
        if to_native {
            let keys = asked.keys.take().ok_or_else(|| {
                SessionError::from(DocError::Malformed(
                    "a switch to the native engine without the doc's keys".into(),
                ))
            })?;
            return Ok(Target::Native(keys));
        }
        let _ = (asked, to_native);
        Ok(Target::Standard)
    }

    /// Between steps: a test build's hook. The plant `switch-unlocked-build` lets the doc's
    /// lock go there, so another call can run in the window.
    fn switch_pause<'s>(
        &'s self,
        g: FairGuard<'s, State>,
        at: SwitchPoint,
    ) -> Result<FairGuard<'s, State>> {
        let _ = at;
        let unlocked = crate::beta_plant::planted("switch-unlocked-build");
        let g = if unlocked {
            drop(g);
            None
        } else {
            Some(g)
        };
        #[cfg(test)]
        if hook(at) {
            // an abrupt stop here: nothing more is written, and this session is done
            let mut g = match g {
                Some(g) => g,
                None => self.lock_any()?,
            };
            g.closed = Some(SessionError::Broken("test: the switch stopped".into()));
            g.store = None;
            return Err(SessionError::Broken("test: the switch stopped".into()));
        }
        match g {
            Some(g) => Ok(g),
            None => self.lock_any(),
        }
    }

    /// The doc as people read it ([`Seen`]): its texts, its file, blame (from a provenance map
    /// built afresh), its log, versions and approvals, and its next position.
    fn seen(&self, st: &mut State) -> Result<Seen> {
        let store = self.store(st)?.clone();
        let mut texts = Vec::new();
        for (r, k) in self.schema.roots {
            if *k == Kind::Text {
                texts.push((*r, self.text_of(st, r)?.1.to_owned()));
            }
        }
        let file = self.render(st)?;
        let prov = self.rebuild_prov(st)?;
        let mut blame = Vec::new();
        for (r, _) in &texts {
            blame.push((*r, self.blame_with(st, &prov, r, None)?.porcelain()));
        }
        let mut log = Vec::new();
        store.scan_changes(self.doc_id, |c| {
            log.push(format!("{c:?}"));
            true
        })?;
        let versions = store
            .version_infos(self.doc_id)?
            .into_iter()
            .map(|v| (v.id, format!("{v:?}")))
            .collect();
        let approvals = store
            .approvals(self.doc_id)?
            .into_iter()
            .map(|a| format!("{a:?}"))
            .collect();
        Ok(Seen {
            texts,
            file,
            blame,
            log,
            versions,
            approvals,
            next: st.next_seq(),
        })
    }

    /// Close this session after its doc's engine changed (as a demotion closes it): no
    /// write-back and no compaction (the rows are the new engine's now). Returns the
    /// connections that were in it. The plant `switch-keeps-session` leaves it open.
    fn close_switched(&self, st: &mut State, now: u64) -> Vec<(ConnId, String)> {
        let key = st.key.clone();
        let connections: Vec<(ConnId, String)> = st
            .members
            .iter()
            .map(|m| (m.conn, m.p.pid.clone()))
            .collect();
        if crate::beta_plant::planted("switch-keeps-session") {
            return connections;
        }
        // claims end first, so every roster subscription hears it before its last event
        self.end_all_claims(st, awareness::ClaimEnd::Left);
        self.roster_flush(st, now, true);
        st.roster.end_with(RosterEvent::Closed {
            reason: ENGINE_SWITCHED,
        });
        self.emit(AuditEvent::SessionClosed {
            key,
            connections: connections.clone(),
            reason: ENGINE_SWITCHED,
        });
        st.aware = Aware::default();
        st.closed = Some(SessionError::Closed {
            reason: ENGINE_SWITCHED,
        });
        st.store = None;
        st.subs.clear();
        st.watch.clear();
        st.roster.close();
        st.members.clear();
        connections
    }

    /// Revert this doc's pending switch (module docs), by `by`. On success the session is
    /// closed (the next open loads the old engine); on any refusal the doc is as it was
    /// (still switched, its old copy parked), and the session open.
    pub(crate) fn revert_engine_switch(&self, by: &str) -> Result<Reverted> {
        let mut g = self.lock()?;
        let now = self.now();
        let st = &mut *g;
        let store = self.store(st)?.clone();
        let m = store
            .switch_marker(self.doc_id)?
            .ok_or(SessionError::EngineSwitchNonePending)?;
        #[cfg(not(feature = "native"))]
        if crate::engine::native_stamp(&m.from.engine) {
            return Err(SessionError::EngineSwitchNeedsEngine {
                stored: m.from.engine.clone(),
                stored_format: m.from.format,
            });
        }
        #[cfg(feature = "native")]
        if st.doc.native_open_elsewhere()
            && !crate::beta_plant::planted("switch-open-check-skipped")
        {
            return Err(busy("another live instance holds it"));
        }
        // back to the native engine needs the doc's keys (the old copy's load, and the check
        // after): asked before the flush writes anything, so their refusal writes nothing, and
        // never making the store's salt (an old copy on the native engine was written under the
        // salt the store keeps: a native doc's create, or a switch's commit, wrote it, and
        // nothing deletes it). The plant `revert-keys-after-flush` asks only where the old copy
        // is read, after the flush.
        #[cfg(feature = "native")]
        if crate::engine::native_stamp(&m.from.engine)
            && !crate::beta_plant::planted("revert-keys-after-flush")
        {
            let (_, _, made) =
                self.keys
                    .keys_for_switch(&self.schema, &store, &st.key, self.doc_id)?;
            if made {
                return Err(DocError::Malformed(
                    "an old copy on the native engine in a store with no native id salt".into(),
                )
                .into());
            }
        }
        self.switch_take_in(st, now)?;
        let before = self.seen(st)?;
        let from = engine_of_doc(&st.doc);
        let drops = crate::beta_plant::planted("revert-drops-edits");
        // the write-back after the carry is built and checked, so a refusal there follows no
        // write; the plant `revert-check-after-write-back` writes back first, as it once did
        let early = crate::beta_plant::planted("revert-check-after-write-back");
        if early {
            self.switch_write_back(st, &store, now)?;
        }
        let (carry, carried) = revert_carry(&self.switch_ctx(st, &store), &st.doc, &m, drops)?;
        if !early {
            self.switch_write_back(st, &store, now)?;
        }
        revert_commit(
            &self.switch_ctx(st, &store),
            &st.doc,
            Some(&before),
            carry,
            by,
            now,
        )?;
        let to = engine_of(&m.from.engine, m.from.format).unwrap_or(DocEngine::Standard);
        let connections = self.close_switched(st, now);
        self.emit(AuditEvent::EngineSwitchReverted {
            key: st.key.clone(),
            by: by.to_owned(),
            carried_changes: carried,
        });
        Ok(Reverted {
            key: st.key.clone(),
            from,
            to,
            carried_changes: carried,
            connections,
        })
    }

    /// The context a revert's halves read the doc's store by.
    fn switch_ctx<'a>(&'a self, st: &'a State, store: &'a Arc<DocStore>) -> Ctx<'a> {
        Ctx {
            host: &self.host,
            config: &self.config,
            pack: &self.pack,
            store,
            id: self.doc_id,
            key: &st.key,
            keys: &self.keys,
            codec: &st.codec,
        }
    }

    /// Confirm this doc's pending switch under its lock (rows only: the old copy dropped).
    pub(crate) fn confirm_engine_switch(&self) -> Result<crate::store::SwitchConfirmed> {
        let g = self.lock()?;
        let store = self.store(&g)?.clone();
        Ok(store.switch_confirm(self.doc_id)?)
    }

    /// Whether a switch of this doc is pending (a demotion is refused then, `MPC-E193`).
    pub(super) fn switch_pending(&self, st: &State) -> Result<bool> {
        Ok(self.store(st)?.switch_marker(self.doc_id)?.is_some())
    }
}

/// Test builds: the fixture's change to the target ([`SWITCH_CORRUPT`]).
#[cfg(test)]
fn corrupt(r: &mut Reminted) -> Result<()> {
    match SWITCH_CORRUPT.with(std::cell::Cell::take) {
        None => Ok(()),
        Some(Corrupt::DropLastChar) => {
            // a target with no live text (a planted carry that dropped it) has none to drop
            let Some(client) = r.clients.live.values().next().copied() else {
                return Ok(());
            };
            remint::drop_last_char(r, client)
        }
        Some(Corrupt::SwapOwners) => {
            let mut fresh: Vec<(ClientId, String)> = r
                .clients
                .live
                .values()
                .filter_map(|c| r.rows.owners.get(c).map(|o| (*c, o.clone())))
                .collect();
            fresh.dedup_by(|a, b| a.1 == b.1);
            assert!(fresh.len() >= 2, "two fresh clients of two owners");
            let (a, b) = (fresh[0].clone(), fresh[1].clone());
            r.rows.owners.insert(a.0, b.1);
            r.rows.owners.insert(b.0, a.1);
            Ok(())
        }
    }
}

/// The head change's log fields, for the native engine's row at the head: its log row's, or,
/// when the log holds none there (a compaction at the head), its change summary's with the
/// doc's first client.
fn head_entry(
    store: &DocStore,
    id: DocId,
    head: Seq,
    rows: &crate::store::BlameRows,
) -> Result<LogEntry> {
    if let Some(e) = store.switch_head_entry(id, head)? {
        return Ok(e);
    }
    let client = rows.owners.keys().next().copied().ok_or_else(|| {
        SessionError::from(DocError::Malformed(
            "an engine switch of a doc with no client".into(),
        ))
    })?;
    let info = store.change(id, head)?;
    Ok(LogEntry {
        author: info
            .as_ref()
            .map_or_else(|| IMPORT_PID.to_owned(), |c| c.author.clone()),
        client,
        at_ms: info.as_ref().map_or(0, |c| c.at_ms),
        via: info
            .as_ref()
            .map_or_else(|| "import".to_owned(), |c| c.via.clone()),
        body: EntryBody::Yrs(Vec::new()),
        on_behalf_of: info.and_then(|c| c.on_behalf_of),
    })
}

/// Fill `plan` from the re-mint `r` (the switch's, or a revert's carry): `meta` (the doc's,
/// as committed) with `stamp`, the target's state at `head` (a snapshot; or the native
/// engine's records, generation 0, and its log row at the head with `head_entry`'s fields),
/// blame's rows, the fresh clients, and the rows carried as they are (the revert window's
/// carried bounds, the rendered file's slot) with the synced state rebuilt at the head.
#[allow(clippy::too_many_arguments)]
fn fill_plan(
    plan: &mut SwitchPlan,
    store: &DocStore,
    id: DocId,
    r: &Reminted,
    mut meta: DocMeta,
    stamp: (&str, u32),
    head: Seq,
    head_entry: &LogEntry,
) -> Result<()> {
    meta.engine = stamp.0.to_owned();
    meta.engine_format = stamp.1;
    plan.put_meta(&meta);
    let replica = match &r.state {
        Built::Standard { snapshot } => {
            plan.put_snapshot(head, snapshot);
            snapshot.clone()
        }
        #[cfg(feature = "native")]
        Built::Native {
            records,
            cut,
            writer,
            base,
            gens,
        } => {
            let mut g = crate::store::NativeGen {
                gen: 0,
                count: 0,
                bytes: 0,
                base: *base,
                cut_count: 0,
                cut_bytes: 0,
                writer: writer.clone(),
            };
            for (i, rec) in records.iter().enumerate() {
                plan.put_native_record(0, i as u64, rec);
                g.count += 1;
                g.bytes += rec.len() as u64;
                if i + 1 == *cut {
                    (g.cut_count, g.cut_bytes) = (g.count, g.bytes);
                }
            }
            plan.put_native_gen(gens, id, &g);
            plan.put_entry(
                head,
                &LogEntry {
                    body: EntryBody::Native(crate::store::NativeRef { at: *base }),
                    ..head_entry.clone()
                },
            );
            let texts: SharedTexts = r
                .doc
                .schema()
                .roots
                .iter()
                .filter(|(_, k)| *k == Kind::Text)
                .map(|(n, _)| Ok((*n, SharedText::new(r.doc.text(n)?))))
                .collect::<std::result::Result<_, DocError>>()?;
            text_replica::encode_texts(&texts)
        }
    };
    let _ = head_entry;
    let enc = r.rows.encode(id)?;
    for ((_, c, s), v) in enc.change_clocks {
        plan.put_row("change_clocks", RowKey::Clock(c, s), v)?;
    }
    for ((_, c, s), v) in enc.provenance {
        plan.put_row("provenance", RowKey::Clock(c, s), v)?;
    }
    for ((_, seq), v) in enc.reverts {
        plan.put_row("reverts", RowKey::Pair(seq), v)?;
    }
    for ((_, seq), v) in enc.revert_index {
        plan.put_row("revert_index", RowKey::Pair(seq), v)?;
    }
    plan.put_row("revert_stats", RowKey::One, enc.revert_stats)?;
    for ((_, c), owner) in enc.clients {
        plan.add_client(c, owner);
    }
    for (k, v) in store.switch_rows_of(id, "revert_carry")? {
        plan.put_row("revert_carry", k, v)?;
    }
    let (synced, _) = store.sync_states(id)?;
    for (k, v) in store.switch_rows_of(id, "sync")? {
        if k == PENDING_SLOT {
            return Err(busy("its file isn't written at its head"));
        }
        if k != SYNCED_SLOT {
            plan.put_row("sync", k, v)?;
        }
    }
    if let Some(s) = synced {
        // the sync point stays where it is (its hash, its position): at the head, the target's
        // state there; behind it (a doc with no file attached), the texts the file held then,
        // on the target engine (a replica is only ever diffed by its texts, or a save made on
        // it stored: never merged into the doc)
        let state = match s.seq == head {
            true => replica,
            false => synced_on(&r.doc, &s.state, r)?,
        };
        plan.put_synced(&crate::store::SyncState {
            hash: s.hash,
            seq: s.seq,
            state,
        });
    }
    Ok(())
}

/// A synced state behind the head (`state`, the old engine's: its texts, or its engine bytes)
/// as `target`'s engine stores it: the same texts, as texts on the native engine, as a doc of
/// its own on the standard engine (written by one of the re-mint's fresh writers).
fn synced_on(target: &Doc, state: &[u8], r: &Reminted) -> Result<Vec<u8>> {
    let schema = *target.schema();
    let texts: SharedTexts = if text_replica::is_text_replica(state) {
        text_replica::decode_texts(&schema, state)?
    } else {
        let d = Doc::load(schema, state)?;
        schema
            .roots
            .iter()
            .filter(|(_, k)| *k == Kind::Text)
            .map(|(n, _)| Ok((*n, SharedText::new(d.text(n)?))))
            .collect::<std::result::Result<_, DocError>>()?
    };
    if target.is_native() {
        return Ok(text_replica::encode_texts(&texts));
    }
    let mut d = Doc::new(schema)?;
    let edits: Vec<Edit> = texts
        .iter()
        .filter(|(_, t)| !t.is_empty())
        .map(|(n, t)| Edit::Text {
            root: (*n).to_owned(),
            hunks: vec![Hunk {
                start: 0,
                end: 0,
                insert: t.as_str().to_owned(),
            }],
        })
        .collect();
    if !edits.is_empty() {
        let writer = r
            .clients
            .live
            .values()
            .chain(r.rows.owners.keys())
            .next()
            .copied()
            .ok_or_else(|| {
                SessionError::from(DocError::Malformed(
                    "an engine switch with text and no fresh writer".into(),
                ))
            })?;
        d.edit_made(writer, &edits)?;
    }
    Ok(d.encode_state()?)
}

/// The old copy as a doc (from its parked rows): the standard engine's from its snapshot and
/// log; the native engine's by the engine's own record load, under the doc's keys.
fn decode_old(cx: &Ctx<'_>, schema: Schema, parked: &[SwitchRow]) -> Result<Doc> {
    let meta = crate::store::parked_meta(parked)?;
    if crate::engine::native_stamp(&meta.engine) {
        #[cfg(feature = "native")]
        {
            let keys = cx.keys.keys_for(&schema, cx.store, cx.key, cx.id)?;
            let (records, g) = crate::store::parked_native(parked, &keys.gens_key(), cx.id)?;
            let cut = usize::try_from(g.cut_count).unwrap_or(usize::MAX);
            return Ok(Doc::native_from_records(
                schema, keys, &records, &g.writer, g.base, cut,
            )?);
        }
        #[cfg(not(feature = "native"))]
        return Err(SessionError::EngineSwitchNeedsEngine {
            stored: meta.engine,
            stored_format: meta.engine_format,
        });
    }
    let _ = cx;
    Ok(Doc::from_store(
        schema,
        &crate::store::parked_loaded(parked)?,
    )?)
}

/// A revert's core (module docs), for an open's restore: [`revert_carry`] then
/// [`revert_commit`], with nothing written between. Returns how many changes were carried.
fn revert_in(
    cx: &Ctx<'_>,
    current: &Doc,
    want: Option<&Seen>,
    m: &Marker,
    by: &str,
    now: u64,
    drop_edits: bool,
) -> Result<u64> {
    let (carry, carried) = revert_carry(cx, current, m, drop_edits)?;
    revert_commit(cx, current, want, carry, by, now)?;
    Ok(carried)
}

/// A revert's first half, with nothing written: the changes made since the switch's head (none,
/// or `drop_edits`, a plant: the old copy goes back byte for byte, `None`) carried onto the old
/// copy by the switch's own rebuild, and checked on a decode of exactly that state against
/// `current`'s texts (`MPC-E192` on a difference). Returns the carry and how many changes it
/// carries.
fn revert_carry(
    cx: &Ctx<'_>,
    current: &Doc,
    m: &Marker,
    drop_edits: bool,
) -> Result<(Option<Reminted>, u64)> {
    let head = cx.store.switch_head(cx.id)?;
    if head <= m.head || drop_edits {
        return Ok((None, 0));
    }
    let mut carried = 0u64;
    cx.store.scan_changes(cx.id, |c| {
        if c.seq > m.head {
            carried += 1;
        }
        c.seq > m.head
    })?;
    let parked = cx.store.parked_rows(cx.id)?;
    let schema = *current.schema();
    let old = decode_old(cx, schema, &parked)?;
    let old_rows = cx.store.old_copy_rows(cx.id, old.max_clock(), &parked)?;
    let cur_rows = cx.store.blame_rows(cx.id, current.max_clock())?;
    let switched = ClientMap::decode(&m.map)?;
    let marks = cx.store.life_marks(cx.id)?;
    let named = |c: ClientId| marks.iter().any(|m| m.2 == c);
    let taken = |c: ClientId| cur_rows.owners.contains_key(&c) || named(c);
    #[allow(unused_mut)]
    let mut r = remint::carry(
        old, &old_rows, &switched, current, &cur_rows, m.head, &taken,
    )?;
    #[cfg(test)]
    corrupt(&mut r)?;
    let texts: Vec<(&'static str, String)> = schema
        .roots
        .iter()
        .filter(|(_, k)| *k == Kind::Text)
        .map(|(n, _)| Ok((*n, current.text(n)?)))
        .collect::<std::result::Result<_, DocError>>()?;
    if let Some(x) = remint::decode_check(&r, &texts, &**cx.pack, cx.codec)? {
        return Err(decode_mismatch(x));
    }
    Ok((Some(r), carried))
}

/// A revert's second half: the old copy put back over `current` (the doc as it is now,
/// switched), with `carry` ([`revert_carry`]'s) written over it when there is one, in one
/// transaction that keeps what it replaces; then read back and, with `want` (the doc as people
/// read it before the revert), checked through the ordinary load. A difference undoes the
/// revert (`MPC-E192`).
fn revert_commit(
    cx: &Ctx<'_>,
    current: &Doc,
    want: Option<&Seen>,
    carry: Option<Reminted>,
    by: &str,
    now: u64,
) -> Result<()> {
    let parked = cx.store.parked_rows(cx.id)?;
    let plan = match carry {
        Some(r) => {
            let head = cx.store.switch_head(cx.id)?;
            let old_meta = crate::store::parked_meta(&parked)?;
            let cur_rows = cx.store.blame_rows(cx.id, current.max_clock())?;
            let mut plan = SwitchPlan::carry(by, now);
            let head_entry = head_entry(cx.store, cx.id, head, &cur_rows)?;
            fill_plan(
                &mut plan,
                cx.store,
                cx.id,
                &r,
                cx.store.meta(cx.id)?,
                (&old_meta.engine, old_meta.engine_format),
                head,
                &head_entry,
            )?;
            Some(plan)
        }
        None => None,
    };
    cx.store.switch_revert_kept(cx.id, plan.as_ref())?;
    let wanted = match plan {
        Some(p) => p,
        None => SwitchPlan::carry_from(by, now, &parked)?,
    };
    if cx.store.switch_read_back(cx.id, &wanted)?.is_err() {
        cx.store.switch_revert_undo(cx.id)?;
        return Err(mismatch(SwitchCheck::Commit, None));
    }
    if let Some(want) = want {
        let after = Session::load_raw(
            cx.host.clone(),
            cx.config.clone(),
            cx.pack.clone(),
            cx.store.clone(),
            cx.id,
            cx.keys,
        )
        .and_then(|s| {
            let mut g = s.lock()?;
            s.seen(&mut g)
        });
        let differs = match after {
            Ok(a) => a.differs(want),
            Err(e) => {
                cx.store.switch_revert_undo(cx.id)?;
                return Err(e);
            }
        };
        if let Some((check, root)) = differs {
            cx.store.switch_revert_undo(cx.id)?;
            return Err(mismatch(check, root));
        }
    }
    cx.store.switch_revert_settle(cx.id)?;
    Ok(())
}

/// An open's restore (module docs), before the doc is served: a revert that waited for its
/// check is undone; then a switch not verified is reverted through the revert path (the edits
/// made since its head carried). Nothing to do for a doc with no pending switch, or a verified
/// one. The plant `switch-unverified-served` skips it; `switch-unverified-restore-drops-edits`
/// puts the old copy back without the edits since.
pub(super) fn restore_on_open(
    host: &Arc<dyn Host>,
    config: &Arc<Config>,
    pack: &Arc<dyn Pack>,
    store: &Arc<DocStore>,
    id: DocId,
    keys: &KeysSource,
) -> Result<()> {
    #[cfg(test)]
    if AS_OLDER_KIT.with(std::cell::Cell::get) {
        return Ok(());
    }
    let Some(mut m) = store.switch_marker(id)? else {
        return Ok(());
    };
    if m.reverting.is_some() {
        store.switch_revert_undo(id)?;
        m = store
            .switch_marker(id)?
            .ok_or(SessionError::EngineSwitchNonePending)?;
    }
    if m.verified || crate::beta_plant::planted("switch-unverified-served") {
        return Ok(());
    }
    // nothing changed since the switch: the old copy goes back byte for byte, and the doc as
    // the switch left it (which may not load: it was never verified) isn't read
    let drops = crate::beta_plant::planted("switch-unverified-restore-drops-edits");
    if store.switch_head(id)? == m.head {
        let key = store.meta(id)?.key;
        let parked = store.parked_rows(id)?;
        store.switch_revert_kept(id, None)?;
        let wanted = SwitchPlan::carry_from(SWITCH_RESTORE_PID, host.now_ms(), &parked)?;
        if store.switch_read_back(id, &wanted)?.is_err() {
            store.switch_revert_undo(id)?;
            return Err(mismatch(SwitchCheck::Commit, None));
        }
        store.switch_revert_settle(id)?;
        host.on_event(&AuditEvent::EngineSwitchReverted {
            key,
            by: SWITCH_RESTORE_PID.to_owned(),
            carried_changes: 0,
        });
        return Ok(());
    }
    let current = Session::load_raw(
        host.clone(),
        config.clone(),
        pack.clone(),
        store.clone(),
        id,
        keys,
    )?;
    let mut g = current.lock()?;
    let st = &mut *g;
    let want = Some(current.seen(st)?);
    let cx = Ctx {
        host,
        config,
        pack,
        store,
        id,
        key: &st.key,
        keys,
        codec: &st.codec,
    };
    let carried = revert_in(
        &cx,
        &st.doc,
        want.as_ref(),
        &m,
        SWITCH_RESTORE_PID,
        host.now_ms(),
        drops,
    )?;
    host.on_event(&AuditEvent::EngineSwitchReverted {
        key: st.key.clone(),
        by: SWITCH_RESTORE_PID.to_owned(),
        carried_changes: carried,
    });
    Ok(())
}

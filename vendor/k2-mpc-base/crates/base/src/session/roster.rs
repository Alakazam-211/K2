//! The roster pushed to subscribers ([`super::Session::subscribe_roster`]): a full
//! [`RosterEvent::Snapshot`] first, then deltas, coalesced at
//! [`super::Config::roster_interval_ms`].
//!
//! Nothing here is a second copy of presence. Joins, leaves, claim starts and ends and
//! heads-up notes are recorded as they happen (they are never coalesced away); role, rights,
//! away and the caret are read from the session's own presence at each flush and compared
//! with what subscribers were last told (so a caret moved ten times in an interval is one
//! event, its last place).
//!
//! A subscriber's queue holds [`super::Config::roster_queue`] events. One that falls that
//! far behind loses the deltas it can't take and gets a fresh `Snapshot` as soon as it has
//! room again: its memory is bounded, and it is never left with a stale roster.

use std::collections::HashMap;
use std::fmt;
use std::sync::mpsc::{SyncSender, TrySendError};

use super::awareness::{ClaimEnd, ClaimId, NoteKind, Overwrite};
use super::handles::Handles;
use super::host::{LeaveReason, Rights};
use super::participant::{
    CellCursor, ConnId, CursorAt, ElemFocus, ElemRange, ElemSelection, Participant, Point, Rect,
    Role, RosterEntry,
};
use super::position::LineRange;
use crate::doc::ClientId;
use crate::elem::Key;
use crate::store::Seq;

/// Who an event is about: the host's participant id, or, for a viewer whose participant
/// kind is [`super::ParticipantKind::App`], an opaque per-doc handle (`p1`, `p2`...) that
/// never reveals the pid. The enum is `#[non_exhaustive]`: match with a wildcard arm, and
/// use [`fmt::Display`] to show it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Who {
    /// The host-stamped participant id ([`Participant::pid`]).
    Pid(String),
    /// An App viewer's handle for a participant (`p1`, `p2`...): per doc and per viewer,
    /// stable across the viewer's reconnects while the doc is loaded.
    Handle(String),
}

impl Who {
    /// The participant id, when this `Who` carries one.
    pub fn pid(&self) -> Option<&str> {
        match self {
            Who::Pid(p) => Some(p),
            Who::Handle(_) => None,
        }
    }

    /// The handle, when this `Who` is one (an App viewer's).
    pub fn handle(&self) -> Option<&str> {
        match self {
            Who::Handle(h) => Some(h),
            Who::Pid(_) => None,
        }
    }

    pub(crate) fn of(pid: &str) -> Self {
        Who::Pid(pid.to_owned())
    }
}

impl fmt::Display for Who {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Who::Pid(p) | Who::Handle(p) => f.write_str(p),
        }
    }
}

/// Who holds a claim, as its events carry it: the claimant's
/// name, kind and colour when they took it, so a view never joins a claim event against the
/// roster (the claimant may have left by the time it ends). Their id is the event's `who`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClaimActor {
    pub name: String,
    pub kind: super::ParticipantKind,
    /// As the host stamped it on the participant ([`Participant::colour`]).
    pub colour: String,
}

/// One participant in a [`RosterEvent::Snapshot`]: the [`super::Session::roster`] row, with
/// its rights.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RosterMember {
    pub who: Who,
    pub entry: RosterEntry,
    pub rights: Rights,
}

/// One change to a doc's roster, as [`super::Session::subscribe_roster`] delivers it.
///
/// The first event on every subscription is a [`RosterEvent::Snapshot`]; after it, deltas
/// in the order they happened (within a flush: the recorded events first, then the role,
/// rights, away and caret changes in roster order). A later `Snapshot` replaces everything
/// before it: it comes when the receiver fell [`super::Config::roster_queue`] events
/// behind. Every subscriber of a doc sees the same events in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum RosterEvent {
    /// The whole roster now, as [`super::Session::roster`] orders it, at doc `version`, and
    /// how many participants are watching past [`super::Config::participants_max`] (read-only,
    /// shown only as this count). Every member's caret ([`RosterEntry::cursor`]) is in bytes
    /// of the root's text at `version`: the rows and the version are read together.
    Snapshot {
        version: Seq,
        members: Vec<RosterMember>,
        watching: usize,
        /// This subscriber's own waiting [`Overwrite`] notes (a client dedupes on `(change,
        /// row)`): a push doesn't consume them, so a reconnect or a resync finds them here.
        overwritten: Vec<Overwrite>,
    },
    /// A participant's first connection joined. They start as a viewer, not away, with no
    /// caret; any of those that differ follow as their own events in the same flush.
    Joined {
        who: Who,
        participant: Participant,
        rights: Rights,
    },
    /// A participant's last connection left.
    Left { who: Who, reason: LeaveReason },
    /// Their rights changed (the host's re-check, or any call that re-asked).
    Rights { who: Who, rights: Rights },
    /// Editor or viewer ([`super::Config::editor_window_ms`]).
    Role { who: Who, role: Role },
    /// Away (every connection hidden for [`super::Config::away_after_ms`]) or back.
    Away { who: Who, away: bool },
    /// Their caret: anchor and head, in bytes and `line:col`, or gone. Coalesced: one per
    /// connection per flush, the last place (carried through other people's edits too).
    ///
    /// **Per connection (v0.10.1).** On a text doc `client` names the connection whose caret
    /// this is ([`super::Device::client`]); a client keeps one caret per `(who, client)` and
    /// hides only its own connection's. The stream stays right for a consumer that ignores
    /// `client` and keeps one caret a participant (the last event's): within a flush, a
    /// participant's events end with one whose caret is [`RosterEntry::cursor`] (their most
    /// active connection's), so after every flush that consumer holds exactly what it held
    /// before v0.10.1. When the last per-connection event isn't that caret (a connection
    /// left, or dropped its caret, while another still has one), one more event follows with
    /// `client: None` and the participant's caret: it is about the participant, not a
    /// connection. A participant with one connection gets exactly the events they got
    /// before, each with its `client`.
    Cursor {
        who: Who,
        cursor: Option<CursorAt>,
        /// The doc's version the caret is in: its byte offsets (and `line:col`) are positions
        /// in the root's text at this version, read together with the caret at delivery.
        /// A client whose text is at another version maps them through the changes between
        /// (e.g. [`super::Session::events_since`]).
        version: Seq,
        /// The connection whose caret this is, not its writer ([`super::Joined::wire_id`]), or
        /// `None` for the participant's own caret
        /// ([`RosterEntry::cursor`]; see above). v0.10.1.
        client: Option<ClientId>,
    },
    /// On a grid: their cell caret or selection ([`RosterEntry::cell`]), by key, or gone.
    /// Coalesced: one per participant per flush (grid carets are per participant), the last
    /// place (its live position, column name and lines follow moves, sorts and others'
    /// edits too).
    CellCursor {
        who: Who,
        cell: Option<CellCursor>,
        /// The doc's version its position (`at`, `lines`) was read at.
        version: Seq,
    },
    /// Their element selection ([`RosterEntry::selection`]), or gone. Coalesced: one per
    /// connection per flush, the last value. Outside the doc's numbering, so it carries no
    /// version. `client` is as on [`RosterEvent::Cursor`]: the connection, or `None` for the
    /// participant's own value when the last connection's isn't it (and on a grid, which has no
    /// [`RosterEntry::devices`]).
    Selection {
        who: Who,
        selection: Option<ElemSelection>,
        client: Option<ClientId>,
    },
    /// Their pointer ([`RosterEntry::pointer`]), or gone. As [`RosterEvent::Selection`].
    Pointer {
        who: Who,
        pointer: Option<Point>,
        client: Option<ClientId>,
    },
    /// Their viewport ([`RosterEntry::viewport`]), or gone. As [`RosterEvent::Selection`].
    Viewport {
        who: Who,
        viewport: Option<Rect>,
        client: Option<ClientId>,
    },
    /// Their focus, the container in view ([`RosterEntry::focus`]), or gone. As
    /// [`RosterEvent::Selection`] (wire 3).
    Focus {
        who: Who,
        focus: Option<ElemFocus>,
        client: Option<ClientId>,
    },
    /// Their text range inside one element's field ([`RosterEntry::range`]), or gone (cleared,
    /// or dropped because the field changed). As [`RosterEvent::Selection`] (wire 3).
    Range {
        who: Who,
        range: Option<ElemRange>,
        client: Option<ClientId>,
    },
    /// Their cell caret and ranges on a grid ([`RosterEntry::cells`]), or gone (cleared,
    /// dropped by a focus on another container, or every range and the caret dropped because a
    /// corner's row or column went or its form broke). As [`RosterEvent::Selection`]; in a flush
    /// it comes after the selection and before the range.
    Cells {
        who: Who,
        cells: Option<crate::grid::Cells>,
        client: Option<ClientId>,
    },
    /// The view they are looking at, by address ([`RosterEntry::view_address`]), or gone. As
    /// [`RosterEvent::Selection`]; in a flush it comes after the viewport.
    ViewAddress {
        who: Who,
        address: Option<String>,
        client: Option<ClientId>,
    },
    /// Their place in time, a playhead ([`RosterEntry::time`]), or gone. As
    /// [`RosterEvent::Selection`]; in a flush it comes after the view address.
    TimePosition {
        who: Who,
        time: Option<super::participant::TimePosition>,
        client: Option<ClientId>,
    },
    /// A claim was taken (explicitly or by a read's `--for-edit`). Never coalesced.
    ClaimStarted {
        who: Who,
        claim: ClaimId,
        lines: LineRange,
        note: Option<String>,
        hold: bool,
        for_edit: bool,
        expires_ms: u64,
        /// The doc's version when it was taken.
        version: Seq,
        /// Who holds it (wire 3).
        actor: ClaimActor,
        /// When it was taken, on the host's clock (wire 3).
        started_ms: u64,
        /// The claim's span when it was taken, in UTF-8 bytes of its root's text at
        /// `version`, half-open: the doc text as hunks count it (`\n` line breaks, no BOM; a
        /// CRLF file's `\r` is not in it). Taken with `version`, at the take; it doesn't move
        /// with later changes. `None` for a grid's line claim (its lines are the rendered
        /// file's, not a text root's).
        bytes: Option<std::ops::Range<usize>>,
    },
    /// A claim on elements of a list root was taken ([`super::Session::claim_elems`]). Its own
    /// kind, because it has no lines. Never coalesced. It ends with [`RosterEvent::ClaimEnded`].
    ClaimStartedElems {
        who: Who,
        claim: ClaimId,
        root: String,
        /// In key order.
        keys: Vec<Key>,
        /// The same elements by address ([`super::Pack::address_of`]), in the same order: what
        /// the wire carries as the event's `keys`.
        addresses: Vec<String>,
        note: Option<String>,
        hold: bool,
        expires_ms: u64,
        /// The doc's version when it was taken.
        version: Seq,
        /// Who holds it (wire 3).
        actor: ClaimActor,
        /// When it was taken, on the host's clock (wire 3).
        started_ms: u64,
    },
    /// A claim on one range of a grid's cells was taken ([`super::Session::claim_cells`]). Its
    /// own kind, as an element claim's. Never coalesced. It ends with [`RosterEvent::ClaimEnded`],
    /// whose `lines` are then the range's first and last row numbers on its container.
    ClaimStartedCells {
        who: Who,
        claim: ClaimId,
        /// The container's key; `address` is what the wire carries as the event's `container`.
        container: Key,
        address: String,
        /// One range, its corners' addresses filled.
        range: crate::grid::CellRange,
        note: Option<String>,
        hold: bool,
        expires_ms: u64,
        /// The doc's version when it was taken.
        version: Seq,
        /// Who holds it.
        actor: ClaimActor,
        /// When it was taken, on the host's clock.
        started_ms: u64,
    },
    /// A claim ended, and how. Never coalesced.
    ClaimEnded {
        who: Who,
        claim: ClaimId,
        how: ClaimEnd,
        /// Its lines when it ended.
        lines: LineRange,
        /// The doc's version when it ended.
        version: Seq,
        /// Who held it (wire 3).
        actor: ClaimActor,
        /// When it ended, on the host's clock (wire 3).
        at_ms: u64,
        /// The change that ended it ([`ClaimEnd::Edited`], [`ClaimEnd::Deleted`],
        /// [`ClaimEnd::GoneOutsideSave`]), else `None` (wire 3).
        at_rev: Option<Seq>,
        /// A claim on elements (or a blob doc's nodes): its elements by address
        /// ([`super::Pack::address_of`]), as they were when it was taken, in key order, so a
        /// view can name what the claim was on after the elements went. Empty for a claim on
        /// lines or cells. On the wire as `keys`, only when there are some.
        addresses: Vec<String>,
    },
    /// A heads-up note was delivered to `to` (on a read or an edit): `from` is viewing,
    /// edited, claimed, or has a caret or selection on lines `to` touched.
    Note {
        to: Who,
        from: Who,
        kind: NoteKind,
        lines: LineRange,
        claim: Option<ClaimId>,
    },
    /// A change overrode `to`'s live work ([`Overwrite`]): on a grid, its live value (contract
    /// §2.9.1); on a text doc, an outside save may have removed its text. Sent only to `to`'s
    /// own subscriptions, never coalesced. The note waits too, until `take_notes` or a verb
    /// delivers it, so a slow receiver that gets a fresh `Snapshot` still finds it there.
    Overwritten { to: Who, overwrite: Overwrite },
    /// The host closed this doc's live session (`reason`, its code): the last event of every
    /// subscription, which then ends. Later calls fail with
    /// [`super::SessionError::Closed`].
    Closed { reason: &'static str },
    /// The number of participants watching past [`super::Config::participants_max`] changed
    /// (they carry no presence detail; this count is all the roster shows of them).
    Watching { count: usize },
}

/// What subscribers were last told about one participant.
#[derive(Clone)]
struct Told {
    who: Who,
    rights: Rights,
    role: Role,
    away: bool,
    /// The caret the participant's last `Cursor` event gave (what a consumer that keeps one
    /// caret a participant holds).
    cursor: Option<CursorAt>,
    cell: Option<CellCursor>,
    /// Each connection's caret as last told (a text doc's [`RosterEntry::devices`]).
    devices: Vec<(ClientId, Option<CursorAt>)>,
    selection: ToldKind<ElemSelection>,
    pointer: ToldKind<Point>,
    viewport: ToldKind<Rect>,
    focus: ToldKind<ElemFocus>,
    range: ToldKind<ElemRange>,
    cells: ToldKind<crate::grid::Cells>,
    view_address: ToldKind<String>,
    time: ToldKind<super::participant::TimePosition>,
}

/// One presence kind as subscribers were last told it: the participant's value (what a consumer
/// that keeps one a participant holds), and each connection's.
#[derive(Clone)]
struct ToldKind<T> {
    top: Option<T>,
    conns: Vec<(ClientId, Option<T>)>,
}

impl<T> Default for ToldKind<T> {
    fn default() -> Self {
        Self {
            top: None,
            conns: Vec::new(),
        }
    }
}

struct Sub {
    conn: ConnId,
    /// Whose it is: an `Overwritten` event goes only to its author's subscriptions.
    pid: String,
    /// An App viewer's pid: its events go through its handle lens.
    app: Option<String>,
    tx: SyncSender<RosterEvent>,
    /// Owes a fresh snapshot (it fell behind).
    resync: bool,
}

/// A session's roster subscribers and what they were last told. Session state.
#[derive(Default)]
pub(crate) struct RosterHub {
    subs: Vec<Sub>,
    /// Recorded events since the last flush (kept only while someone subscribes).
    pending: Vec<RosterEvent>,
    /// More than a queue's worth was recorded before a flush: every subscriber resyncs.
    overflow: bool,
    told: Vec<Told>,
    told_watching: usize,
    last_flush_ms: u64,
}

/// One participant as the flush reads it from presence.
pub(crate) struct Row {
    pub entry: RosterEntry,
    pub rights: Rights,
}

impl RosterHub {
    pub fn is_empty(&self) -> bool {
        self.subs.is_empty()
    }

    /// Record an event that must not be coalesced away (bounded by `cap`).
    pub fn record(&mut self, ev: RosterEvent, cap: usize) {
        if self.subs.is_empty() || self.overflow {
            return;
        }
        if self.pending.len() >= cap.max(1) {
            self.pending.clear();
            self.overflow = true;
            return;
        }
        self.pending.push(ev);
    }

    /// A new subscriber: its snapshot first. The caller has just flushed (forced), so the
    /// subscriber starts exactly where the others are.
    #[allow(clippy::too_many_arguments)]
    pub fn subscribe(
        &mut self,
        conn: ConnId,
        pid: String,
        overwritten: Vec<Overwrite>,
        app: Option<String>,
        tx: SyncSender<RosterEvent>,
        now: u64,
        version: Seq,
        rows: Vec<Row>,
        watching: usize,
        handles: &mut Handles,
    ) {
        let mut snap = snapshot(version, &rows, watching);
        if let RosterEvent::Snapshot { overwritten: o, .. } = &mut snap {
            *o = overwritten;
        }
        if let Some(v) = &app {
            snap = handles.lens(v).roster_event(snap);
        }
        if self.subs.is_empty() {
            self.told = rows.iter().map(told).collect();
            self.told_watching = watching;
            self.pending.clear();
            self.overflow = false;
        }
        let resync = tx.try_send(snap).is_err();
        self.subs.push(Sub {
            conn,
            pid,
            app,
            tx,
            resync,
        });
        // the snapshot is a delivery: the next is due an interval from now
        self.last_flush_ms = now;
    }

    /// Close the subscriptions a connection opened (it left).
    pub fn drop_conn(&mut self, conn: ConnId) {
        self.subs.retain(|s| s.conn != conn);
        if self.subs.is_empty() {
            self.reset();
        }
    }

    /// Close every subscription (the session closed).
    pub fn close(&mut self) {
        self.subs.clear();
        self.reset();
    }

    /// Send `ev` to every subscription, as its last event, then end them all. A subscriber whose
    /// queue is full doesn't get it; its channel still ends.
    pub fn end_with(&mut self, ev: RosterEvent) {
        for s in &self.subs {
            let _ = s.tx.try_send(ev.clone());
        }
        self.close();
    }

    /// The events recorded since the last flush.
    pub fn pending_mut(&mut self) -> &mut Vec<RosterEvent> {
        &mut self.pending
    }

    /// Whether the next flush sends anyone a snapshot.
    pub fn owes_snapshot(&self) -> bool {
        self.overflow || self.subs.iter().any(|s| s.resync)
    }

    fn reset(&mut self) {
        self.pending.clear();
        self.told.clear();
        self.overflow = false;
    }

    /// Whether a flush is due at `now` (interval passed, and something to do).
    pub fn due(&self, now: u64, interval: u64) -> bool {
        !self.subs.is_empty() && now.saturating_sub(self.last_flush_ms) >= interval
    }

    /// Deliver: the recorded events, then the changes `rows` (presence now, in roster
    /// order) show against what was last told; fresh snapshots to subscribers that owe one.
    /// `version` is the doc's version `rows` were read at (under the same lock): the carets
    /// in `rows` are in its text, so it is the version on every `Cursor` and `Snapshot`.
    pub fn flush(
        &mut self,
        now: u64,
        version: Seq,
        rows: Vec<Row>,
        watching: usize,
        handles: &mut Handles,
        waiting: &HashMap<String, Vec<Overwrite>>,
    ) {
        self.last_flush_ms = now;
        if self.subs.is_empty() {
            return;
        }
        let mut batch = Vec::new();
        if self.overflow {
            self.overflow = false;
            for s in &mut self.subs {
                s.resync = true;
            }
            self.told = rows.iter().map(told).collect();
            self.told_watching = watching;
        } else {
            for ev in self.pending.drain(..) {
                match &ev {
                    RosterEvent::Joined { who, rights, .. } => {
                        self.told.retain(|t| &t.who != who);
                        self.told.push(Told {
                            who: who.clone(),
                            rights: *rights,
                            role: Role::Viewer,
                            away: false,
                            cursor: None,
                            cell: None,
                            devices: Vec::new(),
                            selection: ToldKind::default(),
                            pointer: ToldKind::default(),
                            viewport: ToldKind::default(),
                            focus: ToldKind::default(),
                            range: ToldKind::default(),
                            cells: ToldKind::default(),
                            view_address: ToldKind::default(),
                            time: ToldKind::default(),
                        });
                    }
                    RosterEvent::Left { who, .. } => self.told.retain(|t| &t.who != who),
                    _ => {}
                }
                batch.push(ev);
            }
            for r in &rows {
                let who = Who::of(&r.entry.participant.pid);
                let k = match self.told.iter().position(|t| t.who == who) {
                    Some(k) => k,
                    None => {
                        // present but never announced (cannot happen: joins are recorded);
                        // announce it rather than stay silent
                        batch.push(RosterEvent::Joined {
                            who: who.clone(),
                            participant: r.entry.participant.clone(),
                            rights: r.rights,
                        });
                        self.told.push(Told {
                            who: who.clone(),
                            rights: r.rights,
                            role: Role::Viewer,
                            away: false,
                            cursor: None,
                            cell: None,
                            devices: Vec::new(),
                            selection: ToldKind::default(),
                            pointer: ToldKind::default(),
                            viewport: ToldKind::default(),
                            focus: ToldKind::default(),
                            range: ToldKind::default(),
                            cells: ToldKind::default(),
                            view_address: ToldKind::default(),
                            time: ToldKind::default(),
                        });
                        self.told.len() - 1
                    }
                };
                let t = &mut self.told[k];
                if t.rights != r.rights {
                    t.rights = r.rights;
                    batch.push(RosterEvent::Rights {
                        who: who.clone(),
                        rights: r.rights,
                    });
                }
                if t.role != r.entry.role {
                    t.role = r.entry.role;
                    batch.push(RosterEvent::Role {
                        who: who.clone(),
                        role: r.entry.role,
                    });
                }
                if t.away != r.entry.away {
                    t.away = r.entry.away;
                    batch.push(RosterEvent::Away {
                        who: who.clone(),
                        away: r.entry.away,
                    });
                }
                cursor_events(t, &who, &r.entry, version, &mut batch);
                elem_events(t, &who, &r.entry, &mut batch);
                if t.cell != r.entry.cell {
                    t.cell = r.entry.cell.clone();
                    batch.push(RosterEvent::CellCursor {
                        who,
                        cell: r.entry.cell.clone(),
                        version,
                    });
                }
            }
        }
        if !self.overflow && watching != self.told_watching {
            self.told_watching = watching;
            batch.push(RosterEvent::Watching { count: watching });
        }
        let mut snap: Option<RosterEvent> = None;
        self.subs.retain_mut(|s| {
            let mut lens = s.app.as_deref().map(|v| handles.lens(v));
            if s.resync {
                let mut ev = snap
                    .get_or_insert_with(|| snapshot(version, &rows, watching))
                    .clone();
                if let RosterEvent::Snapshot { overwritten, .. } = &mut ev {
                    *overwritten = waiting.get(&s.pid).cloned().unwrap_or_default();
                }
                if let Some(l) = lens.as_mut() {
                    ev = l.roster_event(ev);
                }
                return match s.tx.try_send(ev) {
                    Ok(()) => {
                        s.resync = false;
                        true
                    }
                    Err(TrySendError::Full(_)) => true,
                    Err(TrySendError::Disconnected(_)) => false,
                };
            }
            for ev in &batch {
                if matches!(ev, RosterEvent::Overwritten { to, .. } if *to != Who::of(&s.pid)) {
                    continue;
                }
                let ev = match lens.as_mut() {
                    Some(l) => l.roster_event(ev.clone()),
                    None => ev.clone(),
                };
                match s.tx.try_send(ev) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        s.resync = true;
                        return true;
                    }
                    Err(TrySendError::Disconnected(_)) => return false,
                }
            }
            true
        });
        if self.subs.is_empty() {
            self.reset();
        }
    }
}

fn told(r: &Row) -> Told {
    Told {
        who: Who::of(&r.entry.participant.pid),
        rights: r.rights,
        role: r.entry.role,
        away: r.entry.away,
        cursor: r.entry.cursor.clone(),
        cell: r.entry.cell.clone(),
        devices: devices(&r.entry),
        selection: ToldKind {
            top: r.entry.selection.clone(),
            conns: selections(&r.entry),
        },
        pointer: ToldKind {
            top: r.entry.pointer,
            conns: pointers(&r.entry),
        },
        viewport: ToldKind {
            top: r.entry.viewport,
            conns: viewports(&r.entry),
        },
        focus: ToldKind {
            top: r.entry.focus.clone(),
            conns: focuses(&r.entry),
        },
        range: ToldKind {
            top: r.entry.range.clone(),
            conns: ranges(&r.entry),
        },
        cells: ToldKind {
            top: r.entry.cells.clone(),
            conns: cellses(&r.entry),
        },
        view_address: ToldKind {
            top: r.entry.view_address.clone(),
            conns: view_addresses(&r.entry),
        },
        time: ToldKind {
            top: r.entry.time.clone(),
            conns: times(&r.entry),
        },
    }
}

fn view_addresses(e: &RosterEntry) -> Vec<(ClientId, Option<String>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.view_address.clone()))
        .collect()
}

fn times(e: &RosterEntry) -> Vec<(ClientId, Option<super::participant::TimePosition>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.time.clone()))
        .collect()
}

fn cellses(e: &RosterEntry) -> Vec<(ClientId, Option<crate::grid::Cells>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.cells.clone()))
        .collect()
}

fn focuses(e: &RosterEntry) -> Vec<(ClientId, Option<ElemFocus>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.focus.clone()))
        .collect()
}

fn ranges(e: &RosterEntry) -> Vec<(ClientId, Option<ElemRange>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.range.clone()))
        .collect()
}

fn selections(e: &RosterEntry) -> Vec<(ClientId, Option<ElemSelection>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.selection.clone()))
        .collect()
}

fn pointers(e: &RosterEntry) -> Vec<(ClientId, Option<Point>)> {
    e.devices.iter().map(|d| (d.client, d.pointer)).collect()
}

fn viewports(e: &RosterEntry) -> Vec<(ClientId, Option<Rect>)> {
    e.devices.iter().map(|d| (d.client, d.viewport)).collect()
}

/// One presence kind's events for a flush, by [`cursor_events`]' rule: one per connection whose
/// value changed since `t` (a connection gone with a value: `None`), the ones holding the
/// participant's value last; then, if the last value told isn't the participant's, one with no
/// connection that is. `push` gets the value and the connection.
fn kind_events<T: Clone + PartialEq>(
    t: &mut ToldKind<T>,
    top: &Option<T>,
    conns: Vec<(ClientId, Option<T>)>,
    mut push: impl FnMut(Option<T>, Option<ClientId>),
) {
    let mut moved: Vec<(ClientId, Option<T>)> = t
        .conns
        .iter()
        .filter(|(c, x)| x.is_some() && !conns.iter().any(|(k, _)| k == c))
        .map(|(c, _)| (*c, None))
        .collect();
    for (c, x) in &conns {
        let was = t.conns.iter().find(|(k, _)| k == c).map(|(_, x)| x);
        if was.cloned().flatten() != *x {
            moved.push((*c, x.clone()));
        }
    }
    moved.sort_by_key(|(_, x)| x == top);
    t.conns = conns;
    for (c, x) in moved {
        t.top = x.clone();
        push(x, Some(c));
    }
    if t.top != *top {
        t.top = top.clone();
        push(top.clone(), None);
    }
}

/// One participant's `Focus`, `Selection`, `Cells`, `Range`, `Pointer`, `Viewport`,
/// `ViewAddress` and `TimePosition` events for a flush (focus first: a view moves to the
/// container before it draws what is selected there).
fn elem_events(t: &mut Told, who: &Who, e: &RosterEntry, batch: &mut Vec<RosterEvent>) {
    kind_events(&mut t.focus, &e.focus, focuses(e), |x, c| {
        batch.push(RosterEvent::Focus {
            who: who.clone(),
            focus: x,
            client: c,
        })
    });
    kind_events(&mut t.selection, &e.selection, selections(e), |x, c| {
        batch.push(RosterEvent::Selection {
            who: who.clone(),
            selection: x,
            client: c,
        })
    });
    kind_events(&mut t.cells, &e.cells, cellses(e), |x, c| {
        batch.push(RosterEvent::Cells {
            who: who.clone(),
            cells: x,
            client: c,
        })
    });
    kind_events(&mut t.range, &e.range, ranges(e), |x, c| {
        batch.push(RosterEvent::Range {
            who: who.clone(),
            range: x,
            client: c,
        })
    });
    kind_events(&mut t.pointer, &e.pointer, pointers(e), |x, c| {
        batch.push(RosterEvent::Pointer {
            who: who.clone(),
            pointer: x,
            client: c,
        })
    });
    kind_events(&mut t.viewport, &e.viewport, viewports(e), |x, c| {
        batch.push(RosterEvent::Viewport {
            who: who.clone(),
            viewport: x,
            client: c,
        })
    });
    kind_events(
        &mut t.view_address,
        &e.view_address,
        view_addresses(e),
        |x, c| {
            batch.push(RosterEvent::ViewAddress {
                who: who.clone(),
                address: x,
                client: c,
            })
        },
    );
    kind_events(&mut t.time, &e.time, times(e), |x, c| {
        batch.push(RosterEvent::TimePosition {
            who: who.clone(),
            time: x,
            client: c,
        })
    });
}

fn devices(e: &RosterEntry) -> Vec<(ClientId, Option<CursorAt>)> {
    e.devices
        .iter()
        .map(|d| (d.client, d.cursor.clone()))
        .collect()
}

/// One participant's `Cursor` events for a flush ([`RosterEvent::Cursor`], v0.10.1): one per
/// connection whose caret changed since `t` (a connection gone with a caret: `None`), the
/// ones whose caret is the participant's ([`RosterEntry::cursor`]) last; then, if the last
/// caret told isn't the participant's, one with `client: None` that is.
fn cursor_events(
    t: &mut Told,
    who: &Who,
    e: &RosterEntry,
    version: Seq,
    batch: &mut Vec<RosterEvent>,
) {
    let was = |c: ClientId| t.devices.iter().find(|(k, _)| *k == c).map(|(_, x)| x);
    let mut moved: Vec<(ClientId, Option<CursorAt>)> = t
        .devices
        .iter()
        .filter(|(c, x)| x.is_some() && !e.devices.iter().any(|d| d.client == *c))
        .map(|(c, _)| (*c, None))
        .collect();
    for d in &e.devices {
        if was(d.client).cloned().flatten() != d.cursor {
            moved.push((d.client, d.cursor.clone()));
        }
    }
    // a stable sort: the participant's own caret goes last
    moved.sort_by_key(|(_, x)| *x == e.cursor);
    t.devices = devices(e);
    for (c, x) in moved {
        t.cursor = x.clone();
        batch.push(RosterEvent::Cursor {
            who: who.clone(),
            cursor: x,
            version,
            client: Some(c),
        });
    }
    if t.cursor != e.cursor {
        t.cursor = e.cursor.clone();
        batch.push(RosterEvent::Cursor {
            who: who.clone(),
            cursor: e.cursor.clone(),
            version,
            client: None,
        });
    }
}

fn snapshot(version: Seq, rows: &[Row], watching: usize) -> RosterEvent {
    RosterEvent::Snapshot {
        watching,
        version,
        overwritten: Vec::new(),
        members: rows
            .iter()
            .map(|r| RosterMember {
                who: Who::of(&r.entry.participant.pid),
                entry: r.entry.clone(),
                rights: r.rights,
            })
            .collect(),
    }
}

//! One loaded doc and the people and agents in it.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::Arc;

use crate::fair::{FairGuard, FairMutex, Lane};

mod at_base;
#[cfg(test)]
mod beta_hooks;
mod blame;
mod blob_refs;
mod carrier;
mod cells;
mod claims;
mod copies;
mod demote;
mod edit_check;
mod elem_claims;
mod elem_presence;
mod engine_switch;
#[cfg(test)]
mod engine_switch_tests;
mod file_cap;
mod grid;
mod grid_presence;
#[cfg(test)]
mod grid_tests;
mod grid_undo;
mod group;
mod history;
mod keyed_view;
mod lives;
mod mint;
mod native;
mod native_cut;
mod native_purge;
#[cfg(test)]
mod next_change_tests;
mod opened;
mod purge;
mod remint;
#[cfg(test)]
mod remint_tests;
mod removed;
mod render_net;
mod text_cap;
mod text_replica;
mod tier0_history;
mod verb_state;
mod view_at;
mod view_index;
mod watch;
mod writers;

pub use at_base::{CursorAtVersion, CursorDrop, EditAtBase};
#[cfg(test)]
pub(crate) use beta_hooks::is_text_replica_for_tests;
#[cfg(feature = "conformance")]
pub use blame::CharBlame;
pub use blame::{Blame, BlameLine};
pub(crate) use demote::{planted_merges_by_line, DemoteFile};
pub use demote::{Demotion, DEMOTED};
pub(crate) use engine_switch::engine_of;
pub use engine_switch::{
    Confirmed, EngineInfo, PendingSwitch, Reverted, SwitchOptions, Switched, ENGINE_SWITCHED,
    SWITCH_RESTORE_PID,
};
#[cfg(all(test, feature = "native"))]
pub(crate) use engine_switch::{Corrupt, SwitchPoint, AS_OLDER_KIT, SWITCH_CORRUPT, SWITCH_HOOK};
pub use grid::{
    AuditReport, AuditViolation, CellBlame, ElemBlame, FacetConflict, GridConflict, GridWrite,
    GridWriteOptions, GridWriteReport, HiddenCellWrite, PlaceBlame, StructureBlame,
};
pub use history::{DiffOutput, LogItem, LogQuery};
pub(crate) use native::KeysSource;
#[cfg(feature = "native")]
pub(crate) use native_cut::CutRun;
pub use purge::{NotReached, PurgeOutcome, PurgeRequest, PurgeScope};
pub use view_at::{ViewAt, ViewUnit};
pub(crate) use watch::VerbRefused;
pub use watch::{
    keyed_state_json, watch_state_json, KeyedWatch, OutsideSaveCopy, OutsideSaveOutcome,
    WatchActor, WatchChange, WatchExtras, WatchFrame, WatchOp, WatchOptions, WatchOutsideSave,
    WatchPage, WatchPart, WatchRefusal, WatchSnapshot, KEYED_WATCH_FEATURE, WATCH_FRAME_MAX,
    WATCH_PAGE_BYTES, WATCH_PAGE_BYTES_MIN,
};

use super::awareness::{self, ActivityEntry, ActivityKind, Aware, ClaimPolicy, Notes};
use super::carry::RevertIndex;
use super::config::Config;
use super::disk::{self, DiskCheck, DiskState, FlushOutcome, NotWritten, Probe, ReadFile};
use super::error::{DroppedBy, EditWithError, Result, SessionError};
use super::handles::Handles;
use super::host::{Action, AuditEvent, Host, LeaveReason, Need, PurgedScope, Rights};
use super::pack::{Declined, Pack, PackError};
use super::participant::{
    ConnId, CursorAt, Participant, ParticipantKind, RosterEntry, Stay, EXTERNAL_PID, IMPORT_PID,
    RESERVED_PID_PREFIX, UNKNOWN_PID,
};
use super::position::{self, At, Bias, Cursor, LineRange};
use super::presence::{self, Presence};
use super::prov::{coalesce_with, ElemId, IdRun, Ids, Inserted, Prov};
use super::ratelimit::Bucket;
use super::roster::{self, RosterEvent, RosterHub, Who};
use super::summary;
use super::undo::{self, Batch, ConflictRegion, Mode, Plan, Region};
use super::view::View;
use crate::doc::{ClientId, Doc, DocError, Edit, Neutral, MAX_CLIENT_ID};
use crate::engine::{reads_stamp, ENGINE_FORMAT, ENGINE_NAME};
use crate::hash::{file_hash, hex, hmac, legacy_matches};
use crate::schema::{Kind, Schema};
use crate::store::{
    Approval, ApprovalState, BlobRefScan, ChangeInfo, ChangeKind, ClockSpan, DocId, DocKey,
    DocMeta, DocStore, ElemCounts, ElemRoot, EntryBody, HunkRoots, LogEntry, NewChange, ProvRow,
    RecordHunk, RecordRoot, RevertRecord, RootRuns, Seq, SyncState, Version, VersionReason,
};
use crate::text::diff::{self, Hunk};
use crate::text::lines;
use crate::text::merge::{self, Conflict, Merge};
use crate::turn::Turn;
use crate::{SharedText, SharedTexts};

/// Returned by [`Session::join`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Joined {
    /// The connection: pass it to every call.
    pub conn: ConnId,
    /// This connection's **writer** in this doc: the client ID its edits are made as, never the id
    /// to tell its client ([`Self::wire_id`]). No two present connections share one. A
    /// new connection gets a fresh one, except an agent's, which takes back a client ID it
    /// used before when no present connection holds it (v0.9.7,
    /// [`Config::reuse_agent_clients`]). Every change made through it is attributed to it,
    /// and the store maps it to the pid.
    pub client: ClientId,
    /// **The connection's own id: the one to tell its client** (`welcome.client`). It names this
    /// connection alone, in the doc's whole life, and it is what every `client` of a change, a caret
    /// and the roster names. `client` above is the writer, which a person's later connections may
    /// have after this one ([`JoinOptions::device`]): the two differ from a writer's second
    /// connection on, so a host that gives its clients the writer lets a tab that slept take
    /// another's changes for its own.
    pub wire_id: ClientId,
    pub version: Seq,
    /// The connection [`Session::join_replacing`] closed for this one; `None` from
    /// [`Session::join`] and [`Session::join_shared`], or when there was none to close. With
    /// person-writer reuse, the connection a reclaim handed its writer over from.
    pub replaced: Option<ConnId>,
    /// This connection's writer lease (person-writer reuse, [`Config::reuse_person_writers`],
    /// a join with [`JoinOptions::device`]): the host sends it to the client
    /// (`welcome.lease`), which names it on its next reconnect ([`JoinOptions::reclaim`]).
    /// `None` without person-writer reuse.
    pub lease: Option<WriterLease>,
    /// The reclaim took the client's own writer back ([`JoinOptions::reclaim`]): `client` is
    /// the one it named, and nothing from its previous lease can land after this join (that
    /// connection is closed). `false` for every other join.
    pub kept: bool,
    /// A reclaim that didn't take its writer back: the doc's version when the lease it named
    /// ended, when the kit knows it (no change of that lease lands after it; changes under that
    /// writer after it are a later lease's). `None` when kept, unknown, or not a reclaim.
    pub prev_ended: Option<Seq>,
    /// The doc holds all the writers it allows ([`Config::writers_max`]) and this connection
    /// would need a new one: it reads, but every edit is refused `MPC-E908` for as long as it
    /// stays. Presence is kept. `false` for every other join.
    pub writers_full: bool,
}

/// A connection's writer lease (person-writer reuse, [`Config::reuse_person_writers`]): its
/// writer and a random token per hand-out. The token is no security boundary (the host scopes
/// a reclaim to the authenticated person); it tells a connection's own lease from a later one
/// of the same writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WriterLease {
    /// The writer (the connection's client ID).
    pub client: ClientId,
    /// The lease's token (never 0).
    pub token: u64,
}

/// A host's opaque device key ([`JoinOptions::device`]): 1 to [`DEVICE_KEY_MAX`] bytes. Its
/// `Debug` shows only its length; the kit keeps only a keyed tag of it.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct DeviceKey(Vec<u8>);

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DeviceKey({} bytes)", self.0.len())
    }
}

/// The longest device key, in bytes ([`JoinOptions::device`]).
pub const DEVICE_KEY_MAX: usize = 64;

/// Options for [`Session::join_with`] (v0.10.1): [`Session::join`] and
/// [`Session::join_shared`] are `join_with` with the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct JoinOptions {
    /// The host's label for this connection, shown beside its caret on the roster
    /// ([`super::Device::label`]): "another tab", "Chrome on Mac". **Never doc text.** The kit
    /// cleans it (control characters dropped, trimmed, at most [`super::DEVICE_LABEL_MAX`]
    /// characters; empty is none); a label never fails a join.
    pub label: Option<String>,
    /// Reuse the pid's shared connection with the same `via`, as [`Session::join_shared`].
    pub shared: bool,
    /// Close the pid's connection holding this client ID, as [`Session::join_replacing`]
    /// (a reconnect). The new connection's label is the one given here, never the replaced
    /// connection's: a host reconnecting a tab passes its label again.
    /// With a device key and person-writer reuse, a bare `prev` closes nothing (the kit can't
    /// tell the old connection from a sibling that holds that writer now): use `reclaim`.
    pub prev: Option<ClientId>,
    /// The device this connection runs on (person-writer reuse,
    /// [`Config::reuse_person_writers`]): see [`JoinOptions::device`]. `None`: a fresh writer
    /// per connection, as before.
    pub device: Option<DeviceKey>,
    /// The connection keeps no client state ([`JoinOptions::device_stateless`]).
    pub stateless: bool,
    /// The lease this connection's client held last ([`JoinOptions::reclaim`]).
    pub reclaim: Option<WriterLease>,
}

impl JoinOptions {
    /// No label; a new connection.
    pub fn new() -> Self {
        Self::default()
    }

    /// Label this connection ([`JoinOptions::label`](field@JoinOptions::label)).
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Reuse the pid's shared connection, as [`Session::join_shared`] does (its label is
    /// replaced when this one has a label).
    pub fn shared(mut self, shared: bool) -> Self {
        self.shared = shared;
        self
    }

    /// Close the pid's connection holding client ID `prev` as this one joins, as
    /// [`Session::join_replacing`] does ([`JoinOptions::prev`](field@JoinOptions::prev)).
    /// With `shared(true)` reusing an existing connection, `prev` is ignored and
    /// [`Joined::replaced`] is `None`.
    pub fn replacing(mut self, prev: ClientId) -> Self {
        self.prev = Some(prev);
        self
    }

    /// The device this connection runs on, as an opaque key of 1 to [`DEVICE_KEY_MAX`] bytes
    /// (person-writer reuse, [`Config::reuse_person_writers`]; for a person or an App guest
    /// without [`Participant::own_replica`]): the connection takes a free writer of this person
    /// on this device instead of a fresh one. A key of another length is ignored (a fresh
    /// writer, as without one); a key never fails a join.
    ///
    /// **Not a security boundary.** The key only chooses among the writers of the person the
    /// host authenticated (the participant's pid), all of them free, so a wrong or forged key
    /// costs at most a fresh writer. The host may take it from the client (a browser's random id
    /// kept in its storage) or derive it (an app install's id), and scopes it to the
    /// authenticated person by the pid it stamps. The kit stores only a keyed tag of it.
    ///
    /// Pass it only for a client that releases its connection when done
    /// ([`Session::release`], the wire's `bye`) and reclaims its lease on a reconnect
    /// ([`JoinOptions::reclaim`]): an older client gets no device key, and so a fresh writer
    /// per connection.
    pub fn device(mut self, key: impl AsRef<[u8]>) -> Self {
        self.device = Some(DeviceKey(key.as_ref().to_vec()));
        self.stateless = false;
        self
    }

    /// [`JoinOptions::device`] for a connection that keeps no client state (a command-line
    /// verb, [`Session::join_shared`]): nothing of it can come back later, so every end of it
    /// frees its writer, as a release does.
    pub fn device_stateless(mut self, key: impl AsRef<[u8]>) -> Self {
        self.device = Some(DeviceKey(key.as_ref().to_vec()));
        self.stateless = true;
        self
    }

    /// The lease this client's previous connection held ([`Joined::lease`], the wire's
    /// `prev` and `lease`): with a device key, the join takes that writer back when the lease
    /// is this person's on this device and still the writer's (its connection is closed
    /// first, under the same lock, when it is still present: [`Joined::replaced`]), and says
    /// so ([`Joined::kept`]). Otherwise it closes nothing and joins as without it, telling the
    /// version that lease ended at when known ([`Joined::prev_ended`]).
    pub fn reclaim(mut self, lease: WriterLease) -> Self {
        self.reclaim = Some(lease);
        self
    }
}

/// A file's bytes at a version, for exports ([`Session::file_at`], [`Session::file_now`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileBytes {
    /// The file's bytes: the pack's rendering, as a write-back writes it.
    pub bytes: Vec<u8>,
    /// The doc version they are (the number `log` and `show` give): for a stored version, the
    /// log position it reflects. Name an export after this, never an internal version id.
    pub version: Seq,
    /// How the codec settings (line endings, BOM, final newline) were applied.
    pub codec: FileCodec,
}

/// What [`Session::file_at_to`] / [`Session::file_now_to`] and
/// [`super::BlobSession::file_at_to`] / [`super::BlobSession::file_now_to`] copied.
///
/// **Only an `Ok` means the copy is good.** On an error the caller must discard everything
/// already written to the writer: for a tier-0 file the bytes are verified as they stream,
/// and the check (the blob's HMAC and size) completes only at the clean end, so a damaged
/// blob's bytes may have reached the writer before the error. Copy to a temporary file and
/// rename it into place only after `Ok`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileCopy {
    /// The version copied: a live doc's doc version ([`FileBytes::version`]); a tier-0 file's
    /// version id (the number its `log` shows).
    pub version: u64,
    /// Bytes written.
    pub bytes: u64,
    /// How the codec was applied (tier 0: `Exact`, the stored bytes themselves).
    pub codec: FileCodec,
}

/// How [`FileBytes`] applied the codec settings. A text doc's versions store content only,
/// not the codec settings in effect then, so a past version is rendered with today's; a
/// structured doc's (format 6) store them, so its versions render exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileCodec {
    /// The current doc, rendered as the write-back writes it, or a structured doc's version
    /// with the codec settings it stored: exact.
    Exact,
    /// Rendered with today's line endings, BOM and final newline: exact unless an outside
    /// save changed them since that version.
    Current,
    /// Rendered with today's settings, and the doc's log shows a settings change since that
    /// version: the bytes differ from the file then in those settings (warn). Not returned
    /// by this build (it records no settings changes in the log).
    ChangedSince,
}

/// Returned by [`Session::read`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReadResult {
    /// The bytes the file would hold now (the pack's encoding: BOM and line endings restored).
    pub bytes: Vec<u8>,
    /// Each text root's text, in schema order.
    pub text_by_root: Vec<(String, String)>,
    /// Every root's content, in schema order: text, a list's live elements, a map.
    pub content: Vec<(String, Neutral)>,
    /// The version read. A valid `base` for [`Session::write_base`] while it stays cached.
    pub version: Seq,
    /// Who else changed the doc since this participant's previous read (or, on a first read,
    /// since the session loaded), oldest first. Excludes the caller and the import.
    pub contributors_since_last_read: Vec<String>,
    /// `Some`: the file type can't render the doc as its file now (the pack's error, e.g.
    /// `MPC-E517` or `MPC-E521`), so `bytes` are **the file as last synced** (the carrier the
    /// session keeps; empty for a pack that keeps none), not the doc's; `content` and
    /// `text_by_root` are the doc's, at `version`. Such a read's version is no base for a
    /// whole-file write ([`SessionError::BaseUnrendered`], `MPC-E824`). `None`: `bytes` are the
    /// doc's file (docs/SESSIONS.md, "When the file can't be rendered").
    pub render_failed: Option<SessionError>,
}

/// A structured read's head ([`Session::read_view_with`]): the version read and who else changed
/// the doc since the caller's previous read, as [`ReadResult`] has them, without the content or
/// the file's bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadHead {
    pub version: Seq,
    pub contributors_since_last_read: Vec<String>,
    /// The failure the last rendering of the doc as its file found at this version (a
    /// write-back, a sync check, a flush), if any: a structured read gives its result with it
    /// as a warning.
    pub render_failed: Option<SessionError>,
}

/// Returned by an applied edit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct EditResult {
    /// The version after the edit (unchanged when the edit changed nothing).
    pub version: Seq,
    /// Lines of the new text the edit touched (empty when nothing changed).
    pub changed: Vec<LineRange>,
    pub lines_added: usize,
    pub lines_removed: usize,
    /// Per structured root it changed, its element counts.
    pub elems: Vec<ElemCounts>,
    /// Cells it wrote into a deleted row or column (kept, hidden: contract §1.6), each with
    /// who deleted the row or column (reported to the writer and the deleter).
    pub hidden: Vec<HiddenCellWrite>,
    /// Where the change is ([`ViewAt`]), when the call asked for it
    /// ([`EditOptions::view()`], [`WriteOptions::view()`], [`UndoRequest::view`], or a result
    /// through `run_tool`); `None` otherwise.
    pub view: Option<Box<ViewAt>>,
    /// Whether the change is on disk when the call returns: always at
    /// [`crate::store::CommitDurability::Immediate`] (the default); with grouped commits, once
    /// its group is ([`crate::session::SessionManager::durable_through`],
    /// [`crate::session::SessionManager::flush`]). A change not yet durable is applied, visible
    /// to every member and ordered, and may be lost in an abrupt stop or a power loss, with
    /// every change after it.
    pub durable: bool,
}

/// Why a session reloads from the store ([`Session::recover`], [`Session::reload_rolled_back`]).
#[derive(Clone, Copy)]
enum Reload<'a> {
    /// A store write failed (its error).
    Failed(&'a str),
    /// Grouped commits: the store was reopened at its durable prefix.
    RolledBack,
}

/// Returned by [`Session::write_base`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome {
    Applied(EditResult),
    /// The write overlaps changes made since the base. Nothing was applied.
    Conflicts(Vec<Conflict>),
    /// The base version is unknown or no longer cached: re-read and retry.
    BaseExpired,
}

impl WriteOutcome {
    /// The exit code: 0 applied, 1 conflict, 8 base expired (never retry).
    pub fn exit(&self) -> u8 {
        match self {
            WriteOutcome::Applied(_) => crate::tools::exit::OK,
            WriteOutcome::Conflicts(_) => crate::tools::exit::NO,
            WriteOutcome::BaseExpired => crate::tools::exit::TOO_OLD,
        }
    }
}

/// The host's choices for one [`Session::edit_with_options`] (or
/// [`Session::edit_at_base`]) call: the claim policy and the caller's version guard, both
/// checked under the session lock (as [`crate::tools::ToolOptions`] and `--if-version` are
/// for `run_tool_with`), and a person's undo group token ([`EditOptions::group`]).
/// `#[non_exhaustive]`: start from [`EditOptions::default`] (or `new`) and use the setters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EditOptions {
    /// What an agent's edit does about others' claims (default [`ClaimPolicy::Ignore`]).
    pub policy: ClaimPolicy,
    /// Apply only if the doc is still at this version (default `None`: no guard).
    pub if_version: Option<Seq>,
    /// A structured edit's base (`--base V`): refused (exit 1) only if a facet the
    /// edit touches was written after V by someone else. An agent's structured edit needs
    /// this or `if_version` ([`SessionError::NeedsBase`] otherwise).
    pub base: Option<Seq>,
    /// The version the person's view last rendered (updated on every incoming event, not
    /// at send time), for a structured edit: refused if a text re-paired a row the edit names
    /// since then ([`Session::edit_ops`]). Absent, the edit lands at current.
    pub seen: Option<Seq>,
    /// The undo group token's hash ([`EditOptions::group`]; default `None`: its own step).
    pub(crate) group: Option<u64>,
    /// The host-given turn of this call ([`crate::turn`]; default `None`): stored on the
    /// change and carried on its events.
    pub turn: Option<Turn>,
    /// The pack verb this edit runs for ([`ChangeInfo::verb`]): set by the kit's own verb
    /// runner (`run_tool`), never by a host, so a host's edit is never a verb's.
    pub(crate) verb: Option<&'static str>,
    /// Work out where the change is ([`EditResult::view`]; default `false`: `None`).
    pub view: bool,
}

impl EditOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The claim policy ([`ClaimPolicy::Respect`]: an agent's edit touching another
    /// participant's live claim is refused).
    pub fn policy(mut self, policy: ClaimPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// Apply only if the doc is at version `v` ([`SessionError::Stale`] otherwise).
    pub fn seen(mut self, v: Seq) -> Self {
        self.seen = Some(v);
        self
    }

    /// The doc's version must still be this, or the edit is refused.
    pub fn if_version(mut self, v: Seq) -> Self {
        self.if_version = Some(v);
        self
    }

    /// The structured edit's base version (checked per element facet).
    pub fn base(mut self, v: Seq) -> Self {
        self.base = Some(v);
        self
    }

    /// The host-given turn of this call ([`crate::turn`]): stored on the change it makes
    /// ([`ChangeInfo::turn`]) and carried on its events ([`ChangeEvent::turn`]). The kit
    /// never invents one: without it the change has none.
    pub fn turn(mut self, turn: Turn) -> Self {
        self.turn = Some(turn);
        self
    }

    /// Work out where the change is ([`EditResult::view`]).
    pub fn view(mut self, on: bool) -> Self {
        self.view = on;
        self
    }

    /// **Undo grouping** (undo spec U3): consecutive edits from one connection with the
    /// same `token` merge into **one undo step**. The editor proposes the token (the JS
    /// client sends one per edit, a new one when the kind of edit changes); the session
    /// closes the group, so the next edit starts a new step, on:
    /// - **idle**: the group's last edit is [`Config::undo_group_idle_ms`] old or more on the
    ///   host clock (U3 (a));
    /// - a **non-contiguous** edit: one not overlapping or touching the group's span, or of
    ///   more than one hunk (U3 (b));
    /// - a **word boundary**: a space, tab or punctuation typed after a word character
    ///   starts the next step (U3 (c));
    /// - a **newline** typed: a step of its own (U3 (d));
    /// - **another token**, an edit without one, or any other change by the same person
    ///   (another connection, a verb, a write, a revert), and any **undo or redo** by them
    ///   (U3 (e), (f));
    /// - **anyone else's change** landing inside the group's span or touching it, in the
    ///   order the session applies changes (U3 (g)).
    ///
    /// Agents never group (one verb = one step): the token is ignored for them.
    pub fn group(mut self, token: &str) -> Self {
        use std::hash::{DefaultHasher, Hash};
        let mut h = DefaultHasher::new();
        token.hash(&mut h);
        self.group = Some(h.finish());
        self
    }
}

/// Returned by [`Session::write_base_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteReport {
    pub outcome: WriteOutcome,
    /// For [`WriteOutcome::Conflicts`]: who claimed, or last edited, each conflicting
    /// region, as `(index into the conflicts, note)` with kind `Claimed` or `Edited` (who,
    /// their lines now, age, claim note). Not deduped or rate-limited: it is the conflict's
    /// own report ("lines 40–60 are claimed by agent-b, 12 s ago"). Editors are those still
    /// present with their latest change there.
    pub conflict_notes: Vec<(usize, awareness::Note)>,
    /// For an applied write: heads-up notes on the lines it changed.
    pub notes: Notes,
}

/// The host's choices for one whole-text write ([`Session::replace_text_with_options`],
/// [`Session::write_base_with_options`]): the claim policy and the host-given turn.
/// `#[non_exhaustive]`: start from [`WriteOptions::default`] (or `new`) and use the setters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WriteOptions {
    /// What an agent's write does about others' claims (default [`ClaimPolicy::Ignore`]).
    pub policy: ClaimPolicy,
    /// The host-given turn of this call ([`EditOptions::turn`]).
    pub turn: Option<Turn>,
    /// Work out where the change is ([`EditResult::view`], as [`EditOptions::view()`]).
    pub view: bool,
}

impl WriteOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The claim policy, as [`EditOptions::policy`].
    pub fn policy(mut self, policy: ClaimPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The host-given turn, as [`EditOptions::turn`].
    pub fn turn(mut self, turn: Turn) -> Self {
        self.turn = Some(turn);
        self
    }

    /// Work out where the change is, as [`EditOptions::view()`].
    pub fn view(mut self, on: bool) -> Self {
        self.view = on;
        self
    }
}

/// The host's choices for one revert or restore ([`Session::revert_with`],
/// [`Session::restore_with`]): the host-given turn, so the change it makes is credited to the
/// agent step that asked for it. `#[non_exhaustive]`: start from [`HistoryOptions::default`] (or
/// `new`) and use the setters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HistoryOptions {
    /// The host-given turn of this call ([`EditOptions::turn`]; default `None`): stored on the
    /// change the revert or restore makes and carried on its events.
    pub turn: Option<Turn>,
}

impl HistoryOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The host-given turn, as [`EditOptions::turn`].
    pub fn turn(mut self, turn: Turn) -> Self {
        self.turn = Some(turn);
        self
    }
}

impl WriteReport {
    fn of(outcome: WriteOutcome) -> Self {
        WriteReport {
            outcome,
            conflict_notes: Vec::new(),
            notes: Notes::default(),
        }
    }
}

/// What a read verb showed ([`Session::read_with`]).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Shown {
    /// The viewing range to set.
    pub view: Option<(usize, usize)>,
    /// The lines it looked at (notes, activity, `--for-edit`).
    pub touched: Option<(usize, usize)>,
    /// The verb failed after the doc was read: the caller got nothing, so it isn't their read.
    pub refused: bool,
}

/// Whether a read verb's failure counts ([`Shown::refused`]): a refused read moves nothing.
fn refused_read(refused: bool) -> bool {
    #[cfg(any(test, feature = "differential"))]
    if crate::differential::line_mutant()
        == Some(crate::differential::LineMutant::RefusedReadIsARead)
    {
        return false;
    }
    refused
}

/// The activity ring's verb for a change made through a direct API call.
fn kind_verb(k: ChangeKind) -> &'static str {
    k.as_str()
}

/// The span of an edit's changed lines in its first root (`first..=last` over them).
fn changed_span(changed: &[LineRange]) -> Option<LineRange> {
    let root = &changed.first()?.root;
    let mine = changed.iter().filter(|r| r.root == *root);
    Some(LineRange {
        root: root.clone(),
        first: mine.clone().map(|r| r.first).min()?,
        last: mine.map(|r| r.last).max()?,
    })
}

/// How an undo or redo treats conflicts (undo spec U13, U14).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum UndoMode {
    /// All or nothing (`undo`): any conflicting region applies nothing (U13).
    #[default]
    All,
    /// `--partial`: apply every region that merges cleanly, report the rest; a step whose
    /// every region conflicts stays on top (U14). A person's Ctrl+Z.
    Partial,
    /// `--drop`: remove the top step without applying it (the escape from a blocked step).
    Drop,
}

/// What [`Session::undo_with`] / [`Session::redo_with`] do.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct UndoRequest {
    /// Steps (batches), newest first. Default 1.
    pub steps: usize,
    pub mode: UndoMode,
    /// `--for <person>`: only batches made on that person's behalf (an assistant, U2).
    pub for_person: Option<String>,
    /// The host-given turn of this call ([`EditOptions::turn`]): on every change it makes.
    pub turn: Option<Turn>,
    /// Work out where its changes are ([`EditResult::view`], as [`EditOptions::view()`]).
    pub view: bool,
}

impl Default for UndoRequest {
    fn default() -> Self {
        Self {
            steps: 1,
            mode: UndoMode::All,
            for_person: None,
            turn: None,
            view: false,
        }
    }
}

impl UndoRequest {
    pub fn steps(steps: usize) -> Self {
        Self {
            steps,
            ..Self::default()
        }
    }
    pub fn mode(self, mode: UndoMode) -> Self {
        Self { mode, ..self }
    }
    pub fn for_person(self, pid: impl Into<String>) -> Self {
        Self {
            for_person: Some(pid.into()),
            ..self
        }
    }
    /// The host-given turn of this call ([`EditOptions::turn`]).
    pub fn turn(self, turn: Turn) -> Self {
        Self {
            turn: Some(turn),
            ..self
        }
    }
}

/// Returned by [`Session::undo`], [`Session::redo`] (and their `_with` forms) and
/// [`Session::revert`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum UndoOutcome {
    /// `steps` batches were undone (fewer than asked when the stack ran out or, with
    /// `--partial`, when a step was blocked). `skipped`: conflicting regions `--partial`
    /// left alone. `blocked`: with `--partial`, the next step's regions, all conflicting;
    /// that step stays on top.
    Applied {
        steps: usize,
        result: EditResult,
        skipped: Vec<ConflictRegion>,
        blocked: Option<Vec<ConflictRegion>>,
    },
    /// All or nothing: step `step` (1-based) conflicts; every conflicting region of it, in
    /// live coordinates (U11). Nothing was applied.
    Conflicts {
        step: usize,
        conflicts: Vec<ConflictRegion>,
    },
    /// `--partial`: the top step's every region conflicts. Nothing was applied and it stays
    /// on top; `--drop` removes it.
    Blocked { conflicts: Vec<ConflictRegion> },
    /// `--drop` removed the top step (change `change`) without applying it.
    Dropped { change: Seq },
    /// Nothing to undo (or redo).
    Nothing,
    /// Nothing to undo: this participant's history was lost when the session unloaded or
    /// the daemon restarted (U6, U18). `revert` still reaches their changes.
    HistoryLost,
    /// Nothing to undo: a purge cleared every stack of this doc (U19).
    ClearedByPurge,
}

impl UndoOutcome {
    /// The exit code: 1 when anything conflicted or was skipped, else 0.
    pub fn exit(&self) -> u8 {
        match self {
            UndoOutcome::Applied {
                skipped, blocked, ..
            } if skipped.is_empty() && blocked.is_none() => crate::tools::exit::OK,
            UndoOutcome::Applied { .. }
            | UndoOutcome::Conflicts { .. }
            | UndoOutcome::Blocked { .. } => crate::tools::exit::NO,
            _ => crate::tools::exit::OK,
        }
    }
}

/// One applied change to one root, sent to subscribers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChangeEvent {
    /// Version after the change. Versions are consecutive, so a gap means a missed event.
    pub version: Seq,
    pub pid: String,
    /// The connection that made it, not the writer it was made as: its [`Joined::wire_id`], as its
    /// client was told it. 0 when which one it was isn't known any more.
    pub client: ClientId,
    pub via: String,
    pub root: String,
    /// The change, in the coordinates of the root's text before it (empty for a structured
    /// root: see `applied`).
    pub hunks: Vec<Hunk>,
    pub at_ms: u64,
    /// The person an assistant agent made this change for (its approval starts `Pending`).
    pub on_behalf_of: Option<String>,
    /// What the change did to this root: its hunks, or its list or map ops as applied,
    /// by key, with their write identities.
    pub applied: crate::elem::Applied,
    /// Cells it wrote into a deleted row or column, with who deleted it (the deleter's
    /// side).
    pub hidden: Vec<HiddenCellWrite>,
    /// What kind of change it is (the change record's kind, as `log` lists it): an edit, an
    /// undo, a redo, a revert, a restore, an outside save or the import. On the wire,
    /// [`ChangeKind::as_str`].
    pub kind: ChangeKind,
    /// The host-given turn of the call that made it ([`crate::turn`]), as its change record
    /// holds it ([`ChangeInfo::turn`]): `None` for a person's, an outside save, and any call
    /// the host gave none.
    pub turn: Option<Turn>,
    /// The id of the pack verb that made it, as its change
    /// record holds it ([`ChangeInfo::verb`]): `shape move`, `replace-section`. `None` for a raw
    /// write, a kit tool, an outside save, an undo, a redo, a revert, a restore and the import.
    /// [`ChangeEvent::via`] stays the participant's client (`cli`), never the verb.
    pub verb: Option<String>,
    /// For an outside save's change ([`ChangeKind::External`]) to a text root: where its
    /// merge kept both sides ([`merge::merge3_keep_both_kept`]), each pair's live and file
    /// lines in this root's text after the change (1-based, inclusive), in order. Empty for
    /// every other change, for a save that merged cleanly, and for one the pack had taken
    /// whole ([`super::Pack::check_merged`]).
    pub kept_pairs: Vec<merge::KeptPair>,
}

/// An outside save that changed only the file's codec settings (a re-save with a BOM, CRLF or
/// another delimiter; the content the same), sent to [`Session::subscribe_settings`]
/// subscribers. Not a [`ChangeEvent`]: the doc's content and version don't change (no
/// change record without an engine update), so a replica that follows changes by version
/// never sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettingsChanged {
    /// The doc's version, unchanged by the re-save.
    pub version: Seq,
    /// The version that holds the new settings ([`AuditEvent::OutsideSettings`] names it too).
    pub settings_version: crate::store::VersionId,
    /// [`EXTERNAL_PID`]: the file.
    pub pid: String,
    pub via: String,
    pub at_ms: u64,
    /// The doc's codec settings now (the pack's, opaque to the kit).
    pub codec: Vec<u8>,
    /// How they changed ([`super::Pack::describe_codec_change`]).
    pub description: String,
}

/// Returned by [`Session::status`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Status {
    pub key: DocKey,
    pub version: Seq,
    /// Distinct participants (pids) present.
    pub participants: usize,
    /// Open connections (a pid may hold several).
    pub connections: usize,
    /// Log entries since the last snapshot.
    pub log_entries: u64,
    /// Memory estimate (state size times [`Config::memory_factor`]).
    pub estimated_bytes: u64,
    /// Why live editing is off, when it is (edits are then refused).
    pub declined: Option<String>,
    /// Where the file stands, for a session opened with
    /// [`super::SessionManager::open_file`] (`None` without a file).
    pub disk: Option<DiskState>,
}

/// What [`Session::audit_disk_sync`] found (v0.9.4): the doc reports clean, yet
/// the disk replica of one of its roots is not the doc's. Metadata only.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SyncDrift {
    /// The replica's text is not the doc's.
    Text { root: String },
    /// The same text on other elements (deleted from the doc, or never there): the stale
    /// base that corrupted an outside edit before v0.9.5.
    Elements { root: String },
    /// The doc (`replica: false`) or the disk replica holds an update it couldn't integrate
    /// (missing dependencies) or is poisoned (v0.9.5). Checked whatever the disk state.
    Pending { replica: bool },
}

/// A participant whose rights changed in [`Session::recheck_rights`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RightsChange {
    pub pid: String,
    /// The new rights. Without read, the participant was removed.
    pub rights: Rights,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Edit,
    Undo,
    Redo,
}

/// One connection: the shared presence core (it derefs to it) plus the text's own.
struct Member {
    pres: Presence,
    /// The writer its edits are made as.
    client: ClientId,
    /// What its client, and everyone, knows it by ([`Joined::wire_id`], `live/lives.rs`).
    wire: ClientId,
    cursor: Option<Cursor>,
    /// Viewing range as a byte span of its root (carried: expanding), and when it was set.
    view: Option<(String, usize, usize)>,
    view_ms: Option<u64>,
    /// The span its latest change touched, in the root's text now (carried: not expanding;
    /// gone once its text is all removed or replaced, `awareness::carry_edit_span`).
    edited: Option<(String, usize, usize)>,
    /// On a grid: its caret, view and last edit by key.
    grid: grid_presence::GridPresence,
    /// Its element selection, pointer and viewport.
    elem: elem_presence::ElemPresence,
    /// The host's label for this connection ([`JoinOptions::label`](field@JoinOptions::label)),
    /// cleaned.
    label: Option<String>,
    /// Its client ID's owner and kind rows are in the store. Read for an own replica or an
    /// agent: one that can write keeps them whether or not it has landed a change
    /// ([`Session::keep_writer_rows`]).
    rows_kept: bool,
    /// Its person-writer lease (person-writer reuse, `live/writers.rs`), if it has one.
    lease: Option<writers::MemberLease>,
    /// It joined (or gained edit rights) with the doc at its writers cap
    /// ([`Config::writers_max`]) and holds a writer the doc doesn't count: it reads, and every
    /// edit is refused `MPC-E908`.
    writers_full: bool,
    /// Its writer is in the doc's writer count (`live/writers.rs`): it could write when it
    /// joined, or it gained edit rights since (or was let in from watching), with room under
    /// the cap.
    counted: bool,
}

impl Member {
    /// It could write with edit rights: not watching past [`Config::participants_max`] (a
    /// watcher's writer is counted and recorded only once it is let in).
    fn may_write(&self) -> bool {
        !self.watcher || writers::planted_watcher_counts_writer()
    }
}

impl std::ops::Deref for Member {
    type Target = Presence;
    fn deref(&self) -> &Presence {
        &self.pres
    }
}

impl std::ops::DerefMut for Member {
    fn deref_mut(&mut self) -> &mut Presence {
        &mut self.pres
    }
}

/// Per-participant state that outlives presence (until the session unloads).
#[derive(Default)]
struct History {
    undo: VecDeque<Batch>,
    redo: VecDeque<Batch>,
    /// Bytes held by both stacks (bounded by [`Config::undo_max_bytes`]), as of the last
    /// push or removal: regions grow as they carry later hunks (theirs), so it is counted
    /// afresh each time.
    bytes: usize,
    /// A purge cleared the stacks; said once on the next undo or redo.
    cleared: bool,
    bucket: Option<Bucket>,
    last_read: Option<Seq>,
    /// The person's open undo group (U3): the top of `undo` while edits may still join
    /// it. Any other push, and any undo or redo, closes it.
    open: Option<OpenGroup>,
}

/// An open undo group (U3): whose edits may join it, and its newest change.
struct OpenGroup {
    conn: ConnId,
    token: u64,
    /// The host time of its last edit (U3 (a)).
    last_ms: u64,
    /// Its batch's change (the top of the undo stack while it is open).
    seq: Seq,
}

impl History {
    /// Bytes both stacks hold now.
    fn held_bytes(&self) -> usize {
        self.undo
            .iter()
            .chain(self.redo.iter())
            .map(Batch::bytes)
            .sum()
    }
}

struct ReadBase {
    version: Seq,
    at_ms: u64,
    /// The live texts at `version`: the same allocations until the live text changes.
    texts: SharedTexts,
    /// A table's content at that version, by key (deleted rows where they sit). A keyed doc
    /// that isn't a table keeps none: its live view and the journal rebuild it
    /// (`live/keyed_view.rs`).
    view: Option<Arc<View>>,
    /// Test builds, a keyed doc's read base: the state it read, to check the rebuild against.
    check: Option<Arc<crate::elem::KeyedState>>,
    bytes: usize,
}

struct State {
    key: DocKey,
    store: Option<Arc<DocStore>>,
    closed: Option<SessionError>,
    doc: Doc,
    /// Each root's current text, in schema order (kept in step with `doc`). Shared with the
    /// disk replica and the read bases until it changes: an edit installs a new one (v0.24).
    texts: SharedTexts,
    codec: Vec<u8>,
    declined: Option<String>,
    version: Seq,
    log_entries: u64,
    log_bytes: u64,
    state_bytes: u64,
    members: Vec<Member>,
    joins: u64,
    /// Each client ID's owner (pid), from the store's client table: read in one place
    /// ([`Self::owners`]) for D1 (whose text a change touches, v0.9.7) and for agent client-ID
    /// reuse ([`Config::reuse_agent_clients`], v0.9.7). Built on first need, kept as clients
    /// join; `None` after a purge, which renames owners.
    owners: Option<HashMap<ClientId, String>>,
    /// The agent client IDs reuse may take ([`Config::reuse_agent_clients`]): those the store
    /// records as minted for an agent that edits through the session alone (its
    /// `client_kinds`), read at load and kept as agents' IDs are minted. An own replica's ID
    /// is never among them, nor an ID of unknown kind (an older kit's owner record): either
    /// may still have a writer outside this session.
    reusable_clients: std::collections::HashSet<ClientId>,
    /// The last version of the doc's newest lost range (grouped commits, `store/seq_floor.rs`;
    /// 0 when none): its next version is past it and past [`State::version`].
    lost_through: Seq,
    /// The store's rollback epoch when the doc was loaded (grouped commits,
    /// [`DocStore::rollback_epoch`]): read before the load's reads. Behind the store's, the
    /// doc may hold changes the store's reopen dropped, and it is refused until it is loaded
    /// again ([`Session::open_only`], [`Session::reload`]).
    store_epoch: u64,
    /// The person-device writers the session knows ([`Config::reuse_person_writers`]): read
    /// from the store at load (when on), kept as leases come and go (`live/writers.rs`).
    writers: writers::Writers,
    /// Which connection made which change, for a writer several have had (`live/lives.rs`).
    lives: lives::Lives,
    /// The near-cap notice ([`AuditEvent::WritersNearCap`]) was given in this load.
    writers_told: bool,
    /// [`AuditEvent::WriterPerVisit`] was given in this load.
    visits_told: bool,
    hist: HashMap<String, History>,
    /// The version the session loaded (or reloaded) at: undo history before it was lost.
    loaded_seq: Seq,
    /// The newest stored version's log position, and when the doc last changed.
    last_version_seq: Seq,
    last_change_ms: u64,
    /// When the next retention pass is due ([`Config::history_tick_ms`]).
    next_history_ms: u64,
    /// Carried bounds of the revert records; built on first use (`None`: not built).
    reverts: Option<RevertIndex>,
    /// The provenance map (undo spec U23): every live element's ID and root, and the live
    /// restored elements by root. Built from the engine and the store on first need (`None`:
    /// not built, or dropped by a path that changed the text without keeping it exact).
    prov: Option<Prov>,
    /// Blames served since load: one in [`Config::blame_check_every`] is checked against a
    /// rebuild of `prov` (v0.9.5).
    blames: u64,
    /// Of those, the ones sampled for the check.
    blame_checks: u64,
    /// Of those, the ones whose copy of the doc couldn't be made
    /// ([`AuditEvent::BlameCheckRefused`], v0.25).
    blame_check_refusals: u64,
    read_bases: VecDeque<ReadBase>,
    read_base_bytes: usize,
    /// A keyed doc's live view (not a table's), kept in step by every change
    /// (`live/keyed_view.rs`); `None` until first needed.
    live_view: Option<keyed_view::LiveView>,
    /// The pack's verb state (`live/verb_state.rs`): built when a structured verb first runs,
    /// kept by every change with the live view, dropped with it. Never stored.
    verb_state: Option<verb_state::KeptVerbState>,
    /// The reverse of every change since the oldest read base of a keyed doc, oldest first,
    /// and the size of the roots it holds.
    undo_journal: VecDeque<keyed_view::Undo>,
    journal_bytes: usize,
    /// A keyed doc's content digest at the sync point (`live/keyed_view.rs`): the synced
    /// position and the digest of the content the file holds, when the kit knows it.
    synced_digest: Option<(Seq, u128)>,
    /// Outside saves ingested, for the sampled identity check ([`Config::edit_check_every`]).
    outside_saves: u64,
    /// Recent change authors, for "contributors since last read".
    authors: VecDeque<(Seq, String)>,
    /// Change subscribers: the connection, an App viewer's pid (its events go through its
    /// handles), the queue.
    subs: Vec<(ConnId, Option<String>, SyncSender<ChangeEvent>)>,
    /// Keyed watches (`live/watch.rs`) and the events of the change being committed.
    watch: watch::WatchHub,
    /// Every App viewer's handles in this doc.
    handles: Handles,
    /// Roster subscribers and what they were last told ([`Session::subscribe_roster`]).
    roster: RosterHub,
    /// Codec-settings subscribers ([`Session::subscribe_settings`]).
    settings_subs: Vec<(ConnId, SyncSender<SettingsChanged>)>,
    disk: Option<Disk>,
    /// The doc's hash key (in the store; a purge replaces it): every file hash is keyed by
    /// it, so none is a plain content hash, and a purge makes the old ones meaningless.
    hash_key: [u8; 32],
    /// Claims, note dedupe, the activity ring (amendment 13). Memory only.
    aware: Aware,
    /// The verb the change being committed came from (`sed -i`), for the activity ring.
    verb_hint: Option<String>,
    /// A table's present cells (live or hidden), columns and rows (live or deleted), counted
    /// on first need and kept in step by every change (the size limits).
    grid_size: Option<(usize, usize, usize)>,
    /// A keyed doc's elements (live or deleted) and map entries, every root's, counted on
    /// first need and kept in step by every change (`Config::keyed_max_entries`).
    keyed_size: Option<usize>,
    /// When `copies_tick` last looked at the recorded conflict copies (throttled like the
    /// history tick), and the copies it found edited (left alone while their stat holds).
    last_copy_cleanup_ms: Option<u64>,
    copies_edited: HashMap<PathBuf, disk::Seen>,
    /// The carrier (`live/carrier.rs`): the bytes the kit last read from the file or wrote
    /// to it, for a pack that opts in. `None` until the store's is loaded or the file is read.
    carrier: Option<Arc<[u8]>>,
    /// The carrier's pairing (`live/carrier.rs`), for a pack that mints its keys
    /// (`Pack::wants_pairing`): the carrier's keys, with the sync seq it was made at. Set with
    /// the carrier at every sync point; `None` beside a carrier only when it couldn't be made
    /// (a rendering is then refused, never spliced by guess).
    pairing: Option<(Seq, Arc<super::pack::Pairing>)>,
    /// The carrier as the view index's derive hook reads it, with the pack's decode of it
    /// (`crate::view_index::ViewCarrier`, decoded once per carrier): replaced when the carrier
    /// changes (`live/view_index.rs`).
    view_carrier: Option<Arc<crate::view_index::ViewCarrier>>,
    /// The doc's view index as last built, by (carrier id, rev): reused until either changes,
    /// kept through changes when the pack derives by change (`live/view_index.rs`); dropped
    /// with the live view.
    view_cache: Option<view_index::ViewCache>,
    /// Whether the pack derives its view index by change (`Pack::view_derive_change`):
    /// `None` until asked, then its answer, so a pack that doesn't is asked once.
    view_by_change: Option<bool>,
    /// The view index kept before a new carrier was taken in while a keyed watch is open on a
    /// doc with a 3D slot: the next frame (or the disk check's end) compares placements with it
    /// (`live/watch.rs`, `settle_carrier_watch`).
    view_carrier_before: Option<Arc<crate::view_index::ViewIndex>>,
    /// The last rendering of the live doc as its file that failed, with the version it was
    /// at (the pack's error), cleared by one that succeeds: a read that renders nothing reports
    /// it while the doc is still at that version.
    render_failed: std::cell::RefCell<Option<(Seq, SessionError)>>,
    /// The doc's version when the tick last reported that its write-back can't render it: the
    /// next ticks at that version don't try again while the failure stands (`render_failed`),
    /// so a doc that can't be written back is reported once per version
    /// (`live/render_net.rs`).
    render_reported: Option<Seq>,
    /// The versions whose whole read was given with the synced bytes because the file couldn't
    /// be rendered ([`ReadResult::render_failed`]), as ranges: a whole-file write from one is
    /// refused (`MPC-E824`). At most [`render_net::UNRENDERED_RANGES_MAX`] ranges; past that
    /// the two oldest merge, which only refuses more (`live/render_net.rs`).
    unrendered_reads: Vec<(Seq, Seq)>,
    /// A grid's axes and line map as the roster last read them, with the doc's version and
    /// codec they were read at (the roster push's flush reads them for every caret: O(doc)
    /// to build, so built once per change, not once per flush; v0.10.0).
    grid_now: std::cell::RefCell<Option<GridNowCache>>,
    /// The change being committed goes on no undo stack (`rows drop-deleted`, spec v1.10
    /// S11); set right before the commit, which takes it.
    no_stack: bool,
    /// The change being committed is a purge's removal: the pack's check
    /// ([`Pack::check_edit`]) isn't asked (erasure always goes through); set right before the
    /// commit, which takes it.
    unchecked: bool,
    /// The rows the next change marks (a text's non-exact pairs, [`NewChange::row_marks`]).
    next_row_marks: Vec<crate::elem::Key>,
    /// The next change remaps the columns (a text's non-exact column mapping).
    next_col_remap: bool,
    /// The waiting notes the next change leaves ([`NewChange::note_rows`]).
    next_note_rows: Vec<(String, Vec<u8>)>,
    /// The edit about to commit came through [`Session::check_blob_refs`].
    next_refs_strict: bool,
    /// The host-given turn of the change about to commit ([`EditOptions::turn`]): set right
    /// before the commit by the entry that admitted the call, taken by it (as `verb_hint`).
    next_turn: Option<Turn>,
    /// The pid whose own run (undo spec U17, v1.20) the change about to commit is: their redo
    /// entries keep their run's regions through it (`Session::carry`); set right before an
    /// undo's or redo's commit, `None` again right after.
    run_of: Option<String>,
    /// The pack verb of the change about to commit ([`EditOptions::verb`]): set right before
    /// the commit by the verb's entry, taken by it (as `next_turn`).
    next_verb: Option<&'static str>,
    /// What the grid verb about to commit wrote ([`crate::tools::StructOutput::cells`]): set
    /// right before the commit by the verb's entry, taken by it (as `next_verb`).
    next_cells: Option<crate::grid::CellsReport>,
    /// Who asked for the view of the change about to commit ([`ViewAt`]): set right before the
    /// commit by the call's entry, taken by it (as `next_verb`).
    next_view: view_at::ViewWant,
    /// Conformance only: outside saves record their writes with no identity, as a write
    /// merged in from elsewhere whose writer the engine doesn't report (Yrs only).
    #[cfg(feature = "conformance")]
    outside_without_identity: bool,
    /// The undo group token of the edit being committed ([`EditOptions::group`]).
    group_hint: Option<u64>,
    /// The session's texts are the doc's only copy (v0.24, a Yrs text doc): edits are planned
    /// on them and the engine keeps none ([`Doc::set_session_texts`]). Taken at the load.
    texts_owned: bool,
    /// The live size limit's kept measure (`live/file_cap.rs`).
    file_cap: file_cap::FileCap,
    /// The pin when the plant `OpenedInMemory` keeps it in memory only (test-only use).
    opened_mem: Option<crate::store::OpenedRec>,
}

impl State {
    /// The version the doc's next change takes: past its version, and past every version a
    /// lost group of grouped commits may have had (`store/seq_floor.rs`).
    fn next_seq(&self) -> Seq {
        self.version.max(self.lost_through) + 1
    }
}

/// [`State::grid_now`]: the version and codec a grid reading was made at, and the reading.
type GridNowCache = (Seq, Vec<u8>, Arc<grid_presence::GridNow>);

const AUTHORS_KEPT: usize = 1024;
// a native doc's open reads its newest log rows only, and its recent authors come from them
#[cfg(feature = "native")]
const _: () = assert!(crate::store::NATIVE_LOG_KEPT >= AUTHORS_KEPT);

/// `hunks` (on `text`) in the form the change at element identity takes: touching hunks
/// joined (an element kept between two changes is what separates them), and no hunk that
/// changes nothing, whether empty or a replace of text by the same text (which would only
/// delete elements and type them again). The outside save's merge is made canonical before
/// the engine applies it (v0.9.7), so the hunks it is handed are exactly its change at
/// identity.
fn canonical_hunks(text: &str, hunks: &[Hunk]) -> Vec<Hunk> {
    let mut out: Vec<Hunk> = Vec::with_capacity(hunks.len());
    for h in hunks {
        if h.start == h.end && h.insert.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.end == h.start => {
                last.end = h.end;
                last.insert.push_str(&h.insert);
            }
            _ => out.push(h.clone()),
        }
    }
    // joining first: a deletion and the same text typed again beside it are one such hunk
    out.retain(|h| text.get(h.start..h.end) != Some(h.insert.as_str()));
    out
}

/// A watcher's rights: read at most, whatever the host grants.
fn watched(rights: Rights, watcher: bool) -> Rights {
    match (watcher, rights.read) {
        (false, _) => rights,
        (true, true) => Rights::read_only(),
        (true, false) => Rights::none(),
    }
}
/// Hashes of the kit's own recent writes kept for echo suppression (and at most
/// [`Config::own_write_ttl_ms`] old).
const OWN_WRITES_KEPT: usize = 8;

/// Disk sync for a session opened with a file.
struct Disk {
    /// As the host gave it (opened beneath the root on every read and write: no link
    /// followed below the root, `beneath.rs`).
    path: PathBuf,
    /// Canonical; the file must be under it.
    root: PathBuf,
    /// The doc as the file holds it: its text is the file's text, the base an outside save
    /// is three-way merged onto the live text from (v0.9.5: its text only, never its
    /// elements; [`Session::ingest`]). Whenever the doc renders to the synced bytes, it is
    /// the doc itself (same elements, not only the same text): [`Session::resync_replica`]
    /// (v0.9.4), which the sync audit checks. After a save the doc holds more than, it holds a
    /// client the doc never has ([`Session::replica_to_file`]).
    replica: Replica,
    replica_bytes: u64,
    /// The replica keeps the file's texts only ([`Replica::Text`]): a native doc's, and a Yrs
    /// text doc's (v0.23; `Session::texts_only_replica`), taken when the file is attached.
    texts_only: bool,
    /// The keyed hash of the file's bytes as last synced (empty: unknown, after a purge).
    synced_hash: Vec<u8>,
    synced_seq: Seq,
    /// Recent own writes (keyed hash, when written): a file holding one of them is an echo,
    /// never an outside edit. In memory only; expire after [`Config::own_write_ttl_ms`];
    /// cleared by a purge (the key changes) and by every outside save taken in (v0.9.5: a
    /// write of ours from before a person's save, back again, is that person's save).
    own: VecDeque<(Vec<u8>, u64)>,
    /// Whether the kit wrote the file since the last outside save (a keyed doc's outside-save
    /// rule, `Session::kit_wrote_file`), as this session saw it: `Some(true)` after a
    /// write-back, `Some(false)` after an outside save taken in, `None` until either (read from
    /// the store then: the change at `synced_seq`).
    kit_wrote: Option<bool>,
    /// The echo last reported (`AuditEvent::EchoSuppressed`), so a write-back's own check of
    /// the same file doesn't report it again; cleared by a write or an outside save.
    echoed: Option<Vec<u8>>,
    /// The file as last seen (`None`: read it on the next check), with git's racy mark.
    stat: Option<disk::Seen>,
    missing: bool,
    /// The first change not yet written.
    dirty_since: Option<u64>,
    last_change_ms: u64,
    last_check_ms: u64,
    external_client: Option<ClientId>,
    /// Every update the live doc took since `replica` was last the live doc's state, in
    /// order (v0.9.7): the next write-back applies them to the replica instead of reloading
    /// it from a whole encode of the doc. `None`: not known (after a load that left the
    /// replica behind, a recovery, a purge); the next write-back reloads it as before.
    /// Holds text: a purge clears it.
    catch_up: Option<Vec<Vec<u8>>>,
    /// Write-backs so far, and outside saves that made the replica the doc (the sampled
    /// check's count).
    writebacks: u64,
    /// Times the replica was brought forward by the catch-up list and passed the check (no
    /// reload), for the tests.
    caught_up: u64,
    /// `catch_up` was claimed from the store at a reopen, not tracked in memory: the first
    /// sync since compares the replica's texts with the doc's before trusting it (v0.10.0.3).
    step_from_store: bool,
    /// Write-backs wait until then (host clock): after a `FileNow` pin, so the app reads the
    /// pinned version ([`Config::opened_hold_ms`]); cleared by an outside save. In memory only.
    hold_until: Option<u64>,
}

/// The disk replica, decoded on first need (v0.9.8). Opening a doc with a file decoded the
/// stored synced state at once, a second full decode on every load besides the doc's own; it
/// stays encoded until the disk path first reads or changes it ([`Replica::get`]), and
/// decodes then exactly as before (the same state, the same runtime-check settings).
///
/// A text doc's replica is its texts on both engines (v0.23): the file's texts at the sync
/// point, the base an outside save is merged from, and nothing else. On Yrs the synced state
/// the store keeps is still the engine's encoding (the same rows and bytes as before); the one
/// path that needs its elements decodes it from the store on demand
/// ([`Session::synced_doc_from_store`]). A structured doc's replica stays a decoded doc: its
/// outside edits are aligned on the replica's keyed state.
// one per session with a file, and decoded is its usual state: boxing the doc would only add
// an indirection to every disk-path read
#[allow(clippy::large_enum_variant)]
enum Replica {
    Doc(Doc),
    Stored {
        state: Vec<u8>,
        schema: Schema,
        /// The runtime checks' settings (`Session::checked`): every, scale, position.
        checks: (u32, u64, u32),
        /// A text doc's (v0.23): decoded, it keeps its texts only ([`Replica::Text`]).
        texts_only: bool,
    },
    /// A text doc's replica: the file's texts at the sync point, every text root's in schema
    /// order, and nothing else (`live/native.rs`, `live/text_replica.rs`): no engine copy.
    /// At a write-back, the live texts themselves (shared until the live text changes).
    Text(SharedTexts),
}

/// Every text root's text in `doc`, in schema order.
fn schema_texts(schema: &Schema, doc: &Doc) -> std::result::Result<SharedTexts, DocError> {
    schema
        .roots
        .iter()
        .filter(|(_, k)| *k == Kind::Text)
        .map(|(r, _)| Ok((*r, SharedText::new(doc.text(r)?))))
        .collect()
}

impl Replica {
    /// Root `root`'s text as the file holds it at the sync point.
    fn text(&mut self, root: &str) -> std::result::Result<SharedText, DocError> {
        if let Some(texts) = self.texts()? {
            return texts
                .iter()
                .find(|(r, _)| *r == root)
                .map(|(_, t)| SharedText::clone(t))
                .ok_or_else(|| DocError::Malformed(format!("no text root {root:?}")));
        }
        Ok(SharedText::new(self.get()?.text(root)?))
    }

    /// Whether this is a text doc's text-only replica (decoded or not yet).
    fn is_text(&self) -> bool {
        matches!(
            self,
            Replica::Text(_)
                | Replica::Stored {
                    texts_only: true,
                    ..
                }
        )
    }

    /// A text-only replica's texts, decoded now if they weren't yet (`None`: a replica that
    /// is a doc). A stored state that doesn't decode is an error, never replaced unseen.
    fn texts(&mut self) -> std::result::Result<Option<&[(&'static str, SharedText)]>, DocError> {
        if let Replica::Stored {
            state,
            schema,
            texts_only: true,
            ..
        } = &*self
        {
            let texts = schema_texts(schema, &Doc::load(*schema, state)?)?;
            *self = Replica::Text(texts);
        }
        match self {
            Replica::Text(t) => Ok(Some(t)),
            _ => Ok(None),
        }
    }

    /// Decoded now, whichever kind it is (a stored state that doesn't decode is an error).
    fn ensure(&mut self) -> std::result::Result<(), DocError> {
        if self.is_text() {
            self.texts().map(|_| ())
        } else {
            self.get().map(|_| ())
        }
    }

    /// The replica, decoded now if it wasn't yet. A text-only replica has no doc
    /// ([`DocError::Malformed`]): its callers read its texts ([`Replica::text`]).
    fn get(&mut self) -> std::result::Result<&mut Doc, DocError> {
        if self.is_text() {
            return Err(DocError::Malformed(
                "a text doc's disk replica holds its texts, not a doc".into(),
            ));
        }
        if let Replica::Stored {
            state,
            schema,
            checks,
            ..
        } = &*self
        {
            let mut d = Doc::load(*schema, state)?;
            d.set_edit_check_every(checks.0);
            d.set_edit_check_scale(checks.1);
            d.set_position_check_every(checks.2);
            *self = Replica::Doc(d);
        }
        match self {
            Replica::Doc(d) => Ok(d),
            Replica::Stored { .. } | Replica::Text(_) => unreachable!("decoded above"),
        }
    }

    /// The replica if it was decoded (what only a decoded replica can have: runtime-check
    /// findings, a cross-check).
    fn loaded(&mut self) -> Option<&mut Doc> {
        match self {
            Replica::Doc(d) => Some(d),
            Replica::Stored { .. } | Replica::Text(_) => None,
        }
    }
}

/// Tests only: (the live doc's state, the disk replica's, whether it is in step, the stored
/// synced state).
#[cfg(test)]
pub(crate) type WritebackState = (Vec<u8>, Option<Vec<u8>>, bool, Option<Vec<u8>>);

/// One loaded doc: its live text, the participants in it, their carets, undo history and
/// rate limits, and the subscribers to its changes. Thread-safe (`Send + Sync`): every call
/// takes the session's lock for its duration, and waiting calls are let in in the order they
/// arrive (a person's edit waits behind at most one call per other writer). Get one from
/// [`super::SessionManager::open`].
///
/// Every call names a connection ([`ConnId`], from [`Session::join`]). A participant (pid)
/// may hold several connections, each with its own client ID. Rights are per pid and asked
/// of the [`Host`] on every call: read for all of them, edit again on every edit. A
/// participant who has lost read is removed, with all their connections, on the spot. Undo
/// history and the edit rate limit are per pid too.
pub struct Session {
    host: Arc<dyn Host>,
    config: Arc<Config>,
    pack: Arc<dyn Pack>,
    schema: Schema,
    /// The schema has a structured root (a grid): content is read by key, versions are
    /// typed, changes are recorded by key.
    structured: bool,
    doc_id: DocId,
    /// Every waiting call's wait is bounded, and a person's goes ahead of agents' (`fair.rs`).
    state: FairMutex<State>,
    /// The connections whose calls wait in the prompt lane (a person's), read before the lock
    /// is taken (`fair.rs`). Connection ids are never reused.
    prompt_conns: std::sync::Mutex<std::collections::HashSet<ConnId>>,
    last_used_ms: AtomicU64,
    /// The manager's blob store, for a doc promoted from tier 0 that kept tier-0 history
    /// (v0.9.2; `tier0_history.rs`). Set by the manager when it has one.
    blobs: std::sync::OnceLock<Arc<crate::blob::BlobStore>>,
    /// Where a native doc's keys come from (the manager's; `live/native.rs`): its reload after
    /// a failed write asks them again.
    keys: KeysSource,
    /// The manager's cut inbox (`live/native_cut.rs`): a native commit says when it was made
    /// and whether its doc is due a cut. Set by the manager at open.
    cut_inbox: std::sync::OnceLock<Arc<super::cut_queue::NativeCutInbox>>,
}

/// Whether a structured change's stream re-identified elements: a list insert, delete,
/// restore or drop with an effect, or a meta setting (a header switch turns names into a row,
/// or a row into names).
fn identity_changed(streams: &[crate::elem::Applied]) -> bool {
    use crate::elem::{Applied as A, Effect, ListOpKind as K};
    streams.iter().any(|a| match a {
        A::List { ops, .. } => ops.iter().any(|o| {
            !matches!(o.effect, Effect::None { .. })
                && matches!(o.kind, K::Insert | K::Delete | K::Restore | K::Drop)
        }),
        A::Map { root, ops } => root == crate::table::META && ops.iter().any(|o| o.key == "header"),
        A::Text { .. } => false,
    })
}

/// A random client ID the kit may hand out: the one helper every client ID the kit mints
/// comes from (participants, the import, the disk participant, a write-back replica's own).
/// Random 53 bits, drawn again until in `2..=MAX_KIT_CLIENT` ([`crate::doc::MAX_KIT_CLIENT`]):
/// never 0, never the session's own 1, never the engine's import agent
/// ([`crate::doc::IMPORT_CLIENT`]). Resampled, never shifted.
pub(super) fn mint_client_id() -> ClientId {
    loop {
        let c = client_draw();
        if planted_shift_not_resample() {
            return c.clamp(2, crate::doc::MAX_KIT_CLIENT);
        }
        if (2..=crate::doc::MAX_KIT_CLIENT).contains(&c) || planted_client_zero(c) {
            return c;
        }
    }
}

/// The planted fault [`crate::differential::MintMutant::ClientIdZero`]: a draw of 0 is handed
/// out. Without the `differential` feature there is no hook: `false`.
#[cfg(any(test, feature = "differential"))]
fn planted_client_zero(c: ClientId) -> bool {
    c == 0
        && crate::differential::mint_mutant() == Some(crate::differential::MintMutant::ClientIdZero)
}

#[cfg(not(any(test, feature = "differential")))]
fn planted_client_zero(_: ClientId) -> bool {
    false
}

/// The planted faults [`crate::differential::MintMutant::ShiftNotResample`] (a draw outside the
/// range is moved into it, as the old `.max(2)` did) and
/// [`crate::differential::MintMutant::ReuseHeldClient`] (agent reuse ignores the IDs present
/// connections hold). Without the `differential` feature there are no hooks.
fn planted_shift_not_resample() -> bool {
    plant_on!(
        crate::differential::mint_mutant()
            == Some(crate::differential::MintMutant::ShiftNotResample)
    )
}

fn planted_reuse_held() -> bool {
    plant_on!(
        crate::differential::mint_mutant()
            == Some(crate::differential::MintMutant::ReuseHeldClient)
    )
}

/// The planted fault [`crate::differential::ApplyFault::StoreCommitFails`]: a change's store
/// commit fails. Without the `differential` feature there is no hook.
#[cfg(any(test, feature = "differential"))]
fn planted_store_commit_fails() -> Result<()> {
    if crate::differential::apply_fault() == Some(crate::differential::ApplyFault::StoreCommitFails)
    {
        return Err(crate::store::StoreError::Db("a planted failure".into()).into());
    }
    Ok(())
}

#[cfg(not(any(test, feature = "differential")))]
fn planted_store_commit_fails() -> Result<()> {
    Ok(())
}

/// One raw draw of 53 bits (any value, 0 and 2^53 - 1 included): [`mint_client_id`]'s source.
fn client_draw() -> ClientId {
    #[cfg(any(test, feature = "differential"))]
    if let Some(c) = crate::differential::forced_client_draw() {
        return c;
    }
    #[cfg(any(test, feature = "differential"))]
    if let Some(c) = crate::differential::next_client() {
        return c;
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    h.write_u128(nanos);
    h.finish() & MAX_CLIENT_ID
}

/// The planted faults `crate::differential::ClientMutant`: the agent client IDs a load
/// starts with as reusable. `ReuseAcrossReload`: every ID the store records (the kinds
/// ignored); `NoReuseAfterReload`: none. Without the `differential`
/// feature there is no hook: `None` (the recorded kinds).
#[cfg(any(test, feature = "differential"))]
fn planted_reusable_at_load(
    store: &DocStore,
    id: DocId,
) -> Result<Option<std::collections::HashSet<ClientId>>> {
    use crate::differential::{client_mutant, ClientMutant};
    Ok(match client_mutant() {
        Some(ClientMutant::ReuseAcrossReload) => {
            Some(store.clients_of(id)?.into_iter().map(|(c, _)| c).collect())
        }
        Some(ClientMutant::NoReuseAfterReload) => Some(Default::default()),
        // a store fault, planted in `DocStore::open`; person-writer and writers-cap faults,
        // planted in `live/writers.rs` and `tier0/promote.rs`
        Some(
            ClientMutant::NoOrphanSweep
            | ClientMutant::ReusePersonHeld
            | ClientMutant::ReuseParked
            | ClientMutant::HandoverWithoutClose
            | ClientMutant::StaleReclaimTakesOwn
            | ClientMutant::NoAgentRowOnGain
            | ClientMutant::ExpiryWithoutCap
            | ClientMutant::NoLoadEnd
            | ClientMutant::ExpiryIgnored
            | ClientMutant::ReclaimNeverKeeps
            | ClientMutant::CapUnchecked
            | ClientMutant::CapTakesNewestParked
            | ClientMutant::CapOnExternal
            | ClientMutant::CapJoinOnly
            | ClientMutant::CapOnPromotion
            | ClientMutant::NoNearCapNotice
            | ClientMutant::WatcherCountsWriter
            | ClientMutant::ReaderCountsWriter,
        )
        | None => None,
    })
}

/// The planted fault [`crate::differential::ClientMutant::NoAgentRowOnGain`]: an agent that
/// gains edit rights after a read-only join gets no kind row. Without the `differential`
/// feature there is no hook: `false`.
#[cfg(any(test, feature = "differential"))]
fn planted_no_agent_row_on_gain() -> bool {
    use crate::differential::{client_mutant, ClientMutant};
    client_mutant() == Some(ClientMutant::NoAgentRowOnGain)
}

#[cfg(not(any(test, feature = "differential")))]
fn planted_no_agent_row_on_gain() -> bool {
    false
}

#[cfg(not(any(test, feature = "differential")))]
fn planted_reusable_at_load(
    _: &DocStore,
    _: DocId,
) -> Result<Option<std::collections::HashSet<ClientId>>> {
    Ok(None)
}

/// A fresh client ID ([`mint_client_id`]), never one `taken` names (a present connection's)
/// and never one with an owner row in this doc. An ID that left without writing has no row and
/// can be drawn again: the doc holds nothing of it.
pub(super) fn fresh_client(
    store: &DocStore,
    id: DocId,
    taken: impl Fn(ClientId) -> bool,
) -> Result<ClientId> {
    loop {
        let c = mint_client_id();
        if !taken(c) && store.client_owner(id, c)?.is_none() {
            return Ok(c);
        }
    }
}

/// D1 for one root (v1.10): `hunks` widened to the tokens they touch, keeping inside only
/// the characters whose provenance root `pid` wrote ([`crate::text::lines::authored_hunks`]).
/// Ownership is read off the provenance map over the lines the hunks touch (a token never
/// spans a line break); an unknown client or the import's is someone else's. `extra`: live
/// ranges the test-only `rewrite-merged-ranges` mutant also takes.
#[allow(clippy::too_many_arguments)]
fn d1_hunks(
    text: &str,
    hunks: &[Hunk],
    tokens: crate::text::lines::Tokens,
    prov: &Prov,
    root: &str,
    owners: &HashMap<ClientId, String>,
    pid: &str,
    extra: &[(usize, usize)],
) -> Vec<Hunk> {
    #[cfg(any(test, feature = "differential"))]
    if crate::differential::d1_mutant() == crate::differential::D1Mutant::ReuseForeign {
        return hunks.to_vec();
    }
    let mut hs: Vec<Hunk> = hunks.to_vec();
    for &(lo, hi) in extra {
        if lo < hi && hi <= text.len() && !hs.iter().any(|h| h.start < hi && lo < h.end) {
            hs.push(Hunk {
                start: lo,
                end: hi,
                insert: text[lo..hi].to_owned(),
            });
        }
    }
    hs.sort_by_key(|h| (h.start, h.end));
    let hs = diff::coalesce(hs);
    let (Some(first), Some(last)) = (hs.first(), hs.last()) else {
        return hs;
    };
    // the lines the hunks touch: no token reaches past them
    let lo = text[..first.start].rfind('\n').map_or(0, |k| k + 1);
    let hi = text[last.end..]
        .find('\n')
        .map_or(text.len(), |k| last.end + k + 1);
    let mut runs: Vec<(usize, usize, bool)> = Vec::new();
    let mut at = lo;
    for r in prov.query(root, text, lo, hi) {
        let owner = owners.get(&r.root.unwrap_or(r.id).client);
        let end = at + r.bytes as usize;
        runs.push((at, end, owner.is_some_and(|o| o == pid)));
        at = end;
    }
    let owned = |b: usize| -> bool {
        let k = runs.partition_point(|r| r.1 <= b);
        runs.get(k).is_some_and(|r| r.0 <= b && r.2)
    };
    crate::text::lines::authored_hunks(text, &hs, tokens, &owned)
}

/// The test-only `rewrite-merged-ranges` mutant's extra ranges, set by `write --base`.
#[cfg(any(test, feature = "differential"))]
fn take_d1_extra() -> Vec<(usize, usize)> {
    crate::differential::take_d1_extra()
}

#[cfg(not(any(test, feature = "differential")))]
fn take_d1_extra() -> Vec<(usize, usize)> {
    Vec::new()
}

/// The engine a stored doc's stamp names, as this build reads it ([`check_engine`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoredEngine {
    Yrs,
    /// The native engine (feature `native`), at a store format this build reads.
    #[cfg(feature = "native")]
    Native,
}

/// Refuse a stored doc another engine wrote, before any of its state is read (v0.10.1):
/// [`SessionError::EngineMismatch`] unless its stamp is this engine's
/// ([`crate::engine::reads_stamp`]; an unstamped doc is). With the native engine, a native doc
/// at a store format it reads loads on it (another format: `NativeFormatUnread`). Without the
/// native engine, a native doc is [`SessionError::NativeEngineMissing`] (`MPC-E169`): that doc
/// alone is refused.
fn check_engine(meta: &DocMeta) -> Result<StoredEngine> {
    if reads_stamp(&meta.engine, meta.engine_format) {
        return Ok(StoredEngine::Yrs);
    }
    #[cfg(feature = "native")]
    if crate::engine::native_stamp(&meta.engine) {
        let (oldest, newest) = crate::engine::NATIVE_FORMATS_READ;
        if !(oldest..=newest).contains(&meta.engine_format) {
            return Err(crate::store::StoreError::NativeFormatUnread {
                stored: meta.engine.clone(),
                found: meta.engine_format,
                oldest,
                newest,
            }
            .into());
        }
        return Ok(StoredEngine::Native);
    }
    #[cfg(not(feature = "native"))]
    if crate::engine::native_stamp(&meta.engine) {
        return Err(SessionError::NativeEngineMissing {
            stored: meta.engine.clone(),
            stored_format: meta.engine_format,
        });
    }
    Err(SessionError::EngineMismatch {
        stored: meta.engine.clone(),
        stored_format: meta.engine_format,
        engine: ENGINE_NAME.to_owned(),
        engine_format: ENGINE_FORMAT,
    })
}

/// Each text root's text, in schema order (a structured root has none).
/// Whether a session's texts are its doc's only copy (v0.24, [`State::texts_owned`]): a text
/// doc's (a structured doc's verbs read the engine), unless the test-only switch keeps the
/// engine's own cache ([`crate::differential::with_engine_text_cache`]).
fn texts_owned_by_session(schema: &Schema) -> bool {
    #[cfg(any(test, feature = "differential"))]
    if crate::differential::engine_text_cache_on() {
        return false;
    }
    schema.roots.iter().all(|(_, k)| *k == Kind::Text)
}

/// The session's texts as an edit plans on them (v0.24): its own, or the plant's stale copy
/// (a character the doc doesn't hold at each root's start; a two-byte one, so every offset
/// past it counts other units).
fn plan_texts<'a>(
    texts: &'a [(&'static str, SharedText)],
) -> std::borrow::Cow<'a, [(&'static str, SharedText)]> {
    if crate::beta_plant::planted("session-text-stale") {
        let stale: SharedTexts = texts
            .iter()
            .map(|(r, t)| (*r, SharedText::new(format!("\u{e9}{t}"))))
            .collect();
        return std::borrow::Cow::Owned(stale);
    }
    std::borrow::Cow::Borrowed(texts)
}

fn texts_of(doc: &Doc, schema: &Schema) -> Result<SharedTexts> {
    schema
        .roots
        .iter()
        .filter(|(_, k)| *k == Kind::Text)
        .map(|(r, _)| Ok((*r, SharedText::new(doc.text(r)?))))
        .collect()
}

/// The plant `shared-text-written-in-place` (test builds only): an edit of a shared live text
/// reaches its other holders, as a write through the shared allocation would. The disk
/// replica's and the read bases' entries that are `before` become `after`.
fn plant_shared_text_written(st: &mut State, before: &SharedText, after: &SharedText) {
    fn swap(held: &mut [(&'static str, SharedText)], before: &SharedText, after: &SharedText) {
        for (_, t) in held.iter_mut() {
            if Arc::ptr_eq(t, before) {
                *t = SharedText::clone(after);
            }
        }
    }
    if let Some(Replica::Text(t)) = st.disk.as_mut().map(|d| &mut d.replica) {
        swap(t, before, after);
    }
    for b in st.read_bases.iter_mut() {
        swap(&mut b.texts, before, after);
    }
}

/// An engine error after which the in-memory doc can't be trusted (see
/// [`crate::doc::DocError::Pending`]): the session reloads from the store.
fn poisons(e: &SessionError) -> bool {
    matches!(
        e,
        SessionError::Doc(DocError::Pending | DocError::Panic | DocError::Apply(_))
    )
}

/// A pack's decoded roots in schema order: every root exactly once, of the right kind.
pub(super) fn ordered_roots(
    schema: &Schema,
    roots: Vec<(String, Neutral)>,
) -> Result<Vec<(String, Neutral)>> {
    if roots.len() != schema.roots.len() {
        return Err(PackError(format!(
            "decode gave {} roots; schema {:?} has {}",
            roots.len(),
            schema.name,
            schema.roots.len()
        ))
        .into());
    }
    let mut ordered = Vec::with_capacity(schema.roots.len());
    for (name, kind) in schema.roots {
        let found: Vec<&Neutral> = roots
            .iter()
            .filter(|(r, _)| r == name)
            .map(|(_, v)| v)
            .collect();
        match (found.as_slice(), kind) {
            ([v @ Neutral::Text(_)], Kind::Text)
            | ([v @ Neutral::List(_)], Kind::MovableList)
            | ([v @ Neutral::Map(_)], Kind::Map) => {
                ordered.push(((*name).to_owned(), (*v).clone()))
            }
            _ => {
                return Err(
                    PackError(format!("decode must give root {name:?} once, as {kind:?}")).into(),
                )
            }
        }
    }
    Ok(ordered)
}

fn neutral(texts: &[(&'static str, SharedText)]) -> Vec<(String, Neutral)> {
    texts
        .iter()
        .map(|(r, t)| ((*r).to_owned(), Neutral::Text(t.as_str().to_owned())))
        .collect()
}

impl Session {
    /// A change's author kind as its record gets it: `kind` with the session's switch for
    /// recording kinds on (`Config::record_author_kinds`, off this release), else none.
    pub(super) fn author_kind(
        &self,
        kind: crate::store::AuthorKind,
    ) -> Option<crate::store::AuthorKind> {
        self.config.record_author_kinds.then_some(kind)
    }

    // ----- loading (crate-private; see SessionManager) -----

    fn build(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        pack: Arc<dyn Pack>,
        store: Arc<DocStore>,
        init: Init,
        keys: &KeysSource,
    ) -> Result<Self> {
        let Init {
            doc_id,
            meta,
            doc,
            version: loaded_version,
            log,
            state_bytes,
            authors,
            now,
            epoch,
        } = init;
        let schema = pack.schema();
        let texts = texts_of(&doc, &schema)?;
        let texts_owned = texts_owned_by_session(&schema);
        let mut doc = doc;
        doc.set_session_texts(texts_owned);
        let last_version_seq = store.last_version(doc_id)?.map_or(0, |(_, v)| v.seq);
        let hash_key = store.doc_key(doc_id)?;
        let reusable_clients = match planted_reusable_at_load(&store, doc_id)? {
            Some(planted) => planted,
            None => store.reusable_clients(doc_id)?,
        };
        let lost_through = store.lost_through(doc_id)?;
        let writers = if config.reuse_person_writers {
            writers::Writers::load(&store, doc_id, loaded_version, now)?
        } else {
            writers::Writers::default()
        };
        let lives = lives::Lives::load(&store, doc_id)?;
        Ok(Self {
            host,
            config,
            pack,
            schema,
            structured: schema.roots.iter().any(|(_, k)| *k != Kind::Text),
            doc_id,
            last_used_ms: AtomicU64::new(now),
            blobs: std::sync::OnceLock::new(),
            keys: keys.clone(),
            cut_inbox: std::sync::OnceLock::new(),
            prompt_conns: Default::default(),
            state: FairMutex::session(State {
                texts_owned,
                key: meta.key,
                store: Some(store),
                closed: None,
                doc,
                texts,
                codec: meta.codec,
                declined: meta.declined,
                version: loaded_version,
                log_entries: log.0,
                log_bytes: log.1,
                state_bytes,
                members: Vec::new(),
                joins: 0,
                owners: None,
                reusable_clients,
                lost_through,
                store_epoch: epoch,
                writers,
                lives,
                writers_told: false,
                visits_told: false,
                hist: HashMap::new(),
                loaded_seq: loaded_version,
                last_version_seq,
                last_change_ms: now,
                next_history_ms: now,
                reverts: None,
                prov: None,
                blames: 0,
                blame_checks: 0,
                blame_check_refusals: 0,
                read_bases: VecDeque::new(),
                read_base_bytes: 0,
                live_view: None,
                verb_state: None,
                undo_journal: VecDeque::new(),
                journal_bytes: 0,
                synced_digest: None,
                authors,
                outside_saves: 0,
                subs: Vec::new(),
                watch: watch::WatchHub::default(),
                settings_subs: Vec::new(),
                handles: Handles::default(),
                roster: RosterHub::default(),
                disk: None,
                hash_key,
                aware: Aware::default(),
                verb_hint: None,
                grid_size: None,
                keyed_size: None,
                last_copy_cleanup_ms: None,
                copies_edited: HashMap::new(),
                carrier: None,
                pairing: None,
                view_carrier: None,
                view_cache: None,
                view_by_change: None,
                view_carrier_before: None,
                render_failed: std::cell::RefCell::new(None),
                render_reported: None,
                unrendered_reads: Vec::new(),
                grid_now: std::cell::RefCell::new(None),
                no_stack: false,
                unchecked: false,
                next_row_marks: Vec::new(),
                next_col_remap: false,
                next_note_rows: Vec::new(),
                next_refs_strict: false,
                next_turn: None,
                run_of: None,
                next_verb: None,
                next_cells: None,
                next_view: view_at::ViewWant::default(),
                #[cfg(feature = "conformance")]
                outside_without_identity: false,
                group_hint: None,
                opened_mem: None,
                file_cap: file_cap::FileCap::default(),
            }),
        })
    }

    /// Load a stored doc, on the engine its stamp names (`live/native.rs`). A doc whose engine
    /// switch wasn't verified (an abrupt stop between its commit and its check) is restored first,
    /// its edits since carried (`live/engine_switch.rs`): it is never served unverified.
    pub(crate) fn load(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        pack: Arc<dyn Pack>,
        store: Arc<DocStore>,
        doc_id: DocId,
        keys: &KeysSource,
    ) -> Result<Self> {
        engine_switch::restore_on_open(&host, &config, &pack, &store, doc_id, keys)?;
        Self::load_raw(host, config, pack, store, doc_id, keys)
    }

    /// [`Session::load`] as the store holds the doc, a switch not yet verified as it is: an
    /// engine switch's own checks and restore read the doc so.
    pub(crate) fn load_raw(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        pack: Arc<dyn Pack>,
        store: Arc<DocStore>,
        doc_id: DocId,
        keys: &KeysSource,
    ) -> Result<Self> {
        timed!(Load);
        // before any read: a commit that fails at the disk during the load leaves it behind
        let epoch = store.rollback_epoch();
        let schema = pack.schema();
        let meta = store.meta(doc_id)?;
        if meta.pack != schema.name {
            return Err(SessionError::PackMismatch {
                stored: meta.pack,
                pack: schema.name.to_owned(),
            });
        }
        let native::LoadedDoc {
            doc,
            version,
            log,
            state_bytes,
            authors,
        } = native::load_doc(&store, doc_id, &meta, schema, &config, keys)?;
        let now = host.now_ms();
        blob_refs::heal_at_load(&store, doc_id, &doc, pack.blob_ref_roots(), now)?;
        let init = Init {
            doc_id,
            meta,
            doc,
            version,
            log,
            state_bytes,
            authors,
            now,
            epoch,
        };
        Self::build(host, config, pack, store, init, keys)
    }

    /// Create a doc at `key` from file bytes, imported by [`IMPORT_PID`], with an import
    /// version, all in one store transaction, on `engine` (the native engine: its first
    /// engine records in that transaction too, under the keys the host gives for `key`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn import(
        host: Arc<dyn Host>,
        config: Arc<Config>,
        pack: Arc<dyn Pack>,
        store: Arc<DocStore>,
        key: DocKey,
        bytes: &[u8],
        keys: &KeysSource,
        engine: super::DocEngine,
    ) -> Result<Self> {
        // before any write: a commit that fails at the disk during the create leaves it behind
        let epoch = store.rollback_epoch();
        let schema = pack.schema();
        let structured = schema.roots.iter().any(|(_, k)| *k != Kind::Text);
        let content = pack.decode(bytes).map_err(SessionError::Declined)?;
        let ordered = ordered_roots(&schema, content.roots)?;
        // the engine is chosen here, once (a create): the native engine's doc starts cut, its
        // records in memory until the transaction below writes them with the doc
        #[cfg(feature = "native")]
        let (mut doc, native_base): (Doc, Option<(u64, DocId)>) = match engine {
            super::DocEngine::Native if !crate::beta_plant::planted("create-ignores-engine") => {
                // the doc's id first: the host's keys are derived from it
                let id = store.reserve_doc_id()?;
                let k = keys.keys_for(&schema, &store, &key, id)?;
                let (d, base) = Doc::new_native_detached(schema, k)?;
                (d, Some((base, id)))
            }
            _ => (Doc::new(schema)?, None),
        };
        #[cfg(not(feature = "native"))]
        let (mut doc, native_base): (Doc, Option<(u64, DocId)>) = {
            let (super::DocEngine::Standard, _) = (engine, keys);
            (Doc::new(schema)?, None)
        };
        doc.set_edit_check_every(config.edit_check_every);
        doc.set_edit_check_scale(config.edit_check_scale_units);
        doc.set_position_check_every(config.position_check_every);
        #[cfg(feature = "native")]
        doc.set_native_cut_cadence(config.native_cut_cadence);
        let client = mint_client_id();
        let edits = grid::import_edits(&ordered);
        // a native doc's live text fits its cap from the start (an empty doc's texts before)
        let empty: SharedTexts = texts_of(&doc, &schema)?;
        text_cap::check_text_cap(&doc, &empty, &edits)?;
        let made = doc.edit_made(client, &edits)?;
        let (made, firsts) = (made.edited, made.firsts);
        let update = made.update;
        // a structured import's ops, by key (its record and its element writes)
        let (elems, counts) = grid::elem_records(&made.applied, &edits, &grid::Befores::new());
        if structured {
            grid::check_import_size(&config, config.keyed_limit(&*pack), &schema, &ordered)?;
        }
        // each root's imported text: fresh elements from the import client's clocks, as the
        // engine applied them
        let firsts: Vec<Vec<u64>> = edits
            .iter()
            .zip(firsts)
            .filter(|(e, _)| matches!(e, Edit::Text { .. }))
            .map(|(_, f)| f)
            .collect();
        let now = host.now_ms();
        let (engine_name, engine_format) = native::stamp(native_base.is_some());
        let meta = DocMeta {
            key,
            pack: schema.name.to_owned(),
            engine: engine_name.to_owned(),
            engine_format,
            codec: content.codec.clone(),
            created_ms: now,
            synced_hash: None,
            synced_seq: 0,
            declined: None,
        };
        // a native doc's log row names its change by position (its content is the engine's
        // record): the import is the doc's last change
        #[cfg(feature = "native")]
        let native_at = match native_base {
            Some(_) => Some(doc.native_changes()?),
            None => None,
        };
        #[cfg(not(feature = "native"))]
        let native_at: Option<u64> = None;
        let entry = update.map(|u| LogEntry {
            author: IMPORT_PID.to_owned(),
            client,
            at_ms: now,
            via: "disk".to_owned(),
            body: match native_at {
                Some(at) => EntryBody::Native(crate::store::NativeRef { at }),
                None => EntryBody::Yrs(u),
            },
            on_behalf_of: None,
        });
        let version = Version {
            seq: 0,
            at_ms: now,
            reason: VersionReason::Import,
            name: None,
            authors: vec![IMPORT_PID.to_owned()],
            content: ordered.clone(),
            codec: structured.then(|| content.codec.clone()),
        };
        // the bytes are the file's: the doc as imported is what the file holds
        let hash_key = crate::store::fresh_key()?;
        // a native doc's disk replica is its texts (`live/native.rs`), never engine bytes
        let sync = SyncState {
            hash: file_hash(&hash_key, bytes),
            seq: 0,
            state: match native_base {
                Some(_) => text_replica::encode_texts(&texts_of(&doc, &schema)?),
                None => doc.encode_state()?,
            },
        };
        let change = NewChange {
            info: ChangeInfo {
                lines_added: ordered
                    .iter()
                    .filter_map(|(_, n)| n.as_text())
                    .map(|t| t.lines().count() as u64)
                    .sum(),
                elems: counts,
                author_kind: config
                    .record_author_kinds
                    .then_some(crate::store::AuthorKind::Import),
                ..ChangeInfo::new(ChangeKind::Import, IMPORT_PID, "disk", now)
            },
            record: RevertRecord {
                author: IMPORT_PID.to_owned(),
                on_behalf_of: None,
                at_ms: now,
                roots: ordered
                    .iter()
                    .filter_map(|(root, n)| Some((root, n.as_text()?)))
                    .filter(|(_, t)| !t.is_empty())
                    .zip(&firsts)
                    .map(|((root, t), first)| RecordRoot {
                        root: root.clone(),
                        empty_after: false,
                        hunks: vec![RecordHunk {
                            start: 0,
                            end: 0,
                            insert: (*t).to_owned(),
                            deleted: String::new(),
                            redacted: false,
                            roots: Some(HunkRoots {
                                inserted: root_runs(&Ids::fresh(
                                    doc.units(),
                                    t,
                                    ElemId::new(client, first.first().copied().unwrap_or(0)),
                                )),
                                deleted: Vec::new(),
                            }),
                        }],
                    })
                    .collect(),
                elems,
            },
            span: Some(ClockSpan {
                client,
                start: 0,
                end: doc.clock_of(client),
            }),
            provenance: Vec::new(),
            authored: None,
            row_marks: Vec::new(),
            col_remap: false,
            note_rows: Vec::new(),
            blob_refs: BlobRefScan::of(pack.blob_ref_roots()),
        };
        #[cfg(feature = "native")]
        let created = match native_base {
            Some((base, id)) => {
                let records = doc.native_first_records()?;
                let writer = doc.native_writer_config()?;
                let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
                let gens = doc.native_gens_key()?;
                let (doc_id, seq, _, gen) = store.create_imported_native(
                    &meta,
                    client,
                    IMPORT_PID,
                    entry.as_ref(),
                    &version,
                    Some((&sync, &hash_key)),
                    Some(&change),
                    &crate::store::NativeFirst {
                        id,
                        key: &gens,
                        records: &refs,
                        cut: doc.native_first_cut()?,
                        writer: &writer,
                        base,
                    },
                )?;
                doc.bind_native_store(store.clone(), doc_id, gen)?;
                Some((doc_id, seq))
            }
            None => None,
        };
        #[cfg(not(feature = "native"))]
        let created: Option<(DocId, Option<Seq>)> = None;
        let (doc_id, seq) = match created {
            Some(c) => c,
            None => {
                let (doc_id, seq, _) = store.create_imported_synced(
                    &meta,
                    client,
                    IMPORT_PID,
                    entry.as_ref(),
                    &version,
                    Some((&sync, &hash_key)),
                    Some(&change),
                )?;
                (doc_id, seq)
            }
        };
        // a pack that keeps a carrier renders the doc by splicing it into the bytes it was read
        // from, which give it back unchanged (the carrier's contract: an untouched doc writes
        // back byte for byte): the doc as imported is known to render as the file, and opening
        // it renders nothing to compare (`store::Rendered`; a fact not recorded costs one)
        if pack.wants_carrier() {
            let _ = store.set_rendered(
                doc_id,
                &crate::store::Rendered {
                    seq: seq.unwrap_or(0),
                    hash: sync.hash.clone(),
                    codec: content.codec.clone(),
                },
            );
        }
        let ub = entry.as_ref().map_or(0, |e| e.body.yrs_len());
        let mut authors = VecDeque::new();
        if let Some(s) = seq {
            authors.push_back((s, IMPORT_PID.to_owned()));
        }
        // a native doc keeps no kit bytes: its live text stands in for its size
        let state_bytes = match native_base {
            Some(_) => ordered
                .iter()
                .filter_map(|(_, n)| n.as_text())
                .map(|t| t.len() as u64)
                .sum(),
            None => ub,
        };
        let init = Init {
            doc_id,
            meta,
            doc,
            version: seq.unwrap_or(0),
            log: (u64::from(seq.is_some()), ub),
            state_bytes,
            authors,
            now,
            epoch,
        };
        Self::build(host, config, pack, store, init, keys)
    }

    // ----- plumbing -----

    fn lock(&self) -> Result<FairGuard<'_, State>> {
        Self::open_only(self.lock_any()?)
    }

    /// [`Session::lock`] for a call through `conn`: a person's waits in the prompt lane.
    fn lock_for(&self, conn: ConnId) -> Result<FairGuard<'_, State>> {
        Self::open_only(self.lock_any_for(conn)?)
    }

    /// A locked doc that is open and not waiting for its store's reopen, else the refusal.
    fn open_only(g: FairGuard<'_, State>) -> Result<FairGuard<'_, State>> {
        if let Some(e) = &g.closed {
            return Err(e.clone());
        }
        // grouped commits: a commit failed at the disk, and the doc holds changes the store
        // lost until the session manager's next tick or flush reloads it; nothing reads or
        // writes it meanwhile (`MPC-E526`, retry). That holds from the failure to the doc's own
        // reload: the store takes transactions again once it is reopened, before the manager
        // has reloaded every doc, so a doc loaded at an earlier rollback epoch is refused too
        // (`store/group.rs`). The plant `rollback-epoch-skipped` checks the reopen alone
        if let Some(s) = g.store.as_ref() {
            let behind = s.rollback_epoch() != g.store_epoch
                && !crate::beta_plant::planted("rollback-epoch-skipped");
            if s.rollback_pending() || behind {
                return Err(crate::store::StoreError::Recovering.into());
            }
        }
        Ok(g)
    }

    fn lock_any(&self) -> Result<FairGuard<'_, State>> {
        self.lock_any_in(crate::fair::current_lane())
    }

    /// The session lock in `lane` (`fair.rs`).
    fn lock_any_in(&self, lane: Lane) -> Result<FairGuard<'_, State>> {
        self.state
            .lock_in(lane)
            .map_err(|_| SessionError::Broken("session lock poisoned by a panic".into()))
    }

    /// [`Session::lock_any`] for a call through `conn`: a person's waits in the prompt lane.
    fn lock_any_for(&self, conn: ConnId) -> Result<FairGuard<'_, State>> {
        let prompt = self
            .prompt_conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&conn);
        let lane = if prompt { Lane::Prompt } else { Lane::Agent };
        self.lock_any_in(lane)
    }

    /// `conn` waits in the prompt lane when its participant is a person (`fair.rs`).
    fn set_lane(&self, conn: ConnId, kind: ParticipantKind) {
        let mut p = self
            .prompt_conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match kind {
            ParticipantKind::Person => p.insert(conn),
            _ => p.remove(&conn),
        };
    }

    /// Test builds: the lock's queue as it stands (held, waiting, handed, woken, prompt
    /// waiters; `fair.rs`).
    #[cfg(test)]
    pub(crate) fn lock_snapshot_for_tests(&self) -> (bool, usize, bool, bool, usize) {
        self.state.snapshot()
    }

    /// `conn` has left: its lane is dropped.
    fn drop_lane(&self, conn: ConnId) {
        self.prompt_conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&conn);
    }

    fn now(&self) -> u64 {
        let now = self.host.now_ms();
        self.last_used_ms.fetch_max(now, Ordering::Relaxed);
        now
    }

    fn store<'a>(&self, st: &'a State) -> Result<&'a Arc<DocStore>> {
        st.store.as_ref().ok_or(SessionError::Unloaded)
    }

    fn emit(&self, ev: AuditEvent) {
        self.host.on_event(&ev);
    }

    /// A doc this session edits through, with the configured runtime check.
    fn checked(&self, mut doc: Doc) -> Doc {
        doc.set_edit_check_every(self.config.edit_check_every);
        doc.set_edit_check_scale(self.config.edit_check_scale_units);
        doc.set_position_check_every(self.config.position_check_every);
        #[cfg(feature = "native")]
        doc.set_native_cut_cadence(self.config.native_cut_cadence);
        doc
    }

    /// Report what the engine's runtime check found in the live doc and the disk replica
    /// during change `change` (v0.9.3). Metadata only: no content.
    fn report_engine_checks(&self, st: &mut State, change: Seq) {
        let mut found = st.doc.take_engine_checks();
        // the session owns the texts (v0.24): the live doc's canary found one that isn't the
        // doc's. The edit was planned on the doc's own; the session takes the doc's texts back
        // (and builds its provenance again), so nothing serves the wrong one
        let stale = st.texts_owned
            && found
                .iter()
                .any(|f| matches!(f, crate::engine::EngineCheck::TextCache { .. }));
        if stale {
            if let Ok(t) = texts_of(&st.doc, &self.schema) {
                st.texts = t;
                st.prov = None;
            }
        }
        if let Some(r) = st.disk.as_mut().and_then(|d| d.replica.loaded()) {
            found.extend(r.take_engine_checks());
        }
        for f in found {
            self.emit(match f {
                crate::engine::EngineCheck::EditPath { client } => AuditEvent::EditPathMismatch {
                    key: st.key.clone(),
                    client,
                    change,
                },
                crate::engine::EngineCheck::TextCache { root } => AuditEvent::TextCacheMismatch {
                    key: st.key.clone(),
                    root: root.to_owned(),
                    change,
                },
                crate::engine::EngineCheck::Position {
                    root,
                    index,
                    marker,
                } => AuditEvent::PositionIndexMismatch {
                    key: st.key.clone(),
                    root,
                    index,
                    marker,
                    change,
                },
            });
        }
    }

    fn member(st: &State, conn: ConnId) -> Result<usize> {
        st.members
            .iter()
            .position(|m| m.conn == conn)
            .ok_or(SessionError::NotJoined { conn })
    }

    fn remove_member(&self, st: &mut State, i: usize, reason: LeaveReason) {
        self.remove_member_with(st, i, reason, false);
    }

    /// [`Self::remove_member`]; `stays_present`: the pid stays present through a connection
    /// about to join (a person-writer hand-over), so no participant `Left` is recorded. Its
    /// person-writer lease ends as the member's `lease.end` says (`live/writers.rs`).
    fn remove_member_with(
        &self,
        st: &mut State,
        i: usize,
        reason: LeaveReason,
        stays_present: bool,
    ) {
        let m = st.members.remove(i);
        self.drop_lane(m.conn);
        st.subs.retain(|(c, _, _)| *c != m.conn);
        st.watch.drop_conn(m.conn);
        st.roster.drop_conn(m.conn);
        st.settings_subs.retain(|(c, _)| *c != m.conn);
        self.conn_gone(st, m.pres.conn);
        self.lease_ended(st, m.client, m.lease);
        if !stays_present && !m.pres.watcher && !st.members.iter().any(|o| o.p.pid == m.pres.p.pid)
        {
            st.roster.record(
                RosterEvent::Left {
                    who: Who::of(&m.pres.p.pid),
                    reason,
                },
                self.config.roster_queue,
            );
        }
        self.emit(AuditEvent::Left {
            key: st.key.clone(),
            pid: m.pres.p.pid,
            conn: m.pres.conn,
            reason,
        });
    }

    /// Remove every connection of `pid`; returns how many.
    fn remove_pid(&self, st: &mut State, pid: &str, reason: LeaveReason) -> usize {
        let mut n = 0;
        while let Some(i) = st.members.iter().position(|m| m.p.pid == pid) {
            self.remove_member(st, i, reason);
            n += 1;
        }
        n
    }

    /// `pid` has `granted` from the host: when that includes edit, write the owner and kind rows
    /// of its own replicas and agent connections that don't have them yet (they joined
    /// read-only), except those watching past [`Config::participants_max`], which can't write
    /// until they are let in ([`Session::promote_watcher`]). Such a replica can write offline
    /// from now on, and a host may check the store for its owner when it comes back, before it
    /// has landed anything. An agent's ID recorded so is reused by its later connections
    /// ([`Config::reuse_agent_clients`]), as one recorded at a join with edit rights is; without
    /// the row, an agent whose every join is read-only would take a new ID per connection.
    fn keep_writer_rows(&self, st: &mut State, pid: &str, granted: Rights) -> Result<()> {
        if !granted.edit {
            return Ok(());
        }
        // the writers cap: a connection gaining edit rights needs room for its writer
        self.count_gains(st, pid)?;
        // a person-writer lease's row is written once its connection can write
        let leased: Vec<ClientId> = st
            .members
            .iter()
            .filter(|m| m.p.pid == pid && m.lease.is_some())
            .filter(|m| !m.writers_full && m.may_write())
            .map(|m| m.client)
            .collect();
        for c in leased {
            st.writers.writable(c);
        }
        let agents = !planted_no_agent_row_on_gain();
        for k in 0..st.members.len() {
            let m = &st.members[k];
            let agent = agents && m.p.kind == ParticipantKind::Agent;
            if (m.p.own_replica || agent)
                && !m.rows_kept
                && !m.writers_full
                && m.may_write()
                && m.p.pid == pid
            {
                let (client, own_replica) = (m.client, m.p.own_replica);
                self.store(st)?
                    .set_client_kind(self.doc_id, client, pid, own_replica)?;
                if !own_replica {
                    st.reusable_clients.insert(client);
                }
                if let Some(o) = st.owners.as_mut() {
                    o.insert(client, pid.to_owned());
                }
                st.members[k].rows_kept = true;
            }
        }
        Ok(())
    }

    /// Re-ask the host for the connection's pid's rights and admit the call, or refuse it
    /// (removing all of the pid's connections when read is gone).
    fn admit(
        &self,
        st: &mut State,
        conn: ConnId,
        need: Need,
        action: Action,
        now: u64,
    ) -> Result<usize> {
        self.roster_flush(st, now, false);
        let i = Self::member(st, conn)?;
        let watcher = st.members[i].watcher;
        let granted = self.host.rights(&st.members[i].p, &st.key);
        let rights = watched(granted, watcher);
        let pid = st.members[i].p.pid.clone();
        for m in st.members.iter_mut().filter(|m| m.p.pid == pid) {
            m.rights = rights;
        }
        self.keep_writer_rows(st, &pid, granted)?;
        if need == Need::Edit
            && st.members[i].writers_full
            && presence::refusal(rights, need).is_none()
        {
            // the doc is at its writers cap and this connection's writer isn't counted
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid: pid.clone(),
                action,
                need,
            });
            return Err(self.writers_full_error(st)?);
        }
        if let Some(n) = presence::refusal(rights, need) {
            if watcher && n != Need::Read {
                // past participants_max: read-only until the host promotes it
                self.emit(AuditEvent::Refused {
                    key: st.key.clone(),
                    pid: pid.clone(),
                    action,
                    need: n,
                });
                return Err(SessionError::Watching {
                    max: self.config.participants_max,
                });
            }
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid: pid.clone(),
                action,
                need: n,
            });
            if n == Need::Read {
                self.remove_pid(st, &pid, LeaveReason::RightsLost);
            }
            return Err(SessionError::Forbidden { need: n });
        }
        st.members[i].last_active_ms = now;
        Ok(i)
    }

    /// Admit an edit call: edit rights, not declined, under the pid's rate limit.
    fn admit_edit(&self, st: &mut State, conn: ConnId, action: Action, now: u64) -> Result<usize> {
        let i = self.admit(st, conn, Need::Edit, action, now)?;
        if let Some(reason) = &st.declined {
            return Err(SessionError::Declined(super::pack::Declined {
                code: "declined",
                message: reason.clone(),
            }));
        }
        let c = &self.config;
        let h = st.hist.entry(st.members[i].p.pid.clone()).or_default();
        let b = h
            .bucket
            .get_or_insert_with(|| Bucket::full(c.edit_burst, now));
        b.take(now, c.edit_rate_per_s, c.edit_burst)
            .map_err(|retry_after_ms| SessionError::RateLimited { retry_after_ms })?;
        Ok(i)
    }

    fn text_of<'a>(&self, st: &'a State, root: &str) -> Result<(usize, &'a str)> {
        let i = st
            .texts
            .iter()
            .position(|(r, _)| *r == root)
            .ok_or_else(|| crate::doc::DocError::NoRoot {
                schema: self.schema.name,
                root: root.to_owned(),
            })?;
        Ok((i, st.texts[i].1.as_str()))
    }

    // ----- presence -----

    /// Open a new connection for `p`. Needs read. Each connection gets its own client ID
    /// (fresh, random, recorded as `p.pid`'s), so one pid may hold several: two tabs, or a
    /// command-line call while a `watch` runs. Use this for anything with its own lifetime
    /// (a socket, a `watch`); use [`Session::join_shared`] for one-shot verbs.
    pub fn join(&self, p: Participant, stay: Stay) -> Result<Joined> {
        self.join_impl(p, stay, false, None, None, None)
    }

    /// Like [`Session::join`], and closes the connection of this doc that holds client ID
    /// `prev` (a reconnecting client's last one) when it is `p`'s pid's: as
    /// [`Session::leave`] closes it (its claims end, its caret goes, its subscriptions
    /// close), under the same lock as the join, so nothing reaches it between. The pid stays
    /// present throughout (no participant `Left`). `prev` held by no present connection, or
    /// by another pid's, is ignored: that connection is untouched and this is a plain join.
    /// [`Joined::replaced`] names the connection closed.
    pub fn join_replacing(&self, p: Participant, stay: Stay, prev: ClientId) -> Result<Joined> {
        self.join_impl(p, stay, false, Some(prev), None, None)
    }

    /// Like [`Session::join`], but reuses the pid's existing shared connection with the same
    /// `via`, if one is present (refreshing name, colour and kind; a hold is sticky). One-shot
    /// command-line verbs use this, so an agent running many verbs keeps one connection and
    /// one client ID instead of minting one per call (every client ID stays in the doc's
    /// state for good).
    pub fn join_shared(&self, p: Participant, stay: Stay) -> Result<Joined> {
        self.join_impl(p, stay, true, None, None, None)
    }

    /// [`Session::join`] with options (v0.10.1): a label for the connection
    /// ([`JoinOptions::label`](field@JoinOptions::label), carried on its roster
    /// [`super::Device`]), [`JoinOptions::shared`](field@JoinOptions::shared) for
    /// [`Session::join_shared`]'s reuse, and [`JoinOptions::prev`](field@JoinOptions::prev)
    /// for [`Session::join_replacing`]'s close of the reconnecting client's last connection.
    /// With [`Config::reuse_person_writers`], [`JoinOptions::device`] and
    /// [`JoinOptions::reclaim`] choose the connection's writer (v0.14.0).
    pub fn join_with(&self, p: Participant, stay: Stay, opts: &JoinOptions) -> Result<Joined> {
        let person = writers::PersonJoin::of(&self.config, opts);
        self.join_impl(p, stay, opts.shared, opts.prev, opts.label.clone(), person)
    }

    fn join_impl(
        &self,
        p: Participant,
        stay: Stay,
        shared: bool,
        prev: Option<ClientId>,
        label: Option<String>,
        person: Option<writers::PersonJoin<'_>>,
    ) -> Result<Joined> {
        timed!(Join);
        let label = super::participant::device_label(label.as_deref());
        presence::check_participant(&p)?;
        let now = self.now();
        let mut st = self.lock()?;
        let st = &mut *st;
        let rights = self.host.rights(&p, &st.key);
        if !rights.read {
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid: p.pid.clone(),
                action: Action::Join,
                need: Need::Read,
            });
            self.remove_pid(st, &p.pid, LeaveReason::RightsLost);
            return Err(SessionError::Forbidden { need: Need::Read });
        }
        for m in st.members.iter_mut().filter(|m| m.p.pid == p.pid) {
            m.rights = watched(rights, m.watcher);
        }
        self.keep_writer_rows(st, &p.pid, rights)?;
        if shared {
            if let Some(m) = st.members.iter_mut().find(|m| m.shares_with(&p)) {
                m.p = p;
                self.set_lane(m.pres.conn, m.p.kind);
                m.last_active_ms = now;
                if stay == Stay::Held {
                    m.stay = Stay::Held;
                }
                if label.is_some() {
                    m.label = label;
                }
                return Ok(Joined {
                    conn: m.pres.conn,
                    client: m.client,
                    wire_id: m.wire,
                    version: st.version,
                    replaced: None,
                    lease: m.lease.map(|l| WriterLease {
                        client: m.client,
                        token: l.token,
                    }),
                    kept: false,
                    prev_ended: None,
                    writers_full: m.writers_full,
                });
            }
        }
        // A new pid past participants_max watches (read-only, no presence detail); a pid
        // already here keeps what it is
        let here = |w: bool| {
            st.members
                .iter()
                .any(|m| m.p.pid == p.pid && m.watcher == w)
        };
        let watcher = here(true)
            || (!here(false) && Self::participant_count(st) >= self.config.participants_max);
        // a watcher can't write: its writer is neither counted nor recorded until it is let in
        // (`promote_watcher`), where the cap applies as to any rights gain
        let can_write = rights.edit && (!watcher || writers::planted_watcher_counts_writer());
        // the writers cap (`live/writers.rs`): a connection that could write needs room for a
        // writer the doc doesn't count yet
        let room = if can_write {
            self.writer_room(st)?
        } else {
            writers::Room::OPEN
        };
        let mut writers_full = false;
        // person-writer reuse (v0.14.0, `live/writers.rs`): a person's writer per device
        // a native doc's join with no host device key takes the store as its device
        // (`store/incarnation.rs`): its person's writer is reused across sessions on this
        // store, at once for a stateless join, after the park for any other
        #[cfg(feature = "native")]
        let store_key = match (&person, self.store(st)?.incarnation()) {
            (None, Some(inc)) if self.config.reuse_person_writers && st.doc.is_native() => {
                Some(crate::store::store_device_key(&inc.epoch))
            }
            _ => None,
        };
        #[cfg(feature = "native")]
        let person = person.or_else(|| {
            store_key.as_deref().map(|key| writers::PersonJoin {
                key,
                stateless: shared,
                reclaim: None,
                prev,
            })
        });
        let person = person.filter(|_| writers::takes_part(&p));
        let mut prev = prev;
        let mut handed_from = None;
        let mut lease = None;
        let (mut kept, mut prev_ended) = (false, None);
        let mut wire = None;
        let picked = match &person {
            Some(pj) => {
                // a bare `prev` closes nothing: the kit can't tell the old connection from a
                // sibling holding that writer now (a reclaim names its lease)
                prev = None;
                let tag = writers::device_tag(&st.hash_key, pj.key);
                let pick = self.pick_person_writer(st, &p, tag, pj.reclaim, now, room)?;
                writers_full = pick.full;
                if let Some(j) = pick.from {
                    // the hand-over: the holder goes first, under this lock, so no point has
                    // two connections on one writer, and nothing of its lease lands after
                    handed_from = Some(st.members[j].pres.conn);
                    if !writers::planted_handover_keeps_holder() {
                        if let Some(l) = st.members[j].lease.as_mut() {
                            l.end = writers::End::Handover;
                        }
                        self.remove_member_with(st, j, LeaveReason::Left, true);
                    }
                }
                let token = writers::new_token();
                wire = Some(self.wire_of(st, &pick, pj.reclaim, pj.prev, token)?);
                let writable = can_write && !pick.full;
                self.lease_writer(st, pick.client, &p.pid, tag, token, writable);
                lease = Some(writers::MemberLease {
                    token,
                    device: tag,
                    stateless: pj.stateless,
                    end: writers::End::Unclean,
                });
                (kept, prev_ended) = (pick.kept, pick.prev_ended);
                Some(pick.client)
            }
            None => None,
        };
        let reused = match picked {
            Some(c) => Some(c),
            None => self.reusable_client(st, &p)?,
        };
        let (client, rows_kept) = match reused {
            Some(c) => (c, picked.is_none()),
            None => {
                // no writer to reuse: a new one, unless the doc is at its cap (the connection
                // then reads only, under a writer the doc never holds)
                writers_full = room.full;
                let store = self.store(st)?;
                let c = fresh_client(store, self.doc_id, |c| Self::id_taken(st, c))?;
                // what the ID was minted for goes with its owner, so a later load knows: an
                // agent's that edits through the session alone may be reused, an own
                // replica's never (its replica may still write as it). Only for a participant
                // that can write: any other ID gets its owner row with its first change
                // (`DocStore::commit_changes`), so a join that never writes leaves no row
                let keep = can_write
                    && !writers_full
                    && (p.own_replica || p.kind == ParticipantKind::Agent);
                if keep {
                    store.set_client_kind(self.doc_id, c, &p.pid, p.own_replica)?;
                    if !p.own_replica {
                        st.reusable_clients.insert(c);
                    }
                    if let Some(o) = st.owners.as_mut() {
                        o.insert(c, p.pid.clone());
                    }
                }
                (c, keep)
            }
        };
        // a writer of one connection alone (no lease), and an agent's: its own id
        let wire = wire.unwrap_or(client);
        st.joins += 1;
        let mut pres = Presence::new(p, shared, watched(rights, watcher), stay, st.joins, now);
        pres.watcher = watcher;
        let conn = pres.conn;
        self.emit(AuditEvent::Joined {
            key: st.key.clone(),
            pid: pres.p.pid.clone(),
            conn,
            client,
        });
        if st.disk.is_some() {
            // a stat check on join (errors are reported as events)
            let _ = self.disk_check(st, now, false);
        }
        if !watcher && handed_from.is_none() && !st.members.iter().any(|m| m.p.pid == pres.p.pid) {
            st.roster.record(
                RosterEvent::Joined {
                    who: Who::of(&pres.p.pid),
                    participant: pres.p.clone(),
                    rights,
                },
                self.config.roster_queue,
            );
        }
        st.members.push(Member {
            pres,
            client,
            wire,
            cursor: None,
            view: None,
            view_ms: None,
            edited: None,
            grid: Default::default(),
            elem: Default::default(),
            label,
            rows_kept,
            lease,
            writers_full,
            counted: can_write && !writers_full,
        });
        self.set_lane(conn, st.members.last().expect("pushed above").p.kind);
        if can_write {
            self.note_writers(st);
        }
        // join_replacing: the pid's connection holding `prev` closes as `leave` closes it,
        // after the new one is in (the pid stays present: no participant Left)
        let pid = &st.members.last().expect("pushed above").p.pid;
        let replaced = prev
            .and_then(|c| {
                st.members
                    .iter()
                    .position(|m| m.wire == c && m.p.pid == *pid && m.pres.conn != conn)
            })
            .map(|i| {
                let old = st.members[i].pres.conn;
                self.remove_member(st, i, LeaveReason::Left);
                old
            })
            .or(handed_from);
        debug_assert!(
            writers::one_holder_each(st),
            "two present connections hold one writer"
        );
        self.roster_flush(st, now, false);
        Ok(Joined {
            conn,
            client,
            wire_id: wire,
            version: st.version,
            replaced,
            lease: lease.map(|l| WriterLease {
                client,
                token: l.token,
            }),
            kept,
            prev_ended,
            writers_full,
        })
    }

    /// A client ID agent `p` used before in this doc that no present connection holds
    /// (v0.9.7, [`Config::reuse_agent_clients`]): the lowest such, or `None` (mint one). The
    /// doc holds everything that client wrote (only this doc's sessions ever write as it,
    /// one connection at a time), so its edits continue its history: the one-writer
    /// invariant holds as for a fresh ID. Only an ID the store records as minted for an
    /// agent that edits through the session alone (`reusable_clients`), in this load or an
    /// earlier one: never an own replica's, whose replica may still write as it after the
    /// session unloads, nor one of unknown kind (an older kit's owner record).
    fn reusable_client(&self, st: &mut State, p: &Participant) -> Result<Option<ClientId>> {
        if !self.config.reuse_agent_clients || p.own_replica || p.kind != ParticipantKind::Agent {
            return Ok(None);
        }
        // the owners are read in one place (`owners`, shared with D1)
        self.owners(st)?;
        let owners = st.owners.as_ref().expect("built above");
        let held = |c: &ClientId| st.members.iter().any(|m| m.client == *c);
        Ok(owners
            .iter()
            .filter(|(c, owner)| {
                **owner == p.pid
                    && st.reusable_clients.contains(c)
                    && (!held(c) || planted_reuse_held())
            })
            .map(|(c, _)| *c)
            .min())
    }

    /// Close one connection now. Returns false when it wasn't present. The pid stays present
    /// while it has other connections; its undo history stays until the session unloads.
    pub fn leave(&self, conn: ConnId) -> Result<bool> {
        self.now();
        let mut st = self.lock_for(conn)?;
        match Self::member(&st, conn) {
            Ok(i) => {
                self.remove_member(&mut st, i, LeaveReason::Left);
                Ok(true)
            }
            Err(_) => Ok(false),
        }
    }

    /// Remove a participant on the host's say-so: every connection of `pid` closes, with its
    /// subscriptions. Returns how many connections closed.
    pub fn kick(&self, pid: &str) -> Result<usize> {
        let mut st = self.lock()?;
        Ok(self.remove_pid(&mut st, pid, LeaveReason::Kicked))
    }

    /// Keep a connection present (any call does this too). Needs read.
    pub fn touch(&self, conn: ConnId) -> Result<()> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit(&mut st, conn, Need::Read, Action::Touch, now)?;
        Ok(())
    }

    /// Set how long a connection stays without activity.
    pub fn set_stay(&self, conn: ConnId, stay: Stay) -> Result<()> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Touch, now)?;
        st.members[i].stay = stay;
        Ok(())
    }

    /// Whether this connection's view of the doc is visible (a tab in front). A participant
    /// shows as away when every one of their connections has been not visible for
    /// [`Config::away_after_ms`].
    pub fn set_visible(&self, conn: ConnId, visible: bool) -> Result<()> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::View, now)?;
        if !st.members[i].watcher {
            st.members[i].set_visible(visible, now);
        }
        Ok(())
    }

    /// Place this connection's caret or selection (`cursor --at L:C`). Needs edit; readers
    /// use [`Session::set_view`] instead. Returns the caret in byte offsets.
    pub fn set_cursor(&self, conn: ConnId, root: &str, anchor: At, head: At) -> Result<Cursor> {
        if matches!(anchor, At::Elem { .. }) || matches!(head, At::Elem { .. }) {
            return self.set_cursor_elem(conn, &anchor, &head);
        }
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Edit, Action::Cursor, now)?;
        let (_, text) = self.text_of(&st, root)?;
        let res = |a: At| {
            a.resolve(text)
                .ok_or_else(|| SessionError::BadPosition(format!("{a:?} is not in {root:?}")))
        };
        let c = Cursor {
            root: root.to_owned(),
            anchor: res(anchor)?,
            head: res(head)?,
        };
        let m = &mut st.members[i];
        m.cursor = Some(c.clone());
        m.last_cursor_ms = Some(now);
        Ok(c)
    }

    /// Set the lines this connection is looking at (`head`, `sed -n a,bp`, a scrolled tab).
    /// Needs read. `last` past the end is clamped; returns the range as stored.
    pub fn set_view(&self, conn: ConnId, range: LineRange) -> Result<LineRange> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::View, now)?;
        if self.is_grid() {
            // the rendered lines, as the rows on them
            if range.first == 0 || range.first > range.last {
                return Err(SessionError::BadPosition(format!(
                    "lines {}..{}",
                    range.first, range.last
                )));
            }
            self.set_grid_view(&mut st, i, range.first, range.last, now)
                .ok_or_else(|| {
                    SessionError::BadPosition(format!(
                        "lines {}..{} hold no row of the table",
                        range.first, range.last
                    ))
                })?;
            return Ok(range);
        }
        let (_, text) = self.text_of(&st, &range.root)?;
        let count = position::line_count(text);
        if range.first == 0 || range.first > range.last || range.first > count {
            return Err(SessionError::BadPosition(format!(
                "lines {}..{} of a {count}-line text",
                range.first, range.last
            )));
        }
        let last = range.last.min(count);
        let s = position::line_start(text, range.first).expect("line checked");
        let e = position::line_end_from(
            text,
            position::line_start(text, last).expect("line checked"),
        );
        // a watcher shows no presence: its view is not kept
        if !st.members[i].watcher {
            st.members[i].view = Some((range.root.clone(), s, e));
            st.members[i].view_ms = Some(now);
        }
        Ok(LineRange { last, ..range })
    }

    /// Who is here: one entry per participant (pid), editors first, then viewers, then away;
    /// in order of first join within each. Needs read.
    pub fn roster(&self, conn: ConnId) -> Result<Vec<RosterEntry>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Roster, now)?;
        self.expire_claims(&mut st, now);
        let rows: Vec<RosterEntry> = self
            .roster_rows(&st, now)?
            .into_iter()
            .map(|r| r.entry)
            .collect();
        Ok(match Self::app_viewer(&st, i) {
            Some(v) => {
                let mut lens = st.handles.lens(&v);
                rows.into_iter().map(|e| lens.entry(e)).collect()
            }
            None => rows,
        })
    }

    /// The roster rows from presence now (claims already expired), in roster order, each with
    /// its participant's rights: what [`Session::roster`] returns and the roster push reads.
    fn roster_rows(&self, st: &State, now: u64) -> Result<Vec<roster::Row>> {
        let mut rows = presence::fold_roster(&st.members, now, &self.config, |_| false);
        if self.is_grid() {
            let g = self.grid_now_cached(st)?;
            for (conns, entry, _) in &mut rows {
                self.grid_roster(st, &g, conns, entry, now);
            }
        } else {
            self.text_roster(st, &mut rows, now);
        }
        for (conns, entry, _) in &mut rows {
            elem_presence::fold(conns, entry);
            elem_presence::address_entry(&*self.pack, entry);
        }
        let rows = rows
            .into_iter()
            .map(|(conns, entry, joined)| (conns[0].rights, entry, joined))
            .collect();
        Ok(presence::sort_roster_with(rows)
            .into_iter()
            .map(|(rights, entry)| roster::Row { entry, rights })
            .collect())
    }

    /// The text doc's carets, views, last edits and claims on the roster rows.
    fn text_roster(&self, st: &State, rows: &mut [presence::Folded<'_, Member>], now: u64) {
        let text = |root: &str| {
            st.texts
                .iter()
                .find(|(r, _)| *r == root)
                .map(|(_, t)| t.as_str())
        };
        let caret = |m: &Member| {
            let cur = m.cursor.as_ref()?;
            let t = text(&cur.root)?;
            Some(CursorAt {
                cursor: cur.clone(),
                anchor: position::line_col(t, cur.anchor)?,
                head: position::line_col(t, cur.head)?,
            })
        };
        for (conns, entry, _) in rows.iter_mut() {
            entry.cursor = conns.iter().find_map(|m| caret(m));
            // every connection, in join order, each with its own caret (v0.10.1)
            let mut devices: Vec<&Member> = conns.clone();
            devices.sort_by_key(|m| m.joined);
            entry.devices = devices
                .into_iter()
                .map(|m| super::participant::Device {
                    client: m.wire,
                    cursor: caret(m),
                    label: m.label.clone(),
                    selection: None,
                    pointer: None,
                    viewport: None,
                    focus: None,
                    range: None,
                    cells: None,
                    view_address: None,
                    time: None,
                })
                .collect();
            // the planted fault (test-only): every connection shows the most active one's caret
            #[cfg(feature = "planted-device-bugs")]
            for d in &mut entry.devices {
                d.cursor = entry.cursor.clone();
            }
            entry.view = conns.iter().find_map(|m| {
                let (root, s, e) = m.view.as_ref()?;
                let t = text(root)?;
                Some(LineRange {
                    root: root.clone(),
                    first: position::line_of(t, *s),
                    last: position::line_of(t, *e),
                })
            });
            entry.last_edit = conns.iter().find_map(|m| {
                let (root, s, e) = m.edited.as_ref()?;
                awareness::edit_span_lines(root, text(root)?, *s, *e)
            });
            entry.claims = st
                .aware
                .claims
                .iter()
                .filter(|c| c.pid == entry.participant.pid)
                .filter_map(|c| {
                    if c.elems.is_some() {
                        return Some(self.elem_claim_info(st, c, now));
                    }
                    if c.cells.is_some() {
                        return Some(self.cell_claim_info(st, c, now));
                    }
                    Some(c.info(text(&c.root)?, now))
                })
                .collect();
        }
    }

    /// Push this doc's roster to `conn` from now on: a full [`RosterEvent::Snapshot`] first,
    /// then deltas (joins, leaves, rights, role, away and back, carets, claim starts and ends,
    /// heads-up notes), coalesced over [`Config::roster_interval_ms`]. Needs read; closes when
    /// the connection leaves, or its participant is kicked or loses read; drop the receiver
    /// to unsubscribe.
    ///
    /// Deliveries happen when the host drives them: [`SessionManager::flush_rosters`] (or
    /// `tick`, or [`Session::flush_roster`]) at least every `roster_interval_ms`; any call on
    /// the doc also delivers what is due. A receiver that falls [`Config::roster_queue`]
    /// events behind gets a fresh `Snapshot` once it has room, instead of what it missed.
    ///
    /// [`SessionManager::flush_rosters`]: super::SessionManager::flush_rosters
    pub fn subscribe_roster(&self, conn: ConnId) -> Result<Receiver<RosterEvent>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Subscribe, now)?;
        let app = Self::app_viewer(&st, i);
        // the others get what is pending first, so the new subscriber starts where they are
        self.roster_flush(&mut st, now, true);
        self.expire_claims(&mut st, now);
        let rows = self.roster_rows(&st, now)?;
        let (tx, rx) = sync_channel(self.config.roster_queue.max(1));
        let version = st.version;
        let watching = Self::watching_count(&st);
        let st = &mut *st;
        // a grid doc's waiting notes are read from the store once (a text doc's are in memory)
        let _ = self.load_notes(st, now);
        let pid = st.members[i].p.pid.clone();
        let overwritten = self
            .waiting_for_subscribers(st, now)
            .remove(&pid)
            .unwrap_or_default();
        st.roster.subscribe(
            conn,
            pid,
            overwritten,
            app,
            tx,
            now,
            version,
            rows,
            watching,
            &mut st.handles,
        );
        Ok(rx)
    }

    /// Deliver this doc's roster events if [`Config::roster_interval_ms`] has passed since
    /// the last delivery ([`SessionManager::flush_rosters`] does this for every loaded doc).
    ///
    /// [`SessionManager::flush_rosters`]: super::SessionManager::flush_rosters
    pub fn flush_roster(&self) -> Result<()> {
        // the host's clock, not `now()`: a delivery is not a use (an idle doc still unloads)
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.roster_flush(&mut st, now, false);
        Ok(())
    }

    /// Whether this connection is in this doc.
    pub(crate) fn has_conn(&self, conn: ConnId) -> bool {
        self.lock_for(conn)
            .is_ok_and(|st| st.members.iter().any(|m| m.conn == conn))
    }

    /// Deliver the roster's pending events and presence changes when due (or now, `force`).
    fn roster_flush(&self, st: &mut State, now: u64, force: bool) {
        if st.roster.is_empty() || !(force || st.roster.due(now, self.config.roster_interval_ms)) {
            return;
        }
        self.expire_claims(st, now);
        // a grid doc whose table can't be read now: nothing is told until it can be
        let Ok(rows) = self.roster_rows(st, now) else {
            return;
        };
        let version = st.version;
        let watching = Self::watching_count(st);
        // an author who can't read the doc now gets nothing: no event, no count. The note stays
        // waiting, and is delivered if they can read again (both kinds; a text doc's reader
        // without history gets no version)
        self.notes_at_flush(st);
        let waiting = if st.roster.owes_snapshot() && !st.aware.pending.is_empty() {
            self.waiting_for_subscribers(st, now)
        } else {
            HashMap::new()
        };
        st.roster
            .flush(now, version, rows, watching, &mut st.handles, &waiting);
    }

    /// Let the earliest watcher in, when a slot is free: a participant left since it
    /// joined past [`Config::participants_max`]. **Only on the host's say-so**: a slot that
    /// frees never promotes anyone by itself. Its connections get presence, and their rights
    /// are the host's again from the next call. Returns the pid let in, or `None` (no slot
    /// free, or nobody watching).
    pub fn promote_watcher(&self) -> Result<Option<String>> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        if Self::participant_count(st) >= self.config.participants_max {
            return Ok(None);
        }
        // members are in join order: the first watcher joined earliest
        let Some(pid) = st
            .members
            .iter()
            .find(|m| m.watcher)
            .map(|m| m.p.pid.clone())
        else {
            return Ok(None);
        };
        let k = st
            .members
            .iter()
            .position(|m| m.p.pid == pid)
            .expect("found");
        let rights = self.host.rights(&st.members[k].p, &st.key);
        for m in st.members.iter_mut().filter(|m| m.p.pid == pid) {
            m.watcher = false;
            m.rights = rights;
        }
        self.keep_writer_rows(st, &pid, rights)?;
        st.roster.record(
            RosterEvent::Joined {
                who: Who::of(&pid),
                participant: st.members[k].p.clone(),
                rights,
            },
            self.config.roster_queue,
        );
        self.roster_flush(st, now, false);
        Ok(Some(pid))
    }

    /// How many participants are watching past [`Config::participants_max`]: the
    /// roster's `watching: N`. Needs read.
    pub fn watching(&self, conn: ConnId) -> Result<usize> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit(&mut st, conn, Need::Read, Action::Roster, now)?;
        Ok(Self::watching_count(&st))
    }

    /// Close connections without a hold that have been idle past [`Config::idle_leave_ms`],
    /// and drop expired read bases. Driven by the host's clock. Returns the connections
    /// that left, with their pids.
    pub fn expire_idle(&self) -> Result<Vec<(ConnId, String)>> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.prune_read_bases(&mut st, now);
        self.expire_claims(&mut st, now);
        let c = &self.config;
        st.aware
            .prune_noted(now, c.note_repeat_ms, c.note_interval_ms);
        let mut gone = Vec::new();
        let mut i = 0;
        while i < st.members.len() {
            let m = &st.members[i];
            // a connection holding or waiting for a live claim stays (bounded by its TTL)
            if m.is_idle(now, &self.config) && !Self::in_claims(&st, m.conn) {
                gone.push((m.conn, m.p.pid.clone()));
                self.remove_member(&mut st, i, LeaveReason::Idle);
            } else {
                i += 1;
            }
        }
        self.roster_flush(&mut st, now, false);
        // forget full rate buckets of absent participants with no history; a purge notice
        // still owed is history (U19: said on the holder's next undo or redo, present or not)
        let c = &self.config;
        let present: Vec<String> = st.members.iter().map(|m| m.p.pid.clone()).collect();
        st.hist.retain(|pid, h| {
            present.contains(pid)
                || !h.undo.is_empty()
                || !h.redo.is_empty()
                || h.cleared
                || h.last_read.is_some()
                || !h
                    .bucket
                    .as_ref()
                    .map_or(true, |b| b.is_full(now, c.edit_rate_per_s, c.edit_burst))
        });
        Ok(gone)
    }

    /// Re-resolve every participant's rights (the host's periodic re-check), once per pid.
    /// Participants who lost read are removed with all their connections. Returns the pids
    /// whose rights changed.
    pub fn recheck_rights(&self) -> Result<Vec<RightsChange>> {
        let mut st = self.lock()?;
        let st = &mut *st;
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        let mut i = 0;
        while i < st.members.len() {
            let pid = st.members[i].p.pid.clone();
            if seen.contains(&pid) {
                i += 1;
                continue;
            }
            seen.push(pid.clone());
            let r = self.host.rights(&st.members[i].p, &st.key);
            if r != st.members[i].rights {
                out.push(RightsChange {
                    pid: pid.clone(),
                    rights: r,
                });
            }
            for m in st.members.iter_mut().filter(|m| m.p.pid == pid) {
                m.rights = r;
            }
            self.keep_writer_rows(st, &pid, r)?;
            if !r.read {
                self.remove_pid(st, &pid, LeaveReason::RightsLost);
            } else {
                i += 1;
            }
        }
        let now = self.host.now_ms();
        self.roster_flush(st, now, false);
        Ok(out)
    }

    /// Receive every change from now on (`watch`, `tail -f`). Needs read; closes when the
    /// connection leaves, or its participant is kicked or loses read.
    ///
    /// The queue holds [`Config::subscriber_queue`] events. A subscriber that falls that far
    /// behind is cut off: it drains what was queued, then sees the channel disconnected, and
    /// should re-read and subscribe again. Versions are consecutive, so a gap is visible.
    pub fn subscribe(&self, conn: ConnId) -> Result<Receiver<ChangeEvent>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Subscribe, now)?;
        let (tx, rx) = sync_channel(self.config.subscriber_queue.max(1));
        let app = Self::app_viewer(&st, i);
        st.subs.push((conn, app, tx));
        Ok(rx)
    }

    /// Outside saves that change only the file's codec settings ([`SettingsChanged`]):
    /// their own subscription, beside [`Session::subscribe`]'s changes, since they change
    /// neither the content nor the version. Needs read. A full or dropped receiver is cut off.
    pub fn subscribe_settings(&self, conn: ConnId) -> Result<Receiver<SettingsChanged>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit(&mut st, conn, Need::Read, Action::Subscribe, now)?;
        let (tx, rx) = sync_channel(self.config.subscriber_queue.max(1));
        st.settings_subs.push((conn, tx));
        Ok(rx)
    }

    // ----- reading -----

    /// The doc as the file would hold it now. Needs read. Records this version as a valid
    /// `write --base` for a while ([`Config::read_bases_max`], `read_base_ttl_ms`,
    /// `read_bases_max_bytes`).
    ///
    /// "Contributors since last read" is per participant (pid), across their connections.
    pub fn read(&self, conn: ConnId) -> Result<ReadResult> {
        let out = self.read_inner(conn);
        self.for_viewer(conn, out, |l, mut r| {
            r.contributors_since_last_read = std::mem::take(&mut r.contributors_since_last_read)
                .into_iter()
                .map(|p| l.pid(&p))
                .collect();
            r
        })
    }

    fn read_inner(&self, conn: ConnId) -> Result<ReadResult> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Read, now)?;
        self.read_locked(&mut st, i, now)
    }

    /// [`Session::read`], then `f` on `root`'s text under the same lock (the tools' read
    /// verbs). `f` returns its result and the lines it showed (1-based, inclusive): `view`
    /// becomes the connection's viewing range; `touched` (the lines the call looked
    /// at) gets the heads-up notes, the activity row, and, with `for_edit: Some(ttl)`, an
    /// implicit claim. Like `edit_with`'s `f`, it must be bounded and must not call back
    /// into the kit; a panic is passed on after the lock is released. With `ids` on a grid,
    /// `f` also gets the rendering's line → row map, taken under the same lock (`--ids`);
    /// otherwise `None`.
    pub(crate) fn read_with<R>(
        &self,
        conn: ConnId,
        root: &str,
        verb: &str,
        for_edit: Option<Option<u64>>,
        ids: bool,
        f: impl FnOnce(&ReadResult, &str, Option<&crate::table::LineMap>) -> (R, Shown),
    ) -> Result<(ReadResult, R, Notes, Option<awareness::ForEdit>)> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Read, now)?;
        if self.is_grid() {
            // a grid's read verbs see its rendered file (CSV contract §3.2)
            return match self.read_grid_with(&mut st, i, verb, for_edit, ids, now, f)? {
                Ok(out) => Ok(out),
                Err(payload) => {
                    drop(st);
                    resume_unwind(payload);
                }
            };
        }
        self.text_of(&st, root)?;
        let read = self.read_unmarked(&st, i)?;
        let (
            r,
            Shown {
                view,
                touched,
                refused,
            },
        ) = {
            let text = self.text_of(&st, root)?.1;
            match catch_unwind(AssertUnwindSafe(|| f(&read, text, None))) {
                Ok(r) => r,
                Err(payload) => {
                    drop(st);
                    resume_unwind(payload);
                }
            }
        };
        if refused_read(refused) {
            return Ok((read, r, Notes::default(), None));
        }
        self.mark_read(&mut st, i, read.version, now);
        if let Some((first, last)) = view {
            let text = self.text_of(&st, root)?.1;
            let count = position::line_count(text);
            if first >= 1 && first <= last && first <= count {
                let s = position::line_start(text, first).expect("line checked");
                let e = position::line_end_from(
                    text,
                    position::line_start(text, last.min(count)).expect("line checked"),
                );
                st.members[i].view = Some((root.to_owned(), s, e));
                st.members[i].view_ms = Some(now);
            }
        }
        let st = &mut *st;
        self.expire_claims(st, now);
        let for_edit =
            for_edit.map(|ttl| self.for_edit_claim(st, i, root, touched, ttl, verb, now));
        let notes = self.notes_for(st, i, root, touched, now);
        let lines = touched.map(|(first, last)| LineRange {
            root: root.to_owned(),
            first,
            last,
        });
        self.log_activity(st, i, ActivityKind::Read, verb, lines, now, None);
        Ok((read, r, notes, for_edit))
    }

    /// [`Session::read`] under the lock: the doc, with the synced bytes and the failure when
    /// the file can't be rendered (`live/render_net.rs`), which makes its version no base for
    /// a whole-file write.
    fn read_locked(&self, st: &mut State, i: usize, now: u64) -> Result<ReadResult> {
        let read = self.read_or_synced(st, i)?;
        if read.render_failed.is_some() {
            Self::note_unrendered_read(st, read.version);
        }
        self.mark_read(st, i, read.version, now);
        Ok(read)
    }

    /// The doc as a read of the file gives it, and who changed it since the caller last read:
    /// the kit's text read verbs and a table's read verbs, which print and take positions in
    /// the rendered file, so a file that can't be rendered fails them (the pack's error), as
    /// it always did. Nothing moves until [`Session::mark_read`], so a verb that then fails
    /// leaves no trace.
    fn read_unmarked(&self, st: &State, i: usize) -> Result<ReadResult> {
        let mut read = self.read_or_synced(st, i)?;
        if let Some(e) = read.render_failed.take() {
            return Err(e);
        }
        Ok(read)
    }

    /// A read's version and who changed the doc since the caller last read, without the doc's
    /// content or file bytes: what a structured read verb needs (it reads the keyed state, and
    /// never renders the file). O(authors kept).
    fn read_head(st: &State, i: usize) -> ReadHead {
        let pid = st.members[i].p.pid.as_str();
        let since = st.hist.get(pid).and_then(|h| h.last_read);
        let mut contributors: Vec<String> = Vec::new();
        for (s, a) in &st.authors {
            if since.map_or(true, |v| *s > v)
                && a != pid
                && a != IMPORT_PID
                && !contributors.contains(a)
            {
                contributors.push(a.clone());
            }
        }
        ReadHead {
            version: st.version,
            contributors_since_last_read: contributors,
            render_failed: Self::render_failure(st),
        }
    }

    /// The caller has read the doc at `version`: the next read counts from here, and `version`
    /// can be a base.
    fn mark_read(&self, st: &mut State, i: usize, version: Seq, now: u64) {
        let pid = st.members[i].p.pid.clone();
        st.hist.entry(pid).or_default().last_read = Some(version);
        self.record_read_base(st, now);
    }

    fn record_read_base(&self, st: &mut State, now: u64) {
        let c = &self.config;
        if let Some(last) = st.read_bases.back_mut() {
            if last.version == st.version {
                last.at_ms = now;
                return;
            }
        }
        prof!("read.read_base");
        // a table's base is its keyed state (deleted rows where they sit); a keyed doc's is
        // its version alone, rebuilt from the live view and the journal when a verb needs it
        // (counted as the view's size, as when it was a copy)
        let (view, check, view_bytes) = match (self.structured, self.keeps_view()) {
            (true, true) => match self.live_view_bytes(st) {
                Ok(n) => {
                    let check = match keyed_view::checks_on() {
                        true => self.live_state(st).ok(),
                        false => None,
                    };
                    (None, check, n)
                }
                Err(_) => return,
            },
            (true, false) => match st.doc.keyed_state() {
                Ok(k) => {
                    let v = View::new(k);
                    let n = v.bytes();
                    (Some(Arc::new(v)), None, n)
                }
                Err(_) => return,
            },
            (false, _) => (None, None, 0),
        };
        let bytes: usize = st.texts.iter().map(|(_, t)| t.len()).sum::<usize>() + view_bytes;
        if bytes > c.read_bases_max_bytes || c.read_bases_max == 0 {
            return;
        }
        st.read_bases.push_back(ReadBase {
            version: st.version,
            at_ms: now,
            texts: st.texts.clone(),
            view,
            check,
            bytes,
        });
        st.read_base_bytes += bytes;
        while st.read_bases.len() > c.read_bases_max
            || st.read_base_bytes + st.journal_bytes > c.read_bases_max_bytes
        {
            let old = st.read_bases.pop_front().expect("non-empty");
            st.read_base_bytes -= old.bytes;
            if st.read_bases.is_empty() {
                break;
            }
        }
        self.prune_read_bases(st, now);
    }

    fn prune_read_bases(&self, st: &mut State, now: u64) {
        let ttl = self.config.read_base_ttl_ms;
        while st
            .read_bases
            .front()
            .is_some_and(|b| now.saturating_sub(b.at_ms) > ttl)
        {
            let old = st.read_bases.pop_front().expect("non-empty");
            st.read_base_bytes -= old.bytes;
        }
        if self.keeps_view() {
            Self::prune_journal(st);
        }
    }

    /// Text of `root` at version `base`: live, a cached read, or a stored version.
    fn base_text(&self, st: &mut State, root: &str, base: Seq, now: u64) -> Result<Option<String>> {
        if base == st.version {
            return Ok(Some(self.text_of(st, root)?.1.to_owned()));
        }
        // grouped commits: a version a group the store lost had is no base
        // (`store/seq_floor.rs`)
        if let Ok(store) = self.store(st) {
            if store.lost_seq(self.doc_id, base)? {
                return Ok(None);
            }
        }
        self.prune_read_bases(st, now);
        if let Some(b) = st.read_bases.iter().find(|b| b.version == base) {
            return Ok(b
                .texts
                .iter()
                .find(|(r, _)| *r == root)
                .map(|(_, t)| t.as_str().to_owned()));
        }
        let store = self.store(st)?;
        // a version a purge cut spans from is no merge base: its text isn't what was read
        let Some(vid) = store
            .version_infos(self.doc_id)?
            .into_iter()
            .find(|v| v.seq == base && v.redacted.is_empty())
            .map(|v| v.id)
        else {
            return Ok(None);
        };
        Ok(store
            .version(self.doc_id, vid)?
            .content
            .into_iter()
            .find(|(r, _)| r == root)
            .and_then(|(_, n)| n.into_text()))
    }

    /// Version, participants, log size, memory estimate, declined reason. Metadata only.
    pub fn status(&self) -> Result<Status> {
        let st = self.lock()?;
        Ok(Status {
            key: st.key.clone(),
            version: st.version,
            participants: presence::participants(&st.members),
            connections: st.members.len(),
            log_entries: st.log_entries,
            estimated_bytes: self.estimate(&st),
            declined: st.declined.clone(),
            disk: Self::disk_state(&st),
        })
    }

    /// The doc's current key (it changes with [`super::SessionManager::rekey`]).
    pub fn key(&self) -> Result<DocKey> {
        Ok(self.lock()?.key.clone())
    }

    // ----- editing -----

    /// Apply `edits` (hunks in byte offsets of the live text) through `conn`, as one atomic
    /// change. Needs edit (re-checked now). Inserted text is normalised by the pack. The
    /// change is durable in the store before this returns. Each root may appear once.
    ///
    /// Hunks are positional, so they are only right against the version they were computed
    /// on: pass that version as `if_version`, and a doc that has moved since gives
    /// [`SessionError::Stale`] with nothing applied (re-read and recompute, or use
    /// [`Session::edit_with`]).
    pub fn edit(
        &self,
        conn: ConnId,
        edits: Vec<Edit>,
        if_version: Option<Seq>,
    ) -> Result<EditResult> {
        prof!("session.edit");
        if edits.iter().any(|e| !matches!(e, Edit::Text { .. })) {
            // structured edits carry their guards (an agent's base, the size limits)
            let opts = EditOptions {
                if_version,
                ..EditOptions::default()
            };
            return self.edit_ops(conn, edits, &opts);
        }
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit_edit(&mut st, conn, Action::Edit, now)?;
        Self::check_version(&st, if_version)?;
        self.check_backlog(&st, i)?;
        let edits = self.normalize(edits)?;
        self.commit_edit(&mut st, i, edits, ChangeKind::Edit, None, now, Vec::new())
    }

    /// Read live, compute, apply, atomically: run `f` on the live text of `root` under the
    /// session lock, then apply its result through a minimal diff as one change (`None` when
    /// it changes nothing). Needs edit. This is how edit verbs run (`sed -i`, `patch`,
    /// `insert`, `replace-section`): nothing can change between the read and the write.
    ///
    /// `f` runs with the session locked: it must be bounded (no I/O, bounded regexes) and
    /// must not call back into the kit. An error from `f` is returned as
    /// [`EditWithError::Compute`] with nothing applied. A panic in `f` is passed on to the
    /// caller after the lock is released (the session stays usable).
    pub fn edit_with<E>(
        &self,
        conn: ConnId,
        root: &str,
        f: impl FnOnce(&str) -> std::result::Result<String, E>,
    ) -> std::result::Result<Option<EditResult>, EditWithError<E>> {
        self.edit_with_policy(conn, root, ClaimPolicy::Ignore, f)
    }

    /// [`Session::edit_with`] under the host's claim `policy` (amendment 13): with
    /// [`ClaimPolicy::Respect`], an agent's edit touching another participant's live claim
    /// is refused with [`SessionError::Claimed`] (exit 5) and nothing applies. A person is
    /// never refused. `edit_with` is this with [`ClaimPolicy::Ignore`].
    pub fn edit_with_policy<E>(
        &self,
        conn: ConnId,
        root: &str,
        policy: ClaimPolicy,
        f: impl FnOnce(&str) -> std::result::Result<String, E>,
    ) -> std::result::Result<Option<EditResult>, EditWithError<E>> {
        self.edit_with_impl(
            conn, root, policy, None, None, None, None, None, None, false, f,
        )
        .map(|(r, _)| r)
    }

    /// [`Session::edit_with`] with the host's [`EditOptions`]: the claim policy (as
    /// [`Session::edit_with_policy`]) and a version guard (as [`Session::edit`]'s
    /// `if_version` and the edit verbs' `--if-version`, amendment 14). Both are checked
    /// under the session lock, in the edit's critical section, as `run_tool_with` checks
    /// them for edit verbs: nothing can land between the checks and the apply, so a host
    /// needs no text comparison of its own. Order: admission, then the version
    /// ([`SessionError::Stale`], nothing applied), the approvals backlog, `f`, the claims
    /// ([`SessionError::Claimed`]).
    ///
    /// Whole-text replacement under a guard is `edit_with_options(conn, root, &opts, |_|
    /// Ok::<_, Infallible>(new_text))`.
    pub fn edit_with_options<E>(
        &self,
        conn: ConnId,
        root: &str,
        opts: &EditOptions,
        f: impl FnOnce(&str) -> std::result::Result<String, E>,
    ) -> std::result::Result<Option<EditResult>, EditWithError<E>> {
        self.edit_with_impl(
            conn,
            root,
            opts.policy,
            opts.if_version,
            None,
            opts.group,
            opts.turn,
            opts.verb,
            None,
            opts.view,
            f,
        )
        .map(|(r, _)| r)
    }

    /// `if_version: Some(V)` and the doc is not at V: [`SessionError::Stale`]. Called with
    /// the session locked, right after admission, so nothing can move the doc between this
    /// check and the apply; and before every other refusal (backlog, the computation's own
    /// "no", claims).
    fn check_version(st: &State, if_version: Option<Seq>) -> Result<()> {
        match if_version {
            Some(expected) if expected != st.version => Err(SessionError::Stale {
                expected,
                actual: st.version,
            }),
            _ => Ok(()),
        }
    }

    /// `edit_with` with a policy, an `if_version` guard (as [`Session::edit`]'s, amendment
    /// 14: `run_tool`'s `--if-version`), the verb for the activity ring, a person's undo
    /// group token ([`EditOptions::group`]), the host-given turn, the pack verb's id (a pack's
    /// own text verb: [`ChangeInfo::verb`]), and the heads-up notes on the lines it changed.
    /// `base`: set to the version `f` computes on (for a call's result).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn edit_with_impl<E>(
        &self,
        conn: ConnId,
        root: &str,
        policy: ClaimPolicy,
        if_version: Option<Seq>,
        verb: Option<&str>,
        group: Option<u64>,
        turn: Option<Turn>,
        pack_verb: Option<&'static str>,
        base: Option<&mut Option<Seq>>,
        view: bool,
        f: impl FnOnce(&str) -> std::result::Result<String, E>,
    ) -> std::result::Result<(Option<EditResult>, Notes), EditWithError<E>> {
        prof!("session.edit_with");
        let want_view = view_at::ViewWant {
            result: view || base.is_some(),
            verb: verb.is_some(),
        };
        let now = self.now();
        let mut st = {
            prof!("session.lock");
            self.lock_for(conn)?
        };
        let i = {
            prof!("session.admit");
            self.admit_edit(&mut st, conn, Action::Edit, now)?
        };
        Self::check_version(&st, if_version)?;
        {
            prof!("session.backlog");
            self.check_backlog(&st, i)?;
        }
        // the version `f` computes on, for a call's result
        if let Some(b) = base {
            *b = Some(st.version);
        }
        let hunks = {
            prof!("session.compute_diff");
            let live = self.text_of(&st, root)?.1;
            let computed = match catch_unwind(AssertUnwindSafe(|| f(live))) {
                Ok(r) => r.map_err(EditWithError::Compute)?,
                Err(payload) => {
                    drop(st);
                    resume_unwind(payload);
                }
            };
            let new_text = self.pack.normalize_input(root, &computed);
            lines::edit_hunks(live, &new_text)
        };
        if hunks.is_empty() {
            return Ok((None, Notes::default()));
        }
        {
            prof!("session.check_claims");
            self.check_claims(&mut st, i, root, &hunks, policy, now)?;
        }
        let edits = vec![Edit::Text {
            root: root.to_owned(),
            hunks,
        }];
        st.verb_hint = verb.map(str::to_owned);
        st.group_hint = group;
        st.next_turn = turn;
        st.next_verb = pack_verb;
        st.next_view = want_view;
        let res = self.commit_edit(&mut st, i, edits, ChangeKind::Edit, None, now, Vec::new())?;
        // a verb returns its notes; the host's own edit calls return only the result, so they
        // leave waiting notes where they are (taken, they'd be lost)
        let notes = {
            prof!("session.notes");
            #[allow(unused_mut)]
            let mut deliver = verb.is_some();
            #[cfg(any(test, feature = "differential"))]
            if crate::differential::note_mutant()
                == Some(crate::differential::NoteMutant::EditWithDrains)
            {
                deliver = true;
            }
            self.edit_notes(&mut st, i, &res, now, deliver)
        };
        Ok((Some(res), notes))
    }

    /// The heads-up notes on the lines an applied change touched (the first root's).
    /// `deliver`: also the waiting notes (an outside save's), for a call that returns them.
    fn edit_notes(
        &self,
        st: &mut State,
        i: usize,
        res: &EditResult,
        now: u64,
        deliver: bool,
    ) -> Notes {
        if deliver {
            return match changed_span(&res.changed) {
                Some(l) => self.notes_for(st, i, &l.root, Some((l.first, l.last)), now),
                None => self.notes_for(st, i, self.schema.roots[0].0, None, now),
            };
        }
        match changed_span(&res.changed) {
            Some(l) => self.fresh_notes(st, i, &l.root, Some((l.first, l.last)), now),
            None => Notes::default(),
        }
    }

    /// Make `root` equal `new_text` through `conn`, through a minimal diff against the live
    /// text. This is last-writer-wins for that root (`write --base live`): use
    /// [`Session::write_base`] when the text was derived from an earlier read. As for every
    /// `write` body, one leading U+FEFF is taken off when the file has a BOM
    /// ([`Pack::writes_bom`]).
    pub fn replace_text(&self, conn: ConnId, root: &str, new_text: &str) -> Result<EditResult> {
        self.replace_text_with(conn, root, new_text, ClaimPolicy::Ignore)
    }

    /// [`Session::replace_text`] under the host's claim `policy` (as
    /// [`Session::edit_with_policy`]).
    pub fn replace_text_with(
        &self,
        conn: ConnId,
        root: &str,
        new_text: &str,
        policy: ClaimPolicy,
    ) -> Result<EditResult> {
        self.replace_text_with_options(conn, root, new_text, &WriteOptions::new().policy(policy))
    }

    /// [`Session::replace_text`] with the host's [`WriteOptions`]: the claim policy (as
    /// [`Session::replace_text_with`]) and the host-given turn ([`WriteOptions::turn`]).
    pub fn replace_text_with_options(
        &self,
        conn: ConnId,
        root: &str,
        new_text: &str,
        opts: &WriteOptions,
    ) -> Result<EditResult> {
        let policy = opts.policy;
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit_edit(&mut st, conn, Action::Edit, now)?;
        self.check_backlog(&st, i)?;
        let new_text = self
            .pack
            .normalize_input(root, self.write_body(&st, root, new_text));
        let live = self.text_of(&st, root)?.1;
        let hunks = lines::edit_hunks(live, &new_text);
        self.check_claims(&mut st, i, root, &hunks, policy, now)?;
        let edits = vec![Edit::Text {
            root: root.to_owned(),
            hunks,
        }];
        st.next_turn = opts.turn;
        st.next_view.result = opts.view;
        self.commit_edit(&mut st, i, edits, ChangeKind::Edit, None, now, Vec::new())
    }

    /// A `write` body as the doc holds it: when the file starts with a byte-order mark
    /// ([`Pack::writes_bom`]), one leading U+FEFF is the BOM `cat` printed, not text, and is
    /// taken off. Without a BOM in the file, a leading U+FEFF is the caller's text and stays.
    fn write_body<'a>(&self, st: &State, root: &str, text: &'a str) -> &'a str {
        match text.strip_prefix('\u{feff}') {
            Some(rest) if self.pack.writes_bom(root, &st.codec) => rest,
            _ => text,
        }
    }

    /// `write --base V`: apply only what the caller changed between version `base` and
    /// `new_text`, three-way merged onto the live text. Overlap with a change made since
    /// `base` gives [`WriteOutcome::Conflicts`] and applies nothing, except that two
    /// appends at the end of the text both land, the live one first (merge rule O5). A clean
    /// merge the pack refuses ([`Pack::check_merged`]) is a conflict too. Valid
    /// bases: the live version, recently read versions, and stored versions. When the file
    /// has a BOM ([`Pack::writes_bom`]), one leading U+FEFF of `new_text` is taken off: it is
    /// the BOM `cat` printed.
    pub fn write_base(
        &self,
        conn: ConnId,
        root: &str,
        base: Seq,
        new_text: &str,
    ) -> Result<WriteOutcome> {
        Ok(self
            .write_base_with(conn, root, base, new_text, ClaimPolicy::Ignore)?
            .outcome)
    }

    /// [`Session::write_base`] under the host's claim `policy` (as
    /// [`Session::edit_with_policy`]), with who claimed or last edited each conflicting
    /// region ([`WriteReport::conflict_notes`]) and the heads-up notes of an applied write.
    pub fn write_base_with(
        &self,
        conn: ConnId,
        root: &str,
        base: Seq,
        new_text: &str,
        policy: ClaimPolicy,
    ) -> Result<WriteReport> {
        self.write_base_with_options(
            conn,
            root,
            base,
            new_text,
            &WriteOptions::new().policy(policy),
        )
    }

    /// [`Session::write_base`] with the host's [`WriteOptions`]: the claim policy (as
    /// [`Session::write_base_with`]) and the host-given turn ([`WriteOptions::turn`]).
    pub fn write_base_with_options(
        &self,
        conn: ConnId,
        root: &str,
        base: Seq,
        new_text: &str,
        opts: &WriteOptions,
    ) -> Result<WriteReport> {
        let policy = opts.policy;
        timed!(WriteBase);
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let st = &mut *st;
        let i = self.admit_edit(st, conn, Action::WriteBase, now)?;
        self.check_backlog(st, i)?;
        Self::check_rendered_base(st, base)?;
        let live = self.text_of(st, root)?.1.to_owned();
        let base_text = {
            timed!(WriteBaseBaseText);
            self.base_text(st, root, base, now)?
        };
        let Some(base_text) = base_text else {
            return Ok(WriteReport::of(WriteOutcome::BaseExpired));
        };
        let ours = self
            .pack
            .normalize_input(root, self.write_body(st, root, new_text));
        let merged = {
            timed!(WriteBaseMerge);
            merge::merge3(&base_text, &ours, &live)
        };
        // a clean merge the pack refuses (`Pack::check_merged`) is a conflict: nothing applied
        let merged = match merged {
            Merge::Clean(c) if self.merge_refused(root, &c.text, &ours, &live) => {
                Merge::Conflicts(vec![merge::refused_merge(&base_text, &ours, &live)])
            }
            m => m,
        };
        match merged {
            Merge::Conflicts(c) => {
                self.expire_claims(st, now);
                // each conflict's base range, carried onto the live text (through the
                // merge's own theirs side, merge::write_base_sides: whole lines on the
                // closed texts, so a span may end one past an open live text's end)
                let since = merge::write_base_sides(&base_text, &ours, &live).1;
                let pid = st.members[i].p.pid.clone();
                let mut who = Vec::new();
                for (k, cf) in c.iter().enumerate() {
                    let (s0, e0) = awareness::carry_span(cf.base.start, cf.base.end, &since);
                    let span = (s0.min(live.len()), e0.min(live.len()));
                    for n in self.collect_notes(st, &pid, root, span, None, now) {
                        if matches!(
                            n.kind,
                            awareness::NoteKind::Claimed | awareness::NoteKind::Edited
                        ) {
                            who.push((k, n));
                        }
                    }
                }
                let who = match Self::app_viewer(st, i) {
                    Some(v) => {
                        let mut l = st.handles.lens(&v);
                        who.into_iter().map(|(k, n)| (k, l.note(n))).collect()
                    }
                    None => who,
                };
                Ok(WriteReport {
                    outcome: WriteOutcome::Conflicts(c),
                    conflict_notes: who,
                    notes: Notes::default(),
                })
            }
            Merge::Clean(c) => {
                self.check_claims(st, i, root, &c.hunks, policy, now)?;
                // the test-only rewrite-merged-ranges mutant: theirs' ranges (what the live
                // text changed since the base) become authored too
                #[cfg(any(test, feature = "differential"))]
                if crate::differential::d1_mutant()
                    == crate::differential::D1Mutant::RewriteMergedRanges
                {
                    let mut shift: isize = 0;
                    let theirs: Vec<(usize, usize)> = diff::hunks(&base_text, &live)
                        .into_iter()
                        .map(|h| {
                            let at = (h.start as isize + shift) as usize;
                            shift += h.insert.len() as isize - (h.end - h.start) as isize;
                            (at, at + h.insert.len())
                        })
                        .collect();
                    crate::differential::set_d1_extra(theirs);
                }
                let edits = vec![Edit::Text {
                    root: root.to_owned(),
                    hunks: c.hunks,
                }];
                st.verb_hint = Some("write --base".to_owned());
                st.next_turn = opts.turn;
                st.next_view.result = opts.view;
                let res =
                    self.commit_edit(st, i, edits, ChangeKind::Edit, None, now, Vec::new())?;
                let notes = self.edit_notes(st, i, &res, now, true);
                Ok(WriteReport {
                    outcome: WriteOutcome::Applied(res),
                    conflict_notes: Vec::new(),
                    notes,
                })
            }
        }
    }

    /// Undo the participant's own last `steps` batches, newest first, all or nothing (spec
    /// U13): [`UndoRequest::steps`] with [`UndoMode::All`].
    pub fn undo(&self, conn: ConnId, steps: usize) -> Result<UndoOutcome> {
        self.undo_with(conn, &UndoRequest::steps(steps))
    }

    /// Redo what the participant's undo undid, all or nothing.
    pub fn redo(&self, conn: ConnId, steps: usize) -> Result<UndoOutcome> {
        self.redo_with(conn, &UndoRequest::steps(steps))
    }

    /// Undo to the undo spec (U8–U18): the caller's own batches only, per **pid** across
    /// their connections, never anyone else's change. Each region (one canonical hunk) is
    /// three-way merged against the live text. [`UndoMode::All`] applies every requested
    /// step or nothing; [`UndoMode::Partial`] applies every clean region and reports the
    /// rest; [`UndoMode::Drop`] removes the top step unapplied. Needs edit.
    pub fn undo_with(&self, conn: ConnId, req: &UndoRequest) -> Result<UndoOutcome> {
        self.undo_redo(conn, req, Origin::Undo)
    }

    /// Redo (U17): reapplies exactly the regions the undo applied. A new edit by the
    /// participant clears their redo stack. Modes as [`Session::undo_with`].
    pub fn redo_with(&self, conn: ConnId, req: &UndoRequest) -> Result<UndoOutcome> {
        self.undo_redo(conn, req, Origin::Redo)
    }

    fn undo_redo(&self, conn: ConnId, req: &UndoRequest, origin: Origin) -> Result<UndoOutcome> {
        timed!(Undo);
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let action = if origin == Origin::Undo {
            Action::Undo
        } else {
            Action::Redo
        };
        let i = self.admit_edit(&mut st, conn, action, now)?;
        if self.structured {
            // by element (spec v1.10 §6a)
            return self.undo_redo_structured(&mut st, i, req, origin, now);
        }
        let st = &mut *st;
        let pid = st.members[i].p.pid.clone();
        let h = st.hist.entry(pid.clone()).or_default();
        // an undo or redo closes the person's open group (U3 (f))
        h.open = None;
        let stack = if origin == Origin::Undo {
            &h.undo
        } else {
            &h.redo
        };
        let take = if req.mode == UndoMode::Drop {
            1
        } else {
            req.steps.max(1)
        };
        let picked: Vec<usize> = (0..stack.len())
            .rev()
            .filter(|&k| {
                req.for_person
                    .as_ref()
                    .map_or(true, |p| stack[k].on_behalf_of.as_ref() == Some(p))
            })
            .take(take)
            .collect();
        if picked.is_empty() {
            if h.cleared {
                h.cleared = false;
                return Ok(UndoOutcome::ClearedByPurge);
            }
            if origin == Origin::Undo && stack.is_empty() && self.history_lost(st, &pid)? {
                return Ok(UndoOutcome::HistoryLost);
            }
            return Ok(UndoOutcome::Nothing);
        }
        if req.mode == UndoMode::Drop {
            let b = Self::take_batches(st, &pid, origin, &picked).remove(0);
            if origin == Origin::Redo {
                // a redo step dropped unapplied: the doc now differs from what the undos of the
                // entries below it left (U17's run, v1.20)
                let h = st.hist.entry(pid.clone()).or_default();
                h.redo.iter_mut().for_each(|b| b.run = None);
            }
            return Ok(UndoOutcome::Dropped { change: b.seq });
        }
        let mut batches: Vec<Batch> = picked.iter().map(|&k| stack[k].clone()).collect();
        // U17's run (v1.20): only a redo of the top entries, in turn, can be on it
        let top = picked
            .iter()
            .enumerate()
            .all(|(j, &k)| k + 1 + j == stack.len());
        if origin != Origin::Redo || !top {
            batches.iter_mut().for_each(|b| b.run = None);
        }
        let mode = if req.mode == UndoMode::Partial {
            Mode::Partial
        } else {
            Mode::All
        };
        self.prov(st)?;
        let client = st.members[i].client;
        let next = ElemId::new(client, st.doc.clock_of(client));
        let prov = st.prov.as_ref().expect("just built");
        let order = st.doc.id_order();
        let (steps, blocked) = match undo::plan(&st.texts, prov, next, order, batches, mode) {
            Plan::Conflict { step, conflicts } => {
                return Ok(UndoOutcome::Conflicts { step, conflicts })
            }
            Plan::Steps { steps, blocked } if steps.is_empty() => {
                return Ok(UndoOutcome::Blocked {
                    conflicts: blocked.unwrap_or_default(),
                })
            }
            Plan::Steps { steps, blocked } => (steps, blocked),
        };
        let n = steps.len();
        // the request is the pid's own run: an undo, or redos each on the run, whole (U17, v1.20)
        let own_run = origin == Origin::Undo || steps.iter().all(|p| p.on_run);
        let kind = if origin == Origin::Undo {
            ChangeKind::Undo
        } else {
            ChangeKind::Redo
        };
        // the request is **one change** (U13): its steps, planned one by one above,
        // composed into one edit per root (`undo::merge_steps`); still one redo (or undo)
        // entry per step, each naming that change
        let one = n > 1 && !undo::steps_applied_separately();
        let mut skipped = Vec::new();
        let mut inverses = Vec::with_capacity(n);
        let commit_steps: Vec<Step> = if one {
            let merged = undo::merge_steps(st.doc.units(), &st.texts, &steps);
            for p in steps {
                skipped.extend(p.skipped);
                inverses.push((p.inverse, p.run));
            }
            vec![Step {
                edits: merged.edits,
                kind,
                of: None,
                restores: Some(merged.restores),
                elem_restores: grid::ElemRestores::default(),
            }]
        } else {
            steps
                .into_iter()
                .map(|p| {
                    skipped.extend(p.skipped);
                    inverses.push((p.inverse, p.run));
                    Step {
                        edits: p.edits,
                        kind,
                        of: None,
                        restores: Some(p.restores),
                        elem_restores: grid::ElemRestores::default(),
                    }
                })
                .collect()
        };
        st.next_turn = req.turn;
        st.next_view.result = req.view;
        st.run_of = own_run.then(|| pid.clone());
        let committed = self.commit(st, i, commit_steps, now, Vec::new());
        st.run_of = None;
        let (result, done) = committed?;
        let seqs: Vec<Seq> = match one {
            true => {
                let seq = done
                    .first()
                    .and_then(|d| d.as_ref().map(|x| x.0))
                    .unwrap_or(st.version);
                vec![seq; n]
            }
            false => done
                .into_iter()
                .map(|d| d.map_or(st.version, |x| x.0))
                .collect(),
        };
        let consumed = Self::take_batches(st, &pid, origin, &picked[..n]);
        for (((inv, run), seq), b) in inverses.into_iter().zip(seqs).zip(consumed) {
            let batch = Batch {
                seq,
                on_behalf_of: b.on_behalf_of,
                regions: inv,
                // a redo entry keeps its regions as this undo left them (U17's run, v1.20)
                run: (origin == Origin::Undo).then_some(run),
                touched: false,
            };
            self.push_batch(st, &pid, batch, origin);
        }
        Ok(UndoOutcome::Applied {
            steps: n,
            result,
            skipped,
            blocked,
        })
    }

    /// Remove the batches at `idx` (newest first) from `pid`'s undo (or redo) stack;
    /// returns them in the same order.
    fn take_batches(st: &mut State, pid: &str, origin: Origin, idx: &[usize]) -> Vec<Batch> {
        let h = st.hist.entry(pid.to_owned()).or_default();
        let stack = if origin == Origin::Undo {
            &mut h.undo
        } else {
            &mut h.redo
        };
        let mut sorted: Vec<usize> = idx.to_vec();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        let mut taken: Vec<(usize, Batch)> = Vec::with_capacity(idx.len());
        for k in sorted {
            if let Some(b) = stack.remove(k) {
                taken.push((k, b));
            }
        }
        h.bytes = h.held_bytes();
        idx.iter()
            .filter_map(|k| {
                let at = taken.iter().position(|(j, _)| j == k)?;
                Some(taken.swap_remove(at).1)
            })
            .collect()
    }

    /// Whether `pid` changed this doc before the session loaded (their undo history was
    /// lost with the previous session, U18). Looks back at most 10,000 changes.
    fn history_lost(&self, st: &State, pid: &str) -> Result<bool> {
        if st.loaded_seq == 0 {
            return Ok(false);
        }
        let mut found = false;
        let mut seen = 0;
        self.store(st)?.scan_changes(self.doc_id, |c| {
            seen += 1;
            if c.seq <= st.loaded_seq && c.author == pid {
                found = true;
            }
            !found && seen < 10_000
        })?;
        Ok(found)
    }

    /// Clear every participant's undo and redo stacks (a purge does this, spec U19). Their
    /// next undo or redo says [`UndoOutcome::ClearedByPurge`]. Revert records are not
    /// touched here ([`Session::purge`] redacts them).
    pub fn clear_undo_history(&self) -> Result<()> {
        let mut st = self.lock()?;
        Self::clear_stacks(&mut st);
        Ok(())
    }

    /// The doc's keyed state (deleted elements included). Test-only (feature `conformance`,
    /// off by default): the undo spec's grid trace test compares it with its oracle's.
    #[cfg(feature = "conformance")]
    pub fn keyed_state_for_tests(&self) -> Result<crate::elem::KeyedState> {
        Ok(self.lock()?.doc.keyed_state()?)
    }

    /// `pid`'s undo and redo stack depths in this doc. Test-only (feature `conformance`,
    /// off by default): the undo spec's trace test compares them with its oracle's.
    #[cfg(feature = "conformance")]
    pub fn undo_depths(&self, pid: &str) -> Result<(usize, usize)> {
        let st = self.lock()?;
        Ok(st
            .hist
            .get(pid)
            .map_or((0, 0), |h| (h.undo.len(), h.redo.len())))
    }

    /// Test-only (feature `differential`; `tests/perf_kit.rs`, the kit's cost as history
    /// grows): the sizes of the session's per-doc structures and the store's revert window,
    /// by name. Reads only; changes nothing (a structure not built is reported as 0, and
    /// `*_built` says which).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn perf_sizes_for_tests(&self) -> Result<Vec<(&'static str, u64)>> {
        let st = self.lock()?;
        let rs = self.store(&st)?.revert_stats(self.doc_id)?;
        let n = |x: usize| x as u64;
        let (mut undo, mut redo, mut regions, mut bytes) = (0, 0, 0, 0);
        for h in st.hist.values() {
            undo += h.undo.len();
            redo += h.redo.len();
            regions += h
                .undo
                .iter()
                .chain(&h.redo)
                .map(|b| b.regions.len())
                .sum::<usize>();
            bytes += h.bytes;
        }
        let (rix, rnodes) = st
            .reverts
            .as_ref()
            .map_or((0, 0), RevertIndex::sizes_for_tests);
        let (pruns, pchunks, pby) = st.prov.as_ref().map_or((0, 0, 0), Prov::sizes_for_tests);
        let text: usize = st.texts.iter().map(|(_, t)| t.len()).sum();
        let lines: usize = st.texts.iter().map(|(_, t)| position::line_count(t)).sum();
        Ok(vec![
            ("version", st.version),
            ("log_entries", st.log_entries),
            ("log_bytes", st.log_bytes),
            ("state_bytes", st.state_bytes),
            ("text_bytes", n(text)),
            ("text_lines", n(lines)),
            ("members", n(st.members.len())),
            ("undo_batches", n(undo)),
            ("redo_batches", n(redo)),
            ("undo_regions", n(regions)),
            ("undo_bytes", n(bytes)),
            ("authors_kept", n(st.authors.len())),
            ("read_bases", n(st.read_bases.len())),
            ("revert_records", rs.count),
            ("revert_bytes", rs.bytes),
            ("revert_index_built", u64::from(st.reverts.is_some())),
            ("revert_index_records", n(rix)),
            ("revert_index_nodes", n(rnodes)),
            ("prov_built", u64::from(st.prov.is_some())),
            ("prov_runs", n(pruns)),
            ("prov_chunks", n(pchunks)),
            ("prov_by_root", n(pby)),
            (
                "catch_up",
                n(st.disk
                    .as_ref()
                    .and_then(|d| d.catch_up.as_ref())
                    .map_or(0, Vec::len)),
            ),
        ])
    }

    /// Clear every stack; returns the batches dropped.
    fn clear_stacks(st: &mut State) -> u64 {
        let mut n = 0;
        for h in st.hist.values_mut() {
            if !h.undo.is_empty() || !h.redo.is_empty() {
                h.cleared = true;
            }
            n += (h.undo.len() + h.redo.len()) as u64;
            h.undo.clear();
            h.redo.clear();
            h.bytes = 0;
        }
        n
    }

    fn normalize(&self, edits: Vec<Edit>) -> Result<Vec<Edit>> {
        let mut seen: Vec<String> = Vec::with_capacity(edits.len());
        let mut out = Vec::with_capacity(edits.len());
        let structured = edits.iter().any(|e| !matches!(e, Edit::Text { .. }));
        if structured {
            return self.normalize_structured(edits);
        }
        for e in edits {
            let Edit::Text { root, hunks } = e else {
                unreachable!("text edits only here")
            };
            if seen.contains(&root) {
                return Err(SessionError::BadEdit(format!(
                    "root {root:?} appears twice in one edit; give all its hunks in one Edit"
                )));
            }
            seen.push(root.clone());
            let hunks: Vec<Hunk> = hunks
                .into_iter()
                .map(|h| {
                    let insert = match self.pack.normalize_input(&root, &h.insert) {
                        std::borrow::Cow::Borrowed(_) => h.insert,
                        std::borrow::Cow::Owned(s) => s,
                    };
                    Hunk { insert, ..h }
                })
                .filter(|h| !(h.start == h.end && h.insert.is_empty()))
                .collect();
            out.push(Edit::Text { root, hunks });
        }
        Ok(out)
    }

    /// Refuse a new on-behalf edit while the doc's pending on-behalf records are over
    /// their cap: `held: approvals_backlog`, so revertability is never lost.
    fn check_backlog(&self, st: &State, i: usize) -> Result<()> {
        if st.members[i].p.on_behalf_of.is_none() {
            return Ok(());
        }
        let stats = self.store(st)?.revert_stats(self.doc_id)?;
        let c = &self.config;
        if stats.pending_count >= c.pending_max_records
            || stats.pending_bytes >= c.pending_max_bytes
        {
            return Err(SessionError::Held {
                reason: "approvals_backlog",
            });
        }
        Ok(())
    }

    /// [`Session::commit`] of one edit step, then the batch onto the caller's undo stack.
    #[allow(clippy::too_many_arguments)]
    fn commit_edit(
        &self,
        st: &mut State,
        i: usize,
        edits: Vec<Edit>,
        kind: ChangeKind,
        of: Option<u64>,
        now: u64,
        versions: Vec<Version>,
    ) -> Result<EditResult> {
        self.commit_edit_restoring(st, i, edits, None, kind, of, now, versions)
    }

    /// [`Session::commit_edit`] of a step that puts elements back (a revert: per edit, per
    /// hunk, the roots it restores, U23).
    #[allow(clippy::too_many_arguments)]
    fn commit_edit_restoring(
        &self,
        st: &mut State,
        i: usize,
        edits: Vec<Edit>,
        restores: Option<Vec<Option<Vec<Ids>>>>,
        kind: ChangeKind,
        of: Option<u64>,
        now: u64,
        versions: Vec<Version>,
    ) -> Result<EditResult> {
        // a person's grouped edit (U3): what it may join, read before it lands
        let group = st
            .group_hint
            .take()
            .filter(|_| kind == ChangeKind::Edit && restores.is_none())
            .filter(|_| st.members[i].p.kind != ParticipantKind::Agent)
            .map(|token| (token, self.group_join(st, i, token, &edits, now)));
        let step = Step {
            edits,
            kind,
            of,
            restores,
            elem_restores: grid::ElemRestores::default(),
        };
        // a structured change is reversed by its record: its stack entry has no regions
        // (spec v1.10); `drop-deleted` goes on no stack (S11). Taken first, so a commit that
        // fails leaves nothing for the next change
        let stack = !std::mem::take(&mut st.no_stack);
        let (res, mut done) = self.commit(st, i, vec![step], now, versions)?;
        if let Some((seq, regions)) = done
            .pop()
            .flatten()
            .filter(|(_, r)| stack && (!r.is_empty() || self.structured))
        {
            let pid = st.members[i].p.pid.clone();
            let batch = Batch {
                seq,
                on_behalf_of: st.members[i].p.on_behalf_of.clone(),
                regions,
                run: None,
                touched: false,
            };
            match group {
                Some((token, join)) => self.push_grouped(st, i, token, join, batch, now),
                None => self.push_batch(st, &pid, batch, Origin::Edit),
            }
        }
        Ok(res)
    }

    /// A version of `snap` (content, codec settings: [`Session::snapshot`]) at log position
    /// `seq`, with the authors since the last one.
    fn version_of(
        st: &State,
        seq: Seq,
        reason: VersionReason,
        name: Option<String>,
        snap: Snapshot,
        now: u64,
    ) -> Version {
        let mut authors: Vec<String> = Vec::new();
        for (_, a) in st
            .authors
            .iter()
            .filter(|(s, _)| *s > st.last_version_seq && *s <= seq)
        {
            if !authors.contains(a) {
                authors.push(a.clone());
            }
        }
        Version {
            seq,
            at_ms: now,
            reason,
            name,
            authors,
            content: snap.0,
            codec: snap.1,
        }
    }

    /// Apply `steps` (each one change) as member `i`, log them with their change records
    /// (and `versions`, stored before them) in one durable transaction, and do the
    /// bookkeeping: attribution, carets, events, compaction. An agent's edit over
    /// [`Config::agent_version_lines`] lines or [`Config::agent_version_percent`] of the doc
    /// cuts a version of the text before it first. Returns, per step, its log
    /// position and regions (`None` when it changed nothing); undo stacks are the caller's.
    #[allow(clippy::type_complexity)]
    fn commit(
        &self,
        st: &mut State,
        i: usize,
        steps: Vec<Step>,
        now: u64,
        mut versions: Vec<Version>,
    ) -> Result<(EditResult, Vec<Option<(Seq, Vec<Region>)>>)> {
        prof!("session.commit");
        timed!(Commit);
        // only the edit structured_guards just checked refuses a name with nothing behind it
        let refs_strict = match blob_refs::planted_stale_strict() {
            true => st.next_refs_strict,
            false => std::mem::take(&mut st.next_refs_strict),
        };
        let n_steps = steps.len();
        let turn = st.next_turn.take();
        let pack_verb = st.next_verb.take();
        let cells_report = st.next_cells.take();
        let want_view = std::mem::take(&mut st.next_view);
        // a purge's removal is never the pack's to refuse (erasure always goes through); taken
        // first, so no exit below leaves it for the next change
        let checked = !std::mem::take(&mut st.unchecked);
        let verb = st.verb_hint.take().unwrap_or_else(|| {
            kind_verb(steps.first().map_or(ChangeKind::Edit, |s| s.kind)).to_owned()
        });
        // what the caller set for this change, taken first: no exit below leaves it for someone
        // else's change. The first step that applies gets it
        let mut next_row_marks = std::mem::take(&mut st.next_row_marks);
        let mut next_col_remap = std::mem::take(&mut st.next_col_remap);
        let mut next_note_rows = std::mem::take(&mut st.next_note_rows);
        let agent_cut = n_steps == 1
            && steps[0].kind == ChangeKind::Edit
            && st.members[i].p.kind == ParticipantKind::Agent
            && st.last_version_seq != st.version;
        // the touched roots' text before everything (multi-step summary, agent versions)
        let orig: SharedTexts = if n_steps > 1 || agent_cut {
            st.texts.clone()
        } else {
            Vec::new()
        };
        // a structured doc's content before an agent's change (its version, if it cuts one)
        // (a change with no list op touches no row: it can't cut a version, so no snapshot)
        let lists = steps[0]
            .edits
            .iter()
            .any(|e| matches!(e, Edit::List { ops, .. } if !ops.is_empty()));
        let orig_snap = match agent_cut
            && self.structured
            && lists
            && self.cut_possible(st, &steps[0].edits)?
        {
            true => {
                prof!("commit.agent_snapshot");
                Some(self.snapshot(st)?)
            }
            false => None,
        };
        // a pack verb's change moves the acting agent's presence: what it
        // names, in order, read before the edits are applied
        let verb_named = match pack_verb {
            Some(_) if n_steps == 1 && self.structured => {
                elem_presence::touched_in_order(self.pack.composite(), &steps[0].edits)
            }
            _ => Vec::new(),
        };
        // the change's view, when asked for ([`ViewAt`]): what its edits name, in order
        let view_named = match (want_view.any() && self.structured, verb_named.is_empty()) {
            (true, true) => {
                let owned: Vec<Edit> = steps.iter().flat_map(|s| s.edits.clone()).collect();
                elem_presence::touched_in_order(self.pack.composite(), &owned)
            }
            (true, false) => verb_named.clone(),
            (false, _) => Vec::new(),
        };
        let version_before = st.version;
        let mut applied: Vec<Applied> = Vec::new();
        let mut which: Vec<Option<usize>> = Vec::with_capacity(n_steps);
        for step in steps {
            #[cfg(any(test, feature = "differential"))]
            let refused = !applied.is_empty()
                && crate::differential::apply_fault()
                    == Some(crate::differential::ApplyFault::LaterStepRefused);
            #[cfg(not(any(test, feature = "differential")))]
            let refused = false;
            // the pack's check of the step, on the doc after the steps before it: a later
            // step's refusal reloads the doc as any later step's does
            let result = if refused {
                Err(SessionError::BadEdit("a planted refusal".into()))
            } else {
                match checked {
                    true => self.check_edit(st, &step.edits),
                    false => Ok(()),
                }
                .and_then(|()| {
                    self.apply_local(st, i, step.edits, step.restores, step.elem_restores)
                })
            };
            match result {
                Ok(Some(mut a)) => {
                    a.kind = step.kind;
                    a.of = step.of;
                    which.push(Some(applied.len()));
                    applied.push(a);
                }
                Ok(None) => which.push(None),
                // a doc the engine poisoned is reloaded, even when nothing was applied
                Err(e) if applied.is_empty() && !poisons(&e) => return Err(e),
                Err(e) => {
                    self.recover(st, &e.to_string());
                    return Err(e);
                }
            }
        }
        if applied.is_empty() {
            let res = EditResult {
                version: st.version,
                durable: self.durable_now(st),
                ..EditResult::default()
            };
            return Ok((res, which.into_iter().map(|_| None).collect()));
        }
        st.next_refs_strict = false;
        if agent_cut {
            let a = &applied[0];
            let c = &self.config;
            let cut = match &orig_snap {
                // the agent safety cut for grids: 20 rows or 10% of rows (a sort counts the rows moved)
                Some((content, _)) => {
                    let total: usize = content
                        .iter()
                        .map(|(_, n)| match n {
                            Neutral::List(l) => l.len(),
                            _ => 0,
                        })
                        .sum();
                    a.touched > c.agent_version_elems
                        || a.touched.saturating_mul(100)
                            > total.saturating_mul(c.agent_version_percent)
                }
                None => {
                    let lines = a.added.max(a.removed);
                    let total: usize = orig.iter().map(|(_, t)| position::line_count(t)).sum();
                    lines > c.agent_version_lines
                        || lines.saturating_mul(100) > total.saturating_mul(c.agent_version_percent)
                }
            };
            if cut {
                let snap = orig_snap.unwrap_or_else(|| (neutral(&orig), None));
                let v = Self::version_of(
                    st,
                    version_before,
                    VersionReason::BeforeAgent,
                    None,
                    snap,
                    now,
                );
                versions.insert(0, v);
            }
        }
        let pid = st.members[i].p.pid.clone();
        let m = &st.members[i];
        let (client, via, obo) = (m.client, m.p.via.clone(), m.p.on_behalf_of.clone());
        let wire = m.wire;
        // the author's kind as the host stamped it at join (an agent for a person is an agent),
        // recorded only with the session's switch on (`Config::record_author_kinds`)
        let author_kind = self.author_kind(m.p.kind.into());
        let mut entries = Vec::with_capacity(applied.len());
        let mut changes = Vec::with_capacity(applied.len());
        // the updates the disk replica's catch-up takes once the commit lands, beside the
        // entries (an entry's body is the doc engine's: the bytes to send are kept here)
        let catching_up = st.disk.as_ref().is_some_and(|d| d.catch_up.is_some());
        let mut caught = Vec::new();
        // a native doc's changes are its engine's records, pending until this commit writes
        // them: each log row names its change by position (`live/native.rs`)
        let native = match self.native_pending(st, applied.len()) {
            Ok(n) => n,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e);
            }
        };
        let mut positions = native.as_ref().map(|(_, p)| p.iter().copied());
        for a in &mut applied {
            let update = std::mem::take(&mut a.update);
            if catching_up {
                caught.push(update.clone());
            }
            let body = match positions.as_mut().and_then(Iterator::next) {
                Some(at) => EntryBody::Native(crate::store::NativeRef { at }),
                None => EntryBody::Yrs(update),
            };
            entries.push(LogEntry {
                author: pid.clone(),
                client,
                at_ms: now,
                via: via.clone(),
                body,
                on_behalf_of: obo.clone(),
            });
            // the rows a text left on their keys by a non-exact pairing; and a marked row an
            // undo, redo, revert or restore changes is re-marked at its own version: a client
            // that read the text can't write to it either
            let mut row_marks = std::mem::take(&mut next_row_marks);
            let mut col_remap = std::mem::take(&mut next_col_remap);
            if matches!(
                a.kind,
                ChangeKind::Undo | ChangeKind::Redo | ChangeKind::Revert | ChangeKind::Restore
            ) {
                match self.marked_again(st, a) {
                    Ok((rows, remap)) => {
                        row_marks.extend(rows);
                        col_remap |= remap;
                    }
                    // the doc holds the change and it will never reach the store: reload
                    Err(e) => {
                        self.recover(st, &e.to_string());
                        return Err(e);
                    }
                }
            }
            changes.push(NewChange {
                info: ChangeInfo {
                    of: a.of,
                    on_behalf_of: obo.clone(),
                    lines_added: a.added as u64,
                    lines_removed: a.removed as u64,
                    elems: a.counts.clone(),
                    turn,
                    verb: pack_verb.map(str::to_owned),
                    author_kind,
                    ..ChangeInfo::new(a.kind, &pid, &via, now)
                },
                record: RevertRecord {
                    author: pid.clone(),
                    on_behalf_of: obo.clone(),
                    at_ms: now,
                    roots: std::mem::take(&mut a.record),
                    elems: std::mem::take(&mut a.elems),
                },
                span: a.span.map(|(start, end)| ClockSpan { client, start, end }),
                provenance: std::mem::take(&mut a.prov_rows),
                // D1 widened it: the store keeps what the channel reports (v0.9.7)
                authored: a.widened.then(|| a.roots.clone()),
                row_marks,
                col_remap,
                note_rows: std::mem::take(&mut next_note_rows),
                blob_refs: BlobRefScan {
                    roots: self.pack.blob_ref_roots(),
                    strict: refs_strict,
                },
            });
        }
        // person-writer rows changed since the last change landed ride in its transaction
        st.writers.writable(client);
        let writer_rows = st.writers.dirty();
        let records = native.map(|(r, _)| r);
        // its connection's first change on a writer others have had: the mark that says so
        let window = self.config.live_window_events;
        let life = st.lives.mark(client, wire, st.version, window);
        let appended = self.commit_rows(
            st,
            &entries,
            &changes,
            &versions,
            &writer_rows,
            life.as_ref(),
            records.as_deref(),
        );
        let seqs = match appended {
            Ok(s) => s,
            Err(e) => {
                // the doc is loaded again as its store holds it: a native doc's pending records
                // go with the old instance, so none is written out of step with the store. The
                // plant `native-commit-skips-recover` keeps a native doc as the failure left it
                if !(crate::beta_plant::planted("native-commit-skips-recover")
                    && st.doc.is_native())
                {
                    self.recover(st, &e.to_string());
                }
                return Err(e);
            }
        };
        st.writers.stored(&writer_rows);
        if let (Some(life), Some(&first)) = (life, seqs.first()) {
            st.lives.landed(first, life);
        }
        // the change's owner row landed with it: D1's owners follow
        if let Some(o) = st.owners.as_mut() {
            o.entry(client).or_insert_with(|| pid.clone());
        }
        if let Some(ix) = st.reverts.as_mut() {
            prof!("commit.bind_reverts");
            ix.bind(&seqs);
        }
        if let Some(c) = st.disk.as_mut().and_then(|d| d.catch_up.as_mut()) {
            c.extend(caught);
        }
        if let Some(v) = versions.iter().map(|v| v.seq).max() {
            st.last_version_seq = st.last_version_seq.max(v);
        }
        self.note_visits(st, i);
        st.last_change_ms = now;
        // bookkeeping
        let mut changed = Vec::new();
        let (mut added, mut removed) = (0, 0);
        let mut last_end = None;
        let mut regions_of = Vec::with_capacity(applied.len());
        let (mut elems, mut hidden) = (Vec::new(), Vec::new());
        let mut streams: Vec<crate::elem::Applied> = Vec::new();
        let mut text_roots: Vec<String> = Vec::new();
        for ((a, seq), e) in applied.into_iter().zip(&seqs).zip(&entries) {
            prof!("commit.bookkeeping");
            for (root, _) in &a.roots {
                if !text_roots.contains(root) {
                    text_roots.push(root.clone());
                }
            }
            st.log_entries += 1;
            st.log_bytes += e.body.yrs_len();
            st.state_bytes += e.body.yrs_len();
            st.authors.push_back((*seq, pid.clone()));
            if st.authors.len() > AUTHORS_KEPT {
                st.authors.pop_front();
            }
            for (root, hunks) in &a.roots {
                let ev = ChangeEvent {
                    version: *seq,
                    pid: pid.clone(),
                    client: wire,
                    via: via.clone(),
                    root: root.clone(),
                    hunks: hunks.clone(),
                    at_ms: now,
                    on_behalf_of: obo.clone(),
                    applied: crate::elem::Applied::Text {
                        root: root.clone(),
                        hunks: hunks.clone(),
                    },
                    hidden: Vec::new(),
                    kind: a.kind,
                    turn,
                    verb: pack_verb.map(str::to_owned),
                    kept_pairs: Vec::new(),
                };
                Self::broadcast(st, &ev);
            }
            for x in &a.stream {
                let ev = ChangeEvent {
                    version: *seq,
                    pid: pid.clone(),
                    client: wire,
                    via: via.clone(),
                    root: x.root().to_owned(),
                    hunks: Vec::new(),
                    at_ms: now,
                    on_behalf_of: obo.clone(),
                    applied: x.clone(),
                    hidden: if x.root() == crate::table::CELLS {
                        a.hidden.clone()
                    } else {
                        Vec::new()
                    },
                    kind: a.kind,
                    turn,
                    verb: pack_verb.map(str::to_owned),
                    kept_pairs: Vec::new(),
                };
                Self::broadcast(st, &ev);
            }
            {
                prof!("commit.size_after");
                self.grid_size_after(st, &a.stream);
            }
            streams.extend(a.stream.iter().cloned());
            if n_steps == 1 {
                changed = a.changed;
                (added, removed) = (a.added, a.removed);
                elems = a.counts;
                hidden = a.hidden;
            }
            last_end = a.last_end.or(last_end);
            regions_of.push(Some((*seq, a.regions)));
        }
        st.version = *seqs.last().expect("one seq per entry");
        {
            prof!("commit.live_view");
            let texts: Vec<&str> = text_roots.iter().map(String::as_str).collect();
            self.view_after(
                st,
                version_before,
                st.version,
                &streams,
                &texts,
                verb_state::ChangeFrom::Local,
            );
        }
        {
            prof!("commit.watch");
            self.flush_watch(st);
        }
        Self::mark_dirty(st, now);
        {
            prof!("commit.grid_presence");
            self.grid_presence_after(st, Some(i), &streams, now);
        }
        {
            prof!("commit.elem_presence");
            self.elem_presence_after(st, Some(&streams));
        }
        // a grid verb's cells for the view, read as its agent's would be (before they move)
        let view_cells = match want_view.any() {
            true => cells_report
                .clone()
                .and_then(|r| self.cells_of_report(st, i, r)?.1),
            false => None,
        };
        {
            prof!("commit.verb_presence");
            self.verb_presence(st, i, &verb_named, &streams);
            self.verb_cells(st, i, cells_report);
        }
        // a grid change that re-identified elements (rows or columns inserted, deleted,
        // restored or dropped; a header switch) and left the doc rendering the synced bytes:
        // the replica becomes the doc now, so an outside save merged later, after more
        // unwritten edits, has a base with the live doc's identities (contract §2.9.1)
        // The change is durable by now, so it has succeeded: a failed re-sync is reported, never
        // returned, as a caller told it failed would make it again. The replica stays behind
        // the doc (`synced_seq`), and an outside save or a write-back tries again first.
        if self.structured && identity_changed(&streams) {
            prof!("commit.resync");
            if let Err(e) = self.resync_if_synced(st) {
                #[cfg(any(test, feature = "differential"))]
                if crate::differential::resync_mutant()
                    == Some(crate::differential::ResyncMutant::ReturnsTheError)
                {
                    return Err(e);
                }
                self.disk_error(st, "re-syncing the disk replica", e);
            }
        }
        if n_steps > 1 {
            for (root, before) in &orig {
                let after = self.text_of(st, root)?.1;
                if before.as_str() != after {
                    let hs = diff::hunks(before, after);
                    changed.extend(summary::changed_lines(root, after, &hs));
                    let (a, r) = summary::line_counts(before, after, &hs);
                    added += a;
                    removed += r;
                }
            }
        }
        let span = changed_span(&changed);
        let edited = span.as_ref().and_then(|l| {
            let t = self.text_of(st, &l.root).ok()?.1;
            let (s, e, _) = awareness::line_span(t, l.first, l.last)?;
            Some((l.root.clone(), s, e))
        });
        let m = &mut st.members[i];
        m.last_edit_ms = Some(now);
        if edited.is_some() {
            m.edited = edited;
        }
        if let Some((root, at)) = last_end {
            m.cursor = Some(Cursor {
                root,
                anchor: at,
                head: at,
            });
        }
        {
            prof!("commit.end_claims");
            self.end_edited_claims(st, now);
        }
        {
            prof!("commit.activity");
            self.log_activity(st, i, ActivityKind::Edit, &verb, span, now, None);
        }
        {
            prof!("commit.compact");
            self.maybe_compact(st);
        }
        let view = {
            prof!("commit.view");
            self.change_view(
                st,
                i,
                want_view,
                &view_named,
                &streams,
                &changed,
                view_cells,
            )
        };
        let done = which
            .into_iter()
            .map(|w| w.and_then(|k| regions_of[k].take()))
            .collect();
        Ok((
            EditResult {
                version: st.version,
                changed,
                lines_added: added,
                lines_removed: removed,
                elems,
                hidden,
                view,
                durable: self.durable_now(st),
            },
            done,
        ))
    }

    /// A change's one store transaction: its log rows, summaries, versions and person-writer
    /// rows, and a native doc's engine `records` (its pending ones, which then leave the doc's
    /// pending tail). Returns the log positions.
    #[allow(clippy::too_many_arguments)]
    fn commit_rows(
        &self,
        st: &mut State,
        entries: &[LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        writers: &[(ClientId, String, crate::store::PersonWriterRow)],
        life: Option<&crate::store::NewLife>,
        records: Option<&[Vec<u8>]>,
    ) -> Result<Vec<Seq>> {
        prof!("commit.store");
        timed!(CommitStore);
        let s = self.store(st)?.clone();
        planted_store_commit_fails()?;
        #[cfg(feature = "native")]
        if let Some(records) = records {
            let writers = match crate::beta_plant::planted("native-commit-drops-writers") {
                true => &[][..],
                false => writers,
            };
            let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
            let gens = st.doc.native_gens_key()?;
            let from = st.doc.native_stored_gen()?;
            let (seqs, gen) = s.commit_native_changes_with(
                &gens,
                self.doc_id,
                &from,
                entries,
                changes,
                versions,
                writers,
                life,
                &refs,
            )?;
            self.native_committed(st, gen)?;
            return Ok(seqs);
        }
        debug_assert!(
            records.is_none(),
            "engine records without the native engine"
        );
        Ok(s.commit_changes_with(self.doc_id, entries, changes, versions, writers, life)?)
    }

    /// The rows and the column mapping an undo, redo, revert or restore marks again: what it
    /// changed that a text had marked.
    fn marked_again(&self, st: &State, a: &Applied) -> Result<(Vec<crate::elem::Key>, bool)> {
        let store = self.store(st)?;
        let mut rows = Vec::new();
        for k in grid::rows_of_elems(&a.elems) {
            if store.row_mark(self.doc_id, k.as_str())?.is_some() {
                rows.push(k);
            }
        }
        let remap = a.elems.iter().any(|r| r.root == crate::table::COLS)
            && store.col_remap(self.doc_id)?.is_some();
        Ok((rows, remap))
    }

    /// Put a batch on `pid`'s undo stack (an edit, a redo) or redo stack (an undo), within
    /// [`Config::undo_depth`] and [`Config::undo_max_bytes`] per pid (oldest first, U6). A
    /// new edit clears the redo stack (U7).
    fn push_batch(&self, st: &mut State, pid: &str, mut batch: Batch, origin: Origin) {
        let c = &self.config;
        // kept for as long as the history holds it: trimmed to what it holds (v0.24)
        if !crate::beta_plant::planted("undo-batch-unshrunk") {
            batch.shrink();
        }
        let h = st.hist.entry(pid.to_owned()).or_default();
        let History {
            undo, redo, bytes, ..
        } = h;
        if origin == Origin::Edit {
            redo.clear();
        }
        let dst = if origin == Origin::Undo {
            &mut *redo
        } else {
            &mut *undo
        };
        dst.push_back(batch);
        while dst.len() > c.undo_depth {
            dst.pop_front();
        }
        // a region's size changes as it is carried (theirs, U10 v1.7): counted afresh
        *bytes = undo.iter().chain(redo.iter()).map(Batch::bytes).sum();
        // over the byte bound: drop this pid's oldest batches, either stack
        while *bytes > c.undo_max_bytes {
            let from_undo = match (undo.front(), redo.front()) {
                (Some(u), Some(r)) => u.seq <= r.seq,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let s = if from_undo { &mut *undo } else { &mut *redo };
            *bytes -= s.pop_front().map_or(0, |b| b.bytes());
        }
        h.cleared = false;
        // any push closes the open group; a grouped edit opens it again (U3 (e))
        h.open = None;
    }

    /// Apply one change to the in-memory doc and carry every stored position through it.
    /// Hunks are validated and made canonical (touching hunks coalesced) first. Nothing is
    /// logged here. `Ok(None)` when it changes nothing; an error changes nothing (or reloads the
    /// doc, when a structured change's bookkeeping fails after the doc took it).
    ///
    /// `restores` (an undo, redo or revert): per edit, per hunk, the roots of the elements it
    /// puts back (U23); every other insertion is fresh, its own root. The provenance map
    /// follows exactly: the new elements' IDs are the member's next clocks as the engine
    /// applied them ([`crate::engine::Made`]), and each restored run gets a provenance row
    /// ([`Applied::prov_rows`]).
    fn apply_local(
        &self,
        st: &mut State,
        i: usize,
        edits: Vec<Edit>,
        restores: Option<Vec<Option<Vec<Ids>>>>,
        elem_restores: grid::ElemRestores,
    ) -> Result<Option<Applied>> {
        prof!("session.apply_local");
        if edits.iter().any(|e| !matches!(e, Edit::Text { .. })) {
            return self.apply_structured(st, i, edits, elem_restores);
        }
        #[cfg(any(test, feature = "differential"))]
        if crate::differential::mark_mutant()
            == Some(crate::differential::MarkMutant::TextMarkFirst)
        {
            let pid = st.members[i].p.pid.clone();
            let named = |root: &str| edits.iter().any(|e| e.root() == root);
            for c in st.aware.claims.iter_mut() {
                if c.pid == pid && !c.hold && named(&c.root) {
                    c.edited = true;
                }
            }
            for r in st.aware.reservations.iter_mut() {
                if r.pid == pid && named(&r.root) {
                    r.edited = true;
                }
            }
        }
        let client = st.members[i].client;
        let pid = st.members[i].p.pid.clone();
        // D1 applies to a fresh change: no roots given (undo, redo and revert put back
        // exact elements and are left as they are)
        let fresh = restores.is_none();
        let mut canon = Vec::with_capacity(edits.len());
        let mut roots_of: Vec<Option<Vec<Ids>>> = Vec::with_capacity(edits.len());
        let mut restores = restores.map(Vec::into_iter);
        for e in edits {
            prof!("session.validate");
            let Edit::Text { root, hunks } = e else {
                return Err(SessionError::BadEdit(format!(
                    "root {:?}: sessions take text edits only",
                    e.root()
                )));
            };
            let (_, text) = self.text_of(st, &root)?;
            diff::validate(text, &hunks).map_err(DocError::from)?;
            let r = restores.as_mut().and_then(Iterator::next).flatten();
            let (hunks, r) = match r {
                Some(r) if r.len() == hunks.len() => {
                    let (h, r) = coalesce_with(hunks, r);
                    (h, Some(r))
                }
                Some(_) => {
                    debug_assert!(false, "restored roots don't fit the hunks");
                    (diff::coalesce(hunks), None)
                }
                None => (diff::coalesce(hunks), None),
            };
            canon.push(Edit::Text { root, hunks });
            roots_of.push(r);
        }
        // the map is needed to name what the change deletes (built once per load)
        {
            prof!("session.prov_build");
            self.prov(st)?;
        }
        // D1 (undo spec v1.10, the authored-ranges amendment): a fresh change is never
        // built from someone else's text. Inside the tokens its hunks touch, the characters
        // others wrote are rewritten (deleted and inserted afresh) with it. The engine, the
        // provenance map, undo regions and the revert record take the widened hunks; the
        // hunk channel takes the authored ones (E-LIVE r2.1), which give the same text.
        let mut channel: Vec<Option<Vec<Hunk>>> = vec![None; canon.len()];
        if fresh {
            self.owners(st)?;
            let tokens = self.d1_tokens();
            let extra = take_d1_extra();
            for (k, e) in canon.iter_mut().enumerate() {
                let Edit::Text { root, hunks } = e else {
                    unreachable!("a text edit (structured edits take their own path)")
                };
                if hunks.is_empty() {
                    continue;
                }
                let text = self.text_of(st, root)?.1;
                let prov = st.prov.as_ref().expect("built above");
                let owners = st.owners.as_ref().expect("built above");
                let wide = d1_hunks(text, hunks, tokens, prov, root, owners, &pid, &extra);
                if wide != *hunks {
                    channel[k] = Some(std::mem::replace(hunks, wide));
                }
            }
        }
        // a native doc's live text stays within its cap (`live/native.rs`), nothing applied
        text_cap::check_text_cap(&st.doc, &st.texts, &canon)?;
        // the file stays within its pack's live size limit (`live/file_cap.rs`), nothing applied
        let breaks = file_cap::check(
            &*self.pack,
            &self.schema,
            &st.codec,
            &st.texts,
            &canon,
            &mut st.file_cap,
        )?;
        let clock_before = st.doc.clock_of(client);
        let made = match st.texts_owned {
            true => match st
                .doc
                .edit_made_with_texts(client, &canon, &plan_texts(&st.texts))
            {
                Ok(m) => m,
                Err(e) => {
                    // refused, nothing applied: a canary finding (the session's text isn't the
                    // doc's) is reported and the session takes the doc's texts back
                    self.report_engine_checks(st, st.next_seq());
                    return Err(e.into());
                }
            },
            false => st.doc.edit_made(client, &canon)?,
        };
        let Some(update) = made.edited.update else {
            return Ok(None);
        };
        {
            prof!("session.engine_checks");
            self.report_engine_checks(st, st.next_seq());
        }
        let firsts = made.firsts;
        let mut a = Applied {
            span: Some((clock_before, st.doc.clock_of(client))),
            update,
            roots: Vec::new(),
            regions: Vec::new(),
            record: Vec::new(),
            prov_rows: Vec::new(),
            widened: false,
            kind: ChangeKind::Edit,
            of: None,
            changed: Vec::new(),
            added: 0,
            removed: 0,
            last_end: None,
            elems: Vec::new(),
            counts: Vec::new(),
            stream: Vec::new(),
            touched: 0,
            hidden: Vec::new(),
        };
        let mut prov = st.prov.take().expect("built above");
        for (((e, restored), firsts), authored) in
            canon.into_iter().zip(roots_of).zip(firsts).zip(channel)
        {
            let Edit::Text { root, hunks } = e else {
                unreachable!("canonical edits are text edits (checked above)")
            };
            if hunks.is_empty() {
                continue;
            }
            // what the channel and the summaries report: the authored hunks (D1)
            a.widened |= authored.is_some();
            let told = authored.unwrap_or_else(|| hunks.clone());
            let (ti, _) = self.text_of(st, &root)?;
            // the text before, shared: the live text takes a new one below, and this one is
            // never written through (the disk replica and read bases may hold it, v0.24)
            let before = SharedText::clone(&st.texts[ti].1);
            let after = diff::apply(&before, &hunks);
            // (a doc whose texts the session owns is checked by the canary, and a walk per
            // edit here would undo what owning them saves)
            debug_assert!(
                st.texts_owned || Ok(after.as_str()) == st.doc.text(&root).as_deref(),
                "the session's text is the doc's"
            );
            // per hunk: the roots it deletes, what it inserts (its IDs, the roots it puts
            // back), and the provenance rows of what it puts back
            let mut pairs = Vec::with_capacity(hunks.len());
            let mut ins = Vec::with_capacity(hunks.len());
            for (k, h) in hunks.iter().enumerate() {
                prof!("session.prov_roots");
                let id = ElemId::new(client, firsts[k]);
                let deleted = prov.roots(&root, &before, h.start, h.end);
                let put_back = restored
                    .as_ref()
                    .map(|r| r[k].clone())
                    .filter(|r| !h.insert.is_empty() && !r.is_empty());
                let inserted = match &put_back {
                    Some(r) => {
                        // a fresh piece (a merged request's: `undo::merge_steps`) is its own
                        // root: named by the IDs the engine gave it, with no provenance row
                        let mut roots = Ids::default();
                        let mut off = 0u64;
                        for run in r.runs() {
                            if run.is_fresh() {
                                roots.push(IdRun {
                                    start: id.plus(off),
                                    ..*run
                                });
                            } else {
                                a.prov_rows.push(ProvRow {
                                    client,
                                    start: id.clock + off,
                                    end: id.clock + off + run.units,
                                    root: (run.start.client, run.start.clock),
                                });
                                roots.push(*run);
                            }
                            off += run.units;
                        }
                        roots
                    }
                    None => Ids::fresh(prov.units(), &h.insert, id),
                };
                pairs.push((deleted, inserted));
                ins.push(Inserted {
                    id,
                    roots: put_back,
                });
            }
            {
                prof!("session.prov_apply");
                prov.apply(&root, &before, &hunks, &ins);
            }
            {
                prof!("session.record");
                a.record.push(record_root(
                    &root,
                    &before,
                    after.is_empty(),
                    &hunks,
                    Some(&pairs),
                ));
                a.regions
                    .extend(Region::of_change(&root, &before, &hunks, Some(pairs)));
            }
            {
                prof!("session.claims");
                // the owner's own edit touching a claim ends it once durable (unless held)
                let fates = awareness::claim_fates(&st.aware.claims, &root, &told, &pid);
                for (c, f) in st.aware.claims.iter_mut().zip(&fates) {
                    if c.pid == pid && !c.hold && f.touched {
                        c.edited = true;
                    }
                }
                // ... and the reserved waiter's own edit there uses its reservation
                for r in st.aware.reservations.iter_mut() {
                    if r.pid == pid && r.touched_by(&root, &told) {
                        r.edited = true;
                    }
                }
            }
            {
                prof!("session.carry");
                Self::carry(st, &root, &told, &hunks, &pid);
            }
            prof!("session.summary");
            a.changed
                .extend(summary::changed_lines(&root, &after, &told));
            let (ad, rm) = summary::line_counts(&before, &after, &told);
            a.added += ad;
            a.removed += rm;
            let delta: isize = told
                .iter()
                .map(|h| h.insert.len() as isize - (h.end - h.start) as isize)
                .sum();
            let last = told.last().expect("non-empty");
            a.last_end = Some((root.clone(), (last.end as isize + delta) as usize));
            let after = SharedText::new(after);
            if crate::beta_plant::planted("shared-text-written-in-place") {
                plant_shared_text_written(st, &before, &after);
            }
            st.texts[ti].1 = after;
            a.roots.push((root, told));
        }
        if let Some(n) = breaks {
            st.file_cap.record(&self.schema, &st.texts, n);
        }
        st.prov = Some(prov);
        prof!("session.revert_stage");
        // the revert index has been carried past this change: add its own regions
        if let Some(ix) = st.reverts.as_mut() {
            let r: Vec<(String, usize, usize)> = a
                .regions
                .iter()
                .map(|g| (g.root.clone(), g.start, g.end))
                .collect();
            ix.stage(&r);
        }
        Ok(Some(a))
    }

    /// Each client ID's owner, from the store's client table, built on first need: the one
    /// place the session reads ownership from (D1, and agent client-ID reuse).
    fn owners(&self, st: &mut State) -> Result<()> {
        if st.owners.is_none() {
            let o = self
                .store(st)?
                .clients_of(self.doc_id)?
                .into_iter()
                .collect();
            st.owners = Some(o);
        }
        Ok(())
    }

    /// The pack's token rule for D1, or the test-only mutant's.
    fn d1_tokens(&self) -> crate::text::lines::Tokens {
        #[cfg(any(test, feature = "differential"))]
        if crate::differential::d1_mutant() == crate::differential::D1Mutant::RewriteWholeLine {
            return crate::text::lines::Tokens::Lines;
        }
        self.pack.tokens()
    }

    /// The provenance map, built on first need ([`Self::rebuild_prov`]): O(doc) once per
    /// load (and after a purge or a recovery), then kept exact by every change the session
    /// applies, its own and outside edits alike.
    fn prov<'a>(&self, st: &'a mut State) -> Result<&'a mut Prov> {
        if st.prov.is_none() {
            timed!(ProvRebuild);
            st.prov = Some(self.rebuild_prov(st)?);
        }
        Ok(st.prov.as_mut().expect("just built"))
    }

    /// The provenance map from scratch, from the engine's blame runs (each live element's
    /// ID: a throwaway replica, O(doc)) and the store's provenance rows (the roots of
    /// restored elements). The cold path, and the oracle blame's runtime check and the
    /// differential test compare the kept map with. Changes nothing.
    fn rebuild_prov(&self, st: &State) -> Result<Prov> {
        let store = self.store(st)?.clone();
        Self::prov_from(self.doc_id, &st.doc, &st.texts, &store)
    }

    /// [`Self::rebuild_prov`] from a doc and its texts that needn't be the session's (blame's
    /// off-lock check builds from a copy of the doc, v0.9.7). Provenance rows are written
    /// once, with the change that inserts their elements, and only deleted with the doc, so
    /// the store answers the same for a doc's elements whenever it is read after the doc's
    /// changes were committed.
    pub(super) fn prov_from(
        doc_id: DocId,
        doc: &impl crate::doc::BlameSource,
        texts: &[(&'static str, SharedText)],
        store: &DocStore,
    ) -> Result<Prov> {
        let broken = |why: &str| SessionError::Doc(DocError::Apply(format!("provenance: {why}")));
        let mut built = Vec::with_capacity(texts.len());
        for (root, text) in texts {
            let runs = {
                prof!("prov.blame_runs");
                doc.blame_runs(root)?
            };
            let mut q = Vec::with_capacity(runs.len());
            let mut at = 0usize;
            for r in &runs {
                let e = at + r.bytes;
                let t = text
                    .get(at..e)
                    .ok_or_else(|| broken("the engine's runs don't fit the text"))?;
                q.push((r.client, r.clock, r.clock + doc.units().of(t)));
                at = e;
            }
            if at != text.len() {
                return Err(broken("the engine's runs don't cover the text"));
            }
            let rows = {
                prof!("prov.rows");
                store.provenance_rows(doc_id, &q, doc.max_clock())?
            };
            built.push((
                *root,
                text.as_str(),
                super::prov::live_runs(doc.units(), text, &runs, &rows),
            ));
        }
        Ok(Prov::build(doc.units(), built))
    }

    /// Carry every stored position through a change to `root` by `typist`: carets, views,
    /// claims and reservations through its text hunks (`hunks`, the authored ones, as the
    /// channel reports them), undo regions and revert records through its element hunks
    /// (`elems`: D1's widened hunks, v0.9.7) (who takes text typed where two participants'
    /// claims meet: [`awareness::claim_fates`]).
    fn carry(st: &mut State, root: &str, hunks: &[Hunk], elems: &[Hunk], typist: &str) {
        for m in &mut st.members {
            if let Some(c) = m.cursor.as_mut().filter(|c| c.root == root) {
                c.anchor = position::transform(c.anchor, hunks, Bias::After);
                c.head = position::transform(c.head, hunks, Bias::After);
            }
            if let Some((_, s, e)) = m.view.as_mut().filter(|v| v.0 == root) {
                *s = position::transform(*s, hunks, Bias::Before);
                *e = position::transform(*e, hunks, Bias::After).max(*s);
            }
            if let Some((_, s, e)) = m.edited.as_ref().filter(|v| v.0 == root) {
                match awareness::carry_edit_span(*s, *e, hunks) {
                    Some(span) => {
                        let ed = m.edited.as_mut().expect("just read");
                        (ed.1, ed.2) = span;
                    }
                    None => m.edited = None,
                }
            }
        }
        let fates = awareness::claim_fates(&st.aware.claims, root, hunks, typist);
        for (c, f) in st.aware.claims.iter_mut().zip(fates) {
            if c.root == root {
                c.carry(hunks, f);
            }
        }
        for r in st.aware.reservations.iter_mut().filter(|r| r.root == root) {
            r.carry(hunks);
        }
        // undo regions and revert records are carried at element identity: through the
        // change as the engine made it (D1's widened hunks), so a region whose elements
        // were rewritten sees them go
        for (pid, h) in st.hist.iter_mut() {
            for b in h.undo.iter_mut().chain(h.redo.iter_mut()) {
                b.transform(root, elems);
            }
            // undo spec U17's run (v1.20): a change that isn't the pid's own run ends it for
            // every redo entry of theirs; their run's regions are never carried (the plant
            // `run-not-ended-by-a-change`, test builds: the run kept through any change)
            if st.run_of.as_ref() != Some(pid)
                && !crate::beta_plant::planted("run-not-ended-by-a-change")
            {
                h.redo.iter_mut().for_each(|b| b.run = None);
            }
        }
        if let Some(ix) = st.reverts.as_mut() {
            ix.carry(root, elems);
        }
    }

    /// Send a [`SettingsChanged`] to every settings subscriber; one that is full or gone is
    /// cut off.
    fn broadcast_settings(st: &mut State, ev: &SettingsChanged) {
        st.settings_subs
            .retain(|(_, tx)| match tx.try_send(ev.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            });
    }

    /// Send an event to every subscriber; one that is full or gone is cut off.
    fn broadcast(st: &mut State, ev: &ChangeEvent) {
        if st.watch.active() {
            st.watch.hold(ev);
        }
        let handles = &mut st.handles;
        st.subs.retain(|(_, app, tx)| {
            let ev = match app {
                Some(v) => handles.lens(v).change(ev.clone()),
                None => ev.clone(),
            };
            match tx.try_send(ev) {
                Ok(()) => true,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            }
        });
    }

    /// `out` as `conn` may see it: an App viewer's goes through its handles (`f` for the
    /// value; a refusal naming someone else, by handle). Anyone else's is unchanged.
    pub(super) fn for_viewer<T>(
        &self,
        conn: ConnId,
        out: Result<T>,
        f: impl FnOnce(&mut super::handles::Lens<'_>, T) -> T,
    ) -> Result<T> {
        let Ok(mut st) = self.lock_for(conn) else {
            return out;
        };
        let Some(i) = st.members.iter().position(|m| m.conn == conn) else {
            return out;
        };
        let Some(v) = Self::app_viewer(&st, i) else {
            return out;
        };
        let mut lens = st.handles.lens(&v);
        match out {
            Ok(t) => Ok(f(&mut lens, t)),
            Err(e) => Err(lens.error(e)),
        }
    }

    /// A tool run's output (`run_tool_with`) as `conn` may see it: an App viewer's names
    /// the others by handle. Its notes are lensed where they are made (`batch_notes`), and a
    /// grid verb's printed attributions under the verb's lock (`LockedHistory`); the rest
    /// here.
    pub(crate) fn tool_output_as_seen(
        &self,
        conn: ConnId,
        out: std::result::Result<crate::tools::ToolOutput, crate::tools::ToolRunError>,
    ) -> std::result::Result<crate::tools::ToolOutput, crate::tools::ToolRunError> {
        use crate::tools::ToolRunError;
        let Ok(mut st) = self.lock_for(conn) else {
            return out;
        };
        let Some(i) = st.members.iter().position(|m| m.conn == conn) else {
            return out;
        };
        let Some(v) = Self::app_viewer(&st, i) else {
            return out;
        };
        let mut l = st.handles.lens(&v);
        match out {
            Ok(mut o) => {
                if let Some(f) = o.fence.as_mut() {
                    f.contributors = std::mem::take(&mut f.contributors)
                        .into_iter()
                        .map(|p| l.pid(&p))
                        .collect();
                }
                if let Some(fe) = o.for_edit.take() {
                    o.for_edit = Some(Box::new(match *fe {
                        awareness::ForEdit::Claimed(c) => awareness::ForEdit::Claimed(l.claim(c)),
                        awareness::ForEdit::Conflict(c) => awareness::ForEdit::Conflict(l.claim(c)),
                        awareness::ForEdit::NotTaken(e) => awareness::ForEdit::NotTaken(l.error(e)),
                    }));
                }
                if let Some(c) = o.changed.as_mut() {
                    for h in &mut c.hidden {
                        h.relabel(|p| l.pid(p));
                    }
                }
                Ok(o)
            }
            Err(ToolRunError::Session(e)) => Err(ToolRunError::Session(l.error(e))),
            Err(e) => Err(e),
        }
    }

    /// `q` with an App viewer's handles (`--by p2`, `--on-behalf-of p1`) turned back into
    /// pids; anyone else's unchanged.
    pub(super) fn unhandle_query(&self, conn: ConnId, q: &LogQuery) -> LogQuery {
        let mut q = q.clone();
        let Ok(mut st) = self.lock_for(conn) else {
            return q;
        };
        let Some(i) = st.members.iter().position(|m| m.conn == conn) else {
            return q;
        };
        let Some(v) = Self::app_viewer(&st, i) else {
            return q;
        };
        let l = st.handles.lens(&v);
        q.by = q.by.map(|b| l.unpid(&b));
        q.on_behalf_of = q.on_behalf_of.map(|b| l.unpid(&b));
        q
    }

    /// Member `i`'s pid when it is an App viewer (it sees handles, never pids).
    fn app_viewer(st: &State, i: usize) -> Option<String> {
        let m = &st.members[i];
        (m.p.kind == ParticipantKind::App).then(|| m.p.pid.clone())
    }

    /// Distinct pids with presence (not watching).
    fn participant_count(st: &State) -> usize {
        let mut p: Vec<&str> = st
            .members
            .iter()
            .filter(|m| !m.watcher)
            .map(|m| m.p.pid.as_str())
            .collect();
        p.sort_unstable();
        p.dedup();
        p.len()
    }

    /// Distinct pids watching past `participants_max`.
    fn watching_count(st: &State) -> usize {
        let mut p: Vec<&str> = st
            .members
            .iter()
            .filter(|m| m.watcher)
            .map(|m| m.p.pid.as_str())
            .collect();
        p.sort_unstable();
        p.dedup();
        p.len()
    }

    /// Whether every commit of the store so far is on disk (`EditResult::durable`): always at
    /// [`crate::store::CommitDurability::Immediate`].
    fn durable_now(&self, st: &State) -> bool {
        self.store(st).is_ok_and(|s| s.all_durable())
    }

    /// After a failed store write: rebuild from the store so memory matches what is durable.
    /// Carets, views and undo history are reset (they were moved by a change that didn't
    /// land). If the reload fails too, the session closes.
    fn recover(&self, st: &mut State, error: &str) {
        // grouped commits: a commit failed at the disk and the store waits to be reopened; the
        // session manager reloads every live doc then (`SessionManager::tick`), this one too
        if self.store(st).is_ok_and(|s| s.rollback_pending()) {
            return;
        }
        self.reload(st, Reload::Failed(error));
    }

    /// Grouped commits, after the store was reopened at its durable prefix
    /// ([`super::SessionManager::tick`]): the doc reloaded from it as after a failed store write
    /// ([`Session::recover`]), and [`AuditEvent::RolledBack`] raised. A doc whose reload fails
    /// closes.
    pub(crate) fn reload_rolled_back(&self) {
        // not [`Session::lock`]: the doc is behind the store's rollback epoch, which it refuses
        let Ok(mut st) = self.lock_any() else { return };
        if st.closed.is_some() || st.store.as_ref().is_some_and(|s| s.rollback_pending()) {
            return;
        }
        // the plant: a native doc alone is reloaded
        if crate::beta_plant::planted("rollback-skips-yrs") && !st.doc.is_native() {
            return;
        }
        self.reload(&mut st, Reload::RolledBack);
    }

    /// After the doc reloaded at the store's durable state (grouped commits, a commit failed at
    /// the disk): every connection closes ([`LeaveReason::RolledBack`]) and joins again. The lost
    /// changes reached other members, so no connection goes on from a text that held them. On a
    /// native doc nor does its writer: the lost changes may have reached a peer, and the client
    /// mints keys under it, so the recovery retired every reusable writer (`store/seq_floor.rs`)
    /// and each joins under a fresh one; on the standard engine a person's or an agent's is theirs
    /// to take again. The doc's next version is past every lost one; and no version read
    /// before is a base any more.
    fn after_rollback(&self, st: &mut State) -> Result<()> {
        // the plant: the members stay, on the text that held the lost changes
        if !crate::beta_plant::planted("rollback-keeps-connections") {
            for i in (0..st.members.len()).rev() {
                self.remove_member(st, i, LeaveReason::RolledBack);
            }
        }
        let store = self.store(st)?.clone();
        st.read_bases.clear();
        st.owners = None;
        st.lost_through = store.lost_through(self.doc_id)?;
        st.reusable_clients = store.reusable_clients(self.doc_id)?;
        if self.config.reuse_person_writers {
            st.writers = writers::Writers::load(&store, self.doc_id, st.version, self.now())?;
        }
        st.lives = lives::Lives::load(&store, self.doc_id)?;
        Ok(())
    }

    fn reload(&self, st: &mut State, why: Reload<'_>) {
        let reloaded = (|| -> Result<_> {
            let store = self.store(st)?;
            // before any read, as at the load (`State::store_epoch`)
            let epoch = store.rollback_epoch();
            let meta = store.meta(self.doc_id)?;
            // on the engine its stamp names; a native doc's records the store holds (its
            // pending ones, never committed, are dropped with the old instance)
            let loaded = native::load_doc(
                store,
                self.doc_id,
                &meta,
                self.schema,
                &self.config,
                &self.keys,
            )?;
            let texts = texts_of(&loaded.doc, &self.schema)?;
            Ok((texts, loaded, epoch))
        })();
        match reloaded {
            Ok((texts, loaded, epoch)) => {
                let version = loaded.version;
                st.store_epoch = epoch;
                st.doc = loaded.doc;
                let owned = st.texts_owned;
                st.doc.set_session_texts(owned);
                st.texts = texts;
                st.version = version;
                // reloaded: any field may differ from what a range was set on
                self.elem_presence_after(st, None);
                st.log_entries = loaded.log.0;
                st.log_bytes = loaded.log.1;
                for m in &mut st.members {
                    m.cursor = None;
                    m.view = None;
                    m.edited = None;
                    m.grid = Default::default();
                }
                #[cfg(any(test, feature = "differential"))]
                let keep = crate::differential::mark_mutant()
                    == Some(crate::differential::MarkMutant::RecoverKeepsClaims);
                #[cfg(not(any(test, feature = "differential")))]
                let keep = false;
                if !keep {
                    self.end_all_claims(st, awareness::ClaimEnd::Reset);
                }
                for h in st.hist.values_mut() {
                    h.undo.clear();
                    h.redo.clear();
                    h.bytes = 0;
                }
                st.loaded_seq = version;
                st.reverts = None;
                st.prov = None;
                st.grid_size = None;
                st.keyed_size = None;
                // the doc is the store's again: the live view (kept only by changes that
                // landed) still holds it at its version; at another, it is built afresh
                if st.live_view_seq() != Some(version) {
                    Self::drop_live_view(st);
                }
                // the pack's verb state is built again from the reloaded doc
                st.verb_state = None;
                self.reload_disk(st);
                self.emit(match why {
                    Reload::Failed(error) => AuditEvent::Recovered {
                        key: st.key.clone(),
                        error: error.to_owned(),
                    },
                    Reload::RolledBack => AuditEvent::RolledBack {
                        key: st.key.clone(),
                        lost_from: version + 1,
                        durable_seq: version,
                    },
                });
                if matches!(why, Reload::RolledBack) {
                    if let Err(e) = self.after_rollback(st) {
                        st.closed = Some(SessionError::Broken(format!(
                            "a commit failed at the disk; reloading from the store failed: {e}"
                        )));
                    }
                }
            }
            Err(e) => {
                let error = match why {
                    Reload::Failed(error) => error,
                    Reload::RolledBack => "a commit failed at the disk",
                };
                st.closed = Some(SessionError::Broken(format!(
                    "{error}; reloading from the store failed: {e}"
                )));
                st.store = None;
                st.subs.clear();
                st.watch.clear();
                st.roster.close();
            }
        }
    }

    fn maybe_compact(&self, st: &mut State) {
        if compact_due(&self.config, st.log_entries, st.log_bytes, st.state_bytes) {
            self.compact(st);
        }
    }

    fn compact(&self, st: &mut State) {
        // a native doc's compaction is the engine's cut, which the manager's cut queue runs
        // (`live/native_cut.rs`): its log isn't folded into a kit snapshot
        if st.doc.is_native() {
            return;
        }
        // never compact from a doc that can't be trusted: reload it instead
        let state = match st.doc.encode_state() {
            Ok(s) => s,
            Err(e) => {
                self.emit(AuditEvent::CompactFailed {
                    key: st.key.clone(),
                    error: e.to_string(),
                });
                self.recover(st, &e.to_string());
                return;
            }
        };
        let res = self.store(st).and_then(|s| {
            let window = self.config.live_window_events;
            Ok(s.compact_keeping(self.doc_id, st.version, &state, window)?)
        });
        match res {
            Ok(()) => {
                st.log_entries = 0;
                st.log_bytes = 0;
                st.state_bytes = state.len() as u64;
            }
            Err(e) => self.emit(AuditEvent::CompactFailed {
                key: st.key.clone(),
                error: e.to_string(),
            }),
        }
    }

    // ----- approvals (on-behalf changes) -----

    /// Settle the approval of change `seq`, made by an assistant agent on behalf of a person:
    /// `Approved` or `Declined`, once. Only that person may do it: any other connection gets
    /// [`SessionError::Forbidden`] with [`Need::Approver`] (and an [`AuditEvent::Refused`]).
    /// Needs read. The change itself is never held or undone by this; a declined change is
    /// reversed only by an explicit edit, a restore, or the agent's own undo.
    ///
    /// Errors: [`SessionError::NoApproval`] when `seq` wasn't made on anyone's behalf;
    /// [`SessionError::BadApproval`] for `Pending`, or for a change already settled the other
    /// way. Settling it again the same way returns the record unchanged.
    pub fn set_approval(&self, conn: ConnId, seq: Seq, state: ApprovalState) -> Result<Approval> {
        let out = self.set_approval_inner(conn, seq, state);
        self.for_viewer(conn, out, |l, a| l.approval(a))
    }

    fn set_approval_inner(&self, conn: ConnId, seq: Seq, state: ApprovalState) -> Result<Approval> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::Approve, now)?;
        let pid = st.members[i].p.pid.clone();
        let store = self.store(&st)?.clone();
        let Some(cur) = store.approval(self.doc_id, seq)? else {
            return Err(SessionError::NoApproval { seq });
        };
        if cur.on_behalf_of != pid {
            self.emit(AuditEvent::Refused {
                key: st.key.clone(),
                pid,
                action: Action::Approve,
                need: Need::Approver,
            });
            return Err(SessionError::Forbidden {
                need: Need::Approver,
            });
        }
        if state == ApprovalState::Pending {
            return Err(SessionError::BadApproval(
                "an approval can only be settled as approved or declined".into(),
            ));
        }
        match cur.state {
            ApprovalState::Pending => {}
            s if s == state => return Ok(cur),
            s => {
                return Err(SessionError::BadApproval(format!(
                    "change {seq} was already settled as {s:?}"
                )))
            }
        }
        let new = cur.settled(state, pid.clone(), now);
        store.set_approval(self.doc_id, seq, &new)?;
        self.emit(AuditEvent::Approval {
            key: st.key.clone(),
            seq,
            pid,
            state,
        });
        Ok(new)
    }

    /// The approval record of change `seq` (`None` when it wasn't made on anyone's behalf).
    /// Needs read; and [`Rights::history`] unless the caller is the change's author or the
    /// person it was made for.
    pub fn approval(&self, conn: ConnId, seq: Seq) -> Result<Option<Approval>> {
        let out = self.approval_inner(conn, seq);
        self.for_viewer(conn, out, |l, v| v.map(|a| l.approval(a)))
    }

    fn approval_inner(&self, conn: ConnId, seq: Seq) -> Result<Option<Approval>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::ReadApproval, now)?;
        let pid = st.members[i].p.pid.clone();
        let a = self.store(&st)?.approval(self.doc_id, seq)?;
        if a.as_ref()
            .is_some_and(|a| a.author == pid || a.on_behalf_of == pid)
        {
            return Ok(a);
        }
        self.admit(&mut st, conn, Need::History, Action::ReadApproval, now)?;
        Ok(a)
    }

    /// Approval records of this doc, oldest change first (`log --pending`). With
    /// [`Rights::history`], all of them; without, only those where the caller is the author
    /// or the person the change was made for. Needs read.
    pub fn approvals(&self, conn: ConnId) -> Result<Vec<(Seq, Approval)>> {
        let out = self.approvals_inner(conn);
        self.for_viewer(conn, out, |l, v| {
            v.into_iter().map(|(id, a)| (id, l.approval(a))).collect()
        })
    }

    fn approvals_inner(&self, conn: ConnId) -> Result<Vec<(Seq, Approval)>> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        let i = self.admit(&mut st, conn, Need::Read, Action::ReadApproval, now)?;
        let (pid, history) = (st.members[i].p.pid.clone(), st.members[i].rights.history);
        let mut all = self.store(&st)?.approvals(self.doc_id)?;
        if !history {
            all.retain(|(_, a)| a.author == pid || a.on_behalf_of == pid);
        }
        Ok(all)
    }

    /// Tests only: who can write as which client ID (the one-writer invariant,
    /// `one_writer_tests`): the live doc's clocks with each client's owner in the store, the
    /// disk replica's clocks and the outside-edit client (when the doc has a file), and the
    /// present connections' clients.
    #[cfg(test)]
    pub(crate) fn writers_for_tests(&self) -> Result<super::one_writer_tests::Writers> {
        let mut st = self.lock()?;
        // a Yrs text doc's replica holds its texts (v0.23): its clocks are the stored synced
        // state's
        let yrs_texts =
            !st.doc.is_native() && st.disk.as_ref().is_some_and(|d| d.replica.is_text());
        let replica = if yrs_texts {
            Some(self.synced_doc_from_store(&mut st)?.clocks_for_tests())
        } else {
            match st.disk.as_mut() {
                Some(d) => Some(d.replica.get()?.clocks_for_tests()),
                None => None,
            }
        };
        let store = self.store(&st)?.clone();
        let live = st
            .doc
            .clocks_for_tests()
            .into_iter()
            .map(|(c, k)| Ok((c, k, store.client_owner(self.doc_id, c)?)))
            .collect::<Result<Vec<_>>>()?;
        Ok(super::one_writer_tests::Writers {
            live,
            replica,
            external: st.disk.as_ref().and_then(|d| d.external_client),
            external_owned: store.client_owned_by(self.doc_id, EXTERNAL_PID)?,
            members: st
                .members
                .iter()
                .map(|m| (m.p.pid.clone(), m.client))
                .collect(),
        })
    }

    /// Test builds only (the `differential` feature): the disk sync state the session holds in
    /// memory, as bytes: the disk replica's encoded state, then each update it is still to
    /// catch up with (v0.9.7). Empty without a file. The erasure tests scan it.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn disk_memory_for_tests(&self) -> Result<Vec<Vec<u8>>> {
        let mut st = self.lock()?;
        let Some(d) = st.disk.as_mut() else {
            return Ok(Vec::new());
        };
        let mut out = vec![match d.replica.texts()? {
            // a text doc's replica: its texts
            Some(t) => text_replica::encode_texts(t),
            None => d.replica.get()?.encode_state()?,
        }];
        out.extend(d.catch_up.iter().flatten().cloned());
        Ok(out)
    }

    /// Tests only: lose the last update the disk replica is to catch up with (a bug the
    /// write-back's check must catch).
    #[cfg(test)]
    pub(crate) fn lose_catch_up_for_tests(&self) -> Result<bool> {
        let mut st = self.lock()?;
        Ok(st
            .disk
            .as_mut()
            .and_then(|d| d.catch_up.as_mut())
            .and_then(|c| c.pop())
            .is_some())
    }

    /// Tests only: the live doc's encoded state, the disk replica's, whether the replica is
    /// in step (its catch-up list known), and the stored synced state.
    #[cfg(test)]
    pub(crate) fn writeback_state_for_tests(&self) -> Result<WritebackState> {
        let mut st = self.lock()?;
        let live = st.doc.encode_state()?;
        let replica = match st.disk.as_mut() {
            Some(d) => Some(match d.replica.texts()? {
                // a text doc's replica: its texts
                Some(t) => text_replica::encode_texts(t),
                None => d.replica.get()?.encode_state()?,
            }),
            None => None,
        };
        let known = st.disk.as_ref().is_some_and(|d| d.catch_up.is_some());
        let stored = self
            .store(&st)?
            .sync_states(self.doc_id)?
            .0
            .map(|s| s.state);
        Ok((live, replica, known, stored))
    }

    /// Tests only (v0.23): what the disk replica holds now, without decoding it: `"text"` (the
    /// file's texts), `"stored-text"` (a text doc's stored state, not decoded yet), `"doc"` (a
    /// decoded engine doc), `"stored"` (a doc's stored state, not decoded yet); and the bytes
    /// it holds (the texts', or the encoded state's; a decoded doc's encoding). `None` without
    /// a file.
    #[cfg(test)]
    pub(crate) fn disk_replica_kind_for_tests(&self) -> Result<Option<(&'static str, usize)>> {
        let st = self.lock()?;
        let Some(d) = st.disk.as_ref() else {
            return Ok(None);
        };
        Ok(Some(match &d.replica {
            Replica::Text(t) => ("text", t.iter().map(|(_, x)| x.len()).sum()),
            Replica::Stored {
                state,
                texts_only: true,
                ..
            } => ("stored-text", state.len()),
            Replica::Stored { state, .. } => ("stored", state.len()),
            Replica::Doc(doc) => ("doc", doc.encode_state()?.len()),
        }))
    }

    /// Tests only: the disk replica's texts (the merge base), every text root's, in schema
    /// order, whatever kind of replica it is (decoded now if it wasn't).
    #[cfg(test)]
    pub(crate) fn disk_replica_texts_for_tests(&self) -> Result<Option<Vec<(String, String)>>> {
        let mut st = self.lock()?;
        let roots: Vec<&'static str> = self
            .schema
            .roots
            .iter()
            .filter(|(_, k)| *k == Kind::Text)
            .map(|(r, _)| *r)
            .collect();
        let Some(d) = st.disk.as_mut() else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(roots.len());
        for r in roots {
            out.push((r.to_owned(), d.replica.text(r)?.as_str().to_owned()));
        }
        Ok(Some(out))
    }

    /// Tests only: whether the disk replica's texts (`.0`) and the newest read base's (`.1`)
    /// are the live texts' own allocations, every text root's (`None`: no text-only replica in
    /// memory; no read base). Reads only: nothing is decoded.
    #[cfg(test)]
    pub(crate) fn text_sharing_for_tests(&self) -> Result<(Option<bool>, Option<bool>)> {
        let st = self.lock()?;
        let same = |held: &[(&'static str, SharedText)]| {
            held.len() == st.texts.len()
                && held
                    .iter()
                    .zip(&st.texts)
                    .all(|((r, a), (l, b))| r == l && Arc::ptr_eq(a, b))
        };
        let replica = match st.disk.as_ref().map(|d| &d.replica) {
            Some(Replica::Text(t)) => Some(same(t)),
            _ => None,
        };
        let read_base = st.read_bases.back().map(|b| same(&b.texts));
        Ok((replica, read_base))
    }

    /// Tests only: the texts of the read base kept at `version`, every text root's, in schema
    /// order (`None`: none kept at that version).
    #[cfg(test)]
    pub(crate) fn read_base_texts_for_tests(
        &self,
        version: Seq,
    ) -> Result<Option<Vec<(String, String)>>> {
        let st = self.lock()?;
        Ok(st
            .read_bases
            .iter()
            .find(|b| b.version == version)
            .map(|b| {
                b.texts
                    .iter()
                    .map(|(r, t)| ((*r).to_owned(), t.as_str().to_owned()))
                    .collect()
            }))
    }

    /// Tests only (v0.23): replace the synced state the store keeps with one holding `append`
    /// at the end of the first text root (a fresh client's edit on it), as a stale or foreign
    /// row would, leaving the session's memory as it is; with `record`, the session also takes
    /// its length as the one it synced (so only the texts differ). The on-demand decode must
    /// refuse it.
    #[cfg(test)]
    pub(crate) fn plant_synced_row_for_tests(&self, append: &str, record: bool) -> Result<()> {
        let mut st = self.lock()?;
        let st = &mut *st;
        let store = self.store(st)?.clone();
        let row = store
            .sync_states(self.doc_id)?
            .0
            .ok_or_else(|| SessionError::BadPath("no synced state".into()))?;
        let mut doc = Doc::load(self.schema, &row.state)?;
        let root = self
            .schema
            .roots
            .iter()
            .find(|(_, k)| *k == Kind::Text)
            .map(|(r, _)| *r)
            .ok_or_else(|| SessionError::BadPath("no text root".into()))?;
        let end = doc.text(root)?.len();
        doc.edit_as(
            mint_client_id(),
            &[Edit::Text {
                root: root.to_owned(),
                hunks: vec![Hunk {
                    start: end,
                    end,
                    insert: append.to_owned(),
                }],
            }],
        )?;
        let sync = SyncState {
            hash: row.hash,
            seq: row.seq,
            state: doc.encode_state()?,
        };
        let meta = store.meta(self.doc_id)?;
        store.commit_disk(self.doc_id, st.version + 1, &[], &[], &[], &meta, &sync)?;
        if record {
            if let Some(d) = st.disk.as_mut() {
                d.replica_bytes = sync.state.len() as u64;
            }
        }
        Ok(())
    }

    /// Tests only (v0.24): `pid`'s undo batches, oldest first: `(regions, region slots, the
    /// budget's bytes, every text and hunk list trimmed to its length)`.
    #[cfg(test)]
    pub(crate) fn undo_slots_for_tests(
        &self,
        pid: &str,
    ) -> Result<Vec<(usize, usize, usize, bool)>> {
        let st = self.lock()?;
        let Some(h) = st.hist.get(pid) else {
            return Ok(Vec::new());
        };
        Ok(h.undo
            .iter()
            .map(|b| {
                let trimmed = b.regions.iter().all(|r| {
                    r.before.capacity() == r.before.len()
                        && r.after.capacity() == r.after.len()
                        && r.ours.capacity() == r.ours.len()
                        && r.theirs.capacity() == r.theirs.len()
                });
                (b.regions.len(), b.regions.capacity(), b.bytes(), trimmed)
            })
            .collect())
    }

    /// Tests only (v0.24): the bytes `pid`'s history counts against the budget.
    #[cfg(test)]
    pub(crate) fn undo_bytes_for_tests(&self, pid: &str) -> Result<usize> {
        Ok(self.lock()?.hist.get(pid).map_or(0, |h| h.bytes))
    }

    /// Tests only (v0.24): the bytes of text the live doc's engine keeps of its own (a Yrs
    /// doc's text cache; 0 when the session owns its texts).
    #[cfg(test)]
    pub(crate) fn engine_text_cache_bytes_for_tests(&self) -> Result<usize> {
        Ok(self.lock()?.doc.text_cache_bytes_for_tests())
    }

    /// Tests only: how many times the disk replica was brought forward by its catch-up list
    /// (no reload), write-backs and outside saves alike.
    #[cfg(test)]
    pub(crate) fn replica_caught_up_for_tests(&self) -> Result<u64> {
        Ok(self.lock()?.disk.as_ref().map_or(0, |d| d.caught_up))
    }

    /// Tests only (v0.24): make the session's own text for `root` a wrong one (a session that
    /// owns its texts plans edits on it).
    #[cfg(test)]
    pub(crate) fn corrupt_session_text_for_tests(&self, root: &str, text: &str) -> Result<()> {
        let mut st = self.lock()?;
        if let Some(t) = st.texts.iter_mut().find(|(r, _)| *r == root) {
            t.1 = SharedText::new(text.to_owned());
        }
        Ok(())
    }

    /// Tests only (feature `native`): the live native doc's memory takes a change its records
    /// never get (`root` rewritten as `conn`'s member, the record dropped), and the kept
    /// provenance map is dropped, so the next blame builds it from that memory. Blame's sampled
    /// check (a copy loaded from the records) must find the two apart.
    #[cfg(all(test, feature = "native"))]
    pub(crate) fn rewrite_unrecorded_for_tests(&self, conn: ConnId, root: &str) -> Result<()> {
        let mut st = self.lock()?;
        let by = st
            .members
            .iter()
            .find(|m| m.pres.conn == conn)
            .map(|m| m.client)
            .expect("a member");
        st.doc.rewrite_unrecorded_for_tests(root, by)?;
        st.prov = None;
        Ok(())
    }

    /// Tests only: make the live doc's engine cache hold a wrong text for `root`.
    #[cfg(test)]
    pub(crate) fn corrupt_text_cache_for_tests(&self, root: &str, text: &str) -> Result<()> {
        self.lock()?.doc.corrupt_text_cache_for_tests(root, text);
        Ok(())
    }

    /// Tests only: apply a raw update to the live doc, as a bug or a damaged log would.
    #[cfg(test)]
    pub(crate) fn apply_raw_for_tests(&self, update: &[u8]) -> Result<()> {
        let mut st = self.lock()?;
        st.prov = None;
        if let Some(d) = st.disk.as_mut() {
            d.catch_up = None;
        }
        Ok(st.doc.apply_trusted(update)?)
    }

    // ----- for the manager -----

    /// The pack's own verb `name` ([`Pack::verbs`]), when `name` isn't a kit verb.
    /// Whether `conn` is an agent's connection (agents' positional edits are checked); a
    /// connection that isn't joined: no (the verb's admission refuses it).
    pub(crate) fn is_agent(&self, conn: ConnId) -> bool {
        self.lock_for(conn).is_ok_and(|st| {
            st.members
                .iter()
                .any(|m| m.conn == conn && m.p.kind == ParticipantKind::Agent)
        })
    }

    pub(crate) fn pack_verb(&self, name: &str) -> Option<crate::tools::PackVerb> {
        if crate::tools::is_kit_verb(name) {
            return None;
        }
        self.pack.verbs().iter().find(|v| v.name() == name).copied()
    }

    /// The pack's own verb `argv` names: a two-word name (`row insert`) first, then
    /// `argv[0]`; never when `argv[0]` is a kit verb.
    pub(crate) fn pack_verb_for(&self, argv: &[String]) -> Option<crate::tools::PackVerb> {
        let first = argv.first()?;
        if crate::tools::is_kit_verb(first) {
            return None;
        }
        if let Some(second) = argv.get(1) {
            let two = format!("{first} {second}");
            if let Some(v) = self.pack.verbs().iter().find(|v| v.name() == two) {
                return Some(*v);
            }
        }
        self.pack
            .verbs()
            .iter()
            .find(|v| v.name() == first)
            .copied()
    }

    /// The doc's pack.
    pub(crate) fn pack(&self) -> &dyn Pack {
        self.pack.as_ref()
    }

    /// The pack and the doc's codec settings now: what a structured verb's
    /// [`crate::tools::VerbCtx`] decodes a block and maps lines with.
    pub(crate) fn pack_and_codec(&self) -> Result<(Arc<dyn Pack>, Vec<u8>)> {
        let st = self.lock()?;
        Ok((self.pack.clone(), st.codec.clone()))
    }

    /// The doc is a [`crate::table`] (a grid).
    pub(crate) fn is_table(&self) -> bool {
        crate::table::is_table(&self.schema)
    }

    pub(crate) fn schema_name(&self) -> &'static str {
        self.schema.name
    }

    pub(crate) fn last_used_ms(&self) -> u64 {
        self.last_used_ms.load(Ordering::Relaxed)
    }

    /// (participants, memory estimate), or `None` once closed.
    pub(crate) fn pool_info(&self) -> Option<(usize, u64)> {
        let st = self.lock().ok()?;
        Some((st.members.len(), self.estimate(&st)))
    }

    /// Rename under the session's lock, so no edit interleaves with the store's rekey.
    pub(crate) fn rekey(&self, new: DocKey) -> Result<()> {
        let mut st = self.lock()?;
        self.store(&st)?.rekey(self.doc_id, new.clone())?;
        st.key = new;
        Ok(())
    }

    /// The host closes this session ([`super::SessionManager::close`]), members or not: what
    /// the roster owes is delivered, every subscription gets [`RosterEvent::Closed`] last, the
    /// audit names the connections, then it closes as an unload does (a pending write-back
    /// written, claims ended); later calls fail with [`SessionError::Closed`]. Returns the
    /// notes still waiting, for the manager to keep.
    pub(crate) fn close_by_host(
        &self,
        reason: &'static str,
    ) -> HashMap<String, Vec<awareness::Note>> {
        {
            let Ok(mut st) = self.lock_any() else {
                return HashMap::new();
            };
            if st.closed.is_some() {
                return HashMap::new();
            }
            let now = self.host.now_ms();
            self.roster_flush(&mut st, now, true);
            st.roster.end_with(RosterEvent::Closed { reason });
            let connections = st
                .members
                .iter()
                .map(|m| (m.conn, m.p.pid.clone()))
                .collect();
            self.emit(AuditEvent::SessionClosed {
                key: st.key.clone(),
                connections,
                reason,
            });
        }
        self.close(SessionError::Closed { reason }, false)
    }

    /// Close this handle because its doc is being deleted: no write-back, no compaction (the
    /// rows are about to go). Emits [`AuditEvent::DocDeleted`] with the connections that
    /// were in it; later calls fail with [`SessionError::Deleted`].
    pub(crate) fn close_deleted(&self) {
        let Ok(mut st) = self.lock_any() else {
            return; // poisoned: it is dropped with the pool entry
        };
        if st.closed.is_some() {
            return;
        }
        let connections = st
            .members
            .iter()
            .map(|m| (m.conn, m.p.pid.clone()))
            .collect();
        self.emit(AuditEvent::DocDeleted {
            key: st.key.clone(),
            connections,
        });
        st.closed = Some(SessionError::Deleted);
        st.store = None;
        st.subs.clear();
        st.watch.clear();
        st.roster.close();
        st.members.clear();
    }

    /// Close this handle: optionally compact a long log first, then drop the store handle
    /// and subscribers. Later calls fail with `reason`.
    ///
    /// Returns the notes still waiting ([`awareness::NoteKind::Overwritten`]), for the manager
    /// to hand to the next session of this doc: an unload isn't a reason to lose them.
    pub(crate) fn close(
        &self,
        reason: SessionError,
        compact_long_log: bool,
    ) -> HashMap<String, Vec<awareness::Note>> {
        let Ok(mut st) = self.lock_any() else {
            return HashMap::new(); // poisoned: nothing safe to do; it is dropped with the pool entry
        };
        if st.closed.is_some() {
            return HashMap::new();
        }
        // write back what the file doesn't have yet (an error is reported and kept: the
        // changes are in the log, and the next load writes them)
        if st.disk.as_ref().is_some_and(|d| d.dirty_since.is_some()) {
            let now = self.host.now_ms();
            let _ = self.write_back(&mut st, now);
        }
        if compact_long_log
            && st.log_entries > 0
            && st.log_entries >= self.config.unload_compact_entries
        {
            self.compact(&mut st);
        }
        // person-writer leases end (parked, or free for a stateless connection); the rows
        // changed since the last change landed are written
        self.close_writers(&mut st);
        // claims end (waiting hosts are told), then the presence extras go with the session
        self.end_all_claims(&mut st, awareness::ClaimEnd::Left);
        // a text doc's waiting notes go to the manager for the doc's next session; a grid
        // doc's are in its store, and its next session reads them there (`load_notes`)
        let waiting = if self.structured {
            HashMap::new()
        } else {
            std::mem::take(&mut st.aware.pending)
        };
        st.aware = Aware::default();
        st.closed = Some(reason);
        st.store = None;
        st.subs.clear();
        st.watch.clear();
        st.roster.close();
        st.members.clear();
        waiting
    }
}

// ----- disk sync -----

impl Session {
    // --- public: the host reports file events, the kit checks and writes ---

    /// The host's watcher saw the file change (or the host wants a check now): read it and
    /// merge an outside edit in, if there is one. A file holding the kit's own last write
    /// is ignored (an echo). Never writes the file. `Unchanged` for a session without a
    /// file.
    ///
    /// An outside edit is the difference between the file's previous text (the last synced
    /// state) and its new text, applied as [`EXTERNAL_PID`] (`via: "disk"`), with a version
    /// cut before it ([`VersionReason::BeforeExternal`], when the doc moved since the last
    /// version) and after it ([`VersionReason::External`]). Edits not yet written back are
    /// kept: the next write-back writes the merged doc. A merge the pack refuses
    /// ([`Pack::check_merged`]) takes the save whole instead; the version before it holds the
    /// live text it replaced.
    pub fn file_changed(&self) -> Result<DiskCheck> {
        let r = self.file_changed_in();
        self.shown(r)
    }

    fn file_changed_in(&self) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.disk_check(&mut st, now, true)
    }

    /// The stat backup: like [`Session::file_changed`], but reads the file only when its
    /// size, mtime or inode changed since the kit last saw it, or when that last look was
    /// inside the file's mtime tick (git's racy rule: an equal stat can't vouch for a save
    /// made within the filesystem's mtime granularity of it).
    pub fn check_disk(&self) -> Result<DiskCheck> {
        let r = self.check_disk_in();
        self.shown(r)
    }

    fn check_disk_in(&self) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        self.disk_check(&mut st, now, false)
    }

    /// The host paired a rename of this doc's file: from now on it lives at `new_path`
    /// (inside the same root; re-checked like [`super::SessionManager::open_file`]). Then
    /// checks it like [`Session::file_changed`]. Rename the doc's key with
    /// [`super::SessionManager::rekey`].
    pub fn file_moved(&self, new_path: &Path) -> Result<DiskCheck> {
        let r = self.file_moved_in(new_path);
        self.shown(r)
    }

    fn file_moved_in(&self, new_path: &Path) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        let Some(d) = st.disk.as_mut() else {
            return Err(SessionError::BadPath("this session has no file".into()));
        };
        match disk::probe(new_path, &d.root) {
            Ok(Probe::File { .. }) => {}
            Ok(p) => return Err(SessionError::BadPath(probe_problem(new_path, &p))),
            Err(e) => return Err(SessionError::Disk(format!("{}: {e}", new_path.display()))),
        }
        d.path = new_path.to_owned();
        d.stat = None;
        self.disk_check(st, now, true)
    }

    /// `flush`: write the doc to its file now if the file doesn't hold it (after merging any
    /// outside edit first). Needs read. `written` is false when there was nothing to write,
    /// or nothing could be written (`disk` says why: missing or declined).
    pub fn flush(&self, conn: ConnId) -> Result<FlushOutcome> {
        let r = self.flush_in(conn);
        self.shown(r)
    }

    fn flush_in(&self, conn: ConnId) -> Result<FlushOutcome> {
        let now = self.now();
        let mut st = self.lock_for(conn)?;
        self.admit(&mut st, conn, Need::Read, Action::Flush, now)?;
        let written = self.write_back(&mut st, now)?;
        // clean: the file holds the doc, so its keyed hash is the doc's (no second encode at
        // this sync point); otherwise the doc's own rendering
        let synced = st
            .disk
            .as_ref()
            .filter(|d| d.synced_hash.len() == 33)
            .filter(|_| matches!(Self::disk_state(&st), Some(DiskState::Clean)))
            .map(|d| hex(&d.synced_hash[1..]));
        let hash = match synced {
            Some(h) => h,
            None => hex(&hmac(&st.hash_key, &self.render(&st)?)),
        };
        Ok(FlushOutcome {
            written,
            hash,
            disk: Self::disk_state(&st),
        })
    }

    /// `r` as the host may show it: an error's paths made safe: inside this file's
    /// root, relative; elsewhere, `<outside>`.
    fn shown<T>(&self, r: Result<T>) -> Result<T> {
        r.map_err(|e| {
            let root = self
                .lock_any()
                .ok()
                .and_then(|st| st.disk.as_ref().map(|d| d.root.clone()));
            match root {
                Some(root) => e.redacted(&root),
                None => e,
            }
        })
    }

    /// The identity (device and inode) of the file this session syncs with:
    /// a host keys sessions by it as well as by the path. `None` without a file, when the
    /// file is gone, or where the platform has none.
    pub fn file_identity(&self) -> Result<Option<super::disk::FileIdentity>> {
        let at = self
            .lock()?
            .disk
            .as_ref()
            .map(|d| (d.path.clone(), d.root.clone()));
        Ok(at.and_then(|(p, r)| super::disk::identity_beneath(&p, &r)))
    }

    /// The file this session syncs with, as the host gave it.
    pub fn file_path(&self) -> Result<Option<PathBuf>> {
        Ok(self.lock()?.disk.as_ref().map(|d| d.path.clone()))
    }

    /// The lost-edit audit's sync check (v0.9.4): when the doc is synced with its
    /// file ([`DiskState::Clean`]), the disk replica (the doc as the file holds it, on which
    /// the next outside edit is made) must hold the doc's text **on the doc's elements**.
    /// Same text on other elements is the stale base that corrupted an outside edit after
    /// a change that moved no byte (fixed in v0.9.4): the file and the doc agree, so
    /// comparing them can't see it. A structured doc's replica must hold the doc's keyed state
    /// (keys, values, places), root by root. Returns what differs, by root (metadata only); empty
    /// when nothing does, or when the session has no file or isn't clean. Never changes
    /// anything. O(doc): a blame of each root on the doc and on the replica.
    ///
    /// First, in any disk state (v0.9.5): neither the doc nor the replica may hold an
    /// update it couldn't integrate ([`SyncDrift::Pending`]; O(1)).
    pub fn audit_disk_sync(&self) -> Result<Vec<SyncDrift>> {
        let mut st = self.lock()?;
        self.disk_drift(&mut st)
    }

    /// [`Session::audit_disk_sync`] under the lock (also the grid audit's sync check).
    fn disk_drift(&self, st: &mut State) -> Result<Vec<SyncDrift>> {
        let mut out = Vec::new();
        if st.doc.unresolved() {
            out.push(SyncDrift::Pending { replica: false });
        }
        let clean = matches!(Self::disk_state(st), Some(DiskState::Clean));
        // a Yrs text doc's replica holds its texts (v0.23): its elements are the synced state
        // the store keeps, read here, decoded below once its texts are found the doc's
        let yrs_texts = !st.doc.is_native()
            && clean
            && out.is_empty()
            && st.disk.as_ref().is_some_and(|d| d.replica.is_text());
        let row = match yrs_texts {
            true => self.store(st)?.sync_states(self.doc_id)?.0,
            false => None,
        };
        let Some(d) = st.disk.as_mut() else {
            return Ok(out);
        };
        if d.replica.is_text() {
            // a text doc's replica is the file's texts: they must be the doc's
            if !out.is_empty() || !clean {
                return Ok(out);
            }
            for (root, text) in &st.texts {
                if d.replica.text(root)? != *text {
                    out.push(SyncDrift::Text {
                        root: (*root).to_owned(),
                    });
                }
            }
            if !yrs_texts || !out.is_empty() {
                return Ok(out);
            }
            // a Yrs doc's: the stored synced state, decoded on demand, must hold the doc's
            // elements (refused, never reported as in step, when it isn't this session's)
            let synced = self.synced_doc_of(d, row)?;
            if synced.unresolved() {
                out.push(SyncDrift::Pending { replica: true });
                return Ok(out);
            }
            for (root, text) in &st.texts {
                let ids = |doc: &Doc| {
                    doc.blame_runs(root)
                        .ok()
                        .and_then(|runs| super::prov::elem_ids(doc.units(), text, &runs))
                };
                match (ids(&st.doc), ids(&synced)) {
                    (Some(a), Some(b)) if a == b => {}
                    _ => out.push(SyncDrift::Elements {
                        root: (*root).to_owned(),
                    }),
                }
            }
            return Ok(out);
        }
        let replica = d.replica.get()?;
        if replica.unresolved() {
            out.push(SyncDrift::Pending { replica: true });
        }
        if !out.is_empty() || !clean {
            return Ok(out);
        }
        if self.structured {
            // a structured doc's outside edit is aligned on the replica's keyed state (its
            // keys, values and places): it must be the doc's, root by root
            let (doc, synced) = (st.doc.keyed_state()?, replica.keyed_state()?);
            for ((root, a), (_, b)) in doc.roots.iter().zip(&synced.roots) {
                if a != b {
                    out.push(SyncDrift::Elements { root: root.clone() });
                }
            }
        }
        for (root, text) in &st.texts {
            if replica.text(root)? != **text {
                out.push(SyncDrift::Text {
                    root: (*root).to_owned(),
                });
                continue;
            }
            let ids = |doc: &Doc| {
                doc.blame_runs(root)
                    .ok()
                    .and_then(|runs| super::prov::elem_ids(doc.units(), text, &runs))
            };
            match (ids(&st.doc), ids(replica)) {
                (Some(a), Some(b)) if a == b => {}
                _ => out.push(SyncDrift::Elements {
                    root: (*root).to_owned(),
                }),
            }
        }
        Ok(out)
    }

    /// Test-only: apply `edits` to the disk replica alone (a planted violation of a structured
    /// doc for [`Session::audit_disk_sync`]). Leaves the doc, the store and the sync point as
    /// they are.
    #[cfg(any(test, feature = "differential"))]
    pub fn plant_replica_edits_for_tests(&self, edits: &[Edit]) -> Result<()> {
        let mut st = self.lock()?;
        let d = st
            .disk
            .as_mut()
            .ok_or_else(|| SessionError::BadPath("this session has no file".into()))?;
        d.replica.get()?.edit_applied(mint_client_id(), edits)?;
        Ok(())
    }

    /// Test-only (the soak's diagnosis, v0.9.7): the live doc's texts read afresh from the
    /// engine, against the session's cached texts: `(root, engine, cached)`.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn engine_and_cached_texts_for_tests(&self) -> Result<Vec<(String, String, String)>> {
        let st = self.lock()?;
        let engine = st.doc.engine_texts_for_tests();
        Ok(engine
            .into_iter()
            .map(|(root, e)| {
                let cached = st
                    .texts
                    .iter()
                    .find(|(r, _)| *r == root)
                    .map(|(_, t)| t.as_str().to_owned())
                    .unwrap_or_default();
                (root.to_owned(), e, cached)
            })
            .collect())
    }

    /// Test-only (the soak's diagnosis, v0.9.7): `pid`'s last `last` undo and redo batches
    /// (seq, regions), most recent first.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn undo_stacks_for_tests(&self, pid: &str, last: usize) -> Result<(String, String)> {
        let st = self.lock()?;
        let Some(h) = st.hist.get(pid) else {
            return Ok((String::new(), String::new()));
        };
        let show = |q: &VecDeque<super::undo::Batch>| {
            q.iter()
                .rev()
                .take(last)
                .map(|b| format!("{b:?}"))
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok((show(&h.undo), show(&h.redo)))
    }

    /// Test-only: the live doc's history in UTF-16 units (the sum of its state vector's
    /// clocks), the measure the edit path's canary scales its interval by
    /// ([`Config::edit_check_scale_units`]; the soak prints it at each milestone, v0.9.7).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn history_units_for_tests(&self) -> Result<u64> {
        Ok(self.lock()?.doc.history_units_for_tests())
    }

    /// Test-only: the live doc's position index counters since it was loaded (v0.9.7).
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn position_index_stats_for_tests(
        &self,
    ) -> Result<crate::differential::PositionIndexStats> {
        Ok(self.lock()?.doc.position_index_stats())
    }

    /// Test-only: plant a bug in the live doc's position index (v0.9.7), to prove the kit
    /// reports what the index's shadow check finds ([`AuditEvent::PositionIndexMismatch`]).
    /// Lasts until the doc is reloaded.
    #[cfg(feature = "planted-position-bugs")]
    #[doc(hidden)]
    pub fn plant_position_bug_for_tests(
        &self,
        bug: crate::differential::PlantedPositionBug,
    ) -> Result<()> {
        self.lock()?.doc.plant_position_bug(bug);
        Ok(())
    }

    /// Test-only (the soak's D1 check): the `(before, after)` texts of every region of
    /// `pid`'s top `steps` batches on its undo (or, `redo`, its redo) stack.
    #[cfg(any(test, feature = "differential"))]
    #[doc(hidden)]
    pub fn undo_regions_for_tests(
        &self,
        pid: &str,
        redo: bool,
        steps: usize,
    ) -> Result<Vec<(String, String)>> {
        let st = self.lock()?;
        let Some(h) = st.hist.get(pid) else {
            return Ok(Vec::new());
        };
        let q = if redo { &h.redo } else { &h.undo };
        Ok(q.iter()
            .rev()
            .take(steps)
            .flat_map(|b| {
                b.regions
                    .iter()
                    .map(|r| (r.before.clone(), r.after.clone()))
            })
            .collect())
    }

    /// Test-only: the disk replica's sync point and the doc's version, `(synced_seq,
    /// version)`: equal when the replica is up to date with the doc (the marker, v0.9.5).
    /// `None` without a file.
    #[cfg(any(test, feature = "differential"))]
    pub fn disk_sync_point_for_tests(&self) -> Result<Option<(Seq, Seq)>> {
        let st = self.lock()?;
        Ok(st.disk.as_ref().map(|d| (d.synced_seq, st.version)))
    }

    /// Test-only: make the disk replica hold `text` in `root` on fresh elements (a planted
    /// violation for [`Session::audit_disk_sync`]: its own text gives a stale base, another
    /// text a wrong one), and mark it out of date in memory, as a change since the sync
    /// would. Leaves the doc and the store as they are.
    #[cfg(any(test, feature = "differential"))]
    pub fn plant_disk_replica_for_tests(&self, root: &str, text: &str) -> Result<()> {
        let mut st = self.lock()?;
        let st = &mut *st;
        let version = st.version;
        let d = st
            .disk
            .as_mut()
            .ok_or_else(|| SessionError::BadPath("this session has no file".into()))?;
        let hunks = |old: &str| {
            vec![Edit::Text {
                root: root.to_owned(),
                hunks: vec![Hunk {
                    start: 0,
                    end: old.len(),
                    insert: text.to_owned(),
                }],
            }]
        };
        if d.replica.is_text() {
            // a text doc's replica holds its texts (v0.23): they take `text`; on Yrs the synced
            // state the store keeps takes the same edit, as a fresh client (its elements, which
            // the sync audit reads from there)
            let texts = d
                .replica
                .texts()?
                .map(<[_]>::to_vec)
                .ok_or_else(|| SessionError::BadPath("no texts".into()))?;
            let old = texts
                .iter()
                .find(|(r, _)| *r == root)
                .map(|(_, t)| t.as_str().to_owned())
                .ok_or_else(|| DocError::Malformed(format!("no text root {root:?}")))?;
            if !st.doc.is_native() {
                let mut synced = self.synced_doc_from_store(st)?;
                synced.edit_as(mint_client_id(), &hunks(&old))?;
                let state = synced.encode_state()?;
                let store = self.store(st)?.clone();
                let d = st.disk.as_ref().expect("has disk");
                let sync = SyncState {
                    hash: d.synced_hash.clone(),
                    seq: d.synced_seq,
                    state,
                };
                let meta = store.meta(self.doc_id)?;
                store.commit_disk(self.doc_id, st.version + 1, &[], &[], &[], &meta, &sync)?;
                st.disk.as_mut().expect("has disk").replica_bytes = sync.state.len() as u64;
            }
            let d = st.disk.as_mut().expect("has disk");
            d.replica = Replica::Text(
                texts
                    .into_iter()
                    .map(|(r, t)| {
                        if r == root {
                            (r, SharedText::new(text.to_owned()))
                        } else {
                            (r, t)
                        }
                    })
                    .collect(),
            );
            d.synced_seq = version.wrapping_add(1);
            return Ok(());
        }
        let old = d.replica.get()?.text(root)?;
        let client = mint_client_id();
        d.replica.get()?.edit_as(client, &hunks(&old))?;
        // out of date, as a change since the sync would leave it (the marker is the change
        // counter)
        d.synced_seq = version.wrapping_add(1);
        Ok(())
    }

    /// Test-only: apply `edits` to the disk replica only, as a fresh client (a planted
    /// violation for [`Session::audit_disk_sync`] on a structured doc: a row under another
    /// key, a header switch the replica never got), and mark it out of date in memory, as a
    /// change since the sync would (the marker is the change counter). Leaves the doc and
    /// the store as they are.
    #[cfg(any(test, feature = "differential"))]
    pub fn plant_disk_replica_edits_for_tests(&self, edits: &[Edit]) -> Result<()> {
        let mut st = self.lock()?;
        let version = st.version;
        let d = st
            .disk
            .as_mut()
            .ok_or_else(|| SessionError::BadPath("this session has no file".into()))?;
        let client = mint_client_id();
        d.replica.get()?.edit_as(client, edits)?;
        d.synced_seq = version.wrapping_add(1);
        Ok(())
    }

    // --- for the manager ---

    /// Start syncing with the file at `path` (inside canonical `root`): load the sync state,
    /// settle a write-back a crash interrupted, then reconcile (an edit made while the doc
    /// wasn't loaded is merged in like any outside edit; changes the file never got are
    /// written by the next write-back).
    pub(crate) fn attach_file(&self, path: &Path, root: &Path) -> Result<DiskCheck> {
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        if let Some(d) = &st.disk {
            if d.path == path && d.root == root {
                return self.disk_check(st, now, false);
            }
            return Err(SessionError::BadPath(format!(
                "doc is open at {}; report a rename with file_moved",
                d.path.display()
            )));
        }
        let store = self.store(st)?.clone();
        let (synced, pending) = store.sync_states(self.doc_id)?;
        let texts_only = self.texts_only_replica(st);
        // the replica stays encoded until the disk path first needs it (v0.9.8); a native
        // doc's is its texts (`live/native.rs`), and a Yrs text doc's decodes to its texts
        // (v0.23)
        let (replica, replica_bytes, hash, seq) = match synced {
            Some(s) => {
                let n = s.state.len() as u64;
                (
                    self.replica_from_state(st, s.state, texts_only)?,
                    n,
                    s.hash,
                    s.seq,
                )
            }
            // a doc from before disk sync: take its content as what the file held
            None if st.doc.is_native() => {
                let state = self.replica_state(st)?;
                (
                    Replica::Text(st.texts.clone()),
                    state.len() as u64,
                    file_hash(&st.hash_key, &self.render(st)?),
                    st.version,
                )
            }
            None => {
                let state = st.doc.encode_state()?;
                (
                    Replica::Doc(self.checked(Doc::load(self.schema, &state)?)),
                    state.len() as u64,
                    file_hash(&st.hash_key, &self.render(st)?),
                    st.version,
                )
            }
        };
        // a text-only replica has no updates to catch up with: a write-back takes the texts
        let text_replica = replica.is_text();
        let key = st.hash_key;
        disk::clean_temps(path, root);
        let on_disk = match disk::open_read(path, root, self.config.disk_read_max_bytes) {
            Ok(Ok(ReadFile::Bytes(b, _))) => Some(b),
            _ => None,
        };
        // the file as last synced is the carrier, before anything renders the doc
        if let Some(b) = on_disk.as_deref().filter(|b| file_hash(&key, b) == hash) {
            self.keep_carrier(st, b, seq, now);
        }
        // in step only if the stored state is the live doc's: synced at its version, and the
        // doc renders the synced bytes. Equal versions alone don't say so: an outside save
        // merged while the doc held unwritten changes stores the replica (the file's text, a
        // save the doc doesn't hold) at the merged change's version (`replica_to_file`).
        // Claimed in step, the first write-back would bring that replica "forward" by no
        // updates, and a save that only deletes leaves its state vector the doc's, so the
        // check there passes: the merge base would keep the old file's text (v0.10.0.3)
        #[cfg(any(test, feature = "differential"))]
        let by_version = crate::differential::reopen_step_by_version();
        #[cfg(not(any(test, feature = "differential")))]
        let by_version = false;
        // what the doc is known to render as (`store::Rendered`): when it names the synced
        // bytes at this version, nothing is rendered to compare
        let in_step = seq == st.version
            && (by_version || self.known_to_render(st, seq, &hash) || {
                let live = self.render(st)?;
                let same = hash == file_hash(&key, &live);
                if same {
                    self.note_rendered(st, seq, &hash);
                }
                same || legacy_matches(&hash, &live)
            });
        let mut d = Disk {
            path: path.to_owned(),
            root: root.to_owned(),
            replica,
            replica_bytes,
            texts_only,
            synced_hash: hash,
            synced_seq: seq,
            own: VecDeque::new(),
            kit_wrote: None,
            echoed: None,
            stat: None,
            missing: false,
            dirty_since: None,
            last_change_ms: now,
            last_check_ms: now,
            external_client: None,
            catch_up: (in_step && !text_replica).then(Vec::new),
            writebacks: 0,
            caught_up: 0,
            step_from_store: in_step && !text_replica,
            hold_until: None,
        };
        // does `stored` (keyed, or a format-2 plain hash) name the file's bytes?
        let names_file = |stored: &[u8]| {
            on_disk
                .as_deref()
                .is_some_and(|b| stored == file_hash(&key, b) || legacy_matches(stored, b))
        };
        // a write-back a crash interrupted: did it land? (A format-2 plain hash is matched
        // here; a synced one is replaced by a keyed one when the check below reads the file.)
        if let Some(p) = pending {
            if names_file(&p.hash) {
                let mut meta = store.meta(self.doc_id)?;
                meta.synced_hash = Some(p.hash.clone());
                meta.synced_seq = p.seq;
                store.promote_pending_sync(self.doc_id, &meta)?;
                d.replica = self.replica_loaded(st, &p.state, texts_only)?;
                d.replica_bytes = p.state.len() as u64;
                d.synced_hash = p.hash;
                d.synced_seq = p.seq;
                // a write-back's state: the doc's at `p.seq`, the file's bytes
                d.catch_up = (p.seq == st.version && !text_replica).then(Vec::new);
                d.step_from_store = d.catch_up.is_some();
            } else {
                store.clear_pending_sync(self.doc_id)?;
            }
        }
        st.disk = Some(d);
        let out = self.disk_check(st, now, true)?;
        // changes the file never got (a crash before write-back): write them soon. Rendered to
        // compare only when the doc isn't known to render the synced bytes
        let synced = st.disk.as_ref().map(|d| d.synced_hash.clone());
        let holds = match &synced {
            None => true,
            Some(h) if self.known_to_render(st, st.version, h) => true,
            Some(h) => {
                let same = *h == file_hash(&st.hash_key, &self.render(st)?);
                if same {
                    self.note_rendered(st, st.version, h);
                }
                same
            }
        };
        if !holds {
            Self::mark_dirty(st, now);
        } else {
            // the stored replica may predate a change that moved no byte (a crash before
            // its write-back, or a store from before v0.9.4): it becomes the doc
            self.resync_replica(st)?;
        }
        Ok(out)
    }

    /// One tick of the host's clock: the stat backup while anyone is present (every
    /// [`Config::disk_poll_ms`]), and the write-back when due. Returns what the check found
    /// (if it ran) and whether the file was written.
    pub(crate) fn disk_tick(&self) -> Result<(Option<DiskCheck>, bool)> {
        prof!("disk.tick");
        let now = self.host.now_ms();
        let mut st = self.lock()?;
        let st = &mut *st;
        let c = &self.config;
        let Some(d) = &st.disk else {
            return Ok((None, false));
        };
        let check =
            if !st.members.is_empty() && now.saturating_sub(d.last_check_ms) >= c.disk_poll_ms {
                Some(self.disk_check(st, now, false)?)
            } else {
                None
            };
        let d = st.disk.as_ref().expect("checked above");
        let due = d.dirty_since.is_some_and(|since| {
            now.saturating_sub(since) >= c.write_max_delay_ms
                || now.saturating_sub(d.last_change_ms) >= c.write_quiet_ms
        }) && !d.missing
            && st.declined.is_none()
            && !Self::render_reported(st);
        // a write-back that can't render the doc is reported once per version
        // (`live/render_net.rs`); a disk error is retried every tick
        let written = match due {
            true => match self.write_back(st, now) {
                Ok(w) => w,
                Err(e) => {
                    Self::note_render_reported(st);
                    return Err(e);
                }
            },
            false => false,
        };
        Ok((check, written))
    }

    // --- internals ---

    /// Whether the pack refuses a whole-line merge of `root` (`Pack::check_merged`): `merged`
    /// fails its check while both merged texts, `ours` and `theirs`, pass it. A text that was
    /// already refused before the merge is the writer's own, so the merge goes ahead as before.
    fn merge_refused(&self, root: &str, merged: &str, ours: &str, theirs: &str) -> bool {
        #[cfg(any(test, feature = "differential"))]
        if crate::differential::check_merged_mutant()
            == Some(crate::differential::CheckMergedMutant::Skipped)
        {
            return false;
        }
        self.pack.check_merged(root, merged).is_err()
            && self.pack.check_merged(root, ours).is_ok()
            && self.pack.check_merged(root, theirs).is_ok()
    }

    /// The doc as file bytes: spliced into the carrier for a pack that opts in
    /// (`live/carrier.rs`), else the pack's encoding.
    fn render(&self, st: &State) -> Result<Vec<u8>> {
        let r = self.encode_live(st, &self.content(st)?, &st.codec);
        // what a read that renders nothing reports (`render_failure`)
        *st.render_failed.borrow_mut() = match &r {
            Ok(_) => None,
            Err(e) => Some((st.version, e.clone())),
        };
        r
    }

    /// Whether the doc at log position `seq` is known to render as the bytes `hash` names, with
    /// the session's codec settings (`store::Rendered`, recorded where the kit learnt it): then
    /// opening the file needn't render the doc to compare. Never under the plant
    /// [`crate::differential::KeyedMutant::OpenRendersToCompare`].
    fn known_to_render(&self, st: &State, seq: Seq, hash: &[u8]) -> bool {
        #[cfg(any(test, feature = "differential"))]
        if crate::differential::keyed_mutant()
            == Some(crate::differential::KeyedMutant::OpenRendersToCompare)
        {
            return false;
        }
        let Ok(store) = self.store(st) else {
            return false;
        };
        matches!(
            store.rendered(self.doc_id),
            Ok(Some(r)) if r.seq == seq && r.hash == hash && r.codec == st.codec
        )
    }

    /// Record that the doc at `seq` renders as the bytes `hash` names, with the session's
    /// codec settings (`store::Rendered`). A fact the store can't take costs a rendering at
    /// the next open, nothing more: a failure is ignored.
    fn note_rendered(&self, st: &State, seq: Seq, hash: &[u8]) {
        if hash.is_empty() || self.known_to_render(st, seq, hash) {
            return;
        }
        if let Ok(store) = self.store(st) {
            let _ = store.set_rendered(
                self.doc_id,
                &crate::store::Rendered {
                    seq,
                    hash: hash.to_vec(),
                    codec: st.codec.clone(),
                },
            );
        }
    }

    /// The doc's file can't be rendered at its current version, as the last rendering found
    /// (at a write-back, a sync check, a flush): the pack's error, reported by a read that
    /// renders nothing itself. `None` when the last rendering at this version succeeded, or none
    /// was made since the doc changed.
    fn render_failure(st: &State) -> Option<SessionError> {
        match &*st.render_failed.borrow() {
            Some((v, e)) if *v == st.version => Some(e.clone()),
            _ => None,
        }
    }

    /// Every root's content, in schema order: text from the session's texts, structured
    /// roots read from the doc (O(root)).
    fn content(&self, st: &State) -> Result<Vec<(String, Neutral)>> {
        if !self.structured {
            return Ok(neutral(&st.texts));
        }
        self.schema
            .roots
            .iter()
            .map(|(r, k)| {
                let n = match k {
                    Kind::Text => Neutral::Text(self.text_of(st, r)?.1.to_owned()),
                    Kind::MovableList => Neutral::List(st.doc.list(r)?),
                    Kind::Map => Neutral::Map(st.doc.map(r)?),
                    other => return Err(DocError::Unsupported(*other).into()),
                };
                Ok(((*r).to_owned(), n))
            })
            .collect()
    }

    /// What a version of the doc as it is now holds: its content, and for a structured doc
    /// its codec settings (a text doc's versions never stored them: format 5 stays as is).
    fn snapshot(&self, st: &State) -> Result<Snapshot> {
        Ok((self.content(st)?, self.structured.then(|| st.codec.clone())))
    }

    fn estimate(&self, st: &State) -> u64 {
        (st.state_bytes + st.disk.as_ref().map_or(0, |d| d.replica_bytes))
            * self.config.memory_factor
            + st.carrier.as_ref().map_or(0, |c| c.len() as u64)
    }

    fn mark_dirty(st: &mut State, now: u64) {
        if let Some(d) = st.disk.as_mut() {
            d.dirty_since.get_or_insert(now);
            d.last_change_ms = now;
        }
    }

    fn disk_state(st: &State) -> Option<DiskState> {
        let d = st.disk.as_ref()?;
        Some(if let Some(r) = &st.declined {
            DiskState::Declined(r.clone())
        } else if d.missing {
            DiskState::Missing
        } else if let Some(since_ms) = d.dirty_since {
            DiskState::Dirty { since_ms }
        } else {
            DiskState::Clean
        })
    }

    fn disk_error(&self, st: &State, what: &str, e: impl std::fmt::Display) -> SessionError {
        let error = format!("{what}: {e}");
        self.emit(AuditEvent::DiskError {
            key: st.key.clone(),
            error: error.clone(),
        });
        SessionError::Disk(error)
    }

    /// Look at the file; read it when forced or when its stat changed; ingest an outside
    /// edit. Never writes the file.
    fn disk_check(&self, st: &mut State, now: u64, force: bool) -> Result<DiskCheck> {
        let out = self.disk_check_inner(st, now, force);
        // a new carrier with no change frame to carry it: watches learn of moved placements
        self.settle_carrier_watch(st);
        out
    }

    fn disk_check_inner(&self, st: &mut State, now: u64, force: bool) -> Result<DiskCheck> {
        let Some(d) = st.disk.as_mut() else {
            return Ok(DiskCheck::Unchanged);
        };
        d.last_check_ms = now;
        let (path, root) = (d.path.clone(), d.root.clone());
        let stat = match disk::probe(&path, &root) {
            Ok(Probe::File { stat, .. }) => stat,
            Ok(_) => return Ok(self.set_missing(st)),
            Err(e) => return Err(self.disk_error(st, &path.display().to_string(), e)),
        };
        if !force && !d.missing && d.stat.is_some_and(|s| s.vouches_for(stat)) {
            return Ok(DiskCheck::Unchanged);
        }
        // read through a handle opened beneath the root: a link put on the path since the
        // look above is refused (gone), never followed
        let mut f = match disk::open(&path, &root) {
            Ok(Ok(f)) => f,
            Ok(Err(_)) => return Ok(self.set_missing(st)),
            Err(e) => return Err(self.disk_error(st, &path.display().to_string(), e)),
        };
        let real = f.real.clone();
        let d = st.disk.as_mut().expect("has disk");
        let (bytes, stat) = match disk::read(&mut f, self.config.disk_read_max_bytes) {
            Ok(ReadFile::Bytes(b, s)) => (b, s),
            Ok(ReadFile::TooLarge(n)) => {
                d.stat = Some(disk::Seen::now(stat));
                d.missing = false;
                return self.decline(
                    st,
                    Declined {
                        code: "too_large",
                        message: format!("file is {n} bytes; live editing reads up to {}", {
                            self.config.disk_read_max_bytes
                        }),
                    },
                );
            }
            Err(e) => return Err(self.disk_error(st, &real.display().to_string(), e)),
        };
        let was_missing = std::mem::replace(&mut d.missing, false);
        d.stat = Some(disk::Seen::now(stat));
        let h = file_hash(&st.hash_key, &bytes);
        if h == d.synced_hash {
            if was_missing || st.declined.is_some() {
                self.restored(st)?;
            }
            // the file as last synced: the carrier, if the session doesn't hold it yet
            let seq = st.disk.as_ref().map_or(st.version, |d| d.synced_seq);
            self.keep_carrier(st, &bytes, seq, now);
            return Ok(DiskCheck::Unchanged);
        }
        let ttl = self.config.own_write_ttl_ms;
        d.own.retain(|(_, at)| now.saturating_sub(*at) <= ttl);
        if d.own.iter().any(|(x, _)| *x == h) {
            // an older write of ours is back (an editor saved a stale buffer, or a late
            // echo): not an edit; the next write-back puts the doc back. Only writes made
            // since the last outside save count (the set is cleared by each: v0.9.5), and
            // every suppressed echo is reported
            if d.echoed.as_ref() != Some(&h) {
                d.echoed = Some(h);
                self.emit(AuditEvent::EchoSuppressed {
                    key: st.key.clone(),
                });
            }
            Self::mark_dirty(st, now);
            return Ok(DiskCheck::OwnWrite);
        }
        if was_missing {
            self.emit(AuditEvent::FileRestored {
                key: st.key.clone(),
            });
        }
        // the save taken in is the sync point, and its bytes the carrier with their
        // pairing, kept by `settle_saved` before anything renders the doc that took it; a
        // declined save is neither
        // the app saved: it has read the file, so the hold for it ends (a merge is written now)
        if let Some(d) = st.disk.as_mut() {
            d.hold_until = None;
        }
        let out = self.ingest(st, &bytes, h, now);
        // the app's buffer is its own save now: the pin follows it
        if matches!(
            out,
            Ok(DiskCheck::Ingested { .. } | DiskCheck::Conflict { .. } | DiskCheck::Merged { .. })
        ) {
            self.pin_follows_save(st, now)?;
        }
        out
    }

    fn set_missing(&self, st: &mut State) -> DiskCheck {
        let d = st.disk.as_mut().expect("has disk");
        if !d.missing {
            d.missing = true;
            d.stat = None;
            let unflushed = d.dirty_since.is_some();
            self.emit(AuditEvent::FileMissing {
                key: st.key.clone(),
                unflushed,
            });
            self.watch_outside_save(st, OutsideSaveOutcome::Missing);
        }
        DiskCheck::Missing
    }

    fn set_declined(&self, st: &mut State, reason: Option<String>) -> Result<()> {
        let store = self.store(st)?;
        let mut meta = store.meta(self.doc_id)?;
        meta.declined = reason.clone();
        store.put_meta(self.doc_id, &meta)?;
        st.declined = reason;
        Ok(())
    }

    fn decline(&self, st: &mut State, why: Declined) -> Result<DiskCheck> {
        if st.declined.is_none() {
            self.set_declined(st, Some(why.to_string()))?;
            self.emit(AuditEvent::FileDeclined {
                key: st.key.clone(),
                code: why.code,
            });
            self.watch_outside_save(
                st,
                OutsideSaveOutcome::Declined {
                    code: why.code,
                    message: why.message.clone(),
                },
            );
        }
        Ok(DiskCheck::Declined(why))
    }

    /// The file is back as the doc knows it (after missing or declined).
    fn restored(&self, st: &mut State) -> Result<()> {
        if st.declined.is_some() {
            self.set_declined(st, None)?;
        }
        self.emit(AuditEvent::FileRestored {
            key: st.key.clone(),
        });
        Ok(())
    }

    fn external_client(&self, st: &mut State) -> Result<ClientId> {
        if let Some(c) = st.disk.as_ref().and_then(|d| d.external_client) {
            return Ok(c);
        }
        let store = self.store(st)?.clone();
        let c = match store.client_owned_by(self.doc_id, EXTERNAL_PID)? {
            Some(c) => c,
            None => {
                // exempt from the writers cap (an outside save already happened on disk), and
                // counted: its owner row is written now
                if writers::planted_cap_on_external() && self.writer_room(st)?.full {
                    return Err(self.writers_full_error(st)?);
                }
                let c = fresh_client(&store, self.doc_id, |c| Self::id_taken(st, c))?;
                store.set_client(self.doc_id, c, EXTERNAL_PID)?;
                c
            }
        };
        if let Some(d) = st.disk.as_mut() {
            d.external_client = Some(c);
        }
        // D1's owners: the external participant's own text is its own
        if let Some(o) = st.owners.as_mut() {
            o.insert(c, EXTERNAL_PID.to_owned());
        }
        Ok(c)
    }

    /// D1 for an outside save (undo spec v1.10; v0.9.7): each of `edits` (the merge's hunks
    /// on the live text, as the external participant's) widened in place to the tokens of
    /// the new text they lie in, keeping only the external participant's own characters
    /// inside. Returns, per root D1 widened, its authored hunks (canonical), which the
    /// channel reports.
    fn d1_outside(&self, st: &mut State, edits: &mut [Edit]) -> Result<Vec<(String, Vec<Hunk>)>> {
        let mut authored = Vec::new();
        if edits.is_empty() {
            return Ok(authored);
        }
        self.prov(st)?;
        self.owners(st)?;
        let tokens = self.d1_tokens();
        for e in edits.iter_mut() {
            let Edit::Text { root, hunks } = e else {
                unreachable!("a text edit (structured edits take their own path)")
            };
            if hunks.is_empty() {
                continue;
            }
            let text = self.text_of(st, root)?.1;
            let prov = st.prov.as_ref().expect("built above");
            let owners = st.owners.as_ref().expect("built above");
            let told = diff::coalesce(hunks.clone());
            let wide = d1_hunks(text, &told, tokens, prov, root, owners, EXTERNAL_PID, &[]);
            if wide != told {
                *hunks = wide;
                authored.push((root.clone(), told));
            }
        }
        Ok(authored)
    }

    /// Merge the file's new content (`bytes`, hash `h`) into the live doc.
    ///
    /// The outside save is a three-way merge applied to the live doc (v0.9.5): base = the
    /// text the file held at the last sync (the disk replica's text), ours = the file's new
    /// text, theirs = the live text, dirty or not ([`merge::merge3_keep_both`]: `write
    /// --base`'s merge when clean, both kept where they overlap). Its hunks are on the live
    /// text and are applied to the live doc as they are, as the external participant. The
    /// replica's elements are never the base, so a change that moved no byte (the text put
    /// back on new elements), written back or not, can't misplace the save (since v0.1.0;
    /// v0.9.4 closed it only while the doc rendered the synced bytes).
    fn ingest(&self, st: &mut State, bytes: &[u8], h: Vec<u8>, now: u64) -> Result<DiskCheck> {
        if self.structured {
            return self.ingest_structured(st, bytes, h, now);
        }
        timed!(Ingest);
        let content = match self.pack.decode(bytes) {
            Ok(c) => c,
            Err(why) => return self.decline(st, why),
        };
        let roots = ordered_roots(&self.schema, content.roots)?;
        let store = self.store(st)?.clone();
        let mut meta = store.meta(self.doc_id)?;
        meta.codec = content.codec.clone();
        meta.declined = None;
        meta.synced_hash = Some(h.clone());
        let was_declined = st.declined.is_some();
        // the merge's base: the version the app opened, when noted (`note_opened`), else the
        // text the file last held
        let pinned = self.pinned_view(st)?;
        // per root: the save on the synced text (for the replica), and the merge on the live
        // text (for the doc)
        let mut file_edits = Vec::new();
        let mut edits = Vec::new();
        // the merge's own hunks, whole lines (for the notes: `live/removed.rs`)
        let mut merge_sides: Vec<(String, Vec<Hunk>)> = Vec::new();
        // per root, where the merge kept both sides (for the change event)
        let mut kept_of: Vec<(String, Vec<merge::KeptPair>)> = Vec::new();
        for (root, n) in &roots {
            let Some(t) = n.as_text() else {
                unreachable!("`ordered_roots` takes text roots only")
            };
            let synced = st.disk.as_mut().expect("has disk").replica.text(root)?;
            let saved = {
                timed!(IngestDiff);
                diff::hunks(&synced, t)
            };
            if saved.is_empty() {
                continue;
            }
            let live = &st.texts.iter().find(|(r, _)| r == root).expect("a root").1;
            let opened_text = pinned
                .as_ref()
                .and_then(|v| v.text(root))
                .filter(|_| !crate::session::opened::planted_text_base_synced());
            let base = opened_text.unwrap_or(synced.as_str());
            let (mut merged, mut kept) = {
                timed!(IngestMerge);
                merge::merge3_keep_both_kept(base, t, live)
            };
            if opened_text.is_some() && crate::session::opened::planted_kept_pairs_dropped() {
                kept.clear();
            }
            if self.merge_refused(root, &merged.text, t, live) {
                // the pack refuses the merge (`Pack::check_merged`): the save is taken whole, as
                // a merge onto the live text with no change of its own. The live text it
                // replaces is in the version cut before the save; the notes name it
                merged = merge::merge3_keep_both(live, t, live);
                kept = Vec::new();
                debug_assert_eq!(merged.text, *t, "a merge with one side is that side");
            }
            kept_of.push((root.clone(), kept));
            merge_sides.push((root.clone(), merged.hunks.clone()));
            // trimmed to the characters that change (v0.9.7): the merge's sides are whole
            // lines (Option B), a guarantee about the merged text; the change applied to the
            // doc is only what differs, so the elements a save keeps keep their authors (D1
            // then widens it to tokens, as for any diff-based change), and the text is the
            // same byte for byte
            let hunks = {
                timed!(IngestCanon);
                let trimmed = diff::trim_hunks(live, &merged.hunks);
                // canonical (v0.9.7): what the engine is handed is exactly the change at
                // element identity, and a root is part of the change iff its hunks are
                // non-empty (its text may still read as before: text deleted and typed again
                // elsewhere)
                canonical_hunks(live, &lines::align_insertions(live, trimmed))
            };
            if !hunks.is_empty() {
                edits.push(Edit::Text {
                    root: root.clone(),
                    hunks,
                });
            }
            file_edits.push(Edit::Text {
                root: root.clone(),
                hunks: lines::align_insertions(&synced, saved),
            });
        }
        if edits.is_empty() {
            // the same text in other bytes (line endings, BOM), or a save the doc already
            // holds: adopt the file's format; the doc doesn't change. No update to add to the
            // catch-up list: a replica that becomes the doc takes the ones it has (v0.9.7)
            let in_step = st.texts.clone();
            let (state, held) = match self.replica_to_file(st, &roots, &file_edits, in_step) {
                Ok(s) => s,
                Err(e) => {
                    self.recover(st, &e.to_string());
                    return Err(e);
                }
            };
            let d = st.disk.as_mut().expect("has disk");
            if held {
                d.synced_seq = st.version;
            }
            meta.synced_seq = d.synced_seq;
            let sync = SyncState {
                hash: h.clone(),
                seq: d.synced_seq,
                state,
            };
            d.replica_bytes = sync.state.len() as u64;
            // (no entries: the next version as `State::next_seq`, field by field, `d` held)
            let next = st.version.max(st.lost_through) + 1;
            store.commit_disk(self.doc_id, next, &[], &[], &[], &meta, &sync)?;
            d.synced_hash = h;
            // a person saved since the kit's recent writes: one of them coming back now is
            // their save, not an echo (v0.9.5)
            d.own.clear();
            d.echoed = None;
            d.kit_wrote = Some(false);
            st.codec = content.codec;
            if was_declined {
                st.declined = None;
                self.emit(AuditEvent::FileRestored {
                    key: st.key.clone(),
                });
            }
            self.settle_saved(st, bytes, now)?;
            return Ok(DiskCheck::Unchanged);
        }
        // a native doc's live text stays within its cap: a save that would grow it past is
        // declined (the file is kept as it is; nothing in the doc is dropped)
        if let Err(SessionError::NativeTextCap { limit, would_be }) =
            text_cap::check_text_cap(&st.doc, &st.texts, &edits)
        {
            return self.decline(
                st,
                Declined {
                    code: "too_large",
                    message: format!(
                        "the save would make the doc's live text {would_be} bytes; a doc on the \
                         native engine holds at most {limit}"
                    ),
                },
            );
        }
        let client = self.external_client(st)?;
        // D1 (undo spec v1.10, the authored-ranges amendment): an outside save is a
        // diff-based change, never built from someone else's text. Its authored hunks (the
        // merge's, on the live text) are widened to the tokens of the new text they lie in;
        // inside, only the external participant's own characters are kept. The channel,
        // carets, claims and the change summary take the authored hunks; the engine, the
        // record, undo regions and the revert index the widened ones (v0.9.7).
        let authored = self.d1_outside(st, &mut edits)?;
        // whose text this save may remove (read before it applies; never stops the save)
        let removed = self.outside_removals(st, &edits, &authored, &merge_sides, now);
        let before = st.texts.clone();
        let clock_before = st.doc.clock_of(client);
        // the change is reported at element identity (v0.9.3), never as a diff of the texts:
        // the merge's own hunks, which the engine applies to the live doc as given. One save in
        // `edit_check_every` also computes it in full from the engine (each edited root's
        // element IDs before and after) and compares (`AuditEvent::IdentityMismatch`).
        let every = u64::from(self.config.edit_check_every);
        st.outside_saves += 1;
        let check = every > 0 && (st.outside_saves - 1) % every == 0;
        let ids_before: Vec<(&'static str, Option<Vec<ElemId>>)> = before
            .iter()
            .filter(|_| check)
            .filter(|(root, _)| {
                edits
                    .iter()
                    .any(|e| matches!(e, Edit::Text { root: r, .. } if r == root))
            })
            .map(|(root, text)| {
                let ids = st
                    .doc
                    .blame_runs(root)
                    .ok()
                    .and_then(|runs| super::prov::elem_ids(st.doc.units(), text, &runs));
                (*root, ids)
            })
            .collect();
        // the provenance map follows the outside edit (below). On a sampled save the engine's
        // IDs just read also check the map's (v0.9.7); a map that differs (or isn't as long as
        // the text) is reported and dropped (the cold path rebuilds it on next need)
        let mut prov = st.prov.take();
        if let Some(p) = &prov {
            let wrong = if !p.aligned(&st.texts) {
                Some("outside edit: the map's length isn't the text's".to_owned())
            } else {
                ids_before.iter().find_map(|(root, ids)| {
                    let ids = ids.as_ref()?;
                    let text = &before.iter().find(|(r, _)| r == root)?.1;
                    let kept = Ids::from_runs(p.query(root, text, 0, text.len()).iter().map(|r| {
                        super::prov::IdRun {
                            bytes: r.bytes,
                            units: r.units,
                            start: r.id,
                        }
                    }));
                    (kept.chars(p.units(), text) != *ids).then(|| {
                        format!("outside edit: root {root:?}: element IDs other than the engine's")
                    })
                })
            };
            if let Some(what) = wrong {
                self.emit(AuditEvent::ProvenanceMismatch {
                    key: st.key.clone(),
                    version: st.version,
                    what,
                });
                prov = None;
            }
        }
        // the merge is made on the live doc itself, as the external participant: changes made
        // since the last write-back are kept, and nothing is merged in from the replica
        let made = match st.texts_owned {
            true => st
                .doc
                .edit_made_with_texts(client, &edits, &plan_texts(&st.texts)),
            false => st.doc.edit_made(client, &edits),
        };
        let (update, firsts) = match made {
            Ok(m) => (
                m.edited.update.expect("non-empty edits change the doc"),
                m.firsts,
            ),
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e.into());
            }
        };
        self.report_engine_checks(st, st.next_seq());
        let after = texts_of(&st.doc, &self.schema)?;
        // the merged change is one of the updates the replica is to catch up with (v0.9.7):
        // when the doc now holds the file's text, `replica_to_file` brings the replica
        // forward with them, this one included. If the store commit below fails, `recover`
        // reloads the doc and the replica and forgets the list (`reload_disk`)
        if let Some(c) = st.disk.as_mut().and_then(|d| d.catch_up.as_mut()) {
            c.push(update.clone());
        }
        let now_texts = after.clone();
        let (replica_state, _) = match self.replica_to_file(st, &roots, &file_edits, now_texts) {
            Ok(s) => s,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e);
            }
        };
        let seq = st.next_seq();
        let mut versions = Vec::new();
        if st.last_version_seq != st.version {
            versions.push(Self::version_of(
                st,
                st.version,
                VersionReason::BeforeExternal,
                None,
                (neutral(&before), None),
                now,
            ));
        }
        // the change as applied to the live doc, at element identity (SPEC-UNDO, preamble):
        // the merge puts the outside edit's elements where its hunks say, on the live doc
        // itself (`edit_as` deletes exactly the elements in each range and inserts new ones at
        // its start), so the merge's canonical hunks are that change (v0.9.7). Not a diff of
        // the texts: in repeated text that would name other elements (a region carried onto a
        // copy of its own line; v0.9.3, `tests/outside_edit_undo.rs`). Every root with hunks
        // is part of the change, its text changed or not.
        let mut mismatched = Vec::new();
        let mut map_wrong = false;
        let root_hunks: Vec<(&'static str, Vec<Hunk>)> = edits
            .iter()
            .map(|e| {
                let Edit::Text { root, hunks: given } = e else {
                    unreachable!("a text edit (structured edits take their own path)")
                };
                let (root, old) = before
                    .iter()
                    .find(|(r, _)| r == root)
                    .expect("an edited root");
                let new = &after.iter().find(|(r, _)| r == root).expect("a root").1;
                // the full computation from the engine's element IDs (on a sampled save, when
                // the IDs before the merge were taken)
                let full = |st: &State| {
                    let old_ids = ids_before
                        .iter()
                        .find(|(r, _)| r == root)
                        .and_then(|(_, ids)| ids.as_deref());
                    old_ids.and_then(|old_ids| {
                        let runs = st.doc.blame_runs(root).ok()?;
                        let new_ids = super::prov::elem_ids(st.doc.units(), new, &runs)?;
                        super::prov::identity_hunks(old, old_ids, new, &new_ids)
                    })
                };
                let hunks = if diff::apply(old, given) == **new {
                    // a sampled save: a difference is reported; the given hunks, which the
                    // engine applied, stay the record's, and the map (which would follow
                    // them) is dropped
                    if check && full(st).is_some_and(|f| f != *given) {
                        mismatched.push(*root);
                        map_wrong = true;
                    }
                    given.clone()
                } else {
                    // never on a correct merge: the full computation on a sampled save, else
                    // a diff of the texts (which keeps the text right); the map is dropped
                    mismatched.push(*root);
                    map_wrong = true;
                    full(st).unwrap_or_else(|| diff::hunks(old, new))
                };
                (*root, hunks)
            })
            .collect();
        for root in mismatched {
            self.emit(AuditEvent::IdentityMismatch {
                key: st.key.clone(),
                root: root.to_owned(),
                change: st.next_seq(),
            });
        }
        // the provenance map follows the change as local edits do (`apply_local`), in
        // O(the change): each hunk's inserted elements are the external client's next clocks
        // in the engine's order, fresh (their own roots: an outside edit restores nothing)
        if map_wrong {
            prov = None;
        }
        // per root and hunk, the roots it deletes and the IDs it inserts, read before the map
        // moves on: the revert record keeps them as an edit's does (U23, v0.9.7.2; before, an
        // outside save's record kept no roots, so a revert of it put back fresh text)
        let mut pairs_of: Vec<(String, Vec<(Ids, Ids)>)> = Vec::new();
        if let Some(p) = prov.as_mut() {
            // the clocks the engine gave each hunk (`Made::firsts`); its order predicts them
            // too (`IdOrder`, what undo's planner relies on), from the texts before
            debug_assert_eq!(
                {
                    let text_of = |r: &str| {
                        before
                            .iter()
                            .find(|(x, _)| *x == r)
                            .map(|(_, t)| t.as_str())
                    };
                    let planned = st.doc.id_order().plan(clock_before, &edits, &text_of);
                    (planned.firsts, planned.next)
                },
                (firsts.clone(), st.doc.clock_of(client)),
                "the outside edit's insert clocks"
            );
            for (e, firsts) in edits.iter().zip(&firsts) {
                let Edit::Text { root, hunks } = e else {
                    unreachable!("a text edit (structured edits take their own path)")
                };
                let old = &before.iter().find(|(r, _)| r == root).expect("a root").1;
                let pairs: Vec<(Ids, Ids)> = hunks
                    .iter()
                    .zip(firsts.iter())
                    .map(|(h, &clock)| {
                        (
                            p.roots(root, old, h.start, h.end),
                            Ids::fresh(p.units(), &h.insert, ElemId::new(client, clock)),
                        )
                    })
                    .collect();
                pairs_of.push((root.clone(), pairs));
                let ins: Vec<Inserted> = firsts
                    .iter()
                    .map(|&clock| Inserted {
                        id: ElemId::new(client, clock),
                        roots: None,
                    })
                    .collect();
                p.apply(root, old, hunks, &ins);
            }
        }
        st.prov = prov;
        // per root, what the channel reports: the authored hunks where D1 widened the save
        // (the same text), else the change at element identity, as before
        let told_of = |root: &str, hunks: &[Hunk]| -> Vec<Hunk> {
            authored
                .iter()
                .find(|(r, _)| r == root)
                .map_or_else(|| hunks.to_vec(), |(_, h)| h.clone())
        };
        let mut info = ChangeInfo::new(ChangeKind::External, EXTERNAL_PID, "disk", now);
        info.author_kind = self.author_kind(crate::store::AuthorKind::External);
        let mut record = Vec::new();
        for (root, hunks) in &root_hunks {
            let old = &before.iter().find(|(r, _)| r == root).expect("a root").1;
            let new = &after.iter().find(|(r, _)| r == root).expect("a root").1;
            let (a, r) = summary::line_counts(old, new, &told_of(root, hunks));
            info.lines_added += a as u64;
            info.lines_removed += r as u64;
            // its hunks are at element identity (v0.9.3), and its record keeps their roots
            // (v0.9.7.2). Without a provenance map (an identity mismatch dropped it) it keeps
            // none, and a revert of it puts back fresh text, as before provenance (U22)
            let pairs = pairs_of
                .iter()
                .find(|(r, _)| r.as_str() == *root)
                .map(|(_, p)| p.as_slice())
                .filter(|p| p.len() == hunks.len());
            #[cfg(feature = "differential")]
            let pairs = pairs.filter(|_| {
                crate::differential::prov_mutant()
                    != Some(crate::differential::ProvMutant::OutsideSaveKeepsNoRoots)
            });
            record.push(record_root(root, old, new.is_empty(), hunks, pairs));
        }
        let change = NewChange {
            info,
            record: RevertRecord {
                author: EXTERNAL_PID.to_owned(),
                on_behalf_of: None,
                at_ms: now,
                roots: record,
                elems: Vec::new(),
            },
            span: Some(ClockSpan {
                client,
                start: clock_before,
                end: st.doc.clock_of(client),
            }),
            provenance: Vec::new(),
            // D1 widened it: the store keeps what the channel reports (v0.9.7)
            authored: (!authored.is_empty()).then(|| {
                root_hunks
                    .iter()
                    .map(|(root, hunks)| ((*root).to_owned(), told_of(root, hunks)))
                    .collect()
            }),
            row_marks: Vec::new(),
            col_remap: false,
            note_rows: Vec::new(),
            blob_refs: BlobRefScan::of(self.pack.blob_ref_roots()),
        };
        versions.push(Version {
            seq,
            at_ms: now,
            reason: VersionReason::External,
            name: None,
            authors: vec![EXTERNAL_PID.to_owned()],
            content: neutral(&after),
            codec: None,
        });
        meta.synced_seq = seq;
        let sync = SyncState {
            hash: h.clone(),
            seq,
            state: replica_state,
        };
        // a native doc's change is its engine's record, pending until this commit writes it
        let native = match self.native_pending(st, 1) {
            Ok(n) => n,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e);
            }
        };
        let entry = LogEntry {
            author: EXTERNAL_PID.to_owned(),
            client,
            at_ms: now,
            via: "disk".to_owned(),
            body: match &native {
                Some((_, at)) => EntryBody::Native(crate::store::NativeRef { at: at[0] }),
                None => EntryBody::Yrs(update),
            },
            on_behalf_of: None,
        };
        let committed = self.commit_disk_rows(
            st,
            &store,
            seq,
            std::slice::from_ref(&entry),
            std::slice::from_ref(&change),
            &versions,
            &meta,
            &sync,
            native.map(|(r, _)| r).as_deref(),
        );
        if let Err(e) = committed {
            self.recover(st, &e.to_string());
            return Err(e);
        }
        // bookkeeping, as for any change
        let mut regions = Vec::new();
        for (root, hunks) in root_hunks {
            let told = told_of(root, &hunks);
            Self::carry(st, root, &told, &hunks, EXTERNAL_PID);
            let mut delta: isize = 0;
            for h in &hunks {
                let s0 = (h.start as isize + delta) as usize;
                regions.push((root.to_owned(), s0, s0 + h.insert.len()));
                delta += h.insert.len() as isize - (h.end - h.start) as isize;
            }
            Self::broadcast(
                st,
                &ChangeEvent {
                    version: seq,
                    pid: EXTERNAL_PID.to_owned(),
                    client,
                    via: "disk".to_owned(),
                    root: root.to_owned(),
                    hunks: told.clone(),
                    at_ms: now,
                    on_behalf_of: None,
                    // the change as the hunk channel and the live window carry it (authored)
                    applied: crate::elem::Applied::Text {
                        root: root.to_owned(),
                        hunks: told,
                    },
                    hidden: Vec::new(),
                    kind: change.info.kind,
                    turn: None,
                    verb: None,
                    kept_pairs: kept_of
                        .iter()
                        .find(|(r, _)| r.as_str() == root)
                        .map(|(_, k)| k.clone())
                        .unwrap_or_default(),
                },
            );
        }
        if let Some(ix) = st.reverts.as_mut() {
            ix.stage(&regions);
            ix.bind(&[seq]);
        }
        st.last_version_seq = seq;
        st.last_change_ms = now;
        st.texts = after;
        st.version = seq;
        if self.keeps_view() {
            // (a text merge keeps no stream: a keyed doc's live view is read afresh)
            Self::drop_live_view(st);
        }
        st.codec = content.codec;
        st.log_entries += 1;
        st.log_bytes += entry.body.yrs_len();
        st.state_bytes += entry.body.yrs_len();
        st.authors.push_back((seq, EXTERNAL_PID.to_owned()));
        if st.authors.len() > AUTHORS_KEPT {
            st.authors.pop_front();
        }
        let d = st.disk.as_mut().expect("has disk");
        d.synced_hash = h;
        d.synced_seq = seq;
        d.replica_bytes = sync.state.len() as u64;
        // a person saved since the kit's recent writes: one of them coming back now is their
        // save, not an echo (v0.9.5)
        d.own.clear();
        d.echoed = None;
        d.kit_wrote = Some(false);
        if was_declined {
            st.declined = None;
            self.emit(AuditEvent::FileRestored {
                key: st.key.clone(),
            });
        }
        self.emit(AuditEvent::ExternalEdit {
            key: st.key.clone(),
            seq,
        });
        self.finish_removals(st, removed, seq - 1, seq, now);
        let settled = self.settle_saved(st, bytes, now);
        // a keyed doc's text roots merged from the file: the keyed watch's frame for it, once
        // the save is the carrier (its view index reads the save's carrier)
        self.flush_watch(st);
        self.watch_outside_save(st, OutsideSaveOutcome::Ingested { rev: seq });
        settled?;
        self.maybe_compact(st);
        Ok(DiskCheck::Ingested { version: seq })
    }

    /// An outside save's one store transaction ([`DocStore::commit_disk`]), and a native doc's
    /// engine `records` with it (its pending ones, which then leave the doc's pending tail).
    #[allow(clippy::too_many_arguments)]
    fn commit_disk_rows(
        &self,
        st: &mut State,
        store: &DocStore,
        expect_first: Seq,
        entries: &[LogEntry],
        changes: &[NewChange],
        versions: &[Version],
        meta: &DocMeta,
        sync: &SyncState,
        records: Option<&[Vec<u8>]>,
    ) -> Result<()> {
        #[cfg(feature = "native")]
        if let Some(records) = records {
            let refs: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
            let gens = st.doc.native_gens_key()?;
            let from = st.doc.native_stored_gen()?;
            let (_, gen) = store.commit_disk_native(
                self.doc_id,
                expect_first,
                entries,
                changes,
                versions,
                meta,
                sync,
                &gens,
                &from,
                &refs,
            )?;
            if let Some(gen) = gen {
                self.native_committed(st, gen)?;
            }
            return Ok(());
        }
        debug_assert!(
            records.is_none(),
            "engine records without the native engine"
        );
        let _ = st;
        store.commit_disk(
            self.doc_id,
            expect_first,
            entries,
            changes,
            versions,
            meta,
            sync,
        )?;
        Ok(())
    }

    /// [`Session::settle_dirty`] after an outside save the store has, `bytes` the save. First
    /// the save is the carrier with its pairing, at the new sync point: whatever
    /// renders the doc that took it (this settle, a write-back, a read) splices into the save,
    /// never into the bytes from the sync point before, whose pairing can name keys the save
    /// took out of the doc (a pack that re-keys on a save: `MPC-E521`, kept for the next read).
    /// Then the save has succeeded, so a failure is reported, never returned. It can't tell
    /// whether the doc differs from the file, so the doc counts as dirty, and the write-back
    /// looks again.
    fn settle_saved(&self, st: &mut State, bytes: &[u8], now: u64) -> Result<()> {
        let late = carrier::planted_settle_before_carrier();
        if !late {
            self.keep_saved_carrier(st, bytes, now);
        }
        let settled = self.settle_dirty(st, now);
        if late {
            self.keep_saved_carrier(st, bytes, now);
        }
        if let Err(e) = settled {
            #[cfg(any(test, feature = "differential"))]
            if crate::differential::resync_mutant()
                == Some(crate::differential::ResyncMutant::SettleReturnsTheError)
            {
                return Err(e);
            }
            Self::mark_dirty(st, now);
            self.disk_error(st, "settling after an outside save", e);
        }
        Ok(())
    }

    /// The outside save taken in (`bytes`, the file at the sync point) is the carrier at the
    /// sync point's seq, with its pairing made from the replica, which holds the save.
    fn keep_saved_carrier(&self, st: &mut State, bytes: &[u8], now: u64) {
        if let Some(seq) = st.disk.as_ref().map(|d| d.synced_seq) {
            self.keep_carrier(st, bytes, seq, now);
        }
    }

    /// After the sync point moved: dirty when the doc differs from the file, clean if not.
    fn settle_dirty(&self, st: &mut State, now: u64) -> Result<()> {
        let live = file_hash(&st.hash_key, &self.render(st)?);
        let d = st.disk.as_mut().expect("has disk");
        if live == d.synced_hash {
            d.dirty_since = None;
            self.resync_replica(st)?;
        } else {
            Self::mark_dirty(st, now);
        }
        Ok(())
    }

    /// [`Session::resync_replica`] if the doc renders to the synced bytes.
    fn resync_if_synced(&self, st: &mut State) -> Result<()> {
        let Some(d) = st.disk.as_ref() else {
            return Ok(());
        };
        if d.synced_hash.is_empty() || d.synced_seq == st.version {
            return Ok(());
        }
        // a keyed doc whose content isn't the content the file holds can't render as the file:
        // nothing to render (the content digests, O(1)); equal ones are confirmed by rendering
        if let (Some((s, synced)), Some(now)) = (st.synced_digest, Self::view_digest(st)) {
            if s == d.synced_seq && synced != now {
                return Ok(());
            }
        }
        if file_hash(&st.hash_key, &self.render(st)?) == d.synced_hash {
            self.resync_replica(st)?;
        }
        Ok(())
    }

    /// Bring the disk replica up to the doc, when the doc renders to the synced bytes (the
    /// caller checked) but has changed since the replica was synced: an edit and its undo, a
    /// delete and a retype, a rewrite and back, a restore or a revert to the file's text.
    /// The replica's text is then right but its elements aren't the doc's: the doc put the
    /// text back as new elements and deleted the old ones. An outside edit made on the
    /// replica would delete elements the doc had already deleted (no-ops) and insert beside
    /// the copy, corrupting the edit (since v0.1.0; fixed in v0.9.4).
    ///
    /// The marker is the doc's change counter (v0.9.5): the replica was synced at version
    /// `synced_seq` (every sync records it, and so does the stored sync state, so a restart
    /// keeps it), and any change since moves `version` past it, a change that only deletes
    /// included. v0.9.4 compared state vectors, which a delete-only change leaves equal: for
    /// text such a change can't leave the bytes as they were, but in a structured doc
    /// deleting an empty or absent cell can, and the stale replica stayed. So this is O(1)
    /// when nothing changed, one full encode when something did; the replica takes the
    /// changes since ([`Session::replica_to`], v0.9.7) instead of a reload. The re-synced
    /// replica is stored as the synced state (the write-back's two calls), so a restart
    /// can't bring the old one back; if storing fails it is reported, and the next load,
    /// which runs this again, heals it.
    fn resync_replica(&self, st: &mut State) -> Result<()> {
        let Some(d) = st.disk.as_mut() else {
            return Ok(());
        };
        if d.synced_seq == st.version {
            // the cross-check: synced at this version, the replica holds the doc's inserts
            // (when decoded: one not decoded yet is the stored synced state)
            debug_assert!(
                d.replica
                    .loaded()
                    .map_or(true, |r| r.same_state_vector(&st.doc)),
                "the disk replica synced at the doc's version holds other inserts"
            );
            return Ok(());
        }
        let state = match self.replica_state(st) {
            Ok(s) => s,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e.into());
            }
        };
        // the replica follows the doc as at a write-back (v0.9.7): the changes since
        // applied to it, or reloaded from `state` when those aren't known
        let in_step = st.texts.clone();
        self.replica_to(st, &state, Some(in_step))?;
        let d = st.disk.as_mut().expect("has disk");
        d.replica_bytes = state.len() as u64;
        d.synced_seq = st.version;
        // the file holds the doc's content now
        st.synced_digest = Self::view_digest(st).map(|x| (st.version, x));
        let d = st.disk.as_mut().expect("has disk");
        let sync = SyncState {
            hash: d.synced_hash.clone(),
            seq: st.version,
            state,
        };
        // one transaction (v0.9.8): no file is written here, so there is no write in flight to
        // record first; the rows are the same as recording it and promoting it at once
        let stored = self.store(st).and_then(|store| {
            let mut meta = store.meta(self.doc_id)?;
            meta.synced_hash = Some(sync.hash.clone());
            meta.synced_seq = sync.seq;
            // (no entries: the next version as `State::next_seq`, field by field, `d` held)
            let next = st.version.max(st.lost_through) + 1;
            store.commit_disk(self.doc_id, next, &[], &[], &[], &meta, &sync)?;
            Ok(())
        });
        if let Err(e) = stored {
            self.disk_error(st, "recording the re-synced disk replica", e);
        }
        // the same bytes, maybe new keys: the carrier's pairing is made again
        let seq = st.version;
        self.resync_pairing(st, seq);
        Ok(())
    }

    /// After an outside save is merged into the doc (v0.9.5): the disk replica takes the
    /// file's text (`file`, every root; `file_edits` the save on the replica's text). Returns
    /// its state, to be stored as the synced state, and whether it is the doc.
    /// - When the doc now holds the file's text, the replica is the doc: the same elements,
    ///   brought forward by the updates since its last sync ([`Session::replica_to`],
    ///   v0.9.7; the caller has added the merged save's), not reloaded from the encoding.
    /// - Otherwise (the doc holds changes the file doesn't have yet; the write-back follows)
    ///   the save is made on the replica as a client of its own, one the doc never holds.
    ///   The doc doesn't render the synced bytes until it changes again (which moves its
    ///   version past `synced_seq`) or is written back, and either replaces the replica
    ///   whole; nothing is ever merged from it into the doc. An incremental write-back must
    ///   likewise replace such a replica whole (its state vector names a client the doc
    ///   lacks).
    ///
    /// The replica is no longer the base an outside save is made on (only its text is), so
    /// this keeps the sync check meaningful and the stored state small; it is the one
    /// place an ingest sets the replica.
    ///
    /// `texts`: the doc's texts now (shared, v0.24): a held save's replica takes them.
    fn replica_to_file(
        &self,
        st: &mut State,
        file: &[(String, Neutral)],
        file_edits: &[Edit],
        texts: SharedTexts,
    ) -> Result<(Vec<u8>, bool)> {
        // the doc's texts as they are now (`st.texts` follows after the bookkeeping)
        let mut held = true;
        for (root, n) in file {
            let Some(t) = n.as_text() else {
                unreachable!("`ordered_roots` takes text roots only")
            };
            held &= st.doc.text(root)? == t;
        }
        if held {
            // the stored synced state is the doc's
            let state = self.replica_state(st)?;
            // the replica becomes the doc as a write-back makes it (v0.9.7): brought forward
            // by the updates the doc took since its last sync (the merged save's included),
            // reloaded from `state` only when those aren't known. Then in step; a text-only
            // replica takes the doc's texts (`texts`, shared)
            self.replica_to(st, &state, Some(texts))?;
            return Ok((state, true));
        }
        if st.disk.as_ref().expect("has disk").replica.is_text() {
            // a text doc's replica is the file's texts, whatever the doc holds
            let texts: SharedTexts = file
                .iter()
                .filter_map(|(root, n)| {
                    let root = self.schema.roots.iter().find(|(r, _)| r == root)?.0;
                    Some((root, SharedText::new(n.as_text()?.to_owned())))
                })
                .collect();
            // the stored state: a native doc's texts; a Yrs doc's synced state with the save
            // made on it as a client of its own, decoded from the store on demand (v0.23)
            let state = match st.doc.is_native() {
                true => text_replica::encode_texts(&texts),
                false => self.synced_state_with_save(st, file_edits)?,
            };
            let d = st.disk.as_mut().expect("has disk");
            d.replica = Replica::Text(texts);
            d.catch_up = None;
            return Ok((state, false));
        }
        let d = st.disk.as_mut().expect("has disk");
        // the replica takes a save the doc never holds (a client of its own, below): the next
        // write-back replaces it whole (v0.9.7), never brings it forward
        d.catch_up = None;
        if !file_edits.is_empty() {
            let own = loop {
                let c = mint_client_id();
                if st.doc.clock_of(c) == 0 && d.replica.get()?.clock_of(c) == 0 {
                    break c;
                }
            };
            d.replica.get()?.edit_as(own, file_edits)?;
        }
        Ok((d.replica.get()?.encode_state()?, false))
    }

    /// Write the doc to its file if the file doesn't hold it. Merges an outside edit first,
    /// so the file is never overwritten with content the kit hasn't seen (except for one
    /// written between that read and the rename). Atomic; keeps the file's mode. Never makes
    /// the file again: deleted before the rename, it stays deleted (`Missing`, as a delete
    /// found before the write-back); another file put in its place since the look below is
    /// left as it is, and the next write-back takes it in first (`disk::Place::Replace`).
    fn write_back(&self, st: &mut State, now: u64) -> Result<bool> {
        if st.disk.is_none() || st.declined.is_some() {
            return Ok(false);
        }
        // an app is reading the version pinned for it (`note_opened`, `FileNow`): wait
        if Self::held(st, now) {
            return Ok(false);
        }
        timed!(WriteBack);
        // the file holds the synced content unless it holds an older write of ours
        let stale = match self.disk_check(st, now, true)? {
            DiskCheck::Missing | DiskCheck::Declined(_) => return Ok(false),
            DiskCheck::OwnWrite => true,
            _ => false,
        };
        let bytes = {
            prof!("wb.render");
            self.render(st)?
        };
        let h = file_hash(&st.hash_key, &bytes);
        let d = st.disk.as_mut().expect("has disk");
        if h == d.synced_hash && !stale {
            // nothing to write, but the doc may have changed since the replica was synced
            // (a change that moved no byte): the replica becomes the doc (v0.9.4), and it is
            // known to render as the file
            d.dirty_since = None;
            self.resync_replica(st)?;
            self.note_rendered(st, st.version, &h);
            return Ok(false);
        }
        // the disk replica, decoded now if a reopen left it encoded (v0.9.8): a stored sync
        // state that doesn't decode fails the write-back here, before anything is written,
        // with the error opening the doc gave before v0.9.8 (a native doc's is its texts)
        d.replica.ensure()?;
        // the file this write-back replaces: the one the check above read (its stat, taken
        // in this call), else the one the look below finds. The write never makes it again,
        // and replaces it only while it is still that file (`disk::Place::Replace`)
        let (path, root, read) = (d.path.clone(), d.root.clone(), d.stat.map(|s| s.stat));
        let (real, looked) = match disk::probe(&path, &root) {
            Ok(Probe::File { real, stat, .. }) => (real, stat),
            Ok(_) => {
                self.set_missing(st);
                return Ok(false);
            }
            Err(e) => {
                let p = path.display().to_string();
                return Err(self.disk_error(st, &p, e));
            }
        };
        let seen = read.unwrap_or(looked);
        let encoded = {
            prof!("wb.encode_state");
            self.replica_state(st)
        };
        let state = match encoded {
            Ok(s) => s,
            Err(e) => {
                self.recover(st, &e.to_string());
                return Err(e.into());
            }
        };
        let store = self.store(st)?.clone();
        let pending = SyncState {
            hash: h.clone(),
            seq: st.version,
            state,
        };
        let recorded = {
            prof!("wb.set_pending_sync");
            store.set_pending_sync(self.doc_id, &pending)?
        };
        let written = {
            prof!("wb.atomic_write");
            timed!(WriteBackFile);
            // beneath the root, through the folder's handle: a link put on the path since the
            // look above refuses it (gone), and nothing is written; a file deleted since is
            // never made again, and another file put in its place is never written over
            let place = disk::Place::Replace { seen };
            disk::atomic_write(&path, &root, place, &bytes)
        };
        let stat = match written {
            Ok(Ok((stat, dir_sync))) => {
                if let Some(e) = dir_sync {
                    self.disk_error(st, "fsync of the file's folder", e);
                }
                stat
            }
            // gone (deleted, or a link or a folder put there, since the look or before the
            // rename): as a delete found before the write-back (the doc and its history kept)
            Ok(Err(NotWritten::Refused(_))) => {
                let _ = store.clear_pending_sync(self.doc_id);
                self.set_missing(st);
                return Ok(false);
            }
            // another program's file took its place: left as it is, the doc still unwritten;
            // the next write-back's check takes that file in as an outside save first
            Ok(Err(NotWritten::Replaced)) => {
                let _ = store.clear_pending_sync(self.doc_id);
                return Ok(false);
            }
            Err(e) => {
                let _ = store.clear_pending_sync(self.doc_id);
                return Err(self.disk_error(st, &real.display().to_string(), e));
            }
        };
        // the file is in place: memory follows whatever the store does (if recording it
        // fails, the next load sees the file matches the write in flight and promotes it)
        let promoted = {
            prof!("wb.promote");
            store.meta(self.doc_id)
        }
        .and_then(|mut meta| {
            prof!("wb.promote");
            meta.synced_hash = Some(h.clone());
            meta.synced_seq = st.version;
            store.promote_written_sync(self.doc_id, &meta, &recorded)
        });
        if let Err(e) = promoted {
            self.disk_error(st, "recording the write-back", e);
        }
        // the file and the store are done: memory follows them, then any failure is reported
        let replica = {
            prof!("wb.replica_to");
            let in_step = st.texts.clone();
            self.replica_to(st, &pending.state, Some(in_step))
        };
        let d = st.disk.as_mut().expect("has disk");
        d.replica_bytes = pending.state.len() as u64;
        d.synced_hash = h.clone();
        d.synced_seq = st.version;
        d.own.push_back((h, now));
        d.kit_wrote = Some(true);
        d.echoed = None;
        while d.own.len() > OWN_WRITES_KEPT {
            d.own.pop_front();
        }
        d.stat = Some(disk::Seen::now(stat));
        d.dirty_since = None;
        // the file holds the doc's content now
        st.synced_digest = Self::view_digest(st).map(|x| (st.version, x));
        // the bytes written are the carrier
        if !carrier::planted_carrier_stale() {
            // a pack that pairs pairs the bytes with the content just written
            let held = match self.pack.wants_pairing() {
                true => self.content(st).ok(),
                false => None,
            };
            self.keep_carrier_held(st, &bytes, st.version, now, held.as_deref());
        }
        replica?;
        Ok(true)
    }

    /// The disk replica becomes the live doc's state (`state`, its encoding), as a write-back
    /// or an outside save the doc now holds leaves it (v0.9.7). In step: the updates the live doc took since are applied to it,
    /// O(those changes). Otherwise (not known, an apply that fails, or the test-only switch
    /// to the old path) it is reloaded from `state`, O(the doc). Every time, the result's
    /// state vector is compared with the doc's (O(clients): an insert lost or foreign); one
    /// time in [`Config::writeback_check_every`] its deletions and texts are too (a lost
    /// delete; not the encodings, which may differ for equal content). A mismatch is
    /// reported ([`AuditEvent::DiskReplicaMismatch`]) and the replica reloaded. Fails only if
    /// `state` doesn't load (never on a correct stream: it was just encoded from the live
    /// doc); the changes since are then not known.
    /// `texts`: the doc's texts when the caller has them (the session's, in step; a held
    /// save's, the file's), else read from the doc.
    fn replica_to(&self, st: &mut State, state: &[u8], texts: Option<SharedTexts>) -> Result<()> {
        let key = st.key.clone();
        let version = st.version;
        let every = u64::from(self.config.writeback_check_every);
        let d = st.disk.as_mut().expect("has disk");
        if d.texts_only {
            // a text doc's replica takes the doc's texts: no engine state, no catch-up. One a
            // reopen left encoded is decoded first (v0.9.8): a stored sync state that doesn't
            // decode is an error, never replaced unseen
            d.replica.ensure()?;
            let texts = match texts {
                Some(t) => t,
                None => self.doc_texts(&st.doc)?,
            };
            d.writebacks += 1;
            d.replica = Replica::Text(texts);
            d.catch_up = None;
            let _ = state;
            return Ok(());
        }
        // a replica a reopen left encoded is decoded first (v0.9.8): a stored sync state that
        // doesn't decode is an error, never replaced unseen by the reload below
        d.replica.get()?;
        d.writebacks += 1;
        #[cfg(any(test, feature = "differential"))]
        let old_path = crate::differential::full_writeback();
        #[cfg(not(any(test, feature = "differential")))]
        let old_path = false;
        let caught_up = match d.catch_up.take() {
            Some(updates) if !old_path => d
                .replica
                .get()
                .and_then(|r| updates.iter().try_for_each(|u| r.apply_trusted(u)))
                .is_ok(),
            _ => false,
        };
        let mut reload = !caught_up;
        // the first catch-up after a reopen rests on the store's word that its synced state
        // was the doc's (`attach_file`): the texts are compared before it is trusted, O(doc)
        // once per load (v0.10.0.3). Other text there is a stale merge base, a bug in the
        // kit: reported, and reloaded below before the doc is declared in sync. The checks
        // below run as well (a replica can fail both)
        let from_store = std::mem::take(&mut d.step_from_store);
        if caught_up && from_store {
            if let Some(r) = d.replica.loaded() {
                let (mut doc_len, mut replica_len, mut same) = (0u64, 0u64, true);
                for (root, kind) in self.schema.roots {
                    if !matches!(kind, Kind::Text) {
                        continue;
                    }
                    let (a, b) = (st.doc.text(root)?, r.text(root)?);
                    doc_len += a.len() as u64;
                    replica_len += b.len() as u64;
                    same &= a == b;
                }
                if self.structured {
                    let (a, b) = (st.doc.keyed_state()?, r.keyed_state()?);
                    same &= a.roots.iter().zip(&b.roots).all(|((_, x), (_, y))| x == y);
                }
                if !same {
                    reload = true;
                    self.emit(AuditEvent::DiskReplicaRepaired {
                        key: key.clone(),
                        doc_len,
                        replica_len,
                    });
                }
            }
        }
        // every time, O(clients): the replica holds exactly the doc's inserts (a lost or
        // foreign insert shows); one in `every`, O(doc): the same deletions and texts too (a
        // lost delete). Not the encodings: upstream may split equal content into blocks
        // differently on the two docs.
        let sampled = every != 0 && d.writebacks % every == 0;
        if caught_up
            && d.replica.loaded().is_some_and(|r| {
                !r.same_state_vector(&st.doc) || (sampled && !r.same_content(&st.doc))
            })
        {
            reload = true;
            self.emit(AuditEvent::DiskReplicaMismatch { key, version });
        }
        if !reload {
            st.disk.as_mut().expect("has disk").caught_up += 1;
        }
        if reload {
            match Doc::load(self.schema, state) {
                Ok(r) => {
                    let d = st.disk.as_mut().expect("has disk");
                    d.replica = Replica::Doc(self.checked(r));
                }
                // never on a correct stream; the next sync tries again from scratch
                Err(e) => {
                    st.disk.as_mut().expect("has disk").catch_up = None;
                    return Err(e.into());
                }
            }
        }
        st.disk.as_mut().expect("has disk").catch_up = Some(Vec::new());
        Ok(())
    }

    /// After a store failure: the disk replica and format back to what the store holds.
    fn reload_disk(&self, st: &mut State) {
        // the live doc was reloaded: the replica is not known to be in step with it, whatever
        // follows (an update already applied to the replica may not have been stored)
        if let Some(d) = st.disk.as_mut() {
            d.catch_up = None;
        }
        let Some(store) = st.store.clone() else {
            return;
        };
        if let Ok(meta) = store.meta(self.doc_id) {
            st.codec = meta.codec;
            st.declined = meta.declined;
        }
        let Some(texts_only) = st.disk.as_ref().map(|d| d.texts_only) else {
            return;
        };
        if let Ok((Some(s), _)) = store.sync_states(self.doc_id) {
            let loaded = self.replica_loaded(st, &s.state, texts_only);
            let d = st.disk.as_mut().expect("has disk");
            if let Ok(r) = loaded {
                d.replica = r;
                d.replica_bytes = s.state.len() as u64;
                d.synced_hash = s.hash;
                d.synced_seq = s.seq;
                // read from the store again: the sync point is the stored one
                d.kit_wrote = None;
            }
        }
    }
}

pub(crate) fn probe_problem(path: &Path, p: &Probe) -> String {
    match p {
        Probe::File { .. } => format!("{} is a file", path.display()),
        Probe::Missing => format!("{} does not exist", path.display()),
        Probe::NotFile => format!("{} is not a regular file", path.display()),
        Probe::Link => format!(
            "{} has a link on its path (links under the root are never followed)",
            path.display()
        ),
        Probe::Outside => format!("{} is outside the root", path.display()),
    }
}

pub(crate) fn probe_error(path: &Path, p: &Probe) -> SessionError {
    SessionError::BadPath(probe_problem(path, p))
}

/// A version's content and, for a structured doc, its codec settings
/// ([`Session::snapshot`]).
type Snapshot = (Vec<(String, Neutral)>, Option<Vec<u8>>);

/// What a loaded or imported doc starts from.
struct Init {
    doc_id: DocId,
    meta: DocMeta,
    doc: Doc,
    version: Seq,
    /// Log since the snapshot: (entries, bytes).
    log: (u64, u64),
    state_bytes: u64,
    authors: VecDeque<(Seq, String)>,
    now: u64,
    /// The store's rollback epoch, read before the load's (or the create's) first read.
    epoch: u64,
}

/// One change for [`Session::commit`].
struct Step {
    edits: Vec<Edit>,
    kind: ChangeKind,
    /// A restore's version, a revert's change.
    of: Option<u64>,
    /// An undo, redo or revert: per edit, per hunk, the roots it puts back (U23).
    restores: Option<Vec<Option<Vec<Ids>>>>,
    /// A structured undo, redo or revert: per `(root, key)`, the value write it puts back.
    elem_restores: grid::ElemRestores,
}

/// Ids as the store keeps roots.
fn root_runs(ids: &Ids) -> RootRuns {
    ids.runs()
        .iter()
        .map(|r| (r.bytes, r.units, r.start.client, r.start.clock))
        .collect()
}

/// One root of a change's revert record: its canonical hunks with the deleted text and,
/// when known, per hunk the roots of what it deleted and of what it inserted (record v2).
pub(super) fn record_root(
    root: &str,
    before: &str,
    empty_after: bool,
    hunks: &[Hunk],
    roots: Option<&[(Ids, Ids)]>,
) -> RecordRoot {
    RecordRoot {
        root: root.to_owned(),
        empty_after,
        hunks: hunks
            .iter()
            .enumerate()
            .map(|(k, h)| RecordHunk {
                start: h.start as u64,
                end: h.end as u64,
                insert: h.insert.clone(),
                deleted: before[h.start..h.end].to_owned(),
                redacted: false,
                roots: roots.map(|r| HunkRoots {
                    deleted: root_runs(&r[k].0),
                    inserted: root_runs(&r[k].1),
                }),
            })
            .collect(),
    }
}

struct Applied {
    update: Vec<u8>,
    /// The engine clocks of `update`'s inserted text (blame's index).
    span: Option<(u64, u64)>,
    roots: Vec<(String, Vec<Hunk>)>,
    regions: Vec<Region>,
    record: Vec<RecordRoot>,
    /// The provenance rows of the elements it put back (U23).
    prov_rows: Vec<ProvRow>,
    /// D1 widened a root's hunks: `roots` (authored) differ from `record` (widened), so the
    /// store keeps `roots` beside the record (v0.9.7).
    widened: bool,
    kind: ChangeKind,
    of: Option<u64>,
    changed: Vec<LineRange>,
    added: usize,
    removed: usize,
    last_end: Option<(String, usize)>,
    /// A structured change: its ops by key per root (record v3), its counts, the applied
    /// stream, the list elements it touched (version cuts), and the cells it wrote
    /// into deleted rows or columns.
    elems: Vec<ElemRoot>,
    counts: Vec<ElemCounts>,
    stream: Vec<crate::elem::Applied>,
    touched: usize,
    hidden: Vec<HiddenCellWrite>,
}

/// The log's bytes, times this, must reach the snapshot's for a compaction past
/// [`Config::compact_entries`] (v0.9.8): a compaction encodes and stores the whole state, so
/// spacing them by the log's size relative to the state's keeps their cost per change constant
/// as the history grows, instead of one per `compact_entries` changes whatever the state.
pub(crate) const COMPACT_STATE_RATIO: u64 = 4;
/// The log never holds more than [`Config::compact_entries`] times this many entries (v0.9.8):
/// a load replays the log, so its length stays bounded whatever the state's size.
pub(crate) const COMPACT_ENTRIES_MAX_FACTOR: u64 = 8;

/// Whether the log is due for a compaction after an append ([`Config::compact_entries`],
/// [`Config::compact_bytes`]; v0.9.8). `state_bytes` is the snapshot's bytes plus the log's.
/// - Never before `compact_entries` entries, unless the log reaches `compact_bytes`.
/// - From `compact_entries` entries on, once the log's bytes are at least a
///   [`COMPACT_STATE_RATIO`]th of the snapshot's (a small doc, or no snapshot yet: at
///   `compact_entries`, as before v0.9.8).
/// - Always at `compact_entries` x [`COMPACT_ENTRIES_MAX_FACTOR`] entries or at
///   `compact_bytes` bytes, whichever comes first (the hard bounds).
pub(crate) fn compact_due(c: &Config, entries: u64, log_bytes: u64, state_bytes: u64) -> bool {
    if log_bytes >= c.compact_bytes
        || entries >= c.compact_entries.saturating_mul(COMPACT_ENTRIES_MAX_FACTOR)
    {
        return true;
    }
    let snapshot = state_bytes.saturating_sub(log_bytes);
    entries >= c.compact_entries && log_bytes.saturating_mul(COMPACT_STATE_RATIO) >= snapshot
}

#[cfg(test)]
mod compact_due_tests {
    use super::{compact_due, Config, COMPACT_ENTRIES_MAX_FACTOR};

    fn c() -> Config {
        Config {
            compact_entries: 100,
            compact_bytes: 1 << 20,
            ..Config::default()
        }
    }

    #[test]
    fn a_small_snapshot_compacts_at_compact_entries_as_before() {
        // no snapshot yet: the state is the log
        assert!(!compact_due(&c(), 99, 5_000, 5_000));
        assert!(compact_due(&c(), 100, 5_000, 5_000));
        // a snapshot smaller than four logs
        assert!(compact_due(&c(), 100, 5_000, 5_000 + 20_000));
    }

    #[test]
    fn a_large_snapshot_waits_for_a_quarter_of_it_up_to_the_hard_bound() {
        let snapshot = 400_000;
        assert!(!compact_due(&c(), 100, 5_000, snapshot + 5_000));
        assert!(!compact_due(&c(), 500, 99_999, snapshot + 99_999));
        assert!(compact_due(&c(), 500, 100_000, snapshot + 100_000));
        // the entries bound, whatever the sizes
        let max = 100 * COMPACT_ENTRIES_MAX_FACTOR;
        assert!(!compact_due(&c(), max - 1, 5_000, snapshot + 5_000));
        assert!(compact_due(&c(), max, 5_000, snapshot + 5_000));
    }

    #[test]
    fn the_byte_bound_holds_at_any_entry_count() {
        assert!(compact_due(&c(), 1, 1 << 20, (1 << 20) + 10_000_000));
        assert!(!compact_due(&c(), 1, (1 << 20) - 1, (1 << 20) + 10_000_000));
    }
}

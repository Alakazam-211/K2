//! What the host application provides: rights, the clock, and an audit sink.

use super::awareness::{ClaimEnd, ClaimId, ReservationEnd};
use super::participant::{ConnId, Participant};
use super::position::LineRange;
use crate::doc::ClientId;
use crate::store::{DocKey, Seq};

/// What a participant may do with one doc, as the host decides it.
///
/// `#[non_exhaustive]`: build it with the constructors ([`Rights::none`],
/// [`Rights::read_only`], [`Rights::editor`], [`Rights::full`]) and adjust with
/// [`Rights::with_history`], [`Rights::with_owner`] and [`Rights::with_comment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Rights {
    /// Read the doc, be present in it, subscribe. Every call needs it.
    pub read: bool,
    /// Change the doc (and place a caret). Meaningless without `read`.
    pub edit: bool,
    /// Read its history: versions, log, diff, show, blame, and the approval state of
    /// other people's on-behalf changes. **Never implied** by read or edit: grant it
    /// explicitly. Meaningless without `read`.
    pub history: bool,
    /// The doc's owner (the host decides who: e.g. the workspace owner and admins):
    /// breaking someone else's tier-0 lease, purge and participant erasure. **Never implied** by any other right, not even
    /// [`Rights::full`]: grant it with [`Rights::with_owner`]. Meaningless without `read`.
    pub owner: bool,
    /// Comment on the doc: start, reply to, resolve and re-anchor comment threads
    /// (`docs/SESSIONS.md`, "Annotations"). **Implied by edit** (a product ruling): with
    /// `edit` it is never consulted. A read-only share comments only when the host grants it
    /// ([`Rights::with_comment`]). Meaningless without `read`.
    pub comment: bool,
}

impl Rights {
    /// No access.
    pub const fn none() -> Self {
        Self {
            read: false,
            edit: false,
            history: false,
            owner: false,
            comment: false,
        }
    }

    /// Read only. History is not included; add it with [`Rights::with_history`].
    pub const fn read_only() -> Self {
        Self {
            read: true,
            ..Self::none()
        }
    }

    /// Read and edit (editing without reading is not a thing). No history.
    pub const fn editor() -> Self {
        Self {
            read: true,
            edit: true,
            ..Self::none()
        }
    }

    /// Read, edit and history (not owner).
    pub const fn full() -> Self {
        Self {
            read: true,
            edit: true,
            history: true,
            owner: false,
            comment: false,
        }
    }

    /// The same rights with `history` set or cleared.
    pub const fn with_history(self, history: bool) -> Self {
        Self { history, ..self }
    }

    /// The same rights with `owner` set or cleared.
    pub const fn with_owner(self, owner: bool) -> Self {
        Self { owner, ..self }
    }

    /// The same rights with `comment` set or cleared (edit implies it either way).
    pub const fn with_comment(self, comment: bool) -> Self {
        Self { comment, ..self }
    }

    /// Whether these rights may comment: `comment`, or `edit`, which implies it.
    pub const fn may_comment(&self) -> bool {
        self.read && (self.comment || self.edit)
    }

    /// Same as [`Rights::none`] (kept from before amendment 1).
    pub const NONE: Rights = Rights::none();
    /// Same as [`Rights::read_only`] (kept from before amendment 1).
    pub const READ: Rights = Rights::read_only();
    /// Same as [`Rights::editor`] (kept from before amendment 1).
    pub const EDIT: Rights = Rights::editor();
}

/// The host application, as the kit sees it. Identity, permission and time belong to the
/// host; the kit never decides them itself.
///
/// **Called with a session locked.** Implementations must be quick and must not call back
/// into the kit (a session or the manager): that would deadlock.
pub trait Host: Send + Sync {
    /// Current rights of `who` on the doc at `key`. Asked at join and on **every** call (read
    /// for every call, edit for every edit), and by [`crate::session::Session::recheck_rights`].
    fn rights(&self, who: &Participant, key: &DocKey) -> Rights;

    /// Milliseconds on the host's clock (wall or monotonic; only differences matter, except
    /// that `at_ms` in the log and versions is stored as given). Injectable for tests.
    fn now_ms(&self) -> u64;

    /// An audit or operational event. Metadata only: the kit never puts doc content here.
    fn on_event(&self, ev: &AuditEvent);

    /// Tier 0: the folder for conflict copies of `file` (its real path, inside its root),
    /// e.g. a folder the host keeps out of version control. The kit creates it if missing.
    /// Default `None`: beside the file. Called with the session locked, when a copy is about
    /// to be written: quick, no I/O needed (the kit does the I/O).
    fn conflict_dir(&self, file: &std::path::Path) -> Option<std::path::PathBuf> {
        let _ = file;
        None
    }

    /// Tier 0: the conflict copy's file name for the file `file_name`, made at `at_ms` (host
    /// clock, ms since the Unix epoch), holding `who`'s content (the replaced version's author
    /// name, or the lease holder's), e.g. `notes (Ada's version).md`: the words are the
    /// host's. Default `None`: the pack's name ([`crate::session::BlobPack::conflict_copy_name`]),
    /// whose default is [`crate::session::conflict_copy_name`]. A name that is empty, `.`,
    /// `..` or has a path separator is passed over for the pack's; an existing file is never
    /// overwritten (the kit adds ` 2`, ` 3`...). Called with the session locked: quick, no I/O.
    fn conflict_copy_name(&self, file_name: &str, at_ms: u64, who: &str) -> Option<String> {
        let _ = (file_name, at_ms, who);
        None
    }

    /// The doc a file is, when the host serves it as a kit document: its key. The kit asks it
    /// for a conflict copy it just wrote, so a keyed watch's `outside_save` frame names the
    /// copy's doc address beside its path. Called with the session locked: quick, no I/O.
    /// Default `None`: the frame gives the path only.
    fn document_at(&self, file: &std::path::Path) -> Option<DocKey> {
        let _ = file;
        None
    }
}

/// The right a refused call needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Need {
    Read,
    Edit,
    /// [`Rights::history`]: reading history, or someone else's approval state.
    History,
    /// Not a right the host grants: only the person a change was made on behalf of
    /// ([`super::Participant::on_behalf_of`]) may approve or decline it.
    Approver,
    /// [`Rights::owner`]: breaking someone else's lease, purging.
    Owner,
    /// `revert <change>`: only the change's author, the person it was made for
    /// ([`super::Participant::on_behalf_of`]), or an owner ([`Rights::owner`]) may revert it.
    /// The host can say so: "only the author, the person it was made for, or an owner can
    /// revert this". Also deleting a comment: its author, the person it was for, or an owner.
    AuthorOrOwner,
    /// [`Rights::comment`] (implied by [`Rights::edit`]): starting, replying to, resolving or
    /// re-anchoring a comment thread.
    Comment,
}

/// The call that was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Action {
    Join,
    Touch,
    Read,
    Roster,
    View,
    Cursor,
    Subscribe,
    Edit,
    WriteBase,
    Undo,
    Redo,
    /// [`crate::session::Session::set_approval`], [`crate::session::BlobSession::set_approval`].
    Approve,
    /// [`crate::session::Session::approval`] / [`crate::session::Session::approvals`], and
    /// the [`crate::session::BlobSession`] calls of those names.
    ReadApproval,
    /// [`crate::session::Session::flush`].
    Flush,
    /// Tier 0: acquiring, renewing or releasing a lease.
    Lease,
    /// Taking, renewing, releasing or waiting on a claim (amendment 13).
    Claim,
    /// [`crate::session::Session::activity`].
    Activity,
    /// Tier 0: breaking someone else's lease (owner only).
    BreakLease,
    /// Noting or clearing the version an app opened (`note_opened`, `clear_opened`).
    Opened,
    /// Tier 0: restoring an older version.
    Restore,
    /// Listing or reading versions, naming one (tier 0 and text docs).
    Versions,
    /// `revert <change>`.
    Revert,
    /// `log`, `diff --version`, `show --version`.
    History,
    /// `purge` and participant erasure (owner only).
    Purge,
    /// `blame` (text and tier 0).
    Blame,
    /// `rows drop-deleted` (owner only).
    DropDeleted,
    /// Comment threads: start, reply, resolve, reopen, delete, re-anchor, list.
    Annotate,
}

/// What a purge targeted, as [`AuditEvent::Purged`] records it: metadata only (never the
/// text, never a hash of it; an erased pid appears only as its pseudonym).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PurgedScope {
    /// The whole history before the purge.
    History,
    /// Changes `from..=to`.
    Changes {
        from: crate::store::Seq,
        to: crate::store::Seq,
    },
    /// Versions `from..=to`.
    Versions {
        from: crate::store::VersionId,
        to: crate::store::VersionId,
    },
    /// A text the owner named, of `bytes` bytes.
    Text { bytes: usize },
    /// Participant erasure, to `pseudonym`.
    Participant { pseudonym: String },
    /// A table's cell (its row and column keys: identities, not content).
    Cell { row: String, col: String },
    /// A table's row (its key).
    Row { row: String },
    /// Tier 0: blob versions (`None`: every one but the current).
    BlobVersions {
        version: Option<crate::store::VersionId>,
    },
    /// Annotations ([`crate::annot::AnnotPurge`]): one comment (`thread` and `comment`), one
    /// thread (`thread`), or every thread (neither).
    Annotations {
        thread: Option<crate::annot::ThreadId>,
        comment: Option<u32>,
    },
    /// Annotations holding a text the owner named, of `bytes` bytes.
    AnnotationText { bytes: usize },
}

/// How a tier-0 lease ended ([`AuditEvent::LeaseEnded`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LeaseEnd {
    /// The holder released it (or the write that took it automatically finished).
    Released,
    /// It ran out on the host's clock.
    Expired,
    /// An owner broke it ([`AuditEvent::LeaseBroken`] carries who).
    Broken,
    /// The holder was kicked or lost read.
    HolderRemoved,
}

/// Why a participant left. Non-exhaustive: a host's match takes a wildcard arm, so a later
/// reason doesn't break it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LeaveReason {
    /// [`crate::session::Session::leave`].
    Left,
    /// Idle past [`crate::session::Config::idle_leave_ms`] without a hold.
    Idle,
    /// [`crate::session::Session::kick`] by the host (all of the pid's connections leave).
    Kicked,
    /// The host stopped granting read (all of the pid's connections leave).
    RightsLost,
    /// Grouped commits ([`crate::store::CommitDurability::Grouped`]): a commit failed at the
    /// disk and the doc reloaded at the store's durable state ([`AuditEvent::RolledBack`]);
    /// every connection leaves, and joins again under a fresh writer, then reads the doc again.
    RolledBack,
}

/// Something the host may want to audit or log. Never carries doc content.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AuditEvent {
    /// A connection joined (one pid may hold several).
    Joined {
        key: DocKey,
        pid: String,
        conn: ConnId,
        client: ClientId,
    },
    /// A connection left.
    Left {
        key: DocKey,
        pid: String,
        conn: ConnId,
        reason: LeaveReason,
    },
    /// A call was refused for lack of a right.
    Refused {
        key: DocKey,
        pid: String,
        action: Action,
        need: Need,
    },
    /// Compaction failed. Nothing is lost (the log is intact); the store just stays larger.
    CompactFailed { key: DocKey, error: String },
    /// A store write failed mid-edit. The session reloaded from the store; carets, viewing
    /// ranges and undo history were reset.
    Recovered { key: DocKey, error: String },
    /// Grouped commits ([`crate::store::CommitDurability::Grouped`]): a commit failed at the
    /// disk, so the store was reopened at its durable state and this live doc reloaded from it,
    /// as after an abrupt stop. Changes from `lost_from` on, if any, were lost; the doc is at
    /// `durable_seq`. Carets, viewing ranges and undo history were reset. Next step: changes
    /// after `durable_seq` were lost in an abrupt stop; agents holding later versions must
    /// read the doc again.
    RolledBack {
        key: DocKey,
        lost_from: crate::store::Seq,
        durable_seq: crate::store::Seq,
    },
    /// Grouped commits: a commit failed at the disk (`error`), and the store was reopened at
    /// its durable state; each live doc then raises [`AuditEvent::RolledBack`] (a tier-0 doc
    /// is closed instead, and reloads at its next open).
    StoreRolledBack { error: String },
    /// The file was edited outside the kit; the edit was merged in as change `seq` (by
    /// [`crate::session::EXTERNAL_PID`]). For a tier-0 blob doc, `seq` is the version the
    /// save became.
    ExternalEdit { key: DocKey, seq: crate::store::Seq },
    /// A host noted the version an app opened (`note_opened`): a save from that app merges
    /// from it. `version`: a live doc's change seq, a blob doc's version id.
    OpenedNoted { key: DocKey, version: u64 },
    /// The doc's pin was dropped: `why` is `cleared` (the host's call), `not_held` (its version
    /// is gone, found at use) or `replaced` (a later note).
    OpenedDropped {
        key: DocKey,
        version: u64,
        why: &'static str,
    },
    /// An outside save (change `change`, by [`crate::session::EXTERNAL_PID`]) overrode
    /// someone's live work. Two kinds, one per doc kind:
    /// - a grid doc: the save overrode a live grid element (contract §2.9.1): the file's value
    ///   won where both sides changed it (`rule`: `cell`, `name`, `quoting`, `edited_row` (the
    ///   file deleted a row the live side edited), `deleted_row` (the file brought back a row
    ///   the live side deleted), `moved_row`, and the column forms). `region` names it by key
    ///   (`r2/c3`, `row r4`, `col c2`, `name of c2`); `by` is who wrote the live value (or
    ///   deleted, moved the element), when the store knows; `version` the version that holds
    ///   the live value. A heads-up note goes to `by` too
    ///   ([`crate::session::Session::take_notes`]).
    /// - a text doc: the save may have removed or replaced text `by` wrote, within the rule's
    ///   bound (`docs/SESSIONS.md`, "When an outside save removes someone's text"). `region` is
    ///   line numbers only: no document text. `rule`: `removed_text`, `replaced_text`,
    ///   `not_computed` (the removal couldn't be read: the save still applied; `by` is `None`),
    ///   `notes_dropped` (the unload hand-off's bound went: `region` says how many). `by` can be
    ///   `kit:external` or `kit:import`: an audit row, but nobody to tell. `version` holds
    ///   the text as it was.
    ///
    /// Never carries content.
    OutsideOverride {
        key: DocKey,
        change: crate::store::Seq,
        rule: &'static str,
        region: String,
        by: Option<String>,
        version: Option<crate::store::VersionId>,
    },
    /// The file is gone (deleted, replaced by a folder...). Write-back stops; the doc is
    /// kept. `unflushed`: it had changes the file never got. Tell participants.
    FileMissing { key: DocKey, unflushed: bool },
    /// The file can't be a live doc any more (`code` as in
    /// [`crate::session::Declined`]). Write-back stops and edits are refused. Tell
    /// participants.
    FileDeclined { key: DocKey, code: &'static str },
    /// An outside save changed only the file's codec settings (a structured doc: a re-save
    /// with a BOM, CRLF or another delimiter; the content the same). It is kept as version
    /// `version` (reason `External`, by [`crate::session::EXTERNAL_PID`]) holding the new
    /// settings; `description` is the pack's ([`crate::session::Pack::describe_codec_change`]).
    /// Never carries content.
    OutsideSettings {
        key: DocKey,
        version: crate::store::VersionId,
        description: String,
    },
    /// The file is back (after missing or declined).
    FileRestored { key: DocKey },
    /// The file came back holding one of the kit's own recent writes, made since the last
    /// outside save (an editor saved a stale buffer, or a late echo): it was not taken as an
    /// edit, and the next write-back puts the doc back (v0.9.5; before, suppressed silently).
    EchoSuppressed { key: DocKey },
    /// Reading or writing the file failed (write-back retries).
    DiskError { key: DocKey, error: String },
    /// The person `pid` settled the approval of on-behalf change `seq`. For a tier-0 blob
    /// doc, `seq` is the version.
    Approval {
        key: DocKey,
        seq: crate::store::Seq,
        pid: String,
        state: crate::store::ApprovalState,
    },
    /// Tier 0: `pid` took (or renewed) the doc's lease until `expires_ms`. `auto`: taken for
    /// the length of one write.
    LeaseAcquired {
        key: DocKey,
        pid: String,
        expires_ms: u64,
        auto: bool,
    },
    /// Tier 0: `pid`'s lease ended.
    LeaseEnded {
        key: DocKey,
        pid: String,
        how: LeaseEnd,
    },
    /// Tier 0: the owner `by` broke `holder`'s lease (which ran until `expires_ms`).
    LeaseBroken {
        key: DocKey,
        by: String,
        holder: String,
        expires_ms: u64,
    },
    /// Tier 0: the file was saved by another program while the lease was held or while the
    /// doc had a version the file didn't have yet. Nothing is lost: the file's content is
    /// version `current` (by [`crate::session::EXTERNAL_PID`]), and the content that was
    /// current before is version `kept`, also written to the conflict copy `copy` (its path
    /// relative to the file's folder: a plain file name when beside it, or a path into
    /// [`Host::conflict_dir`]'s folder; `None` if writing it failed). `lease_holder` is who
    /// held the lease, if anyone. Tell both parties.
    ///
    /// Also a live keyed doc that isn't a table: an outside save over a file the kit wrote
    /// since the last outside save. `current` is the version holding the save, `kept` the one
    /// holding the kit's version (the live doc before the save, also in the copy), and
    /// `lease_holder` is `None`. Emitted once per such save.
    BlobConflict {
        key: DocKey,
        current: crate::store::VersionId,
        kept: crate::store::VersionId,
        copy: Option<String>,
        lease_holder: Option<String>,
    },
    /// Tier 0.5: a conflicting save was merged by the pack ([`crate::session::BlobPack`]);
    /// the merge is version `version`.
    BlobMerged {
        key: DocKey,
        version: crate::store::VersionId,
    },
    /// Tier 0: a version was recorded with a pack that indexes it and no row exists for its
    /// bytes yet: queue a job ([`crate::session::BlobSession::index_job`]; quick, the session
    /// is locked).
    IndexWanted {
        key: DocKey,
        version: crate::store::VersionId,
    },
    /// Tier 0: an index job recorded version `version`'s structure, `nodes` nodes.
    IndexReady {
        key: DocKey,
        version: crate::store::VersionId,
        nodes: u32,
    },
    /// Tier 0: an index job recorded that version `version` has no index (a cap, unreadable);
    /// [`crate::session::BlobSession::index_status`] says why.
    IndexNotIndexed {
        key: DocKey,
        version: crate::store::VersionId,
    },
    /// A comment-thread op (`docs/SESSIONS.md`, "Annotations"): `pid` did `op` on `thread`
    /// (comment `comment`), history row `seq`. `mentions` are the pids a new comment names:
    /// the host notifies them, reading the body itself through
    /// [`crate::session::BlobSession::thread`]. `anchor_key`: the node the thread is pinned to.
    /// Never carries a body.
    Annotation {
        key: DocKey,
        seq: u64,
        thread: crate::annot::ThreadId,
        comment: Option<u32>,
        op: crate::annot::AnnotOp,
        pid: String,
        on_behalf_of: Option<String>,
        mentions: Vec<String>,
        anchor_key: Option<crate::index::NodeKey>,
    },
    /// Recording version `version`'s index changed a thread's anchor state (`was`: `None` the
    /// first time one was recorded). The anchor still points where it did.
    AnchorState {
        key: DocKey,
        thread: crate::annot::ThreadId,
        version: crate::store::VersionId,
        was: Option<crate::anchor::AnchorState>,
        now: crate::anchor::AnchorState,
    },
    /// The doc at `key` holds `count` writers, 80% or more of `max`: [`crate::session::Config::writers_max`],
    /// or [`crate::session::WRITERS_NOTICE_MAX`] when there is no cap. Said once per load, when
    /// a connection that could write joins or gains edit rights. Every writer stays in the doc
    /// for good; at the cap, connections that would need a new writer join read-only.
    WritersNearCap { key: DocKey, count: u64, max: u64 },
    /// Each visit of `pid` to the doc at `key` leaves one more writer in it, for good: they own
    /// `writers` now, and this connection typed on a new one. `why` says the cause and what the
    /// host does about it. Said once per load, from [`crate::session::WRITERS_PER_PERSON_NOTICE`]
    /// writers on; never for a connection with a device key, nor for one that only reads. It is the
    /// host's to mend: a doc whose writers grow with visits ends at
    /// [`crate::session::Config::writers_max`], closed to everybody new.
    #[non_exhaustive]
    WriterPerVisit {
        key: DocKey,
        pid: String,
        writers: u64,
        why: &'static str,
    },
    /// [`crate::session::SessionManager::recheck_rights`]: re-checking this loaded doc
    /// failed (it was skipped; the others were re-checked). `error` is the session error's
    /// message.
    RecheckFailed { key: DocKey, error: String },
    /// A native doc's cut took longer than [`crate::session::CutQueueSettings::slow_ms`]:
    /// `ms`, with `tail` changes since its last cut (also in
    /// [`crate::session::TickReport::native_cuts`]).
    NativeCutSlow { key: DocKey, ms: u64, tail: u64 },
    /// [`crate::session::SessionManager::delete_doc`] / `delete_space`: the doc was deleted
    /// while loaded. Its session closed: `connections` (each with its pid) were in it and are
    /// gone, with their subscriptions and any lease; later calls on the session fail with
    /// [`crate::session::SessionError::Deleted`]. Tell those participants.
    DocDeleted {
        key: DocKey,
        connections: Vec<(ConnId, String)>,
    },
    /// The host closed the session of the doc at `key` ([`crate::session::SessionManager::close`],
    /// `reason` its code): `connections` (each with its pid) were in it and are gone, with their
    /// subscriptions (each told by [`crate::session::RosterEvent::Closed`]) and any lease;
    /// later calls on it fail with [`crate::session::SessionError::Closed`]. A pending write-back
    /// was written first.
    SessionClosed {
        key: DocKey,
        connections: Vec<(ConnId, String)>,
        reason: &'static str,
    },
    /// The tier-0 blob doc at `key` became a text doc, keeping its key and its history
    /// (v0.9.2, [`crate::session::SessionManager::promote_blob_file`]). Its blob session
    /// closed: `connections` (each with its pid) were in it and are gone; later calls on it
    /// fail with [`crate::session::SessionError::Unloaded`]. Tell those tabs to open the
    /// text doc. `text_versions` blob versions became text versions (through `changes` log
    /// changes); `tier0_kept` stay as the doc's tier-0 history (non-text or purged).
    Promoted {
        key: DocKey,
        connections: Vec<(ConnId, String)>,
        text_versions: u64,
        changes: u64,
        tier0_kept: u64,
    },
    /// The live text doc at `key` became a tier-0 blob doc, keeping its key, its doc id and
    /// its history ([`crate::session::SessionManager::demote_text_file`]). Its text session
    /// closed: `connections` (each with its pid) were in it and are gone (each roster
    /// subscription got [`crate::session::RosterEvent::Closed`] with reason `demoted`, each claim
    /// ended as `left`); later calls on it fail with [`crate::session::SessionError::Closed`]
    /// (`demoted`). Tell those tabs to open the file at tier 0. `versions` text versions became
    /// blob versions and `changes` changes are kept as the live log; `kept_both` when the file
    /// was saved from outside since the last sync (its save is current, the live state a
    /// version and a conflict copy).
    Demoted {
        key: DocKey,
        connections: Vec<(ConnId, String)>,
        versions: u64,
        changes: u64,
        kept_both: bool,
    },
    /// A doc's engine was switched, by `by` (the acting pid; the host checked the owner)
    /// ([`crate::session::SessionManager::switch_to_standard`], `switch_to_native`): the old
    /// engine's copy is kept until the switch is confirmed or reverted. Its session closed:
    /// `connections` were in it and are gone (each roster subscription got
    /// [`crate::session::RosterEvent::Closed`] with reason `engine_switched`, each claim ended
    /// as `left`); tell those tabs to open the doc again.
    EngineSwitched {
        key: DocKey,
        from: crate::session::DocEngine,
        to: crate::session::DocEngine,
        by: String,
        connections: Vec<(ConnId, String)>,
    },
    /// A doc's pending engine switch was confirmed by `by`: its old copy (`dropped_bytes`) is
    /// gone ([`crate::session::SessionManager::confirm_switch`]).
    EngineSwitchConfirmed {
        key: DocKey,
        by: String,
        dropped_bytes: u64,
    },
    /// A doc's pending engine switch was reverted by `by` (the kit's own
    /// [`crate::session::SWITCH_RESTORE_PID`] when an open restored a switch that wasn't
    /// verified): the doc is back on its old engine, `carried_changes` changes made since the
    /// switch carried onto it ([`crate::session::SessionManager::revert_switch`]).
    EngineSwitchReverted {
        key: DocKey,
        by: String,
        carried_changes: u64,
    },
    /// The edit path's runtime check (v0.9.3, [`crate::session::Config::edit_check_every`])
    /// found that change `change`'s update, made on the doc as `client`, differed from the
    /// same edit made through a throwaway replica. The replica's update was applied (never
    /// the other), and the doc uses that path until it is reloaded. Metadata only. A bug in
    /// the engine: report it.
    EditPathMismatch {
        key: DocKey,
        client: ClientId,
        change: Seq,
    },
    /// The write-back's sampled check (v0.9.7, [`crate::session::Config::writeback_check_every`])
    /// found the disk replica, kept in step by the changes since the last write-back,
    /// different from the live doc's state at `version`. It was reloaded from the doc (as
    /// before v0.9.7); the file was right either way (it is rendered from the live text).
    /// Metadata only. A bug in the kit: report it.
    DiskReplicaMismatch { key: DocKey, version: Seq },
    /// The first sync after a reopen (a write-back, or an outside save the doc then holds)
    /// found the disk replica, which the store's sync point said was the doc's state, holding
    /// other text (v0.10.0.3): the next outside save would have been merged onto a stale base.
    /// It was reloaded from the doc before the doc was declared in sync; the file was right
    /// either way (it is rendered from the live text). `doc_len` and `replica_len` are the
    /// bytes of the two texts (every text root), never their content. A bug in the kit:
    /// report it.
    DiskReplicaRepaired {
        key: DocKey,
        doc_len: u64,
        replica_len: u64,
    },
    /// The engine's position index check (v0.9.7, [`crate::session::Config::position_check_every`])
    /// found that a lookup of `index` in text `root` (`None`: a nested text) from the marker
    /// at `marker` disagreed with a walk from the text's start, during change `change`. The
    /// walk's position was used (never the other) and the text's markers dropped. Indices
    /// only. A bug in the engine: report it.
    PositionIndexMismatch {
        key: DocKey,
        root: Option<String>,
        index: u32,
        marker: u32,
        change: Seq,
    },
    /// The runtime check found the engine's cached text of `root` different from a fresh
    /// read, at change `change` (checked before and after it). The fresh text was used, and
    /// the doc reads its texts afresh until it is reloaded. Metadata only.
    TextCacheMismatch {
        key: DocKey,
        root: String,
        change: Seq,
    },
    /// Blame's provenance map (each live character's element and root, kept up to date as
    /// changes apply) differed from a rebuild from the engine and the store, at version
    /// `version` (v0.9.5): found by the sampled check ([`super::Config::blame_check_every`]),
    /// by blame finding a map whose length isn't the text's, or by an outside edit finding
    /// the map's element IDs other than the engine's. The rebuild was used (never the map)
    /// and replaced it. `what` says where, with no doc content (a root name, a byte offset).
    /// A bug in the kit: report it.
    ProvenanceMismatch {
        key: DocKey,
        version: Seq,
        what: String,
    },
    /// Blame's sampled check ([`super::Config::blame_check_every`]) couldn't make its copy of
    /// the doc at version `version` (v0.25): a native doc's copy is its records loaded again by
    /// the engine under the doc's keys, and the engine refused it (`code`: the refusal's id, as
    /// [`crate::errors::ErrorReport::id`] gives it). Not a mismatch: nothing was compared, the
    /// kept map stands, and the blame call returned the refusal instead of an unchecked blame.
    /// Metadata only. Keys that don't open the doc's own records are a host or store fault:
    /// report it.
    BlameCheckRefused {
        key: DocKey,
        version: Seq,
        code: &'static str,
    },
    /// The outside-edit check ([`crate::session::Config::edit_check_every`]): the change an
    /// outside save made to `root` at change `change`, taken from the merge's own hunks, was
    /// not the change at element identity computed in full from the engine. The merge's
    /// hunks are kept for the change's record; blame's provenance map is dropped (rebuilt from
    /// the engine when next needed). Metadata only. A bug in the kit or the engine:
    /// report it.
    IdentityMismatch {
        key: DocKey,
        root: String,
        change: Seq,
    },
    /// `pid` took claim `claim` on `lines` until `expires_ms` (amendment 13). `for_edit`:
    /// implicitly, by a read verb's `--for-edit`. Metadata only (the claim's note is not
    /// here: read it with [`crate::session::Session::claims`]).
    ClaimTaken {
        key: DocKey,
        claim: ClaimId,
        pid: String,
        conn: ConnId,
        lines: LineRange,
        expires_ms: u64,
        hold: bool,
        for_edit: bool,
    },
    /// `pid`'s claim `claim` ended (`how`). `waiters` were waiting for it, first in line
    /// first; `next_waiter` is the first of them. A host that holds agents' edits until a
    /// claim ends ([`crate::session::ClaimPolicy::Respect`] plus its own wait) wakes them
    /// from this event, in order: it never needs to poll. Called with the session locked,
    /// like every event: don't call back into the kit from it.
    ///
    /// `lines` (amendment 14) is the claim's range as it ends: its current lines, after the
    /// edits made while it was live moved its anchors (as `ClaimTaken`'s, 1-based,
    /// inclusive). `version` is the doc's version as it ends: the same number reads report
    /// (`ReadResult::version`, `ToolOutput::version`) and `--if-version` compares, so "lines
    /// X–Y are free; the doc is at `version`; re-read" and the agent's next guarded edit
    /// agree.
    ClaimEnded {
        key: DocKey,
        claim: ClaimId,
        pid: String,
        how: ClaimEnd,
        lines: LineRange,
        version: crate::store::Seq,
        next_waiter: Option<(ConnId, String)>,
        waiters: Vec<(ConnId, String)>,
        /// A claim on elements (or a blob doc's nodes): its elements by address, as they were
        /// when it was taken, in key order (`RosterEvent::ClaimEnded`'s). Empty for a claim on
        /// lines or cells.
        addresses: Vec<String>,
    },
    /// Claim `claim`'s range is reserved for the waiter `pid` (`conn`) until `until_ms`
    /// ([`crate::session::Config::claim_handoff_ms`]): granted to the first waiter when the
    /// claim ends, and passed to the next when a reservation is used by an edit, lapses, is
    /// cancelled or its holder leaves. Wake `conn`'s held edit on this. `waiters`: the rest
    /// of the queue, in order.
    Reserved {
        key: DocKey,
        claim: ClaimId,
        pid: String,
        conn: ConnId,
        lines: LineRange,
        until_ms: u64,
        waiters: Vec<(ConnId, String)>,
    },
    /// The reservation of claim `claim`'s range for `pid` ended (`how`). Unless `how` is
    /// `Claimed` or `Reset`, a `Reserved` for `next_waiter` follows when there is one.
    /// `lines` and `version` (amendment 14): the reserved range's current lines and the
    /// doc's version as it ends, as in `ClaimEnded`.
    ReservationEnded {
        key: DocKey,
        claim: ClaimId,
        pid: String,
        how: ReservationEnd,
        lines: LineRange,
        version: crate::store::Seq,
        next_waiter: Option<(ConnId, String)>,
    },
    /// The owner `by` purged `scope` from the doc: what changed, as counts. No
    /// content and no content hash, ever.
    Purged {
        key: DocKey,
        by: String,
        scope: PurgedScope,
        counts: crate::store::PurgeCounts,
    },
    /// The owner removed a grid's deleted rows and columns from the live sheet (`rows
    /// drop-deleted`) as change `seq`: they can't be restored from the sheet, and
    /// versions and change records still hold them (not erasure). Counts only, no content.
    DroppedDeleted {
        key: DocKey,
        by: String,
        seq: crate::store::Seq,
        rows: usize,
        cols: usize,
        cells: usize,
    },
    /// Overwrite notes were planned for `change`, for `authors` people, and the commit changed
    /// nothing, so the doc stayed at `version`. An override is a real write, so this state isn't
    /// expected. The kit goes on as it does without this report: the notes wait in memory until
    /// the doc unloads, and nothing about them is stored. Metadata only. A bug in the kit: report
    /// it.
    NotesWithoutChange {
        key: DocKey,
        change: crate::store::Seq,
        version: crate::store::Seq,
        authors: usize,
    },
}

//! The activity row (DA19, §7.2), its vocabulary (DA31), and the one
//! entry point every input goes through ([`Row::apply`] / [`Row::tick`]).

use std::collections::{BTreeMap, VecDeque};

use serde_json::{json, Value};

use super::{claude, ends, fold, lock, Evidence};

/// DA29 / Q3: a non-idle row with no evidence for this long shows
/// `unverifiable` (PTY alive). Never `idle`, never done.
pub const STALE_AFTER_MS: i64 = 30 * 60 * 1000;

/// §5.4: an owed task notification holds the row this long after
/// `max(owedAt, leadIdleSince)` (Claude's own `idle_prompt` threshold).
pub const OWED_LEASE_MS: i64 = 60_000;

/// DA25 / DA26: a cancel latch blocks late tool events this long.
pub const CANCEL_LATCH_MS: i64 = 15_000;

/// DA26: Ctrl-C (no transcript) and Esc-on-waiting settle window.
pub const KEY_SETTLE_MS: i64 = 500;

/// A16: a keystroke cancel must be confirmed within this window.
pub const KEY_CONFIRM_WINDOW_MS: i64 = 3_000;

/// DA27: Claude's transcript `end_turn` ends the lead only after this long
/// with no hook (the Stop hook normally lands first).
pub const TRANSCRIPT_END_GRACE_MS: i64 = 5_000;

/// DA24: the roster never grows past this.
pub const ROSTER_CAP: usize = 64;

/// A subagent that sent `SubagentStop` (or a child `StopFailure`) stays
/// stopped this long: a child event for it that lands later is a late
/// async hook (`PreToolUse` / `PostToolUse` / `SubagentStart` run
/// `async: true`), not a new run, and never puts it back on the roster.
/// A subagent continued within the window shows again on its first event
/// after it.
pub const CHILD_TOMBSTONE_MS: i64 = 30_000;

/// Stopped subagent ids remembered (see [`CHILD_TOMBSTONE_MS`]).
pub(crate) const TOMBSTONE_CAP: usize = 64;

/// Children the Thread strip lists by name, at most.
pub const THREAD_CHILDREN_CAP: usize = 8;

/// The live children by kind (`childCounts` on a Thread frame): the
/// subagents and background work [`Row::thread_counts`] counts, split by
/// kind, plus other running inventory tasks (`task`), which never hold a
/// Thread turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ThreadChildCounts {
    /// Running or waiting (not owed): the frame's `subagents`.
    pub subagent: usize,
    pub shell: usize,
    pub monitor: usize,
    pub task: usize,
}

/// Lead tools remembered in flight (for `waitingFor` binding).
pub(crate) const IN_FLIGHT_CAP: usize = 32;

/// Lead `tool_use_id`s remembered so one call reported by both the hook
/// and the transcript counts once. Kept across turns, so a late record
/// from the last turn is never counted into this one.
pub(crate) const SEEN_TOOL_IDS_CAP: usize = 256;

/// The lead agent's own state (DA19). Only lead envelopes write it (DA20).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LeadState {
    Idle,
    Working,
    Waiting,
}

impl LeadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Waiting => "waiting",
        }
    }
}

/// How the lead's last turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Outcome {
    None,
    Success,
    Failure,
    Cancelled,
    Boundary,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Cancelled => "cancelled",
            Self::Boundary => "boundary",
        }
    }
}

/// A roster entry's kind (DA24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChildKind {
    Subagent,
    Shell,
    Monitor,
    Cron,
    /// An inventory entry with an unknown type or status: fails active.
    Unknown,
}

/// A roster entry's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChildState {
    Running,
    Waiting,
    /// Finished, but its `<task-notification>` hasn't reached the lead.
    Owed,
}

/// Where a roster entry came from: decides which ends apply to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChildOrigin {
    /// `SubagentStart` / an envelope carrying its `agent_id`.
    Hook,
    /// A `background_tasks` inventory entry.
    Inventory,
    /// A background launch read from a lead `PostToolUse`.
    Launch,
    /// Non-empty `session_crons`.
    Cron,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Child {
    pub kind: ChildKind,
    pub state: ChildState,
    pub origin: ChildOrigin,
    pub since: i64,
    pub owed_at: Option<i64>,
    /// Outlived a lead turn or launched in the background: its end is
    /// owed a notification rather than final.
    pub background: bool,
    /// Which process reported it: `None` = the owner (or the transcript),
    /// a pid = a verified descendant ([`super::ends::sender_key`]). A
    /// complete `Stop` inventory only reconciles its own process's
    /// children: a pane may merge a background job's hooks (DA14-4a).
    pub sender: Option<i32>,
    /// A short name for the Thread strip (0.46.5): a subagent's type, a
    /// background shell's redacted TW8 line, a task type. Never free
    /// text from the agent.
    pub label: Option<String>,
}

/// One child as the Thread strip names it ([`Row::thread_children`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadChild {
    /// Closed vocabulary: `subagent` | `shell` | `monitor` | `task` (any
    /// other inventory type: Claude 2.1.311's `workflow`, `dream`,
    /// `auto-mode scan`, `MCP task`, …).
    pub kind: &'static str,
    /// Closed vocabulary: `running` | `waiting` | `owed` (a subagent that
    /// finished and whose notification the lead hasn't taken yet).
    pub state: &'static str,
    pub label: Option<String>,
    pub since: i64,
}

/// What the row folds to (DA21 + DA29).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Display {
    Working,
    Monitoring,
    Waiting,
    Idle,
    Unverifiable,
}

impl Display {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Monitoring => "monitoring",
            Self::Waiting => "waiting",
            Self::Idle => "idle",
            Self::Unverifiable => "unverifiable",
        }
    }

    pub fn is_live(self) -> bool {
        matches!(self, Self::Working | Self::Monitoring | Self::Waiting)
    }
}

/// Where the last evidence came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EvidenceSource {
    Hook,
    Transcript,
    Title,
    /// The interrupt-marker grid scan (A13).
    Screen,
    Process,
}

impl EvidenceSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Transcript => "transcript",
            Self::Title => "title",
            Self::Screen => "screen",
            Self::Process => "process",
        }
    }
}

/// The title observer's three words (DA28).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleSignal {
    Working,
    Idle,
    Permission,
}

macro_rules! reasons {
    ($($variant:ident => $s:literal,)*) => {
        /// DA31: the fixed reason vocabulary. A new value needs a PRD
        /// amendment; `fixtures/reasons.json` is the renderer's copy list.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum Reason { $($variant,)* }

        impl Reason {
            pub const ALL: &'static [Reason] = &[$(Reason::$variant,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(Reason::$variant => $s,)* }
            }
        }
    };
}

reasons! {
    TurnRunning => "turn_running",
    ToolRunning => "tool_running",
    Thinking => "thinking",
    WaitingPermission => "waiting_permission",
    WaitingQuestion => "waiting_question",
    SubagentsRunning => "subagents_running",
    BackgroundShell => "background_shell",
    MonitorRunning => "monitor_running",
    CronsScheduled => "crons_scheduled",
    OwedNotification => "owed_notification",
    TurnDone => "turn_done",
    TurnFailed => "turn_failed",
    Interrupted => "interrupted",
    PromptDismissed => "prompt_dismissed",
    PermissionDone => "permission_done",
    Compacted => "compacted",
    SessionBoundary => "session_boundary",
    IdlePrompt => "idle_prompt",
    TranscriptTurnEnd => "transcript_turn_end",
    AgentExited => "agent_exited",
    PtyExited => "pty_exited",
    OwedExpired => "owed_expired",
    CronsCleared => "crons_cleared",
    ChildDone => "child_done",
    StaleNoEvidence => "stale_no_evidence",
    Unconfirmed => "unconfirmed",
    Stale => "stale",
    UnboundTurnEnd => "unbound_turn_end",
}

/// What the lead is waiting on (DA23).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Waiting {
    pub question: bool,
    /// The waited call's `tool_use_id`. `None` until a late async
    /// `PreToolUse` with the same tool name binds it (A17).
    pub waiting_for: Option<String>,
    pub tool_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Lead {
    pub state: LeadState,
    pub outcome: Outcome,
    pub since: i64,
    pub prompt_id: Option<String>,
    pub waiting: Option<Waiting>,
    /// Why the lead last went idle (drives the lock release, DA32).
    pub end_reason: Option<Reason>,
}

/// DA25: late lead envelopes for a finished prompt are evidence only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Latch {
    pub prompt_id: Option<String>,
    /// A cancel latch lets later events through after this (15 s).
    pub until: Option<i64>,
}

/// A keystroke inference window (DA26, A16).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct PendingCancel {
    pub dismiss: bool,
    pub evidence_seq: u64,
    pub settle_at: Option<i64>,
    pub expires_at: i64,
}

/// A turn end, for toasts (S5) and the Thread tracker (S6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnEnded {
    pub outcome: Outcome,
    pub reason: Reason,
    pub at: i64,
}

/// Facts the daemon knows about a session when it registers.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct RowFacts {
    pub session_id: String,
    pub agent_name: String,
    pub project_id: Option<String>,
    pub workspace_path: Option<String>,
    /// `claude` | `codex` | `grok` | … | `shell` (from the spawn command).
    pub harness: String,
}

/// What one input did, for the store's side effects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Change {
    /// Something a client draws changed (display, reason, lead, children
    /// counts, staleness). `rev` was bumped.
    pub changed: bool,
    pub turn_ended: Option<TurnEnded>,
    /// DA32: write this to `workspace_sessions.status` (lock release or
    /// re-claim on evidence). Never on an unconfirmed row.
    pub status_write: Option<&'static str>,
    /// RL5: the legacy lifecycle bucket to emit (`start` | `stop` |
    /// `permission`), derived from the display.
    pub compat: Option<&'static str>,
    /// The lead went to `working` on confirmed evidence (Q14: touch
    /// Active, debounced by the store).
    pub lead_started_working: bool,
}

/// Roster counts (§7.2 `children`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChildCounts {
    pub subagents: usize,
    pub shells: usize,
    pub monitors: usize,
    pub crons: usize,
    pub unknown: usize,
    pub owed: usize,
    pub waiting: usize,
}

/// This turn's lead tool calls (the `counts` on the row and the app
/// frame). Numbers only: no tool names, arguments or text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnCounts {
    /// Lead tool calls started this turn, each `tool_use_id` once.
    /// Subagents' own calls are not here; a subagent counts as one live
    /// `ChildCounts::subagents`.
    pub tools: u32,
    /// The subset that ran a shell command ([`super::tools::is_command_tool`]).
    pub commands: u32,
}

/// One live v2 session's activity (DA19).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Row {
    pub facts: RowFacts,
    pub lead: Lead,
    pub children: BTreeMap<String, Child>,
    /// Lead tools seen `PreToolUse` without a Post yet:
    /// (tool_use_id, tool_name, sender): sender `None` = the owner, a pid
    /// = a verified descendant ([`super::ends::sender_key`]). It tells a
    /// nested run (events inside another process's open tool call) from
    /// the pane's working process (DA14-4a).
    pub(crate) in_flight: Vec<(String, String, Option<i32>)>,
    pub(crate) latch: Option<Latch>,
    pub(crate) pending_cancel: Option<PendingCancel>,
    pub turn_started_at: Option<i64>,
    /// How many turns started in this registration: bumped by
    /// [`Row::start_turn`], the one turn-start point, so `(session,
    /// registered_at, turn_seq)` names one agent turn. 0: no turn seen yet.
    /// The docs' turn id (rendering-data contract Item 2) is derived from
    /// it in the daemon; core stays deterministic (no clock, no random).
    #[serde(default)]
    pub turn_seq: u64,
    /// This turn's lead tool calls; reset by [`Row::start_turn`].
    pub(crate) turn: TurnCounts,
    /// Recently counted `tool_use_id`s (dedupe, [`SEEN_TOOL_IDS_CAP`]).
    pub(crate) seen_tool_ids: VecDeque<String>,
    pub lead_idle_since: Option<i64>,
    pub evidence_at: Option<i64>,
    pub evidence_source: Option<EvidenceSource>,
    /// Bumped on every piece of evidence (the Ctrl-C settle baseline).
    pub(crate) evidence_seq: u64,
    pub(crate) had_hook: bool,
    pub(crate) had_transcript: bool,
    /// S3 sets this once a transcript path resolves (A16 fallback rule).
    pub(crate) transcript_resolvable: bool,
    /// The last hook evidence (DA27: a transcript `end_turn` older than
    /// this is stale).
    pub(crate) last_hook_at: Option<i64>,
    /// A Claude transcript `end_turn` waiting out its 5 s grace:
    /// (due, armed at). A hook after `armed at` cancels it.
    pub(crate) pending_transcript_end: Option<(i64, i64)>,
    /// DA30: false until the first evidence after registration.
    pub confirmed: bool,
    /// The lead was confirmed working in this registration (DA32).
    pub confirmed_working: bool,
    /// The most recent end (lead or child), the idle display's reason.
    pub end_reason: Option<Reason>,
    pub display: Display,
    pub reason: Reason,
    pub stale_since: Option<i64>,
    pub rev: u64,
    pub registered_at: i64,
    /// Not carried across a restart (P37): re-derived on the next write.
    #[serde(skip)]
    pub(crate) last_status_write: Option<&'static str>,
    #[serde(skip)]
    pub(crate) last_compat: Option<&'static str>,
    pub(crate) pending_turn_end: Option<TurnEnded>,
    /// Subagents that stopped, with when ([`CHILD_TOMBSTONE_MS`]).
    pub(crate) stopped_children: VecDeque<(String, i64)>,
}

/// A comparable picture of what a client draws.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Visible {
    display: Display,
    reason: Reason,
    lead: (LeadState, Outcome),
    counts: ChildCounts,
    turn: TurnCounts,
    stale_since: Option<i64>,
    confirmed: bool,
}

impl Row {
    /// Since when the lead, or a child of it (a subagent's permission
    /// prompt shows in the same terminal), waits on a person; `None` when
    /// nothing does. A child's is when the child began: it can have been
    /// asked any time since.
    pub fn waiting_since(&self) -> Option<i64> {
        let lead = (self.lead.state == LeadState::Waiting).then_some(self.lead.since);
        let child = self.children.values().filter(|c| c.state == ChildState::Waiting).map(|c| c.since).max();
        lead.max(child)
    }

    /// A freshly registered session: idle, unconfirmed (DA30).
    pub fn new(facts: RowFacts, now: i64) -> Self {
        Self {
            facts,
            lead: Lead {
                state: LeadState::Idle,
                outcome: Outcome::None,
                since: now,
                prompt_id: None,
                waiting: None,
                end_reason: None,
            },
            children: BTreeMap::new(),
            in_flight: Vec::new(),
            latch: None,
            pending_cancel: None,
            turn_started_at: None,
            turn_seq: 0,
            turn: TurnCounts::default(),
            seen_tool_ids: VecDeque::new(),
            lead_idle_since: Some(now),
            evidence_at: None,
            evidence_source: None,
            evidence_seq: 0,
            had_hook: false,
            had_transcript: false,
            transcript_resolvable: false,
            last_hook_at: None,
            pending_transcript_end: None,
            confirmed: false,
            confirmed_working: false,
            end_reason: None,
            display: Display::Idle,
            reason: Reason::Unconfirmed,
            stale_since: None,
            rev: 0,
            registered_at: now,
            last_status_write: None,
            last_compat: None,
            pending_turn_end: None,
            stopped_children: VecDeque::new(),
        }
    }

    /// Apply one input at `now` and re-fold.
    pub fn apply(&mut self, ev: Evidence<'_>, now: i64) -> Change {
        let before = self.visible();
        let lead_before = self.lead.state;
        // Timers due before this input fire first, in order.
        ends::run_timers(self, now);
        match ev {
            Evidence::Hook(env) => claude::apply_hook(self, env, now),
            Evidence::LegacyHook(bucket) => claude::apply_bucket(self, bucket, EvidenceSource::Hook, now),
            Evidence::Title(signal) => ends::apply_title(self, signal, now),
            Evidence::Key(key) => ends::on_key(self, key, now),
            Evidence::TranscriptInterrupt => ends::transcript_interrupt(self, now),
            Evidence::TranscriptTurnEnd => ends::transcript_turn_end(self, now),
            Evidence::Transcript(signal) => ends::apply_transcript(self, signal, now),
            Evidence::Screen(present) => ends::apply_screen(self, present, now),
            Evidence::OwnerReleased => ends::process_exit(self, Reason::AgentExited, now),
            Evidence::PtyExited => ends::process_exit(self, Reason::PtyExited, now),
        }
        self.finish(before, lead_before, now)
    }

    /// Fire due timers (owed lease, key settle, decay) at `now`.
    pub fn tick(&mut self, now: i64) -> Change {
        let before = self.visible();
        let lead_before = self.lead.state;
        ends::run_timers(self, now);
        self.finish(before, lead_before, now)
    }

    /// The earliest time [`Row::tick`] has something to do.
    pub fn next_deadline(&self) -> Option<i64> {
        let mut best: Option<i64> = None;
        let mut take = |t: i64| best = Some(best.map_or(t, |b| b.min(t)));
        if let Some(t) = ends::next_timer(self) {
            take(t);
        }
        if self.display != Display::Unverifiable && fold::raw_display(self).is_live() {
            take(self.evidence_at.unwrap_or(self.registered_at) + STALE_AFTER_MS);
        }
        best
    }

    /// S3: a transcript path resolved for this session, so a Ctrl-C waits
    /// for the transcript's interrupt record instead of the 500 ms settle.
    pub fn set_transcript_resolvable(&mut self, yes: bool) {
        self.transcript_resolvable = yes;
    }

    /// A hook has reached this row since registration (hooks work).
    pub fn had_hook(&self) -> bool {
        self.had_hook
    }

    /// Transcript evidence has reached this row since registration.
    pub fn had_transcript(&self) -> bool {
        self.had_transcript
    }

    /// S3: the transcript follower should read this session fast (200 ms):
    /// the lead is mid-turn, a keystroke cancel waits for its record, or a
    /// transcript `end_turn` waits out its grace.
    pub fn transcript_hot(&self) -> bool {
        self.lead.state != LeadState::Idle
            || self.pending_cancel.is_some()
            || self.pending_transcript_end.is_some()
    }

    /// The last legacy lifecycle word this row emitted (RL5), so a removal
    /// can close out an older client that last heard `start`.
    pub fn compat_heard(&self) -> Option<&'static str> {
        self.last_compat
    }

    pub fn counts(&self) -> ChildCounts {
        let mut c = ChildCounts::default();
        for child in self.children.values() {
            match child.state {
                ChildState::Owed => {
                    c.owed += 1;
                    continue;
                }
                ChildState::Waiting => c.waiting += 1,
                ChildState::Running => {}
            }
            match child.kind {
                ChildKind::Subagent => c.subagents += 1,
                ChildKind::Shell => c.shells += 1,
                ChildKind::Monitor => c.monitors += 1,
                ChildKind::Cron => c.crons += 1,
                ChildKind::Unknown => c.unknown += 1,
            }
        }
        c
    }

    /// TW7, the Thread strip's counts: (subagents still holding the turn,
    /// i.e. running, waiting or owed subagent children; background shells
    /// and monitors still running or waiting). Counts only, no labels.
    pub fn thread_counts(&self) -> (usize, usize) {
        let mut subagents = 0;
        let mut background = 0;
        for child in self.children.values() {
            match child.kind {
                ChildKind::Subagent => subagents += 1,
                ChildKind::Shell | ChildKind::Monitor if child.state != ChildState::Owed => background += 1,
                _ => {}
            }
        }
        (subagents, background)
    }

    /// TW7 by name (0.46.5): the children [`Row::thread_counts`] counts,
    /// plus other running inventory tasks (kind `task`, shown, never
    /// holding a turn), oldest first, at most [`THREAD_CHILDREN_CAP`].
    pub fn thread_children(&self) -> Vec<ThreadChild> {
        let mut out: Vec<(&String, ThreadChild)> = self
            .children
            .iter()
            .filter_map(|(id, c)| {
                let kind = match c.kind {
                    ChildKind::Subagent => "subagent",
                    ChildKind::Shell if c.state != ChildState::Owed => "shell",
                    ChildKind::Monitor if c.state != ChildState::Owed => "monitor",
                    ChildKind::Unknown if c.state != ChildState::Owed => "task",
                    _ => return None,
                };
                let state = match c.state {
                    ChildState::Running => "running",
                    ChildState::Waiting => "waiting",
                    ChildState::Owed => "owed",
                };
                Some((id, ThreadChild { kind, state, label: c.label.clone(), since: c.since }))
            })
            .collect();
        out.sort_by(|a, b| a.1.since.cmp(&b.1.since).then_with(|| a.0.cmp(b.0)));
        out.into_iter().take(THREAD_CHILDREN_CAP).map(|(_, c)| c).collect()
    }

    /// [`Row::thread_children`] by kind, uncapped (`childCounts`).
    pub fn thread_child_counts(&self) -> ThreadChildCounts {
        let mut c = ThreadChildCounts::default();
        for child in self.children.values() {
            if child.state == ChildState::Owed {
                continue;
            }
            match child.kind {
                ChildKind::Subagent => c.subagent += 1,
                ChildKind::Shell => c.shell += 1,
                ChildKind::Monitor => c.monitor += 1,
                ChildKind::Unknown => c.task += 1,
                ChildKind::Cron => {}
            }
        }
        c
    }

    /// A subagent stopped at `now`: late child events for it are ignored
    /// for [`CHILD_TOMBSTONE_MS`].
    pub(crate) fn tombstone_child(&mut self, id: &str, now: i64) {
        self.stopped_children.retain(|(t, _)| t != id);
        if self.stopped_children.len() >= TOMBSTONE_CAP {
            self.stopped_children.pop_front();
        }
        self.stopped_children.push_back((id.to_string(), now));
    }

    /// `id` stopped less than [`CHILD_TOMBSTONE_MS`] ago.
    pub(crate) fn child_stopped_recently(&self, id: &str, now: i64) -> bool {
        self.stopped_children.iter().any(|(t, at)| t == id && now < at + CHILD_TOMBSTONE_MS)
    }

    /// This turn's lead tool and command counts.
    pub fn turn_counts(&self) -> TurnCounts {
        self.turn
    }

    /// A new turn starts at `now`: `turnStartedAt` moves, `turnSeq` counts
    /// it, and the per-turn counts go back to zero. Every turn start goes
    /// through here.
    pub(crate) fn start_turn(&mut self, now: i64) {
        self.turn_started_at = Some(now);
        self.turn_seq = self.turn_seq.saturating_add(1);
        self.turn = TurnCounts::default();
    }

    /// One lead tool call started (or was first reported) this turn.
    /// `id` is its `tool_use_id` / `call_id` when the source has one: a
    /// call seen before (the hook and the transcript both report it) is
    /// not counted again. A call with no id always counts.
    pub(crate) fn note_tool(&mut self, id: Option<&str>, command: bool) {
        if let Some(id) = id.map(str::trim).filter(|s| !s.is_empty()) {
            if self.seen_tool_ids.iter().any(|s| s == id) {
                return;
            }
            if self.seen_tool_ids.len() >= SEEN_TOOL_IDS_CAP {
                self.seen_tool_ids.pop_front();
            }
            self.seen_tool_ids.push_back(id.to_string());
        }
        self.turn.tools = self.turn.tools.saturating_add(1);
        if command {
            self.turn.commands = self.turn.commands.saturating_add(1);
        }
    }

    fn visible(&self) -> Visible {
        Visible {
            display: self.display,
            reason: self.reason,
            lead: (self.lead.state, self.lead.outcome),
            counts: self.counts(),
            turn: self.turn,
            stale_since: self.stale_since,
            confirmed: self.confirmed,
        }
    }

    fn finish(&mut self, before: Visible, lead_before: LeadState, now: i64) -> Change {
        fold::refold(self, now);
        let after = self.visible();
        let changed = after != before;
        if changed {
            self.rev += 1;
        }
        let status_write = lock::status_target(self).filter(|t| self.last_status_write != Some(*t));
        if let Some(t) = status_write {
            self.last_status_write = Some(t);
        }
        let compat = lock::compat_target(self).filter(|w| {
            self.last_compat != Some(*w) && !(self.last_compat.is_none() && *w == "stop")
        });
        if let Some(w) = compat {
            self.last_compat = Some(w);
        }
        Change {
            changed,
            turn_ended: self.pending_turn_end.take(),
            status_write,
            compat,
            lead_started_working: self.confirmed
                && lead_before != LeadState::Working
                && self.lead.state == LeadState::Working,
        }
    }

    /// Evidence arrived (DA29: only receipt of evidence moves `evidenceAt`).
    pub(crate) fn note_evidence(&mut self, source: EvidenceSource, now: i64) {
        if source == EvidenceSource::Hook {
            self.last_hook_at = Some(now);
        }
        self.evidence_at = Some(now);
        self.evidence_source = Some(source);
        self.evidence_seq += 1;
        self.confirmed = true;
    }

    /// The row as §7.2 JSON. No tool lines, tool names, or task names.
    pub fn to_json(&self) -> Value {
        let c = self.counts();
        json!({
            "sessionId": self.facts.session_id,
            "agentName": self.facts.agent_name,
            "projectId": self.facts.project_id,
            "workspacePath": self.facts.workspace_path,
            "harness": self.facts.harness,
            "display": self.display.as_str(),
            "lead": {
                "state": self.lead.state.as_str(),
                "outcome": self.lead.outcome.as_str(),
                "since": self.lead.since,
                "promptId": self.lead.prompt_id,
            },
            "children": {
                "subagents": c.subagents,
                "shells": c.shells,
                "monitors": c.monitors,
                "crons": c.crons,
                "unknown": c.unknown,
                "owed": c.owed,
                "waiting": c.waiting,
            },
            // The app frame's three numbers, for owner clients too: live
            // subagents and this turn's lead tool calls / shell commands.
            "counts": {
                "subagents": c.subagents,
                "tools": self.turn.tools,
                "commands": self.turn.commands,
            },
            "turnStartedAt": self.turn_started_at,
            "turnSeq": self.turn_seq,
            "evidenceAt": self.evidence_at,
            "evidenceSource": self.evidence_source.map(EvidenceSource::as_str),
            "reason": self.reason.as_str(),
            "staleSince": self.stale_since,
            "confirmed": self.confirmed,
            "rev": self.rev,
        })
    }

    /// [`Self::to_json`] plus `oscHint`: what the session's program last
    /// reported about itself on its terminal (OSC 7501), or `null`. The
    /// hint is the daemon store's, not the row's: it is unverified, display
    /// only, and never part of the row's state or its saved form.
    pub fn to_json_with_hint(&self, osc_hint: Option<&crate::terminal::osc_status::OscHint>) -> Value {
        let mut v = self.to_json();
        if let Some(o) = v.as_object_mut() {
            o.insert("oscHint".into(), osc_hint.map_or(Value::Null, |h| h.to_json()));
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OSC 7501: `oscHint` rides the wire projection only (null when
    /// there is none); the row itself and its serde form never hold it.
    #[test]
    fn the_hint_is_projected_beside_the_row_never_into_it() {
        use crate::terminal::osc_status::{OscBlockedKind, OscHint, OscHintState};
        let row = Row::new(
            RowFacts {
                session_id: "s".into(),
                agent_name: "a".into(),
                project_id: None,
                workspace_path: None,
                harness: "mytui".into(),
            },
            0,
        );
        let plain = row.to_json();
        assert!(plain.get("oscHint").is_none(), "{plain}");
        let none = row.to_json_with_hint(None);
        assert_eq!(none["oscHint"], Value::Null);
        let h = OscHint { state: OscHintState::Waiting, kind: Some(OscBlockedKind::Permission), progress: None };
        let with = row.to_json_with_hint(Some(&h));
        assert_eq!(with["oscHint"], json!({ "state": "waiting", "kind": "permission" }));
        // Everything else is the plain projection.
        let mut stripped = with.clone();
        stripped.as_object_mut().expect("object").remove("oscHint");
        assert_eq!(stripped, plain);
        let saved = serde_json::to_string(&row).expect("serialize");
        assert!(!saved.contains("oscHint"), "{saved}");
        assert_eq!(Reason::ALL.len(), 28, "no new reason");
    }

    /// DA31: the vocabulary is pinned by `fixtures/reasons.json`, the
    /// list the renderer's copy test (S5) reads. Regenerate with
    /// `K2_WRITE_ACTIVITY_FIXTURES=1` after a PRD amendment.
    #[test]
    fn reasons_fixture_matches_the_vocabulary() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/activity/fixtures/reasons.json");
        let want: Vec<&str> = Reason::ALL.iter().map(|r| r.as_str()).collect();
        let text = serde_json::to_string_pretty(&want).expect("serialize") + "\n";
        if std::env::var_os("K2_WRITE_ACTIVITY_FIXTURES").is_some() {
            std::fs::write(&path, &text).expect("write reasons.json");
        }
        let on_disk = std::fs::read_to_string(&path).expect("reasons.json is committed");
        assert_eq!(on_disk, text, "reasons.json is out of date with Reason::ALL");
        // DA31 + A22/A24: 26 base values plus `stale` and `unbound_turn_end`.
        assert_eq!(Reason::ALL.len(), 28);
        let mut uniq = want.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), want.len(), "duplicate reason strings");
    }

    /// TW7: subagents count while running, waiting or owed; background
    /// work (shells, monitors) only while it still runs.
    #[test]
    fn thread_counts_follow_tw7() {
        let mut row = Row::new(RowFacts { session_id: "s".into(), ..Default::default() }, 1_000);
        let child = |kind, state| Child {
            kind,
            state,
            origin: ChildOrigin::Hook,
            since: 1_000,
            owed_at: None,
            background: false,
            sender: None,
            label: None,
        };
        row.children.insert("a".into(), child(ChildKind::Subagent, ChildState::Running));
        row.children.insert("b".into(), child(ChildKind::Subagent, ChildState::Owed));
        row.children.insert("c".into(), child(ChildKind::Subagent, ChildState::Waiting));
        row.children.insert("d".into(), child(ChildKind::Shell, ChildState::Running));
        row.children.insert("e".into(), child(ChildKind::Shell, ChildState::Owed));
        row.children.insert("f".into(), child(ChildKind::Monitor, ChildState::Running));
        row.children.insert("g".into(), child(ChildKind::Cron, ChildState::Running));
        assert_eq!(row.thread_counts(), (3, 2));
        row.children.insert("h".into(), child(ChildKind::Unknown, ChildState::Running));
        assert_eq!(row.thread_counts(), (3, 2), "an unknown task never holds a Thread turn");
        // The same children by name: the owed shell and the cron are not
        // listed; an owed subagent reads `owed`; an unknown task is `task`.
        let kids = row.thread_children();
        let named: Vec<(&str, &str)> = kids.iter().map(|c| (c.kind, c.state)).collect();
        assert_eq!(
            named,
            vec![
                ("subagent", "running"),
                ("subagent", "owed"),
                ("subagent", "waiting"),
                ("shell", "running"),
                ("monitor", "running"),
                ("task", "running"),
            ]
        );
        assert_eq!(
            row.thread_child_counts(),
            ThreadChildCounts { subagent: 2, shell: 1, monitor: 1, task: 1 }
        );
    }

    /// The docs' turn id rests on this: every turn start counts once, from
    /// 1, and the count rides the row JSON and a hand-off's saved row (an
    /// older saved row without it reads as no turn yet).
    #[test]
    fn every_turn_start_counts_once_and_rides_the_row() {
        let mut row = Row::new(RowFacts { session_id: "s".into(), ..Default::default() }, 1_000);
        assert_eq!(row.turn_seq, 0, "no turn seen yet");
        assert_eq!(row.to_json()["turnSeq"], 0);
        row.start_turn(2_000);
        assert_eq!((row.turn_seq, row.turn_started_at), (1, Some(2_000)));
        row.start_turn(3_000);
        assert_eq!(row.turn_seq, 2);
        assert_eq!(row.to_json()["turnSeq"], 2);
        let saved = serde_json::to_value(&row).expect("save");
        let back: Row = serde_json::from_value(saved.clone()).expect("restore");
        assert_eq!(back.turn_seq, 2, "a hand-off keeps the count");
        let mut old = saved;
        old.as_object_mut().expect("row object").remove("turn_seq");
        let back: Row = serde_json::from_value(old).expect("a row saved before turnSeq");
        assert_eq!(back.turn_seq, 0);
    }

    #[test]
    fn a_new_row_is_idle_and_unconfirmed() {
        let row = Row::new(RowFacts { session_id: "s".into(), ..Default::default() }, 1_000);
        assert_eq!(row.display, Display::Idle);
        assert_eq!(row.reason, Reason::Unconfirmed);
        assert!(!row.confirmed);
        let j = row.to_json();
        assert_eq!(j["display"], "idle");
        assert_eq!(j["reason"], "unconfirmed");
        assert_eq!(j["confirmed"], false);
        assert_eq!(j["evidenceAt"], Value::Null);
    }
}

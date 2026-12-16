//! Pluggable push-notification adapter.
//!
//! The daemon wants to *fire notifications* when an agent needs attention,
//! a heartbeat fails, or another long-running workflow crosses a user-visible
//! boundary. The daemon does *not* want to know how those notifications
//! reach the user's phone. That decision is pushed out to a `PushTarget`
//! implementation chosen by user settings.
//!
//! ### Shipped implementations (v1, 0.33.0)
//!
//! - [`NoOp`]   — default. Silently drops events. Users who haven't opted in.
//! - [`Webhook`]  — `POST` the event as JSON to a user-supplied URL.
//!   Power users route to Slack incoming-webhooks, Discord, their own ntfy
//!   server, Apple Shortcuts HTTP, etc.
//! - [`NtfySh`] — convenience wrapper for <https://ntfy.sh>. Same shape as
//!   `Webhook` but with the topic / server baked in and the payload format
//!   matched to ntfy's expected fields.
//!
//! ### Companion C4 implementation (the reserved cloud seam, filled)
//!
//! - [`K2Cloud`] (naming: k2, not k2so) — POSTs the daemon-held device
//!   registry ([`crate::push_devices`]) + a content-free payload to the
//!   relay's push gateway (`POST <gateway>/push/dispatch`), which fans
//!   out to APNs/FCM so push reaches locked iOS/Android screens.
//!   Config = gateway URL + shared gateway token
//!   (`K2_PUSH_GATEWAY_URL`/`K2_PUSH_GATEWAY_TOKEN` env, falling back
//!   to the `pushGatewayUrl`/`pushGatewayToken` app settings). When
//!   unset, [`K2Cloud::from_config`] returns `None` and the impl is
//!   never constructed — dispatch is a startup no-op: **DORMANT**.
//!   Payloads are deliberately dumb (§4.5 invariant): generic title +
//!   attribution line + IDs ONLY for tickets and project chat. The one
//!   exception is a Thread push's message PREVIEW (0.46.1, see
//!   [`preview`]): opt-in per device, owner master switch, never for a
//!   secret card. A preview passes through K2's relay and Apple/Google.
//!
//! ### Design constraints (ratified in the persistent-agents PRD)
//!
//! - **No cloud dependency in v1.** None of the shipped impls phone home.
//! - **Fire-and-forget semantics.** `send` returns on send/attempt
//!   completion; the daemon does not queue for retry on behalf of the
//!   adapter. Individual impls may internally retry with backoff before
//!   returning an error, but the daemon never stores undelivered events.
//! - **Thread-safe.** `PushTarget: Send + Sync` so a daemon-wide instance
//!   can be wrapped in `Arc` and shared across tokio tasks.

use std::fmt;
use crate::product_name;

pub mod budget;
pub mod preview;
// One log line + ring record per push attempt (0.46.3, `k2 push log`).
pub mod attempts;
// One log line + ring record per push device row added, changed or
// removed (0.46.9, `k2 push log`).
pub mod device_log;
// End-to-end encrypted pushes (prd-e2e-push-v1 rev 2, 0.46.3): additive,
// beside today's path. `seal` = HPKE PSK + padding; `e2e` = who gets what.
pub mod e2e;
pub mod seal;
mod e2e_tests;
mod legacy_golden;
mod vectors;
// The VoIP lane (0.46.17): only a DM call's ring carries `voipToken`.
mod voip_tests;

/// Events the daemon emits to the user's configured push target.
#[derive(Debug, Clone)]
pub enum PushEvent {
    /// An agent hit a decision point and wants human attention.
    AgentNeedsAttention {
        agent: String,
        summary: String,
        /// Deep link back into the Tauri app / mobile companion, e.g.
        /// `k2so://agents/<id>`.
        action_url: String,
    },
    /// A scheduled heartbeat didn't complete successfully.
    HeartbeatFailed {
        heartbeat: String,
        reason: String,
    },
    /// Companion C4: an agent filed a ticket (`feedback:created`).
    /// CONTENT-FREE by construction (§4.5 invariant): asking agent name
    /// + ticket id ONLY — never the ask's title/body. Optional
    /// `assignees` narrows push to those usernames' devices (empty =
    /// fan out to everyone registered on this server).
    FeedbackCreated {
        agent_name: String,
        feedback_id: String,
        /// Username snapshots from `feedback_assignees` (may be empty).
        assignees: Vec<String>,
    },
    /// New comment on a ticket (thread activity). CONTENT-FREE; same
    /// assignee targeting as [`Self::FeedbackCreated`].
    FeedbackCommented {
        feedback_id: String,
        assignees: Vec<String>,
    },
    /// Companion C4: a non-owner author posted into a project-group
    /// chat (`project-group:message-created`, author != "owner").
    /// CONTENT-FREE: project name + group id ONLY — never the message
    /// text.
    ProjectMessageCreated {
        project_name: String,
        group_id: String,
    },
    /// thread-read-v1 (0.46.1): a project chat line for ONE person (never
    /// its author, never a person who muted the chat), with their badge
    /// numbers. Content-free like [`Self::ProjectMessageCreated`].
    ProjectPost(ProjectPush),
    /// thread-read-v1 (0.46.1): a SILENT push that corrects one person's
    /// app badge after they read, muted or answered on another device.
    /// No title, body or sound: the relay sends it as an APNs background
    /// push (`content-available`) / FCM data message.
    Badge(BadgePush),
    /// Thread push (prd-thread-push-notifications-v1 §7): an agent posted
    /// in a Thread. The title is the agent's name. The body is a preview
    /// of the message (0.46.1, [`ThreadPush::preview`]) when there is one,
    /// else a fixed line by message kind or count. A secret card's name
    /// and prompt never ride a push.
    ThreadPost(ThreadPush),
    /// Sew chat S30 (plan-sew-s30-s32-on-k2-v1 §1 S30 amend 6): an agent's
    /// post is waiting in the chat approval queue. CONTENT-FREE: the
    /// agent's name and the `out_…` id ONLY — never the message body, the
    /// channel or the person it's for. Targeted at the people who may
    /// approve (the owner and admin logins); empty = nobody.
    ChatApprovalRequested {
        agent_name: String,
        outbox_id: String,
        approvers: Vec<String>,
    },
    /// Remote desktop (prd-remote-desktop-tab-v1 S15, P3): the desktop was
    /// turned on or off, its policy changed, a grant was made, or someone
    /// started watching. To every paired phone of an Owner login, the one
    /// copy a process on the machine can't take back. `line` is K2's own
    /// words (who and what, never a frame or a keystroke); `kind_id` is
    /// `enable` | `disable` | `policy` | `grant` | `viewer`.
    DesktopNotice {
        line: String,
        kind_id: String,
        owners: Vec<String>,
    },
    /// A DM call for one person (prd-home-people-channels-v1 §11a.3, S14):
    /// the ring, then a missed or ended push that REPLACES it (the same
    /// `collapseId`, `call:<call id>`). Ids and the caller's name only.
    Call(CallPush),
    /// A Home chat message for one person (prd-home-chat-pushes-v1 §5): a
    /// DM, an @mention or a reply from another box person, coalesced per
    /// (conversation, person). Sealed only: a phone with no key, or on the
    /// legacy lane, gets the generic `K2` / `New message` (HC-8). Text rides
    /// only inside the seal, and only when the owner's and the person's
    /// preview switches are on (D6).
    HomeChat(HomeChatPush),
}

/// Why a Home chat push went (`data.reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeChatReason {
    /// A DM or group-DM message (DMs always push, D1).
    Dm,
    /// An @mention of the person (or @channel / @here).
    Mention,
    /// A reply in a thread the person follows.
    Reply,
    /// A channel message at level All messages (Sew 0.11.0, `feed_all_messages`).
    All,
    /// A keyword hit (Sew 0.11.0).
    Keyword,
}

impl HomeChatReason {
    /// `data.reason`.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Dm => "dm",
            Self::Mention => "mention",
            Self::Reply => "reply",
            Self::All => "all",
            Self::Keyword => "keyword",
        }
    }

    /// The body when no text may show.
    fn fixed_body(self) -> &'static str {
        match self {
            Self::Mention => "Mentioned you",
            Self::Reply => "Replied to you",
            Self::Dm | Self::All | Self::Keyword => "New message",
        }
    }
}

/// One person's Home chat push (prd-home-chat-pushes-v1 §5), already
/// coalesced: the same payload goes to every one of their phones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeChatPush {
    /// The recipient person key.
    pub principal: String,
    /// That person's device logins. Empty = nobody, never "everyone".
    pub device_usernames: Vec<String>,
    pub reason: HomeChatReason,
    /// Sew's channel id (decimal).
    pub conversation_id: String,
    /// A DM or group DM (`convKind: dm`), else a channel.
    pub dm: bool,
    /// The newest message this push covers (the read-clear key; a Sew id,
    /// time-sortable, fits i64).
    pub message_id: String,
    /// Messages covered (at least 1).
    pub count: u32,
    /// Any covered message mentions the person.
    pub mention: bool,
    /// `k2:owner` or `k2:connect:<uuid>` (never empty: an unknown sender is
    /// never pushed, HC-6).
    pub sender_ext: String,
    pub sender_member_id: String,
    /// How this server names the sender (the title; capped at seal time).
    pub sender_name: String,
    /// `data.avatarRev`: the sender's person-picture rev (the stored
    /// picture's hash, `imageHash` in `GET /cli/people/picture` and
    /// `pictureRev` in `GET /cli/home-chat/people`); the phone shows its
    /// cached `person:<senderExt>` picture. `""` when they have none.
    pub avatar_rev: String,
    /// The channel's name (channels only; `""` for a DM).
    pub channel_name: String,
    /// `data.unreadTotal` / `data.waitingTotal`: the Thread and project
    /// badge totals, as other alerts carry them.
    pub unread_total: String,
    pub waiting_total: String,
    /// `data.homeUnread`: the person's unread Home conversations (HC-13), or
    /// `""` when no held session knows it (the key is then left out).
    pub home_unread: String,
    /// The lock-screen text: Sew's feed preview of the newest message, or
    /// `""` (the fixed body). Already `""` unless the owner's and the
    /// person's preview switches are on; [`PushEvent::without_preview`]
    /// clears it for a phone with its own previews off.
    pub preview: String,
    /// The newest message for the phone to show before it fetches, sealed
    /// only (`msg`). `None` unless the owner's and the person's preview
    /// switches are on (with them off no text goes, seal included).
    pub msg: Option<HomeChatMsg>,
    /// An old item's quiet summary (an item over 10 minutes old, HC-4): no
    /// sound, and `data.passive: "1"` tells the phone to show it silently.
    pub passive: bool,
    /// `data.attachmentCount` (contract-home-chat-attachments-v1): the
    /// newest message's files, so a sealed push can say "Photo" itself.
    /// 0 = none, or text isn't allowed (previews off: the sender only).
    pub attachment_count: u32,
    /// `data.attachmentKind`: the first file's kind (`image`, `video`, …).
    pub attachment_kind: String,
}

/// The newest message a Home chat push covers (sealed alerts only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeChatMsg {
    pub id: String,
    pub conversation_id: String,
    /// The sender's ext.
    pub from: String,
    /// When it was posted (unix seconds).
    pub at: i64,
    /// Sew's preview (at most 120 characters).
    pub text: String,
    pub truncated: bool,
}

impl HomeChatPush {
    /// The preview this push shows (`None` when empty).
    pub fn shown_preview(&self) -> Option<&str> {
        Some(self.preview.trim()).filter(|p| !p.is_empty())
    }

    /// `data.convKind`.
    pub fn conv_kind(&self) -> &'static str {
        if self.dm {
            "dm"
        } else {
            "channel"
        }
    }
}

/// Where a DM call push is (S14). A ring is replaced by exactly one of the
/// others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallPushState {
    /// It rings now (an alert with sound).
    Ringing,
    /// Nobody answered in time (Sew wrote `call_missed`).
    Missed,
    /// The ring stopped without a missed call: declined, cancelled by the
    /// caller, or the call ended.
    Ended,
    /// The person answered on another device.
    Answered,
}

impl CallPushState {
    /// `data.callState`.
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Ringing => "ringing",
            Self::Missed => "missed",
            Self::Ended => "ended",
            Self::Answered => "answered",
        }
    }
}

/// `aps.category` of a DM call's ring (K2 Companion's Accept / Decline).
pub const CALL_CATEGORY_RING: &str = "K2_CALL";
/// `aps.category` of the push that replaces the ring (missed, ended, answered).
pub const CALL_CATEGORY_DONE: &str = "K2_CALL_DONE";
/// `aps.interruption-level` of a ring (harmless without the entitlement).
pub const INTERRUPTION_TIME_SENSITIVE: &str = "time-sensitive";
/// `aps.interruption-level` of the push that replaces a ring: no sound, no
/// lit screen. On the sealed lane the relay always puts `sound` in `aps`
/// (`"default"` when K2 sends none, and an empty one is refused), so this
/// level is what keeps that push silent there.
pub const INTERRUPTION_PASSIVE: &str = "passive";

/// One person's DM call push (S14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallPush {
    /// The recipient person key.
    pub principal: String,
    /// That person's device logins. Empty = nobody, never "everyone".
    pub device_usernames: Vec<String>,
    /// Sew's call id (the collapse key: each call has one banner).
    pub call_id: String,
    /// The DM's channel id (tap opens it).
    pub channel_id: String,
    /// Who calls, as this server names them (empty when not known).
    pub caller: String,
    pub state: CallPushState,
}

/// One person's project chat push (thread-read-v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPush {
    pub project_name: String,
    pub group_id: String,
    /// The post's seq (`data.seq`, push-read-hints-v1): a phone clears this
    /// notification once the person has read through it.
    pub seq: i64,
    /// The recipient person key (TP29).
    pub principal: String,
    /// That person's device logins. Empty = nobody, never "everyone".
    pub device_usernames: Vec<String>,
    /// `data.unreadTotal`: the person's badge total on this server.
    pub unread_total: String,
    /// `data.waitingTotal`: cards waiting on the person.
    pub waiting_total: String,
    /// project-chat-thread-v1: the latest line's preview, under the owner's
    /// previews switch and each phone's choice (the Thread coalescer's
    /// rules); `""` = no text, the body stays "New message in <project>".
    pub preview: String,
    /// project-chat-thread-v1: lines this push announces (the coalescer's
    /// held count; 1 = one line, as before).
    pub count: u32,
}

/// One person's silent badge correction (thread-read-v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadgePush {
    pub principal: String,
    pub device_usernames: Vec<String>,
    pub unread_total: String,
    pub waiting_total: String,
    /// push-content-available-v1 (0.46.7): which of the person's chats
    /// changed without an alert to them. Empty = a plain badge push.
    pub stale: StaleHint,
    /// push-read-hints-v1: which of the person's chats they read, so a
    /// phone can clear those notifications. Empty = a plain badge push.
    pub read: ReadHint,
    /// `data.homeUnread` (prd-home-chat-pushes-v1 HC-13): the person's unread
    /// Home conversations, apart from the Thread totals. `""` = not known
    /// (left out).
    pub home_unread: String,
}

/// The `stale` hint on a silent push (push-content-available-v1, 0.46.7):
/// `conversationId:seq` pairs, newest first, where `seq` is the chat's
/// newest Thread seq when the push was built. Ids and seqs only, never
/// content or names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaleHint {
    /// `(conversation_id, seq)`, at most [`STALE_MAX_PAIRS`].
    pub pairs: Vec<(String, i64)>,
    /// Pairs were left out (`staleMore: "1"`).
    pub more: bool,
}

/// Most `stale` pairs one silent push carries.
pub const STALE_MAX_PAIRS: usize = 8;

impl StaleHint {
    /// Up to [`STALE_MAX_PAIRS`] of `pairs` (newest first); `more` when
    /// some were left out.
    pub fn of(pairs: Vec<(String, i64)>) -> Self {
        let more = pairs.len() > STALE_MAX_PAIRS;
        Self { pairs: pairs.into_iter().take(STALE_MAX_PAIRS).collect(), more }
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// The wire value: `"c-1:42,c-9:7"`.
    pub fn wire(&self) -> String {
        self.pairs.iter().map(|(c, s)| format!("{c}:{s}")).collect::<Vec<_>>().join(",")
    }
}

/// Which kind of chat a [`ReadEntry`] names (`t:` or `p:` on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadKind {
    Thread,
    Project,
    /// A Home chat conversation (prd-home-chat-pushes-v1 §9, HC-11): `h:`,
    /// with the Sew message id read through as the "seq" (Sew ids are
    /// time-sortable and fit i64).
    Home,
}

impl ReadKind {
    fn wire(self) -> &'static str {
        match self {
            Self::Thread => "t",
            Self::Project => "p",
            Self::Home => "h",
        }
    }

    /// The kind of a read cursor ([`crate::read_state::KIND_THREAD`] or
    /// [`crate::read_state::KIND_PROJECT`]).
    pub fn of_cursor(kind: &str) -> Option<Self> {
        match kind {
            crate::read_state::KIND_THREAD => Some(Self::Thread),
            crate::read_state::KIND_PROJECT => Some(Self::Project),
            crate::home_chat::READ_KIND => Some(Self::Home),
            _ => None,
        }
    }
}

/// One chat a person read: their cursor in it after the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadEntry {
    pub kind: ReadKind,
    pub id: String,
    pub seq: i64,
}

impl ReadEntry {
    /// Can this entry ride the comma list? An id with a `,` would split it.
    fn fits_the_list(&self) -> bool {
        !self.id.is_empty() && !self.id.contains(',') && self.id.len() <= READ_ID_MAX_BYTES
    }
}

/// The `read` hint on a silent push (push-read-hints-v1): the chats a
/// person just read, newest read first, as `t:<conversationId>:<seq>` and
/// `p:<groupId>:<seq>`. A phone clears that chat's notifications up to
/// `seq`. Ids and seqs only, never content or names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadHint {
    /// At most [`READ_MAX_ENTRIES`], newest read first.
    pub entries: Vec<ReadEntry>,
    /// Entries were left out (`readMore: "1"`).
    pub more: bool,
}

/// Most `read` entries one silent push carries.
pub const READ_MAX_ENTRIES: usize = 8;
/// A longer id is left out of `read`, so one odd id can't crowd out the rest.
pub const READ_ID_MAX_BYTES: usize = 128;

impl ReadHint {
    /// Up to [`READ_MAX_ENTRIES`] of `entries` (newest first); `more` when
    /// some were left out, either over the limit or with an id the list
    /// can't hold.
    pub fn of(entries: Vec<ReadEntry>) -> Self {
        let total = entries.len();
        let usable: Vec<ReadEntry> = entries.into_iter().filter(ReadEntry::fits_the_list).take(READ_MAX_ENTRIES).collect();
        let more = usable.len() < total;
        Self { entries: usable, more }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The wire value: `"t:c-1:42,p:g-9:7"`.
    pub fn wire(&self) -> String {
        self.entries.iter().map(|e| format!("{}:{}:{}", e.kind.wire(), e.id, e.seq)).collect::<Vec<_>>().join(",")
    }
}

/// `data.badgeKey`: a stable, opaque key per (server, person). Every
/// mobile push carries it INSTEAD of the person's name (a username must
/// never reach Apple or Google); the phone matches it to one of its
/// logins (`badgeKey` comes back on register-device, `GET
/// /cli/push/device` and `GET /cli/thread/unread`), and the relay uses it
/// as a silent badge push's collapse id.
///
/// The first 32 hex chars of `sha256("k2-badge\0" + server_salt + "\0" +
/// person_key)`. `server_salt` is this server's random badge salt
/// (`read_server.badge_salt`, minted once by migration 0190, never shown):
/// it makes the key stable across restarts, upgrades, token refreshes,
/// re-logins and device re-registration, and keeps it from being guessed
/// from a username. `person_key` is [`crate::notify_prefs::People::person_key`]
/// (the owner token and every linked login are `owner`). See
/// [`crate::read_state::badge_key_for`].
pub fn badge_key(server_salt: &str, person_key: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"k2-badge\0");
    h.update(server_salt.trim().as_bytes());
    h.update(b"\0");
    h.update(person_key.trim().as_bytes());
    let digest = h.finalize();
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// `k2Who` (prd-custom-app-push-v1 CP29): the first 32 hex chars of
/// `sha256("k2-app-push\0" + server_salt + "\0" + app + "\0" + principal_id)`.
/// Stable per (server, App, guest); never the guest's name or id, so Apple
/// and Google can't see who. A different App gets a different key for the
/// same person.
pub fn app_push_who(server_salt: &str, app: &str, principal_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"k2-app-push\0");
    h.update(server_salt.trim().as_bytes());
    h.update(b"\0");
    h.update(app.trim().as_bytes());
    h.update(b"\0");
    h.update(principal_id.trim().as_bytes());
    let digest = h.finalize();
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The kind of Thread post a push announces (`data.msgKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadMsgKind {
    /// A text reply.
    Text,
    /// A choice card (`k2 thread ask`).
    Choice,
    /// A secret card (`k2 thread secret`). Never carries more than this
    /// payload, even once snippets exist (§7).
    Secret,
}

impl ThreadMsgKind {
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Choice => "choice",
            Self::Secret => "secret",
        }
    }
}

/// One Thread push, already coalesced (§6.3): the same payload goes to
/// every recipient in ONE gateway call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadPush {
    /// The posting agent's display name (the notification title).
    pub agent_name: String,
    pub conversation_id: String,
    /// The address the conversation answers to now.
    pub addr: String,
    /// The seq of the LAST post this push covers.
    pub seq: i64,
    pub project_id: String,
    /// The kind of the last post (used for the body when `count == 1`).
    pub msg_kind: ThreadMsgKind,
    /// How many posts this push covers (at least 1).
    pub count: u32,
    /// The ONE recipient person key this push is for (TP29: `owner` or a
    /// Connect username). The phone can hold two accounts on one host, so
    /// every dispatch is per (Thread, person) and says whose it is.
    pub principal: String,
    /// That person's `push_devices.username` values (their logins).
    /// Empty = nobody, never "everyone".
    pub device_usernames: Vec<String>,
    /// `data.unreadTotal` (thread-read-v1): the recipient's badge total on
    /// this server at dispatch (unmuted unread + every waiting card), a
    /// decimal string. The PHONE sets the icon badge (summing servers);
    /// the server never sends `aps.badge` (TP27).
    pub unread_total: String,
    /// `data.waitingTotal`: cards waiting on the recipient.
    pub waiting_total: String,
    /// `data.avatarRev`: [`crate::projects_ops::project_icon_rev`] of the
    /// workspace (`projectId`) — the same value its `GET
    /// /cli/projects/list` row carries as `iconRev`. `""` = no avatar
    /// (the key is always sent).
    pub avatar_rev: String,
    /// `data.agentColor`: the workspace's `projects.color` (`#rrggbb`) as
    /// the projects list shows it; `""` if the row is gone.
    pub agent_color: String,
    /// The latest post's message preview ([`preview::message_preview`]),
    /// or `""` for the generic body. Already cleared by the daemon when
    /// the owner's `pushMessagePreviews` switch is off; ignored for a
    /// secret card whatever it holds. [`K2Cloud::dispatch`] sends it only
    /// to devices with `previews` on and the generic body to the rest.
    ///
    /// PRIVACY: a non-empty preview is message text that leaves this
    /// server through K2's push relay and Apple (APNs) or Google (FCM).
    pub preview: String,
    /// The latest post itself, for the phone to show the message before it
    /// fetches (prd-e2e-push-v1 follow-up). It rides
    /// ONLY inside a sealed alert (`msg`), never a legacy, generic or nudge
    /// push, and it is independent of the previews switches, the phone's
    /// own AND the owner's `pushMessagePreviews` (decision 2026-10-21): it
    /// is sealed end to end to the person's own device, and previews only
    /// govern the lock-screen text (the visible title/body). `None` = not
    /// known.
    pub msg: Option<ThreadMsg>,
    /// Which budget this push draws from, and what it announces
    /// (prd-agent-settings-cards-v1 rev 3.1 §6.7, §17.7). Every agent post
    /// is [`ThreadBudget::Thread`]; a permission card's targeted push is
    /// [`ThreadBudget::Permission`]: still a Thread push (`kind:"thread"`,
    /// sealed plaintext included), no new `PushEvent`.
    pub budget: ThreadBudget,
}

/// [`ThreadPush::budget`]: the bucket a Thread push draws from, and for a
/// permission card the request it is about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ThreadBudget {
    /// An agent's post, coalesced (the daemon's Thread bucket).
    #[default]
    Thread,
    /// A permission card, to the people who may answer it only
    /// ([`budget::BudgetClass::Permission`], 30 an hour per person). The
    /// title is "{agent} asks for a permission", the body the Settings
    /// label; `data` gains `requestId` and `permission:"1"`. Never the
    /// agent's `--why`, a note or a value.
    Permission {
        /// `data.requestId`: `pr_…` or the held request's own id.
        request_id: String,
        /// The Settings label (`view.setting`): the body.
        setting: String,
    },
    /// A signed-approval card (prd-signed-approvals-v1 S1), to the asked
    /// person only, from the same per-person bucket as permission cards.
    /// Title "K2", body [`APPROVAL_PUSH_BODY`] (SA-15: generic, nothing
    /// the daemon could mislead with; the words come from the payload on
    /// the person's device). `data` gains `requestId` and `approval:"1"`.
    Approval {
        /// `data.requestId`: `ap_…`.
        request_id: String,
    },
}

/// The body of a signed-approval push (SA-15).
pub const APPROVAL_PUSH_BODY: &str = concat!("Approval requested: open ", product_name!(), " to read it");

impl ThreadBudget {
    /// A targeted card push (permission or approval): never coalesced, drawn
    /// from the per-person card bucket.
    pub fn is_card(&self) -> bool {
        !matches!(self, ThreadBudget::Thread)
    }
}

/// The latest Thread post a push covers (sealed alerts only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadMsg {
    /// The overlay item id.
    pub id: String,
    pub seq: i64,
    pub conversation_id: String,
    /// The post's `from` address.
    pub from: String,
    /// The post's `created_at` (unix seconds, as the Thread API returns it).
    pub at: i64,
    pub kind: ThreadMsgKind,
    /// The full text (a choice card's question; `""` for a secret card), cut
    /// to at most [`ThreadMsg::HOLD_MAX_CHARS`] when held.
    pub text: String,
    /// The text was cut (the app fetches the rest).
    pub truncated: bool,
}

impl ThreadMsg {
    /// The most text a held post keeps: more than any alert bucket can
    /// carry (format 2's is 2880 bytes, and a character is at least a
    /// byte), so the seal-time cut decides; the raw message is never held
    /// in full.
    pub const HOLD_MAX_CHARS: usize = 2880;

    /// Build one, holding at most [`Self::HOLD_MAX_CHARS`] characters
    /// (grapheme boundary). A secret card never carries text.
    pub fn new(id: &str, seq: i64, conversation_id: &str, from: &str, at: i64, kind: ThreadMsgKind, text: &str) -> Self {
        use unicode_segmentation::UnicodeSegmentation as _;
        let text = if kind == ThreadMsgKind::Secret { "" } else { text };
        let total = text.graphemes(true).count();
        let truncated = total > Self::HOLD_MAX_CHARS;
        let text = if truncated { text.graphemes(true).take(Self::HOLD_MAX_CHARS).collect() } else { text.to_string() };
        Self {
            id: id.to_string(),
            seq,
            conversation_id: conversation_id.to_string(),
            from: from.to_string(),
            at,
            kind,
            text,
            truncated,
        }
    }
}

impl ThreadPush {
    /// The preview this push would show (`None` for a secret card or an
    /// empty preview).
    pub fn shown_preview(&self) -> Option<&str> {
        if self.msg_kind == ThreadMsgKind::Secret || self.preview.trim().is_empty() {
            None
        } else {
            Some(self.preview.as_str())
        }
    }
}

/// A push's `data` object: string keys and **string values only** (TP7 —
/// the companion's iOS plugin drops anything else). The type makes a
/// non-string value impossible; numbers are sent as decimal strings.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(transparent)]
pub struct PushData(pub std::collections::BTreeMap<String, String>);

impl PushData {
    fn of(pairs: &[(&str, String)]) -> Self {
        Self(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }

    pub fn insert(&mut self, key: &str, value: impl Into<String>) {
        self.0.insert(key.to_string(), value.into());
    }

    pub fn to_value(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.0
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect(),
        )
    }
}

impl PartialEq<serde_json::Value> for PushData {
    fn eq(&self, other: &serde_json::Value) -> bool {
        &self.to_value() == other
    }
}

/// Who is sending, stamped into every mobile push's `data` (TP8, TP25):
/// the tunnel subdomain (omitted when the daemon has none) and the
/// daemon's `/boot-status` instance id. The phone matches a server on
/// `instanceId` first, then `subdomain`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushStamp {
    pub subdomain: String,
    pub instance_id: String,
}

static INSTANCE_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The daemon registers its `/boot-status` instance id once at boot; every
/// mobile push carries it as `data.instanceId`.
pub fn set_instance_id(id: &str) {
    let _ = INSTANCE_ID.set(id.to_string());
}

/// The registered instance id, or empty before the daemon set it.
pub fn instance_id() -> String {
    INSTANCE_ID.get().cloned().unwrap_or_default()
}

/// The `sound` every mobile push carries (TP3): the platform default.
pub const PUSH_SOUND_DEFAULT: &str = "default";

/// APNs `apns-collapse-id` limit (bytes).
pub const COLLAPSE_ID_MAX: usize = 64;

impl PushEvent {
    /// Short one-line title suitable for a mobile notification header.
    pub fn title(&self) -> String {
        match self {
            Self::AgentNeedsAttention { agent, .. } => {
                format!("{agent} needs your attention")
            }
            Self::HeartbeatFailed { heartbeat, .. } => {
                format!("Heartbeat failed: {heartbeat}")
            }
            // C4 mobile pushes use the generic app title; the body
            // carries the (still content-free) attribution line.
            Self::FeedbackCreated { .. }
            | Self::FeedbackCommented { .. }
            | Self::ProjectMessageCreated { .. }
            | Self::ProjectPost(_)
            | Self::ChatApprovalRequested { .. } => "K2".to_string(),
            Self::DesktopNotice { .. } => "Remote desktop".to_string(),
            Self::Call(c) if !c.caller.trim().is_empty() => c.caller.trim().to_string(),
            Self::Call(_) => "K2".to_string(),
            // A DM: the sender; a channel: `#name · sender`.
            Self::HomeChat(h) => {
                let sender = h.sender_name.trim();
                let channel = h.channel_name.trim();
                match (h.dm, sender.is_empty(), channel.is_empty()) {
                    (true, false, _) => sender.to_string(),
                    (false, false, false) => format!("#{channel} · {sender}"),
                    (false, true, false) => format!("#{channel}"),
                    (false, false, true) => sender.to_string(),
                    _ => e2e::GENERIC_TITLE.to_string(),
                }
            }
            // Silent: no visible text.
            Self::Badge(_) => String::new(),
            // Permission cards (rev 3.1 §17.7): "billing asks for a permission".
            Self::ThreadPost(ThreadPush { budget: ThreadBudget::Permission { .. }, agent_name, .. }) => {
                format!("{agent_name} asks for a permission")
            }
            Self::ThreadPost(ThreadPush { budget: ThreadBudget::Approval { .. }, .. }) => "K2".to_string(),
            // §7: the agent's display name; name-only.
            Self::ThreadPost(t) => t.agent_name.clone(),
        }
    }

    /// Body text for the notification.
    pub fn body(&self) -> String {
        match self {
            Self::AgentNeedsAttention { summary, .. } => summary.clone(),
            Self::HeartbeatFailed { reason, .. } => reason.clone(),
            Self::FeedbackCreated { agent_name, .. } => {
                format!("{agent_name} needs you on a ticket")
            }
            Self::FeedbackCommented { .. } => "New reply on a ticket".to_string(),
            Self::ProjectMessageCreated { project_name, .. } => {
                format!("New message in {project_name}")
            }
            Self::ProjectPost(p) => project_body(p),
            Self::Badge(_) => String::new(),
            // The Settings label, whatever the previews switches say: it is
            // K2's own words, never the agent's or a note (§17.7).
            Self::ThreadPost(ThreadPush { budget: ThreadBudget::Permission { setting, .. }, .. }) => setting.clone(),
            Self::ThreadPost(ThreadPush { budget: ThreadBudget::Approval { .. }, .. }) => APPROVAL_PUSH_BODY.to_string(),
            Self::ThreadPost(t) => thread_body(t.msg_kind, t.count, t.shown_preview()),
            Self::ChatApprovalRequested { agent_name, .. } => {
                format!("{agent_name} has a chat post waiting for your approval")
            }
            Self::DesktopNotice { line, .. } => line.clone(),
            Self::Call(c) => match c.state {
                CallPushState::Ringing => "Incoming call".to_string(),
                CallPushState::Missed => "Missed call".to_string(),
                CallPushState::Ended => "Call ended".to_string(),
                CallPushState::Answered => "Answered on another device".to_string(),
            },
            Self::HomeChat(h) => home_chat_body(h),
        }
    }

    /// Tappable URL if the push surface supports one, else empty.
    pub fn action_url(&self) -> &str {
        match self {
            Self::AgentNeedsAttention { action_url, .. } => action_url,
            Self::HeartbeatFailed { .. }
            | Self::FeedbackCreated { .. }
            | Self::FeedbackCommented { .. }
            | Self::ProjectMessageCreated { .. }
            | Self::ProjectPost(_)
            | Self::Badge(_)
            | Self::ThreadPost(_)
            | Self::ChatApprovalRequested { .. }
            | Self::DesktopNotice { .. }
            | Self::Call(_)
            | Self::HomeChat(_) => "",
        }
    }

    /// When `Some(non-empty)`, only devices for these usernames receive
    /// the push. `None` / empty → all registered devices on this host.
    ///
    /// A Thread push is ALWAYS targeted: its (possibly empty) recipient
    /// list is never widened to every device.
    pub fn target_usernames(&self) -> Option<&[String]> {
        match self {
            Self::FeedbackCreated { assignees, .. } | Self::FeedbackCommented { assignees, .. }
                if !assignees.is_empty() =>
            {
                Some(assignees.as_slice())
            }
            Self::ThreadPost(t) => Some(t.device_usernames.as_slice()),
            Self::ProjectPost(p) => Some(p.device_usernames.as_slice()),
            Self::Badge(b) => Some(b.device_usernames.as_slice()),
            // Always targeted: only the people who may approve.
            Self::ChatApprovalRequested { approvers, .. } => Some(approvers.as_slice()),
            // Always targeted: the Owner logins' phones only.
            Self::DesktopNotice { owners, .. } => Some(owners.as_slice()),
            // Always targeted: the called person's own phones.
            Self::Call(c) => Some(c.device_usernames.as_slice()),
            // Always targeted: the one person's own phones.
            Self::HomeChat(h) => Some(h.device_usernames.as_slice()),
            _ => None,
        }
    }

    /// `true` for the kinds the mobile companion routes (ticket, project,
    /// thread): they carry `sound` and the server stamp.
    pub fn is_mobile(&self) -> bool {
        !matches!(self, Self::AgentNeedsAttention { .. } | Self::HeartbeatFailed { .. })
    }

    /// True when this push shows message text (a Thread preview).
    pub fn has_preview(&self) -> bool {
        match self {
            Self::ThreadPost(t) => t.shown_preview().is_some(),
            Self::HomeChat(h) => h.shown_preview().is_some(),
            _ => false,
        }
    }

    /// The same push without message text: the generic body for devices
    /// with previews off. Other kinds are returned unchanged.
    pub fn without_preview(&self) -> PushEvent {
        match self {
            Self::ThreadPost(t) => Self::ThreadPost(ThreadPush { preview: String::new(), ..t.clone() }),
            // The sealed `msg` stays (it is the person's own device's); only
            // the lock-screen text goes (D6, the phone's own previews).
            Self::HomeChat(h) => Self::HomeChat(HomeChatPush { preview: String::new(), attachment_count: 0, attachment_kind: String::new(), ..h.clone() }),
            other => other.clone(),
        }
    }

    /// The same push with nothing that names a chat: a badge without its
    /// `stale` pairs or `read` entries, for anything outside the seal. Other
    /// kinds are returned unchanged.
    pub fn without_hints(&self) -> PushEvent {
        match self {
            Self::Badge(b) => Self::Badge(BadgePush { stale: StaleHint::default(), read: ReadHint::default(), ..b.clone() }),
            other => other.clone(),
        }
    }

    /// The same push without its `read` hint. Other kinds are returned
    /// unchanged.
    pub fn without_read(&self) -> PushEvent {
        match self {
            Self::Badge(b) => Self::Badge(BadgePush { read: ReadHint::default(), ..b.clone() }),
            other => other.clone(),
        }
    }

    /// The silent badge this alert's totals make, with no chat named. It's
    /// what's left to send, sealed, when the relay is rate limiting sealed
    /// alerts. `None` for an alert that carries no totals.
    pub fn totals_nudge(&self) -> Option<PushEvent> {
        let (principal, device_usernames, unread_total, waiting_total) = match self {
            Self::ThreadPost(t) => (&t.principal, &t.device_usernames, &t.unread_total, &t.waiting_total),
            Self::ProjectPost(p) => (&p.principal, &p.device_usernames, &p.unread_total, &p.waiting_total),
            Self::HomeChat(h) => (&h.principal, &h.device_usernames, &h.unread_total, &h.waiting_total),
            _ => return None,
        };
        let home_unread = match self {
            Self::HomeChat(h) => h.home_unread.clone(),
            _ => String::new(),
        };
        if unread_total.is_empty() || waiting_total.is_empty() {
            return None;
        }
        Some(Self::Badge(BadgePush {
            principal: principal.clone(),
            device_usernames: device_usernames.clone(),
            unread_total: unread_total.clone(),
            waiting_total: waiting_total.clone(),
            stale: StaleHint::default(),
            read: ReadHint::default(),
            home_unread,
        }))
    }

    /// True for a badge push carrying a `read` hint.
    fn has_read_hint(&self) -> bool {
        matches!(self, Self::Badge(b) if !b.read.is_empty() || b.read.more)
    }

    /// The local budget a send of this event draws from (TP2).
    pub fn budget_class(&self) -> budget::BudgetClass {
        match self {
            Self::ThreadPost(ThreadPush { budget: ThreadBudget::Permission { .. } | ThreadBudget::Approval { .. }, .. }) => {
                budget::BudgetClass::Permission
            }
            Self::ThreadPost(_) => budget::BudgetClass::Thread,
            Self::Badge(_) => budget::BudgetClass::Badge,
            Self::Call(_) => budget::BudgetClass::Call,
            Self::HomeChat(_) => budget::BudgetClass::HomeChat,
            _ => budget::BudgetClass::Other,
        }
    }

    /// `aps.thread-id` / grouping key (§7): `thread:<conversationId>`.
    pub fn thread_id(&self) -> Option<String> {
        match self {
            Self::ThreadPost(t) => Some(format!("thread:{}", t.conversation_id)),
            _ => None,
        }
    }

    /// `apns-collapse-id` / FCM `tag` (§7): a trailing push REPLACES the
    /// earlier banner. Always at most [`COLLAPSE_ID_MAX`] bytes: an
    /// over-long conversation id is hashed instead of cut (a cut could
    /// make two Threads collide).
    pub fn collapse_id(&self) -> Option<String> {
        if let Self::Call(c) = self {
            return Some(Self::capped_collapse("call:", &c.call_id));
        }
        let id = self.thread_id()?;
        if id.len() <= COLLAPSE_ID_MAX {
            return Some(id);
        }
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(id.as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        Some(format!("thread:{}", &hex[..COLLAPSE_ID_MAX - "thread:".len()]))
    }

    /// `<prefix><id>` within [`COLLAPSE_ID_MAX`] bytes (hashed when longer).
    fn capped_collapse(prefix: &str, id: &str) -> String {
        let whole = format!("{prefix}{id}");
        if whole.len() <= COLLAPSE_ID_MAX {
            return whole;
        }
        use sha2::{Digest, Sha256};
        let hex: String = Sha256::digest(id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        format!("{prefix}{}", &hex[..COLLAPSE_ID_MAX - prefix.len()])
    }

    /// What the relay puts in the CLEAR `aps` of this push, beside the seal
    /// (never content: fixed words only). A DM call's ring: `category`
    /// `K2_CALL`, `interruptionLevel` `time-sensitive` and `sound`, so it
    /// rings even when the phone's extension can't open the seal; the push
    /// that replaces it: `category` `K2_CALL_DONE` and `interruptionLevel`
    /// `passive` (silent: no `sound`). Other kinds: none.
    pub fn aps_hints(&self) -> Option<serde_json::Value> {
        match self {
            Self::Call(c) if c.state == CallPushState::Ringing => Some(serde_json::json!({
                "category": CALL_CATEGORY_RING,
                "interruptionLevel": INTERRUPTION_TIME_SENSITIVE,
                "sound": PUSH_SOUND_DEFAULT,
            })),
            Self::Call(_) => Some(serde_json::json!({
                "category": CALL_CATEGORY_DONE,
                "interruptionLevel": INTERRUPTION_PASSIVE,
            })),
            _ => None,
        }
    }

    /// True ONLY for a DM call's ring (kind `call`, `callState` `ringing`):
    /// the one push that may go to a phone's PushKit VoIP token (0.46.17).
    /// iOS ends an app that gets a VoIP push without reporting a call to
    /// CallKit, so nothing else ever does: not the missed, ended or
    /// answered push, not a badge, nudge or test push.
    pub fn is_voip_ring(&self) -> bool {
        matches!(self, Self::Call(c) if c.state == CallPushState::Ringing)
    }

    /// True for an alert that must make no sound: the push that replaces a
    /// DM call's ring (missed, ended, answered on another device). It still
    /// carries the ring's collapse id, so it replaces the ring.
    pub fn is_silent_alert(&self) -> bool {
        match self {
            Self::Call(c) => c.state != CallPushState::Ringing,
            // An old item's quiet summary (HC-4).
            Self::HomeChat(h) => h.passive,
            _ => false,
        }
    }

    /// Merge [`Self::aps_hints`] into a relay `payload` object.
    pub fn add_aps_hints(&self, payload: &mut serde_json::Value) {
        if let (Some(serde_json::Value::Object(h)), Some(p)) = (self.aps_hints(), payload.as_object_mut()) {
            for (k, v) in h {
                p.insert(k, v);
            }
        }
    }

    /// The mobile deep-link `data` object ([`K2Cloud`] payloads): IDs
    /// + a `kind` discriminator ([`PUSH_KIND_TICKET`] / [`PUSH_KIND_PROJECT`]) ONLY — tap-to-open navigates on these,
    /// content is pulled in-app (feedback PRD §8.6).
    ///
    /// Strings only (TP7). The server stamp (`subdomain`, `instanceId`) is
    /// added at send time by [`K2Cloud`], not here.
    pub fn data(&self) -> PushData {
        match self {
            Self::FeedbackCreated { feedback_id, .. }
            | Self::FeedbackCommented { feedback_id, .. } => PushData::of(&[
                ("kind", PUSH_KIND_TICKET.to_string()),
                ("feedbackId", feedback_id.clone()),
            ]),
            Self::ProjectMessageCreated { group_id, .. } => PushData::of(&[
                ("kind", PUSH_KIND_PROJECT.to_string()),
                ("groupId", group_id.clone()),
            ]),
            Self::ProjectPost(p) => PushData::of(&[
                ("kind", PUSH_KIND_PROJECT.to_string()),
                ("groupId", p.group_id.clone()),
                ("seq", p.seq.to_string()),
                ("unreadTotal", p.unread_total.clone()),
                ("waitingTotal", p.waiting_total.clone()),
            ]),
            Self::Badge(b) => {
                let mut d = PushData::of(&[
                    ("kind", PUSH_KIND_BADGE.to_string()),
                    ("unreadTotal", b.unread_total.clone()),
                    ("waitingTotal", b.waiting_total.clone()),
                ]);
                if !b.home_unread.is_empty() {
                    d.insert("homeUnread", b.home_unread.clone());
                }
                d
            }
            Self::ThreadPost(t) => {
                let mut d = Self::thread_data(t);
                if let ThreadBudget::Permission { request_id, .. } = &t.budget {
                    d.insert("requestId", request_id.clone());
                    d.insert("permission", "1");
                }
                if let ThreadBudget::Approval { request_id } = &t.budget {
                    d.insert("requestId", request_id.clone());
                    d.insert("approval", "1");
                }
                d
            }
            Self::ChatApprovalRequested { outbox_id, agent_name, .. } => PushData::of(&[
                ("kind", PUSH_KIND_CHAT_APPROVAL.to_string()),
                ("outboxId", outbox_id.clone()),
                ("agentName", agent_name.clone()),
            ]),
            Self::DesktopNotice { kind_id, .. } => PushData::of(&[
                ("kind", PUSH_KIND_DESKTOP.to_string()),
                ("desktopEvent", kind_id.clone()),
            ]),
            Self::Call(c) => PushData::of(&[
                ("kind", PUSH_KIND_CALL.to_string()),
                ("callId", c.call_id.clone()),
                ("conversationId", c.channel_id.clone()),
                ("callState", c.state.as_wire().to_string()),
            ]),
            Self::HomeChat(h) => {
                let mut d = PushData::of(&[
                    ("kind", PUSH_KIND_HOME_CHAT.to_string()),
                    ("reason", h.reason.as_wire().to_string()),
                    ("conversationId", h.conversation_id.clone()),
                    ("convKind", h.conv_kind().to_string()),
                    ("messageId", h.message_id.clone()),
                    ("count", h.count.max(1).to_string()),
                    ("mention", if h.mention { "1" } else { "0" }.to_string()),
                    ("senderExt", h.sender_ext.clone()),
                    ("senderMemberId", h.sender_member_id.clone()),
                    ("senderName", h.sender_name.clone()),
                    // The sender's picture rev; `""` = no picture (the
                    // phone draws initials, keyed by `senderExt`).
                    ("avatarRev", h.avatar_rev.clone()),
                    ("unreadTotal", h.unread_total.clone()),
                    ("waitingTotal", h.waiting_total.clone()),
                ]);
                if !h.dm {
                    d.insert("channelName", h.channel_name.clone());
                }
                if !h.home_unread.is_empty() {
                    d.insert("homeUnread", h.home_unread.clone());
                }
                if h.passive {
                    d.insert("passive", "1");
                }
                if h.attachment_count > 0 {
                    d.insert("attachmentCount", h.attachment_count.to_string());
                    d.insert("attachmentKind", h.attachment_kind.clone());
                }
                d
            }
            // Legacy desktop-era events carry no mobile deep link.
            Self::AgentNeedsAttention { .. } | Self::HeartbeatFailed { .. } => PushData::default(),
        }
    }

    /// Today's Thread `data` (every Thread push; a permission card adds
    /// two keys on top).
    fn thread_data(t: &ThreadPush) -> PushData {
        PushData::of(&[
            ("kind", PUSH_KIND_THREAD.to_string()),
            ("addr", t.addr.clone()),
            ("conversationId", t.conversation_id.clone()),
            ("seq", t.seq.to_string()),
            ("projectId", t.project_id.clone()),
            ("agentName", t.agent_name.clone()),
            ("msgKind", t.msg_kind.as_wire().to_string()),
            ("count", t.count.to_string()),
            ("unreadTotal", t.unread_total.clone()),
            ("waitingTotal", t.waiting_total.clone()),
            // iOS Communication Notifications: the phone's Notification
            // Service Extension draws the agent's avatar (cached by
            // rev, compared with the list's `iconRev`) and colour.
            ("avatarRev", t.avatar_rev.clone()),
            ("agentColor", t.agent_color.clone()),
        ])
    }
}

/// The Thread push body (§7, previews 0.46.1).
///
/// - One post with a preview: the preview (a choice card's question).
/// - Several posts: `"N new messages"`, plus `" · <preview of the latest>"`
///   when the latest has one, the whole body within
///   [`preview::PREVIEW_MAX_CHARS`].
/// - No preview (previews off, empty after stripping): the fixed line by
///   kind. A secret card NEVER shows a preview, whatever is passed.
/// A project chat push's body (project-chat-thread-v1): `New message in
/// <project>` for one line with no preview (as before), else
/// `<project>: ` and the Thread's own body (`N new messages · <preview>`).
pub fn project_body(p: &ProjectPush) -> String {
    if p.count <= 1 && p.preview.trim().is_empty() {
        return format!("New message in {}", p.project_name);
    }
    format!("{}: {}", p.project_name, thread_body(ThreadMsgKind::Text, p.count, Some(p.preview.as_str())))
}

pub fn thread_body(kind: ThreadMsgKind, count: u32, preview: Option<&str>) -> String {
    let preview = match kind {
        ThreadMsgKind::Secret => None,
        _ => preview.map(str::trim).filter(|p| !p.is_empty()),
    };
    if count > 1 {
        let head = format!("{count} new messages");
        return match preview {
            Some(p) => {
                let sep = " · ";
                let room = preview::PREVIEW_MAX_CHARS
                    .saturating_sub(head.chars().count() + sep.chars().count());
                let p = preview::cap_chars(p, room);
                if p.is_empty() {
                    head
                } else {
                    format!("{head}{sep}{p}")
                }
            }
            None => head,
        };
    }
    if let Some(p) = preview {
        return preview::cap_chars(p, preview::PREVIEW_MAX_CHARS);
    }
    match kind {
        ThreadMsgKind::Text => "New message in Thread".to_string(),
        ThreadMsgKind::Choice => "Asks you to choose".to_string(),
        ThreadMsgKind::Secret => "Asks for a secret".to_string(),
    }
}

/// The Home chat push body (prd-home-chat-pushes-v1 §5): the preview, or
/// `N new messages · <preview>`, or with no text `N new messages` /
/// `New message` / `Mentioned you` / `Replied to you`, within
/// [`preview::PREVIEW_MAX_CHARS`].
pub fn home_chat_body(h: &HomeChatPush) -> String {
    let preview = h.shown_preview();
    if h.count > 1 {
        let head = format!("{} new messages", h.count);
        return match preview {
            Some(p) => {
                let sep = " · ";
                let room = preview::PREVIEW_MAX_CHARS.saturating_sub(head.chars().count() + sep.chars().count());
                let p = preview::cap_chars(p, room);
                if p.is_empty() {
                    head
                } else {
                    format!("{head}{sep}{p}")
                }
            }
            None => head,
        };
    }
    if let Some(p) = preview {
        return preview::cap_chars(p, preview::PREVIEW_MAX_CHARS);
    }
    let reason = if h.mention { HomeChatReason::Mention } else { h.reason };
    reason.fixed_body().to_string()
}

/// Push `data.kind` for a ticket event (created / commented). The wire
/// value is `"ticket"` since the 2026-07-23 Tickets rebrand (`ec845928`);
/// the mobile companion routes on it. Never `"feedback"`.
pub const PUSH_KIND_TICKET: &str = "ticket";

/// Push `data.kind` for a project-group chat message.
pub const PUSH_KIND_PROJECT: &str = "project";

/// Push `data.kind` for an agent's Thread post (prd-thread-push-notifications-v1).
pub const PUSH_KIND_THREAD: &str = "thread";

/// Push `data.kind` for a silent badge correction (thread-read-v1).
pub const PUSH_KIND_BADGE: &str = "badge";

/// Push `data.kind` for a Sew chat post waiting for approval (S30).
pub const PUSH_KIND_CHAT_APPROVAL: &str = "chat_approval";

/// Push `data.kind` for a remote desktop notice (prd-remote-desktop-tab-v1).
pub const PUSH_KIND_DESKTOP: &str = "desktop";

/// Push `data.kind` for a DM call (prd-home-people-channels-v1 §11a.3, S14):
/// `callState` `ringing`, then `missed` or `ended` with the same
/// `collapseId` (`call:<callId>`), so the ring's banner is replaced.
pub const PUSH_KIND_CALL: &str = "call";

/// Push `data.kind` for a Home chat message (prd-home-chat-pushes-v1 §5).
pub const PUSH_KIND_HOME_CHAT: &str = "home_chat";

/// What happens when a push attempt fails. Adapters return `Err` after
/// exhausting their own retry policy; the daemon does not queue events for
/// later retry. This is fire-and-forget by design — the source of truth is
/// the workspace DB + foreground companion WS, not the push channel.
#[derive(Debug)]
pub enum PushError {
    /// Network / HTTP transport error (DNS, TCP, TLS, timeout).
    Transport(String),
    /// Target returned a non-2xx status.
    Remote { status: u16, body: String },
    /// Adapter rejected the event before sending (e.g. missing config).
    BadConfig(String),
}

impl fmt::Display for PushError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(msg) => write!(f, "push transport error: {msg}"),
            Self::Remote { status, body } => {
                write!(f, "push remote error: HTTP {status}: {body}")
            }
            Self::BadConfig(msg) => write!(f, "push adapter misconfigured: {msg}"),
        }
    }
}

impl std::error::Error for PushError {}

/// Implementations of this trait carry the user's push-target configuration
/// and know how to deliver a [`PushEvent`] to it. The daemon holds one
/// instance per configured target in an `Arc<dyn PushTarget>`.
pub trait PushTarget: Send + Sync {
    /// Deliver (or attempt to deliver) a push event. Fire-and-forget — the
    /// daemon does not persist unsent events.
    fn send(&self, event: &PushEvent) -> Result<(), PushError>;

    /// Human-readable label for logs and the Settings UI. `"NoOp"`,
    /// `"Webhook(https://hooks.slack.com/…)"`, etc.
    fn label(&self) -> String;
}

/// Default adapter. Silently drops every event. Chosen when the user hasn't
/// opted into any push configuration, which is the out-of-the-box state.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoOp;

impl PushTarget for NoOp {
    fn send(&self, _event: &PushEvent) -> Result<(), PushError> {
        Ok(())
    }

    fn label(&self) -> String {
        "NoOp".to_string()
    }
}

/// HTTP `POST` adapter: sends the event to a user-configured URL as JSON.
/// Payload shape is `{"title": "...", "body": "...", "action_url": "..."}` —
/// simple enough that users can route it into Slack webhooks, Discord,
/// Apple Shortcuts HTTP, their own ntfy server, etc.
#[derive(Debug, Clone)]
pub struct Webhook {
    pub url: String,
}

impl PushTarget for Webhook {
    fn send(&self, event: &PushEvent) -> Result<(), PushError> {
        let payload = serde_json::json!({
            "title": event.title(),
            "body": event.body(),
            "action_url": event.action_url(),
        });
        let response = reqwest::blocking::Client::new()
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("User-Agent", "k2so-daemon")
            .body(payload.to_string())
            .send()
            .map_err(|e| PushError::Transport(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(PushError::Remote {
                status: status.as_u16(),
                body,
            });
        }
        Ok(())
    }

    fn label(&self) -> String {
        format!("Webhook({})", self.url)
    }
}

/// Convenience wrapper for <https://ntfy.sh>. Supports user-specified ntfy
/// servers for fully self-hosted delivery. Payload matches the ntfy HTTP
/// protocol: `POST <server>/<topic>` with title / message / click headers
/// (a plain text body carries the message).
#[derive(Debug, Clone)]
pub struct NtfySh {
    /// `https://ntfy.sh` or the user's self-hosted server URL.
    pub server: String,
    /// Topic under `<server>/<topic>`.
    pub topic: String,
}

impl PushTarget for NtfySh {
    fn send(&self, event: &PushEvent) -> Result<(), PushError> {
        let url = format!("{}/{}", self.server.trim_end_matches('/'), self.topic);
        let mut request = reqwest::blocking::Client::new()
            .post(&url)
            .header("User-Agent", "k2so-daemon")
            .header("Title", event.title());
        let action = event.action_url();
        if !action.is_empty() {
            request = request.header("Click", action);
        }
        let response = request
            .body(event.body())
            .send()
            .map_err(|e| PushError::Transport(e.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(PushError::Remote {
                status: status.as_u16(),
                body,
            });
        }
        Ok(())
    }

    fn label(&self) -> String {
        format!("NtfySh({}/{})", self.server, self.topic)
    }
}

// ── K2Cloud (companion C4) ──────────────────────────────────────────────

/// How the daemon authenticates one dispatch call to the push gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayAuth {
    /// Per-daemon auth (prd-thread-push-notifications-v1 §8, slice S0):
    /// the daemon's TUNNEL bearer token plus `X-K2-Subdomain: <label>`.
    /// The gateway validates it like `cert.k2.dev` does and keeps a
    /// budget per subdomain.
    Tunnel { token: String, subdomain: String },
    /// The legacy fleet-wide shared bearer (one global budget). Kept for
    /// relays without S0 and for daemons with no paired tunnel.
    Shared { token: String },
}

impl GatewayAuth {
    pub fn bearer(&self) -> &str {
        match self {
            Self::Tunnel { token, .. } | Self::Shared { token } => token,
        }
    }

    /// The `X-K2-Subdomain` header value (per-daemon auth only): the label,
    /// or the box's primary name with the names switch on
    /// ([`crate::tunnel::names::identity_header`]).
    pub fn subdomain_header(&self) -> Option<&str> {
        match self {
            Self::Tunnel { subdomain, .. } => Some(subdomain),
            Self::Shared { .. } => None,
        }
    }

    pub fn is_tunnel(&self) -> bool {
        matches!(self, Self::Tunnel { .. })
    }
}

/// The response header an S0 gateway sets on EVERY per-daemon-path
/// response, success or error (k2-connect PR #13 review, finding 2). Its
/// absence on a refusal means an old gateway that does not know the
/// per-daemon path — the only case the daemon falls back to the shared
/// token.
pub const S0_MARKER_HEADER: &str = "X-K2-Push-Gateway";
/// The marker's value.
pub const S0_MARKER_VALUE: &str = "s0";

/// One gateway HTTP response, whatever its status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayResponse {
    pub status: u16,
    pub body: String,
    /// The response carried [`S0_MARKER_HEADER`]: [`S0_MARKER_VALUE`].
    pub s0: bool,
    /// prd-e2e-push-v1: the response carried `X-K2-Push-Caps` listing
    /// `s1` ([`e2e::CAPS_HEADER`]): this relay accepts the sealed kinds.
    pub s1: bool,
    /// push-e2e-v2 (0.46.7): the caps also list `s2` (format-2 blobs).
    pub s2: bool,
    /// The caps list `call-aps` ([`e2e::CAPS_CALL_APS`]): the relay copies a
    /// DM call's `category`, `interruptionLevel` and `sound` into `aps`.
    pub call_aps: bool,
    /// The caps list `call-voip` ([`e2e::CAPS_CALL_VOIP`]): the relay sends a
    /// ring to the phone's PushKit VoIP token.
    pub call_voip: bool,
}

impl GatewayResponse {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// True when this answer says what the relay can do. A 429 or 5xx with
    /// no S0 marker came from something in front of the relay, or says only
    /// that it's busy. Taking its missing caps as "no `s1`" would send the
    /// next push to a keyed phone in the clear.
    pub fn tells_caps(&self) -> bool {
        self.s0 || !(self.status == 429 || self.status >= 500)
    }

    /// The gateway's error code (`error.code`, `error` or `code` in the
    /// JSON body), else `HTTP <status>`.
    pub fn reason(&self) -> String {
        let v: serde_json::Value = serde_json::from_str(&self.body).unwrap_or_default();
        let code = v
            .pointer("/error/code")
            .and_then(|c| c.as_str())
            .or_else(|| v.get("error").and_then(|c| c.as_str()))
            .or_else(|| v.get("code").and_then(|c| c.as_str()));
        match code {
            Some(c) if !c.trim().is_empty() => c.trim().to_string(),
            _ => format!("HTTP {}", self.status),
        }
    }
}

/// The one HTTP call [`K2Cloud`] makes, behind a seam so tests inject
/// a recorder instead of a live socket (no network in tests — the
/// gateway itself is exercised in the k2-connect repo). `Ok` carries any
/// HTTP response (the caller reads the status and the S0 marker); `Err`
/// is a transport failure only.
pub trait DispatchSender: Send + Sync {
    fn post(
        &self,
        url: &str,
        auth: &GatewayAuth,
        body: &serde_json::Value,
    ) -> Result<GatewayResponse, PushError>;

    /// One SEALED dispatch (prd-e2e-push-v1 §4): the same POST with a 10 s
    /// timeout. The caller never retries it and never falls back to the
    /// shared token.
    fn post_sealed(
        &self,
        url: &str,
        auth: &GatewayAuth,
        body: &serde_json::Value,
    ) -> Result<GatewayResponse, PushError> {
        self.post(url, auth, body)
    }

    /// One caps probe ([`e2e::caps_probe_body`]): the same POST with a short
    /// timeout ([`CAPS_PROBE_TIMEOUT`]). Only the relay's caps headers are
    /// read from the answer.
    fn probe(&self, url: &str, auth: &GatewayAuth) -> Result<GatewayResponse, PushError> {
        self.post(url, auth, &e2e::caps_probe_body())
    }
}

/// The timeout of a sealed dispatch call.
pub const SEALED_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The timeout of a caps probe before a DM call's push: the ring waits on
/// it, so it is short.
pub const CAPS_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Production sender: blocking reqwest POST with the chosen bearer (and
/// `X-K2-Subdomain` on the per-daemon path). Mirrors the [`Webhook`]
/// transport idiom (fire-and-forget; no internal retry — the gateway is
/// on the same relay the daemon already depends on).
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpDispatchSender;

impl DispatchSender for HttpDispatchSender {
    fn post(
        &self,
        url: &str,
        auth: &GatewayAuth,
        body: &serde_json::Value,
    ) -> Result<GatewayResponse, PushError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(SEALED_TIMEOUT)
            .redirect(crate::control_hosts::refuse_redirects())
            .build()
            .map_err(|e| PushError::Transport(e.to_string()))?;
        Self::send(client, url, auth, body)
    }

    fn post_sealed(
        &self,
        url: &str,
        auth: &GatewayAuth,
        body: &serde_json::Value,
    ) -> Result<GatewayResponse, PushError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(SEALED_TIMEOUT)
            .redirect(crate::control_hosts::refuse_redirects())
            .build()
            .map_err(|e| PushError::Transport(e.to_string()))?;
        Self::send(client, url, auth, body)
    }

    fn probe(&self, url: &str, auth: &GatewayAuth) -> Result<GatewayResponse, PushError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(CAPS_PROBE_TIMEOUT)
            .redirect(crate::control_hosts::refuse_redirects())
            .build()
            .map_err(|e| PushError::Transport(e.to_string()))?;
        Self::send(client, url, auth, &e2e::caps_probe_body())
    }
}

impl HttpDispatchSender {
    fn send(
        client: reqwest::blocking::Client,
        url: &str,
        auth: &GatewayAuth,
        body: &serde_json::Value,
    ) -> Result<GatewayResponse, PushError> {
        let response = dispatch_urls(url)
            .send(|u| {
                let mut request = client
                    .post(u)
                    .header("Content-Type", "application/json")
                    .header("Authorization", format!("Bearer {}", auth.bearer()))
                    .header("User-Agent", "k2-daemon");
                if let Some(sub) = auth.subdomain_header() {
                    request = request.header("X-K2-Subdomain", sub);
                }
                request.body(body.to_string()).send()
            })
            .map_err(|e| PushError::Transport(e.to_string()))?;
        let status = response.status().as_u16();
        let s0 = response
            .headers()
            .get(S0_MARKER_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case(S0_MARKER_VALUE));
        let s1 = response
            .headers()
            .get(e2e::CAPS_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(e2e::caps_has_s1);
        let s2 = response
            .headers()
            .get(e2e::CAPS_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(e2e::caps_has_s2);
        let call_aps = response
            .headers()
            .get(e2e::CAPS_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(e2e::caps_has_call_aps);
        let call_voip = response
            .headers()
            .get(e2e::CAPS_HEADER)
            .and_then(|v| v.to_str().ok())
            .is_some_and(e2e::caps_has_call_voip);
        let body = response.text().unwrap_or_default();
        Ok(GatewayResponse { call_voip, call_aps, status, body, s0, s1, s2 })
    }
}

/// The gateway a paired daemon uses when nothing overrides it (TP6).
pub const DEFAULT_GATEWAY_URL: &str = crate::hosts::PUSH_GATEWAY_URL;

/// The URLs to send a gateway call for `url` to, in order
/// ([`crate::control_hosts`]): `url` alone, as before, unless it is on
/// [`DEFAULT_GATEWAY_URL`] and the control-host fallback switch is on;
/// then the same path on the gateway's k5 twin follows it, tried only
/// when the default gateway fails to connect. An overridden gateway (env
/// or settings) is used alone. The relay's caps stay keyed by the
/// configured URL: the twin is the same gateway.
pub fn dispatch_urls(url: &str) -> crate::control_hosts::InOrder {
    match url.strip_prefix(DEFAULT_GATEWAY_URL) {
        Some(path) if path.is_empty() || path.starts_with('/') => {
            let bases = crate::control_hosts::in_order(
                DEFAULT_GATEWAY_URL,
                DEFAULT_GATEWAY_URL,
                crate::hosts::PUSH_GATEWAY_FALLBACKS,
            );
            crate::control_hosts::InOrder::new(bases.all().iter().map(|b| format!("{b}{path}")).collect())
        }
        _ => crate::control_hosts::InOrder::new(vec![url.to_string()]),
    }
}

/// Most devices one dispatch call may carry (the gateway's
/// `MAX_DEVICES_PER_DISPATCH`); a larger recipient set is split.
pub const MAX_DEVICES_PER_CALL: usize = 100;

/// Resolved push-gateway configuration. `None` from the resolvers =
/// DORMANT (no URL, or no credential at all).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayConfig {
    /// Gateway base URL (no `/push/dispatch` suffix).
    pub url: String,
    /// The paired tunnel's `(token, subdomain)`, when both are set.
    pub tunnel: Option<(String, String)>,
    /// The legacy shared gateway token, when configured.
    pub shared_token: Option<String>,
    /// The tunnel subdomain stamped into `data.subdomain` (may be set
    /// without a token; empty = none).
    pub subdomain: String,
}

fn non_blank(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

impl GatewayConfig {
    /// Pure resolution (TP6): a paired tunnel (token + subdomain) is
    /// enough — the URL defaults to [`DEFAULT_GATEWAY_URL`]. Without a
    /// tunnel, the URL and the shared token must both be set (today's
    /// dormancy gate). An explicit URL always wins.
    pub fn resolve(
        url: Option<String>,
        shared_token: Option<String>,
        tunnel_token: Option<String>,
        tunnel_subdomain: Option<String>,
    ) -> Option<Self> {
        let subdomain = non_blank(tunnel_subdomain).map(|s| s.to_ascii_lowercase());
        let tunnel = match (non_blank(tunnel_token), subdomain.clone()) {
            (Some(t), Some(s)) => Some((t, s)),
            _ => None,
        };
        let shared_token = non_blank(shared_token);
        let url = match non_blank(url) {
            Some(u) => K2Cloud::normalize_gateway_base(&u),
            None if tunnel.is_some() => DEFAULT_GATEWAY_URL.to_string(),
            None => return None,
        };
        if url.is_empty() || (tunnel.is_none() && shared_token.is_none()) {
            return None;
        }
        Some(Self {
            url,
            tunnel,
            shared_token,
            subdomain: subdomain.unwrap_or_default(),
        })
    }

    /// Resolve from the environment, settings and the tunnel config.
    /// Env wins over settings (the `K2_*`-override house pattern):
    /// [`ENV_GATEWAY_URL`]/[`ENV_GATEWAY_TOKEN`], falling back to the
    /// `pushGatewayUrl`/`pushGatewayToken` app settings; the tunnel
    /// token + subdomain come from `tunnel.json` (or its vault).
    pub fn from_config() -> Option<Self> {
        let settings = crate::app_settings::load();
        let url = std::env::var(ENV_GATEWAY_URL)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or(settings.push_gateway_url);
        let token = std::env::var(ENV_GATEWAY_TOKEN)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or(settings.push_gateway_token);
        let tunnel = crate::tunnel::config::load().unwrap_or_default();
        let mut cfg =
            Self::resolve(url, token, Some(tunnel.token.clone()), Some(tunnel.subdomain.clone()))?;
        // Multi-zone A7: with the names switch on, `X-K2-Subdomain` carries
        // the box's primary name; off, the label as before. The
        // `data.subdomain` stamp keeps the label.
        if let Some((_, sub)) = cfg.tunnel.as_mut() {
            *sub = crate::tunnel::names::identity_header(&tunnel, sub);
        }
        Some(cfg)
    }

    /// prd-e2e-push-v1 §4: sealed pushes may go now. They need the
    /// per-daemon path (the relay refuses them on the shared token), no
    /// fresh refusal of it, and a relay that advertised `s1`.
    pub fn sealed_ready(&self, now: i64) -> bool {
        self.tunnel.is_some()
            && tunnel_rejected_recently(now).is_none()
            && !old_gateway_recently(now)
            && e2e::relay_s1(&self.url)
    }

    /// push-e2e-v2: format-2 blobs may go now (sealed ready, and the relay
    /// also advertised `s2`).
    pub fn sealed_v2_ready(&self, now: i64) -> bool {
        self.sealed_ready(now) && e2e::relay_s2(&self.url)
    }
}

// ── Relay path state (§6.3, k2-connect PR #13 review finding 2) ─────────
//
// Two different refusals of the per-daemon (tunnel-token) auth:
//
// - **Old gateway** (no S0 marker on a 401/403): the relay does not know the
//   per-daemon path. The daemon falls back to the shared token with the
//   small Thread bucket, and tries the tunnel token again after
//   [`TUNNEL_RETRY_SECS`].
// - **Rejected** (an S0-marked 401/403: `subdomain_not_owned`, unknown
//   token, suspended account): the relay knows this daemon and said no.
//   The daemon NEVER falls back (a suspended account must not keep pushing
//   on the shared token), sends nothing, and reports `push: "dormant"` with
//   the reason until a retry after [`TUNNEL_RETRY_SECS`] succeeds.
//
// A 400 never falls back either: the body is wrong, not the auth.

/// How long either refusal holds before the daemon tries the tunnel token
/// again.
pub const TUNNEL_RETRY_SECS: i64 = 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
enum TunnelState {
    /// Never refused, or accepted since.
    Ok,
    /// An old gateway refused it at this time (fall back to shared).
    OldGateway { at: i64 },
    /// An S0 gateway rejected it at this time, with its reason.
    Rejected { at: i64, reason: String },
}

static TUNNEL_STATE: std::sync::Mutex<TunnelState> = std::sync::Mutex::new(TunnelState::Ok);

fn tunnel_state() -> std::sync::MutexGuard<'static, TunnelState> {
    TUNNEL_STATE.lock().unwrap_or_else(|p| p.into_inner())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// An old gateway (no S0 marker) refused the tunnel token at `now`.
pub fn note_old_gateway(now: i64) {
    *tunnel_state() = TunnelState::OldGateway { at: now };
}

/// An S0 gateway rejected the tunnel token at `now` (marked 401/403).
pub fn note_tunnel_rejected(now: i64, reason: &str) {
    *tunnel_state() = TunnelState::Rejected { at: now, reason: reason.to_string() };
}

/// The gateway accepted the tunnel token: forget any refusal.
pub fn note_tunnel_accepted() {
    *tunnel_state() = TunnelState::Ok;
}

/// True while an old-gateway refusal is younger than [`TUNNEL_RETRY_SECS`].
pub fn old_gateway_recently(now: i64) -> bool {
    matches!(*tunnel_state(), TunnelState::OldGateway { at } if now - at < TUNNEL_RETRY_SECS)
}

/// The reason of an S0 rejection younger than [`TUNNEL_RETRY_SECS`].
pub fn tunnel_rejected_recently(now: i64) -> Option<String> {
    match &*tunnel_state() {
        TunnelState::Rejected { at, reason } if now - at < TUNNEL_RETRY_SECS => Some(reason.clone()),
        _ => None,
    }
}

/// Test-only: reset the process-wide relay state.
#[cfg(any(test, feature = "test-util"))]
pub fn reset_relay_state_for_test() {
    note_tunnel_accepted();
}

/// Test-only: serialize the tests that drive the per-daemon relay path
/// (its refusal state is process-wide). Resets the state on entry.
#[cfg(test)]
pub(crate) fn relay_state_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let g = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    reset_relay_state_for_test();
    g
}

/// The `push` field of `GET /cli/notify/prefs` (§5.6, TP25).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushStatus {
    /// Pushes leave this daemon.
    Ready,
    /// Nothing is sent: no gateway, no credential, or the gateway rejected
    /// this daemon (`reason`).
    Dormant { reason: Option<String> },
    /// Air-gap is on: no push of any kind (TP5).
    Airgap,
}

impl PushStatus {
    pub fn as_wire(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Dormant { .. } => "dormant",
            Self::Airgap => "airgap",
        }
    }

    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Dormant { reason } => reason.as_deref(),
            _ => None,
        }
    }

    /// Pure: from the resolved config, the air-gap flag and the clock.
    pub fn of(cfg: Option<&GatewayConfig>, airgap: bool, now: i64) -> Self {
        if airgap {
            return Self::Airgap;
        }
        let Some(cfg) = cfg else {
            return Self::Dormant { reason: Some("no push gateway: pair a tunnel".into()) };
        };
        if cfg.tunnel.is_some() {
            if let Some(reason) = tunnel_rejected_recently(now) {
                return Self::Dormant { reason: Some(format!("the push gateway refused this server: {reason}")) };
            }
        }
        Self::Ready
    }
}

/// Which relay budget this daemon is on (§6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayPath {
    /// Per-daemon auth: the relay's per-subdomain windows.
    PerDaemon,
    /// The shared token: the fleet's one global window of 60 an hour,
    /// so the daemon's Thread bucket drops to
    /// [`budget::THREAD_PER_HOUR_SHARED`].
    Shared,
}

impl RelayPath {
    pub fn of(cfg: &GatewayConfig, now: i64) -> Self {
        if cfg.tunnel.is_some() && !old_gateway_recently(now) {
            Self::PerDaemon
        } else {
            Self::Shared
        }
    }

    /// The Thread bucket size on this path (per hour).
    pub fn thread_per_hour(self) -> usize {
        match self {
            Self::PerDaemon => budget::THREAD_PER_HOUR,
            Self::Shared => budget::THREAD_PER_HOUR_SHARED,
        }
    }
}

/// Companion C4 mobile push adapter — the module's reserved cloud
/// seam, filled (naming: k2, not k2so). `send` reads the daemon-held
/// device registry ([`crate::push_devices`]) and POSTs
/// `{devices:[{platform,token}], payload:{title, body, data, sound,
/// threadId?, collapseId?}}` to `<gateway>/push/dispatch`; the stateless
/// relay gateway fans out to APNs/FCM. Tokens the response marks
/// `dead:true` are pruned from the registry (aggressive dead-token
/// hygiene, §4.5).
///
/// Auth (TP1): the per-daemon tunnel token first; when the gateway
/// refuses it (403/401/400 — a relay without S0), the same body goes
/// again with the shared token, and the refusal is remembered for
/// [`TUNNEL_RETRY_SECS`].
pub struct K2Cloud {
    config: GatewayConfig,
    sender: std::sync::Arc<dyn DispatchSender>,
}

/// One person's devices split into lanes (prd-e2e-push-v1 §4).
#[derive(Debug, Default)]
pub struct LanePlan<'a> {
    /// Today's path, unchanged.
    pub legacy: Vec<&'a crate::push_devices::PushDevice>,
    /// Sealed, each with its active key.
    pub sealed: Vec<SealedDevice<'a>>,
    /// No content: "K2 / New message", or a badge with no chat ids.
    pub generic: Vec<&'a crate::push_devices::PushDevice>,
}

/// One device on the sealed lane.
#[derive(Debug, Clone)]
pub struct SealedDevice<'a> {
    pub device: &'a crate::push_devices::PushDevice,
    /// Its active key.
    pub key: crate::push_device_keys::StoredKey,
    /// The blob format it gets (2 only for a `v: 2` phone on an `s2`
    /// relay).
    pub format: seal::Format,
    /// If the relay answers 400 to the sealed send (a stale stored `s1`),
    /// this push may go on without content, so the phone still hears
    /// something: `sealed-when-supported` or a `sealed` override. Never
    /// under `sealed-only`.
    pub contentless_on_400: bool,
}

/// Why one device's sealed push was skipped (logged by class only).
#[derive(Debug)]
enum SealFailure {
    Counter,
    Kind,
    Seal(seal::SealError),
}

impl SealFailure {
    fn class(&self) -> &'static str {
        match self {
            Self::Counter => "counter",
            Self::Kind => "kind",
            Self::Seal(seal::SealError::TooLarge { .. }) => "too_large",
            Self::Seal(seal::SealError::BadKey(_)) => "bad_key",
            Self::Seal(_) => "seal",
        }
    }
}

/// `true` the first time a device id is seen here (log-once per device).
fn note_skip_once(device_id: &str) -> bool {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
    let mut g = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(Default::default).insert(device_id.to_string())
}

fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The exact env/settings keys [`GatewayConfig::from_config`] reads.
pub const ENV_GATEWAY_URL: &str = "K2_PUSH_GATEWAY_URL";
pub const ENV_GATEWAY_TOKEN: &str = "K2_PUSH_GATEWAY_TOKEN";

impl K2Cloud {
    /// Normalize a gateway base URL so `send` can always append
    /// `/push/dispatch` once.
    ///
    /// Accepts either form that ships in the wild:
    /// - base: `https://push.k2.dev` (docs / `from_parts` tests)
    /// - full dispatch: `https://push.k2.dev/push/dispatch` (some
    ///   app/settings writers store the full path)
    ///
    /// Without this strip, a full-path setting becomes
    /// `…/push/dispatch/push/dispatch` → gateway 404, so feedback +
    /// project-chat pushes silently fail while a hand-crafted POST to
    /// the correct URL still works.
    pub fn normalize_gateway_base(url: &str) -> String {
        let mut u = url.trim().trim_end_matches('/').to_string();
        // Case-insensitive path suffix (env/settings may vary casing).
        let lower = u.to_ascii_lowercase();
        if let Some(stripped) = lower.strip_suffix("/push/dispatch") {
            let keep = stripped.len();
            u.truncate(keep);
            u = u.trim_end_matches('/').to_string();
        }
        u
    }

    /// Shared-token-only construction from resolved parts. `None` unless
    /// BOTH the gateway URL and the gateway token are present and
    /// non-blank — the legacy dormancy gate, kept pure so it's directly
    /// testable.
    pub fn from_parts(url: Option<String>, token: Option<String>) -> Option<Self> {
        GatewayConfig::resolve(url, token, None, None).map(|c| Self::with_config(c, std::sync::Arc::new(HttpDispatchSender)))
    }

    /// Resolve config (env, settings, tunnel) and construct, or `None` =
    /// DORMANT.
    pub fn from_config() -> Option<Self> {
        GatewayConfig::from_config().map(|c| Self::with_config(c, std::sync::Arc::new(HttpDispatchSender)))
    }

    /// Construct from a resolved config with an injected transport.
    pub fn with_config(config: GatewayConfig, sender: std::sync::Arc<dyn DispatchSender>) -> Self {
        Self { config, sender }
    }

    /// Multi-zone A7: a full name refused with a 403
    /// [`crate::tunnel::names::ZONE_NOT_OWNED`] (its zone is no longer this
    /// box's) goes again ONCE with the bare label, the same token, and the
    /// names list is refreshed. The bare label always passes for the box's
    /// own token. Never on `subdomain_not_owned`, never when the label went
    /// out already, never twice.
    fn zone_retry(&self, auth: &GatewayAuth, resp: &GatewayResponse) -> Option<GatewayAuth> {
        let GatewayAuth::Tunnel { token, subdomain } = auth else { return None };
        let label = self.config.subdomain.as_str();
        if resp.status != 403 || resp.reason() != crate::tunnel::names::ZONE_NOT_OWNED || label.is_empty() || subdomain == label {
            return None;
        }
        crate::tunnel::names::zone_not_owned("push gateway");
        Some(GatewayAuth::Tunnel { token: token.clone(), subdomain: label.to_string() })
    }

    /// Test seam: the shared-token adapter with an injected transport.
    pub fn with_sender(
        gateway_url: &str,
        gateway_token: &str,
        sender: std::sync::Arc<dyn DispatchSender>,
    ) -> Self {
        Self::with_config(
            GatewayConfig {
                url: Self::normalize_gateway_base(gateway_url),
                tunnel: None,
                shared_token: Some(gateway_token.to_string()),
                subdomain: String::new(),
            },
            sender,
        )
    }

    pub fn config(&self) -> &GatewayConfig {
        &self.config
    }

    /// The `payload` object for ONE recipient person. Mobile kinds carry
    /// `sound`, the server stamp and the person's `badgeKey` (TP29: whose
    /// push it is, 0.46.1: never their name); a Thread push also carries
    /// `threadId` + `collapseId` (§7). No `aps.badge`, ever (TP27).
    pub fn payload(event: &PushEvent, stamp: &PushStamp, badge_key: &str) -> serde_json::Value {
        Self::payload_with(event, stamp, badge_key, false)
    }

    /// [`Self::payload`], plus a DM call's [`PushEvent::aps_hints`] when the
    /// relay listed `call-aps` (`call_aps`); an older relay refuses them.
    pub fn payload_with(event: &PushEvent, stamp: &PushStamp, badge_key: &str, call_aps: bool) -> serde_json::Value {
        let mut data = event.data();
        if event.is_mobile() {
            if !badge_key.is_empty() {
                data.insert("badgeKey", badge_key.to_string());
            }
            if !stamp.subdomain.is_empty() {
                data.insert("subdomain", stamp.subdomain.clone());
            }
            if !stamp.instance_id.is_empty() {
                data.insert("instanceId", stamp.instance_id.clone());
            }
        }
        if let PushEvent::Badge(b) = event {
            // Silent (thread-read-v1): no title, body or sound; the relay
            // sends it as a background push and collapses on `badgeKey`.
            // push-content-available-v1: plus `stale` (ids + seqs only).
            if !b.stale.is_empty() {
                data.insert("stale", b.stale.wire());
                if b.stale.more {
                    data.insert("staleMore", "1");
                }
            }
            // push-read-hints-v1: plus `read` (ids + seqs only).
            if !b.read.is_empty() {
                data.insert("read", b.read.wire());
            }
            if b.read.more {
                data.insert("readMore", "1");
            }
            return serde_json::json!({ "data": data });
        }
        let mut payload = serde_json::json!({
            "title": event.title(),
            "body": event.body(),
            "data": data,
        });
        if event.is_mobile() && !event.is_silent_alert() {
            payload["sound"] = serde_json::json!(PUSH_SOUND_DEFAULT);
        }
        if let Some(t) = event.thread_id() {
            payload["threadId"] = serde_json::json!(t);
        }
        if let Some(c) = event.collapse_id() {
            payload["collapseId"] = serde_json::json!(c);
        }
        if call_aps {
            event.add_aps_hints(&mut payload);
        }
        payload
    }

    /// One dispatch body: these devices + the payload. `voip` (only ever
    /// [`Self::voip_lane`]) adds each `apns` device's `voipToken`.
    fn dispatch_body(
        devices: &[crate::push_devices::PushDevice],
        payload: &serde_json::Value,
        voip: bool,
    ) -> serde_json::Value {
        serde_json::json!({
            "devices": devices
                .iter()
                .map(|d| {
                    let mut v = serde_json::json!({ "platform": d.platform, "token": d.token });
                    if let Some(t) = Self::voip_token_of(voip, d) {
                        v["voipToken"] = serde_json::json!(t);
                    }
                    v
                })
                .collect::<Vec<_>>(),
            "payload": payload,
        })
    }

    /// The VoIP lane (0.46.17, K2 Companion's CallKit ring) may carry this
    /// push: a DM call's ring ([`PushEvent::is_voip_ring`]) AND a relay
    /// that sends VoIP pushes (`call_voip` = [`e2e::relay_call_voip`]: the
    /// relay listed `call-voip`, plus `call-aps`, whose clear `category` /
    /// `interruptionLevel` are how it tells a sealed ring from anything
    /// else; it refuses a `voipToken` on a push that isn't one). `call-aps`
    /// alone never opens it: those relays send no VoIP push. Every other
    /// push carries no `voipToken` at all.
    pub fn voip_lane(event: &PushEvent, call_voip: bool) -> bool {
        event.is_voip_ring() && call_voip
    }

    /// The `voipToken` one device's entry carries: its stored VoIP token,
    /// on an `apns` device, on the VoIP lane only.
    fn voip_token_of(voip: bool, d: &crate::push_devices::PushDevice) -> Option<&str> {
        if voip && d.platform == "apns" {
            d.voip_token.as_deref()
        } else {
            None
        }
    }

    /// POST one body (TP1, PR #13 review finding 2).
    ///
    /// With a paired tunnel the per-daemon path goes first:
    /// - 2xx → done (any earlier refusal is forgotten);
    /// - an S0-MARKED 401/403 (`subdomain_not_owned`, unknown token,
    ///   suspended) → logged, `push` turns dormant with the reason, and
    ///   NOTHING is sent — never the shared token;
    /// - an UNMARKED 401/403 → an old gateway: fall back to the shared
    ///   token (when configured) and use it for [`TUNNEL_RETRY_SECS`];
    /// - a 400 → never falls back (the body is wrong, not the auth);
    /// - anything else (429, 5xx) → an error, no fallback.
    ///
    /// While an S0 rejection is fresh, the per-daemon path is not retried
    /// and nothing is sent. Without a tunnel the shared token is the only
    /// path.
    fn post_with_fallback(
        &self,
        url: &str,
        body: &serde_json::Value,
        out: &mut attempts::RelayOutcome,
    ) -> Result<serde_json::Value, PushError> {
        let now = unix_now();
        let shared = self.config.shared_token.as_ref().map(|t| GatewayAuth::Shared { token: t.clone() });
        if let Some((token, subdomain)) = self.config.tunnel.as_ref() {
            if let Some(reason) = tunnel_rejected_recently(now) {
                out.not_sent("rejected_recently");
                return Err(PushError::BadConfig(format!(
                    "push gateway rejected this server ({reason}); not sending"
                )));
            }
            if !old_gateway_recently(now) || shared.is_none() {
                let auth = GatewayAuth::Tunnel { token: token.clone(), subdomain: subdomain.clone() };
                let mut resp = self.sender.post(url, &auth, body).inspect_err(|e| out.observe_err("s0", e))?;
                out.observe("s0", &resp);
                if let Some(bare) = self.zone_retry(&auth, &resp) {
                    resp = self.sender.post(url, &bare, body).inspect_err(|e| out.observe_err("s0", e))?;
                    out.observe("s0", &resp);
                }
                // prd-e2e-push-v1: learn the relay's `s1` capability from
                // its per-daemon responses (a rollback clears it).
                if resp.tells_caps() {
                    e2e::note_relay_caps_full(&self.config.url, e2e::RelayCaps { s1: resp.s1, s2: resp.s2, call_aps: resp.call_aps, call_voip: resp.call_voip });
                }
                if resp.is_success() {
                    note_tunnel_accepted();
                    return Ok(serde_json::from_str(&resp.body).unwrap_or(serde_json::Value::Null));
                }
                let refused = matches!(resp.status, 401 | 403);
                if refused && resp.s0 {
                    let reason = resp.reason();
                    note_tunnel_rejected(now, &reason);
                    crate::log_debug!("[push] gateway rejected this server (HTTP {}, {reason}); push is dormant", resp.status);
                    return Err(PushError::Remote { status: resp.status, body: resp.body });
                }
                if !refused || shared.is_none() {
                    if refused {
                        note_old_gateway(now);
                    }
                    return Err(PushError::Remote { status: resp.status, body: resp.body });
                }
                note_old_gateway(now);
                crate::log_debug!(
                    "[push] gateway has no per-daemon path (HTTP {}, no S0 marker); using the shared token",
                    resp.status
                );
            }
        }
        let Some(auth) = shared else {
            out.not_sent("no_credential");
            return Err(PushError::BadConfig("no push gateway credential".into()));
        };
        let resp = self.sender.post(url, &auth, body).inspect_err(|e| out.observe_err("shared", e))?;
        out.observe("shared", &resp);
        if resp.is_success() {
            Ok(serde_json::from_str(&resp.body).unwrap_or(serde_json::Value::Null))
        } else {
            Err(PushError::Remote { status: resp.status, body: resp.body })
        }
    }

    /// Split one person's devices by payload variant: a push with a
    /// message preview goes as is to devices with `previews` on, and
    /// [`PushEvent::without_preview`] (the generic body) to the rest. A
    /// push without a preview is one group. Empty groups are left out, so
    /// the number of groups is the number of gateway calls (per
    /// [`MAX_DEVICES_PER_CALL`] devices) the dispatch makes.
    pub fn payload_groups<'a>(
        event: &PushEvent,
        devices: &'a [crate::push_devices::PushDevice],
    ) -> Vec<(PushEvent, Vec<&'a crate::push_devices::PushDevice>)> {
        // push-read-hints-v1: on this path `read` is in the clear, and only
        // iOS clears notifications from it, so Google is never shown it.
        if event.has_read_hint() {
            let (apns, other): (Vec<_>, Vec<_>) = devices.iter().partition(|d| d.platform == "apns");
            let mut out = Vec::new();
            if !apns.is_empty() {
                out.push((event.clone(), apns));
            }
            if !other.is_empty() {
                out.push((event.without_read(), other));
            }
            return out;
        }
        if !event.has_preview() {
            return if devices.is_empty() { Vec::new() } else { vec![(event.clone(), devices.iter().collect())] };
        }
        let (on, off): (Vec<_>, Vec<_>) = devices.iter().partition(|d| d.previews);
        let mut out = Vec::new();
        if !on.is_empty() {
            out.push((event.clone(), on));
        }
        if !off.is_empty() {
            out.push((event.without_preview(), off));
        }
        out
    }

    /// Send `event` to ONE person's devices (`badge_key` = that person's
    /// [`badge_key`], stamped into `data`, TP29). The daemon resolved them (Thread
    /// recipients, or bell-filtered ticket/project targets). One call per
    /// payload variant ([`Self::payload_groups`]: a Thread preview to
    /// devices with previews on, the generic body to the rest) and per
    /// [`MAX_DEVICES_PER_CALL`] devices; dead tokens are pruned.
    ///
    /// prd-e2e-push-v1 (0.46.3): the devices are first split into lanes
    /// ([`Self::plan_lanes`], with the server's `pushE2E`): today's path
    /// (unchanged, byte for byte), sealed, and `sealed-only` generic.
    pub fn dispatch(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[crate::push_devices::PushDevice],
    ) -> Result<(), PushError> {
        self.dispatch_in_mode(event, badge_key, devices, e2e::server_mode())
    }

    /// [`Self::dispatch`] after the send-time re-check (0.46.9,
    /// [`crate::push_devices::recheck_for_send`]): `devices` was read a
    /// moment ago, and a row may have gone since (the session reaper, an
    /// APNs 410 prune, the phone turning push off). Each skipped device gets
    /// one attempt record (`error=skipped:gone` or
    /// `skipped:no_live_login`, `path=none`). Every daemon send path and
    /// [`PushTarget::send`] go through here.
    pub fn dispatch_rechecked(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[crate::push_devices::PushDevice],
    ) -> Result<(), PushError> {
        let (send, skipped) = crate::push_devices::recheck_for_send(devices);
        for (d, why) in &skipped {
            attempts::record_recheck_skip(event, &d.device_id, why.as_wire());
        }
        self.dispatch(event, badge_key, &send)
    }

    /// [`Self::dispatch`] with the server mode given.
    pub fn dispatch_in_mode(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[crate::push_devices::PushDevice],
        mode: e2e::PushE2eMode,
    ) -> Result<(), PushError> {
        let now = unix_now();
        // K5 (0.46.7): one push per phone. Two rows of this person that
        // share a vendor token (an old id the phone dropped) reach the same
        // phone; only the most recently seen one is sent to.
        let devices = &crate::push_devices::dedupe_by_token(devices);
        if !devices.is_empty() {
            self.ensure_call_caps(event, now);
        }
        let plan = Self::plan_lanes(Some(&self.config), event, devices, mode, now);
        let mut result = Ok(());
        if !plan.legacy.is_empty() {
            // Today's path, unchanged.
            let legacy: Vec<_> = plan.legacy.iter().map(|d| (*d).clone()).collect();
            result = self.dispatch_legacy(event, badge_key, &legacy);
        }
        if !plan.generic.is_empty() {
            let r = self.dispatch_generic(event, badge_key, &plan.generic);
            if result.is_ok() {
                result = r;
            }
        }
        if !plan.sealed.is_empty() {
            let r = self.dispatch_sealed(event, badge_key, &plan.sealed, now);
            if result.is_ok() {
                result = r;
            }
        }
        result
    }

    /// Before a DM call's push: make sure the relay's caps were heard this
    /// run. `call-aps` and `call-voip` live in memory only, so after a
    /// restart (or an upgrade) the first ring would otherwise go without its
    /// clear `category`, `interruptionLevel` and `sound` (and without the
    /// phone's VoIP token). When nothing was heard
    /// yet, one probe ([`e2e::caps_probe_body`], a dispatch with no devices,
    /// [`CAPS_PROBE_TIMEOUT`]) asks the relay; its answer is cached like any
    /// other. A probe that gets no answer from the relay itself is not
    /// repeated for [`e2e::CAPS_PROBE_RETRY`], and the push goes anyway.
    /// Per-daemon path only (only it carries caps); never while an S0
    /// rejection is fresh.
    fn ensure_call_caps(&self, event: &PushEvent, now: i64) {
        if !matches!(event, PushEvent::Call(_)) || e2e::relay_caps_heard(&self.config.url) {
            return;
        }
        let Some((token, subdomain)) = self.config.tunnel.as_ref() else {
            return;
        };
        if tunnel_rejected_recently(now).is_some() || !e2e::take_caps_probe(&self.config.url) {
            return;
        }
        let auth = GatewayAuth::Tunnel { token: token.clone(), subdomain: subdomain.clone() };
        let url = format!("{}/push/dispatch", self.config.url);
        match self.sender.probe(&url, &auth) {
            // Only the relay's own (S0-marked) answer says what it can do.
            Ok(resp) if resp.s0 => {
                e2e::note_relay_caps_full(&self.config.url, e2e::RelayCaps { s1: resp.s1, s2: resp.s2, call_aps: resp.call_aps, call_voip: resp.call_voip });
            }
            Ok(resp) => crate::log_debug!("[push] caps probe: no relay answer (HTTP {})", resp.status),
            Err(e) => crate::log_debug!("[push] caps probe failed: {e}"),
        }
    }

    /// Today's path (0.46.3-r3), unchanged: one call per payload variant.
    fn dispatch_legacy(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[crate::push_devices::PushDevice],
    ) -> Result<(), PushError> {
        for (variant, group) in Self::payload_groups(event, devices) {
            let group: Vec<_> = group.into_iter().cloned().collect();
            self.dispatch_one(&variant, badge_key, &group)?;
        }
        Ok(())
    }

    /// Split one person's devices into lanes (prd-e2e-push-v1 §4). Kinds
    /// the sealed path doesn't handle (the desktop-era events) are all
    /// today's path.
    pub fn plan_lanes<'a>(
        config: Option<&GatewayConfig>,
        event: &PushEvent,
        devices: &'a [crate::push_devices::PushDevice],
        mode: e2e::PushE2eMode,
        now: i64,
    ) -> LanePlan<'a> {
        if !e2e::is_sealable(event) {
            return LanePlan { legacy: devices.iter().collect(), ..Default::default() };
        }
        let mut plan = Self::plan_device_lanes(config, devices, mode, now);
        // prd-home-chat-pushes-v1 D5, HC-8: person-to-person text and names
        // never ride the clear path. A phone with E2E off or no key gets the
        // generic `K2` / `New message`, never today's payload.
        if matches!(event, PushEvent::HomeChat(_)) {
            let legacy = std::mem::take(&mut plan.legacy);
            plan.generic.extend(legacy);
        }
        plan
    }

    /// [`Self::plan_lanes`] for a sealable kind.
    pub fn plan_device_lanes<'a>(
        config: Option<&GatewayConfig>,
        devices: &'a [crate::push_devices::PushDevice],
        mode: e2e::PushE2eMode,
        now: i64,
    ) -> LanePlan<'a> {
        let mut plan = LanePlan::default();
        if devices.is_empty() {
            return plan;
        }
        let ids: Vec<&str> = devices.iter().map(|d| d.device_id.as_str()).collect();
        let states = match crate::push_device_keys::states(&ids) {
            Ok(s) => s,
            Err(e) => {
                // We can't tell which phones hold a key or what they chose,
                // so nothing with content goes: this one push is generic.
                crate::log_debug!("[push] e2e state read failed: {e}");
                plan.generic = devices.iter().collect();
                return plan;
            }
        };
        let sealed_ok = config.is_some_and(|c| c.sealed_ready(now));
        let v2_ok = config.is_some_and(|c| c.sealed_v2_ready(now));
        for d in devices {
            let st = states.get(&d.device_id).cloned().unwrap_or_default();
            let eff = e2e::effective(mode, st.override_);
            let key = st.key.filter(|k| k.is_active(now));
            match e2e::lane(eff, key.is_some(), sealed_ok) {
                e2e::Lane::Legacy => plan.legacy.push(d),
                e2e::Lane::Generic => plan.generic.push(d),
                e2e::Lane::Sealed => plan.sealed.push(SealedDevice {
                    device: d,
                    format: key.as_ref().map_or(seal::Format::V1, |k| k.format(v2_ok)),
                    key: key.expect("sealed lane has a key"),
                    contentless_on_400: eff == e2e::Effective::Sealed,
                }),
            }
        }
        plan
    }

    /// No content: "K2 / New message", or a badge with no chat ids. For
    /// phones without a key under `sealed-only`, and for a sealed send the
    /// relay answered 400.
    fn dispatch_generic(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[&crate::push_devices::PushDevice],
    ) -> Result<(), PushError> {
        let stamp = PushStamp { subdomain: self.config.subdomain.clone(), instance_id: instance_id() };
        let call_aps = e2e::relay_call_aps(&self.config.url);
        let payload = e2e::generic_payload_with(event, &stamp, badge_key, call_aps);
        let voip = Self::voip_lane(event, e2e::relay_call_voip(&self.config.url));
        let url = format!("{}/push/dispatch", self.config.url);
        let devices: Vec<_> = devices.iter().map(|d| (*d).clone()).collect();
        for chunk in devices.chunks(MAX_DEVICES_PER_CALL) {
            let body = Self::dispatch_body(chunk, &payload, voip);
            let response = self.post_observed(event, attempts::Lane::Generic, chunk, &payload, &url, &body)?;
            Self::prune_dead(&response);
        }
        Ok(())
    }

    /// The sealed lane (prd-e2e-push-v1 §4, §5): one blob per device, all of
    /// a person's keyed devices in one relay call (per
    /// [`MAX_DEVICES_PER_CALL`]). Per-daemon auth only, a 10 s timeout, no
    /// retry, no shared-token fallback; errors carry the class only.
    fn dispatch_sealed(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[SealedDevice<'_>],
        now: i64,
    ) -> Result<(), PushError> {
        let kind = if matches!(event, PushEvent::Badge(_)) { seal::SealKind::Nudge } else { seal::SealKind::Alert };
        let stamp = PushStamp { subdomain: self.config.subdomain.clone(), instance_id: instance_id() };
        let now_ms = unix_now_ms();
        let call_aps = e2e::relay_call_aps(&self.config.url);
        let voip = Self::voip_lane(event, e2e::relay_call_voip(&self.config.url));
        let mut sealed: Vec<(e2e::SealedEntry, &SealedDevice<'_>)> = Vec::with_capacity(devices.len());
        for sd in devices {
            let d = sd.device;
            match Self::seal_for(event, kind, Self::seal_format(event, sd.format), d, &sd.key, &stamp, badge_key, now, now_ms) {
                Ok(e2e) => sealed.push((
                    e2e::SealedEntry {
                        platform: d.platform.clone(),
                        token: d.token.clone(),
                        e2e,
                        voip_token: Self::voip_token_of(voip, d).map(str::to_string),
                    },
                    sd,
                )),
                // A nudge that can't fit (a very long server name): skipped,
                // logged once per device so it shows.
                Err(SealFailure::Seal(seal::SealError::TooLarge { len, max })) if kind == seal::SealKind::Nudge => {
                    attempts::record_skip(event, &d.device_id, &sd.key.key_id, "too_large");
                    if note_skip_once(&d.device_id) {
                        crate::log_debug!(
                            "[push] sealed nudge skipped for device {}: plaintext {len} > {max} bytes (server name too long)",
                            d.device_id
                        );
                    }
                }
                // Never a plaintext fallback for a keyed phone; the class only.
                Err(e) => {
                    attempts::record_skip(event, &d.device_id, &sd.key.key_id, e.class());
                    crate::log_debug!("[push] sealed push skipped for one device: {}", e.class())
                }
            }
        }
        let url = format!("{}/push/dispatch", self.config.url);
        let mut result = Ok(());
        // push-e2e-v2: one relay call carries one format (the relay checks
        // every blob's length against the call's `v`).
        let mut by_format: std::collections::BTreeMap<seal::Format, Vec<(e2e::SealedEntry, &SealedDevice<'_>)>> =
            Default::default();
        for (e, sd) in sealed {
            by_format.entry(Self::seal_format(event, sd.format)).or_default().push((e, sd));
        }
        for (format, chunk) in by_format.iter().flat_map(|(f, all)| all.chunks(MAX_DEVICES_PER_CALL).map(move |c| (*f, c))) {
            let entries: Vec<e2e::SealedEntry> = chunk.iter().map(|(e, _)| e.clone()).collect();
            let mut body = e2e::sealed_dispatch_body_in(kind, format, &entries);
            // A DM call's ring sounds even if the seal can't be opened, once
            // the relay said it copies these (`call-aps`).
            if call_aps {
                event.add_aps_hints(&mut body["payload"]);
            }
            let started = std::time::Instant::now();
            let mut out = attempts::RelayOutcome::default();
            let sent = self.post_sealed(&url, &body, now, &mut out);
            let who: Vec<attempts::DeviceAttempt<'_>> = chunk
                .iter()
                .map(|(e, sd)| attempts::DeviceAttempt {
                    device_id: &sd.device.device_id,
                    token: &e.token,
                    bytes: e.e2e.len(),
                    key_id: Some(&sd.key.key_id),
                })
                .collect();
            attempts::record_call(event, attempts::Lane::Sealed, &who, &out, sent.as_ref().ok(), started.elapsed());
            match sent {
                Ok(response) => Self::prune_dead(&response),
                // What was going to be sealed never goes in the clear, whatever
                // the relay said.
                //
                // A 400 is the relay not taking the sealed form (a stale
                // stored `s1` after a relay rollback; the refusal already
                // cleared it). No sealed retry can work, so under
                // `sealed-when-supported` (or a `sealed` override) this push
                // goes without content; under `sealed-only`, not at all.
                Err(PushError::Remote { status: 400, body: reason }) => {
                    let contentless: Vec<&crate::push_devices::PushDevice> =
                        chunk.iter().filter(|(_, sd)| sd.contentless_on_400).map(|(_, sd)| sd.device).collect();
                    let dropped = chunk.len() - contentless.len();
                    crate::log_debug!(
                        "[push] sealed send refused (HTTP 400, {reason}); {} device(s) get a push with no content, {dropped} (sealed-only) get nothing",
                        contentless.len()
                    );
                    if !contentless.is_empty() {
                        if let Err(e) = self.dispatch_generic(event, badge_key, &contentless) {
                            if result.is_ok() {
                                result = Err(e);
                            }
                        }
                    }
                    if dropped > 0 && result.is_ok() {
                        result = Err(PushError::Remote { status: 400, body: reason });
                    }
                }
                // Anything else is dropped. A 429 means the relay's hourly
                // window for sealed alerts is full, so retrying within
                // seconds can't help, but nudges have their own, larger
                // window: a sealed one still sets the phone's badge. The
                // caller hears the alert's error either way.
                Err(PushError::Remote { status, body: reason }) => {
                    crate::log_debug!("[push] sealed send refused (HTTP {status}, {reason}); dropped, nothing in the clear");
                    if status == 429 {
                        if let Some(nudge) = event.totals_nudge() {
                            let keyed: Vec<SealedDevice<'_>> = chunk.iter().map(|(_, sd)| (*sd).clone()).collect();
                            if let Err(e) = self.dispatch_sealed(&nudge, badge_key, &keyed, now) {
                                crate::log_debug!("[push] nudge after a 429 dropped too: {e}");
                            }
                        }
                    }
                    if result.is_ok() {
                        result = Err(PushError::Remote { status, body: reason });
                    }
                }
                Err(e) => {
                    if result.is_ok() {
                        result = Err(e);
                    }
                }
            }
        }
        result
    }

    /// Build, fit, pad and seal one device's plaintext.
    #[allow(clippy::too_many_arguments)]
    fn seal_for(
        event: &PushEvent,
        kind: seal::SealKind,
        format: seal::Format,
        device: &crate::push_devices::PushDevice,
        key: &crate::push_device_keys::StoredKey,
        stamp: &PushStamp,
        badge_key: &str,
        now: i64,
        now_ms: i64,
    ) -> Result<String, SealFailure> {
        let ctr = crate::push_device_keys::take_ctr(&device.device_id, now_ms).map_err(|_| SealFailure::Counter)?;
        let ctx = e2e::SealCtx { kid: key.key_id.clone(), ctr, ts: now, stamp: stamp.clone(), badge_key: badge_key.to_string() };
        let json = match event {
            PushEvent::Badge(b) => e2e::fit_nudge_in(&e2e::nudge_plaintext_in(b, &ctx, format), format),
            _ => {
                // The device's own previews choice decides the lock screen
                // text; names and ids always ride inside the blob.
                let shown = if device.previews { event.clone() } else { event.without_preview() };
                let v = e2e::alert_plaintext(&shown, &ctx).ok_or(SealFailure::Kind)?;
                e2e::fit_alert_in(&v, format)
            }
        }
        .map_err(SealFailure::Seal)?;
        seal::seal_in(kind, format, &key.public_key, &key.psk, &json).map_err(SealFailure::Seal)
    }

    /// The format a device's push is sealed in. A DM call is ALWAYS format 1:
    /// a format-2 alert body is already 4072 bytes, and the call's clear
    /// `aps` fields would take it past APNs' 4096. Every phone reads format 1.
    pub fn seal_format(event: &PushEvent, device_format: seal::Format) -> seal::Format {
        if matches!(event, PushEvent::Call(_)) {
            seal::Format::V1
        } else {
            device_format
        }
    }

    /// POST one sealed body: per-daemon auth, 10 s timeout, never retried,
    /// never the shared token. The relay capability is learned from the
    /// response. An error carries the status and the relay's error code
    /// only (V37: `results[].error` can hold a device URL).
    fn post_sealed(
        &self,
        url: &str,
        body: &serde_json::Value,
        now: i64,
        out: &mut attempts::RelayOutcome,
    ) -> Result<serde_json::Value, PushError> {
        let Some((token, subdomain)) = self.config.tunnel.as_ref() else {
            out.not_sent("no_tunnel");
            return Err(PushError::BadConfig("sealed pushes need the per-daemon relay path".into()));
        };
        let auth = GatewayAuth::Tunnel { token: token.clone(), subdomain: subdomain.clone() };
        let mut resp = self.sender.post_sealed(url, &auth, body).inspect_err(|e| out.observe_err("s1", e))?;
        out.observe("s1", &resp);
        if let Some(bare) = self.zone_retry(&auth, &resp) {
            resp = self.sender.post_sealed(url, &bare, body).inspect_err(|e| out.observe_err("s1", e))?;
            out.observe("s1", &resp);
        }
        if resp.tells_caps() {
            e2e::note_relay_caps_full(&self.config.url, e2e::RelayCaps { s1: resp.s1, s2: resp.s2, call_aps: resp.call_aps, call_voip: resp.call_voip });
        }
        if resp.is_success() {
            note_tunnel_accepted();
            return Ok(serde_json::from_str(&resp.body).unwrap_or(serde_json::Value::Null));
        }
        let reason = resp.reason();
        if matches!(resp.status, 401 | 403) && resp.s0 {
            note_tunnel_rejected(now, &reason);
        }
        Err(PushError::Remote { status: resp.status, body: reason })
    }

    /// [`Self::post_with_fallback`] for one chunk of a legacy or generic
    /// payload, with one [`attempts`] record per device.
    fn post_observed(
        &self,
        event: &PushEvent,
        lane: attempts::Lane,
        chunk: &[crate::push_devices::PushDevice],
        payload: &serde_json::Value,
        url: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, PushError> {
        let started = std::time::Instant::now();
        let mut out = attempts::RelayOutcome::default();
        let sent = self.post_with_fallback(url, body, &mut out);
        let bytes = payload.to_string().len();
        let who: Vec<attempts::DeviceAttempt<'_>> = chunk
            .iter()
            .map(|d| attempts::DeviceAttempt { device_id: &d.device_id, token: &d.token, bytes, key_id: None })
            .collect();
        attempts::record_call(event, lane, &who, &out, sent.as_ref().ok(), started.elapsed());
        sent
    }

    /// Prune tokens the gateway marks `dead:true`, and clear the VoIP token
    /// of a device whose `voip` result says `dead:true` (0.46.17: Apple
    /// refused the VoIP token; the row and its alert token stay). A
    /// malformed or missing results array is simply no prunes: the push
    /// itself already succeeded.
    fn prune_dead(response: &serde_json::Value) {
        if let Some(results) = response.get("results").and_then(|r| r.as_array()) {
            for entry in results {
                let dead = entry.get("dead").and_then(|d| d.as_bool()).unwrap_or(false);
                let voip_dead = entry.pointer("/voip/dead").and_then(|d| d.as_bool()).unwrap_or(false);
                let Some(token) = entry.get("token").and_then(|t| t.as_str()) else {
                    continue;
                };
                if dead {
                    if let Err(e) = crate::push_devices::prune_device_by_token(token) {
                        crate::log_debug!("[push] dead-token prune failed: {e}");
                    }
                } else if voip_dead {
                    if let Err(e) = crate::push_devices::clear_voip_token_by_token(token) {
                        crate::log_debug!("[push] dead VoIP token clear failed: {e}");
                    }
                }
            }
        }
    }

    /// One payload to these devices.
    fn dispatch_one(
        &self,
        event: &PushEvent,
        badge_key: &str,
        devices: &[crate::push_devices::PushDevice],
    ) -> Result<(), PushError> {
        if devices.is_empty() {
            return Ok(());
        }
        let stamp = PushStamp {
            subdomain: self.config.subdomain.clone(),
            instance_id: instance_id(),
        };
        let call_aps = e2e::relay_call_aps(&self.config.url);
        let payload = Self::payload_with(event, &stamp, badge_key, call_aps);
        let voip = Self::voip_lane(event, e2e::relay_call_voip(&self.config.url));
        let url = format!("{}/push/dispatch", self.config.url);
        for chunk in devices.chunks(MAX_DEVICES_PER_CALL) {
            let body = Self::dispatch_body(chunk, &payload, voip);
            let response = self.post_observed(event, attempts::Lane::Legacy, chunk, &payload, &url, &body)?;
            // Dead-token feedback: the gateway reports per-token outcomes;
            // `dead:true` (APNs 410 Unregistered / FCM NotRegistered)
            // tokens are pruned so they never ride another dispatch.
            Self::prune_dead(&response);
        }
        Ok(())
    }
}

impl PushTarget for K2Cloud {
    fn send(&self, event: &PushEvent) -> Result<(), PushError> {
        let devices = match event.target_usernames() {
            Some(users) => crate::push_devices::list_devices_for_usernames(users)
                .map_err(PushError::BadConfig)?,
            None => crate::push_devices::list_devices().map_err(PushError::BadConfig)?,
        };
        // Nobody registered (or no assignee has a device) — no network call.
        // One dispatch per login (TP29: never another person's devices in
        // a payload). The daemon groups by PERSON instead; this direct
        // path has no Connect-user store, so it groups by login.
        let mut by_login: std::collections::BTreeMap<String, Vec<crate::push_devices::PushDevice>> =
            Default::default();
        for d in devices {
            by_login.entry(d.username.clone()).or_default().push(d);
        }
        for (login, group) in by_login {
            let person = match event {
                PushEvent::ThreadPost(t) => t.principal.clone(),
                PushEvent::ProjectPost(p) => p.principal.clone(),
                PushEvent::Badge(b) => b.principal.clone(),
                _ => login,
            };
            let key = crate::read_state::badge_key_for_shared(&person);
            self.dispatch_rechecked(event, &key, &group)?;
        }
        Ok(())
    }

    fn label(&self) -> String {
        format!("K2Cloud({})", self.config.url)
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod identity_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_event() -> PushEvent {
        PushEvent::AgentNeedsAttention {
            agent: "corvina".to_string(),
            summary: "Weekly financial report drafted — ready for review".to_string(),
            action_url: "k2so://agents/corvina".to_string(),
        }
    }

    #[test]
    fn noop_swallows_events() {
        let target = NoOp;
        assert!(target.send(&sample_event()).is_ok());
        assert_eq!(target.label(), "NoOp");
    }

    #[test]
    fn webhook_is_labeled_with_url() {
        let target = Webhook {
            url: "https://example.com/hook".to_string(),
        };
        assert_eq!(target.label(), "Webhook(https://example.com/hook)");
    }

    #[test]
    fn ntfy_is_labeled_with_server_and_topic() {
        let target = NtfySh {
            server: "https://ntfy.sh".to_string(),
            topic: "k2so-rosita".to_string(),
        };
        assert_eq!(target.label(), "NtfySh(https://ntfy.sh/k2so-rosita)");
    }

    #[test]
    fn push_event_renders_title_and_body() {
        let e = sample_event();
        assert!(e.title().contains("corvina"));
        assert!(e.body().contains("financial"));
        assert_eq!(e.action_url(), "k2so://agents/corvina");
    }

    #[test]
    fn push_event_heartbeat_has_no_action_url() {
        let e = PushEvent::HeartbeatFailed {
            heartbeat: "daily-brief".to_string(),
            reason: "wakeup.md missing".to_string(),
        };
        assert_eq!(e.action_url(), "");
        assert!(e.title().contains("daily-brief"));
    }

    #[test]
    fn push_target_object_safe() {
        // Adapters must be usable via `Arc<dyn PushTarget>` so the daemon
        // can hold exactly one and share it across tokio tasks.
        let target: std::sync::Arc<dyn PushTarget> = std::sync::Arc::new(NoOp);
        let _ = target.send(&sample_event());
        assert_eq!(target.label(), "NoOp");
    }

    // ── Companion C4: event shaping + K2Cloud ─────────────────────────

    use std::sync::{Arc, Mutex};

    /// The one place the wire literals are spelled out: the mobile
    /// companion routes on these exact strings.
    #[test]
    fn push_kind_wire_values_are_stable() {
        assert_eq!(PUSH_KIND_TICKET, "ticket");
        assert_eq!(PUSH_KIND_PROJECT, "project");
    }

    #[test]
    fn c4_events_render_generic_title_and_deep_link_data() {
        let e = PushEvent::FeedbackCreated {
            agent_name: "corvina".to_string(),
            feedback_id: "fb-123".to_string(),
            assignees: vec![],
        };
        assert_eq!(e.title(), "K2");
        assert_eq!(e.body(), "corvina needs you on a ticket");
        assert_eq!(e.action_url(), "");
        assert_eq!(
            e.data(),
            serde_json::json!({ "kind": PUSH_KIND_TICKET, "feedbackId": "fb-123" })
        );

        let e = PushEvent::ProjectMessageCreated {
            project_name: "Apollo".to_string(),
            group_id: "pg-9".to_string(),
        };
        assert_eq!(e.title(), "K2");
        assert_eq!(e.body(), "New message in Apollo");
        assert_eq!(e.action_url(), "");
        assert_eq!(
            e.data(),
            serde_json::json!({ "kind": PUSH_KIND_PROJECT, "groupId": "pg-9" })
        );

        // Legacy desktop-era events carry no mobile deep link.
        assert_eq!(sample_event().data(), serde_json::json!({}));
    }

    /// Recording sender: captures every call, answers a canned
    /// response. No network anywhere in these tests.
    struct MockSender {
        calls: Mutex<Vec<(String, GatewayAuth, serde_json::Value)>>,
        /// Scripted responses, in order; when empty, a 200 with `response`.
        script: Mutex<std::collections::VecDeque<GatewayResponse>>,
        response: serde_json::Value,
    }

    impl MockSender {
        fn new(response: serde_json::Value) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                script: Mutex::new(Default::default()),
                response,
            })
        }

        fn scripted(responses: Vec<GatewayResponse>) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                script: Mutex::new(responses.into()),
                response: serde_json::json!({ "results": [] }),
            })
        }

        fn calls(&self) -> Vec<(String, GatewayAuth, serde_json::Value)> {
            self.calls.lock().expect("mock lock").clone()
        }
    }

    impl DispatchSender for MockSender {
        fn post(
            &self,
            url: &str,
            auth: &GatewayAuth,
            body: &serde_json::Value,
        ) -> Result<GatewayResponse, PushError> {
            self.calls.lock().expect("mock lock").push((
                url.to_string(),
                auth.clone(),
                body.clone(),
            ));
            Ok(self.script.lock().expect("mock lock").pop_front().unwrap_or_else(|| GatewayResponse { call_voip: false, call_aps: false,
                status: 200,
                body: self.response.to_string(),
                s0: false,
                s1: false,
                s2: false,
            }))
        }
    }

    fn unique_token(label: &str) -> String {
        format!("tok-push-{label}-{}", uuid::Uuid::new_v4())
    }

    #[test]
    fn normalize_gateway_base_accepts_base_or_full_dispatch_url() {
        assert_eq!(
            K2Cloud::normalize_gateway_base("https://push.k2.dev"),
            "https://push.k2.dev"
        );
        assert_eq!(
            K2Cloud::normalize_gateway_base("https://push.k2.dev/"),
            "https://push.k2.dev"
        );
        assert_eq!(
            K2Cloud::normalize_gateway_base("https://push.k2.dev/push/dispatch"),
            "https://push.k2.dev"
        );
        assert_eq!(
            K2Cloud::normalize_gateway_base("https://push.k2.dev/push/dispatch/"),
            "https://push.k2.dev"
        );
        // from_parts with full-path setting still builds a clean base.
        let c = K2Cloud::from_parts(
            Some("https://push.k2.dev/push/dispatch".into()),
            Some("tok".into()),
        )
        .expect("configured");
        assert_eq!(c.label(), "K2Cloud(https://push.k2.dev)");
    }

    #[test]
    fn k2cloud_dispatch_payload_is_content_free() {
        // Own DB: an untargeted send lists EVERY device, and other tests'
        // devices (other logins) would add dispatches.
        let _db = crate::db::scoped_for_test();
        set_instance_id(TEST_INSTANCE);
        let token = unique_token("shape");
        let device_id = format!("dev-push-shape-{}", uuid::Uuid::new_v4());
        crate::push_devices::upsert_device(&device_id, "apns", &token, "owner")
            .expect("register device");

        let sender = MockSender::new(serde_json::json!({ "results": [] }));
        // Full-path setting form (matches live ~/.k2/settings.json) must
        // still POST exactly once to …/push/dispatch, not …/dispatch/push/dispatch.
        let cloud = K2Cloud::with_sender(
            "https://push.k2.dev/push/dispatch",
            "gw-secret",
            sender.clone(),
        );
        assert_eq!(cloud.label(), "K2Cloud(https://push.k2.dev)");

        cloud
            .send(&PushEvent::FeedbackCreated {
                agent_name: "corvina".to_string(),
                feedback_id: "fb-77".to_string(),
                assignees: vec![],
            })
            .expect("send");

        let calls = sender.calls();
        assert_eq!(calls.len(), 1, "exactly one dispatch POST");
        let (url, auth, body) = &calls[0];
        assert_eq!(url, "https://push.k2.dev/push/dispatch");
        assert_eq!(auth, &GatewayAuth::Shared { token: "gw-secret".into() });

        // Wire shape: {devices:[{platform,token}], payload:{title,body,
        // data,sound}} and NOTHING else — the §4.5 content-free invariant
        // is structural: no field exists that could carry ask/message text.
        let top: Vec<_> = body.as_object().expect("object").keys().collect();
        assert_eq!(top, vec!["devices", "payload"], "no extra top-level fields");
        let payload = body["payload"].as_object().expect("payload object");
        assert_eq!(
            payload.keys().collect::<Vec<_>>(),
            vec!["body", "data", "sound", "title"],
            "a ticket push carries exactly title/body/data/sound (no badge, TP27)"
        );
        assert_eq!(body["payload"]["title"], "K2");
        assert_eq!(body["payload"]["body"], "corvina needs you on a ticket");
        assert_eq!(body["payload"]["sound"], "default");
        assert_eq!(
            body["payload"]["data"],
            serde_json::json!({
                "kind": PUSH_KIND_TICKET,
                "feedbackId": "fb-77",
                "instanceId": TEST_INSTANCE,
                "badgeKey": crate::read_state::badge_key_for_shared("owner"),
            }),
            "no tunnel subdomain on this config → no subdomain key; instanceId + badgeKey always, never a name"
        );
        let devices = body["devices"].as_array().expect("devices array");
        let mine = devices
            .iter()
            .find(|d| d["token"] == token.as_str())
            .expect("registered device rides the dispatch");
        assert_eq!(mine["platform"], "apns");
        assert_eq!(
            mine.as_object().expect("device object").keys().collect::<Vec<_>>(),
            vec!["platform", "token"],
            "devices carry platform+token only — usernames stay home"
        );

        crate::push_devices::remove_device(&device_id).expect("cleanup");
    }

    #[test]
    fn k2cloud_prunes_tokens_the_gateway_marks_dead() {
        let dead_token = unique_token("dead");
        let live_token = unique_token("live");
        let dead_id = format!("dev-push-dead-{}", uuid::Uuid::new_v4());
        let live_id = format!("dev-push-live-{}", uuid::Uuid::new_v4());
        crate::push_devices::upsert_device(&dead_id, "apns", &dead_token, "owner")
            .expect("register dead");
        crate::push_devices::upsert_device(&live_id, "fcm", &live_token, "owner")
            .expect("register live");

        let sender = MockSender::new(serde_json::json!({
            "results": [
                { "token": dead_token, "dead": true },
                { "token": live_token, "dead": false },
            ]
        }));
        let cloud = K2Cloud::with_sender("https://push.k2.dev", "gw", sender);
        cloud
            .send(&PushEvent::ProjectMessageCreated {
                project_name: "Apollo".to_string(),
                group_id: "pg-1".to_string(),
            })
            .expect("send");

        let ids: Vec<_> = crate::push_devices::list_devices()
            .expect("list")
            .into_iter()
            .map(|d| d.device_id)
            .collect();
        assert!(!ids.contains(&dead_id), "dead-marked token pruned");
        assert!(ids.contains(&live_id), "live token survives");
        // 0.46.9: the prune logs `[push] device remove reason=vendor_dead`.
        let rec = attempts::short(&dead_id);
        let logged = device_log::recent(Some(&rec));
        assert!(
            logged.iter().any(|e| e.reason == "vendor_dead" && e.action == "remove"),
            "the 410 prune is logged: {logged:?}"
        );
        crate::push_devices::remove_device(&live_id).expect("cleanup");
    }

    /// 0.46.9: the send-time re-check. The device list was read, then one
    /// row went (the reaper, a 410, the phone's unregister) before the
    /// relay call: only the row still there is sent to, and the dropped one
    /// gets an attempt record `skipped:gone` with no relay call.
    #[test]
    fn a_send_skips_a_device_removed_after_the_list_was_read() {
        let short = |l: &str| format!("{}-{l}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let (live_id, gone_id) = (short("rc-live"), short("rc-gone"));
        let (live_token, gone_token) = (unique_token("rc-live"), unique_token("rc-gone"));
        crate::push_devices::upsert_device(&live_id, "apns", &live_token, "owner").expect("live");
        crate::push_devices::upsert_device(&gone_id, "apns", &gone_token, "owner").expect("gone");
        let read: Vec<_> = crate::push_devices::list_devices()
            .expect("list")
            .into_iter()
            .filter(|d| d.device_id == live_id || d.device_id == gone_id)
            .collect();
        assert_eq!(read.len(), 2);
        assert!(crate::push_devices::remove_device_because(&gone_id, device_log::Reason::NoLiveLogin).expect("reaped"));

        let sender = MockSender::new(serde_json::json!({ "results": [] }));
        let cloud = K2Cloud::with_sender("https://push.k2.dev", "gw", sender.clone());
        let event = PushEvent::ProjectMessageCreated { project_name: "Apollo".into(), group_id: "pg-rc".into() };
        cloud.dispatch_rechecked(&event, "bk-rc", &read).expect("send");
        let calls = sender.calls();
        assert_eq!(calls.len(), 1);
        let tokens: Vec<&str> = calls[0].2["devices"].as_array().expect("devices").iter().map(|d| d["token"].as_str().expect("token")).collect();
        assert_eq!(tokens, [live_token.as_str()], "the removed row is never sent to");
        let skipped = attempts::recent(Some(&gone_id));
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        assert_eq!(skipped[0].error.as_deref(), Some("skipped:gone"));
        assert_eq!((skipped[0].path, skipped[0].lane, skipped[0].bytes), ("none", "none", 0));
        assert_eq!(attempts::recent(Some(&live_id))[0].error, None);

        // Every row gone: no relay call at all.
        crate::push_devices::remove_device(&live_id).expect("cleanup");
        cloud.dispatch_rechecked(&event, "bk-rc", &read).expect("nothing to send");
        assert_eq!(sender.calls().len(), 1, "no devices left, no call");
    }

    #[test]
    fn k2cloud_from_parts_is_dormant_unless_fully_configured() {
        // The dormancy gate: BOTH url and token, non-blank, or nothing.
        assert!(K2Cloud::from_parts(None, None).is_none());
        assert!(K2Cloud::from_parts(Some("https://push.k2.dev".into()), None).is_none());
        assert!(K2Cloud::from_parts(None, Some("gw".into())).is_none());
        assert!(K2Cloud::from_parts(Some("  ".into()), Some("gw".into())).is_none());
        assert!(K2Cloud::from_parts(Some("https://push.k2.dev".into()), Some(" ".into()))
            .is_none());
        let cloud = K2Cloud::from_parts(
            Some("https://push.k2.dev/".into()),
            Some("gw".into()),
        )
        .expect("fully configured constructs");
        assert_eq!(cloud.label(), "K2Cloud(https://push.k2.dev)");
    }

    // ── prd-thread-push-notifications-v1 S1 ──────────────────────────

    const TEST_INSTANCE: &str = "feedfacefeedface";
    /// A person's badgeKey as the daemon would pass it.
    const TEST_KEY: &str = "0123456789abcdef0123456789abcdef";

    fn thread_event(kind: ThreadMsgKind, count: u32, cid: &str) -> PushEvent {
        PushEvent::ThreadPost(ThreadPush {
            agent_name: "Corvina".into(),
            conversation_id: cid.into(),
            addr: "k2/reviewer".into(),
            seq: 418,
            project_id: "proj-1".into(),
            msg_kind: kind,
            count,
            principal: "owner".into(),
            device_usernames: vec!["owner".into()],
            unread_total: "4".into(),
            waiting_total: "1".into(),
            avatar_rev: "ba7816bf8f01cfea".into(),
            agent_color: "#3b82f6".into(),
            preview: String::new(),
            msg: None,
            budget: ThreadBudget::Thread,
        })
    }

    fn project_post(principal: &str) -> PushEvent {
        PushEvent::ProjectPost(ProjectPush {
            project_name: "Apollo".into(),
            group_id: "pg-9".into(),
            seq: 12,
            principal: principal.into(),
            device_usernames: vec![principal.into()],
            unread_total: "7".into(),
            waiting_total: "2".into(),
            preview: String::new(),
            count: 1,
        })
    }

    fn badge_push(principal: &str) -> PushEvent {
        PushEvent::Badge(BadgePush {
            principal: principal.into(),
            device_usernames: vec![principal.into()],
            unread_total: "3".into(),
            waiting_total: "1".into(),
            stale: Default::default(),
            read: Default::default(),
            home_unread: String::new(),
        })
    }

    /// thread-read-v1: a project push is one person's, targeted, with
    /// their totals as strings, and content-free.
    #[test]
    fn project_post_is_targeted_with_totals_and_no_text() {
        let e = project_post("gina");
        assert_eq!(e.target_usernames(), Some(&["gina".to_string()][..]));
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        let p = K2Cloud::payload(&e, &stamp, TEST_KEY);
        assert_eq!(
            p,
            serde_json::json!({
                "title": "K2",
                "body": "New message in Apollo",
                "sound": "default",
                "data": {
                    "kind": "project",
                    "groupId": "pg-9",
                    "seq": "12",
                    "unreadTotal": "7",
                    "waitingTotal": "2",
                    "badgeKey": TEST_KEY,
                    "subdomain": "rosita",
                    "instanceId": TEST_INSTANCE,
                },
            })
        );
        assert_eq!(e.budget_class(), budget::BudgetClass::Other, "projects keep the ticket/project bucket");
    }

    /// thread-read-v1: the silent badge push has no alert fields at all
    /// (no title, body, sound, threadId, collapseId, badge), carries the
    /// totals, the stamp and an opaque per-person `badgeKey`, and draws
    /// from its own budget.
    #[test]
    fn badge_push_is_silent_with_totals_and_an_opaque_key() {
        let e = badge_push("gina");
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        let p = K2Cloud::payload(&e, &stamp, TEST_KEY);
        assert_eq!(
            p,
            serde_json::json!({
                "data": {
                    "kind": "badge",
                    "unreadTotal": "3",
                    "waitingTotal": "1",
                    "subdomain": "rosita",
                    "instanceId": TEST_INSTANCE,
                    "badgeKey": TEST_KEY,
                },
            }),
            "exactly these keys: no principal, no name"
        );
        let key = badge_key("server-salt", "gina");
        for absent in ["title", "body", "sound", "threadId", "collapseId", "badge", "aps"] {
            assert!(p.get(absent).is_none(), "badge push carries {absent}: {p}");
        }
        assert_eq!(key.len(), 32);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{key}");
        assert!(!key.contains("gina"), "never the raw username");
        assert_eq!(key, badge_key("server-salt", " gina "), "stable per (server, person)");
        assert_ne!(key, badge_key("server-salt", "owner"), "per person");
        assert_ne!(key, badge_key("other-salt", "gina"), "per server");
        assert_eq!(e.budget_class(), budget::BudgetClass::Badge);
        assert_eq!(e.target_usernames(), Some(&["gina".to_string()][..]));
        assert!(!e.has_preview());
    }

    fn dev(token: &str) -> crate::push_devices::PushDevice {
        crate::push_devices::PushDevice {
            device_id: format!("d-{token}"),
            platform: "apns".into(),
            token: token.into(),
            username: "owner".into(),
            created_at: 1,
            updated_at: 1,
            last_seen_at: 1,
            previews: true,
            voip_token: None,
        }
    }

    /// 0.46.1 privacy: no push `data`, of any kind, carries a person's name
    /// (the owner, a Connect username, an email-like username): pushes pass
    /// through K2's relay and Apple / Google. Whose push it is rides as the
    /// opaque `badgeKey`; there is no `principal` key at all.
    #[test]
    fn no_push_data_of_any_kind_carries_a_username() {
        for name in ["owner", "gina", "rosita.long@lumon.io"] {
            let key = badge_key("server-salt", name);
            let thread = match thread_event(ThreadMsgKind::Text, 1, "c-privacy") {
                PushEvent::ThreadPost(t) => PushEvent::ThreadPost(ThreadPush {
                    principal: name.into(),
                    device_usernames: vec![name.into()],
                    ..t
                }),
                _ => unreachable!(),
            };
            let events = vec![
                PushEvent::FeedbackCreated { agent_name: "corvina".into(), feedback_id: "f".into(), assignees: vec![name.into()] },
                PushEvent::FeedbackCommented { feedback_id: "f".into(), assignees: vec![name.into()] },
                PushEvent::ProjectMessageCreated { project_name: "Apollo".into(), group_id: "g".into() },
                project_post(name),
                badge_push(name),
                thread,
            ];
            let stamp = PushStamp { subdomain: "k2box".into(), instance_id: TEST_INSTANCE.into() };
            for e in &events {
                let p = K2Cloud::payload(e, &stamp, &key);
                let data = p["data"].as_object().expect("data");
                assert!(!data.contains_key("principal"), "{e:?}: principal in {p}");
                assert_eq!(data.get("badgeKey").and_then(|v| v.as_str()), Some(key.as_str()), "{e:?}: {p}");
                let wire = p.to_string();
                assert!(!wire.contains(name), "{e:?}: '{name}' rides the push: {wire}");
            }
        }
    }

    /// TP7: every `data` value of every kind is a string (the type makes a
    /// non-string impossible; this pins the wire form too).
    #[test]
    fn every_push_data_value_is_a_string() {
        let events = vec![
            sample_event(),
            PushEvent::HeartbeatFailed { heartbeat: "h".into(), reason: "r".into() },
            PushEvent::FeedbackCreated { agent_name: "a".into(), feedback_id: "f".into(), assignees: vec![] },
            PushEvent::FeedbackCommented { feedback_id: "f".into(), assignees: vec!["gina".into()] },
            PushEvent::ProjectMessageCreated { project_name: "p".into(), group_id: "g".into() },
            project_post("gina"),
            badge_push("gina"),
            thread_event(ThreadMsgKind::Text, 1, "c"),
            thread_event(ThreadMsgKind::Secret, 3, "c"),
        ];
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        for e in &events {
            let payload = K2Cloud::payload(e, &stamp, TEST_KEY);
            let data = payload["data"].as_object().expect("data object");
            for (k, v) in data {
                assert!(v.is_string(), "{e:?}: data.{k} = {v} is not a string");
            }
        }
    }

    #[test]
    fn thread_push_payload_is_name_only_with_grouping_and_collapse() {
        let cid = "0f8fad5b-d9cb-469f-a165-70867728950e";
        let e = thread_event(ThreadMsgKind::Text, 1, cid);
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        let p = K2Cloud::payload(&e, &stamp, TEST_KEY);
        assert_eq!(
            p,
            serde_json::json!({
                "title": "Corvina",
                "body": "New message in Thread",
                "sound": "default",
                "threadId": format!("thread:{cid}"),
                "collapseId": format!("thread:{cid}"),
                "data": {
                    "kind": "thread",
                    "subdomain": "rosita",
                    "instanceId": TEST_INSTANCE,
                    "addr": "k2/reviewer",
                    "conversationId": cid,
                    "seq": "418",
                    "projectId": "proj-1",
                    "agentName": "Corvina",
                    "msgKind": "text",
                    "count": "1",
                    "badgeKey": TEST_KEY,
                    "unreadTotal": "4",
                    "waitingTotal": "1",
                    "avatarRev": "ba7816bf8f01cfea",
                    "agentColor": "#3b82f6",
                },
            })
        );
        assert!(p.get("badge").is_none() && p.get("aps").is_none(), "no badge (TP27)");
        // Bodies by kind and count; a secret card says nothing more.
        assert_eq!(thread_event(ThreadMsgKind::Choice, 1, cid).body(), "Asks you to choose");
        assert_eq!(thread_event(ThreadMsgKind::Secret, 1, cid).body(), "Asks for a secret");
        assert_eq!(thread_event(ThreadMsgKind::Secret, 3, cid).body(), "3 new messages");
        let secret = K2Cloud::payload(&thread_event(ThreadMsgKind::Secret, 1, cid), &stamp, TEST_KEY);
        assert_eq!(secret["data"]["msgKind"], "secret");
        assert_eq!(secret["data"].as_object().expect("data").len(), 15, "no extra secret fields");
        // A Thread push is always targeted, never "every device".
        let empty = PushEvent::ThreadPost(ThreadPush {
            device_usernames: vec![],
            ..match thread_event(ThreadMsgKind::Text, 1, cid) {
                PushEvent::ThreadPost(t) => t,
                _ => unreachable!(),
            }
        });
        assert_eq!(empty.target_usernames(), Some(&[][..]));
        assert_eq!(empty.budget_class(), budget::BudgetClass::Thread);
    }

    /// S14: a DM call push is an alert with sound and the caller's name; its
    /// missed or ended push carries the SAME collapse id (the call), so it
    /// replaces the ring's banner. Ids and the name only; its own budget;
    /// always targeted; sealed as kind `call`.
    #[test]
    fn a_call_push_rings_then_is_replaced() {
        let stamp = PushStamp { subdomain: "acme".into(), instance_id: TEST_INSTANCE.into() };
        let ring = |state| {
            PushEvent::Call(CallPush {
                principal: "sam".into(),
                device_usernames: vec!["sam".into()],
                call_id: "88001".into(),
                channel_id: "900".into(),
                caller: "Alex Doe".into(),
                state,
            })
        };
        let r = K2Cloud::payload_with(&ring(CallPushState::Ringing), &stamp, TEST_KEY, true);
        assert_eq!(r["title"], "Alex Doe");
        assert_eq!(r["body"], "Incoming call");
        assert_eq!(r["sound"], "default");
        assert_eq!(r["collapseId"], "call:88001");
        assert_eq!(r["data"]["kind"], "call");
        assert_eq!(r["data"]["callId"], "88001");
        assert_eq!(r["data"]["conversationId"], "900");
        assert_eq!(r["data"]["callState"], "ringing");
        for (state, body, wire) in [(CallPushState::Missed, "Missed call", "missed"), (CallPushState::Ended, "Call ended", "ended")] {
            let p = K2Cloud::payload(&ring(state), &stamp, TEST_KEY);
            assert_eq!(p["collapseId"], r["collapseId"], "{wire}: replaces the ring");
            assert_eq!(p["body"], body);
            assert_eq!(p["data"]["callState"], wire);
        }
        assert_eq!(ring(CallPushState::Ringing).budget_class(), budget::BudgetClass::Call);
        assert_eq!(ring(CallPushState::Ringing).target_usernames(), Some(&["sam".to_string()][..]));
        assert_eq!(e2e::alert_kind(&ring(CallPushState::Ringing)), Some(PUSH_KIND_CALL));
        let long = "9".repeat(80);
        let c = PushEvent::Call(CallPush { call_id: long, ..match ring(CallPushState::Ringing) {
            PushEvent::Call(c) => c,
            _ => unreachable!(),
        } })
        .collapse_id()
        .expect("collapse");
        assert!(c.len() <= COLLAPSE_ID_MAX && c.starts_with("call:"), "{c}");
        let nameless = PushEvent::Call(CallPush { caller: " ".into(), ..match ring(CallPushState::Missed) {
            PushEvent::Call(c) => c,
            _ => unreachable!(),
        } });
        assert_eq!(nameless.title(), "K2");
        // K2 Companion's asks: the ring's category, sound and level ride the
        // CLEAR payload (and the sealed call's), the replacement's category too.
        assert_eq!(r["category"], "K2_CALL");
        assert_eq!(r["interruptionLevel"], "time-sensitive");
        for state in [CallPushState::Missed, CallPushState::Ended, CallPushState::Answered] {
            let p = K2Cloud::payload_with(&ring(state), &stamp, TEST_KEY, true);
            assert_eq!(p["category"], "K2_CALL_DONE", "{state:?}");
            assert_eq!(p["collapseId"], "call:88001");
            // The push that replaces the ring is silent: no sound on any
            // lane, and `passive` where the relay copies the level.
            assert_eq!(p["interruptionLevel"], "passive", "{state:?}");
            assert!(p.get("sound").is_none(), "{state:?}: {p}");
            assert!(ring(state).is_silent_alert());
            let plain = K2Cloud::payload(&ring(state), &stamp, TEST_KEY);
            assert!(plain.get("sound").is_none(), "{state:?}, no call-aps: {plain}");
            assert_eq!(plain["collapseId"], "call:88001", "still replaces the ring");
            for call_aps in [false, true] {
                let g = e2e::generic_payload_with(&ring(state), &stamp, TEST_KEY, call_aps);
                assert!(g.get("sound").is_none(), "{state:?}, generic: {g}");
            }
            let mut sealed = e2e::sealed_dispatch_body(seal::SealKind::Alert, &[]);
            ring(state).add_aps_hints(&mut sealed["payload"]);
            assert_eq!(sealed["payload"]["interruptionLevel"], "passive", "{state:?}");
            assert!(sealed["payload"].get("sound").is_none(), "{state:?}");
        }
        assert!(!ring(CallPushState::Ringing).is_silent_alert());
        assert_eq!(e2e::generic_payload_with(&ring(CallPushState::Ringing), &stamp, TEST_KEY, false)["sound"], "default");
        assert_eq!(ring(CallPushState::Answered).body(), "Answered on another device");
        let mut sealed = e2e::sealed_dispatch_body(seal::SealKind::Alert, &[]);
        ring(CallPushState::Ringing).add_aps_hints(&mut sealed["payload"]);
        assert_eq!(sealed["payload"]["sound"], "default", "in the clear, outside the seal");
        assert_eq!(sealed["payload"]["category"], "K2_CALL");
        assert_eq!(sealed["payload"]["data"].as_object().map(|d| d.len()), Some(2), "the sealed data stays kind and v");
        // A phone with no key (sealed-only): fixed words, never "New message".
        let g = e2e::generic_payload_with(&ring(CallPushState::Ringing), &stamp, TEST_KEY, true);
        assert_eq!((g["title"].as_str(), g["body"].as_str()), (Some("K2"), Some("Incoming call")));
        assert_eq!(g["category"], "K2_CALL");
        // Without the relay's `call-aps`: no category or level anywhere; the
        // clear lane keeps its sound as before.
        let plain = K2Cloud::payload(&ring(CallPushState::Ringing), &stamp, TEST_KEY);
        assert!(plain.get("category").is_none() && plain.get("interruptionLevel").is_none(), "{plain}");
        assert_eq!(plain["sound"], "default");
        assert!(e2e::generic_payload(&ring(CallPushState::Ringing), &stamp, TEST_KEY).get("category").is_none());
        // Other kinds carry no hints.
        assert!(PushEvent::FeedbackCommented { feedback_id: "f".into(), assignees: vec![] }.aps_hints().is_none());
    }

    /// Communication Notifications: `avatarRev` + `agentColor` ride every
    /// Thread push as strings; no avatar is `""` with the key kept. Other
    /// kinds never carry them.
    #[test]
    fn thread_push_data_carries_avatar_rev_and_agent_color() {
        let cid = "c-avatar";
        let with = thread_event(ThreadMsgKind::Choice, 1, cid).data();
        assert_eq!(with.get("avatarRev"), Some("ba7816bf8f01cfea"));
        assert_eq!(with.get("agentColor"), Some("#3b82f6"));
        for key in ["kind", "addr", "conversationId", "projectId"] {
            assert!(with.get(key).is_some(), "existing key {key} kept: {with:?}");
        }
        let bare = PushEvent::ThreadPost(ThreadPush {
            avatar_rev: String::new(),
            ..match thread_event(ThreadMsgKind::Text, 1, cid) {
                PushEvent::ThreadPost(t) => t,
                _ => unreachable!(),
            }
        });
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        let p = K2Cloud::payload(&bare, &stamp, TEST_KEY);
        assert_eq!(p["data"]["avatarRev"], serde_json::json!(""), "no avatar = empty string, key kept");
        assert_eq!(p["data"]["agentColor"], serde_json::json!("#3b82f6"));
        let ticket = PushEvent::FeedbackCommented { feedback_id: "f".into(), assignees: vec![] }.data();
        assert_eq!(ticket.get("avatarRev"), None);
        assert_eq!(ticket.get("agentColor"), None);
    }

    /// A permission card's push (prd-agent-settings-cards-v1 rev 3.1 §6.7,
    /// §17.7): still a Thread push (`kind:"thread"`, grouped by the
    /// conversation, targeted), with today's keys plus `requestId` and
    /// `permission:"1"`; title "{agent} asks for a permission", body the
    /// Settings label whatever the previews say; its own budget class.
    #[test]
    fn a_permission_push_is_a_thread_push_with_its_request_and_budget() {
        let cid = "c-permission";
        let PushEvent::ThreadPost(base) = thread_event(ThreadMsgKind::Choice, 1, cid) else { unreachable!() };
        let event = PushEvent::ThreadPost(ThreadPush {
            agent_name: "billing".into(),
            preview: "Use the minis tonight".into(),
            budget: ThreadBudget::Permission { request_id: "pr_7f3a2c".into(), setting: "Allow compute nodes".into() },
            ..base.clone()
        });
        assert_eq!(event.title(), "billing asks for a permission");
        assert_eq!(event.body(), "Allow compute nodes", "the Settings label, never a preview");
        assert_eq!(event.without_preview().body(), "Allow compute nodes");
        assert_eq!(event.budget_class(), budget::BudgetClass::Permission);
        assert_eq!(event.thread_id().as_deref(), Some("thread:c-permission"));
        assert_eq!(event.target_usernames(), Some(&["owner".to_string()][..]));
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        let p = K2Cloud::payload(&event, &stamp, TEST_KEY);
        let plain = K2Cloud::payload(&PushEvent::ThreadPost(ThreadPush { agent_name: "billing".into(), ..base }), &stamp, TEST_KEY);
        let mut want = plain["data"].as_object().expect("data").clone();
        want.insert("requestId".into(), serde_json::json!("pr_7f3a2c"));
        want.insert("permission".into(), serde_json::json!("1"));
        assert_eq!(p["data"], serde_json::Value::Object(want), "today's Thread keys plus two");
        assert_eq!(p["data"]["kind"], "thread");
        assert_eq!(p["data"]["msgKind"], "choice");
        // The sealed plaintext is the same `kind:"thread"` with the same data.
        let ctx = e2e::SealCtx { kid: "k".into(), ctr: 1, ts: 1, stamp, badge_key: TEST_KEY.into() };
        let sealed = e2e::alert_plaintext(&event, &ctx).expect("a Thread push seals");
        assert_eq!(sealed["kind"], "thread");
        assert_eq!(sealed["title"], "billing asks for a permission");
        assert_eq!(sealed["body"], "Allow compute nodes");
        assert_eq!(sealed["data"]["requestId"], "pr_7f3a2c");
        assert_eq!(sealed["data"]["permission"], "1");
    }

    #[test]
    fn collapse_id_never_exceeds_64_bytes() {
        let long = "x".repeat(200);
        let a = thread_event(ThreadMsgKind::Text, 1, &long).collapse_id().expect("collapse");
        let b = thread_event(ThreadMsgKind::Text, 1, &format!("{long}y")).collapse_id().expect("collapse");
        assert!(a.len() <= COLLAPSE_ID_MAX && a.starts_with("thread:"), "{a}");
        assert_ne!(a, b, "long ids hash, not cut");
        let ticket = PushEvent::FeedbackCommented { feedback_id: "f".into(), assignees: vec![] };
        assert_eq!(ticket.collapse_id(), None);
        assert_eq!(ticket.thread_id(), None);
    }

    /// The control-host fallback for the gateway: switch off, the dispatch
    /// URL alone; on, push.k5.dev with the same path after it; an
    /// overridden gateway alone either way.
    #[test]
    fn dispatch_urls_add_the_k5_twin_only_with_the_switch_on() {
        use crate::control_hosts::SWITCH_ENV;
        let url = format!("{DEFAULT_GATEWAY_URL}/push/dispatch");
        let with = |on: bool| -> Vec<String> {
            std::iter::once(DEFAULT_GATEWAY_URL)
                .chain(crate::control_hosts::twins_now(crate::hosts::PUSH_GATEWAY_FALLBACKS, on))
                .map(|b| format!("{b}/push/dispatch"))
                .collect()
        };
        let k2 = crate::brand::BRAND_ID == "k2";
        let off = crate::test_env::EnvVar::set(SWITCH_ENV, "0");
        assert_eq!(dispatch_urls(&url).all(), with(false).as_slice());
        if k2 {
            assert_eq!(dispatch_urls(&url).all(), ["https://push.k2.dev/push/dispatch"]);
        }
        drop(off);
        let _on = crate::test_env::EnvVar::set(SWITCH_ENV, "1");
        assert_eq!(dispatch_urls(&url).all(), with(true).as_slice());
        if k2 {
            assert_eq!(
                dispatch_urls(&url).all(),
                ["https://push.k2.dev/push/dispatch", "https://push.k5.dev/push/dispatch"]
            );
        }
        assert_eq!(dispatch_urls("https://staging.example/push/dispatch").all(), ["https://staging.example/push/dispatch"]);
        assert_eq!(
            dispatch_urls("https://push.k2.devil.example/push/dispatch").all(),
            ["https://push.k2.devil.example/push/dispatch"],
            "only the default gateway itself, not a name that starts with it"
        );
    }

    #[test]
    fn gateway_config_defaults_to_push_k2_dev_when_paired() {
        let c = GatewayConfig::resolve(None, None, Some("tun".into()), Some(" Rosita ".into()))
            .expect("a paired tunnel is enough");
        assert_eq!(c.url, DEFAULT_GATEWAY_URL);
        assert_eq!(c.tunnel, Some(("tun".to_string(), "rosita".to_string())));
        assert_eq!(c.shared_token, None);
        assert_eq!(c.subdomain, "rosita");
        // No tunnel and no shared token: dormant, even with a URL.
        assert!(GatewayConfig::resolve(Some("https://x".into()), None, None, Some("sub".into())).is_none());
        // A subdomain without a token is not a tunnel (TP25: dormant alone).
        assert!(GatewayConfig::resolve(None, None, Some(" ".into()), Some("sub".into())).is_none());
        // Shared only: today's gate.
        let s = GatewayConfig::resolve(Some("https://push.k2.dev/push/dispatch".into()), Some("gw".into()), None, None)
            .expect("shared");
        assert_eq!((s.url.as_str(), s.tunnel.is_none()), ("https://push.k2.dev", true));
        // An explicit URL overrides the default for a paired daemon.
        let o = GatewayConfig::resolve(Some("https://staging/".into()), None, Some("t".into()), Some("s".into()))
            .expect("override");
        assert_eq!(o.url, "https://staging");
    }

    /// The relay state is process-global; these cases run in ONE test so
    /// they never race each other.
    #[test]
    fn per_daemon_auth_falls_back_only_for_an_unmarked_refusal() {
        // The relay path state is process-wide: tests that drive the
        // per-daemon path take turns.
        let _relay = relay_state_test_lock();
        set_instance_id(TEST_INSTANCE);
        let both = GatewayConfig::resolve(None, Some("shared-gw".into()), Some("tun-tok".into()), Some("rosita".into()))
            .expect("config");
        let tunnel_auth = GatewayAuth::Tunnel { token: "tun-tok".into(), subdomain: "rosita".into() };
        let shared_auth = GatewayAuth::Shared { token: "shared-gw".into() };
        let ev = thread_event(ThreadMsgKind::Text, 1, "c-auth");
        let refused = |status: u16, s0: bool, code: &str| GatewayResponse { call_voip: false, call_aps: false,
            status,
            body: serde_json::json!({ "error": { "code": code } }).to_string(),
            s0,
            s1: false,
            s2: false,
        };
        let ok = || GatewayResponse { call_voip: false, call_aps: false, status: 200, body: r#"{"results":[]}"#.into(), s0: true, s1: false, s2: false };
        let now = unix_now();

        // 1. Accepted: one call, tunnel token + X-K2-Subdomain.
        reset_relay_state_for_test();
        let s = MockSender::scripted(vec![ok()]);
        K2Cloud::with_config(both.clone(), s.clone()).dispatch(&ev, "owner", &[dev("t1")]).expect("send");
        let calls = s.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].1, tunnel_auth);
        assert_eq!(calls[0].1.subdomain_header(), Some("rosita"));
        assert_eq!(RelayPath::of(&both, now), RelayPath::PerDaemon);
        assert_eq!(RelayPath::of(&both, now).thread_per_hour(), budget::THREAD_PER_HOUR);
        assert_eq!(PushStatus::of(Some(&both), false, now), PushStatus::Ready);

        // 2. Old gateway (no S0 marker on a 403): fall back to the shared
        //    token for the same body, then stay on it with the small bucket.
        reset_relay_state_for_test();
        let s = MockSender::scripted(vec![refused(403, false, "bad bearer"), ok(), ok()]);
        let cloud = K2Cloud::with_config(both.clone(), s.clone());
        cloud.dispatch(&ev, "owner", &[dev("t2")]).expect("old gateway: shared fallback delivers");
        let calls = s.calls();
        assert_eq!(calls.len(), 2, "tunnel try + shared retry");
        assert_eq!((calls[0].1.clone(), calls[1].1.clone()), (tunnel_auth.clone(), shared_auth.clone()));
        assert_eq!(calls[0].2, calls[1].2, "the same body");
        assert_eq!(RelayPath::of(&both, now), RelayPath::Shared);
        assert_eq!(RelayPath::of(&both, now).thread_per_hour(), budget::THREAD_PER_HOUR_SHARED);
        assert_eq!(PushStatus::of(Some(&both), false, now), PushStatus::Ready);
        cloud.dispatch(&ev, "owner", &[dev("t2")]).expect("second send");
        assert_eq!(s.calls()[2].1, shared_auth, "within the retry window the shared token goes first");
        assert_eq!(RelayPath::of(&both, unix_now() + TUNNEL_RETRY_SECS), RelayPath::PerDaemon, "retried after an hour");

        // 3. A marked 403 (subdomain_not_owned / suspended): NO fallback,
        //    nothing more sent, status dormant with the reason.
        reset_relay_state_for_test();
        let s = MockSender::scripted(vec![refused(403, true, "subdomain_not_owned")]);
        let cloud = K2Cloud::with_config(both.clone(), s.clone());
        let err = cloud.dispatch(&ev, "owner", &[dev("t3")]).expect_err("rejected");
        assert!(matches!(err, PushError::Remote { status: 403, .. }), "{err}");
        assert_eq!(s.calls().len(), 1, "the shared token is never tried after a marked 403");
        let status = PushStatus::of(Some(&both), false, now);
        assert_eq!(status.as_wire(), "dormant");
        assert!(status.reason().expect("reason").contains("subdomain_not_owned"), "{status:?}");
        cloud.dispatch(&ev, "owner", &[dev("t3")]).expect_err("still rejected");
        assert_eq!(s.calls().len(), 1, "while rejected, nothing is sent at all");
        assert_eq!(PushStatus::of(Some(&both), false, unix_now() + TUNNEL_RETRY_SECS), PushStatus::Ready);

        // 4. A 400 never falls back, marked or not.
        for s0 in [false, true] {
            reset_relay_state_for_test();
            let s = MockSender::scripted(vec![refused(400, s0, "invalid_body")]);
            K2Cloud::with_config(both.clone(), s.clone())
                .dispatch(&ev, "owner", &[dev("t4")])
                .expect_err("400 is an error");
            assert_eq!(s.calls().len(), 1, "no fallback on 400 (s0={s0})");
            assert_eq!(RelayPath::of(&both, now), RelayPath::PerDaemon, "a 400 says nothing about auth");
        }

        // 5. Air-gap wins over everything in the status.
        assert_eq!(PushStatus::of(Some(&both), true, now), PushStatus::Airgap);
        assert_eq!(PushStatus::of(None, false, now).as_wire(), "dormant");
        reset_relay_state_for_test();
    }

    #[test]
    fn gateway_response_reason_reads_the_error_code() {
        let r = |b: &str| GatewayResponse { call_voip: false, call_aps: false, status: 403, body: b.into(), s0: true, s1: false, s2: false }.reason();
        assert_eq!(r(r#"{"error":{"code":"suspended"}}"#), "suspended");
        assert_eq!(r(r#"{"error":"unknown_token"}"#), "unknown_token");
        assert_eq!(r(r#"{"code":"subdomain_not_owned"}"#), "subdomain_not_owned");
        assert_eq!(r("not json"), "HTTP 403");
    }

    #[test]
    fn dispatch_splits_at_the_gateway_device_cap() {
        let s = MockSender::new(serde_json::json!({ "results": [] }));
        let cloud = K2Cloud::with_sender("https://push.k2.dev", "gw", s.clone());
        let devices: Vec<_> = (0..(MAX_DEVICES_PER_CALL + 1)).map(|i| dev(&format!("split-{i}"))).collect();
        cloud.dispatch(&thread_event(ThreadMsgKind::Text, 1, "c-split"), "owner", &devices).expect("send");
        let calls = s.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].2["devices"].as_array().expect("devices").len(), MAX_DEVICES_PER_CALL);
        assert_eq!(calls[1].2["devices"].as_array().expect("devices").len(), 1);
        cloud.dispatch(&thread_event(ThreadMsgKind::Text, 1, "c-split"), "owner", &[]).expect("no devices");
        assert_eq!(s.calls().len(), 2, "no devices, no call");
    }

    // ── Thread push previews (0.46.1) ────────────────────────────────

    fn previewed(kind: ThreadMsgKind, count: u32, preview: &str) -> PushEvent {
        match thread_event(kind, count, "c-preview") {
            PushEvent::ThreadPost(t) => PushEvent::ThreadPost(ThreadPush { preview: preview.into(), ..t }),
            _ => unreachable!(),
        }
    }

    fn dev_previews(token: &str, previews: bool) -> crate::push_devices::PushDevice {
        crate::push_devices::PushDevice { previews, ..dev(token) }
    }

    /// One text post shows its preview; a choice card shows its question;
    /// a secret card NEVER shows content, even if a preview was set; an
    /// empty preview falls back to the generic line.
    #[test]
    fn thread_bodies_show_the_preview_except_for_secrets() {
        let text = "Build is green. Ready to ship.";
        assert_eq!(previewed(ThreadMsgKind::Text, 1, text).body(), text);
        assert_eq!(
            previewed(ThreadMsgKind::Choice, 1, "Ship 0.46.1 tonight?").body(),
            "Ship 0.46.1 tonight?"
        );
        let secret = previewed(ThreadMsgKind::Secret, 1, "the token is hunter2");
        assert_eq!(secret.body(), "Asks for a secret");
        assert!(!secret.has_preview());
        let stamp = PushStamp { subdomain: "rosita".into(), instance_id: TEST_INSTANCE.into() };
        assert!(
            !K2Cloud::payload(&secret, &stamp, TEST_KEY).to_string().contains("hunter2"),
            "a secret's text never rides a payload"
        );
        assert_eq!(previewed(ThreadMsgKind::Secret, 3, "hunter2").body(), "3 new messages");
        assert_eq!(previewed(ThreadMsgKind::Text, 1, "   ").body(), "New message in Thread");
        assert_eq!(previewed(ThreadMsgKind::Choice, 1, "").body(), "Asks you to choose");
        // The data object is unchanged by a preview (no text in `data`).
        let p = K2Cloud::payload(&previewed(ThreadMsgKind::Text, 1, text), &stamp, TEST_KEY);
        assert_eq!(p["body"], text);
        assert!(!p["data"].to_string().contains("Ready to ship"), "the preview rides `body` only");
        // 13 keys + thread-read-v1's unreadTotal / waitingTotal (numbers, never text).
        assert_eq!(p["data"].as_object().expect("data").len(), 15);
        assert_eq!((p["data"]["unreadTotal"].as_str(), p["data"]["waitingTotal"].as_str()), (Some("4"), Some("1")));
    }

    /// Coalesced: "N new messages · <latest preview>", 140 chars at most;
    /// no preview → today's "N new messages".
    #[test]
    fn coalesced_bodies_lead_with_the_count_and_fit_140() {
        assert_eq!(
            previewed(ThreadMsgKind::Text, 4, "All tests pass.").body(),
            "4 new messages · All tests pass."
        );
        assert_eq!(previewed(ThreadMsgKind::Text, 4, "").body(), "4 new messages");
        let long = preview::message_preview(&"lorem ipsum ".repeat(30));
        assert!(long.chars().count() > preview::PREVIEW_MAX_CHARS - 12 && long.ends_with('…'), "{long}");
        let body = previewed(ThreadMsgKind::Choice, 12, &long).body();
        assert!(body.starts_with("12 new messages · lorem ipsum"), "{body}");
        assert!(body.chars().count() <= preview::PREVIEW_MAX_CHARS, "{} chars: {body}", body.chars().count());
        assert!(body.ends_with('…'), "{body}");
    }

    /// Per-device previews: one push with a preview splits into the
    /// preview payload (devices with previews on) and the generic payload
    /// (devices with previews off) — two gateway calls, each device in
    /// exactly one. All on / all off / no preview → one call.
    #[test]
    fn per_device_previews_split_the_payloads() {
        let text = "Deployed to staging. Smoke tests next.";
        let event = previewed(ThreadMsgKind::Text, 1, text);
        let devices = vec![
            dev_previews("pv-on-1", true),
            dev_previews("pv-off-1", false),
            dev_previews("pv-on-2", true),
        ];
        let s = MockSender::new(serde_json::json!({ "results": [] }));
        let cloud = K2Cloud::with_sender("https://push.k2.dev", "gw", s.clone());
        cloud.dispatch(&event, "owner", &devices).expect("send");
        let calls = s.calls();
        assert_eq!(calls.len(), 2, "one call per payload variant");
        let tokens = |c: &serde_json::Value| -> Vec<String> {
            c["devices"].as_array().expect("devices").iter().map(|d| d["token"].as_str().expect("t").to_string()).collect()
        };
        assert_eq!(calls[0].2["payload"]["body"], text);
        assert_eq!(tokens(&calls[0].2), vec!["pv-on-1", "pv-on-2"]);
        assert_eq!(calls[1].2["payload"]["body"], "New message in Thread");
        assert_eq!(tokens(&calls[1].2), vec!["pv-off-1"]);
        assert!(!calls[1].2.to_string().contains("staging"), "no text reaches a previews-off device");
        // Same collapse id, so either banner replaces the last.
        assert_eq!(calls[0].2["payload"]["collapseId"], calls[1].2["payload"]["collapseId"]);

        assert_eq!(K2Cloud::payload_groups(&event, &devices[..1]).len(), 1, "all on: one call");
        let off = [dev_previews("x", false), dev_previews("y", false)];
        let groups = K2Cloud::payload_groups(&event, &off);
        assert_eq!(groups.len(), 1, "all off: one call");
        assert_eq!(groups[0].0.body(), "New message in Thread");
        let plain = thread_event(ThreadMsgKind::Text, 1, "c-preview");
        assert_eq!(K2Cloud::payload_groups(&plain, &devices).len(), 1, "no preview: one call for everyone");
        assert!(K2Cloud::payload_groups(&event, &[]).is_empty());
        // A secret never splits: nothing to hide.
        let secret = previewed(ThreadMsgKind::Secret, 1, "hunter2");
        assert_eq!(K2Cloud::payload_groups(&secret, &devices).len(), 1);
    }

    /// TP29: one dispatch per person, each saying whose it is; nobody's
    /// devices or name ride another person's call.
    #[test]
    fn untargeted_send_is_one_dispatch_per_login_with_its_principal() {
        let _db = crate::db::scoped_for_test();
        crate::push_devices::upsert_device("p-own", "apns", "tok-own", "owner").expect("owner device");
        crate::push_devices::upsert_device("p-gina", "fcm", "tok-gina", "gina").expect("gina device");
        let s = MockSender::new(serde_json::json!({ "results": [] }));
        K2Cloud::with_sender("https://push.k2.dev", "gw", s.clone())
            .send(&PushEvent::ProjectMessageCreated { project_name: "Apollo".into(), group_id: "g".into() })
            .expect("send");
        let calls = s.calls();
        assert_eq!(calls.len(), 2, "one call per person");
        let owner_key = crate::read_state::badge_key_for_shared("owner");
        let gina_key = crate::read_state::badge_key_for_shared("gina");
        assert_ne!(owner_key, gina_key);
        for (_, _, body) in &calls {
            assert!(body["payload"]["data"].get("principal").is_none(), "never a name: {body}");
            let key = body["payload"]["data"]["badgeKey"].as_str().expect("badgeKey");
            let principal = if key == owner_key { "owner" } else { assert_eq!(key, gina_key); "gina" };
            let tokens: Vec<&str> = body["devices"]
                .as_array()
                .expect("devices")
                .iter()
                .map(|d| d["token"].as_str().expect("token"))
                .collect();
            assert_eq!(tokens, vec![format!("tok-{}", if principal == "owner" { "own" } else { "gina" })]);
            let other = if principal == "owner" { "gina" } else { "owner" };
            assert!(!body.to_string().contains(&format!("\"{other}\"")), "{other} leaked into {principal}'s call");
        }
    }
}

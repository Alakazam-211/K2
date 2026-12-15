// Feature keys a daemon REPORTS in `/boot-status` `features` (Home M5).
//
// The version gates in `server-capabilities.ts` cannot tell main from the
// last release: both carry the same version string until the next cut. A
// behaviour a client must not guess at (e.g. whether `sessions/v2/spawn`
// honours `attach_only`) is therefore read from the list the daemon sends.
// `ServerScope.serverSupports` accepts these keys too (`kessel/server-scope`).
// Kept out of `server-capabilities.ts` so suites that mock that module still
// get the real registry.

/**
 * Feature keys the daemon REPORTS in `/boot-status` `features`, for what the
 * version string cannot tell apart (main and the last release share it).
 * A server that does not list the key — or reports no `features` at all,
 * like every daemon before the key was added — does not have it.
 */
export const REPORTED_FEATURES = {
  /** `sessions/v2/spawn` honours `attach_only`: a live session is returned
   *  as-is, anything else is `404 session_not_live`. Released daemons up to
   *  0.41.6 ignore the field and would SPAWN, so a view-only room on such a
   *  server never spawns a tab it has not seen live (`lib/room-spawn.ts`). */
  'spawn-attach-only': 'spawn-attach-only',
  /** `GET /cli/feedback/list-all` exists and `waiting-count` counts only
   *  tickets on a registered workspace. The Tickets page reads the host-wide
   *  list in one GET (with a "Workspace removed" group); a server without
   *  the key shows the badge as a dimmed `?` (prd-tickets-badge-orphans). */
  'tickets-list-all': 'tickets-list-all',
  /** `GET /cli/feedback/waiting-count` counts waiting + needs_discussion
   *  and takes `me=1`: only tickets assigned to the calling login, the
   *  board's "Waiting on me" count. The Tickets badge sends `me=1` only to
   *  a server with this key; an older one keeps its host-wide count. */
  'tickets-badge-me': 'tickets-badge-me',
  /** `GET /cli/feedback/list-all` takes `me=1`: only tickets assigned to the
   *  calling login, its names worked out from the token (never the request).
   *  Home Tickets asks each server with this key; an older one gets
   *  `list-all` filtered in the client by whoami's `ticketMe`. */
  'tickets-list-me': 'tickets-list-me',
  /** Home sync keeps `project` items (0349): the projects a person added to
   *  Home from other servers. Without it on the home server, those items
   *  stay on this device until it updates. */
  'homes-projects-v1': 'homes-projects-v1',
  /** `GET /cli/thread/latest?addrs=` (prd-zen-mode-v1 Z41): the newest
   *  Thread item per addr in one request, for Zen's list previews. A server
   *  without the key gets one `GET /cli/thread?addr=&limit=1` per row. */
  'thread-latest': 'thread-latest',
  /** prd-daemon-activity-and-thread-working-v1 RL8/A34: the daemon owns agent
   *  activity (`activity_changed` + `GET /cli/activity/snapshot`). A client
   *  renders those rows; a server without the key gets RL13 (its
   *  `session_activity_changed` stream as-is). */
  'daemon-activity': 'daemon-activity',
  /** prd-zen-user-widgets-v2 UWB12a: `POST /cli/thread/post` takes
   *  `origin: {widget, garden}` on a person's own post (via=compose) from a
   *  Garden widget; the daemon stores it on the doc as `widget` and keeps the
   *  post out of the compose history. Send `origin` only to servers that
   *  list this key (an older server refuses nothing but drops the field and
   *  records the post in compose history). */
  'thread-widget-origin': 'thread-widget-origin',
  /** prd-thread-push-notifications-v1 §5.6: Thread push notifications are
   *  live on this server (`/cli/notify/*` routes, the agent-post trigger,
   *  `notify_prefs_changed`, and `viewing` frames on the overlay socket).
   *  It does NOT mean the server can reach the relay (`push` in
   *  `GET /cli/notify/prefs` says that). Settings → Notifications, the
   *  Agent tab's phone switch and the viewing sender all hide without it. */
  'thread-push-v1': 'thread-push-v1',
  /** Local Grok Bots (0.45.7): `/cli/grokbots/*` and `grokbots_changed`.
   *  A server without the key shows no Grok Bot rows and no Settings page. */
  'grokbots-v1': 'grokbots-v1',
  /** prd-board-tab-v1: `/cli/board/file/*`. Listed only while the server's
   *  `board_file_preview` is on; without it a `.k5board` shows its card and
   *  the + menu has no Board row. */
  'board-file-v1': 'board-file-v1',
  /** plan-agent-status-unify-v1 D1/D2 (0.46.0): activity rollups carry
   *  `live` (live PTYs, 0 = reaped) and `busy` (mid-turn or subagents
   *  running), and `presence/summary` `agentActivity` carries `heartbeat`,
   *  `live`, `busy`, `counts` plus idle entries. Without it the renderer
   *  keeps its own live-session set and reads working from
   *  `counts.working`; a missing `live` is unknown, never 0. */
  'activity-live-busy': 'activity-live-busy',
  /** agent-unread-tickets-v1 (0.46.4): `presence/summary` `agentActivity`
   *  entries carry the caller's `unread` / `waiting` / `muted` on that
   *  agent's Threads and its `ticketsWaiting` / `ticketsWaitingMe` (idle
   *  workspaces with any listed too). A remote Home row draws its unread
   *  and ticket badges only from a server with this key; an older server's
   *  rows show none (never guessed). */
  'agent-unread-tickets-v1': 'agent-unread-tickets-v1',
  /** thread-read-all-v1 (0.46.5): `POST /cli/thread/read-all {agent |
   *  projectId}` marks every Thread of one agent read for the caller (an
   *  agent row's badge sums them all, earlier chats' Threads included).
   *  "Mark all as read" on an agent row shows only for a server with it. */
  'thread-read-all-v1': 'thread-read-all-v1',
  /** prd-mobile-dev-v1 M-A13 (0.46.6): this server can run at least one
   *  device lane (`/cli/sim/*`, `/cli/sim/stream`, `open_mobile`). Without
   *  it the + menu has no Mobile, ⌘⇧M does nothing and `open_mobile` opens
   *  no tab, so no box shows a dead tab. `GET /cli/sim/status` lists the
   *  lanes. */
  'mobile-sim-v1': 'mobile-sim-v1',
  /** prd-remote-desktop-tab-v1 §5 (0.46.11): the `/cli/desktop/*` routes
   *  exist (`desktop_state`, `open_desktop`). Without it the + menu has no
   *  Desktop, Settings has no Remote Desktop page, and a saved Desktop tab
   *  says to update K2 on that computer instead of dialling. */
  'remote-desktop-v1': 'remote-desktop-v1',
  /** 0.46.17 (`boot_status.rs` `FEATURE_SANDBOX_MICROVM`): this server can
   *  run a sandboxed session (a microVM cell). Listed only there. Without
   *  it the + menu never offers "open in sandbox" (Option-click opens the
   *  preset normally), since the server would refuse it. */
  'sandbox-microvm-v1': 'sandbox-microvm-v1',
  /** prd-linux-virtual-desktop-v1 LD-16 (0.46.12): a Linux daemon with the
   *  virtual desktop routes (start, stop, setup, list, env). Without it the
   *  Desktop tab shows no Start, Set up or picker, and Settings has no
   *  "Allow a virtual desktop" row. */
  'virtual-desktop-v1': 'virtual-desktop-v1',
  /** thread-read-v1 (0.46.1): per-person unread counts for Threads and
   *  project chats. `GET /cli/thread/unread`, `POST /cli/thread/read`,
   *  `POST /cli/project-group/read`, `POST /cli/thread/mute`, the
   *  `thread_read` / `project_read` frames, and `unread` / `waiting` /
   *  `muted` on `thread/latest` and `project-group/list` rows. Without it
   *  the client shows no unread dots and never posts a read
   *  (`stores/unread.ts`). */
  'thread-read-v1': 'thread-read-v1',
  /** homes-sync-v1 (0.46.1): `/cli/me/homes*` (a person's Homes synced
   *  between their devices), the person-scoped `homes_changed` /
   *  `homes_device_removed` frames and `serverId` on `/boot-status`. The
   *  desktop syncs its Homes with its own daemon only when it lists this. */
  'homes-sync-v1': 'homes-sync-v1',
  /** stash-sync-v1 (0.46.7): `/cli/me/stash*` (a person's prompt stash
   *  synced between their devices, records only, no file bytes) and the
   *  person-scoped `stash_changed` frame. Devices are the Homes registry.
   *  The desktop syncs its stash with its own daemon only when it lists
   *  this. */
  'stash-sync-v1': 'stash-sync-v1',
  /** thread-attachments-v1 (0.46.1): file objects on Thread messages.
   *  `attachments` on `POST /cli/thread/post` (`[{path, line?, lineEnd?}]`,
   *  text optional when files ride) and `GET /cli/thread/attachment`. With
   *  it, files a person picks in the Thread's message box ride the post as
   *  attachments (S4); without it they go in as path text, as before. */
  'thread-attachments-v1': 'thread-attachments-v1',
  /** thread-images-v1 (0.46.3): `GET /cli/thread/attachment?mode=thumb&px=`
   *  answers a picture for an image attachment (SVG sanitized, HEIC
   *  converted where the box can). With it, an image attachment draws as
   *  the picture under the bubble (S3); without it, today's chip. */
  'thread-images-v1': 'thread-images-v1',
  /** thread-message-delete-v1 (0.46.11): `POST /cli/thread/message/delete`
   *  `{addr, id}` deletes a person's own post (the owner: anyone's) and the
   *  doc comes back as a tombstone (`deleted`). With it, the message menu
   *  offers Delete message on your own posts; without it, no such row. */
  'thread-message-delete-v1': 'thread-message-delete-v1',
  /** thread-author-agent-v1 (0.46.13): every Thread post and card says who
   *  sent it. An agent's carries `author: {kind: 'agent', login: <address>}`
   *  (its rows from before carry none); a person's carries theirs whatever
   *  the `via` (`k2 thread` with a person's token is the person, never the
   *  agent). The renderer reads both through `isAgentThreadPost` /
   *  `isPersonThreadPost` (lib/thread-viewer), so it needs no gate. */
  'thread-author-agent-v1': 'thread-author-agent-v1',
  /** thread-reply-to-v1 (0.46.18): `POST /cli/thread/post` takes `replyTo`
   *  (and rev 2's `replyQuote`) and writes the reply from the stored
   *  message, storing `replyTo {seq, cardId?, part?, quote?}`. With it, Reply
   *  to selection sends the snippet as `replyQuote`; without it, the text
   *  form, as before. */
  'thread-reply-to-v1': 'thread-reply-to-v1',
  /** thread-system-notice-v1 (0.46.15): K2's own Thread lines carry
   *  `author: {kind: 'system', login: 'k2'}`, `from: 'k2'` and
   *  `systemNotice: {kind, code, actions?}`, and `POST /cli/thread/resend
   *  {thread, doc}` is Send again on a delivery notice. With it, those
   *  lines draw as K2's system rows (`components/Thread/systemNotice`);
   *  without it, every post stays a bubble. */
  'thread-system-notice-v1': 'thread-system-notice-v1',
  /** thread-delta-v1 (0.46.1): `GET /cli/thread?after_seq=N` answers the
   *  rows after N plus `changed` (rows at or below N rewritten in place:
   *  cards, deletes) and `removed`. With it, a Thread view re-syncs on
   *  focus and reconnect by delta from its last read (`threadDelta.ts`);
   *  without it, it re-reads its whole loaded window. */
  'thread-delta-v1': 'thread-delta-v1',
  /** inbox-catchup-v1 (0.46.3): `POST /cli/thread/catchup` answers many
   *  Threads' deltas (or newest pages) in one call. With it, the desktop
   *  brings its cached Threads (and the top and unread Home rows) up to
   *  date on launch and focus (`chatCatchupRun.ts`); without it, each
   *  Thread re-syncs when opened. */
  'inbox-catchup-v1': 'inbox-catchup-v1',
  /** ticket-attachments-v1 (0.46.6, prd-ticket-attachments-v1): files on
   *  ticket messages. `show` comments carry `id` and `attachments`;
   *  `attachments` on `POST /cli/feedback/comment`; the door
   *  `GET /cli/feedback/attachment?id=&commentId=&n=` (meta, preview, thumb,
   *  range, download). With it the ticket rail draws pictures and takes
   *  files in its message box; without it, chips only and no "+". */
  'ticket-attachments-v1': 'ticket-attachments-v1',
  /** permission-cards-v1 (0.46.3, Beta): listed only while the server's
   *  "Permission cards" switch is on. With it the Thread asks for the
   *  `cards=2` permission card view (`GET /cli/thread`, the overlay socket)
   *  and draws PermissionCard; without it nothing is asked and a permission
   *  card is the daemon's fallback (an ordinary card or line). */
  'permission-cards-v1': 'permission-cards-v1',
  /** prd-permission-card-tiers-v1 §8.3: listed while the server's
   *  `cardTiers` build switch is on. Settings → Access → Permission Cards
   *  draws "Two kinds of card" and the card answer record, and each
   *  agent's Permissions tab draws "Can ask its person" above "Can ask for
   *  admin permission"; without it, today's single rows. */
  'card-tiers-v1': 'card-tiers-v1',
  /** `cardTiers` and the server's `generalCards` are both on: agents may
   *  ask their own person (choices, secrets) on a card. */
  'cards-general-v1': 'cards-general-v1',
  /** The card answer record's read routes (`/cli/cards/answers*`) answer. */
  'card-answers-v1': 'card-answers-v1',
  /** thread-context-v1 (0.46.3 r10): `POST /cli/thread/post` takes the
   *  Board context chip (`context: {text, origin}`) on the person's own
   *  compose post, stores it as the doc's own `context` and gives the agent
   *  K2's quoted line before the `[from]` stamp. Without it the message goes
   *  without the context ("Not sent: <server> is older"), never folded into
   *  the body. */
  'thread-context-v1': 'thread-context-v1',
  /** Markdown multiplayer v1 (vs-live MI18): `/cli/docs/*` serves live
   *  Markdown docs AND the daemon writes them back to their files. Listed
   *  only once both hold; nothing in the renderer reads it until the live
   *  tab (K4), which must still fall back on a socket 404 because a local
   *  daemon reads as supporting every key before `/boot-status` lands. */
  'docs-md-v1': 'docs-md-v1',
  /** prd-multiplayer-cores-settings-v1 §1.1 (0.46.7): the server has the
   *  per-kind multiplayer switches: `GET /cli/docs/cores`, the
   *  `multiplayerCores` key on `settings/update` and `doc_cores_changed`.
   *  Settings → Cores → Multiplayer shows only for a server with it. */
  'docs-cores-v1': 'docs-cores-v1',
  /** post-idempotency-v1 (0.46.8, crates/k2-daemon/src/client_msg_id.rs):
   *  `POST /cli/thread/post` and `POST /cli/project-group/msg` take an
   *  optional `clientMsgId` (1–64 of `[A-Za-z0-9_-]`); a repeat answers the
   *  stored post with `duplicate: true`, a key used in another chat is 409
   *  `client_msg_id_reused`. The id is sent only to a server with it (an
   *  older one drops it); the pending bubble then matches by text. */
  'post-idempotency-v1': 'post-idempotency-v1',
  /** prd-voice-chat-only-members-v1 (0.46.10): the server knows the
   *  `voice_chat` login role ("Voice & Chat only"): `users/add` takes it,
   *  `users/set-role` and `users/set-shares` accept it, and `GET /cli/users`
   *  rows carry `shares`. Settings → Users and Access offers the role only
   *  for a server with it. */
  'voice-chat-role-v1': 'voice-chat-role-v1',
  /** prd-k2-product-feedback-v1 (0.46.11): Send feedback to K2:
   *  `/cli/product-feedback/*` and `product_feedback_status`. Without it the
   *  dialog only offers Copy as text and Alakazam's address. */
  'product-feedback-v1': 'product-feedback-v1',
  /** prd-feedback-screenshot-v1 (0.46.11): one screenshot per feedback:
   *  `POST/GET /cli/product-feedback/screenshot`, `screenshot/forget` and
   *  `send`'s `screenshot: {draftId, sha256}`. The dialog hides Add
   *  screenshot and Attach image for a server without it. */
  'product-feedback-screenshot-v1': 'product-feedback-screenshot-v1',
  /** docs/product-feedback-replies-v1.md (0.46.20): the makers' replies and
   *  statuses: `GET /cli/product-feedback/replies`, `POST replies/read`,
   *  `POST reply` and `send`'s `follows`. The Sent tab shows no news or reply
   *  box, the button no badge and no "Still happening" without it. */
  'product-feedback-replies-v1': 'product-feedback-replies-v1',
  /** Sew 0.9.0 recording in Apps (K2 0.46.11 pin, `boot_status.rs`
   *  `FEATURE_VOICE_RECORD`): App manifests and role lines take
   *  `voice:record`. Settings → User Access offers "Record" only for a
   *  server that lists it. */
  'app-voice-record-v1': 'app-voice-record-v1',
  /** Speed pass P4 (`crates/k2-daemon/src/response_wire.rs`): `GET
   *  /cli/projects/list` carries an ETag and answers 304 with no body to a
   *  matching `If-None-Match` header or `if_none_match` query parameter.
   *  The projects store sends its stored list's tag only to a server with
   *  it. */
  'projects-etag': 'projects-etag',
  /** prd-home-people-channels-v1 (0.46.13): people and channels on Home:
   *  `/cli/home-chat/*` and `WS /cli/home-chat/events`. Listed only while
   *  the server's `homeChat` switch is on and Sew runs there. Home's Add
   *  picker offers Add a person, New channel and Add a channel only then. */
  'home-chat-v1': 'home-chat-v1',
  /** prd-home-chat-pushes-v1 (0.46.15): phone pushes for Home chat.
   *  `/cli/home-chat/notify` (+ `/set`), `/cli/home-chat/push-prefs` (+
   *  `/set`), the `{"t":"viewing"}` lease frames a client sends on `WS
   *  /cli/home-chat/events` and the daemon's `notify` frame. Listed only
   *  while the owner's `homeChatPush` switch is on and Home chat runs. The
   *  chat header's Notify menu and the viewing lease show and run only then. */
  'home-chat-push-v1': 'home-chat-push-v1',
  /** contract-home-chat-attachments-v1 (0.46.18): files in Home DMs and
   *  channels: `/cli/home-chat/uploads/*`, `send` `attachments`, `GET
   *  /cli/home-chat/file`, `attachments_updated` frames. Listed beside
   *  `home-chat-v1`. The box's "+" attaches, and messages draw their files,
   *  only then. */
  'home-chat-attachments-v1': 'home-chat-attachments-v1',
  /** Typing in agent Threads: the overlay socket carries `{"t":"typing",
   *  "thread"}` from a person's composer and `collection: "typing"` frames
   *  to the Thread's other readers. Without it the composer sends nothing
   *  and the typing line under the box stays empty (lib/thread-typing). */
  'thread-typing-v1': 'thread-typing-v1',
  /** prd-postal-in-k2-v1 §5.5 (P34): Postal (Beta), the local half:
   *  `/cli/postal/*` (status, friends, claim, invite, decide, remove,
   *  block). Listed only while the server's Postal switch is on (off by
   *  default). The workspace Postal tab shows only then. */
  postal: 'postal',
  /** ticket-thread-v1 (0.46.17): a ticket's discussion is a Thread
   *  conversation (`ticket:<id>`), read and posted through the Thread
   *  routes with the ticket's own rules. With it the ticket column draws
   *  the Thread pane and floating header, with the ticket's agent terminal
   *  as its drawer, and no Thread | Agent tabs; without it the old column
   *  (Feedback/ticket-thread-contract.ts). */
  'ticket-thread-v1': 'ticket-thread-v1',
  /** project-chat-thread-v1: a project's chat is a Thread conversation
   *  (`project:<group id>`), read and posted through the Thread routes with
   *  the project's rights. With it the Projects page draws the Thread pane
   *  on it; without it the old panel
   *  (Projects/project-chat-thread-contract.ts). */
  'project-chat-thread-v1': 'project-chat-thread-v1',
  /** prd-link-previews-v1: Thread docs may carry `linkPreview` (text fields
   *  and an image ref), the picture is read through
   *  `GET /cli/thread/link-preview-image`, a person's message box asks
   *  `POST /cli/link-preview/fetch` for a preview, and `thread/post` takes
   *  `linkPreview`. Without it: no card, no chip and no field
   *  (lib/link-preview). */
  'link-preview-v1': 'link-preview-v1',
  /** prd-heartbeat-when-v1 S6 + the Jobs UI (0.46.19): `/cli/jobs/list|show|logs`
   *  answer Members read-only and carry `canManage`, `canPauseAll`,
   *  `pausedAt`, `scheduleText`, run `stoppedBy` / `slotAt` / `startError`,
   *  `show?runs=`, the log's `capped`, and the `jobs_changed` event. The
   *  drawer's Jobs section and Settings → Logs → Jobs show only then. */
  'jobs-ui-v1': 'jobs-ui-v1',
  /** prd-k5-admin-agent-v3 §6.3: listed only while the server's Admin
   *  Agents switch reads on (fail closed). The Agent tab's admin-agent row
   *  is drawn only then. */
  'admin-agents-v1': 'admin-agents-v1',
  /** prd-k5-admin-agent-v3 C-16: `first-run/kessel` takes
   *  `adminAgent` with the Owner's password up front
   *  (`adminAgentConfirmToken`). The Kessel sheet's "Your other agents"
   *  line shows only then. */
  'admin-agent-setup-v1': 'admin-agent-setup-v1',
  /** plan-kessel-polish-windows-redraw-v2 §B.1 (R1, 0.47.6): the terminal
   *  grid socket answers `{"action":"resync"}` with a fresh full snapshot
   *  for that connection. A pane refreshes a live socket in place only on a
   *  server that lists it (`kessel-term/gridResync.ts`); elsewhere it
   *  reopens the socket as before. */
  'grid-resync-v1': 'grid-resync-v1',
} as const

export type ReportedFeatureKey = keyof typeof REPORTED_FEATURES

export function isReportedFeature(feature: string): feature is ReportedFeatureKey {
  return Object.prototype.hasOwnProperty.call(REPORTED_FEATURES, feature)
}

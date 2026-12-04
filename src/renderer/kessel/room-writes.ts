// Home M5 — what a usable remote room may write on its server
// (prd-home-multi-server-client MS38 writes, MS42, MS72; plan M5).
//
// A remote room on Home runs on `remoteRoomScope(B)`: every request goes to
// B with B's login, never to the window's server. On top of that the request
// layer (`assertScopeMayWrite`) sends a write ONLY when its route is listed
// here. The list is the room's own work on its server — typing and terminal
// control, its tab layout, closes, its chat history, its files, its pinned
// chat, its heartbeats, its worktrees. It is deliberately not a blanket open:
// projects/delete, presets, settings, people, mail, publish, API keys,
// sandbox/open (owner token only), Finder or a browser on the daemon's
// machine (`fs/open-finder`, `fs/open-external` — a link clicked in a room
// opens on this computer, `lib/terminal-link-open.ts`) and every other route
// stay refused from a room. Those are server management: "Open B's server"
// (switch) does them (plan decision 6).
//
// The former GET-shaped verbs (heartbeat/launch, heartbeat/enable,
// workspace/set-chat-session, agents/lock) are POST-only since 0.44.4 and go
// out through `daemonCliPostQuery`, which does not run the room check; their
// call sites check `assertScopeMayWrite` / `scopeMayWrite` themselves.
//
// This computer's Tauri commands are a separate gate (`lib/local-only-
// actions.ts`, MS57/MS67): a remote room runs none of them.
//
// Adding a route: say why a room needs it, and make sure the code that sends
// it uses the ROOM's scope (`room.scope`), never `primaryScope()`.
//
// Thread cards (0.47.0 audit): every answer a card in a room sends to a
// person on B is here (`thread/answer`, `thread/void`, the permission
// note / undo, the confirm, a secret handoff's decide, Postal's decide). Two
// card steps post a server setting first and stay off: the PIN card's
// `publish/visibility` (any site's visibility) and the GitHub access card's
// `compute/git-access/setup` (a credential into B's vault). Those cards say
// "Answer this on B" with an Open link (`CardAnswerOnServer`) instead.

/** route → why a remote room sends it to its own server. */
import { PRODUCT_NAME } from '@/lib/brand'

export const ROOM_WRITES: Readonly<Record<string, string>> = Object.freeze({
  // Keep-alive (MS39).
  'projects/activate': 'tells B the room is open, so B does not reap the workspace',

  // Terminals: real spawns for new tabs and splits, closes, refresh.
  'sessions/v2/spawn': 'a pane starts or attaches its session on B (new tabs and splits spawn)',
  'sessions/v2/close': 'a tab close ends its session on B (reason tab_close, MS42)',
  'sessions/v2/refresh': 'the session chrome refresh restarts a session on B',
  'terminal/pin-size': 'the tab menu pins a session size on B',
  'terminal/send-message': 'compose, Chat about and chat-history sends type into a session on B',
  'workspace/ensure-pinned-chat': 'the pinned Chat starts B’s canonical chat session',
  'agent/harness': 'the pinned Chat menu moves B’s pinned chat to another harness (B checks the login is owner or Admin)',
  'session/set-surfaced': 'closing a heartbeat tab minimizes it on B instead of killing it',
  'agents/ensure-cli': 'an agent launch (+ menu, Ctrl+1–9) makes sure that CLI is ready on B',
  'workspace/set-chat-session': 'picking a chat for the pinned Chat on B (call site checks the room write)',
  'agents/lock': 'the pinned Chat / worktree chat claims its agent lock on B (call site checks the room write)',
  // Legacy (Alacritty) terminal panes, daemon-owned on B.
  'terminal/create': 'a legacy terminal pane starts on B',
  'terminal/kill': 'a legacy terminal pane closes on B',
  'terminal/kill-foreground': 'Ctrl+C on a legacy pane’s foreground job on B',
  'terminal/resize': 'a legacy pane resizes its PTY on B',
  'terminal/set-focus': 'a legacy pane reports focus to B',
  'terminal/scroll': 'a legacy pane scrolls on B',
  'terminal/lifecycle-write': 'a legacy pane writes its lifecycle marker on B',

  // The tab layout (MS42: baseRevision, 409 then merge).
  'workspace-layouts/save': 'the room saves B’s tab layout with the revision check',
  'workspace/set-tab-title': 'a tab rename on B',

  // Chat history.
  'chat/rename': 'rename a chat on B',
  'chat/release-names': 'release a chat’s old names on B',
  'chat/archive': 'archive a chat on B',
  'chat/restore': 'restore an archived chat on B',
  'chat/toggle-pin': 'pin a chat on B',
  'chat/continue-seed': 'continue a chat in a new session on B',
  'sandbox/reopen': 'reopen a sandboxed chat from B’s chat history',

  // Files in B's workspace (drag and drop within B; never across servers).
  'fs/create': 'new file or folder in B’s workspace',
  'fs/rename': 'rename in B’s workspace',
  'fs/delete': 'delete (to B’s trash) in B’s workspace',
  'fs/move': 'drag and drop within B’s workspace',
  'fs/copy': 'copy within B’s workspace',
  'fs/duplicate': 'duplicate within B’s workspace',
  'fs/untitled-name': 'a new file tab on B gets a name free on B’s disk (a read sent as POST)',
  'fs/create-untitled': 'a new file tab’s first save on B, which never overwrites',
  'fs/write-file': 'save a file tab on B',
  'board/file/create': 'the + menu makes a new board in the workspace on B',
  'board/file/start': 'a Board tab fills an empty .k5board on B, when the person asks',
  'board/file/save': 'a Board tab saves its edits on B, as ops the daemon checks',
  'board/file/blob/put': 'a picture dropped on a Board tab is staged on B before its save',
  'board/file/copy': 'Save a copy of a board on B, keeping edits when the file has a problem',
  'board/file/copy/rescue': 'Save a copy on B of a board whose file is gone',
  'board/file/held/resolve': 'a person lets a held edit go, or takes the other side',
  'board/file/held/mine': 'a held edit of a deleted object keeps the whole object on B',
  'board/file/verb': 'one friendly board verb on a .k5board on B, as an agent sends it',
  'board/file/merge': 'merging a returned copy into a .k5board on B',
  // The any-file panel beside a file tab (a .dxf, .obj, .psd … on B). B
  // stamps the login as the participant and its kit checks each right:
  // restore needs history and edit, the lock edit, a decision only the
  // person the change was made for. Sharing and erasing stay off this list.
  'docs/restore': 'Restore on a version in the file tab’s panel makes it current again on B, as a new version',
  'docs/approve': 'Approve / Decline on a change made for you, in the file tab’s panel on B',
  'docs/lease': 'Take the lock, its renewal while the tab is open, and Release, from the file tab’s panel on B',
  // 0.47.1: what a drawing tab on B shows (its viewport, as a presence
  // region), so B's agent can draw exactly that (`doc view --as`). B's kit
  // records it for this login only.
  'docs/view': 'where a drawing tab on B is looking (its viewport in presence), so B’s agent sees what the person sees',
  // A live text file in the new editors (E4a) on B: B's kit checks the rights.
  'docs/use-theirs': `Use their version after a save outside ${PRODUCT_NAME} merged into a live file on B, as one undoable edit`,
  'docs/say': 'Ask the person or agent holding part of a live file on B, from its Changes row',
  'fs/upload-binary': 'a file dropped on B’s terminal is uploaded to B',
  'fs/upload-chunk': 'a large file dropped on B’s terminal is uploaded to B',
  'fs/compress': 'compress in B’s workspace',
  'fs/compress-cancel': 'cancel a compress on B',
  'fs/extract': 'extract in B’s workspace',
  'fs/extract-cancel': 'cancel an extract on B',
  'fs/search-tree': 'file search in B’s workspace (a read sent as POST)',
  'fs/resolve-links': 'Thread file links: which paths in a message are files in B’s workspace (a read sent as POST)',
  'workspace/resources/add': 'add a Workspace Resource in B’s Files drawer',
  'workspace/resources/remove': 'remove a Workspace Resource in B’s Files drawer',

  // Changes panel on B's checkout.
  'git/stage': 'stage a file in B’s checkout',
  'git/unstage': 'unstage a file in B’s checkout',
  'git/stage-all': 'stage everything in B’s checkout',
  'git/commit': 'commit in B’s checkout',
  'git/discard': 'the Changes tab discards a file in B’s checkout (its copy goes to B’s Trash first)',
  'git/init': 'the Changes tab’s Initialize repository makes B’s workspace root a git repository',
  'git/notes/add': 'a review note on a changed line in B’s checkout',
  'git/notes/update': 'edit your review note on B',
  'git/notes/resolve': 'resolve (or reopen) a review note on B',
  'git/notes/delete': 'delete your review note on B',
  'git/notes/send': 'Send to agent: B delivers the open notes to the room’s agent on B',

  // Heartbeats (row launch and toggle; the scheduler is B's).
  'heartbeat/launch': 'Launch on a heartbeat row fires it on B (call site checks the room write)',
  'heartbeat/enable': 'the heartbeat row toggle on B (call site checks the room write)',

  // The Workspace panel.
  'workspace/set': 'the drawer’s completion bell and Hide API sessions toggle on B',
  'notify/prefs': 'the drawer’s phone toggle sets the caller’s own Thread push for this workspace on B',
  'git/create-worktree': 'New worktree in B’s workspace',
  'workspaces/delete': 'Close Worktree on B',
  'git/remove-worktree': 'Recycle Worktree on B',

  // The top bar while the room is focused (0.43.2 Z16, Z17). Both go to
  // the room's server only; the window's server is never asked instead.
  'usage/subscriptions/refresh':
    'the usage menu re-probes B’s own CLI logins (the client keeps the 15 s stale gate, Z41)',
  'power/keep-awake':
    'Keep awake on B, the machine running the room’s agent; Admin floor on B (Q3), so a Member’s room never sends it',

  // Thread overlay.
  'thread/post': 'post a Thread message to the agent on B',
  'thread/answer': 'answer a Thread ask on B',
  'thread/void': 'void a Thread message on B',
  // thread-message-delete-v1 (0.46.11): B checks that this login sent it
  // (B's owner may delete anyone's) and tells B's agent.
  'thread/message/delete': 'delete a Thread message you sent to the agent on B',
  // Permission cards (Beta, prd-agent-settings-cards-v1 §4.3, §4.4): absent
  // on B while its switch is off. A note is for a login below the card's
  // floor; "Turn off again" is Admin and up (the card's own floor on B).
  'thread/permission-note': 'leave a note for the owner or admin on a permission card waiting on B',
  'thread/permission-undo':
    'Turn off again on a permission card B approved; Admin floor on B, so a Member’s room never sends it',
  // A confirm card's Allow (apps.approve `app-approve`, compute
  // `node-admin`) runs the same confirm Settings does, on B, before
  // `thread/answer` (0.46.6, client papercut 12: refused here, so a room's
  // Allow never reached B). The token is bound to the action, the request
  // id and this login on B, works once within 60 s, and only a route on
  // this list can spend it. Admin floor on B (the card's floor is Owner).
  'vault/confirm/start': 'a permission card’s Allow asks B how this login confirms (Admin floor on B)',
  'vault/confirm/finish':
    'a permission card’s Allow confirms on B (password or the Mac’s sheet), bound to the card’s request; Admin floor on B',
  // A secret another agent sent (prd-accept-cards-from-home-v1 §3.1): the
  // handoff card's Accept / Accept as / Decline / Always accept from. B
  // checks a person (a login, never a passport) and the card's workspace;
  // no confirm. The Settings allow-list editor (`vault/accept-from`) stays
  // off this list: that is server management.
  'vault/incoming/decide':
    'Accept / Decline on a secret handoff card waiting on B; B checks a person (a login, never a passport) and the card’s workspace',
  // A Postal friend request card (`postal.pair.accept`, 0.46.16): "Type
  // their code" posts the code from the other side's screen to B's decide
  // route as this login, before the card's Allow (0.47.0; refused here
  // before, so a room's Accept never reached B). B checks the login (the
  // Owner, or an Admin when the Owner lets Admins answer) and the code.
  // Postal's settings, invites, blocks and removals stay off this list.
  'postal/decide':
    'Accept on a Postal friend request card waiting on B, with the code from the other side; B checks the Owner (or Admins if allowed) and the code',
  'thread/read':
    'reading the room’s Thread marks it read for your login on B (thread-read-v1), so B’s own clients and phone stop counting it',
  'thread/read-all':
    'Mark all as read on B’s agent row reads every Thread of that agent for your login on B (thread-read-all-v1); your own cursors only',

  // Design mode (prd-browser-design-mode-v1 D-A15): the page renders here,
  // the notes go to the room's agent on B (one Thread item + one inject).
  'browser/notes': 'a Design tab sends its page notes to the agent on B (one Thread post)',
  'browser/notes/redeliver': 'Retry delivers an already-posted Design notes item again on B (never a second post)',

  // The Mobile tab (prd-mobile-dev-v1 §3, 0.46.6): the device runs on B for
  // the room's workspace; touch and keys go over B's `/cli/sim/stream`.
  'sim/boot': 'Start on the Mobile tab boots the room’s device on B',
  'sim/stop': 'Stop on the Mobile tab stops the room’s device on B',
  'sim/screenshot': 'the Mobile tab saves a screenshot under .k2/sim/shots/ in B’s workspace',

  // The Desktop tab (prd-remote-desktop-tab-v1 §8). Ask at the Mac only has
  // B's K2 Screen show macOS's permission prompt (or System Settings) to
  // whoever is at B; B refuses it while Remote desktop is off there and for
  // anyone but an Owner. Turning sharing on (`desktop/enable`) stays off
  // this list: that is done at B itself.
  'desktop/ask': `Ask at the Mac on a Desktop tab re-asks B’s ${PRODUCT_NAME} Screen for its macOS permission (Owner on B; refused while B’s switch is off)`,
  'desktop/ticket':
    'a Desktop tab watching B gets its 60 s stream ticket from B; B checks this login (Owners and Admins, a Member only with a grant) and that the switch is on',
})

/** The routes, as the request layer checks them. */
export const ROOM_WRITE_ROUTES: ReadonlySet<string> = new Set(Object.keys(ROOM_WRITES))

// Home M1 — MS79: the "required scope" rule is enforced at module
// boundaries with two ratchets over the renderer source.
//
// 1. Raw daemon transport. `fetch(` and `new WebSocket(` may only appear in
//    the files listed in RAW_TRANSPORT_ALLOWLIST: the scoped request layer
//    itself, and the call sites that predate it (each one resolves creds
//    through `getDaemonWs(scope)` or is not a daemon call at all). A new
//    raw call anywhere else fails this test. Move it into the scoped layer,
//    or add it here with a reason.
// 2. `primaryScope()` callers. In M1 every caller passes the window's
//    primary scope. PRIMARY_SCOPE_CALLERS is the exact list of non-test
//    files that call it. A NEW file fails the test (take a scope argument
//    instead, or add it deliberately); M3/M4 shrink the list as room code
//    takes its scope from the room. A file that stops calling it must also
//    be removed from the list, so the list never goes stale.

import { describe, it, expect } from 'vitest'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')

function walk(dir: string, out: string[]): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) walk(p, out)
    else if (/\.tsx?$/.test(e.name)) out.push(p)
  }
  return out
}

const SOURCE_FILES = walk(RENDERER, [])
  .map((f) => relative(RENDERER, f).split(sep).join('/'))
  .filter((f) => !/\.(ms)?test\.tsx?$/.test(f) && !f.startsWith('test-utils/'))
  .sort()

/** Source with block and line comments removed (crude but enough here:
 *  a `//` only starts a comment at line start or after whitespace). */
function read(f: string): string {
  return readFileSync(join(RENDERER, f), 'utf8')
    .replace(/(^|\s)\/\*[\s\S]*?\*\//g, '$1')
    .replace(/(^|\s)\/\/.*$/gm, '$1')
}

const RAW_TRANSPORT = /(?<![\w.$])fetch\(|new WebSocket\(/

/** file → why a raw `fetch(` / `new WebSocket(` is allowed there. */
const RAW_TRANSPORT_ALLOWLIST: Record<string, string> = {
  // The scoped layer.
  'lib/daemon-cli.ts': 'the scoped /cli/* client (cliFetch, localDaemonCliPost)',
  // MS70: every daemon socket (grid, events, overlay, transcript, chatter)
  // dials through the per-server queue, so no other file constructs one.
  'lib/grid-dial-queue.ts': 'the per-server dial queue for every daemon socket',
  // Window-level connection plumbing (any saved host, by its own creds).
  'components/ConnectionGate.tsx': 'boot-status / session probes for the window host',
  'lib/host-ops.ts': 'per-saved-host ops with that host\'s own creds',
  'lib/host-pool-instance.ts': 'the connection pool\'s status checks and sign-out, each server\'s own creds',
  'lib/remote-warm-ping.ts': 'unauthenticated /boot-status keep-warm ping to a shown remote room\'s own server (scope.httpBase())',
  'lib/remote-session.ts': 'whoami + login for one host id',
  'stores/connect-host.ts': 'login for one saved host',
  'lib/connect-validate.ts': 'add-server validation probe',
  'lib/password-rotation.ts': 'password rotation for one host',
  'web/session-token.ts': 'hosted-web cookie session',
  'web/bundle-version.ts': 'hosted-web HEAD of a static /app/<ver>/ bundle on the edge (not a daemon call)',
  'lib/file-link.ts': 'a file\'s raw bytes on the transfer door, by a short-lived download token the scoped layer minted (no K2 login, no cookie)',
  // Pre-M1 raw daemon calls that resolve creds through getDaemonWs(scope).
  'stores/tabs.ts': 'closeV2Session(scope): v2/close on the room\'s own scope (M3, MS42)',
  'kessel-term/TerminalPane.tsx': 'v2 spawn (M4 gives the pane a scope prop)',
  'components/Settings/sections/access-audit-api.ts': 'raw /cli fetch via getDaemonWs(scope)',
  'components/Settings/sections/CompanionSection.tsx': 'raw /cli fetch via getDaemonWs(scope)',
  'components/Settings/shared/phone-pairing-api.ts': 'raw /cli fetch via getDaemonWs(scope) (its 401 password_invalid must not reach the shared re-auth path)',
  'components/Settings/sections/DomainsSection.tsx': 'raw /cli fetch via getDaemonWs(scope)',
  'components/Settings/sections/K2ConnectSection.tsx': 'raw /cli fetch via getDaemonWs(scope)',
  'components/Settings/sections/admin-access-api.ts': 'Admin Access users/whoami via getDaemonWs(primaryScope()), moved out of K2ConnectSection',
  'hooks/useTunnelUrls.ts': 'raw /cli fetch via getDaemonWs(scope)',
  'lib/federation.ts': 'raw /cli fetch via getDaemonWs(scope)',
  'lib/daemon-settings.ts': 'settings fetch via getDaemonWs(scope)',
  'lib/app-update-driver.ts': 'local app-update driver',
  // Not daemon calls.
  'components/Settings/lib/k2-account.ts': 'Supabase account API, not a daemon',
  'components/Settings/lib/account-db-daemon.ts': 'raw /cli/tunnel/config fetch via getLocalDaemonWs() (the account session is this machine\'s, like the Tunnel panel)',
  // 0.45.4 compute: the K2 account's enroll-ticket endpoint (k2.dev), not a daemon.
  'components/Settings/lib/compute-account.ts': 'K2 account enroll-ticket API, not a daemon',
  'components/Settings/preview-code.ts': 'example code inside a prompt string',
  'hooks/useGit.ts': 'a local function named fetch (git refresh)',
  'dev/room-frame-probe.ts': 'dev-only P1.5 probe, not shipped',
  'lib/zen/zen-lib-loader.ts':
    "Zen widget library: reads the bundled files from the app's own origin (/zen-lib/), not a daemon call; downloads go through daemonCli on the local scope",
  'dev/zen-spike-s0.ts':
    'Zen v2 S0 spike (VITE_K2_ZEN_SPIKE=s0 builds only): reads its own page CSP header; the rest are probes inside the sealed frame',
}

const PRIMARY_SCOPE_CALLERS: readonly string[] = [
  'App.tsx',
  'components/AIFileEditor/AIFileEditor.tsx',
  'components/AgentPersonaEditor/AgentPersonaEditor.tsx',
  'components/ConnectionGate.tsx',
  // Home M4: window-level surfaces about the window's own server.
  'components/FocusWindow/FocusWorkspaceHeader.tsx',
  'components/Feedback/FeedbackPage.tsx',
  // OA5: the Mail page and the Email Reader Log read the window's own server.
  'components/Mail/MailReaderHost.tsx',
  'components/Settings/sections/MailReaderLogSection.tsx',
  'components/Settings/sections/inbox-watchers-batch.ts',
  // Tickets live on the window's own server: the chat rail and "me".
  'components/Feedback/TicketAgentTerminal.tsx',
  'components/Feedback/feedback-api.ts',
  // The window's server is the default when no Home view names another.
  'components/Feedback/ticket-scope.tsx',
  'components/Feedback/useTicketMe.ts',
  'components/FileViewerPane/CodeEditor.tsx',
  'components/GitInitDialog/GitInitDialog.tsx',
  'components/GrokBots/GrokBotRows.tsx',
  'components/HeartbeatScheduleDialog/HeartbeatScheduleDialog.tsx',
  // 0.46.5 Mark all as read: a Home row on the window's own server reads and
  // marks through it (a row on another server goes through a room scope).
  'components/Home/HomeSidebar.tsx',
  // Setup checklist: the window's own server's list, in both sidebars.
  'components/SetupChecklist/SetupChecklist.tsx',
  // Kessel at first run: the Kessel sheet makes Kessel on the window's own server.
  'components/KesselSheet/KesselSheet.tsx',
  // Agent templates (0.46.12): Create an agent and Save as template work on
  // the window's own server, like the Kessel sheet.
  'components/AgentTemplates/CreateAgentSheet.tsx',
  'components/AgentTemplates/SaveTemplateSheet.tsx',
  'components/MergeDialog/MergeDialog.tsx',
  // 0.46.20 publish.open: the card asks the window's own server to open
  // one of its private sites for this person.
  'components/OpenPrivateSitePrompt.tsx',
  // 0.46.0: the "Your account" setup prompt is about the window's own server.
  'components/OwnerAccountPrompt/OwnerAccountPrompt.tsx',
  // 0.46.8 people's pictures: a chip outside any room (Settings, the top
  // bar on the window's server) reads the window's server, like the
  // window's presence roster it draws. In a room, RoomProvider's scope wins.
  'components/Presence/PresenceChip.tsx',
  'components/Presence/PresenceKickButton.tsx',
  'components/Projects/ProjectChatPanel.tsx',
  'components/Projects/ProjectDashboard.tsx',
  // 0.46.1: the shared icon cache's single-flight GET (was ProjectGroupAvatar).
  'components/Projects/group-icon-cache.ts',
  'components/Projects/ProjectNav.tsx',
  // 0.46.12: the project bar and the nav's project section act on the window's own server.
  'components/Projects/ProjectAgentsSection.tsx',
  'components/Projects/ProjectBar.tsx',
  // The page's state cards (No dashboard → create one), on the base already.
  'components/Projects/ProjectStates.tsx',
  'components/Projects/ProjectSettings.tsx',
  'components/Projects/ProjectsPage.tsx',
  'components/RemoteFolderPicker/RemoteFolderPicker.tsx',
  'components/RenameAgentDialog/RenameAgentDialog.tsx',
  'components/RunningAgentsPanel/RunningAgentsPanel.tsx',
  'components/Settings/ContextCatalogCreator.tsx',
  'components/Settings/CustomThemeCreator.tsx',
  'components/Settings/sections/AgentsSection.tsx',
  'components/Settings/sections/RemoteDesktopSection.tsx',
  // 0.46.11 vault send: the confirm for an agent's standing send grant is
  // about the window's own server's vault (Settings), like the vault rows.
  'components/Settings/sections/HandoffSendAllow.tsx',
  // 0.46.11 Mail tab: whether the window's own server has mail decides
  // whether its own top bar shows the tab (like the other page tabs).
  'components/Mail/mail-tab.ts',
  // 0.46.15 Claude sign-in warning: the owner pop-up is about the window's
  // own server's LLM tokens (shown from App.tsx), like the Settings rows.
  'components/LlmSignInWarning/LlmSignInWarning.tsx',
  // 0.46.16 "Get this server ready for Apps": the owner's one-click card is
  // about the window's own server's App setup, like the Settings App rows.
  'components/AppsReadyOffer/apps-ready-api.ts',
  // The agent-reports card's one host per window: the window's server.
  'components/AgentReports/AgentReportsHost.tsx',
  'components/Settings/sections/AdminAccessDialogs.tsx',
  'components/Settings/sections/AdminAccessPanel.tsx',
  'components/Settings/sections/ApiTokensSection.tsx',
  'components/Settings/sections/api-keys-api.ts',
  // 0.46.5 App phone pairing: an App's phone-app config is about the
  // window's own server (Settings), like app-people-api below.
  'components/Settings/sections/app-pairing-api.ts',
  // 0.46.3 App mobile access: the App's access list, role templates and
  // device sign-in settings are about the window's own server (Settings).
  'components/Settings/sections/app-people-api.ts',
  // 0.46.4 box usage (disk guard Slice B): Settings → Apps → This server's
  // disk bars, trends and clean are about the window's own server.
  'components/Settings/sections/app-resources-api.ts',
  // 0.46.7 Releases: an App's update channels and releases are about the
  // window's own server (Settings).
  'components/Settings/sections/app-updates-api.ts',
  'components/Settings/sections/CanonicalAgentButtons.tsx',
  'components/Settings/sections/CanonicalAgentModal.tsx',
  'components/Settings/sections/CompanionSection.tsx',
  'components/Settings/sections/ContextStackEditor.tsx',
  'components/Settings/sections/DomainsSection.tsx',
  'components/Settings/sections/FanoutConfirmModal.tsx',
  'components/Settings/sections/GeneralSection.tsx',
  'components/Settings/sections/mail-watch-api.ts',
  'components/Settings/sections/OwnerTimezoneRow.tsx',
  // Send feedback to K2 (PF6): the dialog and its settings rows talk to the
  // window's own server, like every other window-level route.
  'components/SendFeedback/SendFeedbackDialog.tsx',
  'components/Settings/sections/SendFeedbackRows.tsx',
  // Settings, Getting started: restart and Kessel's welcome on the
  // window's own server, like the setup list it restarts.
  'components/Settings/sections/GettingStartedSection.tsx',
  'components/Settings/sections/HeartbeatsSection.tsx',
  // Settings → Logs → Jobs (prd-heartbeat-when-v1 §15): every job on the
  // window's own server, like Heartbeats beside it.
  'components/Settings/sections/JobsSection.tsx',
  'components/Settings/sections/K2ConnectSection.tsx',
  'components/Settings/sections/LocalGrokBotsSection.tsx',
  'components/Settings/sections/PeopleSection.tsx',
  'components/Settings/sections/user-access-load.ts',
  'components/Settings/sections/ProjectsSection.tsx',
  // Moved out of ProjectsSection.tsx (0.46.18): the workspace's address cap
  // from the window's own server, as ProjectsSection read it.
  'components/Settings/sections/MailAddressCapLine.tsx',
  'components/Settings/sections/RoleSkillEditor.tsx',
  'components/Settings/sections/SkinAccessSection.tsx',
  'components/Settings/sections/TunnelUrlsPanel.tsx',
  'components/Settings/sections/UserTemplatesSection.tsx',
  'components/Settings/sections/WakeSchedulerSection.tsx',
  // 0.46.9: Settings → General's Update/Restart rows read the window's
  // server's whoami until the role is known.
  'components/Settings/sections/useActiveHostRole.ts',
  // 0.46.0: Settings → General → Your account reads this server's whoami/users.
  'components/Settings/sections/YourAccountRow.tsx',
  'components/Settings/sections/access-audit-api.ts',
  // Admin Access: the people on the window's own server.
  'components/Settings/sections/admin-access-api.ts',
  // 0.46.3: Settings → Apps → This server reads and prepares the window's
  // own server (the box doctor, prepare, engine install).
  'components/Settings/sections/apps-server-api.ts',
  // 0.46.3: an agent's App switches and cores (its workspace card) and
  // Settings → Apps' rows and review note write the window's own server.
  'components/Settings/sections/app-access-api.ts',
  // Settings → Apps → Add an App reads the window's own server's suite App
  // catalog and starts and follows its install jobs.
  'components/Settings/sections/app-catalog-api.ts',
  // 0.45.6 Garden v3: Settings → External Data lists this server's sources.
  'components/Settings/sections/DataSourcesSection.tsx',
  'components/Settings/sections/data-sources-ui.ts',
  // 0.46.3: Settings → Gardens matches each Garden's source addresses to
  // the sources of the window's server (the External Data list above).
  'components/Settings/sections/ZenGardensAccessPage.tsx',
  'components/Settings/shared/AgentAccountsColumn.tsx',
  'components/Settings/sections/data-api.ts',
  'components/Settings/sections/email-api.ts',
  // Settings → Vault is the window's server, like the other Settings pages.
  'components/Settings/sections/vault-api.ts',
  // 0.45.4 Settings → Tickets: the window's server's ticket rules.
  'components/Settings/sections/tickets-settings-api.ts',
  // 0.45.4 Settings → Compute: the window's server's nodes and grants.
  'components/Settings/sections/compute-api.ts',
  // 0.45.5 Settings → Compute approvals (node admin S10): the window's
  // server's held admin requests.
  'components/Settings/sections/compute-admin-api.ts',
  // 0.46.17 Settings → Compute → CI on K2 Compute: the owner-only switch
  // reads the viewer's role on the window's server (auth/whoami).
  'components/Settings/sections/ci-preview-api.ts',
  // 0.46.3 Settings → Access → Permission Cards (Beta): the window's
  // server's switches, agents and requests waiting on you.
  'components/Settings/sections/permission-cards-api.ts',
  // 0.46.20 card tiers (S4): Settings shows the window's server's general
  // cards switch, its agents' card settings and its answers record, and
  // reads that server's /boot-status for `card-tiers-v1`.
  'components/Settings/sections/card-tiers-api.ts',
  // S32 K27 Settings → Chat Hosting: the window's server's Sew install, and
  // its `sew_changed` refetch event.
  'components/Settings/sections/sew-api.ts',
  // Settings → User Access and User Templates: every App on the window's
  // own server, for naming what people can use.
  'components/Settings/sections/user-access-api.ts',
  'components/Settings/sections/SewSection.tsx',
  // Voice rooms §4.5: Settings → Voice Rooms is the window's own server (its
  // count, names and refetch event), like Chat Hosting above. App remounts
  // on a server switch, so the page never holds another server's list.
  'components/Settings/sections/VoiceRoomsSection.tsx',
  // 0.45.4 federation: peer-list change events for the window's server.
  'components/Settings/sections/ConnectionsSection.tsx',
  // 0.45.5 Settings → Notifications (Thread push): the window's server's
  // push prefs, its `thread-push-v1` feature, and its refetch event.
  'components/Settings/sections/NotificationsSection.tsx',
  'components/Settings/sections/notify-api.ts',
  'components/Settings/sections/useNotifyPrefs.ts',
  // 0.46.1 Settings → App Approvals (door S20): the window's server's held
  // App requests.
  'components/Settings/sections/app-approvals-api.ts',
  // 0.46.9 Settings → Compute → package requests (self-serve environments
  // S3): the window's server's held package requests, as App Approvals.
  'components/Settings/sections/compute-packages-api.ts',
  // 0.46.1 secret handoff (H4): Vault Incoming/Sent default to the window's
  // server; callers with a room pass its scope.
  'components/Settings/sections/handoff-api.ts',
  // 0.46.7 outside forwards (FW4): Email Hosting → a mailbox → Forwarding
  // is about the window's own server's mail; callers with a room pass its
  // scope.
  'components/Settings/sections/mail-forward-api.ts',
  // 0.46.7 multiplayer cores: Settings → Cores → Multiplayer switches the
  // window's own server's doc cores; callers with a room pass its scope.
  'components/Settings/sections/MultiplayerSection.tsx',
  // prd-org-chart-v1: Settings → Org Chart switches the window's own
  // server's Org Chart, and the Org Chart page shows that server's chart
  // (one board per server; the typed client takes the scope).
  'components/Settings/sections/OrgChartSection.tsx',
  'components/OrgChart/OrgChartPage.tsx',
  'components/Settings/sections/multiplayer-cores-api.ts',
  // 0.46.1 remote switch: the per-agent switch in the window's server's
  // workspace settings.
  'components/Settings/shared/RemoteInstructToggle.tsx',
  'components/Sidebar/ActiveBar.tsx',
  'components/Sidebar/IconRail.tsx',
  'components/Sidebar/ProjectAvatar.tsx',
  'components/Sidebar/Sidebar.tsx',
  'components/Sidebar/WorktreeDialog.tsx',
  'components/TopBar/TopBar.tsx',
  // 0.43.2 Z14: the top bar's window-server target (a focused room uses
  // the room's scope).
  'components/TopBar/top-bar-scope.ts',
  'components/WhatsNewModal/WhatsNewModal.tsx',
  'components/Wiki/wiki-api.ts',
  'components/WorkspacePanel/WorkspaceCompletionSoundToggle.tsx',
  'components/common/HeartbeatSessionPicker.tsx',
  'hooks/useCursorMigrationCheck.ts',
  // 0.46.10: the add-workspace ingest runs on the window's own server (the
  // add itself is the projects store's, same server).
  'lib/add-workspace.ts',
  'lib/context-stack.ts',
  'lib/daemon-settings.ts',
  'lib/external-drop-router.ts',
  'lib/federation.ts',
  // 0.46.4 first run without git: whether git runs on the window's own
  // server (Settings → General row, Add Workspace / Git Init banners).
  'lib/git-tools.ts',
  'lib/heartbeat-delivery.ts',
  // 0.47.5 "You're in K5 now": waits until this window's own "What's new"
  // (its server's, as WhatsNewModal) was read.
  'lib/k5-switched-notice.ts',
  'lib/pick-remote-image.ts',
  'lib/start-clone-to.ts',
  // 0.45.4: the landing-tab pref is keyed by the window's server + login.
  'lib/ticket-open-pref.ts',
  // Guided tours: how far this person got is kept by the window's own
  // server (first-run/tour*), as the setup list is.
  'lib/tours/tour-client.ts',
  // Guided tours: the window's own server's lead agent (the workspace tour's
  // copy), whether it runs phones (its Mobile step) and whether the lead
  // agent is an admin agent (its admin-agent step).
  'lib/tours/live.ts',
  // Guided tours: the agent "Say hello to your agent" is about, its AI
  // tool and its session, on the window's own server.
  'lib/tours/hello-agent.ts',
  'stores/active-agents.ts',
  // 0.46.4 Settings → App Approvals badge: the window's server's held App
  // requests (its push on that server's events bus; a server switch reloads).
  'stores/app-approvals.ts',
  'stores/custom-themes.ts',
  'stores/feedback.ts',
  // 0.46.20 Send feedback replies: the window's own server's sent reports
  // and their replies (the Sent tab).
  'stores/feedback-replies.ts',
  'stores/focus-groups.ts',
  'stores/grokbots.ts',
  // People and channels on Home: a chat row on the window's own server
  // uses the window's scope (as Grok Bot rows do), other servers a pinned one.
  'stores/home-chat.ts',
  'stores/heartbeat-sessions.ts',
  // Heartbeat S6: Keep awake is a server's machine. 0.43.2 Z17: the
  // window's own entry; a focused room's entry uses the room's scope.
  'stores/keep-awake.ts',
  // 0.45.1: a server switch drops the window's token list and reloads it
  // from the new server (Settings → LLMs is per server).
  // Setup checklist: the window's own server's list for this person.
  'stores/first-run.ts',
  'stores/llm-accounts.ts',
  'stores/presence.ts',
  'stores/presets.ts',
  'stores/project-groups.ts',
  'stores/projects.ts',
  // Home M3: the primary room is built on the primary scope.
  'stores/room.ts',
  'stores/subscription-usage.ts',
  'stores/tabs.ts',
  'stores/timer.ts',
  // thread-read-v1: the window server's per-person unread counts; a server
  // switch resets and refetches (another server's rows read their own).
  'stores/unread.ts',
  // Usage v2: a server switch drops the window's limits doc.
  'stores/usage-limits.ts',
  // Voice rooms §4.3: only to hear the window's server, whichever it is, on
  // the primary bus (its app socket feeds that bus; a pinned bus gets frames
  // only from a Home room's socket). Every request takes the row's own
  // `scopeForHost` scope: the call belongs to the app, not the window.
  'stores/voice.ts',
]

describe('MS79 scope boundary ratchets', () => {
  it('raw fetch( / new WebSocket( appear only in the allowlisted files', () => {
    const found = SOURCE_FILES.filter((f) => RAW_TRANSPORT.test(read(f)))
    const unexpected = found.filter((f) => !(f in RAW_TRANSPORT_ALLOWLIST))
    const stale = Object.keys(RAW_TRANSPORT_ALLOWLIST).filter((f) => !found.includes(f))
    expect(unexpected).toEqual([])
    expect(stale).toEqual([])
  })

  it('primaryScope() is called only by the listed files', () => {
    const found = SOURCE_FILES.filter(
      (f) => f !== 'kessel/server-scope.ts' && /\bprimaryScope\(\)/.test(read(f)),
    )
    const unexpected = found.filter((f) => !PRIMARY_SCOPE_CALLERS.includes(f))
    const stale = PRIMARY_SCOPE_CALLERS.filter((f) => !found.includes(f))
    expect(unexpected).toEqual([])
    expect(stale).toEqual([])
  })

  it('the request layer itself never resolves primaryScope()', () => {
    for (const f of [
      'lib/daemon-cli.ts',
      'kessel/daemon-ws.ts',
      'lib/grid-dial-queue.ts',
      'lib/terminal-daemon.ts',
      'lib/upload-to-remote.ts',
      'lib/clone-to.ts',
      'lib/clone-pull.ts',
      'lib/handle-remote-drop.ts',
      'components/Projects/projects-api.ts',
      'components/SessionView/useOverlayThread.ts',
      'components/SessionView/useOverlayChatter.ts',
    ]) {
      expect([f, /\bprimaryScope\(\)/.test(read(f))]).toEqual([f, false])
    }
  })
})

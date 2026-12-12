// Fail loud: every DOM overlay that can sit over the Browser tab's native
// page either claims its box in the overlay arbiter (lib/browser-overlay.ts)
// or says here why it never covers a live Browser page. A new portal, fixed
// layer, menu or dialog that does neither fails this test.
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative, sep } from 'node:path'
import { describe, expect, it } from 'vitest'

const ROOT = join(__dirname, '..')

/** Source shapes that make a layer above the page. */
const OVERLAY_PATTERNS: RegExp[] = [
  /createPortal\(/,
  /\bfixed inset-0\b/,
  /position:\s*'fixed'/,
  /className=["`{][^"`]*?\bfixed\b/,
  /role="(menu|listbox|dialog)"/,
]

/** A file that uses one of these claims (or renders a primitive that does). */
const CLAIMS: RegExp[] = [
  /useBrowserOverlay\(/,
  /<BrowserOverlayClaim\b/,
  /beginBrowserMotion\(/,
  /<DialogScrim\b/,
  /<DialogFrame\b/,
  // hooks/useAnchoredMenu.ts claims the menu it portals.
  /useAnchoredMenu\b/,
]

/**
 * Overlays that never cover a LIVE Browser page, and why. The page is live
 * only on a room page (Agents / Home with a room), with Settings closed, Zen
 * off, and its own tab visible (`browserPaneVisible` + `useIsTabVisible`).
 */
const NO_CLAIM_NEEDED: Record<string, string> = {
  // Page-level shells: they replace the room, they do not float over it.
  'App.tsx': 'the app root frame itself',
  // Inline in the main column's Chat tab body, never over another column.
  'components/SessionsPane/SessionsPane.tsx': "the Sessions pane's lists: drawn inside the Chat tab's body (the tray, a portal, claims in SessionsTray.tsx)",
  'components/RemoteSignIn.tsx': 'sign-in screen replaces the window before a room exists',
  'components/K5Bridge/K5BridgeScreen.tsx': 'the K5 bridge’s moved and interrupted screens render instead of the app (no room, no Browser)',
  // Hosted web only: the web client has no native Browser pane to cover.
  'web/WebBundleBar.tsx': 'hosted-web version bar; the web client has no native Browser pane',
  // A listbox, not a layer: it only renders inside GroupEditModal's DialogFrame, which claims.
  'components/Home/groups/GroupList.tsx': 'the All groups list, inside the modal that claims',
  'components/Home/room/HomeRoomsHost.tsx': 'hosts the rooms themselves (the Browser lives inside it)',
  'components/AgentPane/PinnedChatRetainer.tsx': 'docks pinned chats into their pane slots, not above other panes',
  // Inline in a column that never reaches a pane.
  'components/Home/HomeAddPanels.tsx': 'Add Agent / Add Workspace panels open inside the Home sidebar column',
  'components/ui/SearchableAgentList.tsx': 'an inline list inside its host panel (the host claims if it floats)',
  // Portals that only host a component that claims its own box.
  'components/Voice/VoicePopover.tsx': "rendered only through VoiceButton's anchored menu, which claims its box",
  'components/Voice/CallLayer.tsx': 'portals the call view; VideoStage claims its own box (CallTile claims its own)',
  'components/Voice/CallWindow.tsx': "the call's own window: it has no room, so no Browser tab",
  // Settings / Projects / Feedback / Wiki pages: the room (and every
  // Browser tab) is hidden while they are open.
  'components/Settings/SettingsSearchModal.tsx': 'Settings is open: Browser tabs are hidden',
  'components/Settings/sections/AddConnectionPicker.tsx': 'Settings is open: Browser tabs are hidden (an inline panel in Connections)',
  'components/Settings/sections/DataSourcesBatchDialog.tsx': 'Settings is open: Browser tabs are hidden',
  'components/Settings/sections/FanoutConfirmModal.tsx': 'Settings is open: Browser tabs are hidden',
  'components/Settings/sections/HeartbeatsSection.tsx': 'Settings is open: Browser tabs are hidden',
  'components/Settings/sections/ComputeServersParts.tsx': 'Settings is open: Browser tabs are hidden (Compute\'s revoke and owner confirms are inline panels)',
  'components/Projects/ProjectsPage.tsx': 'Projects page: the room is hidden',
  'components/Projects/ProjectChatPanel.tsx': 'Projects page: the room is hidden',
  'components/FileViewerPane/BoardFilePane.tsx': 'the chip and sheets stay in the pane, beside a Browser column, never over it',
  'components/LiveView/timeline/ViewMenu.tsx': 'the live timeline’s View menu opens inside its own tab (absolute, clipped by the tab), never over another pane',
  'components/LiveView/timeline/Monitor.tsx': 'the monitor’s details sheet portals into its own tab’s upper row (absolute, clipped by the tab), never over another pane',
  'components/Editor/tools/SlashMenu.tsx': 'the file editor’s / menu opens inside its own tab’s text (absolute, clipped by the tab), never over another pane',
  'components/Pdf/PdfZoomMenu.tsx': 'the PDF tab’s zoom menu opens under its own header, inside its tab (absolute, clipped by the tab), never over another pane',
  'components/Pdf/AnnotPopover.tsx': 'the PDF annotation popover (a dialog role) sits on its page inside its own tab’s scrolling desk (absolute, clipped by the tab), never over another pane',
  'components/LiveView/timeline/MonitorDetails.tsx': 'the monitor’s details (a dialog role) sit inside the monitor or its own tab’s upper row, never over another pane',
  'components/Feedback/FeedbackPage.tsx': 'Feedback page: the room is hidden',
  'components/Feedback/TicketWindow.tsx': 'Feedback page: the room is hidden',
  'components/Feedback/BriefFrame.tsx': 'Feedback page: the room is hidden',
  'components/Feedback/TicketListBody.tsx': 'the ticket list (a listbox, not a layer), inline in the Feedback page’s list',
  'components/Feedback/HomeTicketsView.tsx': 'Home’s ticket list (a listbox, not a layer), inline on the Tickets page, where the room is hidden',
  'components/Feedback/TicketStatusMenu.tsx': 'the tickets status menu: portalled by its trigger’s anchored menu (TicketCard, FeedbackItemView) on the Feedback page or the Projects page, where the room is hidden',
  // A drag-capture layer: it exists only while the pointer holds the edge.
  'components/Layout/ResizeEdge.tsx': 'the transparent layer that holds a column drag; gone when the pointer lets go',
  'components/Wiki/WikiPage.tsx': 'Wiki page: the room is hidden',
  'components/OrgChart/OrgChartPage.tsx': 'Org Chart page: the room is hidden',
  'components/Mail/MailPage.tsx': 'Mail page: the room is hidden',
  // Zen covers the window; PageLive is false so Browser tabs hide.
  'components/Zen/ZenAddAgent.tsx': 'Zen is shown: Browser tabs are hidden',
  'components/Zen/ZenChromeCluster.tsx': 'Zen is shown: Browser tabs are hidden',
  'components/Zen/ZenRoot.tsx': 'Zen is shown: Browser tabs are hidden',
  'components/Zen/widgets/ZenOverlay.tsx': 'Zen is shown: Browser tabs are hidden',
  'components/Zen/widgets/ZenGardenEmptyWidget.tsx': 'Zen is shown: Browser tabs are hidden',
  'components/Zen/widgets/ZenConversationWidget.tsx': 'Zen is shown: Browser tabs are hidden (the header\'s agent pick drop-down sits inside its own tile)',
  'components/Zen/widgets/ZenSheet.tsx': 'Zen is shown: Browser tabs are hidden; on a Board file it stays in its pane (K2\'s sheets over a Garden widget\'s card: k2.open, k2.download, Workbench, guests.setRooms, permission and secret cards)',
  'components/PromptStash/PromptStash.tsx': 'the stash drawer is laid out in the compose bar\'s own column, in flow above the bar (its listbox never floats over another pane)',
}

function walk(dir: string, out: string[]): void {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) {
      walk(p, out)
    } else if (/\.tsx$/.test(name) && !/\.test\.tsx$/.test(name)) {
      out.push(p)
    }
  }
}

function overlayFiles(): { path: string; claims: boolean }[] {
  const files: string[] = []
  walk(ROOT, files)
  return files
    .map((p) => ({ path: relative(ROOT, p).split(sep).join('/'), src: readFileSync(p, 'utf8') }))
    .filter(({ src }) => OVERLAY_PATTERNS.some((re) => re.test(src)))
    .map(({ path, src }) => ({ path, claims: CLAIMS.some((re) => re.test(src)) }))
}

describe('Browser overlay coverage', () => {
  it('finds overlay sources (the scan is not empty)', () => {
    expect(overlayFiles().length).toBeGreaterThan(20)
  })

  it('every overlay claims over the Browser page or says why it never covers a live one', () => {
    const unexplained = overlayFiles()
      .filter((f) => !f.claims && !(f.path in NO_CLAIM_NEEDED))
      .map((f) => f.path)
    expect(unexplained).toEqual([])
  })

  it('every exemption still names a real overlay that does not claim', () => {
    const files = new Map(overlayFiles().map((f) => [f.path, f]))
    const stale = Object.keys(NO_CLAIM_NEEDED).filter((p) => {
      const f = files.get(p)
      return !f || f.claims
    })
    expect(stale).toEqual([])
  })
})

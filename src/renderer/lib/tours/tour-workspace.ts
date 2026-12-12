// Guided tour `tour_workspace` (Get around a workspace), on any top bar.
//
//  1. Getting there: with two servers in Home mode, flip to Server; off the
//     Agents page, open it. Left out when the window is already there.
//  2. The first agent's sidebar row: the lead agent's, else the first row
//     (`first-agent.ts`). Opening it puts the Chat in Split view
//     (`openWorkspaceView`), so the next two steps have both columns.
//  3. The terminal (the agent's thoughts) and the Thread (your talk with it).
//  4. The view menu, ending with the person choosing Thread: Show Chatter is
//     hidden in Split view. Then Show Chatter.
//  5. The + new tab menu (Next; the tour closes the menu).
//  6. The pinned Design and Mobile tabs, Next-only, the tab and never the
//     page (a native page stays frozen under a tour).
//  7. The drawers. Both start open (stores/panels), so a step rings a
//     drawer's tab while its drawer is open, and the drawer's toggle first
//     only when it was closed. Files; Chats, then its list; Agent, then its
//     permissions, then (an Owner, when the lead agent is an admin agent)
//     its admin-agent switch.
//  8. Settings for the rest.
//
// Drawer tabs read "Chats, tab, 1 of 2" to a screen reader, so the copy
// never says "tab" after a drawer tab's name.
//
// The step list is the same for every window (the daemon keeps a step's
// index in it); `when` leaves out what this window doesn't need, read when
// the tour starts.

import type { PanelTab } from '@/stores/panels'
import type { Tour, TourContext, TourStep } from './types'
import { TOUR_WORKSPACE_COPY as C } from './copy'
import { closeTourContextMenu } from './closers'
import {
  drawerOpen,
  drawerSideOf,
  leadAgentName,
  navModeNow,
  navToggleChord,
  onPage,
  openPickedAgentInSplit,
  pinnedChatView,
  serverRunsPhones,
  shown,
  type DrawerSide,
} from './live'

const CONTEXT_MENU = '[data-context-menu]'
const CHATTER_PANEL = '[data-testid="thread-drawer-panel"][data-thread-panel="chatter"]'

const admin = (ctx: TourContext): boolean => ctx.role === 'owner' || ctx.role === 'admin'

/** The steps that bring the window to the Agents page: shared with the
 *  make-an-agent tour. Ids are prefixed per tour. */
export function toAgentsSteps(copy: { toServer: (chord: string | null) => string; toAgents: string }): TourStep[] {
  const chord = navToggleChord()
  const homeMode = (ctx: TourContext): boolean => ctx.homeServerNav && !ctx.oneServer && navModeNow() === 'home'
  return [
    { id: 'to-server', target: 'nav-toggle', copy: copy.toServer(chord), advance: { until: () => navModeNow() === 'server' }, when: homeMode },
    { id: 'to-agents', target: 'nav-tab-agents', copy: copy.toAgents, advance: 'click', when: () => !onPage('agents') },
  ]
}

/** A closed drawer's toggle, rung before its tab: only when `tab`'s side
 *  is closed and no earlier drawer step (`before`) opened that side. */
function openDrawerStep(id: string, tab: PanelTab, before: readonly PanelTab[]): TourStep {
  const side: DrawerSide = drawerSideOf(tab) ?? 'left'
  return {
    id,
    target: `drawer-toggle-${side}`,
    copy: C.openDrawer,
    advance: { until: () => drawerOpen(side) },
    when: () => !drawerOpen(side) && !before.some((t) => drawerSideOf(t) === side),
  }
}

export function tourWorkspace(): Tour {
  const steps: TourStep[] = [
    ...toAgentsSteps(C),
    { id: 'agent-row', target: 'sidebar-agent', copy: C.row(leadAgentName()), advance: 'click', close: openPickedAgentInSplit },
    { id: 'terminal', target: 'session-split-terminal', copy: C.terminal, advance: 'next' },
    { id: 'thread', target: 'session-split-thread', copy: C.thread, advance: 'next' },
    {
      id: 'view-menu',
      target: 'session-view-menu',
      copy: C.viewMenu,
      compact: C.viewMenuCompact,
      advance: { until: () => pinnedChatView() === 'thread' },
      opened: CONTEXT_MENU,
      close: closeTourContextMenu,
    },
    { id: 'chatter', target: 'thread-show-chatter', copy: C.chatter, advance: { until: () => shown(CHATTER_PANEL) } },
    { id: 'new-tab', target: 'tab-add', copy: C.newTab, compact: C.newTabCompact, advance: 'next', opened: CONTEXT_MENU, close: closeTourContextMenu },
    // Design's page is the desktop app's (a stub on the web).
    { id: 'design', target: 'tab-design', copy: C.design, advance: 'next', when: (c) => !c.web },
    { id: 'mobile', target: 'tab-mobile', copy: C.mobile(true), advance: 'next', when: (c) => admin(c) && serverRunsPhones() },
    { id: 'mobile-watch', target: 'tab-mobile', copy: C.mobile(false), advance: 'next', when: (c) => !admin(c) && serverRunsPhones() },
    openDrawerStep('open-files', 'files', []),
    { id: 'files', target: 'drawer-tab-files', copy: C.files, advance: 'click' },
    openDrawerStep('open-chats', 'history', ['files']),
    { id: 'chats', target: 'drawer-tab-history', copy: C.chats, advance: 'click' },
    { id: 'chats-list', target: 'chats-list', copy: C.chatsList, advance: 'next' },
    openDrawerStep('open-agent', 'agent', ['files', 'history']),
    { id: 'agent', target: 'drawer-tab-agent', copy: C.agent, advance: 'click' },
    { id: 'permissions', target: 'agent-panel-permissions', copy: C.permissions(true), advance: 'next', when: admin },
    { id: 'permissions-read', target: 'agent-panel-permissions', copy: C.permissions(false), advance: 'next', when: (c) => !admin(c) },
    // The admin-agent switch: an Owner (the only one who flips it), on the
    // lead agent the tour opened, when it is an admin agent.
    { id: 'admin-agent', target: 'agent-panel-admin-agent', copy: C.adminAgent, advance: 'next', when: (c) => c.role === 'owner' && c.leadAdminAgent },
    { id: 'settings', target: 'nav-tab-settings', copy: C.settings, advance: 'next' },
  ]
  return { id: 'tour_workspace', steps }
}

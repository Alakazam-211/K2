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
// The step list is the same for every window (the daemon keeps each step's
// own number, `TourStep.num`); `when` leaves out what this window doesn't
// need, read when the tour starts.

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
 *  make-an-agent tour. Each tour gives them its own numbers. */
export function toAgentsSteps(
  copy: { toServer: (chord: string | null) => string; toAgents: string },
  nums: { toServer: number; toAgents: number },
): TourStep[] {
  const chord = navToggleChord()
  const homeMode = (ctx: TourContext): boolean => ctx.homeServerNav && !ctx.oneServer && navModeNow() === 'home'
  return [
    { id: 'to-server', num: nums.toServer, target: 'nav-toggle', copy: copy.toServer(chord), advance: { until: () => navModeNow() === 'server' }, opensPage: true, when: homeMode },
    { id: 'to-agents', num: nums.toAgents, target: 'nav-tab-agents', copy: copy.toAgents, advance: 'click', opensPage: true, when: () => !onPage('agents') },
  ]
}

/** A closed drawer's toggle, rung before its tab: only when `tab`'s side
 *  is closed and no earlier drawer step (`before`) opened that side. */
function openDrawerStep(id: string, num: number, tab: PanelTab, before: readonly PanelTab[]): TourStep {
  const side: DrawerSide = drawerSideOf(tab) ?? 'left'
  return {
    id,
    num,
    target: `drawer-toggle-${side}`,
    copy: C.openDrawer,
    advance: { until: () => drawerOpen(side) },
    when: () => !drawerOpen(side) && !before.some((t) => drawerSideOf(t) === side),
  }
}

export function tourWorkspace(): Tour {
  const steps: TourStep[] = [
    ...toAgentsSteps(C, { toServer: 0, toAgents: 1 }),
    { id: 'agent-row', num: 2, target: 'sidebar-agent', copy: C.row(leadAgentName()), advance: 'click', opensPage: true, close: openPickedAgentInSplit },
    { id: 'terminal', num: 3, target: 'session-split-terminal', copy: C.terminal, advance: 'next' },
    { id: 'thread', num: 4, target: 'session-split-thread', copy: C.thread, advance: 'next' },
    {
      id: 'view-menu',
      num: 5,
      target: 'session-view-menu',
      copy: C.viewMenu,
      compact: C.viewMenuCompact,
      advance: { until: () => pinnedChatView() === 'thread' },
      opened: CONTEXT_MENU,
      close: closeTourContextMenu,
    },
    { id: 'chatter', num: 6, target: 'thread-show-chatter', copy: C.chatter, advance: { until: () => shown(CHATTER_PANEL) } },
    { id: 'new-tab', num: 7, target: 'tab-add', copy: C.newTab, compact: C.newTabCompact, advance: 'next', opened: CONTEXT_MENU, close: closeTourContextMenu },
    // Design's page is the desktop app's (a stub on the web).
    { id: 'design', num: 8, target: 'tab-design', copy: C.design, advance: 'next', when: (c) => !c.web },
    { id: 'mobile', num: 9, target: 'tab-mobile', copy: C.mobile(true), advance: 'next', when: (c) => admin(c) && serverRunsPhones() },
    { id: 'mobile-watch', num: 10, target: 'tab-mobile', copy: C.mobile(false), advance: 'next', when: (c) => !admin(c) && serverRunsPhones() },
    openDrawerStep('open-files', 11, 'files', []),
    { id: 'files', num: 12, target: 'drawer-tab-files', copy: C.files, advance: 'click' },
    openDrawerStep('open-chats', 13, 'history', ['files']),
    { id: 'chats', num: 14, target: 'drawer-tab-history', copy: C.chats, advance: 'click' },
    { id: 'chats-list', num: 15, target: 'chats-list', copy: C.chatsList, advance: 'next' },
    openDrawerStep('open-agent', 16, 'agent', ['files', 'history']),
    { id: 'agent', num: 17, target: 'drawer-tab-agent', copy: C.agent, advance: 'click' },
    { id: 'permissions', num: 18, target: 'agent-panel-permissions', copy: C.permissions(true), advance: 'next', when: admin },
    { id: 'permissions-read', num: 19, target: 'agent-panel-permissions', copy: C.permissions(false), advance: 'next', when: (c) => !admin(c) },
    // The admin-agent switch: an Owner (the only one who flips it), on the
    // lead agent the tour opened, when it is an admin agent.
    { id: 'admin-agent', num: 20, target: 'agent-panel-admin-agent', copy: C.adminAgent, advance: 'next', when: (c) => c.role === 'owner' && c.leadAdminAgent },
    { id: 'settings', num: 21, target: 'nav-tab-settings', copy: C.settings, advance: 'next' },
  ]
  return { id: 'tour_workspace', steps }
}

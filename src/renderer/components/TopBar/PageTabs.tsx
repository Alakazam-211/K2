// Projects V1 P4 (prd-projects-v1 §6.0) — the top bar's page switcher:
// Home | Agents | Projects | Tickets | Wiki | ⚙. Replaces the standalone
// v0.40.26 FeedbackTopBarButton: its waiting-count badge moves onto the
// Feedback tab (same count, same show/hide semantics) and its event
// wiring (initFeedbackEvents + the badge re-count on projects changes)
// moves here unchanged. The Projects tab carries the unread-groups badge
// (§4.4). The settings cog is a tab too, with the same selected
// underline; since 0.46.3 it is the last one, right of the Wiki tab. Rendered in the workspace TopBar, overlay pages, AND
// Settings so the switcher stays available while Settings is open.

import { useEffect } from 'react'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { usePageViewStore, type AppPage } from '@/stores/page-view'
import { useFeedbackStore, initFeedbackEvents } from '@/stores/feedback'
import { selectProjectBadgeCount, useUnreadStore } from '@/stores/unread'
import { initProjectGroupEvents } from '@/stores/project-groups'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { currentShortcutOs, metaChordLabel } from '@/lib/shortcut-label'
import { K2_ICON_PX, type K2IconProps } from '@/components/icons/K2Icons'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import { openWikiTab } from '@/lib/wiki-open'
import { pageShortcutLabel } from '@/lib/page-shortcuts'
import { isMacPlatform, type DesktopOs } from '@/lib/desktop-chrome'
import { HomesSyncBadge } from '@/components/Home/HomesSyncBadge'
import { useMailTabShown } from '@/components/Mail/mail-tab'
import { PageTab } from './PageTab'
import { rememberPageTabsShape, type PageTabsShape } from './page-tabs-shape'
import { useHomeServerNav } from '@/stores/nav-mode'
import NavLeft from './NavLeft'

// The tab itself is its own light module, so Thread view's drawer selector
// can use it without this file's stores.
export { PageTab, badgeText } from './PageTab'

/** The Tickets tab's badge from the feedback store (prd-tickets-badge-
 *  orphans TB8/TB15/TB17 + Appa A3): a fresh count; the last count dimmed
 *  when it may be out of date; a dimmed `?` on a server too old to count. */
export function ticketsBadgeProps(s: {
  waitingCount: number
  waitingStale: boolean
  waitingUnsupported: boolean
}): { badge: number | '?'; badgeStale: boolean; badgeTitle: string | undefined } {
  return {
    badge: s.waitingUnsupported ? '?' : s.waitingCount,
    badgeStale: s.waitingUnsupported || s.waitingStale,
    badgeTitle: s.waitingUnsupported
      ? 'This server is too old to count tickets'
      : s.waitingStale
        ? 'Tickets count may be out of date'
        : undefined,
  }
}

/** The page tabs' names and tooltips (also Zen's nav rail). */
export const PAGE_TAB_LABELS = {
  home: { name: 'My Home', title: 'My Home — your own page on this computer: your agents from any server. Other people on the server don\'t see it.' },
  agents: { name: 'Agents', title: 'Agents — the workspace view' },
  projects: { name: 'Projects', title: 'Projects — grouped agents, shared dashboards' },
  feedback: { name: 'Tickets', title: 'Tickets — agents waiting on a human' },
  wiki: { name: 'Wiki', title: 'Wiki' },
  mail: { name: 'Mail', title: 'Mail — read the inboxes on this server (hosted and linked)' },
} as const

/** The Org Chart tab (prd-org-chart-v1 §6.5, Rosson 2026-11-10): just left
 *  of the cog, only while the server's Org Chart switch is on. No default
 *  chord (⌃⌘6 stays Settings); `goToOrgChart` can be bound. */
export const ORG_CHART_TAB = {
  name: 'Org Chart',
  title: 'Org Chart — your agents, their orgs and the lines between them',
} as const

/** The Org Chart tab's tooltip, with its chord when one is bound. */
export function orgChartTabTitle(keybindings: Record<string, string>, isMac: boolean): string {
  const chord = pageShortcutLabel('orgChart', keybindings, isMac)
  return chord ? `${ORG_CHART_TAB.title} (${chord})` : ORG_CHART_TAB.title
}

/** 0.46.0 experiment (Rosson 2026-10-16): the page tabs are icons, not
 *  words. The word stays as the tooltip and the accessible name. Icon
 *  style A3 (`components/icons/K2Icons.tsx`): one 16px size for every
 *  top-bar icon, the cog included, inside the 24px-tall tab. */
export const PAGE_TAB_ICON_PX = K2_ICON_PX

/** The page tabs in order, with their A3 icons. Wiki (0.46.0, Rosson
 *  2026-10-16) opens the wiki of the workspace on screen
 *  (`lib/wiki-open.ts`), not a bare page switch. */
export const PAGE_TAB_ITEMS = [
  { page: 'home', Icon: FEATURE_ICONS.home },
  { page: 'agents', Icon: FEATURE_ICONS.agents },
  { page: 'projects', Icon: FEATURE_ICONS.projects },
  { page: 'feedback', Icon: FEATURE_ICONS.tickets },
  // OA5 (prd-ocmail-admin-in-k2-v1): the mail reader, right after Tickets
  // and right before the Wiki (Rosson 2026-11-10: "DMs and Email go right
  // after Tickets and right before the Wiki"); shown for Owner, Admin and
  // Member logins only (`useMailTabShown`).
  { page: 'mail', Icon: FEATURE_ICONS.mail },
  { page: 'wiki', Icon: FEATURE_ICONS.wiki },
] as const satisfies readonly { page: keyof typeof PAGE_TAB_LABELS; Icon: (props: K2IconProps) => React.JSX.Element }[]

/** A page tab's tooltip with its chords: the page shortcut (⌃⌘1–5,
 *  Ctrl+Alt+1–5 off macOS, or the rebound one) and ⌘P for Projects. */
export function pageTabTitle(page: keyof typeof PAGE_TAB_LABELS, keybindings: Record<string, string>, isMac: boolean): string {
  const chords = [pageShortcutLabel(page, keybindings, isMac), page === 'projects' ? '⌘P' : null].filter(
    (c): c is string => !!c,
  )
  const title = PAGE_TAB_LABELS[page].title
  return chords.length > 0 ? `${title} (${chords.join(', ')})` : title
}

/** The cog's tooltip: ⌃⌘6 (Ctrl+Alt+6 off macOS, or the rebound one) and
 *  ⌘, (none on Windows, which keeps Win+, for itself). */
export function settingsTabTitle(keybindings: Record<string, string>, os: DesktopOs): string {
  const chords = [pageShortcutLabel('settings', keybindings, os === 'mac'), metaChordLabel('Meta+,', os)].filter(
    (c): c is string => !!c,
  )
  return chords.length > 0 ? `Settings (${chords.join(', ')})` : 'Settings'
}

/** Tickets waiting on you: the needs-you orange, not working. */
const TICKETS_BADGE_CLASS = 'bg-[var(--color-status-needs-you)] !text-[var(--color-on-warn)]'

/** The capsule's own classes, shared with `PageTabsFootprint`. */
export const PAGE_TABS_CAPSULE_CLASS = 'no-drag flex items-center gap-0.5'

/** The tabs a bar with this shape shows, in order: the page items (Mail
 *  only when shown), Org Chart when on, then the cog. */
export function pageTabsInOrder(shape: PageTabsShape): string[] {
  return [
    ...PAGE_TAB_ITEMS.filter(({ page: p }) => p !== 'mail' || shape.mail).map(({ page: p }) => PAGE_TAB_LABELS[p].name),
    ...(shape.orgChart ? [ORG_CHART_TAB.name] : []),
    'Settings',
  ]
}

/**
 * The page tabs' room with nothing drawn: the same capsule and tabs, hidden
 * and inert. The connecting screen's bar (GateChrome) holds it so the server
 * switcher after it sits exactly where the connected bar puts it. No stores,
 * no events: it is only geometry.
 */
export function PageTabsFootprint({ shape }: { shape: PageTabsShape }): React.JSX.Element {
  const icons = [
    ...PAGE_TAB_ITEMS.filter(({ page: p }) => p !== 'mail' || shape.mail).map(({ Icon }) => Icon),
    ...(shape.orgChart ? [FEATURE_ICONS.orgChart] : []),
    FEATURE_ICONS.settings,
  ]
  const names = pageTabsInOrder(shape)
  return (
    <div
      data-material="frost"
      data-frost-shape="pill"
      data-page-tabs=""
      data-page-tabs-footprint=""
      aria-hidden
      inert
      className={PAGE_TABS_CAPSULE_CLASS}
      style={{ visibility: 'hidden' }}
    >
      {icons.map((Icon, i) => (
        <PageTab key={names[i]} selected={false} onSelect={() => {}} title="" ariaLabel={names[i]} tabIndex={-1}>
          <Icon size={PAGE_TAB_ICON_PX} />
        </PageTab>
      ))}
    </div>
  )
}

export default function PageTabs(): React.JSX.Element {
  const page = usePageViewStore((s) => s.page)
  const setPage = usePageViewStore((s) => s.setPage)
  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const keybindings = useSettingsStore((s) => s.keybindings)
  const orgChartOn = useSettingsStore((s) => s.orgChart) === true
  const waitingCount = useFeedbackStore((s) => s.waitingCount)
  const waitingStale = useFeedbackStore((s) => s.waitingStale)
  const waitingUnsupported = useFeedbackStore((s) => s.waitingUnsupported)
  const ticketsBadge = ticketsBadgeProps({ waitingCount, waitingStale, waitingUnsupported })
  // thread-read-v1: project chats with unread (unmuted) or waiting, per the daemon.
  const projectsUnread = useUnreadStore(selectProjectBadgeCount)
  const projects = useProjectsStore((s) => s.projects)
  // Membership only — reorder/color must not re-fan-out waiting-count
  // (that N+1 over E2E is the Settings-drag disconnect on large remotes).
  // Defensive: a malformed store value must not take the top bar down.
  const projectIdsKey = (Array.isArray(projects) ? projects : []).map((p) => p?.id ?? '').join('\0')
  const mailShown = useMailTabShown()
  // The Home | Server bar (switch off by default): its whole left cluster.
  const homeServerNav = useHomeServerNav()

  // The connecting screen reserves this many tabs (PageTabsFootprint).
  useEffect(() => {
    rememberPageTabsShape({ mail: mailShown, orgChart: orgChartOn })
  }, [mailShown, orgChartOn])

  // Moved verbatim from the absorbed FeedbackTopBarButton: wire the
  // feedback:created/answered listeners once (idempotent) and (re)count
  // waiting items whenever the registered-projects set changes — the
  // count is a per-workspace list fan-out, so it must re-run when
  // workspaces appear/disappear. Only the MAIN window fires the desktop
  // notification (a second window would double-notify).
  useEffect(() => {
    let isMain = true
    try {
      isMain = getCurrentWindow().label === 'main'
    } catch {
      /* outside Tauri (tests) — default main */
    }
    initFeedbackEvents(isMain)
    void useFeedbackStore.getState().refreshWaitingCount()
  }, [projectIdsKey])

  // Project-group events (nav liveness + the unread badge). Idempotent,
  // same survival contract as initFeedbackEvents.
  useEffect(() => {
    initProjectGroupEvents()
  }, [])

  if (homeServerNav) {
    const tickets = { ...ticketsBadge, badgeClass: TICKETS_BADGE_CLASS }
    return <NavLeft projectsBadge={projectsUnread} tickets={tickets} mailShown={mailShown} orgChartOn={orgChartOn} keybindings={keybindings} />
  }

  const select = (p: AppPage): void => {
    if (p === 'wiki') {
      // Closes Settings; already on the wiki, keeps it shown (the picker
      // switches it). ⌃⌘5 makes the same call.
      openWikiTab()
      return
    }
    if (useSettingsStore.getState().settingsOpen) {
      useSettingsStore.getState().closeSettings()
    }
    setPage(p)
  }

  return (
    <div data-material="frost" data-frost-shape="pill" data-page-tabs="" className={PAGE_TABS_CAPSULE_CLASS}>
      {PAGE_TAB_ITEMS.filter(({ page: p }) => p !== 'mail' || mailShown).map(({ page: p, Icon }) => {
        const badge =
          p === 'projects'
            ? { badge: projectsUnread }
            : p === 'feedback'
              ? {
                  badge: ticketsBadge.badge,
                  // Tickets waiting on you: the needs-you orange, not working.
                  badgeClass: TICKETS_BADGE_CLASS,
                  badgeStale: ticketsBadge.badgeStale,
                  badgeTitle: ticketsBadge.badgeTitle,
                }
              : {}
        return (
          <PageTab
            key={p}
            selected={!settingsOpen && page === p}
            onSelect={() => select(p)}
            title={pageTabTitle(p, keybindings, isMacPlatform())}
            ariaLabel={PAGE_TAB_LABELS[p].name}
            {...badge}
          >
            <Icon size={PAGE_TAB_ICON_PX} />
            {/* homes-sync-v1: which server this device's Homes sync with. */}
            {p === 'home' && <HomesSyncBadge />}
          </PageTab>
        )
      })}
      {orgChartOn && (
        <PageTab
          selected={!settingsOpen && page === 'orgChart'}
          onSelect={() => select('orgChart')}
          title={orgChartTabTitle(keybindings ?? {}, isMacPlatform())}
          ariaLabel={ORG_CHART_TAB.name}
        >
          <FEATURE_ICONS.orgChart size={PAGE_TAB_ICON_PX} />
        </PageTab>
      )}
      {/* 0.46.3 (Rosson 2026-10-21): the cog is last, right of the Wiki
          (library) tab, so DOM, Tab-key and visual order all agree. */}
      <PageTab
        selected={settingsOpen}
        onSelect={() => {
          if (!useSettingsStore.getState().settingsOpen) {
            useSettingsStore.getState().openSettings()
          }
        }}
        title={settingsTabTitle(keybindings, currentShortcutOs())}
        ariaLabel="Settings"
      >
        <FEATURE_ICONS.settings size={PAGE_TAB_ICON_PX} />
      </PageTab>
    </div>
  )
}

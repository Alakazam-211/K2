// The Home | Server bar's left cluster (variant F), behind its switch
// (stores/nav-mode.ts). PageTabs draws it in place of today's tabs when the
// switch is on, so every bar that has page tabs gets the same cluster: the
// Agents/Home bar, Projects, Tickets, Mail, Wiki, Org Chart and Settings.
// Each of those bars' own server switcher stands aside (ServerSwitcher), and
// this cluster holds the one that shows.
//
//   Home:    [toggle] [Chats Projects Tickets Mail Gardens]
//   Server:  [toggle] [picker ⌄] [Agents Projects Tickets Library Org ⚙] [⋯]
//   One server (no toggle): [picker ⌄] [Chats Agents Projects Tickets Mail
//            Library Org Gardens ⚙] [⋯]
//
// Gardens isn't a page: Zen covers the whole window, bar included. Its tab
// enters Zen, as the ensō did, so it is never the selected tab.
// ⋯ holds "People here", only while someone else is on the server.
// Until Home's pages merge every server, Home's Projects, Tickets and Mail
// open today's pages for this window's server and say "Across servers soon".

import { useEffect, useLayoutEffect, useRef, useState } from 'react'
import { usePageViewStore, isRoomPage } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'
import { useServerSwitcherStore } from '@/stores/server-switcher'
import { usePresenceStore, shouldShowRoster } from '@/stores/presence'
import { modeForSpot, useNavModeStore, type NavMode, type NavSpot } from '@/stores/nav-mode'
import { openableHosts } from '@/lib/voice-chat-only'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { currentShortcutOs } from '@/lib/shortcut-label'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { pageShortcutLabel } from '@/lib/page-shortcuts'
import { enterZen } from '@/lib/zen/zen-view'
import { ZEN_CHORD_LABEL } from '@/lib/zen/zen-shortcut'
import { ZEN_ICON_CHOICE } from '@/lib/zen/zen-icon'
import { ZenIcon } from '@/components/Zen/ZenIcon'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import { MoreIcon, type K2IconProps } from '@/components/icons/K2Icons'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import PresenceModal from '@/components/Presence/PresenceModal'
import { PictureScopeContext } from '@/contexts/PictureScopeContext'
import { PageTab } from './PageTab'
import { PAGE_TAB_LABELS, PAGE_TAB_ICON_PX, ORG_CHART_TAB, PAGE_TABS_CAPSULE_CLASS, settingsTabTitle } from './PageTabs'
import ServerSwitcher from './ServerSwitcher'
import NavModeToggle from './NavModeToggle'
import NavTitle from './NavTitle'
import { useTopBarScope } from './top-bar-scope'
import { currentSpot, goToSpot, playNavArrival, setNavAvailability, swapNavMode } from './nav-swap'
import { fadeInAfterPending } from './pending-bar'
import './nav-home-server.css'

export type NavTab = NavSpot | 'gardens'

/** The tabs' names (the accessible name) and tooltips. Page ids are today's;
 *  only the words change. A function, not a constant: PageTabs imports this
 *  file, so its labels are read when a bar draws, not when this file loads. */
export function navTabWords(tab: NavTab): { name: string; title: string } {
  switch (tab) {
    case 'home':
      return { name: 'Chats', title: 'Chats — your agents, direct messages and channels, from any server' }
    case 'wiki':
      return { name: 'Library', title: 'Library — the wikis on this server' }
    case 'orgChart':
      return { name: 'Org', title: `Org — ${ORG_CHART_TAB.title.split(' — ')[1]}` }
    case 'settings':
      return { name: 'Settings', title: 'Settings' }
    case 'gardens':
      return { name: 'Gardens', title: "Gardens — this computer's gardens, in Zen Mode" }
    default:
      return PAGE_TAB_LABELS[tab]
  }
}

export const NAV_TAB_ICONS: Record<NavTab, (props: K2IconProps) => React.JSX.Element> = {
  home: FEATURE_ICONS.chats,
  agents: FEATURE_ICONS.agents,
  projects: FEATURE_ICONS.projects,
  feedback: FEATURE_ICONS.tickets,
  mail: FEATURE_ICONS.mail,
  wiki: FEATURE_ICONS.wiki,
  orgChart: FEATURE_ICONS.orgChart,
  settings: FEATURE_ICONS.settings,
  gardens: ({ size }) => <ZenIcon variant={ZEN_ICON_CHOICE} on={false} size={size} />,
}

/** The tabs a bar shows, in order. With one server there is no toggle, and
 *  the bar is one list, close to today's. */
export function navTabsInOrder(mode: NavMode, oneServer: boolean, avail: { mail: boolean; orgChart: boolean }): NavTab[] {
  const list: (NavTab | false)[] = oneServer
    ? ['home', 'agents', 'projects', 'feedback', avail.mail && 'mail', 'wiki', avail.orgChart && 'orgChart', 'gardens', 'settings']
    : mode === 'home'
      ? ['home', 'projects', 'feedback', avail.mail && 'mail', 'gardens']
      : ['agents', 'projects', 'feedback', 'wiki', avail.orgChart && 'orgChart', 'settings']
  return list.filter((t): t is NavTab => t !== false)
}

/** A tab's tooltip with its chords (today's ⌃⌘1–6 and ⌘P, ⌘, and ⌃⌘Z). */
export function navTabTitle(tab: NavTab, keybindings: Record<string, string>, isMac: boolean): string {
  if (tab === 'settings') return settingsTabTitle(keybindings, currentShortcutOs())
  const chords =
    tab === 'gardens'
      ? [isMac ? ZEN_CHORD_LABEL.mac : ZEN_CHORD_LABEL.other]
      : [pageShortcutLabel(tab, keybindings, isMac), tab === 'projects' ? '⌘P' : null]
  const shown = chords.filter((c): c is string => !!c)
  const title = navTabWords(tab).title
  return shown.length > 0 ? `${title} (${shown.join(', ')})` : title
}

/** Home's pages that are still one server's for now. */
const HOME_SOON: readonly NavSpot[] = ['projects', 'feedback', 'mail']
export const ACROSS_SERVERS_SOON = 'Across servers soon'

/** Server's ⋯: People here, while someone else is on the server. */
function NavPeopleMore(): React.JSX.Element | null {
  const roster = usePresenceStore((s) => s.roster)
  const supported = usePresenceStore((s) => s.supported)
  const scope = useTopBarScope(false).scope
  const [menu, setMenu] = useState(false)
  const [modal, setModal] = useState(false)
  const root = useRef<HTMLDivElement>(null)
  const menuBox = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: menu, ref: menuBox, kind: 'menu' })
  useEffect(() => {
    if (!menu) return
    const onDown = (e: MouseEvent): void => {
      if (!(e.target instanceof Node) || !root.current?.contains(e.target)) setMenu(false)
    }
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') setMenu(false)
    }
    document.addEventListener('mousedown', onDown)
    document.addEventListener('keydown', onKey)
    return () => {
      document.removeEventListener('mousedown', onDown)
      document.removeEventListener('keydown', onKey)
    }
  }, [menu])
  if (!shouldShowRoster(roster, supported)) return null
  return (
    <div ref={root} data-nav-more="" className="relative no-drag">
      <PageTab
        selected={false}
        onSelect={() => setMenu((m) => !m)}
        title="More on this server"
        ariaLabel="More on this server"
        aria-haspopup="menu"
        aria-expanded={menu}
      >
        <MoreIcon size={PAGE_TAB_ICON_PX} />
      </PageTab>
      {menu && (
        <div ref={menuBox} {...floatMaterial('menu')} {...MENU_LIST} role="menu" className="absolute left-0 top-7 z-50 min-w-[180px] rounded-[var(--radius-box)] border border-[var(--color-border)] bg-[var(--color-bg)] py-1 text-[12px] shadow-[var(--shadow-3)]">
          <button
            type="button"
            role="menuitem"
            {...MENU_ROW}
            onClick={() => {
              setMenu(false)
              setModal(true)
            }}
            className="w-full px-3 py-1.5 text-left text-[var(--color-text-secondary)] transition-colors hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)]"
          >
            People here ({roster.length})
          </button>
        </div>
      )}
      {modal && (
        <PictureScopeContext.Provider value={scope}>
          <PresenceModal onClose={() => setModal(false)} />
        </PictureScopeContext.Provider>
      )}
    </div>
  )
}

export interface NavLeftProps {
  projectsBadge: number
  tickets: { badge: number | '?'; badgeClass: string; badgeStale: boolean; badgeTitle: string | undefined }
  mailShown: boolean
  orgChartOn: boolean
  keybindings: Record<string, string>
}

export default function NavLeft({ projectsBadge, tickets, mailShown, orgChartOn, keybindings }: NavLeftProps): React.JSX.Element {
  const page = usePageViewStore((s) => s.page)
  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const pageSpot: NavSpot = settingsOpen ? 'settings' : page
  // Mid-swap the bar already shows where the swap goes; the page follows.
  const pending = useNavModeStore((s) => s.pending)
  const spot: NavSpot = pending ?? pageSpot
  const storedMode = useNavModeStore((s) => s.mode)
  const mode = modeForSpot(spot, storedMode)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const hosts = useConnectHostStore((s) => s.hosts)
  const oneServer = openableHosts(hosts).length === 0
  const switcherOpen = useServerSwitcherStore((s) => s.open)
  const group = useRef<HTMLDivElement>(null)
  const gardensSafe = useRef(false)
  const avail = { mail: mailShown, orgChart: orgChartOn }
  setNavAvailability(avail)

  // Keep the mode in step with the page, and remember each mode's last page.
  useEffect(() => {
    useNavModeStore.getState().note(pageSpot)
  }, [pageSpot])

  // ⌘L (or Switch Server) in Home: swap to Server first; the menu then
  // opens from Server's picker.
  useEffect(() => {
    if (!switcherOpen || oneServer) return
    if (modeForSpot(currentSpot(), useNavModeStore.getState().mode) === 'home') swapNavMode({ animate: false })
  }, [switcherOpen, oneServer])

  // A swap: this bar's cards swing and its new group (and picker) slide in,
  // before it paints. A bar that appears mid-swap (the page's own) joins in.
  const shownMode = useRef(mode)
  // After a server swap, the tabs come up from the pending bar's dimmed look.
  useLayoutEffect(() => {
    playNavArrival(group.current, { joining: true })
    fadeInAfterPending(group.current)
  }, [])
  useLayoutEffect(() => {
    if (shownMode.current === mode) return
    shownMode.current = mode
    playNavArrival(group.current)
  }, [mode])

  const isMac = isMacPlatform()
  const local = activeHost === 'local'
  const serverLabel = local ? LOCAL_SCOPE_LABEL : activeHost.label
  const tabs = navTabsInOrder(mode, oneServer, avail)
  const homeNow = !oneServer && mode === 'home'

  return (
    <>
      {!oneServer && <NavModeToggle mode={mode} hostKey={local ? 'local' : activeHost.id} serverLabel={serverLabel} local={local} />}
      {/* The real server picker; in Home its trigger hides (the menu still
          opens from ⌘L, which swaps to Server first). */}
      <ServerSwitcher navSlot triggerHidden={homeNow} />
      <div ref={group} data-material="frost" data-frost-shape="pill" data-page-tabs="" data-nav-group={oneServer ? 'one' : mode} className={PAGE_TABS_CAPSULE_CLASS}>
        {tabs.map((tab) => {
          const Icon = NAV_TAB_ICONS[tab]
          const badge =
            tab === 'projects'
              ? { badge: projectsBadge }
              : tab === 'feedback'
                ? tickets
                : {}
          return (
            <PageTab
              key={tab}
              data-nav-tab={tab}
              selected={tab !== 'gardens' && spot === tab}
              onMouseDown={(e) => {
                if (tab === 'gardens') gardensSafe.current = e.shiftKey
              }}
              onSelect={() => (tab === 'gardens' ? enterZen({ safe: gardensSafe.current }) : goToSpot(tab))}
              title={navTabTitle(tab, keybindings ?? {}, isMac)}
              ariaLabel={navTabWords(tab).name}
              {...badge}
            >
              <Icon size={PAGE_TAB_ICON_PX} />
            </PageTab>
          )
        })}
      </div>
      {homeNow && HOME_SOON.includes(spot) && (
        <span data-nav-scope-note="" className="whitespace-nowrap text-[11px] text-[var(--color-text-muted)]">
          {ACROSS_SERVERS_SOON}
        </span>
      )}
      {!homeNow && <NavPeopleMore />}
      {/* Agents and Chats have TopBar's own title (the room); every other
          bar names its page. */}
      {(settingsOpen || !isRoomPage(page)) && <NavTitle leaf={navTabWords(pageSpot).name} />}
    </>
  )
}

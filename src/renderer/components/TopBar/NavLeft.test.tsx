// @vitest-environment jsdom
//
// The Home | Server bar (variant F) with its switch on (`k2.nav.homeServer`):
// the toggle, the two modes' tabs, the swap (click; ⌃⌘M does nothing; ⌘L from
// Home), carry-over and memory, one server, the right cluster and the title.
// jsdom has no Web Animations, so every swap here is the instant one (as
// with reduced motion).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useContext } from 'react'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

const h = vi.hoisted(() => {
  const settings = {
    settingsOpen: false,
    activeSection: 'general',
    openedWith: [] as unknown[],
    openSettings: (section?: unknown) => {
      settings.openedWith.push(section)
      settings.settingsOpen = true
    },
    closeSettings: () => {
      settings.settingsOpen = false
    },
    keybindings: {} as Record<string, string>,
    orgChart: true,
  }
  const feedback = { waitingCount: 2, waitingStale: false, waitingUnsupported: false, refreshWaitingCount: async () => undefined }
  // Home's Tickets badge: every server's own count, summed (stores/home-tickets).
  const homeBadge = { badge: 7 as number | '?', stale: true, title: '5 on This computer, 2 on Studio (offline)', heldWith: [] as boolean[] }
  return { settings, feedback, homeBadge, unread: { byKey: {} }, projects: { projects: [] as unknown[] } }
})

function hookOf<T extends object>(state: T): ((sel: (s: T) => unknown) => unknown) & { getState: () => T } {
  const hook = ((sel: (s: T) => unknown) => sel(state)) as ((sel: (s: T) => unknown) => unknown) & { getState: () => T }
  hook.getState = () => state
  return hook
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(async () => ({ hasRunCommand: false })) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: hookOf(h.settings) }))
vi.mock('@/stores/feedback', () => ({ useFeedbackStore: hookOf(h.feedback), initFeedbackEvents: vi.fn() }))
vi.mock('@/stores/project-groups', () => ({ initProjectGroupEvents: vi.fn() }))
vi.mock('@/stores/unread', () => ({ selectProjectBadgeCount: () => 0, useUnreadStore: hookOf(h.unread) }))
vi.mock('@/stores/projects', () => ({ useProjectsStore: hookOf(h.projects) }))
vi.mock('@/components/Mail/mail-tab', () => ({ useMailTabShown: () => true }))
vi.mock('@/lib/remote-session', () => ({ reviveRemoteSession: vi.fn() }))
vi.mock('@/stores/home-tickets-instance', () => ({
  useHomeTicketsBadge: (on: boolean) => {
    h.homeBadge.heldWith.push(on)
    return { badge: h.homeBadge.badge, stale: h.homeBadge.stale, title: h.homeBadge.title, lines: [h.homeBadge.title], ariaLabel: 'Tickets assigned to you, on your servers, 7 waiting on you, last known' }
  },
}))
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})
vi.mock('@/components/Timer/TimerButton', () => ({ default: () => <span data-stub="timer" /> }))
vi.mock('@/components/Timer/UsageButton', async () => {
  const { TopBarFollowRoomContext } = await vi.importActual<typeof import('./top-bar-scope')>('./top-bar-scope')
  return {
    default: function Usage() {
      return <span data-stub="usage" data-follows-room={String(useContext(TopBarFollowRoomContext))} />
    },
  }
})
vi.mock('@/components/Timer/KeepAwakeButton', () => ({ default: () => <span data-stub="keep-awake" /> }))
vi.mock('@/components/Help/HelpButton', () => ({ default: () => <span data-stub="help" /> }))
vi.mock('@/components/SendFeedback/SendFeedbackButton', () => ({ default: () => <span data-stub="send-feedback" /> }))
vi.mock('@/components/Voice/VoiceButton', () => ({
  default: ({ withPipe }: { withPipe?: boolean }) => <span data-stub="voice" data-with-pipe={withPipe ? 'yes' : 'no'} />,
}))
vi.mock('@/components/Presence/PresenceRoster', () => ({ default: () => <span data-stub="presence" /> }))
vi.mock('./AdminProfileButton', () => ({ default: () => <span data-stub="profile" /> }))
vi.mock('./DesktopChromeLeft', () => ({ default: () => <span data-stub="chrome-left" /> }))
vi.mock('./K2MarkButton', () => ({ default: () => <span data-stub="mark" /> }))
vi.mock('./DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="chrome-right">{children}</div>,
}))

import TopBar from './TopBar'
import PageTabs from './PageTabs'
import ServerSwitcher from './ServerSwitcher'
import TopBarUtilities from './TopBarUtilities'
import TopBarPipe from './TopBarPipe'
import { navTabsInOrder } from './NavLeft'
import { __resetNavSwapForTests } from './nav-swap'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useServerSwitcherStore } from '@/stores/server-switcher'
import { NAV_HOME_SERVER_KEY, modeForSpot, swapTarget, useNavModeStore } from '@/stores/nav-mode'
import { INITIAL_STATUS, useHomesSyncStatus } from '@/lib/homes-sync/runner'
import { usePresenceStore } from '@/stores/presence'
import { resetServerIntent } from '@/components/Settings/ProfilePanel/server-switch-intent'

const studio: ConnectHost = {
  id: 'studio',
  label: 'Studio',
  hostname: 'studio.example.test',
  port: 443,
  secure: true,
  token: 'tok',
  remember: false,
  lastConnectedAt: null,
}

const ALL = { mail: true, orgChart: true }

function setup(page: 'home' | 'agents' | 'projects', hosts: ConnectHost[] = [studio]): void {
  act(() => {
    useConnectHostStore.setState({ activeHost: 'local', hosts })
    usePageViewStore.getState().setPage(page)
  })
}

const tabNames = (root: ParentNode): string[] =>
  Array.from(root.querySelectorAll('[data-nav-group] [data-nav-tab]')).map((b) => b.getAttribute('aria-label') ?? '')

const leftCluster = (root: ParentNode): Element => {
  const t = root.querySelector('[data-page-tabs]')
  if (!t?.parentElement) throw new Error('no left cluster')
  return t.parentElement
}

beforeEach(() => {
  localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
  Element.prototype.scrollIntoView = () => {}
  __resetNavSwapForTests()
  useNavModeStore.setState({ mode: 'server', last: { home: null, server: null } })
})

afterEach(() => {
  cleanup()
  act(() => {
    usePageViewStore.getState().setPage('agents')
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
    useServerSwitcherStore.setState({ open: false })
  })
  h.settings.settingsOpen = false
  h.settings.openedWith = []
  resetServerIntent()
  localStorage.clear()
})

describe('the mode rules', () => {
  it('a page in one mode only sets the mode; Projects and Tickets keep it', () => {
    expect(modeForSpot('home', 'server')).toBe('home')
    expect(modeForSpot('mail', 'server')).toBe('home')
    expect(modeForSpot('agents', 'home')).toBe('server')
    expect(modeForSpot('settings', 'home')).toBe('server')
    expect(modeForSpot('projects', 'home')).toBe('home')
    expect(modeForSpot('feedback', 'server')).toBe('server')
  })

  it('a swap carries Projects and Tickets over, and lands elsewhere on the last page, else the first', () => {
    const none = { home: null, server: null }
    expect(swapTarget('projects', 'server', none, ALL)).toBe('projects')
    expect(swapTarget('feedback', 'home', none, ALL)).toBe('feedback')
    expect(swapTarget('home', 'server', none, ALL)).toBe('agents')
    expect(swapTarget('agents', 'home', none, ALL)).toBe('home')
    expect(swapTarget('home', 'server', { home: null, server: 'wiki' }, ALL)).toBe('wiki')
    expect(swapTarget('wiki', 'home', { home: 'mail', server: null }, ALL)).toBe('mail')
    // A remembered page that can't show now falls back to the first.
    expect(swapTarget('wiki', 'home', { home: 'mail', server: null }, { mail: false, orgChart: true })).toBe('home')
    expect(swapTarget('home', 'server', { home: null, server: 'orgChart' }, { mail: true, orgChart: false })).toBe('agents')
  })

  it('the tab lists: Home, Server, and one list with one server', () => {
    expect(navTabsInOrder('home', false, ALL)).toEqual(['home', 'projects', 'feedback', 'mail', 'gardens', 'settings'])
    expect(navTabsInOrder('server', false, ALL)).toEqual(['agents', 'projects', 'feedback', 'wiki', 'orgChart', 'settings'])
    expect(navTabsInOrder('home', true, ALL)).toEqual(['home', 'agents', 'projects', 'feedback', 'mail', 'wiki', 'orgChart', 'gardens', 'settings'])
    expect(navTabsInOrder('server', false, { mail: false, orgChart: false })).toEqual(['agents', 'projects', 'feedback', 'wiki', 'settings'])
  })

})

describe('the bar, two servers saved', () => {
  it('Home: the toggle first, then Chats Projects Tickets Mail Gardens Settings; no picker; the house only on the card', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    const left = leftCluster(container)
    const toggle = container.querySelector('[data-nav-toggle]')
    expect(toggle?.tagName).toBe('BUTTON')
    expect(toggle?.getAttribute('aria-label')).toBe('Mode: Home. Switch to Server: This computer')
    // Only Switch Home / Server (⌃⌘0, rebindable): no fixed second chord.
    expect(toggle?.getAttribute('aria-keyshortcuts')).toBe('Control+Alt+0')
    expect(toggle?.getAttribute('title')).toBe('Switch to Server: This computer (Ctrl+Alt+0)')
    // Far left of the nav: right after the window chrome and the mark.
    const kids = Array.from(left.children)
    expect(kids.indexOf(toggle as Element)).toBe(kids.findIndex((k) => k.getAttribute('data-stub') === 'mark') + 1)
    expect(container.querySelector('[data-nav-card="home"][data-front]')).not.toBeNull()
    expect(container.querySelector('[data-nav-card="server"][data-back]')).not.toBeNull()
    expect(container.querySelector('[data-nav-card="home"] [data-k2-icon="home"]')).not.toBeNull()
    expect(tabNames(container)).toEqual(['Chats', 'Projects', 'Tickets', 'Mail', 'Gardens', 'Settings'])
    expect(container.querySelector('[data-nav-group] [data-k2-icon="home"]')).toBeNull()
    expect(container.querySelector('[data-nav-tab="home"] [data-k2-icon="chats"]')).not.toBeNull()
    expect(container.querySelector('[data-testid="server-switcher-trigger"]')).toBeNull()
    // One picker in the bar: TopBar's own copy stands aside.
    expect(container.querySelectorAll('[data-server-switcher]').length).toBe(1)
  })

  it('Gardens: the ensō rests still and draws itself in again on hover, as the old Zen toggle did', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    const gardens = container.querySelector('[data-nav-tab="gardens"]') as HTMLElement
    const icon = (): Element | null => gardens.querySelector('svg[data-zen-icon="enso"]')
    expect(icon()?.getAttribute('data-zen-icon-motion')).toBe('still')
    expect(gardens.querySelector('mask')).toBeNull()
    act(() => void fireEvent.mouseEnter(gardens))
    expect(icon()?.getAttribute('data-zen-icon-motion')).toBe('play')
    expect(gardens.querySelector('mask [data-zen-icon-part="enso-draw"]')).not.toBeNull()
  })

  it('a click swaps to Server: Agents the first time, the picker between the toggle and the group', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    fireEvent.click(container.querySelector('[data-nav-toggle]') as Element)
    expect(usePageViewStore.getState().page).toBe('agents')
    expect(tabNames(container)).toEqual(['Agents', 'Projects', 'Tickets', 'Library', 'Org', 'Settings'])
    const kids = Array.from(leftCluster(container).children)
    const t = kids.findIndex((k) => k.hasAttribute('data-nav-toggle'))
    expect(kids[t + 1].hasAttribute('data-server-switcher')).toBe(true)
    expect(kids[t + 1].querySelector('[data-testid="server-switcher-trigger"]')).not.toBeNull()
    expect(kids[t + 2].hasAttribute('data-nav-group')).toBe(true)
    expect(container.querySelector('[data-nav-card="server"][data-front]')).not.toBeNull()
    expect(container.querySelector('[data-nav-toggle]')?.getAttribute('aria-label')).toBe('Mode: Server, This computer. Switch to Home')
  })

  it('⌃⌘M and Ctrl+Alt+M do nothing with the toggle on screen: the key passes on', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(container.querySelector('[data-nav-toggle]')).not.toBeNull()
    for (const mods of [{ ctrlKey: true, metaKey: true }, { ctrlKey: true, altKey: true }]) {
      const e = new KeyboardEvent('keydown', { key: 'm', code: 'KeyM', bubbles: true, cancelable: true, ...mods })
      act(() => {
        window.dispatchEvent(e)
      })
      expect(e.defaultPrevented).toBe(false)
      expect(useNavModeStore.getState().mode).toBe('home')
    }
  })

  it('a click swaps; Projects carries over; other pages are remembered per mode', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    const swap = () => act(() => fireEvent.click(container.querySelector('[data-nav-toggle]') as HTMLElement))
    act(() => usePageViewStore.getState().setPage('mail'))
    swap() // Home (Mail) → Server: first time, Agents
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(usePageViewStore.getState().page).toBe('agents')
    swap() // back to Home's last page: Mail
    expect(usePageViewStore.getState().page).toBe('mail')
    act(() => usePageViewStore.getState().setPage('projects'))
    swap() // Projects is in both: it stays
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(usePageViewStore.getState().page).toBe('projects')
    swap()
    expect(useNavModeStore.getState().mode).toBe('home')
    expect(usePageViewStore.getState().page).toBe('projects')
  })

  it('⌘L in Home swaps to Server and the picker opens there', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    act(() => useServerSwitcherStore.getState().setOpen(true))
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(usePageViewStore.getState().page).toBe('agents')
    expect(useServerSwitcherStore.getState().open).toBe(true)
    expect(container.querySelector('[data-testid="server-switcher-trigger"]')?.getAttribute('aria-expanded')).toBe('true')
  })

  it("Home's Tickets is across servers: no \"soon\" note, and its badge is every server's count summed", () => {
    setup('home')
    useNavModeStore.setState({ mode: 'home' })
    h.homeBadge.heldWith = []
    const { container, rerender } = render(<PageTabs />)
    const tab = (): Element | null => container.querySelector('[data-nav-tab="feedback"]')
    expect(tab()?.textContent).toContain('7')
    expect(h.homeBadge.heldWith.at(-1)).toBe(true)
    expect(tab()?.getAttribute('aria-description')).toBe('Tickets assigned to you, on your servers, 7 waiting on you, last known')
    act(() => usePageViewStore.getState().setPage('feedback'))
    rerender(<PageTabs />)
    expect(container.textContent).not.toContain('Across servers soon')
    // Server mode: this server's own count, and the Home count isn't held.
    act(() => useNavModeStore.setState({ mode: 'server' }))
    rerender(<PageTabs />)
    expect(tab()?.textContent).toContain('2')
    expect(tab()?.textContent).not.toContain('7')
    expect(h.homeBadge.heldWith.at(-1)).toBe(false)
  })

  it('Home\'s Projects is across servers now: no "soon" note in either mode', () => {
    setup('projects')
    useNavModeStore.setState({ mode: 'home' })
    const { container, rerender } = render(<PageTabs />)
    expect(container.textContent).not.toContain('Across servers soon')
    act(() => useNavModeStore.setState({ mode: 'server' }))
    rerender(<PageTabs />)
    expect(container.textContent).not.toContain('Across servers soon')
  })
})

describe("Home's cog: this computer's Settings", () => {
  const homeCog = (root: ParentNode): HTMLElement => {
    const cog = root.querySelector('[data-nav-group="home"] [data-nav-tab="settings"]')
    if (!(cog instanceof HTMLElement)) throw new Error("no cog in Home's tabs")
    return cog
  }

  it("on this computer's server: Settings opens at once and the bar follows to Server", () => {
    setup('home')
    const pickHost = vi.fn()
    const realPick = useConnectHostStore.getState().pickHost
    act(() => useConnectHostStore.setState({ connectionStatus: 'connected', pickHost }))
    try {
      const top = (): React.JSX.Element => <TopBar projectName="atlas" workspaceName="living-room" />
      const { container, rerender } = render(top())
      act(() => fireEvent.click(homeCog(container)))
      expect(pickHost).not.toHaveBeenCalled()
      expect(h.settings.settingsOpen).toBe(true)
      // The cog's own Settings, as the Server tab opens it (no page named).
      expect(h.settings.openedWith).toEqual([undefined])
      rerender(top())
      expect(useNavModeStore.getState().mode).toBe('server')
      expect(container.querySelector('[data-nav-group="server"] [data-nav-tab="settings"]')?.getAttribute('aria-pressed')).toBe('true')
      expect(useConnectHostStore.getState().activeHost).toBe('local')
    } finally {
      act(() => useConnectHostStore.setState({ pickHost: realPick }))
    }
  })

  it("on another server: the window switches to this computer's server, then its Settings opens there", () => {
    setup('home')
    const pickHost = vi.fn((host: 'local' | ConnectHost) => useConnectHostStore.setState({ activeHost: host, connectionStatus: 'connecting' }))
    const realPick = useConnectHostStore.getState().pickHost
    act(() => useConnectHostStore.setState({ activeHost: studio, connectionStatus: 'connected', pickHost }))
    try {
      const top = (): React.JSX.Element => <TopBar projectName="atlas" workspaceName="living-room" />
      const { container, rerender } = render(top())
      act(() => fireEvent.click(homeCog(container)))
      expect(pickHost).toHaveBeenCalledWith('local')
      expect(useConnectHostStore.getState().activeHost).toBe('local')
      // Nothing opens until this computer's server is connected.
      expect(h.settings.settingsOpen).toBe(false)
      act(() => useConnectHostStore.setState({ connectionStatus: 'connected' }))
      expect(h.settings.settingsOpen).toBe(true)
      expect(h.settings.openedWith).toEqual(['general'])
      rerender(top())
      expect(useNavModeStore.getState().mode).toBe('server')
    } finally {
      act(() => useConnectHostStore.setState({ pickHost: realPick }))
    }
  })

  it("Server's cog stays this server's: it never switches servers", () => {
    setup('agents')
    const pickHost = vi.fn()
    const realPick = useConnectHostStore.getState().pickHost
    act(() => useConnectHostStore.setState({ activeHost: studio, connectionStatus: 'connected', pickHost }))
    try {
      const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
      const cog = container.querySelector('[data-nav-group="server"] [data-nav-tab="settings"]') as HTMLElement
      act(() => fireEvent.click(cog))
      expect(pickHost).not.toHaveBeenCalled()
      expect(useConnectHostStore.getState().activeHost).toBe(studio)
      expect(h.settings.settingsOpen).toBe(true)
    } finally {
      act(() => useConnectHostStore.setState({ pickHost: realPick }))
    }
  })
})

describe('one server saved', () => {
  it('no toggle; the picker, then one list close to today\'s', () => {
    setup('home', [])
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(container.querySelector('[data-nav-toggle]')).toBeNull()
    expect(container.querySelector('[data-testid="server-switcher-trigger"]')).not.toBeNull()
    expect(tabNames(container)).toEqual(['Chats', 'Agents', 'Projects', 'Tickets', 'Mail', 'Library', 'Org', 'Gardens', 'Settings'])
    fireEvent.keyDown(window, { key: 'm', code: 'KeyM', ctrlKey: true, altKey: true })
    expect(usePageViewStore.getState().page).toBe('home')
  })
})

describe('the right cluster and the title', () => {
  it('today\'s order, without the people and the ensō; the Agents/Home bar still follows a room in Home', () => {
    setup('agents')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    const cluster = container.querySelector('[data-top-bar-cluster]') as Element
    const order = Array.from(cluster.children).map((c) => c.getAttribute('data-stub') ?? (c.hasAttribute('data-top-bar-pipe') ? '|' : c.getAttribute('aria-label')))
    expect(order).toEqual(['voice', 'usage', '|', 'timer', 'keep-awake', 'help', 'send-feedback', '|', 'profile'])
    expect(container.querySelector('[data-zen-enter]')).toBeNull()
    expect(container.querySelector('[data-stub="presence"]')).toBeNull()
    // Today's rule: only Chats (Home) follows a focused remote room; on
    // Agents (Server) the target is the window's server (top-bar-scope).
    expect(container.querySelector('[data-stub="usage"]')?.getAttribute('data-follows-room')).toBe('true')
  })

  it('the title starts with the server: "This computer / atlas / living-room"', () => {
    setup('agents')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    const title = container.querySelector('[data-nav-title]') as Element
    expect(title.textContent?.replace(/\s+/g, ' ').trim()).toBe('This computer/atlas/living-room')
    expect(title.querySelector('[data-k2-icon="monitor"]')).not.toBeNull()
    expect(container.querySelectorAll('[data-nav-title]').length).toBe(1)
  })

  it('Home, a project from another server open: "<its server> / <project>"', async () => {
    const { homeProjectsLive } = await import('@/stores/home-projects-live-instance')
    const { scopeForHost } = await import('@/kessel/server-scope')
    const { useHomeProjectsStore } = await import('@/stores/home-projects')
    setup('projects')
    useNavModeStore.setState({ mode: 'home' })
    const key = scopeForHost(studio).hostKey
    useHomeProjectsStore.setState({ projects: [{ address: `g1::${key}`, label: 'Launch film' }] })
    act(() => homeProjectsLive().store.setState({ selected: `g1::${key}` }))
    const { container } = render(
      <div data-chrome="bar">
        <div>
          <PageTabs />
          <ServerSwitcher />
        </div>
        <TopBarUtilities />
      </div>,
    )
    const words = (): string | undefined =>
      container.querySelector('[data-nav-title]')?.textContent?.replace(/\s+/g, ' ').trim()
    expect(words()).toBe('Studio/Launch film')
    // Closed again: the page's own title.
    act(() => homeProjectsLive().store.setState({ selected: null }))
    expect(words()).toBe('This computer/Projects')
    useHomeProjectsStore.setState({ projects: [] })
  })

  it('a page bar names its page: "This computer / Projects"', () => {
    setup('projects')
    const { container } = render(
      <div data-chrome="bar">
        <div>
          <PageTabs />
          <ServerSwitcher />
        </div>
        <TopBarUtilities />
      </div>,
    )
    const title = container.querySelector('[data-nav-title]') as Element
    expect(title.textContent?.replace(/\s+/g, ' ').trim()).toBe('This computer/Projects')
    // One picker: the page bar's own copy stands aside.
    expect(container.querySelectorAll('[data-testid="server-switcher-trigger"]').length).toBe(1)
  })
})

describe('no sync badge on the Chats tab', () => {
  afterEach(() => useHomesSyncStatus.setState({ ...INITIAL_STATUS }))

  it('the Home tab shows only its icon, even while Home is syncing or stuck', () => {
    for (const phase of ['synced', 'offline', 'error'] as const) {
      act(() => useHomesSyncStatus.setState({ ...INITIAL_STATUS, phase, pending: 2 }))
      setup('home')
      const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
      expect(container.querySelector('[data-testid="homes-sync-badge"]')).toBeNull()
      const tab = container.querySelector('[data-nav-tab="home"]') as Element
      expect(Array.from(tab.children).map((c) => c.tagName.toLowerCase())).toEqual(['svg'])
      cleanup()
    }
  })
})

describe('the picker’s neck (top-bar-merge.ts)', () => {
  const pull = (root: ParentNode): string => (root.querySelector('[data-nav-group]') as HTMLElement).style.getPropertyValue('--k2-nav-cluster-gap')

  it('Server pulls the tabs to the neck’s gap from the picker; Home (no picker) keeps the cluster’s gap', () => {
    setup('agents')
    const { container, unmount } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(container.querySelector('[data-testid="server-switcher-trigger"]')).not.toBeNull()
    expect(pull(container)).toBe('14px')
    unmount()
    setup('home')
    const home = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(pull(home.container)).toBe('')
  })
})

describe('the people bubble (in place of ⋯)', () => {
  const person = (name: string, role = 'member') =>
    ({ user: name, role, windowCount: 1, connectedAt: 0, workspaces: [] }) as unknown as ReturnType<typeof usePresenceStore.getState>['roster'][number]
  afterEach(() => {
    act(() => usePresenceStore.setState({ roster: [], supported: false }))
  })

  it('Server, with someone else here: the faces in their own bubble after the tabs, no ⋯; a click opens the people', () => {
    setup('agents')
    act(() => usePresenceStore.setState({ roster: [person('rosita', 'owner'), person('alice'), person('bo'), person('cy'), person('di')], supported: true }))
    const { container, getByText } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(container.querySelector('[data-nav-more]')).toBeNull()
    const bubble = container.querySelector('[data-nav-people]') as HTMLElement
    expect(bubble).not.toBeNull()
    expect(bubble.getAttribute('data-material')).toBe('frost')
    // After the tabs and the bar's divider, the neck's pull on it.
    expect(bubble.previousElementSibling?.hasAttribute('data-top-bar-pipe')).toBe(true)
    expect(bubble.previousElementSibling?.previousElementSibling?.hasAttribute('data-nav-group')).toBe(true)
    expect(bubble.style.getPropertyValue('--k2-nav-cluster-gap')).toBe('14px')
    // Three faces, then +2.
    expect(bubble.querySelectorAll('[data-presence-more]')).toHaveLength(1)
    expect(bubble.querySelector('[data-presence-more]')?.getAttribute('data-presence-more')).toBe('2')
    const button = bubble.querySelector('button') as HTMLButtonElement
    expect(button.getAttribute('aria-label')).toBe('People here (5)')
    fireEvent.click(button)
    expect(getByText('Connected users')).toBeTruthy()
  })

  it('guard: with someone else here, exactly one divider before the people, the bar’s own (TopBarPipe)', () => {
    setup('agents')
    act(() => usePresenceStore.setState({ roster: [person('rosita', 'owner'), person('alice'), person('bo')], supported: true }))
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    const left = leftCluster(container)
    const pipes = left.querySelectorAll(':scope > [data-top-bar-pipe]')
    expect(pipes).toHaveLength(1)
    const bubble = left.querySelector(':scope > [data-nav-people]') as HTMLElement
    expect(bubble.previousElementSibling).toBe(pipes[0])
    // The shared divider itself, not a look-alike: its markup, plus the
    // people's neck token for top-bar-merge.css to centre it with.
    const shared = render(<TopBarPipe />).container.firstElementChild as HTMLElement
    const pipe = pipes[0] as HTMLElement
    expect(pipe.tagName).toBe(shared.tagName)
    expect(pipe.className).toBe(shared.className)
    expect(pipe.getAttribute('aria-hidden')).toBe('true')
    expect(pipe.style.getPropertyValue('--k2-nav-cluster-gap')).toBe('14px')
  })

  it('guard: nobody else here, or Home: no people and no divider before them', () => {
    setup('agents')
    act(() => usePresenceStore.setState({ roster: [person('rosita', 'owner')], supported: true }))
    const alone = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(leftCluster(alone.container).querySelector('[data-nav-people]')).toBeNull()
    expect(leftCluster(alone.container).querySelector('[data-top-bar-pipe]')).toBeNull()
    alone.unmount()
    setup('home')
    act(() => usePresenceStore.setState({ roster: [person('rosita', 'owner'), person('alice')], supported: true }))
    const home = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(leftCluster(home.container).querySelector('[data-nav-people]')).toBeNull()
    expect(leftCluster(home.container).querySelector('[data-top-bar-pipe]')).toBeNull()
  })

  it('alone, or in Home: no bubble', () => {
    setup('agents')
    act(() => usePresenceStore.setState({ roster: [person('rosita', 'owner')], supported: true }))
    const alone = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(alone.container.querySelector('[data-nav-people]')).toBeNull()
    alone.unmount()
    setup('home')
    act(() => usePresenceStore.setState({ roster: [person('rosita', 'owner'), person('alice')], supported: true }))
    const home = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(home.container.querySelector('[data-nav-people]')).toBeNull()
  })
})

describe('the guided tours’ anchors', () => {
  const count = (root: ParentNode, id: string): number => root.querySelectorAll(`[data-tour="${id}"]`).length
  const TABS = ['home', 'agents', 'projects', 'feedback', 'mail', 'wiki', 'orgChart', 'gardens', 'settings']

  it('one server: the picker and every tab once, and no toggle', () => {
    setup('agents', [])
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(count(container, 'nav-toggle')).toBe(0)
    expect(count(container, 'nav-picker')).toBe(1)
    for (const tab of TABS) expect([tab, count(container, `nav-tab-${tab}`)]).toEqual([tab, 1])
  })

  it('two servers in Home: the toggle; Home’s tabs; no anchor on Home’s cog or its hidden picker', () => {
    setup('home')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(count(container, 'nav-toggle')).toBe(1)
    expect(count(container, 'nav-picker')).toBe(0)
    for (const tab of ['home', 'projects', 'feedback', 'mail', 'gardens']) expect([tab, count(container, `nav-tab-${tab}`)]).toEqual([tab, 1])
    expect(container.querySelector('[data-nav-tab="settings"]')?.hasAttribute('data-tour')).toBe(false)
    expect(count(container, 'nav-tab-settings')).toBe(0)
  })

  it('two servers in Server: the toggle, the picker and Server’s tabs, with its cog', () => {
    setup('agents')
    const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
    expect(count(container, 'nav-toggle')).toBe(1)
    expect(count(container, 'nav-picker')).toBe(1)
    for (const tab of ['agents', 'projects', 'feedback', 'wiki', 'orgChart', 'settings']) expect([tab, count(container, `nav-tab-${tab}`)]).toEqual([tab, 1])
    act(() => useServerSwitcherStore.setState({ open: true }))
    expect(count(container, 'nav-picker-menu')).toBe(1)
  })

  it('the old bar keeps only Agents and the cog, for the workspace and make-an-agent tours', () => {
    localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
    setup('agents', [])
    const { container } = render(<PageTabs />)
    expect(Array.from(container.querySelectorAll('[data-tour]')).map((e) => e.getAttribute('data-tour'))).toEqual([
      'nav-tab-agents',
      'nav-tab-settings',
    ])
  })
})

// @vitest-environment jsdom
//
// The connecting screen's bar during a server swap, with the Home | Server
// switch on (PendingNavBar): the real bar, pending. The toggle with the
// picked server's card, the live picker, the tabs NavLeft will draw (dimmed,
// inert, the landing tab selected), "[icon] <server> · Connecting…", and on
// the right Help, Feedback and the profile after the new server's tools'
// room. The sign-in page for a server the window is moving to draws the same
// bar for that server. Switch off, or not a swap (startup, a sign-in that
// doesn't move the window), the bar is today's.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

const h = vi.hoisted(() => {
  // Stores evaluated on import fetch at once; nothing here reaches a network.
  globalThis.fetch = (async () => new Response('{}', { status: 200 })) as typeof fetch
  const settings = {
    settingsOpen: false,
    openSettings: () => {
      settings.settingsOpen = true
    },
    closeSettings: () => {
      settings.settingsOpen = false
    },
    keybindings: {} as Record<string, string>,
    orgChart: true,
  }
  const feedback = { waitingCount: 2, waitingStale: false, waitingUnsupported: false, refreshWaitingCount: async () => undefined }
  return { settings, feedback, unread: { byKey: {} }, projects: { projects: [] as unknown[] }, mail: { shown: true } }
})

function hookOf<T extends object>(state: T): ((sel: (s: T) => unknown) => unknown) & { getState: () => T } {
  const hook = ((sel: (s: T) => unknown) => sel(state)) as ((sel: (s: T) => unknown) => unknown) & { getState: () => T }
  hook.getState = () => state
  return hook
}

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(async () => ({ hasRunCommand: false })), daemonCliPost: vi.fn() }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: hookOf(h.settings) }))
vi.mock('@/stores/feedback', () => ({ useFeedbackStore: hookOf(h.feedback), initFeedbackEvents: vi.fn() }))
vi.mock('@/stores/project-groups', () => ({ initProjectGroupEvents: vi.fn() }))
vi.mock('@/stores/unread', () => ({ selectProjectBadgeCount: () => 0, useUnreadStore: hookOf(h.unread) }))
vi.mock('@/stores/projects', () => ({ useProjectsStore: hookOf(h.projects) }))
vi.mock('@/components/Mail/mail-tab', () => ({ useMailTabShown: () => h.mail.shown }))
vi.mock('@/components/Home/HomesSyncBadge', () => ({ HomesSyncBadge: () => null }))
vi.mock('@/lib/remote-session', () => ({ reviveRemoteSession: vi.fn() }))
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})
vi.mock('./DesktopChromeLeft', () => ({ default: () => <span data-stub="chrome-left" /> }))
vi.mock('./K2MarkButton', () => ({ default: () => <span data-stub="mark" /> }))
vi.mock('./DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="chrome-right">{children}</div>,
}))

import GateChrome from './GateChrome'
import PageTabs from './PageTabs'
import { navTabsInOrder } from './NavLeft'
import { rememberPageTabsShape } from './page-tabs-shape'
import { __resetPendingBarForTests, lastBarToolsRoom, measureBarToolsRoom, notePendingBarGone, fadeInAfterPending } from './pending-bar'
import { MonitorIcon, ServerIcon } from '@/components/icons/K2Icons'
import { SEND_FEEDBACK_LABEL } from '@/lib/product-feedback'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { NAV_HOME_SERVER_KEY, useNavModeStore } from '@/stores/nav-mode'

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

/** The window was on this computer and picked Studio (or the reverse). */
function swapTo(target: 'local' | ConnectHost, page: 'agents' | 'projects' | 'home' = 'agents', hosts: ConnectHost[] = [studio]): void {
  act(() => {
    useConnectHostStore.setState({ activeHost: target, hosts })
    usePageViewStore.getState().setPage(page)
  })
}

const iconHtml = (icon: React.ReactElement): string => {
  const { container, unmount } = render(icon)
  const html = container.innerHTML
  unmount()
  return html
}

const q = (root: ParentNode, sel: string): HTMLElement => {
  const el = root.querySelector<HTMLElement>(sel)
  if (!el) throw new Error(`missing ${sel}`)
  return el
}

const tabsOf = (root: ParentNode, sel: string): string[] =>
  Array.from(root.querySelectorAll(`${sel} [data-nav-tab]`)).map((b) => `${b.getAttribute('data-nav-tab')}:${b.getAttribute('aria-label')}`)

beforeEach(() => {
  localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
  Element.prototype.scrollIntoView = () => {}
  useNavModeStore.setState({ mode: 'server', last: { home: null, server: null }, pending: null })
  __resetPendingBarForTests()
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  act(() => {
    usePageViewStore.getState().setPage('agents')
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
  })
  h.settings.settingsOpen = false
  h.mail.shown = true
  localStorage.clear()
})

describe('a server swap with the switch on: the pending bar', () => {
  it('the toggle shows both cards, the Server card with the picked server, and a click does nothing', () => {
    swapTo(studio)
    const { container } = render(<GateChrome swap />)
    expect(container.querySelector('[data-nav-toggle-footprint]')).toBe(null)
    const toggle = q(container, 'button[data-nav-toggle]')
    expect(toggle.getAttribute('data-nav-toggle')).toBe('server')
    expect(toggle.getAttribute('aria-disabled')).toBe('true')
    expect(toggle.getAttribute('aria-label')).toContain('Studio')
    const server = q(toggle, '[data-nav-card="server"]')
    expect(server.hasAttribute('data-front')).toBe(true)
    expect(q(toggle, '[data-nav-card="home"]').hasAttribute('data-back')).toBe(true)
    expect(server.style.getPropertyValue('--nav-card-tint')).toBe('var(--color-text-muted)')
    expect(server.innerHTML).toBe(iconHtml(<ServerIcon size={14} />))
    fireEvent.click(toggle)
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(usePageViewStore.getState().page).toBe('agents')
    expect(q(container, 'button[data-nav-toggle]').getAttribute('data-nav-toggle')).toBe('server')
  })

  it('swapping to this computer: the Server card is the monitor', () => {
    swapTo('local')
    const { container } = render(<GateChrome swap />)
    const server = q(container, '[data-nav-toggle] [data-nav-card="server"]')
    expect(server.innerHTML).toBe(iconHtml(<MonitorIcon size={14} />))
    expect(server.innerHTML).not.toBe(iconHtml(<ServerIcon size={14} />))
  })

  it('the picker stays live', () => {
    swapTo(studio)
    const { container } = render(<GateChrome swap />)
    const picker = q(container, '[data-testid="server-switcher-trigger"]')
    expect(picker.hasAttribute('disabled')).toBe(false)
    expect(picker.getAttribute('aria-disabled')).toBe(null)
  })

  it('the tabs: Server\'s, dimmed and inert, the landing tab selected', () => {
    rememberPageTabsShape({ mail: true, orgChart: true })
    swapTo(studio, 'projects')
    const { container } = render(<GateChrome swap />)
    const group = q(container, '[data-nav-group][data-nav-pending]')
    expect(group.getAttribute('data-nav-group')).toBe('server')
    const tabs = Array.from(group.querySelectorAll<HTMLButtonElement>('[data-nav-tab]'))
    expect(tabs.map((t) => t.getAttribute('aria-label'))).toEqual(['Agents', 'Projects', 'Tickets', 'Library', 'Org', 'Settings'])
    for (const t of tabs) {
      expect(t.disabled).toBe(true)
      expect(t.getAttribute('aria-disabled')).toBe('true')
      expect(t.className).toContain('disabled:opacity-50')
    }
    expect(tabs.filter((t) => t.hasAttribute('data-selected')).map((t) => t.getAttribute('data-nav-tab'))).toEqual(['projects'])
    fireEvent.click(tabs[0])
    expect(usePageViewStore.getState().page).toBe('projects')
  })

  it('the title: the picked server, then "Connecting…" in the muted text', () => {
    swapTo(studio)
    const { container } = render(<GateChrome swap />)
    const title = q(container, '[data-nav-title]')
    expect(q(title, '[data-testid="top-bar-title-server-name"]').textContent).toBe('Studio')
    const connecting = q(title, '[data-nav-connecting]')
    expect(connecting.textContent).toBe('Connecting…')
    expect(connecting.className).toContain('text-[var(--color-text-muted)]')
    expect(title.textContent).toBe('Studio·Connecting…')
  })

  it('the right side: Help, Feedback and the profile shown but inert; usage, timer and Keep awake are hidden footprints', () => {
    swapTo(studio)
    const { container } = render(<GateChrome swap />)
    const right = q(container, '[data-stub="chrome-right"] [data-top-bar-cluster]')
    const tools = Array.from(right.querySelectorAll<HTMLButtonElement>('[data-pending-tool]'))
    expect(tools.map((t) => [t.getAttribute('data-pending-tool'), t.getAttribute('aria-label')])).toEqual([
      ['help', 'Help'],
      ['feedback', SEND_FEEDBACK_LABEL],
      ['profile', 'Admin profile'],
    ])
    for (const t of tools) {
      expect(t.getAttribute('aria-disabled')).toBe('true')
      expect(t.querySelector('svg')).not.toBe(null)
    }
    const room = q(right, '[data-nav-pending-room]')
    expect(room.getAttribute('aria-hidden')).toBe('true')
    expect(room.hasAttribute('inert')).toBe(true)
    expect(room.style.visibility).toBe('hidden')
    expect(Array.from(room.querySelectorAll('[data-pending-footprint]')).map((e) => e.getAttribute('data-pending-footprint'))).toEqual([
      'usage',
      'timer',
      'keepAwake',
    ])
    // The room comes first, as the tools do in TopBarUtilities.
    expect(right.firstElementChild).toBe(room)
  })
})

describe('the tab set is NavLeft\'s', () => {
  const cases: Array<{ name: string; mail: boolean; orgChart: boolean; page: 'agents' | 'home'; hosts: ConnectHost[] }> = [
    { name: 'Server, Org on', mail: true, orgChart: true, page: 'agents', hosts: [studio] },
    { name: 'Server, Org off', mail: true, orgChart: false, page: 'agents', hosts: [studio] },
    { name: 'Home, no Mail', mail: false, orgChart: true, page: 'home', hosts: [studio] },
    { name: 'one server', mail: true, orgChart: true, page: 'agents', hosts: [] },
  ]
  for (const c of cases) {
    it(c.name, () => {
      h.mail.shown = c.mail
      h.settings.orgChart = c.orgChart
      rememberPageTabsShape({ mail: c.mail, orgChart: c.orgChart })
      act(() => {
        useConnectHostStore.setState({ activeHost: 'local', hosts: c.hosts })
        usePageViewStore.getState().setPage(c.page)
      })
      const real = render(<div data-real="">{<PageTabs />}</div>)
      const want = tabsOf(real.container, '[data-real] [data-nav-group]')
      real.unmount()
      const gate = render(<GateChrome swap />)
      const got = tabsOf(gate.container, '[data-nav-pending][data-nav-group]')
      expect(got.length).toBeGreaterThan(0)
      expect(got).toEqual(want)
      const mode = c.page === 'home' ? 'home' : 'server'
      expect(got.map((t) => t.split(':')[0])).toEqual(navTabsInOrder(mode, c.hosts.length === 0, c))
    })
  }
  afterEach(() => {
    h.settings.orgChart = true
  })
})

describe('the sign-in page for a server the window is moving to: the same pending bar', () => {
  // The window is still on this computer; the sign-in is for Studio.
  const signInOnLocal = (): void => {
    act(() => {
      useConnectHostStore.setState({ activeHost: 'local', hosts: [studio] })
      usePageViewStore.getState().setPage('agents')
    })
  }

  it('the toggle shows Studio\'s card and is inert; the picker stays live; the tabs are dimmed and inert', () => {
    signInOnLocal()
    const { container } = render(<GateChrome signInTo={studio} />)
    expect(container.querySelector('[data-nav-toggle-footprint]')).toBe(null)
    const toggle = q(container, 'button[data-nav-toggle]')
    expect(toggle.getAttribute('aria-disabled')).toBe('true')
    expect(toggle.getAttribute('aria-label')).toContain('Studio')
    expect(q(toggle, '[data-nav-card="server"]').innerHTML).toBe(iconHtml(<ServerIcon size={14} />))
    expect(q(container, '[data-testid="server-switcher-trigger"]').hasAttribute('disabled')).toBe(false)
    const tabs = Array.from(q(container, '[data-nav-group][data-nav-pending]').querySelectorAll<HTMLButtonElement>('[data-nav-tab]'))
    expect(tabs.length).toBeGreaterThan(0)
    for (const t of tabs) {
      expect(t.disabled).toBe(true)
      expect(t.getAttribute('aria-disabled')).toBe('true')
    }
  })

  it('the title: "[icon] Studio · Sign in"; the right side as the pending bar\'s', () => {
    signInOnLocal()
    const { container } = render(<GateChrome signInTo={studio} />)
    const title = q(container, '[data-nav-title]')
    expect(q(title, '[data-testid="top-bar-title-server-name"]').textContent).toBe('Studio')
    expect(q(title, '[data-testid="top-bar-title-server"]').innerHTML).toContain(iconHtml(<ServerIcon size={13} />))
    expect(title.textContent).toBe('Studio·Sign in')
    const right = q(container, '[data-stub="chrome-right"] [data-top-bar-cluster]')
    expect(Array.from(right.querySelectorAll('[data-pending-tool]')).map((t) => t.getAttribute('data-pending-tool'))).toEqual([
      'help',
      'feedback',
      'profile',
    ])
  })

  it('switch off: exactly today\'s sign-in bar', () => {
    // The earlier bar: '0' (unset is on since 0.47.5).
    localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
    signInOnLocal()
    const today = render(<GateChrome />)
    const html = today.container.innerHTML
    today.unmount()
    const signIn = render(<GateChrome signInTo={studio} />)
    expect(signIn.container.innerHTML).toBe(html)
    expect(signIn.container.querySelector('[data-nav-pending]')).toBe(null)
  })
})

describe('switch off, startup and sign-in keep today\'s bar', () => {
  it('switch off: a swap renders exactly today\'s connecting bar', () => {
    // The earlier bar: '0' (unset is on since 0.47.5).
    localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
    swapTo(studio)
    const today = render(<GateChrome />)
    const html = today.container.innerHTML
    today.unmount()
    const swap = render(<GateChrome swap />)
    expect(swap.container.innerHTML).toBe(html)
    expect(swap.container.querySelector('[data-page-tabs-footprint]')).not.toBe(null)
    expect(swap.container.querySelector('[data-nav-pending]')).toBe(null)
  })

  it('switch on, not a swap (startup, sign-in, Voice & Chat only): the footprints', () => {
    swapTo(studio)
    const { container } = render(<GateChrome />)
    expect(container.querySelector('[data-nav-toggle-footprint]')).not.toBe(null)
    expect(container.querySelector('[data-nav-pending]')).toBe(null)
    expect(container.querySelector('[data-nav-title]')).toBe(null)
    expect(container.querySelector('button[data-nav-toggle]')).toBe(null)
  })
})

describe('no shift: the right side holds the last bar\'s room, and the tabs fade up', () => {
  const rect = (left: number, width: number): DOMRect =>
    ({ x: left, y: 0, left, top: 0, width, height: 24, right: left + width, bottom: 24, toJSON: () => ({}) }) as DOMRect

  it('measures Help\'s offset in the bar on screen when the server changes, and the pending bar keeps it', () => {
    vi.spyOn(HTMLElement.prototype, 'getClientRects').mockImplementation(() => [rect(0, 1)] as unknown as DOMRectList)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      if (this.hasAttribute('data-top-bar-cluster')) return rect(700, 300)
      if (this.getAttribute('data-testid') === 'help-button') return rect(838, 24)
      if (this.hasAttribute('data-nav-pending-room')) return rect(704, 60)
      if (this.getAttribute('data-pending-tool') === 'help') return rect(768, 24)
      return rect(0, 0)
    })
    // The connected bar, as TopBarUtilities draws it.
    const old = render(
      <div data-chrome="bar">
        <div data-top-bar-cluster="">
          <button data-testid="help-button" />
        </div>
      </div>,
    )
    // GateChrome imports the watch; picking Studio measures the old bar.
    swapTo('local')
    expect(lastBarToolsRoom()).toBe(null)
    swapTo(studio)
    expect(lastBarToolsRoom()).toBe(138)
    old.unmount()
    const { container } = render(<GateChrome swap />)
    // 60 + (138 - 68): Help lands 138 px from the cluster's edge again.
    expect(q(container, '[data-nav-pending-room]').style.width).toBe('130px')
  })

  it('opening a sign-in page measures the bar on screen too (the window\'s server has not changed)', () => {
    vi.spyOn(HTMLElement.prototype, 'getClientRects').mockImplementation(() => [rect(0, 1)] as unknown as DOMRectList)
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      if (this.hasAttribute('data-top-bar-cluster')) return rect(700, 300)
      if (this.getAttribute('data-testid') === 'help-button') return rect(812, 24)
      return rect(0, 0)
    })
    swapTo('local')
    const old = render(
      <div data-chrome="bar">
        <div data-top-bar-cluster="">
          <button data-testid="help-button" />
        </div>
      </div>,
    )
    expect(lastBarToolsRoom()).toBe(null)
    act(() => {
      useConnectHostStore.getState().requestSignIn(studio)
    })
    expect(useConnectHostStore.getState().activeHost).toBe('local')
    expect(lastBarToolsRoom()).toBe(112)
    old.unmount()
    act(() => {
      useConnectHostStore.getState().cancelSignIn()
    })
  })

  it('without a measurement, the footprints keep their own size', () => {
    measureBarToolsRoom()
    expect(lastBarToolsRoom()).toBe(null)
    swapTo(studio)
    const { container } = render(<GateChrome swap />)
    expect(q(container, '[data-nav-pending-room]').style.width).toBe('')
  })

  it('the real tabs fade up from the pending look only right after a pending bar', () => {
    const animate = vi.fn()
    const group = document.createElement('div')
    group.innerHTML = '<button data-page-tab></button><button data-page-tab></button>'
    for (const b of Array.from(group.children)) (b as HTMLElement & { animate: typeof animate }).animate = animate
    vi.stubGlobal('matchMedia', () => ({ matches: false }))
    fadeInAfterPending(group)
    expect(animate).not.toHaveBeenCalled()
    notePendingBarGone()
    fadeInAfterPending(group)
    expect(animate).toHaveBeenCalledTimes(2)
    expect(animate.mock.calls[0][0]).toEqual([{ opacity: 0.5 }, { opacity: 1 }])
    animate.mockClear()
    vi.stubGlobal('matchMedia', () => ({ matches: true }))
    notePendingBarGone()
    fadeInAfterPending(group)
    expect(animate).not.toHaveBeenCalled()
    vi.unstubAllGlobals()
  })

  it('the real bar (NavLeft) fades its tabs up when it replaces the pending bar', () => {
    swapTo(studio)
    const animate = vi.fn()
    Object.defineProperty(HTMLElement.prototype, 'animate', { value: animate, configurable: true, writable: true })
    vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }))
    try {
      const before = render(<PageTabs />)
      expect(animate).not.toHaveBeenCalled()
      before.unmount()
      const gate = render(<GateChrome swap />)
      gate.unmount()
      const after = render(<PageTabs />)
      const tabs = after.container.querySelectorAll('[data-nav-group] [data-page-tab]').length
      expect(tabs).toBeGreaterThan(0)
      expect(animate.mock.calls.filter((c) => JSON.stringify(c[0]) === JSON.stringify([{ opacity: 0.5 }, { opacity: 1 }]))).toHaveLength(tabs)
    } finally {
      delete (HTMLElement.prototype as { animate?: unknown }).animate
      vi.unstubAllGlobals()
    }
  })

  it('the pending bar going away arms the fade', () => {
    swapTo(studio)
    const animate = vi.fn()
    const group = document.createElement('div')
    group.innerHTML = '<button data-page-tab></button>'
    ;(group.firstElementChild as HTMLElement & { animate: typeof animate }).animate = animate
    vi.stubGlobal('matchMedia', () => ({ matches: false }))
    const gate = render(<GateChrome swap />)
    fadeInAfterPending(group)
    expect(animate).not.toHaveBeenCalled()
    gate.unmount()
    fadeInAfterPending(group)
    expect(animate).toHaveBeenCalledTimes(1)
    vi.unstubAllGlobals()
  })
})

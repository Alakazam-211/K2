// @vitest-environment jsdom
//
// Today's top bar, recorded before the Home | Server bar was built behind its
// switch (home-server-bar.ts). With the switch off ('0' on this computer; the
// bar is on by default since 0.47.0), nothing a person sees may change: the same elements, in the same order, with the same names. The
// snapshots below were taken from the bar as it was, so any drift fails here.
//
// The leaf buttons (timer, usage, help and so on) are stubs: they are not part
// of the change. What is real is how the bar is put together: TopBar, the page
// tabs, the server switcher, the right cluster, the centre title and Gardens.
// The page bars (Projects, Tickets, Mail, Wiki, Org Chart, Settings) are each
// built from the same three parts, PageTabs, ServerSwitcher and
// TopBarUtilities, in that order; the third case renders exactly that.

import { afterEach, describe, expect, it, vi, beforeEach } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { act, cleanup, render } from '@testing-library/react'

const h = vi.hoisted(() => {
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
  return { settings, feedback, unread: { byKey: {} }, projects: { projects: [] as unknown[] } }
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
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})
vi.mock('@/components/Timer/TimerButton', () => ({ default: () => <span data-stub="timer" /> }))
vi.mock('@/components/Timer/UsageButton', () => ({ default: () => <span data-stub="usage" /> }))
vi.mock('@/components/Timer/KeepAwakeButton', () => ({ default: () => <span data-stub="keep-awake" /> }))
vi.mock('@/components/Help/HelpButton', () => ({ default: () => <span data-stub="help" /> }))
vi.mock('@/components/SendFeedback/SendFeedbackButton', () => ({ default: () => <span data-stub="send-feedback" /> }))
vi.mock('@/components/Voice/VoiceButton', () => ({
  default: ({ withPipe }: { withPipe?: boolean }) => <span data-stub="voice" data-with-pipe={withPipe ? 'yes' : 'no'} />,
}))
vi.mock('@/components/Presence/PresenceRoster', () => ({
  default: ({ trailing }: { trailing?: (o: { withPipe: boolean }) => React.ReactNode }) => (
    <span data-stub="presence">{trailing?.({ withPipe: true })}</span>
  ),
}))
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
import GateChrome from './GateChrome'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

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

/** Every element in order, with the attributes a person sees or hears. */
function outline(root: Element): string[] {
  const keep = ['data-stub', 'aria-label', 'title', 'data-testid', 'data-top-bar-pipe', 'data-selected', 'aria-pressed']
  return Array.from(root.querySelectorAll('*'))
    .filter((el) => el.tagName !== 'path' && el.tagName !== 'rect' && el.tagName !== 'polyline' && el.tagName !== 'circle')
    .map((el) => {
      const attrs = keep.filter((a) => el.hasAttribute(a)).map((a) => `${a}=${el.getAttribute(a)}`)
      const own = Array.from(el.childNodes).filter((n) => n.nodeType === 3).map((n) => n.textContent?.trim()).filter(Boolean).join(' ')
      return [el.tagName.toLowerCase(), ...attrs, own ? `"${own}"` : ''].filter(Boolean).join(' ')
    })
}

afterEach(() => {
  cleanup()
  act(() => {
    usePageViewStore.getState().setPage('agents')
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
  })
  try {
    localStorage.clear()
  } catch {
    /* jsdom storage */
  }
})

describe('the top bar with the Home | Server switch off is today\'s bar', () => {
  for (const page of ['agents', 'home'] as const) {
    it(`TopBar on ${page}, two servers saved`, () => {
      act(() => {
        useConnectHostStore.setState({ activeHost: 'local', hosts: [studio] })
        usePageViewStore.getState().setPage(page)
      })
      const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
      expect(outline(container)).toMatchSnapshot()
      expect(container.innerHTML).toMatchSnapshot()
    })
  }

  it('the page bars (Projects, Tickets, Mail, Wiki, Org Chart, Settings): page tabs, then the server switcher', () => {
    act(() => {
      useConnectHostStore.setState({ activeHost: 'local', hosts: [studio] })
      usePageViewStore.getState().setPage('projects')
    })
    const { container } = render(
      <div>
        <PageTabs />
        <ServerSwitcher />
        <TopBarUtilities />
      </div>,
    )
    expect(outline(container)).toMatchSnapshot()
    expect(container.innerHTML).toMatchSnapshot()
  })

  it('the connecting screen\'s bar (GateChrome)', () => {
    act(() => {
      useConnectHostStore.setState({ activeHost: 'local', hosts: [studio] })
    })
    const { container } = render(<GateChrome />)
    expect(outline(container)).toMatchSnapshot()
    expect(container.innerHTML).toMatchSnapshot()
  })

  it('every page bar is still built from those parts, untouched by the new bar', () => {
    // Projects, Tickets, Mail, Wiki, Org Chart and Settings: page tabs, then
    // the server switcher, with nothing new between them. The new bar lives
    // inside PageTabs and ServerSwitcher, behind the switch.
    const root = join(__dirname, '..')
    for (const file of ['Projects/ProjectsPage.tsx', 'Feedback/FeedbackPage.tsx', 'Mail/MailPage.tsx', 'Wiki/WikiPage.tsx', 'OrgChart/OrgChartPage.tsx', 'Settings/Settings.tsx']) {
      const src = readFileSync(join(root, file), 'utf8')
      expect(src, file).toMatch(/<PageTabs \/>\s*(\{\/\*[^]*?\*\/\}\s*)?<ServerSwitcher \/>/)
      expect(src, file).not.toMatch(/nav-mode|NavLeft|homeServer/i)
    }
  })

  it('the switch is on unless this computer stored "0" (on by default since 0.47.0)', async () => {
    const { homeServerNavOn, NAV_HOME_SERVER_KEY } = await import('@/stores/nav-mode')
    localStorage.removeItem(NAV_HOME_SERVER_KEY)
    expect(homeServerNavOn()).toBe(true)
    localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
    expect(homeServerNavOn()).toBe(false)
    localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
    expect(homeServerNavOn()).toBe(true)
  })
})

// The earlier top bar: these tests are about it. The Home | Server bar is on
// by default; '0' on this computer turns it off (stores/nav-mode.ts).
beforeEach(() => {
  localStorage.setItem('k2.nav.homeServer', '0')
})

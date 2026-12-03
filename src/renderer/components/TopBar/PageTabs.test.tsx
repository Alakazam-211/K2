// @vitest-environment jsdom
//
// Home P1 (H1/H12) — the top switcher order is Home, Agents, Projects,
// Tickets, Wiki, gear (0.46.3: cog last, right of the
// Wiki/library tab; it was first through 0.46.2). Selecting Home sets the page and does not open
// Settings; from Settings it closes Settings first (same as every tab).

import { afterEach, describe, expect, it, vi, beforeEach } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'

const h = vi.hoisted(() => {
  const settings = {
    settingsOpen: false,
    openSettings: vi.fn(() => {
      settings.settingsOpen = true
    }),
    closeSettings: vi.fn(() => {
      settings.settingsOpen = false
    }),
    keybindings: {} as Record<string, string> | undefined,
    // prd-org-chart-v1: the server's Org Chart switch (off by default).
    orgChart: false,
  }
  const feedback = {
    waitingCount: 0,
    waitingStale: false,
    waitingUnsupported: false,
    refreshWaitingCount: async () => undefined,
  }
  // thread-read-v1: the daemon's unread entries (`stores/unread.ts` shape).
  const unread = { byKey: {} as Record<string, { kind: string; id: string; unread: number; waiting: number; muted: boolean }> }
  // Typed loose so a test can hand PageTabs a malformed value.
  const projects = { projects: [] as unknown }
  // OA5: whether this login may see the Mail tab (Owner, Admin, Member).
  const mail = { shown: false }
  return { settings, feedback, unread, projects, mail }
})

function hookOf<T extends object>(state: T): ((sel: (s: T) => unknown) => unknown) & { getState: () => T } {
  const hook = ((sel: (s: T) => unknown) => sel(state)) as ((sel: (s: T) => unknown) => unknown) & {
    getState: () => T
  }
  hook.getState = () => state
  return hook
}

vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main' }),
}))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: hookOf(h.settings),
}))
vi.mock('@/stores/feedback', () => ({
  useFeedbackStore: hookOf(h.feedback),
  initFeedbackEvents: vi.fn(),
}))
vi.mock('@/stores/project-groups', () => ({
  initProjectGroupEvents: vi.fn(),
}))
vi.mock('@/stores/unread', async () => {
  const actual = await vi.importActual<typeof import('@/stores/unread')>('@/stores/unread')
  return { selectProjectBadgeCount: actual.selectProjectBadgeCount, useUnreadStore: hookOf(h.unread) }
})
vi.mock('@/stores/projects', () => ({
  useProjectsStore: hookOf(h.projects),
}))
vi.mock('@/components/Mail/mail-tab', () => ({
  useMailTabShown: () => h.mail.shown,
}))

import PageTabs, { ORG_CHART_TAB, PAGE_TAB_ICON_PX, PAGE_TAB_ITEMS, PageTabsFootprint, pageTabsInOrder, settingsTabTitle } from './PageTabs'
import { DEFAULT_PAGE_TABS_SHAPE, lastPageTabsShape } from './page-tabs-shape'
import { useHoverTipsStore } from '@/stores/hover-tips'
import { currentShortcutOs } from '@/lib/shortcut-label'
import { usePageViewStore, isRoomPage, type AppPage } from '@/stores/page-view'
import { INITIAL_STATUS, useHomesSyncStatus } from '@/lib/homes-sync/runner'

afterEach(() => {
  cleanup()
  useHoverTipsStore.setState({ shown: true })
  h.settings.settingsOpen = false
  h.feedback.waitingCount = 0
  h.unread.byKey = {}
  h.projects.projects = []
  h.settings.keybindings = {}
  h.settings.orgChart = false
  h.mail.shown = false
  usePageViewStore.getState().setPage('agents')
})

function tabs(container: HTMLElement): HTMLButtonElement[] {
  return Array.from(container.querySelectorAll('button'))
}

describe('PageTabs: the hover text is a name, then a hint', () => {
  it('tips on: the longer tip, which starts with the name', () => {
    render(<PageTabs />)
    expect(screen.getByRole('button', { name: 'My Home' }).getAttribute('title')).toMatch(/^My Home — your own page on this computer/)
    expect(screen.getByRole('button', { name: 'Tickets' }).getAttribute('title')).toMatch(/^Tickets — agents waiting on a human/)
  })

  it('tips off: the bare name, the only way to read an icon-only tab', () => {
    useHoverTipsStore.setState({ shown: false })
    render(<PageTabs />)
    for (const name of ['My Home', 'Agents', 'Tickets', 'Settings']) {
      expect(screen.getByRole('button', { name }).getAttribute('title')).toBe(name)
    }
  })
})

describe('PageTabs — Home tab', () => {
  it('order is My Home, Agents, Projects, Tickets, Wiki, gear (0.46.3: cog last, right of the library)', () => {
    const { container } = render(<PageTabs />)
    const list = tabs(container)
    expect(list.map((b) => b.getAttribute('title')?.split(/ [—(]/)[0])).toEqual([
      'My Home',
      'Agents',
      'Projects',
      'Tickets',
      'Wiki',
      'Settings',
    ])
    expect(list.map((b) => b.getAttribute('aria-label'))).toEqual([
      'My Home',
      'Agents',
      'Projects',
      'Tickets',
      'Wiki',
      'Settings',
    ])
  })

  it('the cog is the rightmost tab, immediately after the Wiki (library) tab, in DOM and focus order', () => {
    const { container } = render(<PageTabs />)
    const list = tabs(container)
    const wiki = screen.getByRole('button', { name: 'Wiki' })
    const cog = screen.getByRole('button', { name: 'Settings' })
    expect(list).toHaveLength(6)
    expect(list.at(-1)).toBe(cog)
    expect(list.at(-2)).toBe(wiki)
    expect(cog.previousElementSibling).toBe(wiki)
    expect(cog.nextElementSibling).toBeNull()
    expect(wiki.querySelector('svg')?.getAttribute('data-k2-icon')).toBe('wiki')
    expect(cog.querySelector('svg')?.getAttribute('data-k2-icon')).toBe('settings')
    // Focus order follows the DOM: no tab reorders itself with tabindex.
    for (const b of list) expect(b.hasAttribute('tabindex')).toBe(false)
    // Tooltip: ⌃⌘6 (0.46.4) and ⌘, as painted on this platform.
    expect(cog.getAttribute('title')).toBe(settingsTabTitle({}, currentShortcutOs()))
    expect(cog.getAttribute('title')).toMatch(/^Settings \((⌃⌘6, ⌘,|Ctrl\+Alt\+6, Super\+,|Ctrl\+Alt\+6)\)$/)
  })

  it('the page tabs are icons only: one 16px svg each, no words, word in title + aria-label', () => {
    const { container } = render(<PageTabs />)
    const pages = tabs(container).slice(0, -1)
    expect(pages).toHaveLength(5)
    for (const b of pages) {
      expect(b.textContent).toBe('')
      const svgs = b.querySelectorAll('svg')
      expect(svgs).toHaveLength(1)
      expect(svgs[0].getAttribute('width')).toBe(String(PAGE_TAB_ICON_PX))
      expect(svgs[0].getAttribute('aria-hidden')).toBe('true')
      const name = b.getAttribute('aria-label')
      expect(name).toBeTruthy()
      expect(b.getAttribute('title')?.startsWith(name as string)).toBe(true)
    }
    expect(PAGE_TAB_ICON_PX).toBe(16)
    expect(screen.getByRole('button', { name: 'Tickets' })).toBe(pages[3])
  })

  it('each page draws its A3 icon (home, agents, projects, tickets, wiki)', () => {
    const { container } = render(<PageTabs />)
    const pages = tabs(container).slice(0, -1)
    // Mail is hidden here (h.mail.shown false); its own test below.
    PAGE_TAB_ITEMS.filter((x) => x.page !== 'mail').forEach(({ Icon }, i) => {
      const { container: one } = render(<Icon size={PAGE_TAB_ICON_PX} />)
      expect(pages[i].innerHTML).toBe(one.innerHTML)
    })
    expect(PAGE_TAB_ITEMS.map((x) => x.page)).toEqual(['home', 'agents', 'projects', 'feedback', 'mail', 'wiki'])
    expect(pages.map((b) => b.querySelector('svg')?.getAttribute('data-k2-icon'))).toEqual([
      'home',
      'agents',
      'projects',
      'tickets',
      'wiki',
    ])
    // Squared Lucide: square caps, mitred joins, the one 1.75 stroke.
    for (const b of pages) {
      const svg = b.querySelector('svg')
      if (!svg) throw new Error('page tab has no svg')
      expect([
        svg.getAttribute('stroke-linecap'),
        svg.getAttribute('stroke-linejoin'),
        svg.getAttribute('stroke-width'),
      ]).toEqual(['square', 'miter', '1.75'])
    }
  })

  it('the Settings tab draws Lucide\'s settings gear at 16px, round caps, same stroke', () => {
    const { container } = render(<PageTabs />)
    const gear = tabs(container).at(-1)
    if (!gear) throw new Error('no tabs rendered')
    expect(gear.getAttribute('aria-label')).toBe('Settings')
    const svgs = gear.querySelectorAll('svg')
    expect(svgs).toHaveLength(1)
    const svg = svgs[0]
    expect([
      svg.getAttribute('data-k2-icon'),
      svg.getAttribute('width'),
      svg.getAttribute('stroke-linecap'),
      svg.getAttribute('stroke-linejoin'),
      svg.getAttribute('stroke-width'),
      svg.getAttribute('aria-hidden'),
    ]).toEqual(['settings', '16', 'round', 'round', '1.75', 'true'])
    expect(svg.querySelector('path')?.getAttribute('d')?.startsWith('M9.671 4.136a2.34 2.34 0 0 1 4.659 0')).toBe(true)
    expect(svg.querySelectorAll('circle')).toHaveLength(1)
  })

  it('the active tab is marked (aria-pressed + accent underline) and only that one', () => {
    usePageViewStore.getState().setPage('projects')
    const { container } = render(<PageTabs />)
    const list = tabs(container)
    expect(list.map((b) => b.getAttribute('aria-pressed'))).toEqual(['false', 'false', 'true', 'false', 'false', 'false'])
    expect(list[2].className).toContain('shadow-[inset_0_-2px_0_var(--color-accent)]')
    expect(list[1].className).not.toContain('shadow-[inset_0_-2px_0_var(--color-accent)]')
  })

  it('badges stay on the icon tabs: Projects unread, Tickets waiting on you (needs-you colour)', () => {
    h.feedback.waitingCount = 3
    // One project chat unread, one waiting on you, one muted (grey, out
    // of the badge) and a Thread (not a project): badge 2.
    h.unread.byKey = {
      'project:g1': { kind: 'project', id: 'g1', unread: 4, waiting: 0, muted: false },
      'project:g2': { kind: 'project', id: 'g2', unread: 0, waiting: 1, muted: false },
      'project:g3': { kind: 'project', id: 'g3', unread: 9, waiting: 0, muted: true },
      'thread:c1': { kind: 'thread', id: 'c1', unread: 3, waiting: 0, muted: false },
    }
    const { container } = render(<PageTabs />)
    const list = tabs(container)
    const projectsBadge = list[2].querySelector('[data-testid="page-tab-badge"]')
    const ticketsBadge = list[3].querySelector('[data-testid="page-tab-badge"]')
    expect(projectsBadge?.textContent).toBe('2')
    expect(ticketsBadge?.textContent).toBe('3')
    expect(ticketsBadge?.className).toContain('bg-[var(--color-status-needs-you)]')
    expect(ticketsBadge?.className).not.toContain('status-working')
    expect(list[0].querySelector('[data-testid="page-tab-badge"]')).toBeNull()
    expect(list[1].querySelector('[data-testid="page-tab-badge"]')).toBeNull()
    expect(list[5].querySelector('[data-testid="page-tab-badge"]')).toBeNull()
  })

  it('with Settings open only the cog is active', () => {
    h.settings.settingsOpen = true
    const { container } = render(<PageTabs />)
    expect(tabs(container).map((b) => b.getAttribute('aria-pressed'))).toEqual(['false', 'false', 'false', 'false', 'false', 'true'])
  })

  it('selecting Home sets the page and does not open Settings', () => {
    const { container } = render(<PageTabs />)
    fireEvent.click(tabs(container)[0])
    expect(usePageViewStore.getState().page).toBe('home')
    expect(h.settings.openSettings).not.toHaveBeenCalled()
  })

  it('from Settings, Home closes Settings and lands on Home', () => {
    h.settings.settingsOpen = true
    const { container } = render(<PageTabs />)
    fireEvent.click(tabs(container)[0])
    expect(h.settings.closeSettings).toHaveBeenCalledTimes(1)
    expect(usePageViewStore.getState().page).toBe('home')
  })

  it('Home and Agents are the two room pages (one shell); the overlays are not', () => {
    const all: AppPage[] = ['home', 'agents', 'projects', 'feedback', 'wiki']
    expect(all.filter(isRoomPage)).toEqual(['home', 'agents'])
  })

  it('Agents → Home → Agents keeps the room shell on screen the whole way', () => {
    const { container } = render(<PageTabs />)
    const seen: boolean[] = []
    fireEvent.click(tabs(container)[1])
    seen.push(isRoomPage(usePageViewStore.getState().page))
    fireEvent.click(tabs(container)[0])
    expect(usePageViewStore.getState().page).toBe('home')
    seen.push(isRoomPage(usePageViewStore.getState().page))
    fireEvent.click(tabs(container)[1])
    expect(usePageViewStore.getState().page).toBe('agents')
    seen.push(isRoomPage(usePageViewStore.getState().page))
    fireEvent.click(tabs(container)[2])
    expect(usePageViewStore.getState().page).toBe('projects')
    seen.push(isRoomPage(usePageViewStore.getState().page))
    expect(seen).toEqual([true, true, true, false])
  })
})

describe('PageTabs — Wiki tab (0.46.0)', () => {
  it('the Wiki tab: library icon, tooltip and name "Wiki", last page tab (only the cog after it)', () => {
    const { container } = render(<PageTabs />)
    const wiki = screen.getByRole('button', { name: 'Wiki' })
    expect(tabs(container).at(-2)).toBe(wiki)
    // 0.46.4: the tooltip carries ⌃⌘5 (Ctrl+Alt+5 off macOS).
    expect(wiki.getAttribute('title')).toMatch(/^Wiki \((⌃⌘5|Ctrl\+Alt\+5)\)$/)
    expect(wiki.querySelector('svg')?.getAttribute('data-k2-icon')).toBe('wiki')
    expect(wiki.getAttribute('aria-pressed')).toBe('false')
  })

  it('is active (pressed + accent underline) while the wiki is open, and only it', () => {
    usePageViewStore.getState().openWiki('/w/corvina')
    const { container } = render(<PageTabs />)
    const list = tabs(container)
    expect(list.map((b) => b.getAttribute('aria-pressed'))).toEqual(['false', 'false', 'false', 'false', 'true', 'false'])
    expect(list[4].className).toContain('shadow-[inset_0_-2px_0_var(--color-accent)]')
  })

  it('clicking it opens the wiki and remembers the page to return to; close goes back', () => {
    usePageViewStore.getState().setPage('projects')
    render(<PageTabs />)
    fireEvent.click(screen.getByRole('button', { name: 'Wiki' }))
    expect([usePageViewStore.getState().page, usePageViewStore.getState().wikiReturnPage]).toEqual(['wiki', 'projects'])
    usePageViewStore.getState().closeWiki()
    expect(usePageViewStore.getState().page).toBe('projects')
  })

  it('clicking it again while the wiki is open keeps the wiki shown', () => {
    usePageViewStore.getState().setPage('home')
    usePageViewStore.getState().openWiki('/w/corvina')
    render(<PageTabs />)
    fireEvent.click(screen.getByRole('button', { name: 'Wiki' }))
    const s = usePageViewStore.getState()
    expect([s.page, s.wikiProjectPath, s.wikiReturnPage]).toEqual(['wiki', '/w/corvina', 'home'])
  })

  it('from Settings it closes Settings and opens the wiki', () => {
    h.settings.settingsOpen = true
    render(<PageTabs />)
    fireEvent.click(screen.getByRole('button', { name: 'Wiki' }))
    expect(h.settings.closeSettings).toHaveBeenCalled()
    expect(usePageViewStore.getState().page).toBe('wiki')
  })
})

describe('PageTabs — Mail tab (OA5, prd-ocmail-admin-in-k2-v1)', () => {
  it('is hidden unless the login may see it (Owner, Admin, Member)', () => {
    render(<PageTabs />)
    expect(screen.queryByRole('button', { name: 'Mail' })).toBeNull()
  })

  it('when shown: right after Tickets and right before the Wiki, envelope icon; clicking it opens the Mail page', () => {
    h.mail.shown = true
    const { container } = render(<PageTabs />)
    const mail = screen.getByRole('button', { name: 'Mail' })
    const all = tabs(container)
    const at = all.indexOf(mail as HTMLButtonElement)
    expect(all[at - 1]).toBe(screen.getByRole('button', { name: /^Tickets/ }))
    expect(all[at + 1]).toBe(screen.getByRole('button', { name: 'Wiki' }))
    expect(mail.querySelector('svg')?.getAttribute('data-k2-icon')).toBe('mail')
    expect(mail.getAttribute('title')).toBe('Mail — read the inboxes on this server (hosted and linked)')
    fireEvent.click(mail)
    expect(usePageViewStore.getState().page).toBe('mail')
    expect(isRoomPage('mail' as AppPage)).toBe(false)
  })

  it('from Settings it closes Settings and opens Mail', () => {
    h.mail.shown = true
    h.settings.settingsOpen = true
    render(<PageTabs />)
    fireEvent.click(screen.getByRole('button', { name: 'Mail' }))
    expect(h.settings.closeSettings).toHaveBeenCalled()
    expect(usePageViewStore.getState().page).toBe('mail')
  })
})

describe('PageTabs — malformed store values never crash the top bar', () => {
  it('a non-array projects value renders the tabs', () => {
    for (const bad of [undefined, null, {}, 'x', [null, { id: 'p1' }]]) {
      h.projects.projects = bad
      const { container } = render(<PageTabs />)
      expect(tabs(container)).toHaveLength(6)
      cleanup()
    }
  })

  it('settings with no keybindings map fall back to the default chords', () => {
    h.settings.keybindings = undefined
    const { container } = render(<PageTabs />)
    expect(tabs(container)).toHaveLength(6)
    expect(screen.getByRole('button', { name: 'Settings' }).getAttribute('title')).toBe(
      settingsTabTitle({}, currentShortcutOs()),
    )
  })

  it('a malformed unread entry is not counted on the Projects badge', () => {
    h.unread.byKey = { bad: null as unknown as (typeof h.unread.byKey)[string] }
    const { container } = render(<PageTabs />)
    expect(tabs(container)).toHaveLength(6)
  })
})

// prd-org-chart-v1 §6.5: off by default, turned on in
// Settings; when on, a tab just left of the cog. No default chord.
describe('PageTabs — Org Chart tab', () => {
  it('is not there while the Org Chart is off (the default)', () => {
    const { container } = render(<PageTabs />)
    expect(screen.queryByRole('button', { name: 'Org Chart' })).toBeNull()
    expect(tabs(container)).toHaveLength(6)
  })

  it('with the switch on: one tab between Wiki and the cog, org-tree icon, no chord in its tooltip', () => {
    h.settings.orgChart = true
    const { container } = render(<PageTabs />)
    const list = tabs(container)
    const org = screen.getByRole('button', { name: 'Org Chart' })
    expect(list).toHaveLength(7)
    expect(list.at(-2)).toBe(org)
    expect(list.at(-3)).toBe(screen.getByRole('button', { name: 'Wiki' }))
    expect(org.querySelector('svg')?.getAttribute('data-k2-icon')).toBe('org-chart')
    expect(org.querySelector('svg')?.getAttribute('width')).toBe(String(PAGE_TAB_ICON_PX))
    expect(org.getAttribute('title')).toBe(ORG_CHART_TAB.title)
  })

  it('a bound goToOrgChart chord shows in its tooltip', () => {
    h.settings.orgChart = true
    h.settings.keybindings = { goToOrgChart: 'Ctrl+Meta+7' }
    render(<PageTabs />)
    expect(screen.getByRole('button', { name: 'Org Chart' }).getAttribute('title')).toMatch(/^Org Chart — .* \((⌃⌘7|Ctrl\+Meta\+7|Ctrl\+Super\+7)\)$/)
  })

  it('a click opens the Org Chart page (closing Settings first) and marks the tab', () => {
    h.settings.orgChart = true
    h.settings.settingsOpen = true
    const { rerender } = render(<PageTabs />)
    fireEvent.click(screen.getByRole('button', { name: 'Org Chart' }))
    expect(h.settings.closeSettings).toHaveBeenCalled()
    expect(usePageViewStore.getState().page).toBe('orgChart')
    rerender(<PageTabs />)
    expect(screen.getByRole('button', { name: 'Org Chart' }).getAttribute('aria-pressed')).toBe('true')
  })
})

// The connecting screen (GateChrome) holds the page tabs' room with a hidden
// footprint, so the server switcher does not move when the app arrives.
describe('PageTabsFootprint — the page tabs\' room on the connecting screen', () => {
  const SHAPES = [
    { mail: false, orgChart: false },
    { mail: true, orgChart: false },
    { mail: false, orgChart: true },
    { mail: true, orgChart: true },
  ]

  it.each(SHAPES)('has the same capsule and tabs, in order, as the bar (shape %o)', (shape) => {
    h.mail.shown = shape.mail
    h.settings.orgChart = shape.orgChart
    const bar = render(<PageTabs />).container.querySelector('[data-page-tabs]') as HTMLElement
    const foot = render(<PageTabsFootprint shape={shape} />).container.querySelector('[data-page-tabs-footprint]') as HTMLElement
    const labels = (el: HTMLElement): (string | null)[] => tabs(el).map((b) => b.getAttribute('aria-label'))
    expect(labels(foot)).toEqual(labels(bar))
    expect(labels(foot)).toEqual(pageTabsInOrder(shape))
    expect(foot.className).toBe(bar.className)
    for (const a of ['data-material', 'data-frost-shape', 'data-page-tabs']) {
      expect(foot.getAttribute(a)).toBe(bar.getAttribute(a))
    }
    tabs(foot).forEach((b, i) => {
      const twin = tabs(bar)[i]
      // Same box: only the colour classes (selected / hover) may differ.
      const box = (el: HTMLElement): string[] => el.className.split(/\s+/).filter((c) => !/^(enabled:hover:)?(text|bg|shadow)-/.test(c))
      expect(box(b)).toEqual(box(twin))
      expect(b.querySelectorAll('svg')).toHaveLength(1)
      expect(b.querySelector('svg')?.getAttribute('width')).toBe(String(PAGE_TAB_ICON_PX))
    })
  })

  it('is hidden, inert and out of the tab order', () => {
    const foot = render(<PageTabsFootprint shape={DEFAULT_PAGE_TABS_SHAPE} />).container.querySelector(
      '[data-page-tabs-footprint]',
    ) as HTMLElement
    expect(foot.style.visibility).toBe('hidden')
    expect(foot.getAttribute('aria-hidden')).toBe('true')
    expect(foot.hasAttribute('inert')).toBe(true)
    for (const b of tabs(foot)) expect(b.tabIndex).toBe(-1)
  })

  it('the bar remembers its shape for the next connecting screen', () => {
    localStorage.removeItem('k2.pageTabs.shape')
    expect(lastPageTabsShape()).toEqual(DEFAULT_PAGE_TABS_SHAPE)
    h.mail.shown = false
    h.settings.orgChart = true
    render(<PageTabs />)
    expect(lastPageTabsShape()).toEqual({ mail: false, orgChart: true })
    localStorage.setItem('k2.pageTabs.shape', '{"mail":"yes"}')
    expect(lastPageTabsShape()).toEqual(DEFAULT_PAGE_TABS_SHAPE)
    localStorage.removeItem('k2.pageTabs.shape')
  })
})

describe('PageTabs — no sync badge on the Home tab', () => {
  afterEach(() => useHomesSyncStatus.setState({ ...INITIAL_STATUS }))

  it('shows only the icon on the Home tab, even while Home is syncing or stuck', () => {
    for (const phase of ['synced', 'offline', 'error'] as const) {
      useHomesSyncStatus.setState({ ...INITIAL_STATUS, phase, pending: 2 })
      const { container } = render(<PageTabs />)
      expect(container.querySelector('[data-testid="homes-sync-badge"]')).toBeNull()
      const home = screen.getByRole('button', { name: 'My Home' })
      expect(Array.from(home.children).map((c) => c.tagName.toLowerCase())).toEqual(['svg'])
      cleanup()
    }
  })
})

// The earlier top bar: these tests are about it. The Home | Server bar is on
// by default; '0' on this computer turns it off (stores/nav-mode.ts).
beforeEach(() => {
  localStorage.setItem('k2.nav.homeServer', '0')
})

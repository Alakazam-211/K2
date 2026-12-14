// @vitest-environment jsdom
//
// The Home | Server swap's motion with its switch on. jsdom has no Web
// Animations, so `animate` and `getAnimations` are fakes that record each
// call, with a `ready` the test opens; frames are a queue the test flushes,
// and timers are fake. What must hold:
// - every keyframe is transform and opacity only (WebKit's compositor);
// - the bar moves first; the page opens only after the motion is running
//   and a frame has drawn, inside startTransition;
// - two swaps end on the last one's page and never leave the bar hidden;
// - reduced motion and ⌘L swap at once, as before.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'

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
  // startTransition, watched: is a page change made inside one?
  const transition = { inside: false, calls: 0 }
  return { settings, feedback, unread: { byKey: {} }, projects: { projects: [] as unknown[] }, transition }
})

function hookOf<T extends object>(state: T): ((sel: (s: T) => unknown) => unknown) & { getState: () => T } {
  const hook = ((sel: (s: T) => unknown) => sel(state)) as ((sel: (s: T) => unknown) => unknown) & { getState: () => T }
  hook.getState = () => state
  return hook
}

vi.mock('react', async (importOriginal) => {
  const actual = await importOriginal<typeof import('react')>()
  return {
    ...actual,
    startTransition: (fn: () => void) => {
      h.transition.calls += 1
      h.transition.inside = true
      try {
        actual.startTransition(fn)
      } finally {
        h.transition.inside = false
      }
    },
  }
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(async () => ({ hasRunCommand: false })) }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: hookOf(h.settings) }))
vi.mock('@/stores/feedback', () => ({ useFeedbackStore: hookOf(h.feedback), initFeedbackEvents: vi.fn() }))
vi.mock('@/stores/project-groups', () => ({ initProjectGroupEvents: vi.fn() }))
vi.mock('@/stores/unread', () => ({ selectProjectBadgeCount: () => 0, useUnreadStore: hookOf(h.unread) }))
vi.mock('@/stores/projects', () => ({ useProjectsStore: hookOf(h.projects) }))
vi.mock('@/components/Mail/mail-tab', () => ({ useMailTabShown: () => true }))
vi.mock('@/components/Home/HomesSyncBadge', () => ({ HomesSyncBadge: () => null }))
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
vi.mock('@/components/Voice/VoiceButton', () => ({ default: () => <span data-stub="voice" /> }))
vi.mock('@/components/Presence/PresenceRoster', () => ({ default: () => <span data-stub="presence" /> }))
vi.mock('./AdminProfileButton', () => ({ default: () => <span data-stub="profile" /> }))
vi.mock('./DesktopChromeLeft', () => ({ default: () => <span data-stub="chrome-left" /> }))
vi.mock('./K2MarkButton', () => ({ default: () => <span data-stub="mark" /> }))
vi.mock('./DesktopChromeRight', () => ({
  default: ({ children }: { children?: React.ReactNode }) => <div data-stub="chrome-right">{children}</div>,
}))

import TopBar from './TopBar'
import PageTabs from './PageTabs'
import { __resetNavSwapForTests } from './nav-swap'
import { SWAP_ANIMATION_ID } from './nav-swap-motion'
import { usePageViewStore } from '@/stores/page-view'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useServerSwitcherStore } from '@/stores/server-switcher'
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

// ── The fakes ──────────────────────────────────────────────────────────────

interface FakeAnimation {
  el: Element
  keyframes: Keyframe[]
  options: KeyframeAnimationOptions
  id: string
  playState: 'running' | 'idle' | 'finished'
  currentTime: number | null
  ready: Promise<FakeAnimation>
  finished: Promise<FakeAnimation>
  cancel: () => void
}

let anims: FakeAnimation[] = []
let log: string[] = []
let openReady: () => void = () => {}
let readyGate: Promise<void> = Promise.resolve()
let frames: (() => void)[] = []
let reduce = false

function newReadyGate(): void {
  readyGate = new Promise<void>((resolve) => {
    openReady = resolve
  })
}

function installFakes(): void {
  Element.prototype.animate = function (this: Element, keyframes: Keyframe[] | PropertyIndexedKeyframes | null, options?: number | KeyframeAnimationOptions) {
    const a: FakeAnimation = {
      el: this,
      keyframes: keyframes as Keyframe[],
      options: options as KeyframeAnimationOptions,
      id: (options as KeyframeAnimationOptions).id ?? '',
      playState: 'running',
      currentTime: null,
      ready: null as unknown as Promise<FakeAnimation>,
      finished: new Promise<FakeAnimation>(() => {}),
      cancel() {
        a.playState = 'idle'
      },
    }
    a.ready = readyGate.then(() => a)
    anims.push(a)
    log.push('animate')
    return a as unknown as Animation
  } as Element['animate']
  Element.prototype.getAnimations = function (this: Element) {
    return anims.filter((a) => a.el === this && a.playState === 'running') as unknown as Animation[]
  }
  // jsdom lays nothing out: everything counts as on screen.
  Element.prototype.getClientRects = function () {
    return { length: 1, item: () => null, [Symbol.iterator]: function* () {} } as unknown as DOMRectList
  }
  window.matchMedia = ((q: string) => ({ matches: reduce && q.includes('reduce'), media: q, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
    frames.push(() => cb(0))
    return frames.length
  })
}

/** One frame: run what waited for it. */
async function frame(): Promise<void> {
  await act(async () => {
    const run = frames
    frames = []
    for (const f of run) f()
    await Promise.resolve()
  })
}

async function tick(ms: number): Promise<void> {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms)
  })
}

async function letReady(): Promise<void> {
  await act(async () => {
    openReady()
    await Promise.resolve()
    await Promise.resolve()
  })
}

/** Run the whole swap out: frames, timers, ready. */
async function settle(): Promise<void> {
  await letReady()
  for (let i = 0; i < 12; i += 1) {
    await frame()
    await tick(50)
  }
}

const page = (): string => usePageViewStore.getState().page
const tabNames = (root: ParentNode): string[] =>
  Array.from(root.querySelectorAll('[data-nav-group] [data-nav-tab]')).map((b) => b.getAttribute('aria-label') ?? '')
const ALLOWED = new Set(['transform', 'opacity', 'offset', 'easing'])

function swapBar(start: 'home' | 'agents' | 'wiki'): HTMLElement {
  act(() => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [studio] })
    usePageViewStore.getState().setPage(start)
  })
  const { container } = render(<TopBar projectName="atlas" workspaceName="living-room" />)
  return container
}

const toggleOf = (root: ParentNode): HTMLElement => root.querySelector('[data-nav-toggle]') as HTMLElement

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
  Element.prototype.scrollIntoView = () => {}
  anims = []
  log = []
  frames = []
  reduce = false
  h.transition.calls = 0
  newReadyGate()
  installFakes()
  document.documentElement.dataset.style = 'glass'
  __resetNavSwapForTests()
  useNavModeStore.setState({ mode: 'server', last: { home: null, server: null }, pending: null })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
  delete (Element.prototype as Partial<Element>).animate
  delete (Element.prototype as Partial<Element>).getAnimations
  act(() => {
    usePageViewStore.getState().setPage('agents')
    useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
    useServerSwitcherStore.setState({ open: false })
  })
  h.settings.settingsOpen = false
  document.documentElement.removeAttribute('data-style')
  document.documentElement.removeAttribute('style')
  localStorage.clear()
})

describe('the swap moves on the compositor only', () => {
  it('every keyframe, both ways, is transform and opacity (plus offset and easing)', async () => {
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    await settle()
    act(() => fireEvent.click(toggleOf(root)))
    await settle()
    expect(page()).toBe('home')
    // Cards, groups, the picker and the copies all moved.
    expect(anims.some((a) => a.el.hasAttribute('data-nav-card'))).toBe(true)
    expect(anims.some((a) => a.el.hasAttribute('data-nav-group'))).toBe(true)
    expect(anims.some((a) => a.el.hasAttribute('data-nav-ghost'))).toBe(true)
    const keys = new Set(anims.flatMap((a) => a.keyframes.flatMap((k) => Object.keys(k))))
    for (const k of keys) expect(ALLOWED.has(k), `keyframe key ${k}`).toBe(true)
    expect(anims.every((a) => a.id === SWAP_ANIMATION_ID)).toBe(true)
  })

  it('the groups fade in place, as the page does: the new one in, the old one\'s copy out, opacity only', async () => {
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    const arriving = anims.filter((a) => a.el.hasAttribute('data-nav-group') || a.el.hasAttribute('data-server-switcher'))
    const leaving = anims.filter((a) => a.el.hasAttribute('data-nav-ghost'))
    expect(arriving.length).toBeGreaterThan(0)
    expect(leaving.length).toBeGreaterThan(0)
    for (const a of [...arriving, ...leaving]) {
      expect(a.keyframes.every((k) => k.transform === undefined)).toBe(true)
    }
    for (const a of arriving) expect(a.keyframes.map((k) => k.opacity)).toEqual([0, 1])
    for (const a of leaving) expect(a.keyframes.map((k) => k.opacity)).toEqual([1, 0])
    // The same timing as before: Glass's 320 ms, the new group after the
    // old one has begun to go.
    expect(Number(arriving[0].options.duration)).toBeCloseTo(320 * 0.7)
    expect(Number(arriving[0].options.delay)).toBeCloseTo(320 * 0.3)
    expect(Number(leaving[0].options.duration)).toBeCloseTo(320 * 0.45)
    await settle()
  })

  it('the top card changes by an attribute where the cards cross, and is the mode\'s again after', async () => {
    const root = swapBar('home')
    const toggle = toggleOf(root)
    act(() => fireEvent.click(toggle))
    expect(toggle.getAttribute('data-nav-swap-front')).toBe('home')
    await frame()
    await letReady()
    await frame()
    await tick(40) // Glass: a tenth of 320 ms
    expect(toggle.getAttribute('data-nav-swap-front')).toBe('server')
    await settle()
    expect(toggle.hasAttribute('data-nav-swap-front')).toBe(false)
    expect(root.querySelector('[data-nav-card="server"][data-front]')).not.toBeNull()
  })

  it('Terminal: the theme\'s 300 ms, linear', async () => {
    document.documentElement.dataset.style = 'terminal'
    document.documentElement.style.setProperty('--motion-duration-slow', '300ms')
    document.documentElement.style.setProperty('--motion-ease-standard', 'linear')
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    const card = anims.find((a) => a.el.hasAttribute('data-nav-card'))
    expect(card?.options.duration).toBe(300)
    expect(card?.options.easing).toBe('linear')
    expect(card?.keyframes[0].transform).toMatch(/translate\(\d+px, \d+px\)/)
  })
})

// The packed app's build shortens the theme's times (320ms is .32s there). Read as a bare
// number the swing lasted a third of a millisecond: no swap to see, and only in the packed app.
describe('the theme’s time as the packed app writes it', () => {
  it.each([
    ['.32s', 320],
    ['0.3s', 300],
    ['320ms', 320],
  ])('guard: %s is a swing of %i ms', async (written, ms) => {
    document.documentElement.style.setProperty('--motion-duration-slow', written)
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    const cards = anims.filter((a) => a.el.hasAttribute('data-nav-card'))
    expect(cards.map((a) => a.options.duration)).toEqual([ms, ms])
    // The old tabs' copy and the new tabs fade over their share of it.
    expect(anims.filter((a) => a.id === SWAP_ANIMATION_ID).every((a) => Number(a.options.duration) >= ms * 0.4)).toBe(true)
  })
})

describe('the bar first, the page after', () => {
  it('the bar shows Server at once; the page opens after ready and a frame, in a transition', async () => {
    const root = swapBar('home')
    const unsub = usePageViewStore.subscribe((s) => log.push(`page:${s.page}${h.transition.inside ? ':transition' : ''}`))
    act(() => fireEvent.click(toggleOf(root)))
    // The bar has changed and is moving; the page hasn't.
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(tabNames(root)).toEqual(['Agents', 'Projects', 'Tickets', 'Library', 'Org', 'Settings'])
    expect(root.querySelector('[data-nav-tab="agents"][data-selected]')).not.toBeNull()
    expect(page()).toBe('home')
    // Not before the motion is running, however many frames that takes
    // (short of the never-stuck fallback).
    for (let i = 0; i < 3; i += 1) {
      await frame()
      await tick(100)
    }
    expect(page()).toBe('home')
    // Running, but no frame drawn since: still not.
    await letReady()
    await tick(40)
    expect(page()).toBe('home')
    // The frame after ready; then the cards cross (Glass: a tenth of 320 ms).
    await frame()
    await tick(40)
    const toggle = toggleOf(root)
    expect(toggle.getAttribute('data-nav-swap-front')).toBe('server')
    // That crossing isn't on screen until the next frame: still not.
    expect(page()).toBe('home')
    await frame()
    await tick(1)
    expect(page()).toBe('agents')
    unsub()
    expect(log.indexOf('animate')).toBeGreaterThanOrEqual(0)
    expect(log.indexOf('animate')).toBeLessThan(log.findIndex((l) => l.startsWith('page:')))
    expect(log).toContain('page:agents:transition')
    expect(h.transition.calls).toBe(1)
    expect(useNavModeStore.getState().pending).toBeNull()
  })

  it('a bar that appears mid-swap (the page\'s own) joins the motion where it is', async () => {
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    const before = anims.length
    const { container } = render(<div data-stub="page-bar"><PageTabs /></div>)
    const group = container.querySelector('[data-nav-group]')
    const joined = anims.slice(before).filter((a) => a.el === group)
    expect(joined).toHaveLength(1)
    expect(joined[0].currentTime).not.toBeNull()
  })

  it('never stuck: a window that draws no frames still lands on the page', async () => {
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    await tick(500)
    expect(page()).toBe('agents')
  })
})

describe('two swaps', () => {
  it('a second swap while the first page waits lands on the second\'s page, and the bar shows', async () => {
    const root = swapBar('wiki')
    act(() => fireEvent.click(toggleOf(root))) // Server (Library) → Home: Chats
    expect(useNavModeStore.getState().pending).toBe('home')
    await frame()
    await letReady()
    // The motion ends while no frame has drawn yet: the first page still waits.
    await tick(330)
    expect(page()).toBe('wiki')
    act(() => fireEvent.click(toggleOf(root))) // back to Server: Library
    await settle()
    expect(page()).toBe('wiki')
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(useNavModeStore.getState().pending).toBeNull()
    expect(tabNames(root)).toEqual(['Agents', 'Projects', 'Tickets', 'Library', 'Org', 'Settings'])
    // Nothing left hiding the bar.
    const group = root.querySelector('[data-nav-group]') as Element
    const picker = root.querySelector('[data-server-switcher]') as Element
    for (const el of [group, picker]) {
      const holding = anims.filter((a) => a.el === el && a.playState === 'running' && (a.options.fill === 'forwards' || a.options.fill === 'both'))
      expect(holding).toEqual([])
    }
    expect(root.querySelectorAll('[data-nav-ghost]').length).toBe(0)
    expect(toggleOf(root).hasAttribute('data-nav-swap-front')).toBe(false)
  })

  it('a swap during the motion is ignored, as before', async () => {
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    const n = anims.length
    act(() => fireEvent.click(toggleOf(root)))
    expect(anims.length).toBe(n)
    await settle()
    expect(page()).toBe('agents')
    expect(useNavModeStore.getState().mode).toBe('server')
  })
})

describe('at once, as before', () => {
  it('reduced motion: no animation; mode and page change together', () => {
    reduce = true
    const root = swapBar('home')
    act(() => fireEvent.click(toggleOf(root)))
    expect(anims).toHaveLength(0)
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(page()).toBe('agents')
    expect(root.querySelectorAll('[data-nav-ghost]').length).toBe(0)
  })

  it('⌘L from Home: no animation; Server and its page at once', () => {
    swapBar('home')
    act(() => useServerSwitcherStore.getState().setOpen(true))
    expect(anims).toHaveLength(0)
    expect(useNavModeStore.getState().mode).toBe('server')
    expect(page()).toBe('agents')
  })
})

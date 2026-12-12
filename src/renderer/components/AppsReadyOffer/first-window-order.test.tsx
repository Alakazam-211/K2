// @vitest-environment jsdom
// One at a time in the first window: the admin form, then What's new (and its
// card), then "Get this server ready for Apps". After the account was made
// the three were up together, the Apps card over What's new, and a press on
// one closed or marked the other.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

const d = vi.hoisted(() => ({
  prompt: {} as Record<string, unknown>,
  hasNew: true,
  /** ms the Apps answer takes. */
  appsDelay: 0,
  posted: [] as string[],
}))
const OFFER = { trigger: 'upgrade', title: 'Get this server ready for Apps', line: 'The line.' }
const READY = { owner: true, linux: true, apps: true, ready: false, offer: OFFER, run: null, restartNeeded: false, restart: null, blocking: [] }
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'owner/account-prompt') return d.prompt
    if (route === 'whats_new')
      return { current_version: '1.0.0', last_seen_version: null, has_new: d.hasNew, content: '## 1.0.0 — A first page\n\nHello.' }
    if (route === 'app/box/ready-offer') {
      if (d.appsDelay) await new Promise((r) => setTimeout(r, d.appsDelay))
      return d.posted.includes('app/box/ready-offer/dismiss') ? { ...READY, offer: null } : READY
    }
    return {}
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string) => {
    d.posted.push(route)
    return { ...READY, offer: null }
  }),
  daemonCliPostQuery: vi.fn(async (_scope: unknown, route: string) => {
    d.posted.push(route)
    return {}
  }),
}))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }))
vi.mock('@/lib/window-chrome', async (orig) => ({ ...(await orig<object>()), getWindowLabel: () => 'main' }))

import WhatsNewModal from '@/components/WhatsNewModal/WhatsNewModal'
import { AppsReadyOffer } from './AppsReadyOffer'

const news = (): boolean => (document.body.textContent ?? '').includes('A first page')
const apps = (): boolean => screen.queryByTestId('apps-ready-offer') !== null
const seen: Array<[boolean, boolean]> = []
/** Lets time pass in small steps, noting what is up at each. */
async function pass(ms: number): Promise<void> {
  for (let t = 0; t < ms; t += 100) {
    await act(async () => void (await vi.advanceTimersByTimeAsync(Math.min(100, ms - t))))
    seen.push([news(), apps()])
  }
}
const neverTogether = (): void => expect(seen.filter(([n, a]) => n && a)).toEqual([])
const firstWindow = (): void => {
  render(
    <>
      <WhatsNewModal />
      <AppsReadyOffer />
    </>,
  )
}

describe('the first window, one at a time', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    d.prompt = { show: true, mode: 'create', candidates: [] }
    d.hasNew = true
    d.appsDelay = 0
    d.posted = []
    seen.length = 0
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
  })

  const CLOSE: Array<[string, () => void]> = [
    ['Got it', () => fireEvent.click(screen.getByRole('button', { name: 'Got it' }))],
    ['the ×', () => fireEvent.click(screen.getAllByRole('button', { name: 'Close (Esc)' })[0])],
    ['Esc', () => fireEvent.keyDown(document.body, { key: 'Escape' })],
  ]
  for (const [how, close] of CLOSE) {
    it(`after the account: What's new first; the Apps offer once it is closed by ${how}`, async () => {
      firstWindow()
      await pass(6000)
      expect([news(), apps()]).toEqual([false, false])
      d.prompt = { show: false, reason: 'linked' }
      await pass(5000)
      expect([news(), apps()]).toEqual([true, false])
      close()
      await pass(1000)
      expect([news(), apps()]).toEqual([false, true])
      expect(d.posted).toEqual(['whats_new/mark_seen'])
      // Answering the offer touches nothing of What's new's.
      fireEvent.click(screen.getByRole('button', { name: 'Not now' }))
      await pass(1000)
      expect([news(), apps()]).toEqual([false, false])
      expect(d.posted).toEqual(['whats_new/mark_seen', 'app/box/ready-offer/dismiss'])
      neverTogether()
    })
  }

  it('the Apps answer comes late (after What’s new is up): it still waits', async () => {
    d.prompt = {}
    d.appsDelay = 4000
    firstWindow()
    await pass(8000)
    expect([news(), apps()]).toEqual([true, false])
    fireEvent.click(screen.getByRole('button', { name: 'Got it' }))
    await pass(1000)
    expect([news(), apps()]).toEqual([false, true])
    neverTogether()
  })

  it("the Apps answer comes first (while What's new is still checking): it never shows before it", async () => {
    d.prompt = {}
    firstWindow()
    await pass(100)
    expect(apps()).toBe(false)
    await pass(4000)
    expect([news(), apps()]).toEqual([true, false])
    neverTogether()
  })

  it("with nothing new, the Apps offer opens on its own, as before", async () => {
    d.prompt = {}
    d.hasNew = false
    firstWindow()
    await pass(3000)
    expect([news(), apps()]).toEqual([false, true])
    expect(d.posted).toEqual([])
  })

  it("What's new opened by hand puts the Apps offer away until it is closed", async () => {
    d.prompt = {}
    d.hasNew = false
    firstWindow()
    await pass(3000)
    expect(apps()).toBe(true)
    d.hasNew = true
    await act(async () => void window.dispatchEvent(new Event('k2:show-whats-new')))
    await pass(500)
    expect([news(), apps()]).toEqual([true, false])
    fireEvent.click(screen.getByRole('button', { name: 'Got it' }))
    await pass(1000)
    expect([news(), apps()]).toEqual([false, true])
    expect(d.posted).toEqual(['whats_new/mark_seen'])
    neverTogether()
  })

  it("a server that doesn't answer the account question: nothing waits for the account, only for What's new's check", async () => {
    d.prompt = {}
    d.hasNew = false
    firstWindow()
    await pass(200)
    expect(apps()).toBe(false)
    await pass(2500)
    expect(apps()).toBe(true)
  })
})

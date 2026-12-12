// @vitest-environment jsdom
// "You're in K5 now": one toast, once, after the switch from K2, and never
// over "What's new", "Create your admin user" or any dialog.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  status: {} as unknown,
  hasNew: false as unknown,
  adminNeeded: false,
  place: true,
}))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'k5_takeover_status') {
      if (h.status instanceof Error) throw h.status
      return h.status
    }
    throw new Error(`unexpected invoke ${cmd}`)
  }),
}))
vi.mock('@/lib/brand', async (orig) => ({ ...(await orig<typeof import('@/lib/brand')>()), BRAND_ID: 'k5' }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string) => {
    if (route !== 'whats_new') throw new Error(`unexpected route ${route}`)
    if (h.hasNew instanceof Error) throw h.hasNew
    return { has_new: h.hasNew }
  }),
}))
vi.mock('@/components/OwnerAccountPrompt/OwnerAccountPrompt', () => ({ adminUserNeeded: vi.fn(async () => h.adminNeeded) }))
vi.mock('@/components/Toast/Toast', () => ({ toastHasPlace: () => h.place }))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => ({ isRemote: false }) }))

import { GIVE_UP_MS, LOOK_EVERY_MS, SWITCHED_TEXT, watchForSwitchedNotice } from './k5-switched-notice'
import { PRODUCT_NAME } from '@/lib/brand'
import { useToastStore } from '@/stores/toast'

const WORDS = `You’re in ${PRODUCT_NAME} now. Your agents, chats and servers are here.`
const said = vi.fn()
let stop: () => void = () => {}

/** One start of the app: every toast it shows in `ms`. */
async function start(ms = LOOK_EVERY_MS * 4): Promise<void> {
  stop()
  stop = watchForSwitchedNotice()
  await vi.advanceTimersByTimeAsync(ms)
}

beforeEach(() => {
  vi.useFakeTimers()
  localStorage.clear()
  said.mockReset()
  useToastStore.setState({ toasts: [], addToast: said })
  Object.assign(h, { status: { finished: true, started: true, switchedAt: 1_800_000_000 }, hasNew: false, adminNeeded: false, place: true })
})
afterEach(() => {
  stop()
  document.body.innerHTML = ''
  vi.useRealTimers()
})

describe('the line after the switch', () => {
  it('says it once, and not at the next start', async () => {
    expect(SWITCHED_TEXT).toBe(WORDS)
    await start()
    expect(said).toHaveBeenCalledTimes(1)
    expect(said.mock.calls[0].slice(0, 2)).toEqual([WORDS, 'info'])
    await start()
    expect(said).toHaveBeenCalledTimes(1)
    // Another switch (moved back, switched again) says it again.
    h.status = { finished: true, started: true, switchedAt: 1_800_009_999 }
    await start()
    expect(said).toHaveBeenCalledTimes(2)
  })

  it('never without a switch this version finished: an update, a new install, Start fresh, an older app', async () => {
    for (const status of [
      { finished: true, started: true, switchedAt: null },
      { finished: false, started: false, switchedAt: null },
      { finished: true, started: true },
      new Error('not in this build'),
    ]) {
      h.status = status
      await start()
    }
    expect(said).not.toHaveBeenCalled()
  })
})

describe('it waits for its turn', () => {
  it("What's new first: until it is read, and while the server can't say", async () => {
    h.hasNew = new Error('starting')
    await start()
    h.hasNew = true
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS * 10)
    expect(said).not.toHaveBeenCalled()
    h.hasNew = false
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS * 3)
    expect(said).toHaveBeenCalledTimes(1)
  })

  it('the admin form, any dialog, and a window with no place for a toast', async () => {
    h.adminNeeded = true
    await start()
    h.adminNeeded = false
    const scrim = document.body.appendChild(document.createElement('div'))
    scrim.setAttribute('data-scrim', '')
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS * 4)
    scrim.remove()
    h.place = false
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS * 4)
    expect(said).not.toHaveBeenCalled()
    h.place = true
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS * 3)
    expect(said).toHaveBeenCalledTimes(1)
  })

  it('not between two dialogs: it looks twice in a row', async () => {
    await start(LOOK_EVERY_MS)
    const scrim = document.body.appendChild(document.createElement('div'))
    scrim.setAttribute('data-scrim', '')
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS)
    scrim.remove()
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS)
    expect(said).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS)
    expect(said).toHaveBeenCalledTimes(1)
  })

  it('too long in the way: not an hour later, but at the next start', async () => {
    h.hasNew = true
    await start(GIVE_UP_MS + LOOK_EVERY_MS * 2)
    h.hasNew = false
    await vi.advanceTimersByTimeAsync(GIVE_UP_MS)
    expect(said).not.toHaveBeenCalled()
    await start()
    expect(said).toHaveBeenCalledTimes(1)
  })

  it('the window closes: nothing more', async () => {
    h.hasNew = true
    await start()
    stop()
    h.hasNew = false
    await vi.advanceTimersByTimeAsync(LOOK_EVERY_MS * 5)
    expect(said).not.toHaveBeenCalled()
  })
})

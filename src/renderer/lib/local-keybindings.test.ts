// @vitest-environment jsdom
//
// Key bindings kept on this device (the Settings split's switch): through the
// real settings store, with the daemon faked at the edge. On, the first read
// seeds this device from the server once, edits never reach any server, and
// a server switch keeps the same shortcuts. Off, everything is the server's,
// as before. The server's own value is never changed, so off brings it back.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const io = vi.hoisted(() => {
  const state = { server: {} as Record<string, string>, hostChange: null as null | (() => void) }
  const body = (): Record<string, unknown> => ({ terminal: {}, keybindings: { ...state.server }, projectSettings: {}, editor: {} })
  return { state, body }
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(async () => io.body()),
  settingsUpdate: vi.fn(async (u: Record<string, unknown>) => {
    if (u.keybindings) io.state.server = { ...(u.keybindings as Record<string, string>) }
    return { ...io.body(), ...u, keybindings: { ...io.state.server } }
  }),
  settingsReset: vi.fn(async () => io.body()),
}))
vi.mock('@/stores/connect-host', async (orig) => ({
  ...(await orig<typeof import('@/stores/connect-host')>()),
  // Keep only the settings store's own hook (its refetch on a server switch);
  // other stores' hooks aren't this test's business.
  onActiveHostChange: vi.fn((cb: () => void) => {
    if (/stores\/settings\.ts/.test(new Error().stack ?? '')) io.state.hostChange = cb
    return () => undefined
  }),
}))

import { settingsGet, settingsUpdate } from '@/lib/daemon-settings'
import { useSettingsStore } from '@/stores/settings'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { PROFILE_PANEL_FLAG } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import {
  LS_KEYBINDINGS,
  __resetLocalKeybindingsForTests,
  effectiveKeybindings,
  readLocalKeybindings,
} from './local-keybindings'

const store = () => useSettingsStore.getState()
/** Every write to the daemon that carried `keybindings`. */
const keybindingPosts = () => vi.mocked(settingsUpdate).mock.calls.filter(([u]) => 'keybindings' in (u as object))
const switchOn = (on: boolean): void => setLocalFlag(PROFILE_PANEL_FLAG, on, true)
const flush = async (): Promise<void> => {
  for (let i = 0; i < 5; i++) await new Promise((r) => setTimeout(r, 0))
}

beforeEach(() => {
  window.localStorage.clear()
  __resetLocalKeybindingsForTests()
  vi.mocked(settingsUpdate).mockClear()
  vi.mocked(settingsGet).mockClear()
  io.state.server = {}
  useSettingsStore.setState({ keybindings: {} })
})
afterEach(() => {
  switchOn(false)
})

describe('switch on: kept on this device', () => {
  it('the first read seeds this device from the server; later server changes never reach it', async () => {
    switchOn(true)
    io.state.server = { openMobile: 'Meta+Alt+M' }
    await store().fetchSettings()
    expect(store().keybindings).toEqual({ openMobile: 'Meta+Alt+M' })
    expect(JSON.parse(window.localStorage.getItem(LS_KEYBINDINGS) ?? 'null')).toEqual({ openMobile: 'Meta+Alt+M' })

    io.state.server = { openMobile: 'Ctrl+Meta+M', newTab: 'Meta+Y' }
    await store().fetchSettings()
    expect(store().keybindings).toEqual({ openMobile: 'Meta+Alt+M' })
    // Another setting's save echoes the server's map: still this device's.
    await store().setDefaultAgent('codex')
    expect(store().keybindings).toEqual({ openMobile: 'Meta+Alt+M' })
    expect(readLocalKeybindings()).toEqual({ openMobile: 'Meta+Alt+M' })
  })

  it('an edit, a reset and Reset all write this device only: no keybindings post to the daemon', async () => {
    switchOn(true)
    io.state.server = { newTab: 'Meta+Y' }
    await store().fetchSettings()
    await store().updateKeybinding('openMobile', 'Meta+Alt+M')
    expect(store().keybindings).toEqual({ newTab: 'Meta+Y', openMobile: 'Meta+Alt+M' })
    expect(readLocalKeybindings()).toEqual({ newTab: 'Meta+Y', openMobile: 'Meta+Alt+M' })
    await store().resetKeybinding('newTab')
    expect(readLocalKeybindings()).toEqual({ openMobile: 'Meta+Alt+M' })
    await store().resetAllKeybindings()
    expect(store().keybindings).toEqual({})
    expect(readLocalKeybindings()).toEqual({})
    expect(keybindingPosts()).toEqual([])
    expect(settingsUpdate).not.toHaveBeenCalled()
    // The server's own value is untouched.
    expect(io.state.server).toEqual({ newTab: 'Meta+Y' })
  })

  it("switching the window's server keeps the same bindings", async () => {
    switchOn(true)
    io.state.server = { openMobile: 'Meta+Alt+M' }
    await store().fetchSettings()
    await store().updateKeybinding('newTab', 'Meta+U')
    const before = vi.mocked(settingsGet).mock.calls.length
    // Another server, with its own bindings.
    io.state.server = { openMobile: 'Ctrl+Shift+M', closeTab: 'Meta+Q' }
    expect(io.state.hostChange).toBeTypeOf('function')
    io.state.hostChange?.()
    await flush()
    expect(vi.mocked(settingsGet).mock.calls.length).toBe(before + 1)
    expect(store().keybindings).toEqual({ openMobile: 'Meta+Alt+M', newTab: 'Meta+U' })
    expect(keybindingPosts()).toEqual([])
  })

  it('before any server read, no map: the defaults, and nothing is seeded', () => {
    switchOn(true)
    expect(effectiveKeybindings()).toEqual({})
    expect(window.localStorage.getItem(LS_KEYBINDINGS)).toBeNull()
  })

  it("another window's edit reaches this window's readers", async () => {
    switchOn(true)
    await store().fetchSettings()
    window.localStorage.setItem(LS_KEYBINDINGS, JSON.stringify({ newTab: 'Meta+U' }))
    window.dispatchEvent(new StorageEvent('storage', { key: LS_KEYBINDINGS }))
    expect(store().keybindings).toEqual({ newTab: 'Meta+U' })
  })
})

describe('switch off: the server’s, as before', () => {
  // The switch is on by default; off is a stored '0'.
  beforeEach(() => switchOn(false))

  it('reads the server and writes the server; this device keeps nothing', async () => {
    io.state.server = { newTab: 'Meta+Y' }
    await store().fetchSettings()
    expect(store().keybindings).toEqual({ newTab: 'Meta+Y' })
    await store().updateKeybinding('openMobile', 'Meta+Alt+M')
    expect(keybindingPosts()).toHaveLength(1)
    expect(keybindingPosts()[0][0]).toEqual({ keybindings: { newTab: 'Meta+Y', openMobile: 'Meta+Alt+M' } })
    expect(store().keybindings).toEqual({ newTab: 'Meta+Y', openMobile: 'Meta+Alt+M' })
    io.state.server = { newTab: 'Meta+U' }
    await store().fetchSettings()
    expect(store().keybindings).toEqual({ newTab: 'Meta+U' })
    await store().resetAllKeybindings()
    expect(keybindingPosts()).toHaveLength(2)
    expect(window.localStorage.getItem(LS_KEYBINDINGS)).toBeNull()
  })

  it('turning the switch off brings back the server’s own bindings; on again, this device’s', async () => {
    switchOn(true)
    io.state.server = { newTab: 'Meta+Y' }
    await store().fetchSettings()
    await store().updateKeybinding('newTab', 'Meta+U')
    switchOn(false)
    expect(store().keybindings).toEqual({ newTab: 'Meta+Y' })
    switchOn(true)
    expect(store().keybindings).toEqual({ newTab: 'Meta+U' })
    expect(keybindingPosts()).toEqual([])
  })
})

describe('storage full: this window keeps its edits', () => {
  it('a map storage couldn’t take is kept: the next settings reply never re-seeds over an edit', async () => {
    const setItem = Storage.prototype.setItem
    const full = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(function (this: Storage, key: string, value: string) {
      if (key === LS_KEYBINDINGS) throw new DOMException('full', 'QuotaExceededError')
      setItem.call(this, key, value)
    })
    try {
      switchOn(true)
      io.state.server = { newTab: 'Meta+Y' }
      await store().fetchSettings()
      await store().updateKeybinding('openMobile', 'Meta+Alt+M')
      expect(window.localStorage.getItem(LS_KEYBINDINGS)).toBeNull()
      // Another settings reply, with the server's own (different) map.
      io.state.server = { newTab: 'Meta+U' }
      await store().fetchSettings()
      expect(store().keybindings).toEqual({ newTab: 'Meta+Y', openMobile: 'Meta+Alt+M' })
      expect(readLocalKeybindings()).toEqual({ newTab: 'Meta+Y', openMobile: 'Meta+Alt+M' })
      expect(keybindingPosts()).toEqual([])
    } finally {
      full.mockRestore()
    }
  })
})

// @vitest-environment jsdom
// The K5 bridge's sheet flow (handover v2 §4.2; coordinator decisions (b)
// and (c)): download → the confirm BUTTON view → arm → the move → ack.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', () => ({ localDaemonCliPost: vi.fn(), localDaemonCliGet: vi.fn() }))

import { invoke } from '@tauri-apps/api/core'
import { localDaemonCliGet, localDaemonCliPost } from '@/lib/daemon-cli'
import {
  __resetK5BridgeForTests,
  authKindFor,
  LS_K5_REMIND_UNTIL,
  remindActive,
  REMIND_MS,
  setQuitForTests,
  setSleepForTests,
  useK5BridgeStore,
} from './k5-bridge'

const READY = { k5App: '/Applications/K5.app', alreadyInstalled: false, version: '0.47.0' }
const HOSTS = [{ hostId: 'h1', host: 'lab.example.net', port: 443, secure: true }]
const quit = vi.fn(async () => {})

type Handler = (cmd: string, args?: unknown) => unknown
let onInvoke: Handler

function cmds(): string[] {
  return vi.mocked(invoke).mock.calls.map((c) => c[0] as string)
}

beforeEach(() => {
  __resetK5BridgeForTests()
  localStorage.clear()
  quit.mockClear()
  setQuitForTests(quit)
  setSleepForTests(async () => {})
  vi.mocked(localDaemonCliPost).mockReset()
  vi.mocked(localDaemonCliGet).mockReset()
  onInvoke = (cmd) => {
    if (cmd === 'k5_download_start') return READY
    if (cmd === 'k5_download_cancel') return null
    if (cmd === 'k5_handover_send_app_set') return { items: 4, counts: { hostTokens: 3, connectAccount: 1 }, secret: 'x' }
    if (cmd === 'k5_bridge_open_k5' || cmd === 'k5_download_launch') return null
    throw new Error(`unexpected invoke ${cmd}`)
  }
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => onInvoke(cmd, args))
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})

afterEach(() => {
  vi.restoreAllMocks()
})

async function toConfirm(): Promise<void> {
  useK5BridgeStore.getState().openSheet()
  await useK5BridgeStore.getState().startDownload()
  expect(useK5BridgeStore.getState().view).toBe('confirm')
}

describe('the offer', () => {
  it('Remind me later hides the sheet for 3 days', () => {
    useK5BridgeStore.getState().openSheet()
    const before = Date.now()
    useK5BridgeStore.getState().remindLater()
    expect(useK5BridgeStore.getState().view).toBe('closed')
    const until = Number(localStorage.getItem(LS_K5_REMIND_UNTIL))
    expect(until).toBeGreaterThanOrEqual(before + REMIND_MS)
    expect(remindActive(before + REMIND_MS - 1000)).toBe(true)
    expect(remindActive(until + 1)).toBe(false)
  })

  it('the confirm button names the person’s step on this computer', () => {
    expect(authKindFor('mac', true)).toBe('touch-id')
    expect(authKindFor('mac', false)).toBe('password')
    expect(authKindFor('windows', false)).toBe('windows-hello')
  })
})

describe('4a: the download', () => {
  it('a checked K5 leads to the confirm view, never to an arm by itself', async () => {
    await toConfirm()
    expect(useK5BridgeStore.getState().ready).toEqual(READY)
    expect(localDaemonCliPost).not.toHaveBeenCalled()
  })

  it('Cancel goes back to the offer; a stop or a failed check stays with its line', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_download_start') throw { code: 'cancelled', detail: 'cancelled' }
      return null
    }
    useK5BridgeStore.getState().openSheet()
    await useK5BridgeStore.getState().startDownload()
    expect(useK5BridgeStore.getState().view).toBe('offer')

    onInvoke = (cmd) => {
      if (cmd === 'k5_download_start') throw { code: 'no-space', detail: 'x', needBytes: 420_000_000 }
      return null
    }
    await useK5BridgeStore.getState().startDownload()
    expect(useK5BridgeStore.getState().view).toBe('download')
    expect(useK5BridgeStore.getState().fail?.code).toBe('no-space')
    await useK5BridgeStore.getState().cancelDownload()
    expect(useK5BridgeStore.getState().view).toBe('offer')
    expect(cmds()).toContain('k5_download_cancel')
  })
})

describe('4a′: the confirm view', () => {
  it('a cancelled or failed person step stays on the confirm view and reads nothing', async () => {
    await toConfirm()
    vi.mocked(localDaemonCliPost).mockRejectedValue(Object.assign(new Error('cancelled'), { code: 'local-auth-cancelled' }))
    await useK5BridgeStore.getState().confirm(HOSTS)
    const s = useK5BridgeStore.getState()
    expect(localDaemonCliPost).toHaveBeenCalledWith('k5-handover/arm', { k5App: READY.k5App })
    expect(s.view).toBe('confirm')
    expect(s.note).toBe('not-confirmed')
    expect(s.waiting).toBe(false)
    expect(cmds()).not.toContain('k5_handover_send_app_set')
    expect(cmds()).not.toContain('k5_bridge_open_k5')
  })

  it('Cancel goes back to the offer, and a second Download comes straight back here', async () => {
    await toConfirm()
    useK5BridgeStore.getState().cancelConfirm()
    expect(useK5BridgeStore.getState().view).toBe('offer')
    await useK5BridgeStore.getState().startDownload()
    expect(useK5BridgeStore.getState().view).toBe('confirm')
    expect(cmds().filter((c) => c === 'k5_download_start')).toHaveLength(1)
  })

  it('an answer that comes after Cancel hands nothing over', async () => {
    await toConfirm()
    let resolve: (v: unknown) => void = () => {}
    vi.mocked(localDaemonCliPost).mockReturnValue(new Promise((r) => (resolve = r)))
    const p = useK5BridgeStore.getState().confirm(HOSTS)
    expect(useK5BridgeStore.getState().waiting).toBe(true)
    useK5BridgeStore.getState().cancelConfirm()
    resolve({ armed: true, expiresAt: 1 })
    await p
    expect(cmds()).not.toContain('k5_handover_send_app_set')
    expect(useK5BridgeStore.getState().view).toBe('offer')
  })
})

describe('4b and 4c: the move', () => {
  it('arm → the app set (counts only) → K5 opens → ack stored → Opening K5 and quit', async () => {
    await toConfirm()
    vi.mocked(localDaemonCliPost).mockResolvedValue({ armed: true, expiresAt: 2_000_000_000 })
    vi.mocked(localDaemonCliGet)
      .mockResolvedValueOnce({ armed: true, expiresAt: 2_000_000_000, served: false, ack: 'none' })
      .mockResolvedValueOnce({ armed: true, expiresAt: 2_000_000_000, served: true, ack: 'stored' })
    await useK5BridgeStore.getState().confirm(HOSTS)
    expect(invoke).toHaveBeenCalledWith('k5_handover_send_app_set', { hosts: HOSTS })
    expect(useK5BridgeStore.getState().moved).toEqual({ items: 4, counts: { hostTokens: 3, connectAccount: 1 } })
    expect(cmds()).toContain('k5_bridge_open_k5')
    expect(localDaemonCliGet).toHaveBeenCalledWith('k5-handover/status')
    expect(useK5BridgeStore.getState().view).toBe('opening')
    expect(quit).toHaveBeenCalledTimes(1)
  })

  it('the arm ending with no ack, or a refusal: back to the confirm view with 6c', async () => {
    for (const st of [
      { armed: false, expiresAt: null, served: false, ack: null },
      { armed: true, expiresAt: 1, served: true, ack: 'rolled-back' },
      { armed: true, expiresAt: 1, served: true, ack: 'refused' },
    ]) {
      __resetK5BridgeForTests()
      await toConfirm()
      vi.mocked(localDaemonCliPost).mockResolvedValue({ armed: true, expiresAt: 1 })
      vi.mocked(localDaemonCliGet).mockResolvedValue(st)
      await useK5BridgeStore.getState().confirm(HOSTS)
      expect(useK5BridgeStore.getState().view).toBe('confirm')
      expect(useK5BridgeStore.getState().note).toBe('move-failed')
      expect(quit).not.toHaveBeenCalled()
    }
  })

  it('Windows: arm (Windows Hello), then K5’s installer runs, Opening K5 and quit; no app set, no poll', async () => {
    Object.defineProperty(window.navigator, 'platform', { value: 'Win32', configurable: true })
    await toConfirm()
    vi.mocked(localDaemonCliPost).mockResolvedValue({ armed: false, confirmed: true })
    await useK5BridgeStore.getState().confirm(HOSTS)
    expect(localDaemonCliPost).toHaveBeenCalledWith('k5-handover/arm', { k5App: READY.k5App })
    expect(cmds()).toContain('k5_download_launch')
    expect(cmds()).not.toContain('k5_handover_send_app_set')
    expect(cmds()).not.toContain('k5_bridge_open_k5')
    expect(localDaemonCliGet).not.toHaveBeenCalled()
    expect(useK5BridgeStore.getState().view).toBe('opening')
    expect(quit).toHaveBeenCalledTimes(1)
  })

  it('Windows: a failed or cancelled Windows Hello stays on the confirm view', async () => {
    Object.defineProperty(window.navigator, 'platform', { value: 'Win32', configurable: true })
    await toConfirm()
    vi.mocked(localDaemonCliPost).mockRejectedValue(Object.assign(new Error('x'), { code: 'local-auth-cancelled' }))
    await useK5BridgeStore.getState().confirm(HOSTS)
    expect(useK5BridgeStore.getState().view).toBe('confirm')
    expect(useK5BridgeStore.getState().note).toBe('not-confirmed')
    expect(cmds()).not.toContain('k5_download_launch')
    expect(quit).not.toHaveBeenCalled()
  })

  it('Linux desktop: no confirm view and no arm; after the download K5 runs, Opening K5 and quit', async () => {
    Object.defineProperty(window.navigator, 'platform', { value: 'Linux x86_64', configurable: true })
    useK5BridgeStore.getState().openSheet()
    await useK5BridgeStore.getState().startDownload()
    expect(localDaemonCliPost).not.toHaveBeenCalled()
    expect(localDaemonCliGet).not.toHaveBeenCalled()
    expect(cmds()).toEqual(['k5_download_start', 'k5_download_launch'])
    expect(useK5BridgeStore.getState().view).toBe('opening')
    expect(quit).toHaveBeenCalledTimes(1)
  })

  it('nothing closes the sheet once the move started', async () => {
    await toConfirm()
    useK5BridgeStore.setState({ view: 'move' })
    useK5BridgeStore.getState().closeSheet()
    expect(useK5BridgeStore.getState().view).toBe('move')
  })
})

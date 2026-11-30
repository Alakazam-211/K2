// @vitest-environment jsdom
// States 5 and 5′ (handover v2 §12.3; T47b: K5 not installed → Download K5
// runs 4a's checks and never arms).
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', () => ({ localDaemonCliPost: vi.fn(), localDaemonCliGet: vi.fn() }))

import { invoke } from '@tauri-apps/api/core'
import { localDaemonCliGet, localDaemonCliPost } from '@/lib/daemon-cli'
import type { BridgeStatus } from '@/lib/k5-bridge/api'
import { __resetK5BridgeScreenForTests, setReloadForTests, SS_K5_RESTORED, useK5BridgeScreenStore } from './k5-bridge-screen'

const INTERRUPTED_GONE: BridgeStatus = {
  mode: 'pending',
  pending: { offer: 'interrupted', k5Installed: false, restore: true },
  moved: null,
  cleanup: { itemsLeft: false },
}

let onInvoke: (cmd: string) => unknown
const reload = vi.fn()

function cmds(): string[] {
  return vi.mocked(invoke).mock.calls.map((c) => c[0] as string)
}

beforeEach(() => {
  __resetK5BridgeScreenForTests()
  sessionStorage.clear()
  reload.mockClear()
  setReloadForTests(reload)
  vi.mocked(localDaemonCliPost).mockReset()
  vi.mocked(localDaemonCliGet).mockReset()
  onInvoke = (cmd) => {
    if (cmd === 'k5_download_start') return { k5App: '/Applications/K5.app', alreadyInstalled: false, version: '0.47.0' }
    if (cmd === 'k5_bridge_open_k5' || cmd === 'k5_download_launch') return null
    if (cmd === 'k5_bridge_status') return INTERRUPTED_GONE
    if (cmd === 'k5_bridge_k2_in_trash') return true
    throw new Error(`unexpected invoke ${cmd}`)
  }
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string) => onInvoke(cmd))
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})

describe('5′ with K5 gone: Download K5 (T47b)', () => {
  it('runs 4a’s download and checks, opens K5, and never arms or hands anything over', async () => {
    const s = useK5BridgeScreenStore.getState()
    await s.load(INTERRUPTED_GONE)
    await s.download()
    expect(cmds()).toEqual(['k5_download_start', 'k5_bridge_open_k5'])
    expect(localDaemonCliPost).not.toHaveBeenCalled()
    expect(localDaemonCliGet).not.toHaveBeenCalled()
    expect(cmds()).not.toContain('k5_handover_send_app_set')
    expect(useK5BridgeScreenStore.getState().status?.pending?.k5Installed).toBe(true)
    expect(useK5BridgeScreenStore.getState().phase).toBe('idle')
  })

  it('a failed check opens nothing and shows its line', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_download_start') throw { code: 'receiver-too-old', detail: 'x' }
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    await useK5BridgeScreenStore.getState().download()
    expect(cmds()).toEqual(['k5_download_start'])
    expect(useK5BridgeScreenStore.getState().fail?.code).toBe('receiver-too-old')
  })
})

describe('Restore K2', () => {
  it('after the person confirmed: reload into K2, and a toast once', async () => {
    onInvoke = (cmd) => (cmd === 'k5_bridge_restore' ? null : INTERRUPTED_GONE)
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    await useK5BridgeScreenStore.getState().restore()
    expect(reload).toHaveBeenCalledTimes(1)
    expect(sessionStorage.getItem(SS_K5_RESTORED)).toBe('1')
  })

  it('a cancelled sheet leaves 5′ as it was', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_restore') throw new Error('local-auth-cancelled')
      if (cmd === 'k5_bridge_status') return INTERRUPTED_GONE
      return null
    }
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    await useK5BridgeScreenStore.getState().restore()
    expect(reload).not.toHaveBeenCalled()
    expect(useK5BridgeScreenStore.getState().phase).toBe('idle')
    expect(useK5BridgeScreenStore.getState().status).toEqual(INTERRUPTED_GONE)
  })
})

describe('5: moved', () => {
  it('knows whether K5 moved this K2 to the Trash', async () => {
    await useK5BridgeScreenStore.getState().load({ mode: 'moved', pending: null, moved: { byVersion: '0.47.0' }, cleanup: { itemsLeft: true } })
    expect(useK5BridgeScreenStore.getState().inTrash).toBe(true)
  })
})

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))

import { invoke } from '@tauri-apps/api/core'
import { checkForUpdate } from '@/hooks/useUpdateChecker'
import { setConnectedAirgap } from '@/lib/airgap'
import { useToastStore } from '@/stores/toast'
import { SS_SUCCESSOR_DISMISSED, useUpdateStore, type AppSuccessor } from '@/stores/update'

const K5: AppSuccessor = {
  name: 'K5',
  version: '0.47.0',
  whyUrl: 'https://k5.dev/k2-to-k5',
  bundleId: 'dev.k5.app',
  target: 'darwin-aarch64',
}

let successor: AppSuccessor | null | Error = null

function cmds(): string[] {
  return vi.mocked(invoke).mock.calls.map((c) => c[0] as string)
}

beforeEach(() => {
  setConnectedAirgap(false)
  sessionStorage.clear()
  successor = null
  useUpdateStore.setState({ status: 'idle', version: null, successor: null, successorDismissed: false })
  useToastStore.setState({ toasts: [] })
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    if (cmd === 'app_successor_check') {
      if (successor instanceof Error) throw successor
      return successor
    }
    if (cmd === 'probe_install_update') return { kind: 'other', version: null, has_update: false, download_url: null }
    if (cmd === 'app_update_check') return null
    if (cmd === 'plugin:opener|open_url') return null
    throw new Error(`unexpected invoke ${cmd}`)
  })
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('the successor signal', () => {
  it('shows an offered successor and installs nothing for it', async () => {
    successor = K5
    expect(await useUpdateStore.getState().checkSuccessor()).toEqual(K5)
    expect(useUpdateStore.getState().successor).toEqual(K5)
    expect(useUpdateStore.getState().successorDismissed).toBe(false)
    // Beside the update, never instead of it: no update state changed, and
    // nothing downloads or installs.
    expect(useUpdateStore.getState().status).toBe('idle')
    expect(cmds()).toEqual(['app_successor_check'])
    for (const c of ['app_update_download', 'app_update_install', 'relaunch_via_open']) {
      expect(cmds()).not.toContain(c)
    }
  })

  it('What’s changing opens the signed page in the browser', async () => {
    successor = K5
    await useUpdateStore.getState().checkSuccessor()
    await useUpdateStore.getState().openSuccessorWhy()
    expect(invoke).toHaveBeenCalledWith('plugin:opener|open_url', { url: 'https://k5.dev/k2-to-k5' })
  })

  it('Not now puts it away for this session only, per successor', async () => {
    successor = K5
    await useUpdateStore.getState().checkSuccessor()
    useUpdateStore.getState().dismissSuccessor()
    expect(useUpdateStore.getState().successorDismissed).toBe(true)
    expect(sessionStorage.getItem(SS_SUCCESSOR_DISMISSED)).toBe('K5@0.47.0')
    expect(await useUpdateStore.getState().checkSuccessor()).toBeNull()
    expect(useUpdateStore.getState().successorDismissed).toBe(true)
    // A newer successor version is shown again.
    successor = { ...K5, version: '0.47.1' }
    expect(await useUpdateStore.getState().checkSuccessor()).toEqual(successor)
    expect(useUpdateStore.getState().successorDismissed).toBe(false)
    // A new session (sessionStorage gone): shown again.
    successor = K5
    sessionStorage.clear()
    expect(await useUpdateStore.getState().checkSuccessor()).toEqual(K5)
  })

  it('none offered (absent, refused or not for this OS: Rust says null) clears it', async () => {
    successor = K5
    await useUpdateStore.getState().checkSuccessor()
    successor = null
    expect(await useUpdateStore.getState().checkSuccessor()).toBeNull()
    expect(useUpdateStore.getState().successor).toBeNull()
  })

  it('a failed check keeps what was there and never throws', async () => {
    successor = K5
    await useUpdateStore.getState().checkSuccessor()
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    successor = new Error('offline')
    expect(await useUpdateStore.getState().checkSuccessor()).toEqual(K5)
    expect(useUpdateStore.getState().successor).toEqual(K5)
  })

  it('air-gap asks nothing', async () => {
    setConnectedAirgap(true)
    successor = K5
    expect(await useUpdateStore.getState().checkSuccessor()).toBeNull()
    expect(invoke).not.toHaveBeenCalled()
  })

  it('a check for updates also toasts an offered successor, once', async () => {
    successor = K5
    await checkForUpdate(false)
    await vi.waitFor(() => expect(useUpdateStore.getState().successor).toEqual(K5))
    await checkForUpdate(false)
    await vi.waitFor(() => expect(cmds().filter((c) => c === 'app_successor_check')).toHaveLength(2))
    const toasts = useToastStore.getState().toasts.map((t) => t.message)
    expect(toasts.filter((m) => m === 'K5 is now a separate app')).toHaveLength(1)
    expect(cmds()).toContain('app_update_check')
  })
})

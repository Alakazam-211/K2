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
import { W } from '@/lib/k5-bridge/words'
import { __resetK5BridgeScreenForTests, setReloadForTests, SS_K5_RESTORED, useK5BridgeScreenStore } from './k5-bridge-screen'

const INTERRUPTED_GONE: BridgeStatus = {
  mode: 'pending',
  pending: { offer: 'interrupted', k5Installed: false, restore: true },
  moved: null,
  cleanup: { itemsLeft: false },
}

let onInvoke: (cmd: string) => unknown
const reload = vi.fn()

/** The commands sent, less the Touch ID question the screen asks on load. */
function cmds(): string[] {
  return vi.mocked(invoke)
    .mock.calls.map((c) => c[0] as string)
    .filter((c) => c !== 'k5_bridge_has_touch_id')
}

function restoreArgs(): unknown[] {
  return vi.mocked(invoke).mock.calls.filter((c) => c[0] === 'k5_bridge_restore').map((c) => c[1])
}

function platform(value: string): void {
  Object.defineProperty(window.navigator, 'platform', { value, configurable: true })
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
  vi.mocked(invoke).mockImplementation(async (cmd: string) => (cmd === 'k5_bridge_has_touch_id' ? true : onInvoke(cmd)))
  platform('MacIntel')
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

describe('Restore K2 (Steward V3: every refusing screen, every system)', () => {
  const restored = (cmd: string): unknown => (cmd === 'k5_bridge_restore' ? 'done' : INTERRUPTED_GONE)

  it('macOS: Touch ID asked natively, no password sent; then K2 reloads and toasts once', async () => {
    onInvoke = restored
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    expect(useK5BridgeScreenStore.getState().authKind).toBe('touch-id')
    await useK5BridgeScreenStore.getState().restore()
    expect(restoreArgs()).toEqual([{ password: null }])
    expect(reload).toHaveBeenCalledTimes(1)
    expect(sessionStorage.getItem(SS_K5_RESTORED)).toBe('1')
  })

  it('Windows: Windows Hello asked natively, no password sent', async () => {
    platform('Win32')
    onInvoke = restored
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    expect(useK5BridgeScreenStore.getState().authKind).toBe('windows-hello')
    await useK5BridgeScreenStore.getState().restore()
    expect(restoreArgs()).toEqual([{ password: null }])
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('Linux: the button opens the password field first; the typed password goes once, only on Linux', async () => {
    platform('Linux x86_64')
    onInvoke = restored
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    await useK5BridgeScreenStore.getState().restore()
    expect(useK5BridgeScreenStore.getState().askingFor).toBe('restore')
    expect(restoreArgs()).toEqual([])
    await useK5BridgeScreenStore.getState().restore('hunter2-login')
    expect(restoreArgs()).toEqual([{ password: 'hunter2-login' }])
    expect(useK5BridgeScreenStore.getState().askingFor).toBe(null)
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('a password handed in on macOS or Windows is never sent', async () => {
    for (const p of ['MacIntel', 'Win32']) {
      __resetK5BridgeScreenForTests()
      vi.mocked(invoke).mockClear()
      platform(p)
      onInvoke = restored
      await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
      await useK5BridgeScreenStore.getState().restore('typed-anyway')
      expect(restoreArgs(), p).toEqual([{ password: null }])
    }
  })

  it('a failed check: 5′ comes back with "Not confirmed, so nothing was changed."', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_restore') throw new Error('local-auth-cancelled')
      if (cmd === 'k5_bridge_status') return INTERRUPTED_GONE
      return null
    }
    await useK5BridgeScreenStore.getState().load(INTERRUPTED_GONE)
    await useK5BridgeScreenStore.getState().restore()
    expect(reload).not.toHaveBeenCalled()
    expect(useK5BridgeScreenStore.getState().phase).toBe('idle')
    expect(useK5BridgeScreenStore.getState().restoreError).toBe(W.restoreNotConfirmed)
    expect(useK5BridgeScreenStore.getState().status).toEqual(INTERRUPTED_GONE)
  })

  it('nothing is sent while K5 is finishing the switch, or when the facts don’t allow it', async () => {
    for (const p of ['MacIntel', 'Win32', 'Linux x86_64']) {
      platform(p)
      onInvoke = restored
      for (const status of [
        { ...INTERRUPTED_GONE, pending: { offer: 'k5-finishing' as const, k5Installed: true, restore: true } },
        { ...INTERRUPTED_GONE, pending: { offer: 'interrupted' as const, k5Installed: true, restore: false } },
      ]) {
        __resetK5BridgeScreenForTests()
        vi.mocked(invoke).mockClear()
        await useK5BridgeScreenStore.getState().load(status)
        await useK5BridgeScreenStore.getState().restore('pw')
        expect(restoreArgs(), `${p} ${status.pending.offer}`).toEqual([])
        expect(useK5BridgeScreenStore.getState().askingFor).toBe(null)
      }
    }
    expect(reload).not.toHaveBeenCalled()
  })
})

describe('5: moved', () => {
  const MOVED: BridgeStatus = { mode: 'moved', pending: null, moved: { byVersion: '0.47.0' }, cleanup: { itemsLeft: true } }

  it('knows whether K5 moved this K2 to the Trash', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_k2_in_trash') return true
      if (cmd === 'k5_bridge_cleanup') return { appItems: '{}', vaultKeys: '', plain: null }
      if (cmd === 'k5_bridge_status') return { ...MOVED, cleanup: { itemsLeft: false } }
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await useK5BridgeScreenStore.getState().load(MOVED)
    expect(useK5BridgeScreenStore.getState().inTrash).toBe(true)
  })

  it('Rosson 12-05: K2\'s old copies are removed by themselves, once, with no person step', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_k2_in_trash') return false
      if (cmd === 'k5_bridge_cleanup') return { appItems: '{}', vaultKeys: '', plain: null }
      if (cmd === 'k5_bridge_status') return { ...MOVED, cleanup: { itemsLeft: false } }
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await useK5BridgeScreenStore.getState().load(MOVED)
    expect(cmds().filter((c) => c === 'k5_bridge_cleanup')).toHaveLength(1)
    // Nothing that asks the person ran (the screen has no prompt command
    // for the cleanup; Restore and Move back are the only ones).
    expect(cmds().some((c) => c === 'k5_bridge_restore' || c === 'k5_bridge_move_back')).toBe(false)
    expect(useK5BridgeScreenStore.getState().cleanupNote).toBe(null)
    // A later load in the same window doesn't run it again.
    await useK5BridgeScreenStore.getState().load(MOVED)
    expect(cmds().filter((c) => c === 'k5_bridge_cleanup')).toHaveLength(1)
  })

  it('a cleanup whose arrival check fails removes nothing and says so plainly', async () => {
    const plain = 'K2’s old copies of your sign-ins and vault key are still on this Mac. K5 couldn’t confirm that everything arrived, so nothing was removed.'
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_k2_in_trash') return false
      if (cmd === 'k5_bridge_cleanup') return { appItems: '{"result":"refused"}', vaultKeys: '', plain }
      if (cmd === 'k5_bridge_status') return MOVED
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await useK5BridgeScreenStore.getState().load(MOVED)
    expect(useK5BridgeScreenStore.getState().cleanupNote).toBe(plain)
    expect(useK5BridgeScreenStore.getState().phase).toBe('idle')
    expect(cmds().filter((c) => c === 'k5_bridge_cleanup')).toHaveLength(1)
  })
})

describe('v2.4: a switch that stopped mid-way (second confirm) and Move back', () => {
  const MID: BridgeStatus = {
    mode: 'pending',
    pending: { offer: 'interrupted', k5Installed: true, restore: true, midSwitch: true, moveBack: true },
    moved: null,
    cleanup: { itemsLeft: false },
  }

  it('Restore: second-confirm shows the confirm view; [Restore K2] sends secondConfirm only, then done reloads', async () => {
    const calls: unknown[] = []
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_restore') return calls.length === 1 ? 'second-confirm' : 'done'
      return MID
    }
    vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === 'k5_bridge_has_touch_id') return true
      if (cmd === 'k5_bridge_restore') calls.push(args)
      return onInvoke(cmd)
    })
    await useK5BridgeScreenStore.getState().load(MID)
    await useK5BridgeScreenStore.getState().restore()
    expect(useK5BridgeScreenStore.getState().secondConfirm).toBe(true)
    expect(reload).not.toHaveBeenCalled()
    expect(calls).toEqual([{ password: null }])
    await useK5BridgeScreenStore.getState().confirmRestore()
    expect(calls).toEqual([{ password: null }, { secondConfirm: true }])
    expect(reload).toHaveBeenCalledTimes(1)
  })

  it('Restore: [Cancel] on the second confirm calls restore_cancel and changes nothing', async () => {
    onInvoke = (cmd) => (cmd === 'k5_bridge_restore' ? 'second-confirm' : cmd === 'k5_bridge_restore_cancel' ? null : MID)
    await useK5BridgeScreenStore.getState().load(MID)
    await useK5BridgeScreenStore.getState().restore()
    await useK5BridgeScreenStore.getState().cancelRestore()
    expect(cmds()).toContain('k5_bridge_restore_cancel')
    expect(cmds().filter((c) => c === 'k5_bridge_restore')).toHaveLength(1)
    expect(useK5BridgeScreenStore.getState().secondConfirm).toBe(false)
    expect(reload).not.toHaveBeenCalled()
  })

  it('Restore: a confirm that timed out shows the command’s own words', async () => {
    let n = 0
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_restore') {
        n += 1
        if (n === 1) return 'second-confirm'
        throw "Restore wasn't confirmed in time, so nothing was changed."
      }
      return MID
    }
    await useK5BridgeScreenStore.getState().load(MID)
    await useK5BridgeScreenStore.getState().restore()
    await useK5BridgeScreenStore.getState().confirmRestore()
    expect(useK5BridgeScreenStore.getState().restoreError).toBe("Restore wasn't confirmed in time, so nothing was changed.")
    expect(reload).not.toHaveBeenCalled()
  })

  function moveBackArgs(): unknown[] {
    return vi.mocked(invoke).mock.calls.filter((c) => c[0] === 'k5_bridge_move_back').map((c) => c[1])
  }

  it('Move back on macOS and Windows: no password sent; afterwards the status decides (normal → the app)', async () => {
    for (const p of ['MacIntel', 'Win32']) {
      __resetK5BridgeScreenForTests()
      vi.mocked(invoke).mockClear()
      reload.mockClear()
      platform(p)
      onInvoke = (cmd) => (cmd === 'k5_bridge_move_back' ? 'moved-back' : cmd === 'k5_bridge_status' ? { mode: 'normal' } : MID)
      await useK5BridgeScreenStore.getState().load(MID)
      await useK5BridgeScreenStore.getState().moveBack('typed-anyway')
      expect(moveBackArgs(), p).toEqual([{ password: null }])
      expect(reload, p).toHaveBeenCalledTimes(1)
    }
  })

  it('Move back on Linux: the password field first, the password sent once, the field closed', async () => {
    platform('Linux x86_64')
    const after: BridgeStatus = { ...MID, pending: { ...MID.pending!, moveBack: false, midSwitch: false } }
    onInvoke = (cmd) => (cmd === 'k5_bridge_move_back' ? 'resumed' : cmd === 'k5_bridge_status' ? after : MID)
    await useK5BridgeScreenStore.getState().load(MID)
    await useK5BridgeScreenStore.getState().moveBack()
    expect(useK5BridgeScreenStore.getState().askingFor).toBe('move-back')
    expect(moveBackArgs()).toEqual([])
    await useK5BridgeScreenStore.getState().moveBack('linux-login')
    expect(moveBackArgs()).toEqual([{ password: 'linux-login' }])
    expect(useK5BridgeScreenStore.getState().askingFor).toBe(null)
    // A flag remains: 5′ again, with what the status now says.
    expect(reload).not.toHaveBeenCalled()
    expect(useK5BridgeScreenStore.getState().status).toEqual(after)
  })

  it('Move back refused: its words show, nothing reloads', async () => {
    onInvoke = (cmd) => {
      if (cmd === 'k5_bridge_move_back') throw 'K5 is running on this computer. Open K5.'
      return MID
    }
    await useK5BridgeScreenStore.getState().load(MID)
    await useK5BridgeScreenStore.getState().moveBack()
    expect(useK5BridgeScreenStore.getState().restoreError).toBe('K5 is running on this computer. Open K5.')
    expect(reload).not.toHaveBeenCalled()
  })

  it('Move back is never sent when the status doesn’t offer it, or while K5 is finishing', async () => {
    onInvoke = (cmd) => (cmd === 'k5_bridge_move_back' ? 'moved-back' : MID)
    for (const pending of [
      { ...MID.pending!, moveBack: false },
      { ...MID.pending!, offer: 'k5-finishing' as const, moveBack: true },
    ]) {
      __resetK5BridgeScreenForTests()
      await useK5BridgeScreenStore.getState().load({ ...MID, pending })
      await useK5BridgeScreenStore.getState().moveBack('pw')
      expect(moveBackArgs()).toEqual([])
    }
  })
})

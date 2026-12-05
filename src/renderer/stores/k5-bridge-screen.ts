/**
 * The full-window screens K2 shows instead of the app when it starts on a
 * computer K5 owns (state 5) or with a switch left half done (5′):
 * handover v2 §4.2, §11.4, §12.3; K2 Design §C, §H, §J. The app started
 * no daemon (`src-tauri` `boot_mode`), so everything here is a Tauri
 * command; nothing asks a server.
 *
 * - 5: [Open K5]; when K2's old copies are still on this Mac, the screen
 *   removes them by itself, once per window (`k5_bridge_cleanup`; Rosson
 *   12-05: no person step, K5's arrival checks decide). When a check fails
 *   nothing is removed and the screen says so plainly, with [Try again].
 * - 5′ "K5 is finishing the switch" (K5 holds `daemon.lock`): [Open K5]
 *   only, never Restore.
 * - 5′ interrupted: [Open K5] when K5 is installed, else [Download K5],
 *   which runs 4a's download and checks and NEVER arms (nothing is handed
 *   over; T47b); [Restore K2] only when the facts allow it.
 */
import { create } from 'zustand'
import { listen } from '@tauri-apps/api/event'
import {
  asK5Fail,
  bridgeStatus,
  cancelK5Download,
  cleanupK2Items,
  downloadK5,
  hasTouchId,
  k2InTrash,
  launchDownloadedK5,
  openK5,
  PROGRESS_EVENT,
  moveBackToK2,
  restoreK2,
  restoreK2Cancel,
  restoreK2Confirmed,
  type RestoreResult,
  type BridgeStatus,
  type K5Fail,
  type K5Progress,
} from '@/lib/k5-bridge/api'
import { desktopOsFromNavigator, isMacPlatform } from '@/lib/desktop-chrome'
import { authKindFor, type AuthKind } from '@/stores/k5-bridge'
import { W } from '@/lib/k5-bridge/words'

/** sessionStorage: Restore K2 just ran; the app's first window toasts once. */
export const SS_K5_RESTORED = 'k2.k5Bridge.restored'

export type ScreenPhase = 'idle' | 'downloading' | 'restoring' | 'cleaning'

interface ScreenState {
  status: BridgeStatus | null
  phase: ScreenPhase
  progress: K5Progress | null
  fail: K5Fail | null
  inTrash: boolean
  /** The person's step on this computer (Restore's button words). */
  authKind: AuthKind
  /** Linux: the login password field is open, for Restore or Move back. */
  askingFor: null | 'restore' | 'move-back'
  /** Restore's second confirm (K5 stopped while bringing things over). */
  secondConfirm: boolean
  /** Why the last Restore or Move back changed nothing (shown as is). */
  restoreError: string | null
  /** What the last cleanup left and why, in plain words (null: none). */
  cleanupNote: string | null
  load: (status: BridgeStatus) => Promise<void>
  open: () => Promise<void>
  download: () => Promise<void>
  cancelDownload: () => Promise<void>
  /** Restore K2. Linux needs `password` (the field's value); macOS and
   *  Windows ask natively. Never while K5 is finishing the switch, and only
   *  when the facts allow it (`pending.restore`). */
  restore: (password?: string) => Promise<void>
  /** The second confirm's [Restore K2] (no password, no second check). */
  confirmRestore: () => Promise<void>
  /** The second confirm's [Cancel]. */
  cancelRestore: () => Promise<void>
  /** Move back to K2: Linux asks the login password first, as Restore. */
  moveBack: (password?: string) => Promise<void>
  /** Linux: open the password field for an action, or close it. */
  askPassword: (forAction: null | 'restore' | 'move-back') => void
  cleanup: () => Promise<void>
}

/** Restore runs only on a 5′ the facts allow it on, and never while K5 is
 *  finishing the switch. */
export function restoreAllowed(status: BridgeStatus | null): boolean {
  const p = status?.mode === 'pending' ? status.pending : null
  return !!p && p.offer !== 'k5-finishing' && p.restore === true
}

/** Move back is offered only when the status says so, and never while K5
 *  is finishing the switch. */
export function moveBackAllowed(status: BridgeStatus | null): boolean {
  const p = status?.mode === 'pending' ? status.pending : null
  return !!p && p.offer !== 'k5-finishing' && p.moveBack === true
}

function onLinux(): boolean {
  return desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator) === 'linux'
}

/** What a refusal says: the command's own words, else not confirmed. */
function refusal(e: unknown): string {
  if (typeof e === 'string' && e.trim()) return e
  return W.restoreNotConfirmed
}

let reload: () => void = () => window.location.reload()
export function setReloadForTests(fn: () => void): void {
  reload = fn
}
let downloadTry = 0
/** The automatic cleanup runs once per window (its own reload of the
 *  status must not start it again). */
let autoCleanupRan = false

export const useK5BridgeScreenStore = create<ScreenState>((set, get) => ({
  status: null,
  phase: 'idle',
  progress: null,
  fail: null,
  inTrash: false,
  authKind: 'password',
  askingFor: null,
  secondConfirm: false,
  restoreError: null,
  cleanupNote: null,

  load: async (status) => {
    set({ status })
    const os = desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator)
    let touchId = false
    if (os === 'mac') {
      try {
        touchId = await hasTouchId()
      } catch {
        touchId = false
      }
    }
    set({ authKind: authKindFor(os, touchId) })
    if (status.mode === 'moved') {
      try {
        set({ inTrash: await k2InTrash() })
      } catch {
        set({ inTrash: false })
      }
      // K2's old copies: removed by themselves once K5's arrival checks
      // pass, with no person step (Rosson 12-05).
      if (status.cleanup?.itemsLeft && !autoCleanupRan) {
        autoCleanupRan = true
        await get().cleanup()
      }
    }
  },

  open: async () => {
    await openK5()
  },

  download: async () => {
    if (get().phase !== 'idle') return
    const my = ++downloadTry
    set({ phase: 'downloading', progress: null, fail: null })
    const unlisten = await listen<K5Progress>(PROGRESS_EVENT, (e) => {
      if (downloadTry === my) set({ progress: e.payload })
    })
    try {
      // 4a's download and checks; no arm on this path.
      await downloadK5()
      if (downloadTry !== my) return
      if (isMacPlatform()) await openK5()
      else await launchDownloadedK5()
      const s = get().status
      set({
        phase: 'idle',
        status: s && s.pending ? { ...s, pending: { ...s.pending, k5Installed: true } } : s,
      })
    } catch (e) {
      if (downloadTry !== my) return
      const fail = asK5Fail(e)
      set({ phase: 'idle', fail: fail.code === 'cancelled' ? null : fail })
    } finally {
      unlisten()
    }
  },

  cancelDownload: async () => {
    downloadTry += 1
    set({ phase: 'idle', progress: null, fail: null })
    await cancelK5Download()
  },

  askPassword: (forAction) => set({ askingFor: forAction, restoreError: null }),

  restore: async (password) => {
    if (get().phase !== 'idle' || !restoreAllowed(get().status)) return
    const linux = onLinux()
    // Linux asks for the login password in the screen; nothing else sends one.
    if (linux && !password) {
      set({ askingFor: 'restore', restoreError: null })
      return
    }
    set({ phase: 'restoring', restoreError: null, askingFor: null, secondConfirm: false })
    let result: RestoreResult
    try {
      result = await restoreK2(linux ? (password ?? null) : null)
    } catch (e) {
      await refused(e)
      return
    }
    if (result === 'second-confirm') {
      set({ phase: 'idle', secondConfirm: true })
      return
    }
    restored()
  },

  confirmRestore: async () => {
    if (!get().secondConfirm || get().phase !== 'idle') return
    set({ phase: 'restoring', secondConfirm: false, restoreError: null })
    try {
      const result = await restoreK2Confirmed()
      if (result !== 'done') throw W.restoreNotConfirmed
    } catch (e) {
      await refused(e)
      return
    }
    restored()
  },

  cancelRestore: async () => {
    if (!get().secondConfirm) return
    set({ secondConfirm: false })
    try {
      await restoreK2Cancel()
    } catch {
      /* the held lock also ends on its own */
    }
  },

  moveBack: async (password) => {
    if (get().phase !== 'idle' || !moveBackAllowed(get().status)) return
    const linux = onLinux()
    if (linux && !password) {
      set({ askingFor: 'move-back', restoreError: null })
      return
    }
    set({ phase: 'restoring', restoreError: null, askingFor: null })
    try {
      await moveBackToK2(linux ? (password ?? null) : null)
    } catch (e) {
      await refused(e)
      return
    }
    // Render what the facts say now: 5′ again (Restore when a flag
    // remains), or the normal app.
    let next: BridgeStatus | null = null
    try {
      next = await bridgeStatus()
    } catch {
      next = null
    }
    if (!next || next.mode === 'normal') {
      reload()
      return
    }
    set({ phase: 'idle' })
    await get().load(next)
  },

  cleanup: async () => {
    if (get().phase !== 'idle') return
    set({ phase: 'cleaning', cleanupNote: null })
    try {
      const done = await cleanupK2Items()
      set({ cleanupNote: done?.plain ?? null })
    } catch (e) {
      set({ cleanupNote: typeof e === 'string' && e.trim() ? e : W.cleanupLine })
    }
    try {
      await get().load(await bridgeStatus())
    } finally {
      set({ phase: 'idle' })
    }
  },
}))

/** A refused Restore or Move back: 5′ comes back, read afresh, with why. */
async function refused(e: unknown): Promise<void> {
  const { load } = useK5BridgeScreenStore.getState()
  useK5BridgeScreenStore.setState({ phase: 'idle', restoreError: refusal(e), secondConfirm: false })
  try {
    await load(await bridgeStatus())
  } catch {
    /* keep what is shown */
  }
}

/** Restore went through: reload into K2, which toasts once. */
function restored(): void {
  try {
    sessionStorage.setItem(SS_K5_RESTORED, '1')
  } catch {
    /* the toast is a nicety */
  }
  reload()
}

export function __resetK5BridgeScreenForTests(): void {
  downloadTry = 0
  useK5BridgeScreenStore.setState({
    status: null,
    phase: 'idle',
    progress: null,
    fail: null,
    inTrash: false,
    authKind: 'password',
    askingFor: null,
    secondConfirm: false,
    restoreError: null,
    cleanupNote: null,
  })
  autoCleanupRan = false
}

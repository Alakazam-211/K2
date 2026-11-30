/**
 * The full-window screens K2 shows instead of the app when it starts on a
 * computer K5 owns (state 5) or with a switch left half done (5′):
 * handover v2 §4.2, §11.4, §12.3; K2 Design §C, §H, §J. The app started
 * no daemon (`src-tauri` `boot_mode`), so everything here is a Tauri
 * command; nothing asks a server.
 *
 * - 5: [Open K5]; when K2's old copies are still on this Mac, [Remove them]
 *   behind the person's step (`k5_bridge_cleanup`).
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
  restoreK2,
  type BridgeStatus,
  type K5Fail,
  type K5Progress,
} from '@/lib/k5-bridge/api'
import { desktopOsFromNavigator, isMacPlatform } from '@/lib/desktop-chrome'
import { authKindFor, type AuthKind } from '@/stores/k5-bridge'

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
  /** Linux: the login password field is open. */
  askingPassword: boolean
  /** A Restore whose person check failed or was cancelled. */
  restoreNote: null | 'not-confirmed'
  load: (status: BridgeStatus) => Promise<void>
  open: () => Promise<void>
  download: () => Promise<void>
  cancelDownload: () => Promise<void>
  /** Restore K2. Linux needs `password` (the field's value); macOS and
   *  Windows ask natively. Never while K5 is finishing the switch, and only
   *  when the facts allow it (`pending.restore`). */
  restore: (password?: string) => Promise<void>
  /** Linux: open or close the password field. */
  askPassword: (open: boolean) => void
  cleanup: () => Promise<void>
}

/** Restore runs only on a 5′ the facts allow it on, and never while K5 is
 *  finishing the switch. */
export function restoreAllowed(status: BridgeStatus | null): boolean {
  const p = status?.mode === 'pending' ? status.pending : null
  return !!p && p.offer !== 'k5-finishing' && p.restore === true
}

let reload: () => void = () => window.location.reload()
export function setReloadForTests(fn: () => void): void {
  reload = fn
}
let downloadTry = 0

export const useK5BridgeScreenStore = create<ScreenState>((set, get) => ({
  status: null,
  phase: 'idle',
  progress: null,
  fail: null,
  inTrash: false,
  authKind: 'password',
  askingPassword: false,
  restoreNote: null,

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

  askPassword: (open) => set({ askingPassword: open, restoreNote: null }),

  restore: async (password) => {
    if (get().phase !== 'idle' || !restoreAllowed(get().status)) return
    const linux = desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator) === 'linux'
    // Linux asks for the login password in the screen; nothing else sends one.
    if (linux && !password) {
      set({ askingPassword: true, restoreNote: null })
      return
    }
    set({ phase: 'restoring', restoreNote: null, askingPassword: false })
    try {
      await restoreK2(linux ? (password ?? null) : null)
    } catch {
      // The person's check failed or was cancelled, or a fact changed: 5′
      // comes back, read afresh, with the not-confirmed line.
      set({ phase: 'idle', restoreNote: 'not-confirmed' })
      try {
        await get().load(await bridgeStatus())
      } catch {
        /* keep what is shown */
      }
      return
    }
    try {
      sessionStorage.setItem(SS_K5_RESTORED, '1')
    } catch {
      /* the toast is a nicety */
    }
    reload()
  },

  cleanup: async () => {
    if (get().phase !== 'idle') return
    set({ phase: 'cleaning' })
    try {
      await cleanupK2Items()
    } catch {
      /* cancelled: the row stays, nothing removed */
    }
    try {
      await get().load(await bridgeStatus())
    } finally {
      set({ phase: 'idle' })
    }
  },
}))

export function __resetK5BridgeScreenForTests(): void {
  downloadTry = 0
  useK5BridgeScreenStore.setState({
    status: null,
    phase: 'idle',
    progress: null,
    fail: null,
    inTrash: false,
    authKind: 'password',
    askingPassword: false,
    restoreNote: null,
  })
}

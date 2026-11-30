/**
 * The K2 → K5 handover's flow in the app (handover v2 §4.2; K2 Design's
 * states). Built only where the handover serves (`lib/k5-bridge/serve.ts`).
 *
 * The sheet's views:
 * - `offer` (2): "K2 is becoming K5", [Download K5] [Remind me later].
 *   Remind me later hides the sheet for 3 days; the pill and the Settings
 *   row stay.
 * - `download` (4a): the download and its checks in Rust, or an installed
 *   K5's checks. [Cancel] only here; it goes back to `offer`.
 * - `confirm` (4a′): a button view, never an automatic sheet. [Cancel]
 *   (back to `offer`; the checked K5 is kept, so Download K5 comes straight
 *   back here) and the primary [Confirm with Touch ID] / [Confirm with your
 *   password] / [Confirm with Windows Hello]. It arms this computer's daemon,
 *   whose person check comes first. Cancelled, failed or unanswered: the
 *   view stays, with "Not confirmed, so nothing was handed over."
 * - `move` (4b): the app's items go from Rust to the daemon, K5 opens, and
 *   the daemon's status is read each second. `ack: "stored"` → `opening`
 *   (4c) and the app quits. The arm ending with no ack, or any other ack:
 *   back to `confirm` with 6c's words.
 *
 * The three systems (the lead builder's ruling, 11-30):
 * - macOS: arm, the app set, K5 opens, the status poll, ack → quit.
 * - Windows: arm (Windows Hello); on 200 K5's installer runs, 4c, quit.
 *   Nothing is served, so no app set and no poll.
 * - Linux desktop: no confirm view and no arm (nothing is served): after
 *   the download K5 runs, 4c, quit. deb, rpm and Arch installs show the
 *   package command instead of a download (`packageCommand`).
 */
import { create } from 'zustand'
import { listen } from '@tauri-apps/api/event'
import {
  armHandover,
  asK5Fail,
  cancelK5Download,
  downloadK5,
  handoverStatus,
  hasTouchId,
  launchDownloadedK5,
  openK5,
  packageCommand,
  PROGRESS_EVENT,
  sendAppSet,
  type AppSetCounts,
  type HandoverHost,
  type K5Fail,
  type K5Progress,
  type K5Ready,
} from '@/lib/k5-bridge/api'
import { desktopOsFromNavigator, type DesktopOs } from '@/lib/desktop-chrome'

/** localStorage: until when Remind me later hides the sheet (epoch ms). A
 *  per-viewer convenience: an empty store just shows the sheet again. */
export const LS_K5_REMIND_UNTIL = 'k2.k5Bridge.remindUntil'
/** Remind me later: 3 days (PRD Q1). */
export const REMIND_MS = 3 * 24 * 60 * 60 * 1000
/** How often 4b reads the daemon's status. */
export const STATUS_POLL_MS = 1000

export type SheetView = 'closed' | 'offer' | 'download' | 'confirm' | 'move' | 'opening'
export type AuthKind = 'touch-id' | 'password' | 'windows-hello'
/** The line under the confirm view's list after a try that didn't go. */
export type ConfirmNote = null | 'not-confirmed' | 'move-failed'

interface K5BridgeState {
  view: SheetView
  progress: K5Progress | null
  /** 4a's failure (6a, 6b, a check), shown in the download view. */
  fail: K5Fail | null
  /** The checked K5, kept for the confirm view and a second try. */
  ready: K5Ready | null
  authKind: AuthKind
  /** The primary button waits for the system's sheet. */
  waiting: boolean
  note: ConfirmNote
  /** The move's counts (never a value: `countsOnly`). */
  moved: AppSetCounts | null
  /** deb / rpm / Arch: the command that installs K5, else null. */
  packageCommand: string | null
  /** This computer runs its own server (the steps' and list's variant). */
  withServer: boolean
  /** The sheet already opened by itself this launch. */
  autoOpened: boolean

  openSheet: () => void
  closeSheet: () => void
  remindLater: () => void
  startDownload: () => Promise<void>
  cancelDownload: () => Promise<void>
  confirm: (hosts: HandoverHost[]) => Promise<void>
  cancelConfirm: () => void
  loadPlatformFacts: () => Promise<void>
  noteAutoOpened: () => void
}

/** The person's step's name on this computer. */
export function authKindFor(os: DesktopOs, touchId: boolean): AuthKind {
  if (os === 'windows') return 'windows-hello'
  return touchId ? 'touch-id' : 'password'
}

export function readRemindUntil(): number {
  try {
    const raw = localStorage.getItem(LS_K5_REMIND_UNTIL)
    const n = raw === null ? 0 : Number(raw)
    return Number.isFinite(n) ? n : 0
  } catch {
    return 0
  }
}

function writeRemindUntil(at: number): void {
  try {
    localStorage.setItem(LS_K5_REMIND_UNTIL, String(at))
  } catch {
    /* private mode: hidden for this launch only */
  }
}

/** Remind me later still hides the sheet. */
export function remindActive(now: number = Date.now()): boolean {
  return readRemindUntil() > now
}

/** One try at a time; a Cancel during the wait drops its result. */
let attempt = 0
let quitApp: () => Promise<void> = async () => {
  const { exit } = await import('@tauri-apps/plugin-process')
  await exit(0)
}
/** Tests: replace the quit. */
export function setQuitForTests(fn: () => Promise<void>): void {
  quitApp = fn
}
let sleep = (ms: number): Promise<void> => new Promise((r) => setTimeout(r, ms))

function thisOs(): DesktopOs {
  return desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator)
}

/** Windows and Linux: run the checked K5, show "Opening K5", quit. */
async function launchAndQuit(set: (s: Partial<K5BridgeState>) => void): Promise<void> {
  await launchDownloadedK5()
  set({ view: 'opening', waiting: false })
  await quitApp()
}
export function setSleepForTests(fn: (ms: number) => Promise<void>): void {
  sleep = fn
}

export const useK5BridgeStore = create<K5BridgeState>((set, get) => ({
  view: 'closed',
  progress: null,
  fail: null,
  ready: null,
  authKind: 'password',
  waiting: false,
  note: null,
  moved: null,
  packageCommand: null,
  withServer: true,
  autoOpened: false,

  openSheet: () => {
    if (get().view === 'closed') set({ view: 'offer', fail: null })
  },

  closeSheet: () => {
    const v = get().view
    // Nothing closes the sheet once the move started (no ×).
    if (v === 'move' || v === 'opening') return
    if (v === 'download') void cancelK5Download()
    attempt += 1
    set({ view: 'closed', waiting: false, progress: null, fail: null })
  },

  remindLater: () => {
    writeRemindUntil(Date.now() + REMIND_MS)
    set({ view: 'closed', fail: null })
  },

  startDownload: async () => {
    const my = ++attempt
    // A K5 already checked this launch: straight to the confirm view.
    if (get().ready) {
      set({ view: 'confirm', note: null, waiting: false, fail: null })
      return
    }
    set({ view: 'download', progress: null, fail: null, note: null })
    const unlisten = await listen<K5Progress>(PROGRESS_EVENT, (e) => {
      if (attempt === my) set({ progress: e.payload })
    })
    try {
      const ready = await downloadK5()
      if (attempt !== my) return
      set({ ready, note: null, waiting: false })
      // Linux: nothing to confirm (nothing is served there).
      if (thisOs() === 'linux') await launchAndQuit(set)
      else set({ view: 'confirm' })
    } catch (e) {
      if (attempt !== my) return
      const fail = asK5Fail(e)
      if (fail.code === 'cancelled') set({ view: 'offer', fail: null, progress: null })
      else set({ fail })
    } finally {
      unlisten()
    }
  },

  cancelDownload: async () => {
    attempt += 1
    set({ view: 'offer', progress: null, fail: null })
    await cancelK5Download()
  },

  cancelConfirm: () => {
    // macOS's sheet may still be up: its answer is dropped (the arm then
    // ends unused at its 15 minutes; nothing was read).
    attempt += 1
    set({ view: 'offer', waiting: false, note: null })
  },

  confirm: async (hosts) => {
    const ready = get().ready
    if (!ready || get().waiting) return
    const my = ++attempt
    set({ waiting: true, note: null })
    try {
      await armHandover(ready.k5App)
    } catch {
      if (attempt !== my) return
      // local-auth-cancelled, local-auth-unavailable or any other refusal:
      // nothing was read, and the view stays (coordinator decision (c)).
      set({ waiting: false, note: 'not-confirmed' })
      return
    }
    if (attempt !== my) return
    if (thisOs() !== 'mac') {
      // Windows: the person confirmed; nothing is served there.
      try {
        await launchAndQuit(set)
      } catch {
        if (attempt === my) set({ waiting: false, view: 'confirm', note: 'move-failed' })
      }
      return
    }
    set({ waiting: false, view: 'move' })
    try {
      const counts = await sendAppSet(hosts)
      set({ moved: counts })
      await openK5()
      // Read the daemon's status until K5's helper acks or the arm ends.
      for (;;) {
        await sleep(STATUS_POLL_MS)
        if (attempt !== my) return
        const st = await handoverStatus()
        if (st.ack === 'stored') {
          set({ view: 'opening' })
          await quitApp()
          return
        }
        if (st.ack === 'refused' || st.ack === 'rolled-back' || !st.armed) {
          set({ view: 'confirm', note: 'move-failed' })
          return
        }
      }
    } catch {
      if (attempt !== my) return
      set({ view: 'confirm', note: 'move-failed' })
    }
  },

  loadPlatformFacts: async () => {
    const os = thisOs()
    let touchId = false
    if (os === 'mac') {
      try {
        touchId = await hasTouchId()
      } catch {
        touchId = false
      }
    }
    let cmd: string | null = null
    if (os === 'linux') {
      try {
        cmd = await packageCommand()
      } catch {
        cmd = null
      }
    }
    set({ authKind: authKindFor(os, touchId), packageCommand: cmd })
  },

  noteAutoOpened: () => set({ autoOpened: true }),
}))

/** Tests: back to the first state. */
export function __resetK5BridgeForTests(): void {
  attempt = 0
  useK5BridgeStore.setState({
    view: 'closed',
    progress: null,
    fail: null,
    ready: null,
    authKind: 'password',
    waiting: false,
    note: null,
    moved: null,
    packageCommand: null,
    withServer: true,
    autoOpened: false,
  })
}

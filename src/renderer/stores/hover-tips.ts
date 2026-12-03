// "Show hover tips" (Settings → General → This computer): on by default.
// Off, no element gets a `title` hover tip: each one goes through `tip()`
// (lib/tip.ts), which reads this store.
//
// A display preference of the person at this keyboard, like
// "Show a copy button beside links on hover": kept in this install's
// localStorage (`k2.showHoverTips`), never in the daemon's settings (those
// are shared by every user of a server). Other windows of this install
// follow it through the `storage` event. A blocked or broken store reads
// as on, the default.

import { create } from 'zustand'

export const LS_SHOW_HOVER_TIPS = 'k2.showHoverTips'

/** Only the stored string `'0'` means off; anything else (unset, garbage) is on. */
export function parseShowHoverTips(raw: string | null | undefined): boolean {
  return raw !== '0'
}

export function readShowHoverTips(): boolean {
  try {
    if (typeof localStorage === 'undefined') return true
    return parseShowHoverTips(localStorage.getItem(LS_SHOW_HOVER_TIPS))
  } catch {
    return true
  }
}

export function writeShowHoverTips(on: boolean): void {
  try {
    if (typeof localStorage === 'undefined') return
    if (on) localStorage.removeItem(LS_SHOW_HOVER_TIPS)
    else localStorage.setItem(LS_SHOW_HOVER_TIPS, '0')
  } catch {
    // Private mode / blocked storage: the in-memory value still holds this session.
  }
}

interface HoverTipsState {
  /** Show the hover tips. On by default. */
  shown: boolean
  setShown: (on: boolean) => void
}

export const useHoverTipsStore = create<HoverTipsState>((set) => ({
  shown: readShowHoverTips(),
  setShown: (on) => {
    writeShowHoverTips(on)
    set({ shown: on })
  },
}))

/**
 * Follow a change made in another window of this install. Returns the undo
 * (tests). The app's entry calls it once.
 */
export function followHoverTipsAcrossWindows(win: Window = window): () => void {
  const onStorage = (e: StorageEvent): void => {
    if (e.key !== LS_SHOW_HOVER_TIPS && e.key !== null) return
    const shown = readShowHoverTips()
    if (useHoverTipsStore.getState().shown !== shown) useHoverTipsStore.setState({ shown })
  }
  win.addEventListener('storage', onStorage)
  return () => win.removeEventListener('storage', onStorage)
}

// Kept pages: Projects, Tickets and Wiki stay mounted after their first
// visit, hidden with display:none, so coming back (or closing Settings over
// them) finds the board, the selection, the scroll and the graph as they
// were instead of building everything again.
//
// A kept page that is hidden must also go quiet: no polls, no clocks, no
// window key listeners, no terminal grids, no read marks. `KeptPageScope`
// says so to everything inside it, two ways:
// - PageLiveContext false: terminals park (the PTY survives on the daemon);
// - KeptPageHiddenContext true: anything else that polls, ticks or listens
//   on the window checks `useKeptPageHidden()`.
// Outside any kept page (Zen's Tickets view, a ticket's own window) the
// hidden flag is false, so those keep working as before.

import React, { createContext, useContext, useEffect, useRef, useState } from 'react'
import { PageLiveContext } from '@/contexts/TabVisibilityContext'
import { useSettingsStore } from '@/stores/settings'
import { useZenShown } from '@/lib/zen/zen-view'

export const KeptPageHiddenContext = createContext<boolean>(false)

/** True while the enclosing kept page is out of sight (another page is
 *  shown, Settings is open over it, or Zen covers the window). */
export function useKeptPageHidden(): boolean {
  return useContext(KeptPageHiddenContext)
}

export interface KeptPage {
  /** The page has been opened at least once: draw it from now on. */
  mounted: boolean
  /** On screen: its page is chosen and Settings isn't over it. */
  visible: boolean
  /** Visible and not under Zen: polls, clocks and terminals may run. */
  live: boolean
}

/** A kept page's state from "is my page chosen". Never mounts a page that
 *  was never opened (nothing extra at startup). */
export function useKeptPage(isOpen: boolean): KeptPage {
  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const zenShown = useZenShown()
  const [everOpened, setEverOpened] = useState(isOpen)
  // Latched during render (React's "adjust state while rendering"), so the
  // first open draws in the same commit instead of one effect later.
  if (isOpen && !everOpened) setEverOpened(true)
  const visible = isOpen && !settingsOpen
  return { mounted: everOpened || isOpen, visible, live: visible && !zenShown }
}

/** Close something that floats over a kept page (a menu, an expanded brief)
 *  when the page goes out of sight: it would otherwise stay on top of the
 *  next page or Settings, and keep its Esc listener. */
export function useCloseWhenPageHidden(open: boolean, close: () => void): void {
  const hidden = useKeptPageHidden()
  const closeRef = useRef(close)
  closeRef.current = close
  useEffect(() => {
    if (open && hidden) closeRef.current()
  }, [open, hidden])
}

/** Tells a kept page's subtree whether it is live (see the file comment). */
export function KeptPageScope({ live, children }: { live: boolean; children: React.ReactNode }): React.JSX.Element {
  return (
    <PageLiveContext.Provider value={live}>
      <KeptPageHiddenContext.Provider value={!live}>{children}</KeptPageHiddenContext.Provider>
    </PageLiveContext.Provider>
  )
}

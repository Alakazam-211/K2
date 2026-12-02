// The profile panel's search: ⌘F (Settings' own search key) or the
// magnifier in its nav. One search over both halves of Settings
// (settings-search-both): the panel's rows ("Your settings") and the
// window's server's cog rows (its name), for your role there.
//
// The palette (PanelSearchModal) is loaded the first time it opens, so the
// panel stays light. It opens over the panel as a dialog of its own: the
// panel stands back (panel-layers.ts) and Esc closes the palette first.

import { lazy, Suspense, useEffect, useState } from 'react'
import type { SettingEntry } from '../searchManifest'

const PanelSearchModal = lazy(() => import('./PanelSearchModal'))

export interface PanelSearch {
  open(): void
  node: React.ReactNode
}

/**
 * `blocked`: a dialog is open over the panel, so ⌘F is left to it.
 * `onPanelPick`: a panel result was chosen (the palette has closed).
 * `onLeave`: a cog result was chosen; close the panel before the cog opens.
 */
export function usePanelSearch(
  blocked: boolean,
  onPanelPick: (entry: SettingEntry) => void,
  onLeave: () => void,
): PanelSearch {
  const [shown, setShown] = useState(false)

  // ⌘F inside the panel opens its search, not the cog's under it.
  useEffect(() => {
    if (blocked || shown) return
    const onKey = (e: KeyboardEvent): void => {
      if (!(e.metaKey || e.ctrlKey) || e.key !== 'f') return
      e.preventDefault()
      e.stopImmediatePropagation()
      setShown(true)
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [blocked, shown])

  const node = shown ? (
    <Suspense fallback={null}>
      <PanelSearchModal
        onClose={() => setShown(false)}
        onPanelPick={(entry) => {
          setShown(false)
          onPanelPick(entry)
        }}
        onLeave={() => {
          setShown(false)
          onLeave()
        }}
      />
    </Suspense>
  ) : null

  return { open: () => setShown(true), node }
}

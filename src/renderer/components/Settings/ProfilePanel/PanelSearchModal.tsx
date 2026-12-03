// The profile panel's search palette (PanelSearch.tsx loads it): Settings'
// own palette over every entry this client has, as one search over both
// halves (settings-search-both). Above the panel, with the app's dialogs.
//
// - A panel result ("Your settings"): the panel moves to its page and row.
// - A cog result (the window's server's name): the panel closes and the
//   cog opens at its page and row.

import { useMemo, useRef } from 'react'
import { createPortal } from 'react-dom'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { useConnectHostStore } from '@/stores/connect-host'
import { zenAvailable } from '@/lib/zen/zen-platform'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { SettingsSearchModal } from '../SettingsSearchModal'
import type { SettingEntry } from '../searchManifest'
import { allSettingEntries } from '../Settings'
import { useCogRole } from '../settings-cog-role'
import { pickCogEntry, searchBoth } from '../settings-search-both'

/** Above the panel, with DialogFrame. */
const SEARCH_Z = 99999

export default function PanelSearchModal({
  onClose,
  onPanelPick,
  onLeave,
}: {
  onClose(): void
  onPanelPick(entry: SettingEntry): void
  /** A cog result: close the panel first. */
  onLeave(): void
}): React.JSX.Element {
  const all = useMemo(() => allSettingEntries(), [])
  const cog = useCogRole()
  const serverName = useConnectHostStore((s) => (s.activeHost === 'local' ? LOCAL_SCOPE_LABEL : s.activeHost.label))
  const entries = useMemo(() => searchBoth(all, { panelOn: true, cog, serverName }), [all, cog, serverName])
  // Over the whole window: the Browser tab's native page must not paint over it.
  const box = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: true, ref: box, fullscreen: true, kind: 'modal' })

  return createPortal(
    <div
      ref={box}
      role="dialog"
      aria-modal="true"
      aria-label="Search settings"
      data-testid="profile-panel-search"
      style={{ position: 'fixed', inset: 0, zIndex: SEARCH_Z }}
    >
      <SettingsSearchModal
        entries={entries}
        gardensPage={zenAvailable()}
        onClose={onClose}
        onPick={(entry) => {
          if (entry.panelPage) {
            onPanelPick(entry)
            return
          }
          onLeave()
          pickCogEntry(entry)
        }}
      />
    </div>,
    document.body,
  )
}

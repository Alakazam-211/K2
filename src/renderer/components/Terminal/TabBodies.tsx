// A column's tab bodies, retained (see Zed/VS Code): every open tab's tree
// stays mounted so scroll/cursor/focus state lives naturally on the DOM
// across tab switches. Only the shown body is visible; the rest are hidden
// via display:none, which keeps their state without paint cycles, and each
// is told whether it is visible (TabVisibilityContext), so focus, reading a
// Thread and the "done, unseen" mark follow what is on screen.
//
// The shown body is the active tab's, except while the Chat tab shows
// another session (Sessions in the Thread): then it is that session's own
// tab body, which also gets the swap context, and Chat's body is hidden like
// any other. Keys stay the tab ids, so swapping remounts nothing.

import { PaneLayout } from '@/components/PaneLayout/PaneLayout'
import { TabVisibilityContext } from '@/contexts/TabVisibilityContext'
import { SessionsSwapContext, type SessionsSwap } from '@/components/SessionsPane/sessionsSwap'
import type { Tab } from '@/stores/tabs-types'

export function TabBodies({
  tabs,
  bodyTabId,
  swappedTabId,
  isLoaded,
  swap,
}: {
  tabs: readonly Tab[]
  bodyTabId: string | null
  swappedTabId: string | null
  isLoaded: (tabId: string) => boolean
  swap: SessionsSwap | null
}): React.JSX.Element {
  return (
    <>
      {tabs.map((tab) => {
        const shown = tab.id === bodyTabId
        return (
          <TabVisibilityContext.Provider key={tab.id} value={shown}>
            <SessionsSwapContext.Provider value={tab.id === swappedTabId ? swap : null}>
              <div
                data-tab-id={tab.id}
                data-sessions-swapped={tab.id === swappedTabId ? '' : undefined}
                className="absolute inset-0"
                style={{ display: shown ? 'block' : 'none' }}
                aria-hidden={!shown}
              >
                {isLoaded(tab.id) ? <PaneLayout tabId={tab.id} /> : null}
              </div>
            </SessionsSwapContext.Provider>
          </TabVisibilityContext.Provider>
        )
      })}
    </>
  )
}

// A page over the workspace (Settings, Projects, Tickets, Wiki, the Org Chart,
// Mail, Zen) takes the cursor out of what it covers, and going back returns it:
// the same spot, caret and selection too.
//
// Settings and Zen hide the workspace, which drops focus; under the other pages
// it stays drawn, so App marks it `inert` there: no key, Tab or press reaches it.

import { useEffect } from 'react'
import { rememberFocus, type FocusReturn } from '@/lib/focus-return'
import { noteCursorGivenBack } from '@/lib/workspace-switch-focus'
import { inDialogOnTop, notePageOver } from '@/lib/dialog-keys'
import { isRoomPage, usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { useZenWindowStore } from '@/lib/zen/zen-window'
import { zenShownNow } from '@/lib/zen/zen-view'

let returnTo: FocusReturn | null = null

/** A page is over the workspace. */
export function pageOverRoom(): boolean {
  return useSettingsStore.getState().settingsOpen || !isRoomPage(usePageViewStore.getState().page) || zenShownNow()
}

/** Which one, null for none. */
function pageOver(): string | null {
  if (!pageOverRoom()) return null
  return useSettingsStore.getState().settingsOpen ? 'settings' : zenShownNow() ? 'zen' : usePageViewStore.getState().page
}

/** Remember the cursor as a page opens, before React draws it. */
export function watchCoveredRoom(): () => void {
  let covered = pageOverRoom()
  notePageOver(pageOver())
  const look = (): void => {
    const now = pageOverRoom()
    if (now && !covered) {
      returnTo = rememberFocus()
      // At once: a browser takes the cursor out of a hidden or inert field a moment later.
      returnTo?.element.blur()
    }
    covered = now
    notePageOver(pageOver())
  }
  const offs = [usePageViewStore.subscribe(look), useSettingsStore.subscribe(look), useZenWindowStore.subscribe(look)]
  return () => offs.forEach((off) => off())
}

/** App's hook: `covered` is `pageOverRoom()` as App renders it. */
export function useCoveredRoomFocus(covered: boolean): void {
  useEffect(() => watchCoveredRoom(), [])
  useEffect(() => {
    const to = returnTo
    // A dialog that is still on top of the page keeps its cursor.
    if (covered && !(to && inDialogOnTop(to.element))) return
    returnTo = null
    // Not into a chat the page has since switched away from, kept alive off the window.
    if (to && !to.element.closest('[data-pinned-chat-hidden-host]') && to.restore()) noteCursorGivenBack(to.element)
  }, [covered])
}

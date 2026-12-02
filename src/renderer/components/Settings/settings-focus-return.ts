// Closing the Settings cog (Esc, its close button) puts focus back where the
// person was when it opened, caret and selection too: usually the message
// box they were typing in (focus-return.ts, as the profile panel does).
//
// Settings hides the page under it (display: none), which drops focus, so
// the focus is read as the store opens Settings, before React draws it, and
// put back after the page under it shows again. With the profile panel's
// switch off ('0'), Settings closes exactly as before.

import { useEffect } from 'react'
import { rememberFocus, type FocusReturn } from '@/lib/focus-return'
import { useSettingsStore } from '@/stores/settings'
import { profilePanelOn } from './ProfilePanel/profile-panel-flag'

let returnTo: FocusReturn | null = null

/** Remember the focus each time Settings opens. Returns the unsubscribe. */
export function watchSettingsFocus(): () => void {
  return useSettingsStore.subscribe((s, prev) => {
    if (s.settingsOpen && !prev.settingsOpen) returnTo = profilePanelOn() ? rememberFocus() : null
  })
}

/** Put the remembered focus back (once). False: nothing to put back. */
export function returnSettingsFocus(): boolean {
  const to = returnTo
  returnTo = null
  return to?.restore() ?? false
}

/** App's hook: `open` is the store's `settingsOpen`, as App renders it. */
export function useSettingsFocusReturn(open: boolean): void {
  useEffect(() => watchSettingsFocus(), [])
  useEffect(() => {
    if (!open) returnSettingsFocus()
  }, [open])
}

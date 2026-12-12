// The flip toast's link: open this workspace's Settings (Agent → Workspace)
// on the "Sessions in the Thread" switch and pulse it (same as the Settings search
// jump).

import { useSettingsStore } from '@/stores/settings'
import { SESSIONS_IN_THREAD_SETTINGS_ID } from '@/lib/sessions-in-thread-setting'

export function openSessionsInThreadSetting(projectId: string): void {
  useSettingsStore.getState().openSettings('projects', projectId, 'agent')
  // Two frames: the section mounts and lays out before the row is found.
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      const el = document.querySelector<HTMLElement>(`[data-settings-id="${SESSIONS_IN_THREAD_SETTINGS_ID}"]`)
      if (!el) return
      el.scrollIntoView({ behavior: 'smooth', block: 'center' })
      el.classList.add('settings-search-pulse')
      window.setTimeout(() => el.classList.remove('settings-search-pulse'), 1500)
    })
  })
}

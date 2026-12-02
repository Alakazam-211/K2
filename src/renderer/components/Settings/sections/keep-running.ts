// "Keep server running when the window is closed" (`keepDaemonOnQuit`) is
// read only by this computer's app, at quit. With the Settings split's switch
// on (`k2.settings.profilePanel`), its row always reads and writes this
// computer's own server, `scopeForHost('local')`, through the same settings
// routes as before, from the profile panel's device page or from the cog's
// General → Advanced tab (shown there only while the window is on this
// computer). No other server is ever written. Off, or on the web client
// (no local server), the row is exactly as before: the window's server.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { scopeForHost } from '@/kessel/server-scope'
import { webFeatures } from '@/web/features'
import type { AppSettingsResponse } from '@shared/types'

export interface SettingsIo {
  get: () => Promise<AppSettingsResponse>
  update: (updates: Record<string, unknown>) => Promise<unknown>
}

/** The settings routes on this computer's own server, whatever the window shows. */
export const LOCAL_SETTINGS_IO: SettingsIo = {
  get: () => daemonCliGet<AppSettingsResponse>(scopeForHost('local'), 'settings/get'),
  update: (updates) => daemonCliPost(scopeForHost('local'), 'settings/update', updates),
}

/** Whether the row goes to this computer's own server (the switch on, on desktop). */
export function keepRunningOnLocal(panelOn: boolean): boolean {
  return panelOn && webFeatures.localDaemon
}

/** Whether the cog's Advanced tab shows the row: always as before, but with
 *  the row on this computer's server, only while the window is there too. */
export function keepRunningInCog(panelOn: boolean, windowIsLocal: boolean): boolean {
  return !keepRunningOnLocal(panelOn) || windowIsLocal
}

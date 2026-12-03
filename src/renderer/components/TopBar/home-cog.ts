// The Settings cog in Home. Home is you across your servers, so its cog means
// this computer's own server. Pressing it opens that server's Settings (the
// cog's Settings, not the profile panel), and the bar follows to Server
// because Settings is a Server page:
//   - already on this computer's server: Settings opens at once;
//   - on another server: the window switches to this computer's server the
//     way the server picker does, then Settings opens once it is connected
//     (the same pending step the profile panel's server rows use).
// The Home | Server bar never shows on the web client (no server on that
// computer). If this is ever called there, it opens this server's Settings.

import { useConnectHostStore } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { isWebClient } from '@/lib/is-web'
import { switchServerThen } from '@/components/Settings/ProfilePanel/server-switch-intent'
import { goToSpot } from './nav-swap'

export function openThisComputersSettings(): void {
  if (isWebClient() || useConnectHostStore.getState().activeHost === 'local') {
    goToSpot('settings')
    return
  }
  switchServerThen('local', useSettingsStore.getState().activeSection)
}

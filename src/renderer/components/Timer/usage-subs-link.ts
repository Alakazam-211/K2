// The Usage popover's footer under the Home | Server bar (switch off by
// default): "Open Subs / Tokens on <server>", for the server whose numbers
// the popover shows. It closes the popover (the caller), lands in Server mode
// on that server (switching the window when it's a followed room's server),
// and opens Settings → Language Models → Subs / Tokens there.

import { useConnectHostStore } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { useNavModeStore } from '@/stores/nav-mode'
import { LOCAL_HOME_HOST, savedHostForKey } from '@/lib/host-key'
import type { TopBarTarget } from '@/components/TopBar/top-bar-scope'

/** The Settings section: Language Models → Subs / Tokens (settingsNav). */
export const SUBS_TOKENS_SECTION = 'llm-tokens'

export function subsTokensLinkLabel(serverName: string): string {
  return `Open Subs / Tokens on ${serverName}`
}

export function openSubsTokensOn(target: Pick<TopBarTarget, 'room' | 'key' | 'isWindowServer'>): void {
  // Settings is one server's: Server mode.
  useNavModeStore.getState().setMode('server')
  if (target.room && !target.isWindowServer) {
    const store = useConnectHostStore.getState()
    const host = target.key === LOCAL_HOME_HOST ? 'local' : savedHostForKey(store.hosts, target.key)
    // pickHost switches at once, or asks for a sign-in first.
    if (host) store.pickHost(host)
  }
  useSettingsStore.getState().openSettings(SUBS_TOKENS_SECTION)
}

// "Your profile on <another server>" and another server's App Approvals,
// from the profile panel: the window switches to that server the way the
// server picker does (`pickHost`: straight there with a session, else its
// sign-in), then opens that server's Settings at the page. `openSettings`
// routes it (settings-open-router.ts): Your profile opens the profile
// panel's Profile page there, App Approvals the cog.
//
// A small pending intent carries the page across the switch. It is set only
// by the person's click, just before the switch; once the window is
// connected to that server it is read, cleared, and the cog opens. It lasts
// about 30 seconds: a switch that takes longer (a sign-in left open) opens
// nothing, and nothing ever switches servers on its own.

import { useConnectHostStore, type ActiveHost, type ConnectHost } from '@/stores/connect-host'
import { useSettingsStore, type SettingsSection } from '@/stores/settings'

export const INTENT_TTL_MS = 30_000

interface Intent {
  /** `local`, or the saved host's id. */
  hostKey: string
  section: SettingsSection
  at: number
}

let pending: Intent | null = null
let stopWatching: (() => void) | null = null

function keyOf(host: ActiveHost): string {
  return host === 'local' ? 'local' : host.id
}

function clear(): void {
  pending = null
  stopWatching?.()
  stopWatching = null
}

/** The page waiting for `hostKey`, cleared as it is read. Null when there is
 *  none, it is for another server, or it has expired (then it is dropped). */
export function takeServerIntent(hostKey: string, now: number = Date.now()): SettingsSection | null {
  const intent = pending
  if (!intent) return null
  if (now - intent.at > INTENT_TTL_MS) {
    clear()
    return null
  }
  if (intent.hostKey !== hostKey) return null
  clear()
  return intent.section
}

/** Opens the cog at the waiting page once the window is connected to its
 *  server. */
function check(): void {
  const { activeHost, connectionStatus } = useConnectHostStore.getState()
  if (connectionStatus !== 'connected') return
  const section = takeServerIntent(keyOf(activeHost))
  if (section) useSettingsStore.getState().openSettings(section)
}

/** The person picked a row for another server: switch the window to it the
 *  server picker's way, then open its Settings at `section`. */
export function switchServerThen(host: 'local' | ConnectHost, section: SettingsSection): void {
  clear()
  const intent: Intent = { hostKey: keyOf(host), section, at: Date.now() }
  pending = intent
  const unsubscribe = useConnectHostStore.subscribe(check)
  // Nothing left listening once it has expired.
  const timer = setTimeout(() => {
    if (pending === intent) clear()
  }, INTENT_TTL_MS + 1000)
  stopWatching = () => {
    unsubscribe()
    clearTimeout(timer)
  }
  useConnectHostStore.getState().pickHost(host)
}

/** For tests: what is waiting. */
export function pendingServerIntent(): Readonly<Intent> | null {
  return pending
}

/** For tests: forget it. */
export function resetServerIntent(): void {
  clear()
}

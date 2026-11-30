// After a hire (a template hire, Kessel's setup), 0.46.20: the daemon makes
// the new agent with its switches OFF, because a hire request is no proof
// the person is here (the Steward's ruling). Its answer names them
// (`notice`, `turnOn`) and carries the one request that turns them on
// together with one confirm (`turnOnRequest`: POST /cli/agent-access/set
// {workspace, toggles, value: true}). The sheet sends it right after the
// hire; `daemonCliPost` asks the person to confirm once (the app's confirm
// sheet) and sends it again. If the person cancels, or a switch stays off,
// a toast says which switches to turn on and where. The desktop-only set is
// never in that request: the toast names those too.

import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { useToastStore, type ToastType } from '@/stores/toast'

/** The route a hire's `turnOnRequest` may name: nothing else is sent. */
export const TURN_ON_ROUTE = '/cli/agent-access/set'

export interface HireTurnOnSwitch {
  toggle: string
  core?: string | null
  /** The switch's words in Settings. */
  setting: string
  /** Turned on by itself at the desktop, never with others. */
  desktopOnly: boolean
}

export interface HireTurnOn {
  notice?: string
  turnOn?: HireTurnOnSwitch[]
  turnOnRequest?: { route: string; body: { workspace: string; toggles: string[]; value: true } }
}

/** What happened: nothing was left off (`none`), every switch is on
 *  (`on`), some stayed off (`partly`), or none went on (`left`). */
export type TurnOnOutcome = 'none' | 'on' | 'partly' | 'left'

type Notify = (message: string, type: ToastType) => void

const toast: Notify = (message, type) => useToastStore.getState().addToast(message, type, 12000)

function alone(made: HireTurnOn): string[] {
  return (made.turnOn ?? []).filter((s) => s.desktopOnly).map((s) => s.setting)
}

/** Send a hire's `turnOnRequest` (one confirm), then say what stayed off. */
export async function turnOnAfterHire(scope: ServerScope, made: HireTurnOn, notify: Notify = toast): Promise<TurnOnOutcome> {
  const req = made.turnOnRequest
  const desktop = alone(made)
  const desktopLine = desktop.length > 0 ? ` Turn each of these on by itself at the desktop: ${desktop.join(', ')}.` : ''
  const raw: unknown = req?.body?.toggles
  const toggles = Array.isArray(raw) ? raw.filter((t): t is string => typeof t === 'string' && t !== '') : []
  if (!req || req.route !== TURN_ON_ROUTE || toggles.length === 0) {
    if (made.notice) notify(made.notice, 'info')
    return made.notice ? 'left' : 'none'
  }
  let results: Array<{ toggle: string; setting?: string; ok: boolean }>
  try {
    const r = await daemonCliPost<{ results?: unknown }>(scope, 'agent-access/set', {
      workspace: req.body.workspace,
      toggles,
      value: true,
    })
    results = Array.isArray(r?.results) ? (r.results as typeof results) : []
  } catch {
    if (made.notice) notify(made.notice, 'warning')
    return 'left'
  }
  const off = results.filter((x) => x && x.ok !== true).map((x) => x.setting || x.toggle)
  if (off.length > 0) {
    notify(`These switches stayed off: ${off.join(', ')}. Turn them on in Settings → Agents → ${req.body.workspace} → Permissions.${desktopLine}`, 'warning')
    return 'partly'
  }
  if (desktopLine) notify(desktopLine.trim(), 'info')
  return 'on'
}

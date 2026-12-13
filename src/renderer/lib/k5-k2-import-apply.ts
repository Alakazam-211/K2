/**
 * K5's first launch after the switch from K2 (handover PRD §8, 4.5;
 * checklist C8/C9): the server list from K5's import record joins the
 * address book, once per server.
 *
 * The record is read by the app's `k5_import_record` command, which finds
 * it through the resolved home: before the home move it is in
 * `~/.k2/app-state/k2-handover.json` (it moves with the home), after it in
 * `~/.k5/app-state/…`. This module never names a home itself.
 *
 * Only a K5 build runs it (`BRAND_ID === 'k5'`); every other build's
 * command answers "not in this build" and nothing is added. Entries
 * already saved under the same id are left as they are
 * ({@link hostsFromImport}), so calling it at every start is safe.
 */
import { invoke } from '@tauri-apps/api/core'

import { BRAND_ID, PRODUCT_NAME, SUPPORT_EMAIL } from './brand'
import { hostsFromImport, type ImportedServer } from './k5-k2-import'
import type { ConnectHost } from '../stores/connect-host'
import type { FailedSwitch } from './k5-first/notes'

/** This build takes over from K2 (brand k5): the import, the home wait,
 *  the unfinished-switch check and the old app's trash run only here. */
export const TAKES_OVER: boolean = BRAND_ID === 'k5'

/** What `k5_import_record` answers: the record, or `{ none: facts }`. */
export interface ImportRecordReply {
  none?: unknown
  result?: string
  servers?: { list?: ImportedServer[] }
  /** K2's old copies couldn't be removed: why, in plain words (the
   *  cleanup runs by itself, and says so when it couldn't). */
  copiesNotice?: string
}

/**
 * The entries a record adds to `existing`. Only a record of a handover
 * that came over (`received`, or `stored` after K5's commit); a `failed`
 * one, or none, adds nothing.
 */
export function importedHosts(rec: ImportRecordReply | null | undefined, existing: Pick<ConnectHost, 'id'>[]): ConnectHost[] {
  if (!rec || rec.none !== undefined) return []
  if (rec.result !== 'received' && rec.result !== 'stored') return []
  return hostsFromImport(rec.servers?.list ?? [], existing)
}

/**
 * Read the record and add its servers. Returns how many were added.
 * `deps` is the address book (tests pass their own).
 */
export async function applyK2Import(deps?: {
  read?: () => Promise<ImportRecordReply>
  hosts: () => ConnectHost[]
  add: (h: ConnectHost) => boolean
  loaded?: () => Promise<void>
  brand?: string
  /** Shows the copies notice (the app's toast by default). */
  notify?: (message: string) => void
}): Promise<number> {
  const brand = deps?.brand ?? BRAND_ID
  if (brand !== 'k5') return 0
  const store = deps ?? (await defaultStore())
  if (store.loaded) await store.loaded()
  const read = store.read ?? (() => invoke<ImportRecordReply>('k5_import_record'))
  const rec = await read()
  const add = importedHosts(rec, store.hosts())
  let n = 0
  for (const h of add) if (store.add(h)) n++
  if (rec?.copiesNotice) (store.notify ?? defaultNotify)(rec.copiesNotice)
  return n
}

function defaultNotify(message: string): void {
  void import('../stores/toast').then((m) => m.useToastStore.getState().addToast(message, 'warning', 12000))
}

/** `k5_takeover_start`'s answer (`outcome`: done, nothing, already,
 *  refused, rolled-back, rollback-incomplete). */
export interface TakeoverAnswer {
  outcome: string
  /** For the log; the screen only picks a fixed line by it (K.11). */
  detail: string
  /** The K2 version a switch needs (the k2-too-old line). */
  k2Bridge?: string
}

/**
 * Start the takeover (the Linux AppImage's click, E2; on a Mac, once K2
 * has armed the handover and opened K5), and answer its outcome as it
 * came. Nothing else is awaited: the first screen calls this, then starts
 * the app again, and it runs without ConnectionGate, so the address book
 * is never loaded there (`connectHostsLoaded` never resolves; 0.47.3, the
 * screen stayed on "Switching from K2…" after a finished switch). The
 * servers that came over join at the next start ({@link applyK2Import} in
 * App, once ConnectionGate loaded the address book).
 *
 * "Confirm the switch" is the one prompt: on Linux it is
 * the person's login password, which the screen asks for and passes here
 * (checked once by the system, never stored, never the vault password);
 * a Mac's prompt was K2's (Touch ID or the login password), so a Mac
 * passes nothing.
 */
export async function startK2Takeover(password?: string): Promise<TakeoverAnswer> {
  return invoke<TakeoverAnswer>('k5_takeover_start', { password: password ?? null })
}

/** `k5_takeover_status`: whether the takeover's progress record says it
 *  finished (`started`: a record is there at all). */
export interface TakeoverStatus {
  finished: boolean
  started: boolean
  /** This version finished a switch on this computer: when it began (unix
   *  seconds, which names that switch). Null after a normal update, a new
   *  install or Start fresh. */
  switchedAt?: number | null
}

/** The first screen's watchdog: has the switch finished? (The same record
 *  the takeover writes, read only.) */
export function takeoverStatus(): Promise<TakeoverStatus> {
  return invoke<TakeoverStatus>('k5_takeover_status')
}

/**
 * K5 beside an idle K2 home before the person chose (ruling (a)): the
 * first screen shows, with exactly two actions. Until then the app writes
 * nothing to any home and starts no daemon.
 */
export function homeWaiting(): Promise<boolean> {
  if (!TAKES_OVER) return Promise.resolve(false)
  return invoke<boolean>('k5_home_waiting')
}

/** What the window says when the switch didn't finish at this launch (the
 *  app holds its home and starts nothing), K.11's `k11-unfinished` in one
 *  line: this app is named by the build's PRODUCT_NAME (K2's answer 5).
 *  The first screen shows it as a title, its line and Restart. True
 *  because the launch's recovery (finish, or undo) runs at every launch
 *  and the hold is this process's only (switch_0475_tests); nothing is
 *  deleted before a switch has finished (k5-first/words.ts, unfinishedSafe).
 *  Only the brand that takes over builds it, by the same build-time flag
 *  k5-first/entry.ts uses for its screen (vite.config.ts defines it; the
 *  minifier folds it): a partner build has no switch, and its bundle never
 *  names K2. */
export const SWITCH_UNFINISHED_TEXT: string = import.meta.env.VITE_K2_BRIDGE_RECEIVE === '1' && TAKES_OVER
  ? `The switch from K2 isn’t finished. Each time ${PRODUCT_NAME} opens, it tries again to finish it or put K2 back. Nothing of yours was deleted. If it stops here again, tell us what happened: write to ${SUPPORT_EMAIL}.`
  : ''

/**
 * The switch to K5 didn't finish at this launch (its recovery was refused
 * or incomplete, or a switch is still pending): the app writes nothing
 * and starts no daemon, and the window shows only
 * {@link SWITCH_UNFINISHED_TEXT}. The next launch recovers again. Never
 * throws: a build without the command answers false (the hold itself is
 * the app's, not this window's).
 */
export async function switchUnfinished(): Promise<boolean> {
  if (!TAKES_OVER) return false
  try {
    return await invoke<boolean>('k5_switch_unfinished')
  } catch {
    return false
  }
}

/** The first screen's two buttons: `fresh` starts K5 on its own home (the
 *  app restarts); `switch` opens K2's own switch. */
export function chooseHome(choice: 'fresh' | 'switch'): Promise<void> {
  return invoke<void>('k5_home_choose', { choice })
}

/** The "Confirm the switch in K2" wait (poll every few seconds). `armed`:
 *  call {@link startK2Takeover}; `failed`: K2 refused, with `code` and
 *  `item` (K2's `reason` as K5 classified it: the screen's words are keyed
 *  by `code`, never by the raw `reason`); `cancelled`, `expired`,
 *  `k2-closed`, `timed-out`: back to the choice screen. */
export interface SwitchWait {
  state: 'waiting' | 'armed' | 'cancelled' | 'failed' | 'expired' | 'k2-closed' | 'timed-out'
  detail?: string
  /** K2's raw serve code: for the log, never shown. */
  reason?: string
  code?: string
  item?: string | null
}

/** `since`: unix seconds when "Switch from K2" was pressed. */
export function switchWait(since: number): Promise<SwitchWait> {
  return invoke<SwitchWait>('k5_switch_wait', { since: Math.floor(since) })
}

/** `k5_switch_waiting_for_k2`: the running switch waits for K2 to hand over
 *  its servers and sign-ins. Never throws: no answer is no wait. */
export async function switchWaitingForK2(): Promise<boolean> {
  try {
    return (await invoke<boolean>('k5_switch_waiting_for_k2')) === true
  } catch {
    return false
  }
}

/** The last switch that didn't finish (its failed import record, in K5's
 *  journal folder), for the first screen when it opens: `null` when none
 *  (K.11, K2's answer 2). */
export function switchFailed(): Promise<FailedSwitch | null> {
  return invoke<FailedSwitch | null>('k5_switch_failed')
}

async function defaultStore(): Promise<NonNullable<Parameters<typeof applyK2Import>[0]>> {
  const m = await import('../stores/connect-host')
  return {
    hosts: () => m.useConnectHostStore.getState().hosts,
    add: (h) => m.useConnectHostStore.getState().addHost(h),
    loaded: () => m.connectHostsLoaded(),
  }
}

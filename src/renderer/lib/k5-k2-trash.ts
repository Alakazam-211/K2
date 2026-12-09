/**
 * K5 on a Mac, at every app start after the switch from K2 (PRD 6.9 step
 * 15): K2.app goes to the Trash once K5's daemon removed K2's copies.
 *
 * The app's `k5_takeover_trash` command does it, behind
 * `takeover::entry::trash_when_retired`'s gate (the switch finished, K2.app
 * not trashed yet, the import record's `k2Copies` is `removed`, no other
 * account uses K2, K2 isn't running). It answers `null` when nothing is
 * due, the outcome line when it acted, and an error when it's due but
 * can't yet. 0.47.3 field finding: nothing ever called it, so K2.app
 * stayed after a finished switch.
 *
 * At the first start after the switch, K5's daemon removes K2's copies on
 * its own thread a little after start (`k5_after_commit`), so the first
 * call can find `k2Copies` still `pending`: then it reads the import
 * record every {@link TRASH_RETRY_MS} until the copies are no longer
 * pending, and asks once more when they are `removed`. Never earlier: the
 * gate is the command's, never this module's.
 */
import { invoke as tauriInvoke } from '@tauri-apps/api/core'

import { TAKES_OVER } from './k5-k2-import-apply'
import { isMacPlatform } from './desktop-chrome'

/** How often the record is read again while K2's copies are pending. */
export const TRASH_RETRY_MS = 15_000
/** How many reads before giving up for this start (the next start asks again). */
export const TRASH_RETRIES = 8

interface Deps {
  invoke: <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>
  sleep: (ms: number) => Promise<void>
  log: (line: string) => void
  warn: (line: string) => void
  /** A K5 build on a Mac (the only one with something to trash). */
  on: boolean
}

function defaults(): Deps {
  return {
    invoke: (cmd, args) => tauriInvoke(cmd, args),
    sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
    log: (line) => console.info(line),
    warn: (line) => console.warn(line),
    on: TAKES_OVER && isMacPlatform(),
  }
}

const PREFIX = '[k5] the old app to the Trash:'

function why(e: unknown): string {
  if (typeof e === 'string') return e
  if (e instanceof Error) return e.message
  return String(e)
}

/** The import record's `k2Copies` (`pending`, `removed`, `kept`, `left`),
 *  or null when there's no record or it can't be read. */
async function copies(d: Deps): Promise<string | null> {
  try {
    const rec = await d.invoke<{ k2Copies?: unknown } | null>('k5_import_record')
    return rec && typeof rec.k2Copies === 'string' ? rec.k2Copies : null
  } catch {
    return null
  }
}

/**
 * Ask once (and, while K2's copies are pending, again once they're
 * removed). Logs one line when it acted or couldn't; nothing when nothing
 * was due. Resolves to the outcome line, `null` (nothing due), or the
 * reason it stays. Never throws.
 */
export async function trashK2WhenRetired(over?: Partial<Deps>): Promise<string | null> {
  const d = { ...defaults(), ...over }
  if (!d.on) return null
  const ask = async (): Promise<{ done: string | null } | { error: string }> => {
    try {
      return { done: await d.invoke<string | null>('k5_takeover_trash') }
    } catch (e) {
      return { error: why(e) }
    }
  }
  let r = await ask()
  if ('error' in r) {
    // Due, but not yet: wait while K5's daemon is still removing K2's
    // copies; anything else stays as it is until the next start.
    for (let i = 0; i < TRASH_RETRIES && (await copies(d)) === 'pending'; i++) await d.sleep(TRASH_RETRY_MS)
    if ((await copies(d)) === 'removed') r = await ask()
  }
  if ('error' in r) {
    d.warn(`${PREFIX} not now: ${r.error}`)
    return r.error
  }
  if (r.done) d.log(`${PREFIX} ${r.done}`)
  return r.done
}

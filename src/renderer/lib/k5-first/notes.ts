/**
 * Which Callout K5's first screen shows when a switch comes back to the
 * choice (K.11.2), from what the wait, the takeover or the last failed
 * switch's record said. Pure: the screen renders what these answer.
 *
 * The rule throughout: K2's raw serve code and the engine's text never
 * reach the screen. K2's code is classified in Rust (`code`, `item`), and
 * the takeover's detail only picks one of a fixed set of lines.
 */
import { PRODUCT_NAME } from '@/lib/brand'
import { F, STOPPED_CLAUSES, updateK2First } from './words'

export interface Note {
  tone: 'info' | 'warn'
  text: string
  /** `k2-too-old`: K2 must be updated before a switch can work (the
   *  screen quietens Switch from K2 while this note shows). */
  k2TooOld?: true
}

/** The k2-too-old note: the update leads. */
function tooOldNote(version: string): Note {
  return { tone: 'warn', text: updateK2First(version), k2TooOld: true }
}

/** `k11-k2-stopped`: "The switch stopped: <clause>", or "The switch
 *  stopped in K2." for a reason with no clause (or none). */
export function stoppedNote(code: string | null | undefined): Note {
  const clause = code ? STOPPED_CLAUSES[code] : undefined
  return { tone: 'warn', text: clause ? `${F.stoppedPrefix}${clause}` : F.stoppedPlain }
}

/** What the wait answered when it ended without an arm. `code`: K2's
 *  reason as K5 classified it (`failed` only); `reason`, K2's raw code, is
 *  never read here. */
export function waitNote(st: { state: string; code?: string | null }): Note | null {
  switch (st.state) {
    case 'cancelled':
      return { tone: 'info', text: F.cancelled }
    case 'timed-out':
      return { tone: 'info', text: F.timedOut }
    case 'k2-closed':
      return { tone: 'info', text: F.k2Closed }
    case 'expired':
      return { tone: 'info', text: F.expired }
    case 'failed':
      return stoppedNote(st.code)
    default:
      return null
  }
}

/** `k11-refused`'s line for the takeover's detail (or the text the call
 *  threw): a few known refusals get their own line, anything else the
 *  generic one. The text itself is never shown, except K5's own "Get the
 *  latest …" sentence without its parenthesis. */
export function refusedNote(detail: string | null | undefined, k2Bridge?: string | null): Note {
  const d = (detail ?? '').trim()
  if (d.includes('temporary place') || d.includes('translocated')) return { tone: 'warn', text: F.moveToApplications }
  const latest = `Get the latest ${PRODUCT_NAME} from `
  const end = d.indexOf('try again.')
  if (d.startsWith(latest) && end > 0) return { tone: 'warn', text: d.slice(0, end + 'try again.'.length) }
  if (d.startsWith('k2-too-old') && k2Bridge) return tooOldNote(k2Bridge)
  return { tone: 'warn', text: F.refused }
}

/** The two ways K5's wait for K2's handover ends (Rust's `handover_hooks`
 *  codes; the failed record's are the same): each says what to do next. */
const HANDOVER_NOTES: Readonly<Record<string, string>> = {
  'k2-not-handed-over': F.notHandedOver,
  'k2-closed-handing-over': F.closedHandingOver,
}

/** The takeover's answer as it came, for the outcomes that go back to the
 *  choice (`done`, `already` restart; `rollback-incomplete` is
 *  `k11-unfinished`, not a note). */
export function takeoverNote(a: { outcome: string; detail?: string; k2Bridge?: string | null }): Note {
  if (a.outcome === 'rolled-back') {
    const code = /^receive-handover: ([a-z0-9-]+)/.exec(a.detail ?? '')?.[1] ?? ''
    return { tone: 'warn', text: HANDOVER_NOTES[code] ?? F.undone }
  }
  // The arm went between the poll and the start: as k11-cancelled.
  if (a.outcome === 'nothing') return { tone: 'info', text: F.expired }
  return refusedNote(a.detail, a.k2Bridge)
}

/** `k5_switch_failed`: the last switch that didn't finish, as the first
 *  screen reads it when it opens. */
export interface FailedSwitch {
  code: string
  item?: string | null
  fromK2: boolean
  rollbackIncomplete: boolean
  at?: number
  k2Bridge?: string | null
}

/** The Callout for the last failed switch, when the screen opens. */
export function failedRecordNote(rec: FailedSwitch | null | undefined): Note | null {
  if (!rec || typeof rec.code !== 'string') return null
  if (rec.fromK2) return stoppedNote(rec.code)
  if (!rec.rollbackIncomplete && HANDOVER_NOTES[rec.code]) return { tone: 'warn', text: HANDOVER_NOTES[rec.code] }
  if (rec.rollbackIncomplete || rec.code === 'undone' || rec.code === 'k2-restored' || rec.code === 'moved-home-rollback') {
    return { tone: 'warn', text: F.undone }
  }
  if (rec.code === 'k2-too-old' && rec.k2Bridge) return tooOldNote(rec.k2Bridge)
  return { tone: 'warn', text: F.refused }
}

/** Linux's confirm answers (Rust's ASK_LOGIN_PASSWORD and NOT_CONFIRMED):
 *  the password screen asks again with that line. Anything else the call
 *  throws is a refusal. */
export function isPasswordAnswer(text: string): boolean {
  return text === F.notDone || text.startsWith('Confirm the switch with your login password')
}

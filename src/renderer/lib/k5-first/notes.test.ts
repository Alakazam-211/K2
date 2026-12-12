// K.11's Callouts on K5's first screen: which line each return gets, and
// the rule that K2's raw code and the engine's text never reach the screen.
import { describe, expect, it } from 'vitest'
import { PRODUCT_NAME } from '@/lib/brand'
import { F, STOPPED_CLAUSES, updateK2First } from './words'
import { failedRecordNote, isPasswordAnswer, refusedNote, stoppedNote, takeoverNote, waitNote } from './notes'

describe('k11-k2-stopped: K2\'s reason by its classified code, never the raw code', () => {
  const table: [string, string][] = [
    ['k5-not-genuine', `The switch stopped: K2 couldn’t confirm that this copy of ${PRODUCT_NAME} is genuine.`],
    ['k5-too-old', `The switch stopped: this copy of ${PRODUCT_NAME} is older than K2 accepts.`],
    ['keychain-would-prompt', 'The switch stopped: this Mac would have asked for your password to read the vault key.'],
    ['keychain-error', 'The switch stopped: this Mac’s keychain returned an error.'],
    ['k2-not-waiting', `The switch stopped: K2 had stopped waiting for ${PRODUCT_NAME}.`],
  ]

  it.each(table)('%s', (code, text) => {
    expect(stoppedNote(code)).toEqual({ tone: 'warn', text })
    expect(waitNote({ state: 'failed', code })).toEqual({ tone: 'warn', text })
  })

  it('every clause in the table is one K.11 names', () => {
    expect(Object.keys(STOPPED_CLAUSES).sort()).toEqual(table.map(([c]) => c).sort())
  })

  it('anything else, or no code, is "The switch stopped in K2." with no colon', () => {
    for (const code of ['unexpected', 'k2-too-old', '', undefined, null]) {
      expect(stoppedNote(code)).toEqual({ tone: 'warn', text: 'The switch stopped in K2.' })
    }
  })

  it('the wait\'s raw reason is never read: only its code picks the words', () => {
    for (const reason of ['peer-check:flags', 'memory', 'k5-too-old', 'no-app-set']) {
      const n = waitNote({ state: 'failed', code: 'unexpected', reason } as { state: string; code: string })
      expect(n?.text).toBe('The switch stopped in K2.')
      expect(n?.text).not.toContain(reason)
    }
  })
})

describe('the wait\'s other returns (k11-cancelled, k11-timed-out, K2 closed, expired)', () => {
  it('info Callouts with K.11\'s lines', () => {
    expect(waitNote({ state: 'cancelled' })).toEqual({ tone: 'info', text: 'The switch was cancelled in K2.' })
    expect(waitNote({ state: 'timed-out' })).toEqual({ tone: 'info', text: 'The switch didn’t start in K2 within 10 minutes.' })
    expect(waitNote({ state: 'k2-closed' })).toEqual({ tone: 'info', text: 'K2 was closed before the switch started.' })
    expect(waitNote({ state: 'expired' })).toEqual({ tone: 'info', text: `K2 stopped waiting for ${PRODUCT_NAME}.` })
    expect(waitNote({ state: 'waiting' })).toBe(null)
  })
})

describe('k11-refused and k11-undone: the takeover\'s answer picks a fixed line', () => {
  it('rolled-back: k11-undone', () => {
    expect(takeoverNote({ outcome: 'rolled-back', detail: 'receive-handover: k2-refused:peer-check:flags' })).toEqual({
      tone: 'warn',
      text: `The switch didn’t finish, so ${PRODUCT_NAME} put K2 back as it was.`,
    })
  })

  it('the wait for K2 ended: what to do next, never the engine\'s text', () => {
    expect(takeoverNote({ outcome: 'rolled-back', detail: "receive-handover: k2-not-handed-over: K2's app hadn't handed over after 180 seconds" })).toEqual({ tone: 'warn', text: F.notHandedOver })
    expect(takeoverNote({ outcome: 'rolled-back', detail: 'receive-handover: k2-closed-handing-over: x' })).toEqual({ tone: 'warn', text: F.closedHandingOver })
    expect(failedRecordNote({ code: 'k2-not-handed-over', fromK2: false, rollbackIncomplete: false })?.text).toBe(F.notHandedOver)
    expect(failedRecordNote({ code: 'k2-closed-handing-over', fromK2: false, rollbackIncomplete: false })?.text).toBe(F.closedHandingOver)
    expect(failedRecordNote({ code: 'k2-not-handed-over', fromK2: false, rollbackIncomplete: true })?.text).toBe(F.undone)
    for (const t of [F.notHandedOver, F.closedHandingOver]) expect(t).toMatch(/choose Switch from K2 again/)
  })

  it('nothing (the arm went): as k11-cancelled, "K2 stopped waiting for K5."', () => {
    expect(takeoverNote({ outcome: 'nothing', detail: 'Finish the switch in K2: open K2, then Download X. It uses this copy.' })).toEqual({
      tone: 'info',
      text: F.expired,
    })
  })

  it('a translocated or temporary copy: move it to Applications', () => {
    for (const d of ['this app runs from a temporary place; install it first', 'this app runs from a translocated copy; it must be in Applications first']) {
      expect(takeoverNote({ outcome: 'refused', detail: d }).text).toBe(`Move ${PRODUCT_NAME} to your Applications folder, then open it again.`)
    }
  })

  it('missing parts: K5\'s own sentence, without the parenthesis', () => {
    const d = `Get the latest ${PRODUCT_NAME} from k5.example and try again. (the handover helper isn't at /Applications/X.app/Contents/Helpers (no such file))`
    expect(refusedNote(d).text).toBe(`Get the latest ${PRODUCT_NAME} from k5.example and try again.`)
  })

  it('k2-too-old: update K2 to the version the switch needs', () => {
    const a = { outcome: 'refused', detail: 'k2-too-old: K2 is 0.46.19; update K2 to 0.46.20 first', k2Bridge: '0.46.20' }
    expect(takeoverNote(a).text).toBe('Update K2 to 0.46.20 first: in K2, open Settings → General, check for updates and install it. Then come back here and switch.')
    expect(updateK2First('0.46.20')).toBe('Update K2 to 0.46.20 first: in K2, open Settings → General, check for updates and install it. Then come back here and switch.')
    // The screen quietens Switch from K2 under this note only.
    expect(takeoverNote(a).k2TooOld).toBe(true)
    // No version sent: the generic line, never the engine's.
    expect(takeoverNote({ ...a, k2Bridge: undefined }).text).toBe(F.refused)
    expect(takeoverNote({ ...a, k2Bridge: undefined }).k2TooOld).toBeUndefined()
  })

  it('anything else: the generic line, and the engine\'s text is never shown', () => {
    const d = 'the plan names no daemon job'
    const n = takeoverNote({ outcome: 'refused', detail: d })
    expect(n).toEqual({ tone: 'warn', text: `${PRODUCT_NAME} couldn’t start the switch, so nothing was changed.` })
    expect(n.text).not.toContain(d)
    expect(refusedNote(undefined).text).toBe(F.refused)
  })
})

describe('the last failed switch, when the screen opens (k5_switch_failed)', () => {
  it('K2 refused it: k11-k2-stopped by its code', () => {
    expect(failedRecordNote({ code: 'k5-not-genuine', fromK2: true, rollbackIncomplete: false })?.text).toBe(
      `The switch stopped: K2 couldn’t confirm that this copy of ${PRODUCT_NAME} is genuine.`,
    )
    expect(failedRecordNote({ code: 'unexpected', fromK2: true, rollbackIncomplete: false })?.text).toBe('The switch stopped in K2.')
  })

  it('undone, or an undo that later finished: k11-undone', () => {
    expect(failedRecordNote({ code: 'undone', fromK2: false, rollbackIncomplete: false })?.text).toBe(F.undone)
    expect(failedRecordNote({ code: 'undone', fromK2: false, rollbackIncomplete: true })?.text).toBe(F.undone)
  })

  it('refused: k2-too-old with its version, else the generic line', () => {
    expect(failedRecordNote({ code: 'k2-too-old', fromK2: false, rollbackIncomplete: false, k2Bridge: '0.46.20' })?.text).toBe(
      'Update K2 to 0.46.20 first: in K2, open Settings → General, check for updates and install it. Then come back here and switch.',
    )
    expect(failedRecordNote({ code: 'k2-too-old', fromK2: false, rollbackIncomplete: false, k2Bridge: '0.46.20' })?.k2TooOld).toBe(true)
    expect(failedRecordNote({ code: 'unexpected', fromK2: false, rollbackIncomplete: false })?.text).toBe(F.refused)
    expect(failedRecordNote({ code: 'unexpected', fromK2: false, rollbackIncomplete: false })?.k2TooOld).toBeUndefined()
  })

  it('none: no Callout', () => {
    expect(failedRecordNote(null)).toBe(null)
    expect(failedRecordNote(undefined)).toBe(null)
  })
})

describe('Linux\'s confirm answers stay on the password screen', () => {
  it('the two answers of Rust\'s confirm, and nothing else', () => {
    expect(isPasswordAnswer('Not confirmed, so nothing was changed.')).toBe(true)
    expect(isPasswordAnswer('Confirm the switch with your login password.')).toBe(true)
    expect(isPasswordAnswer('this app runs from an AppImage')).toBe(false)
    expect(isPasswordAnswer('')).toBe(false)
  })
})

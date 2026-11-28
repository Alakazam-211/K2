// Wake-when heartbeats' words (prd-heartbeat-when-v1; K2 Design's
// jobs-beside-heartbeats §4 + "From the PRD"): every status variant from the
// daemon's `when` facts, the sheet's facts and check runs, Try the check's
// route (always dryRun=1) and result lines, and the Jobs lists never asking
// for paired checks. Fail loud: no daemon, a fixed local clock.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const calls = vi.hoisted(() => ({ get: [] as Array<[string, unknown]>, post: [] as Array<[string, unknown]>, reply: null as unknown }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string, params: unknown) => {
    calls.get.push([route, params])
    return calls.reply
  }),
  daemonCliPostQuery: vi.fn(async (_s: unknown, route: string, params: unknown) => {
    calls.post.push([route, params])
    return calls.reply
  }),
}))

import {
  CHECKING_NOW,
  checkRunTookLabel,
  checkRunWords,
  checkTookLabel,
  everyLabel,
  isMissing,
  lastResultWords,
  showCheckJob,
  tryCheck,
  tryResultWords,
  wakeWhenStatus,
  whenOf,
  type CheckReply,
  type HeartbeatWhen,
} from './heartbeat-when'
import { listAllJobs, listJobs, type JobRun } from './jobs-api'
import { fakeScope } from '@/test-utils/fake-scope'

// Fixed local clock: 2026-11-27 15:30.
const NOW = new Date(2026, 10, 27, 15, 30, 0).getTime()
const at = (h: number, m: number): string => new Date(2026, 10, 27, h, m, 0).toISOString()
const scope = fakeScope('b.k2.dev')

function when(over: Partial<HeartbeatWhen> = {}): HeartbeatWhen {
  return {
    command: './scripts/new-mail.sh',
    kind: 'file',
    job: 'new-mail.when',
    jobId: 'j1',
    schedule: 'every 5m',
    scheduleText: 'Checks every 5m',
    timeoutSecs: 60,
    cwd: '',
    cooldownSecs: 600,
    failAfter: 3,
    nextCheckAt: at(15, 45),
    running: null,
    lastCheck: { at: at(15, 28), result: 'nothing', exitCode: 1, durationMs: 400, runId: 'r9' },
    lastFoundAt: null,
    lastWokeAt: null,
    cooldownUntil: null,
    held: null,
    failures: 0,
    failingSince: null,
    allJobsPaused: false,
    grants: [],
    stateFile: '.k2/heartbeats/new-mail/check.state',
    status: 'last check 2m ago: nothing new',
    ...over,
  }
}

const text = (w: HeartbeatWhen): string => {
  const s = wakeWhenStatus(w, NOW)
  return s.rest ? `${s.lead} · ${s.rest}` : s.lead
}

beforeEach(() => {
  calls.get = []
  calls.post = []
  calls.reply = null
})
afterEach(() => vi.clearAllMocks())

describe('whenOf', () => {
  it('reads `when` only on a wake-when row', () => {
    expect(whenOf({ frequency: 'hourly', when: when() })).toBeNull()
    expect(whenOf({ frequency: 'when' })).toBeNull()
    const w = whenOf({ frequency: 'when', when: when() })
    if (!w || isMissing(w)) throw new Error('expected a when object')
    expect(w.job).toBe('new-mail.when')
    const missing = whenOf({ frequency: 'when', when: { missing: true, lines: [] } })
    expect(isMissing(missing)).toBe(true)
  })
})

describe('wakeWhenStatus: the design’s words', () => {
  it('nothing new, with the next check', () => {
    const s = wakeWhenStatus(when(), NOW)
    expect(text(when())).toBe('Checked 2m ago: nothing new · Next check 3:45 PM')
    expect(s.tone).toBe('plain')
    expect(s.viewLog).toBe(false)
  })

  it('not checked yet', () => {
    expect(text(when({ lastCheck: null }))).toBe('Not checked yet · Next check 3:45 PM')
  })

  it('found something and woke the agent', () => {
    const w = when({ lastCheck: { at: at(15, 2), result: 'found', exitCode: 0, durationMs: 1800, runId: 'r8' }, lastFoundAt: at(15, 2), lastWokeAt: at(15, 2) })
    expect(text(w)).toBe('Found something at 3:02 PM and woke the agent')
    expect(wakeWhenStatus(w, NOW).tone).toBe('ok')
  })

  it('held for the cooldown', () => {
    const w = when({ lastFoundAt: at(15, 8), held: { since: at(15, 8), bytes: 40, why: 'cooldown', until: at(15, 12) } })
    expect(text(w)).toBe('Found something at 3:08 PM. It goes to the agent at 3:12 PM, with anything else found by then.')
    // `held.until` missing: the cooldown's own end.
    expect(text(when({ lastFoundAt: at(15, 8), cooldownUntil: at(15, 12), held: { since: at(15, 8), bytes: 40, why: 'cooldown', until: null } }))).toBe(
      'Found something at 3:08 PM. It goes to the agent at 3:12 PM, with anything else found by then.',
    )
  })

  it('held while the agent is busy', () => {
    const w = when({ lastFoundAt: at(15, 8), held: { since: at(15, 8), bytes: 40, why: 'heartbeat_busy', until: null } })
    expect(text(w)).toBe('Found something at 3:08 PM. It goes to the agent when it finishes the last wake.')
  })

  it('held by the hourly budget', () => {
    const w = when({ lastFoundAt: at(15, 8), held: { since: at(15, 8), bytes: 40, why: 'budget', until: at(15, 40) } })
    expect(text(w)).toBe('Found something at 3:08 PM. The agent has been woken often this hour, so it goes at 3:40 PM.')
  })

  it('held for want of instructions (warn, Edit instructions)', () => {
    const s = wakeWhenStatus(when({ lastFoundAt: at(15, 8), held: { since: at(15, 8), bytes: 40, why: 'instructions', until: null } }), NOW)
    expect(s.lead).toBe('Found something at 3:08 PM, but this heartbeat has no instructions, so it’s waiting.')
    expect(s.tone).toBe('warn')
    expect(s.editInstructions).toBe(true)
  })

  it('a held reason this client has no words for falls back to the daemon’s line', () => {
    const w = when({ status: 'found something at 15:08; it goes later', held: { since: at(15, 8), bytes: 1, why: 'new_reason', until: null } })
    expect(text(w)).toBe('Found something at 15:08; it goes later.')
  })

  it('failed 3 times in a row, so the agent was told (warn, View log)', () => {
    const w = when({ failures: 3, lastCheck: { at: at(15, 20), result: 'failed', exitCode: 2, durationMs: 300, runId: 'r7' } })
    const s = wakeWhenStatus(w, NOW)
    expect(s.lead).toBe('The check failed 3 times in a row (exit 2), so the agent was told.')
    expect([s.tone, s.viewLog]).toEqual(['warn', true])
    // A timeout has no exit code.
    const t = when({ failures: 3, lastCheck: { at: at(15, 20), result: 'failed', exitCode: null, durationMs: 60_000, runId: 'r7' } })
    expect(wakeWhenStatus(t, NOW).lead).toBe('The check failed 3 times in a row (stopped at its 1m limit), so the agent was told.')
  })

  it('failed fewer times: when, and why (warn, View log)', () => {
    const s = wakeWhenStatus(when({ failures: 1, lastCheck: { at: at(15, 20), result: 'failed', exitCode: 2, durationMs: 300, runId: 'r7' } }), NOW)
    expect(s.lead).toBe('The check failed at 3:20 PM (exit 2)')
    expect([s.tone, s.viewLog, s.rest]).toEqual(['warn', true, ''])
  })

  it('a check running now: Checking now… (muted, the live spinner), over the last result', () => {
    const s = wakeWhenStatus(when({ running: 'r10', failures: 1, lastCheck: { at: at(15, 20), result: 'failed', exitCode: 2, durationMs: 300, runId: 'r7' } }), NOW)
    expect([s.lead, s.tone, s.rest, s.checking, s.viewLog]).toEqual(['Checking now…', 'muted', '', true, false])
    expect(wakeWhenStatus(when(), NOW).checking).toBe(false)
    // Every job paused still speaks first.
    expect(wakeWhenStatus(when({ running: 'r10', allJobsPaused: true }), NOW).checking).toBe(false)
  })

  it('every job paused (muted, before anything else)', () => {
    const s = wakeWhenStatus(when({ allJobsPaused: true, failures: 5 }), NOW)
    expect([s.lead, s.tone, s.rest]).toEqual(['All jobs are paused, so the check isn’t running.', 'muted', ''])
  })
})

describe('the sheet’s words', () => {
  it('took, Every and Last result', () => {
    expect([checkTookLabel(400), checkTookLabel(1800), checkTookLabel(12_000), checkTookLabel(65_000)]).toEqual(['0.4s', '1.8s', '12s', '1m 5s'])
    expect(everyLabel(when())).toBe('5m')
    expect(everyLabel(when({ schedule: 'cron 0 9 * * 1-5', scheduleText: 'Checks weekdays 9 AM' }))).toBe('0 9 * * 1-5')
    expect(lastResultWords(when(), NOW)).toBe('Nothing new (exit 1, 0.4s) at 3:28 PM')
    expect(lastResultWords(when({ lastCheck: { at: at(15, 19), result: 'found', exitCode: 0, durationMs: 1600, runId: 'r' } }), NOW)).toBe(
      'Found something (exit 0, 1.6s) at 3:19 PM',
    )
    expect(lastResultWords(when({ lastCheck: null }), NOW)).toBe('None yet')
    expect(CHECKING_NOW).toBe('Checking now…')
  })

  it('a check run in words: exit 1 is nothing new, exit 0 with output a find', () => {
    const run = (over: Partial<JobRun>): JobRun => ({
      id: 'r',
      startedAt: at(15, 19),
      endedAt: at(15, 19),
      outcome: 'ok',
      trigger: 'schedule',
      exitCode: 0,
      bytes: 80,
      startedBy: 'daemon',
      hasLog: true,
      ...over,
    })
    expect(checkRunWords(run({}), 60)).toEqual({ word: 'Found something', glyph: 'ok', exit: 'exit 0' })
    expect(checkRunWords(run({ bytes: 0 }), 60).word).toBe('Nothing new')
    expect(checkRunWords(run({ outcome: 'failed', exitCode: 1 }), 60)).toEqual({ word: 'Nothing new', glyph: 'muted', exit: 'exit 1' })
    expect(checkRunWords(run({ outcome: 'failed', exitCode: 2 }), 60)).toEqual({ word: 'Failed', glyph: 'fail', exit: 'exit 2' })
    expect(checkRunWords(run({ outcome: 'timeout', exitCode: null }), 60)).toEqual({ word: 'Failed', glyph: 'fail', exit: 'stopped at its 1m limit' })
  })
})

describe('a check run’s time in the runs list', () => {
  const r = (ms: number, outcome = 'failed'): JobRun =>
    ({ id: 'r', outcome, startedAt: at(15, 0), endedAt: new Date(Date.parse(at(15, 0)) + ms).toISOString(), trigger: 'schedule', exitCode: 1, bytes: 0, startedBy: 'daemon', hasLog: true }) as JobRun
  it('tenths under 10s, as the Last result words it; longer as a job’s', () => {
    expect([checkRunTookLabel(r(400)), checkRunTookLabel(r(1600)), checkRunTookLabel(r(60_000, 'timeout'))]).toEqual(['0.4s', '1.6s', '1m'])
    expect(checkRunTookLabel({ ...r(0, 'running'), endedAt: null } as unknown as JobRun)).toBe('–')
  })
})

describe('Try the check', () => {
  const reply = (over: Partial<CheckReply>): CheckReply => ({
    ok: true,
    name: 'new-mail',
    job: 'new-mail.when',
    runId: 'r10',
    dryRun: true,
    result: 'nothing',
    exitCode: 1,
    durationMs: 400,
    bytes: null,
    found: null,
    failure: null,
    text: [],
    ...over,
  })

  it('posts heartbeat/check with dryRun=1, never a real check', async () => {
    calls.reply = reply({})
    await tryCheck(scope, '/work/web-app', 'new-mail')
    expect(calls.post).toEqual([['heartbeat/check', { project: '/work/web-app', name: 'new-mail', dryRun: 1 }]])
  })

  it('found / nothing / failed in the design’s words', () => {
    const found = tryResultWords(reply({ result: 'found', exitCode: 0, durationMs: 1800, found: 'a\nb\nc\n', bytes: 6 }))
    expect(found).toEqual({ tone: 'ok', text: 'It found something (3 lines, 1.8s). This was a try, so the agent wasn’t woken.', showFound: true, seeLog: false })
    expect(tryResultWords(reply({})).text).toBe('Nothing new (exit 1, 0.4s)')
    const failed = tryResultWords(reply({ result: 'failed', exitCode: 2, failure: 'exit 2' }))
    expect([failed.text, failed.seeLog, failed.tone]).toEqual(['The check failed (exit 2).', true, 'warn'])
  })
})

describe('the check job is read as a check, never listed under Jobs', () => {
  it('the sheet asks jobs/show with checks=1', async () => {
    calls.reply = { job: { name: 'new-mail.when', runs: [] }, canManage: true, canPauseAll: true }
    const r = await showCheckJob(scope, 'p-web', 'new-mail.when')
    expect(calls.get).toEqual([['jobs/show', { workspace: 'p-web', name: 'new-mail.when', checks: 1, runs: 20 }]])
    expect(r.canManage).toBe(true)
  })

  it('the drawer’s and Settings’ Jobs lists never pass checks (the daemon hides paired checks)', async () => {
    calls.reply = { jobs: [], paused: false }
    await listJobs(scope, 'p-web')
    await listAllJobs(scope, 20)
    await listAllJobs(scope)
    expect(calls.get.map(([route]) => route)).toEqual(['jobs/list', 'jobs/list', 'jobs/list'])
    for (const [, params] of calls.get) expect(params as Record<string, unknown>).not.toHaveProperty('checks')
  })
})

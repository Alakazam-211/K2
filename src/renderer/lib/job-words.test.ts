// K2 Design's job words (jobs-beside-heartbeats §2–§3): every outcome row of
// the drawer's status line, the run words, triggers and who did it. Fail loud.
import { describe, expect, it } from 'vitest'
import { PRODUCT_NAME } from '@/lib/brand'
import type { Job, JobRun } from '@/lib/jobs-api'
import {
  agoLabel,
  durationLabel,
  inlineSchedule,
  whenLabel,
  jobStatus,
  limitLabel,
  outcomeWord,
  removeConfirmText,
  runNowBlocked,
  runSummary,
  tookLabel,
  triggerLabel,
  whoLabel,
} from './job-words'

// 3:31 PM local, as K2 Design's fixture.
const NOW = new Date(2026, 10, 27, 15, 31, 0).getTime()
const at = (h: number, m: number, s = 0): string => new Date(2026, 10, 27, h, m, s).toISOString()

function run(over: Partial<JobRun>): JobRun {
  return {
    id: 'r1',
    startedAt: at(15, 28, 56),
    endedAt: at(15, 29, 0),
    outcome: 'ok',
    trigger: 'schedule',
    exitCode: 0,
    bytes: 10,
    startedBy: 'daemon',
    stoppedBy: null,
    slotAt: null,
    startError: null,
    hasLog: true,
    ...over,
  }
}

function job(over: Partial<Job>): Job {
  return {
    id: 'j1',
    name: 'collect-ovh',
    workspaceId: 'ws',
    workspace: 'web-app',
    schedule: 'every 15m',
    scheduleText: 'Every 15m',
    command: './collect.sh',
    argv: ['./collect.sh'],
    cwd: '',
    timeoutSecs: 600,
    enabled: true,
    createdBy: 'owner',
    createdAt: at(9, 0),
    updatedBy: 'owner',
    updatedAt: at(9, 0),
    running: null,
    next: at(15, 45),
    lastRun: run({}),
    ...over,
  }
}

const line = (j: Job, allPaused = false): string => {
  const s = jobStatus(j, { allPaused, now: NOW })
  return s.rest ? `${s.lead} · ${s.rest}` : s.lead
}

describe('the drawer status line (design §2)', () => {
  it('ok', () => {
    expect(line(job({}))).toBe('Ran 2m ago in 4s · Next 3:45 PM')
    expect(jobStatus(job({}), { allPaused: false, now: NOW })).toMatchObject({ tone: 'ok', glyph: 'ok' })
  })
  it('running', () => {
    const j = job({ running: 'r9', lastRun: run({ id: 'r9', outcome: 'running', startedAt: at(15, 30, 22), endedAt: null }) })
    expect(line(j)).toBe('Running for 38s')
    expect(jobStatus(j, { allPaused: false, now: NOW }).tone).toBe('run')
  })
  it('failed', () => {
    const j = job({ lastRun: run({ outcome: 'failed', exitCode: 1, startedAt: at(15, 18, 50), endedAt: at(15, 19) }) })
    expect(line(j)).toBe('Failed 12m ago (exit 1) · Next 3:45 PM')
    expect(jobStatus(j, { allPaused: false, now: NOW })).toMatchObject({ tone: 'fail', glyph: 'fail' })
  })
  it('timeout', () => {
    const j = job({ lastRun: run({ outcome: 'timeout', exitCode: null, startedAt: at(14, 21), endedAt: at(14, 31) }) })
    expect(line(j)).toBe('Stopped at its 10m limit, 1h ago · Next 3:45 PM')
  })
  it('killed, with who stopped it', () => {
    const j = job({ lastRun: run({ outcome: 'killed', exitCode: null, endedAt: at(15, 26), stoppedBy: 'connect:sam' }) })
    expect(line(j)).toBe('Stopped by sam 5m ago · Next 3:45 PM')
  })
  it('interrupted', () => {
    const j = job({ lastRun: run({ outcome: 'interrupted', exitCode: null, endedAt: at(14, 31) }) })
    expect(line(j)).toBe(`Interrupted when ${PRODUCT_NAME} restarted, 1h ago · Next 3:45 PM`)
  })
  it('spawn_failed', () => {
    const j = job({ lastRun: run({ outcome: 'spawn_failed', exitCode: null, startError: 'couldn’t start ./collect.sh: No such file' }) })
    expect(line(j)).toBe('Couldn’t start: couldn’t start ./collect.sh: No such file · Next 3:45 PM')
  })
  it('skipped_overlap uses the slot time, not when the row was written', () => {
    const j = job({ lastRun: run({ outcome: 'skipped_overlap', slotAt: at(15, 30), startedAt: at(15, 30, 14), endedAt: at(15, 30, 14) }) })
    expect(line(j)).toBe('Skipped 3:30 PM: the last run was still going')
    expect(jobStatus(j, { allPaused: false, now: NOW })).toMatchObject({ tone: 'muted', glyph: 'muted' })
  })
  it('skipped_busy', () => {
    const j = job({ lastRun: run({ outcome: 'skipped_busy', slotAt: at(15, 30) }) })
    expect(line(j)).toBe('Skipped 3:30 PM: too many jobs were running')
  })
  it('skipped_missed', () => {
    const j = job({ lastRun: run({ outcome: 'skipped_missed', slotAt: at(15, 30) }) })
    expect(line(j)).toBe('Skipped 3:30 PM: missed by more than 12 hours')
  })
  it('never run', () => {
    expect(line(job({ lastRun: null }))).toBe('Not run yet · Next 3:45 PM')
  })
  it('paused (the switch is off): no Next', () => {
    expect(line(job({ enabled: false, next: null }))).toBe('Paused')
  })
  it('all jobs paused: no Next', () => {
    expect(line(job({}), true)).toBe('All jobs are paused')
  })
})

describe('run words', () => {
  it('outcome words', () => {
    expect(outcomeWord('ok')).toEqual({ word: 'Ran', glyph: 'ok' })
    expect(outcomeWord('failed')).toEqual({ word: 'Failed', glyph: 'fail' })
    expect(outcomeWord('timeout')).toEqual({ word: 'Stopped', glyph: 'fail' })
    expect(outcomeWord('killed')).toEqual({ word: 'Stopped', glyph: 'muted' })
    expect(outcomeWord('skipped_missed')).toEqual({ word: 'Skipped', glyph: 'muted' })
    expect(outcomeWord('running')).toEqual({ word: 'Running', glyph: null })
  })
  it('triggers', () => {
    expect(triggerLabel({ trigger: 'schedule', startedBy: 'daemon' })).toBe('Scheduled')
    expect(triggerLabel({ trigger: 'catchup', startedBy: 'daemon' })).toBe('Caught up')
    expect(triggerLabel({ trigger: 'manual', startedBy: 'owner' })).toBe('Run by Owner')
    expect(triggerLabel({ trigger: 'manual', startedBy: 'agent:ws/s1' })).toBe('Run by the agent')
  })
  it('who', () => {
    expect(whoLabel('owner')).toBe('Owner')
    expect(whoLabel('connect:sam')).toBe('sam')
    expect(whoLabel('agent:ws/s')).toBe('the agent')
    expect(whoLabel('daemon')).toBe(PRODUCT_NAME)
    expect(whoLabel('')).toBe('someone')
  })
  it('spans and limits', () => {
    expect(durationLabel(4_000)).toBe('4s')
    expect(durationLabel(72_000)).toBe('1m 12s')
    expect(durationLabel(600_000)).toBe('10m')
    expect(agoLabel(NOW - 120_000, NOW)).toBe('2m')
    expect(limitLabel(600)).toBe('10m')
    expect(limitLabel(3600)).toBe('1h')
    expect(tookLabel(run({ outcome: 'skipped_overlap' }))).toBe('–')
  })
  it('Recent runs lines', () => {
    expect(runSummary(run({}), job({}))).toEqual({ text: 'Ran in 4s', tone: 'ok' })
    expect(runSummary(run({ trigger: 'manual', startedBy: 'owner', startedAt: at(15, 29, 0), endedAt: at(15, 29, 5) }), job({}))).toEqual({ text: 'Ran in 5s. Run by Owner.', tone: 'ok' })
    expect(runSummary(run({ outcome: 'failed', exitCode: 1 }), job({}))).toEqual({ text: 'Failed (exit 1)', tone: 'problem' })
    expect(runSummary(run({ outcome: 'timeout' }), job({ timeoutSecs: 1800 }))).toEqual({ text: 'Stopped at its 30m limit', tone: 'problem' })
    expect(runSummary(run({ outcome: 'skipped_overlap' }), job({}))).toEqual({ text: 'Skipped: the last run was still going', tone: 'skip' })
  })
  it('the Remove confirm counts the grants', () => {
    const t = (n: number): string => {
      const c = removeConfirmText('collect-ovh', n)
      return `${c.before}${c.name}${c.after}`
    }
    expect(t(2)).toBe('Remove collect-ovh? It stops a run in progress and takes away its 2 secret grants. You can’t undo this.')
    expect(t(1)).toBe('Remove collect-ovh? It stops a run in progress and takes away its secret grant. You can’t undo this.')
    expect(t(0)).toBe('Remove collect-ovh? It stops a run in progress. You can’t undo this.')
  })
  it('schedule words inside a line start lowercase, except day and month names and a raw cron', () => {
    expect(inlineSchedule('Every 15m')).toBe('every 15m')
    expect(inlineSchedule('Daily 9 AM')).toBe('daily 9 AM')
    expect(inlineSchedule('Weekdays 9:30 AM')).toBe('weekdays 9:30 AM')
    expect(inlineSchedule('Monthly on the 1st, 9 AM')).toBe('monthly on the 1st, 9 AM')
    expect(inlineSchedule('Mon 6 PM')).toBe('Mon 6 PM')
    expect(inlineSchedule('Mon–Thu 9 AM')).toBe('Mon–Thu 9 AM')
    expect(inlineSchedule('Yearly on Jan 1, 9 AM')).toBe('yearly on Jan 1, 9 AM')
    expect(inlineSchedule('0 9-17/2 * * 1-5')).toBe('0 9-17/2 * * 1-5')
    expect(inlineSchedule('*/7 * * * *')).toBe('*/7 * * * *')
  })
  it('times inside a line: today bare, ahead in calendar words, an earlier day with its date', () => {
    expect(whenLabel(Date.parse(at(15, 45)), NOW)).toBe('3:45 PM')
    const tomorrow = new Date(2026, 10, 28, 2, 0).getTime()
    expect(whenLabel(tomorrow, NOW)).toBe('tomorrow 2:00 AM')
    expect(whenLabel(new Date(2026, 10, 30, 9, 0).getTime(), NOW)).toBe('Mon 9:00 AM')
    expect(whenLabel(new Date(2026, 10, 26, 17, 59).getTime(), NOW)).toBe('Nov 26, 5:59 PM')
    expect(whenLabel(new Date(2026, 10, 2, 14, 10).getTime(), NOW)).toBe('Nov 2, 2:10 PM')
  })
  it('a run that couldn’t start took no time', () => {
    expect(tookLabel(run({ outcome: 'spawn_failed', startedAt: at(15, 0, 0), endedAt: at(15, 0, 1) }))).toBe('–')
  })
  it('Run now says why it is off', () => {

    expect(runNowBlocked({ enabled: true }, false)).toBeUndefined()
    expect(runNowBlocked({ enabled: true }, true)).toBe('All jobs are paused, so this one can’t run now.')
    expect(runNowBlocked({ enabled: false }, true)).toBe('All jobs are paused, so this one can’t run now.')
    expect(runNowBlocked({ enabled: false }, false)).toBe('This job is paused, so it can’t run now. Turn it on first.')
  })
})

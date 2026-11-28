// @vitest-environment jsdom
// A wake-when heartbeat's sheet (K2 Design mock 4b): the Check block's facts,
// the check job's runs (read with checks=1) and log, Try the check for those
// who may run jobs — POST heartbeat/check with dryRun=1, its result inline
// (found with the output in mono, nothing new, failed with See its log), a
// refusal's hint inline — and a Member reading it all with no Try button and
// no controls. Fail loud, no daemon.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

type Json = Record<string, unknown>
const daemon = vi.hoisted(() => ({
  show: null as Json | null,
  log: null as Json | null,
  check: null as Json | null,
  refuse: null as string | null,
  calls: [] as Array<[string, string, unknown]>,
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_s: unknown, route: string, params?: unknown) => {
    daemon.calls.push(['GET', route, params])
    if (route === 'jobs/show') {
      if (!daemon.show) throw new Error('no fake show')
      return daemon.show
    }
    if (route === 'jobs/logs') {
      if (!daemon.log) throw new Error('no fake log')
      return daemon.log
    }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPostQuery: vi.fn(async (_s: unknown, route: string, params?: unknown) => {
    daemon.calls.push(['POST', route, params])
    if (daemon.refuse) throw new Error(daemon.refuse)
    if (!daemon.check) throw new Error('no fake check')
    return daemon.check
  }),
}))

import { WakeWhenSheet } from './WakeWhenSheet'
import type { HeartbeatWhen } from '@/lib/heartbeat-when'
import { fakeScope } from '@/test-utils/fake-scope'

const NOW = new Date(2026, 10, 27, 15, 30, 0).getTime()
const at = (h: number, m: number, s = 0): string => new Date(2026, 10, 27, h, m, s).toISOString()

const WHEN: HeartbeatWhen = {
  command: './scripts/new-mail.sh --since-last',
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
  lastCheck: { at: at(15, 29), result: 'nothing', exitCode: 1, durationMs: 400, runId: 'r5' },
  lastFoundAt: null,
  lastWokeAt: null,
  cooldownUntil: null,
  held: null,
  failures: 0,
  failingSince: null,
  allJobsPaused: false,
  grants: [{ secret: 'MAIL_TOKEN', delivery: 'env' }],
  stateFile: '',
  status: '',
}

function run(id: string, h: number, m: number, over: Json = {}): Json {
  return { id, startedAt: at(h, m), endedAt: at(h, m, 1), outcome: 'failed', trigger: 'schedule', exitCode: 1, bytes: 0, startedBy: 'daemon', hasLog: true, ...over }
}

function show(canManage: boolean): Json {
  return {
    job: {
      id: 'j1',
      name: 'new-mail.when',
      runs: [run('r5', 15, 29), run('r4', 15, 19, { outcome: 'ok', exitCode: 0, bytes: 80 }), run('r3', 15, 9, { outcome: 'timeout', exitCode: null })],
    },
    canManage,
    canPauseAll: canManage,
  }
}

const reply = (over: Json): Json => ({
  ok: true,
  name: 'new-mail',
  job: 'new-mail.when',
  runId: 'r6',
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

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date'] })
  vi.setSystemTime(NOW)
  daemon.show = null
  daemon.log = { job: 'new-mail.when', run: {}, log: 'exit 1\n', truncated: false }
  daemon.check = null
  daemon.refuse = null
  daemon.calls = []
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

function open(footer?: React.ReactNode, initialRun: string | null = null): ReturnType<typeof render> {
  return render(
    <WakeWhenSheet
      scope={fakeScope('b.k2.dev')}
      name="new-mail"
      workspaceId="p-web"
      workspacePath="/work/web-app"
      workspaceLabel="web-app"
      when={WHEN}
      initialRun={initialRun}
      footer={footer}
      onClose={() => undefined}
    />,
  )
}

const sheet = (): HTMLElement => screen.getByTestId('heartbeat-when-sheet')

describe('the Check block', () => {
  it('shows the facts, the check runs (checks=1) and the newest log', async () => {
    daemon.show = show(true)
    open()
    await waitFor(() => expect(sheet().querySelector('[data-heartbeat-check-runs]')).not.toBeNull())
    expect(daemon.calls[0]).toEqual(['GET', 'jobs/show', { workspace: 'p-web', name: 'new-mail.when', checks: 1, runs: 20 }])
    expect(screen.getByText('in web-app · Checks every 5m')).toBeTruthy()
    const facts = sheet().querySelector('[data-heartbeat-check-facts]')?.textContent
    expect(facts).toContain('Runs./scripts/new-mail.sh --since-last')
    expect(facts).toContain('Every5m')
    expect(facts).toContain('Time limit1m')
    expect(facts).toContain('Cooldown10m')
    expect(facts).toContain('SecretsMAIL_TOKEN in its environment')
    expect(facts).toContain('Last resultNothing new (exit 1, 0.4s) at 3:29 PM')
    const rows = [...sheet().querySelectorAll('[data-check-run]')].map((r) => r.textContent)
    expect(rows[0]).toContain('Nothing new')
    expect(rows[1]).toContain('Found something')
    expect(rows[2]).toContain('stopped at its 1m limit')
    await waitFor(() => expect(daemon.calls.some(([, r, p]) => r === 'jobs/logs' && (p as Json).run === 'r5')).toBe(true))
    expect(daemon.calls.find(([, r]) => r === 'jobs/logs')?.[2]).toEqual({ workspace: 'p-web', name: 'new-mail.when', run: 'r5' })
    await waitFor(() => expect(screen.getByText('Log of the 3:29 PM check')).toBeTruthy())
  })

  it('while the check runs, Last result reads Checking now…', async () => {
    daemon.show = show(true)
    render(
      <WakeWhenSheet
        scope={fakeScope('b.k2.dev')}
        name="new-mail"
        workspaceId="p-web"
        workspacePath="/work/web-app"
        workspaceLabel="web-app"
        when={{ ...WHEN, running: 'r6' }}
        onClose={() => undefined}
      />,
    )
    await waitFor(() => expect(sheet().querySelector('[data-heartbeat-check-runs]')).not.toBeNull())
    expect(sheet().querySelector('[data-heartbeat-check-last]')?.textContent).toBe('Checking now…')
  })

  it('View log opens the run it names', async () => {
    daemon.show = show(true)
    open(undefined, 'r3')
    await waitFor(() => expect(daemon.calls.some(([, r, p]) => r === 'jobs/logs' && (p as Json).run === 'r3')).toBe(true))
  })
})

describe('Try the check (Owners and Admins)', () => {
  it('posts heartbeat/check with dryRun=1 and shows what it found, never waking', async () => {
    daemon.show = show(true)
    daemon.check = reply({ result: 'found', exitCode: 0, durationMs: 1800, bytes: 30, found: 'From: billing\nFrom: alerts\nFrom: team\n' })
    open(<button type="button">On</button>)
    const btn = await screen.findByTestId('heartbeat-try-check')
    fireEvent.click(btn)
    const box = await waitFor(() => {
      const el = sheet().querySelector('[data-heartbeat-try="found"]')
      if (!el) throw new Error('no try result yet')
      return el
    })
    expect(daemon.calls.filter(([m]) => m === 'POST')).toEqual([['POST', 'heartbeat/check', { project: '/work/web-app', name: 'new-mail', dryRun: 1 }]])
    expect(box.textContent).toContain('It found something (3 lines, 1.8s). This was a try, so the agent wasn’t woken.')
    const found = box.querySelector('[data-heartbeat-try-found]')
    expect(found?.textContent).toBe('From: billing\nFrom: alerts\nFrom: team\n')
    expect(found?.className).toContain('font-mono')
    // The footer's controls are there for a manager.
    expect(screen.getByText('On')).toBeTruthy()
  })

  it('nothing new', async () => {
    daemon.show = show(true)
    daemon.check = reply({})
    open()
    fireEvent.click(await screen.findByTestId('heartbeat-try-check'))
    await waitFor(() => expect(sheet().querySelector('[data-heartbeat-try="nothing"]')?.textContent).toBe('Nothing new (exit 1, 0.4s)'))
  })

  it('failed: See its log opens that run', async () => {
    daemon.show = show(true)
    daemon.check = reply({ result: 'failed', exitCode: 2, failure: 'exit 2', runId: 'r3' })
    open()
    fireEvent.click(await screen.findByTestId('heartbeat-try-check'))
    await waitFor(() => expect(sheet().querySelector('[data-heartbeat-try="failed"]')?.textContent).toBe('The check failed (exit 2). See its log.'))
    fireEvent.click(screen.getByText('See its log.'))
    await waitFor(() => expect(daemon.calls.some(([, r, p]) => r === 'jobs/logs' && (p as Json).run === 'r3')).toBe(true))
  })

  it('a refusal shows its hint inline', async () => {
    daemon.show = show(true)
    daemon.refuse = 'every job is paused, so the check can’t run'
    open()
    fireEvent.click(await screen.findByTestId('heartbeat-try-check'))
    await waitFor(() => expect(sheet().querySelector('[data-heartbeat-try-error]')?.textContent).toBe('every job is paused, so the check can’t run'))
  })
})

describe('a Member', () => {
  it('reads the whole block with no Try button and no controls', async () => {
    daemon.show = show(false)
    open(<button type="button">On</button>)
    await waitFor(() => expect(sheet().querySelector('[data-heartbeat-check-runs]')).not.toBeNull())
    expect(screen.queryByTestId('heartbeat-try-check')).toBeNull()
    expect(screen.queryByText('Try the check')).toBeNull()
    expect(screen.queryByText('On')).toBeNull()
    expect(sheet().querySelector('[data-heartbeat-check-facts]')?.textContent).toContain('Last result')
  })
})

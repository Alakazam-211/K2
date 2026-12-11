// @vitest-environment jsdom
// The drawer's Jobs section (prd-heartbeat-when-v1 §15, K2 Design's
// jobs-beside-heartbeats): its own collapsible section under Heartbeats,
// hidden with no jobs; rows in Design's words; a Member sees no controls;
// all-paused callout; the collapsed state per workspace; `jobs_changed`
// refetches; the sheet's runs, log and in-place Remove confirm. Fail loud.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, waitFor, within } from '@testing-library/react'

type Json = Record<string, unknown>
const daemon = vi.hoisted(() => ({
  list: null as Json | null,
  show: null as Json | null,
  log: null as Json | null,
  /** A POST route's refusal, by route. */
  refuse: {} as Record<string, string>,
  calls: [] as Array<[string, string, unknown]>,
}))
const bus = vi.hoisted(() => ({ jobs: [] as Array<(e: unknown) => void> }))
const settings = vi.hoisted(() => ({ openSettings: vi.fn() }))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string, params?: unknown) => {
    daemon.calls.push(['GET', route, params])
    if (route === 'jobs/list') {
      if (!daemon.list) throw new Error('no fake jobs list')
      return daemon.list
    }
    if (route === 'jobs/show') {
      if (!daemon.show) throw new Error('no fake job show')
      return daemon.show
    }
    if (route === 'jobs/logs') {
      if (!daemon.log) throw new Error('no fake log')
      return daemon.log
    }
    throw new Error(`unexpected GET ${route} on ${scope.hostKey}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body?: unknown) => {
    daemon.calls.push(['POST', route, body])
    if (daemon.refuse[route]) throw new Error(daemon.refuse[route])
    return { ok: true }
  }),
  RecoveringError: class RecoveringError extends Error {},
}))
vi.mock('@/stores/session-events', () => ({
  onJobsChanged: (_scope: unknown, fn: (e: unknown) => void) => {
    bus.jobs.push(fn)
    return () => {
      bus.jobs = bus.jobs.filter((f) => f !== fn)
    }
  },
}))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: { getState: () => ({ openSettings: settings.openSettings }) },
}))

import { JobsPanel } from './JobsPanel'
import { resetJobsStoresForTests } from '@/stores/jobs'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { fakeScope } from '@/test-utils/fake-scope'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'

const PROJECT = { id: 'p-web', path: '/work/web-app', name: 'web-app' } as unknown as ProjectWithWorkspaces
const iso = (msAgo: number): string => new Date(Date.now() - msAgo).toISOString()

/** Pin the clock (Date only; timers stay real for waitFor and the store's
 *  debounce) to today's local `h:m`. Every fixture time is "now minus" or
 *  "now plus", so the rows' clock words are fixed: at noon a next run 14m
 *  ahead is "12:14 PM", never "tomorrow …" because the suite ran at 23:50. */
function pinClock(h: number, m = 0): void {
  const at = new Date()
  at.setHours(h, m, 0, 0)
  vi.useFakeTimers({ toFake: ['Date'] })
  vi.setSystemTime(at)
}

function run(over: Json = {}): Json {
  return {
    id: 'r1',
    startedAt: iso(124_000),
    endedAt: iso(120_000),
    outcome: 'ok',
    trigger: 'schedule',
    exitCode: 0,
    bytes: 12,
    startedBy: 'daemon',
    stoppedBy: null,
    slotAt: null,
    startError: null,
    hasLog: true,
    ...over,
  }
}

function job(name: string, over: Json = {}): Json {
  return {
    id: `id-${name}`,
    name,
    workspaceId: 'p-web',
    workspace: 'web-app',
    schedule: 'every 15m',
    scheduleText: 'Every 15m',
    command: `./scripts/${name}.sh`,
    argv: [`./scripts/${name}.sh`],
    cwd: '',
    timeoutSecs: 600,
    enabled: true,
    createdBy: 'agent:p-web/s1',
    createdAt: iso(86_400_000),
    updatedBy: 'owner',
    updatedAt: iso(3_600_000),
    running: null,
    next: new Date(Date.now() + 14 * 60_000).toISOString(),
    lastRun: run(),
    ...over,
  }
}

function list(jobs: Json[], over: Json = {}): Json {
  return { jobs, paused: false, pausedBy: null, pausedAt: null, canManage: true, canPauseAll: true, ...over }
}

function scope(supports = true): ServerScope {
  return { ...fakeScope('a.k2.dev'), id: 'test-primary', isPrimary: true, serverSupports: () => supports }
}

function render(s: ServerScope = scope()): ReturnType<typeof renderInRoom> {
  const room = testRoom({ tabs: {}, scope: s, isPrimary: true, projects: [PROJECT], activeProjectId: 'p-web' })
  return renderInRoom(room, <JobsPanel />)
}

function section(view: ReturnType<typeof renderInRoom>): HTMLElement {
  const el = view.container.querySelector<HTMLElement>('[data-section="jobs"]')
  if (!el) throw new Error('expected the Jobs section')
  return el
}

function row(view: ReturnType<typeof renderInRoom>, name: string): HTMLElement {
  const el = view.container.querySelector<HTMLElement>(`[data-job-row="${name}"]`)
  if (!el) throw new Error(`expected the row for ${name}`)
  return el
}

beforeEach(() => {
  daemon.list = null
  daemon.show = null
  daemon.log = null
  daemon.refuse = {}
  daemon.calls = []
  bus.jobs = []
  settings.openSettings.mockReset()
  localStorage.clear()
  resetJobsStoresForTests()
  pinClock(12)
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('the drawer Jobs section', () => {
  it('lists the workspace’s jobs under its own header, with Design’s words', async () => {
    daemon.list = list([
      job('collect-ovh'),
      job('backup-db', { running: 'r9', lastRun: run({ id: 'r9', outcome: 'running', startedAt: iso(38_000), endedAt: null }) }),
      job('sync-prices', { lastRun: run({ outcome: 'failed', exitCode: 1, endedAt: iso(12 * 60_000), startedAt: iso(12 * 60_000 + 5000) }) }),
      job('weekly-export', { enabled: false, next: null, schedule: 'cron 0 18 * * 1', scheduleText: 'Mon 6 PM' }),
    ])
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const s = section(view)
    expect(within(s).getByText('Jobs')).toBeTruthy()
    expect(s.querySelector('[data-jobs-count]')?.textContent).toBe('4')
    expect(s.querySelector('[data-testid="timer-icon"]')).toBeTruthy()
    expect(daemon.calls.find(([, r]) => r === 'jobs/list')?.[2]).toEqual({ workspace: 'p-web' })

    expect(row(view, 'collect-ovh').textContent).toContain('Ran 2m ago in 4s · Next 12:14 PM')
    expect(row(view, 'backup-db').textContent).toContain('Running for 38s')
    expect(within(row(view, 'backup-db')).getByText('Stop')).toBeTruthy()
    expect(row(view, 'sync-prices').textContent).toMatch(/Failed 12m ago \(exit 1\)/)
    expect(row(view, 'sync-prices').querySelector('[data-job-glyph="fail"]')).toBeTruthy()
    expect(row(view, 'weekly-export').textContent).toContain('Paused')
    expect(row(view, 'weekly-export').textContent).toContain('Mon 6 PM')
    expect(row(view, 'weekly-export').querySelector('[data-job-schedule]')?.getAttribute('title')).toBe('0 18 * * 1')

    // The cog opens Settings → Logs → Jobs about this workspace.
    fireEvent.click(within(s).getByTitle('Manage jobs'))
    expect(settings.openSettings).toHaveBeenCalledWith('jobs', 'p-web')
  })

  it('guard: a next run past midnight reads "tomorrow"', async () => {
    pinClock(23, 50)
    daemon.list = list([job('collect-ovh')])
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    expect(row(view, 'collect-ovh').textContent).toContain('Ran 2m ago in 4s · Next tomorrow 12:04 AM')
  })

  it('is hidden when the workspace has no jobs', async () => {
    daemon.list = list([])
    const view = render()
    await waitFor(() => expect(daemon.calls.some(([, r]) => r === 'jobs/list')).toBe(true))
    await act(async () => {})
    expect(view.container.querySelector('[data-section="jobs"]')).toBeNull()
  })

  it('is hidden on a server without jobs-ui-v1 and asks it nothing', async () => {
    daemon.list = list([job('collect-ovh')])
    const view = render(scope(false))
    await act(async () => {})
    expect(view.container.querySelector('[data-section="jobs"]')).toBeNull()
    expect(daemon.calls).toEqual([])
  })

  it('a Member sees the rows and no switch, Run now or ⋯', async () => {
    daemon.list = list([job('collect-ovh')], { canManage: false, canPauseAll: false })
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const r = row(view, 'collect-ovh')
    expect(r.textContent).toContain('Ran 2m ago')
    expect(within(r).queryByRole('switch')).toBeNull()
    expect(within(r).queryByText('Run now')).toBeNull()
    expect(within(r).queryByLabelText('More for collect-ovh')).toBeNull()
    expect(r.querySelectorAll('button').length).toBe(0)
  })

  it('rows take the keyboard ring, the ⋯ names its job, and a long status wraps', async () => {
    daemon.list = list([
      job('cleanup-tmp', { lastRun: run({ outcome: 'skipped_overlap', hasLog: false, slotAt: iso(2 * 60_000) }) }),
    ])
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const r = row(view, 'cleanup-tmp')
    expect(r.hasAttribute('data-k2-focus')).toBe(true)
    expect(r.className).not.toMatch(/white\/|focus:bg-/)
    const more = within(r).getByLabelText('More for cleanup-tmp')
    expect(more.getAttribute('aria-haspopup')).toBe('menu')
    for (const b of Array.from(r.querySelectorAll('button:not([role="switch"])'))) {
      expect(b.className).toContain('k2-focus')
      expect(b.getAttribute('data-k2-chamfer')).toBe('control')
    }
    // Status lines wrap at 260px instead of ending in an ellipsis.
    const status = r.querySelector('[data-job-status]') as HTMLElement
    expect(status.textContent).toBe('Skipped 11:58 AM: the last run was still going')
    expect(status.outerHTML).not.toContain('truncate')
    expect(r.querySelector('[data-job-schedule]')?.className ?? '').not.toContain('truncate')
  })

  it('a paused job’s Run now is off and says why (the daemon refuses to run a job that’s off)', async () => {
    daemon.list = list([job('weekly-export', { enabled: false, next: null })])
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const runNow = within(row(view, 'weekly-export')).getByText('Run now') as HTMLButtonElement
    expect(runNow.disabled).toBe(true)
    expect(runNow.getAttribute('title')).toBe('This job is paused, so it can’t run now. Turn it on first.')
  })

  it('all jobs paused: the callout, Resume all for owners, Run now off with why', async () => {
    daemon.list = list([job('collect-ovh')], { paused: true, pausedBy: 'owner', pausedAt: iso(60_000) })
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const callout = view.container.querySelector('[data-jobs-paused]')
    expect(callout?.textContent).toMatch(/^All jobs are paused, by Owner at 11:59 AM\. None will run until an owner or admin resumes them\./)
    expect(row(view, 'collect-ovh').textContent).toContain('All jobs are paused')
    const runNow = within(row(view, 'collect-ovh')).getByText('Run now') as HTMLButtonElement
    expect(runNow.disabled).toBe(true)
    expect(runNow.getAttribute('title')).toBe('All jobs are paused, so this one can’t run now.')

    daemon.list = list([job('collect-ovh')])
    await act(async () => {
      fireEvent.click(within(callout as HTMLElement).getByText('Resume all jobs'))
    })
    expect(daemon.calls.find(([m, r]) => m === 'POST' && r === 'jobs/resume')?.[2]).toEqual({ all: true })
    await waitFor(() => expect(view.container.querySelector('[data-jobs-paused]')).toBeNull())
  })

  it('the switch flips at once and goes back when the daemon refuses', async () => {
    daemon.list = list([job('collect-ovh')])
    daemon.refuse['jobs/disable'] = 'jobs are for the owner, an admin, or a workspace’s own agent'
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const sw = within(row(view, 'collect-ovh')).getByRole('switch')
    expect(sw.getAttribute('aria-checked')).toBe('true')
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(daemon.calls.find(([m, r]) => m === 'POST' && r === 'jobs/disable')?.[2]).toEqual({ workspace: 'p-web', name: 'collect-ovh' })
    await waitFor(() => expect(within(row(view, 'collect-ovh')).getByRole('switch').getAttribute('aria-checked')).toBe('true'))
    expect(row(view, 'collect-ovh').querySelector('[data-job-note]')?.textContent).toBe('jobs are for the owner, an admin, or a workspace’s own agent')
  })

  it('collapsed stays collapsed for this workspace', async () => {
    daemon.list = list([job('collect-ovh')])
    const first = render()
    await waitFor(() => expect(section(first)).toBeTruthy())
    fireEvent.click(within(section(first)).getByTitle('Collapse Jobs'))
    expect(first.container.querySelector('[data-job-row]')).toBeNull()
    cleanup()
    resetJobsStoresForTests()
    const again = render()
    await waitFor(() => expect(section(again)).toBeTruthy())
    expect(within(section(again)).getByTitle('Expand Jobs')).toBeTruthy()
    expect(again.container.querySelector('[data-job-row]')).toBeNull()
  })

  it('jobs_changed for this workspace refetches; another workspace’s does not', async () => {
    daemon.list = list([job('collect-ovh')])
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const lists = (): number => daemon.calls.filter(([, r]) => r === 'jobs/list').length
    const before = lists()
    expect(bus.jobs.length).toBe(1)
    await act(async () => {
      bus.jobs[0]({ kind: 'jobs_changed', workspacePath: '/work/other', projectId: 'p-other' })
      await new Promise((r) => setTimeout(r, 300))
    })
    expect(lists()).toBe(before)
    daemon.list = list([job('collect-ovh'), job('new-one')])
    await act(async () => {
      bus.jobs[0]({ kind: 'jobs_changed', workspacePath: '/work/web-app', projectId: 'p-web' })
      await new Promise((r) => setTimeout(r, 300))
    })
    expect(lists()).toBe(before + 1)
    await waitFor(() => expect(section(view).querySelector('[data-jobs-count]')?.textContent).toBe('2'))
  })
})

describe('the job sheet', () => {
  it('shows facts, 20 runs, the selected run’s log with the 1 MB note, and confirms Remove in place', async () => {
    // The runs are minutes old and all "today" (the clock is pinned to noon
    // in beforeEach), so none reads as yesterday and widens the time column.
    daemon.list = list([job('collect-ovh')])
    const runs = [
      run({ id: 'a' }),
      run({ id: 'b', outcome: 'failed', exitCode: 1 }),
      run({ id: 'c', trigger: 'manual', startedBy: 'owner' }),
      run({ id: 'd', outcome: 'skipped_overlap', hasLog: false, slotAt: iso(30 * 60_000) }),
    ]
    daemon.show = {
      job: { ...job('collect-ovh'), runs, grants: [{ secret: 'OVH_KEY', delivery: 'env' }, { secret: 'OVH_SECRET', delivery: 'file' }] },
      canManage: true,
      canPauseAll: true,
    }
    daemon.log = { job: 'collect-ovh', run: runs[1], log: 'error: rate limited [k2v:OVH_KEY]\nexit 1', truncated: false, capped: true }
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    fireEvent.click(row(view, 'collect-ovh'))
    const sheet = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-testid="job-sheet"]')
      if (!el) throw new Error('expected the sheet')
      return el
    })
    expect(daemon.calls.find(([, r]) => r === 'jobs/show')?.[2]).toEqual({ workspace: 'p-web', name: 'collect-ovh', runs: 20 })
    // The title is the job's name, in mono (Design).
    const title = within(sheet).getByRole('heading', { name: 'collect-ovh' })
    expect(title.className).toContain('font-mono')
    // Mid-line, the schedule words start lowercase.
    expect(sheet.querySelector('[data-testid="dialog-head"]')?.textContent).toContain('in web-app · every 15m')
    expect(within(sheet).getByRole('switch').getAttribute('aria-label')).toBe('Run collect-ovh')
    await waitFor(() => expect(sheet.querySelectorAll('[data-job-run]').length).toBe(4))
    const facts = sheet.querySelector('[data-job-facts]') as HTMLElement
    expect(facts.textContent).toContain('./scripts/collect-ovh.sh')
    expect(facts.textContent).toContain('/work/web-app')
    expect(facts.textContent).toContain('10m')
    expect(sheet.querySelector('[data-job-secrets]')?.textContent).toBe('OVH_KEY in its environment · OVH_SECRET as a file')
    expect(facts.textContent).toMatch(/Added bythe agent, /)
    expect(sheet.querySelector('[data-job-run="c"]')?.textContent).toContain('Run by Owner')
    expect(sheet.querySelector('[data-job-run="b"]')?.textContent).toContain('exit 1')
    // Every run is today: the time column is the narrow one.
    expect(sheet.querySelector('[data-job-run="a"]')?.className).toContain('grid-cols-[7rem_4.5rem_')

    // Open the failed run's log.
    await act(async () => {
      fireEvent.click(sheet.querySelector('[data-job-run="b"]') as HTMLElement)
    })
    await waitFor(() => expect(sheet.querySelector('[data-job-log] pre')?.textContent).toContain('[k2v:OVH_KEY]'))
    expect(daemon.calls.filter(([, r]) => r === 'jobs/logs').at(-1)?.[2]).toEqual({ workspace: 'p-web', name: 'collect-ovh', run: 'b' })
    expect(sheet.querySelector('[data-job-log-note]')?.textContent).toBe('Secrets are hidden as [k2v:NAME]. Only the first 1 MB was kept.')

    // Remove… confirms in place, with the grants counted.
    fireEvent.click(within(sheet).getByText('Remove…'))
    const confirm = sheet.querySelector('[data-job-remove-confirm]') as HTMLElement
    expect(confirm.textContent).toContain('Remove collect-ovh? It stops a run in progress and takes away its 2 secret grants. You can’t undo this.')
    // Focus moves to Cancel, the safe choice, and back to Remove… after.
    expect(document.activeElement?.textContent).toBe('Cancel')
    fireEvent.click(within(confirm).getByText('Cancel'))
    expect(sheet.querySelector('[data-job-remove-confirm]')).toBeNull()
    expect(document.activeElement?.textContent).toBe('Remove…')
    fireEvent.click(within(sheet).getByText('Remove…'))
    await act(async () => {
      fireEvent.click(within(sheet.querySelector('[data-job-remove-confirm]') as HTMLElement).getByText('Remove job'))
    })
    expect(daemon.calls.find(([m, r]) => m === 'POST' && r === 'jobs/remove')?.[2]).toEqual({ workspace: 'p-web', name: 'collect-ovh' })
    await waitFor(() => expect(document.querySelector('[data-testid="job-sheet"]')).toBeNull())
  })

  it('a Member opens the sheet with facts, runs and logs and no controls', async () => {
    daemon.list = list([job('collect-ovh')], { canManage: false, canPauseAll: false })
    daemon.show = { job: { ...job('collect-ovh'), runs: [run()], grants: [] }, canManage: false, canPauseAll: false }
    daemon.log = { job: 'collect-ovh', run: run(), log: 'ok', truncated: false, capped: false }
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    fireEvent.click(row(view, 'collect-ovh'))
    const sheet = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-testid="job-sheet"]')
      if (!el) throw new Error('expected the sheet')
      return el
    })
    await waitFor(() => expect(sheet.querySelector('[data-job-log] pre')?.textContent).toBe('ok'))
    expect(sheet.querySelector('[data-job-secrets]')?.textContent).toBe('None')
    expect(sheet.querySelector('[data-job-log-note]')?.textContent).toBe('Secrets are hidden as [k2v:NAME].')
    expect(within(sheet).queryByText('Remove…')).toBeNull()
    expect(within(sheet).queryByText('Run now')).toBeNull()
    expect(within(sheet).queryByRole('switch')).toBeNull()
    expect(sheet.querySelector('[data-testid="dialog-foot"]')).toBeNull()
  })

  it('keeps keyboard focus inside while open and gives it back to the row on close', async () => {
    daemon.list = list([job('collect-ovh')])
    daemon.show = { job: { ...job('collect-ovh'), runs: [run()], grants: [] }, canManage: true, canPauseAll: true }
    daemon.log = { job: 'collect-ovh', run: run(), log: 'ok', truncated: false, capped: false }
    const view = render()
    await waitFor(() => expect(section(view)).toBeTruthy())
    const opener = row(view, 'collect-ovh')
    opener.focus()
    fireEvent.click(opener)
    const sheet = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-testid="job-sheet"]')
      if (!el) throw new Error('expected the sheet')
      return el
    })
    await waitFor(() => expect(sheet.querySelector('[data-job-log] pre')?.textContent).toBe('ok'))
    const box = sheet.parentElement as HTMLElement
    expect(box.contains(document.activeElement)).toBe(true)
    const stops = Array.from(box.querySelectorAll<HTMLElement>('button:not([disabled])'))
    const last = stops[stops.length - 1]
    last.focus()
    fireEvent.keyDown(last, { key: 'Tab' })
    expect(document.activeElement).toBe(stops[0])
    fireEvent.keyDown(stops[0], { key: 'Tab', shiftKey: true })
    expect(document.activeElement).toBe(last)
    await act(async () => {
      fireEvent.click(within(box).getByTestId('dialog-close'))
    })
    await waitFor(() => expect(document.querySelector('[data-testid="job-sheet"]')).toBeNull())
    expect(document.activeElement).toBe(row(view, 'collect-ovh'))
  })
})

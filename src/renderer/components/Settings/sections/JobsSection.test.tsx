// @vitest-environment jsdom
// Settings → Logs → Jobs (prd-heartbeat-when-v1 §15, K2 Design): the Beta
// page with "Your jobs" grouped by workspace, Pause all jobs for owners and
// admins, its own Recent runs, and the empty, paused, Member and older-server
// states. Fail loud: no skips.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, waitFor, within } from '@testing-library/react'

type Json = Record<string, unknown>
const daemon = vi.hoisted(() => ({
  list: null as Json | null,
  shows: {} as Record<string, Json>,
  calls: [] as Array<[string, string, unknown]>,
}))
const env = vi.hoisted(() => ({ supports: true, focus: null as string | null, projects: [] as Json[] }))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
    daemon.calls.push(['GET', route, params])
    if (route === 'jobs/list') {
      if (!daemon.list) throw new Error('no fake jobs list')
      return daemon.list
    }
    if (route === 'jobs/show') {
      const s = daemon.shows[String(params?.name)]
      if (!s) throw new Error(`no fake show for ${String(params?.name)}`)
      return s
    }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body?: unknown) => {
    daemon.calls.push(['POST', route, body])
    return { ok: true }
  }),
  RecoveringError: class RecoveringError extends Error {},
}))
vi.mock('@/stores/session-events', () => ({ onJobsChanged: () => () => undefined }))
vi.mock('@/kessel/server-scope', async (orig) => {
  const real = await orig<typeof import('@/kessel/server-scope')>()
  const scope = {
    id: 'test-settings',
    isPrimary: true,
    hostKey: 'local',
    connectionKey: 'local',
    isRemote: false,
    label: 'This computer',
    connectHost: () => null,
    isWindowHost: () => true,
    creds: async () => {
      throw new Error('real transport reached')
    },
    httpBase: async () => '',
    wsBase: async () => '',
    serverSupports: () => env.supports,
  }
  return { ...real, primaryScope: () => scope }
})
vi.mock('@/stores/projects', () => ({
  useProjectsStore: (sel: (s: { projects: unknown[] }) => unknown) => sel({ projects: env.projects }),
}))
vi.mock('@/stores/settings', () => {
  const state = () => ({ initialProjectId: env.focus, openSettings: vi.fn() })
  return { useSettingsStore: Object.assign((sel: (s: unknown) => unknown) => sel(state()), { getState: state }) }
})

import { JOBS_MANIFEST, JobsSection } from './JobsSection'
import { searchManifest } from '../searchManifest'
import { resetJobsStoresForTests } from '@/stores/jobs'
import { PRODUCT_NAME, CLI_NAME } from '@/lib/brand'

const SECRETS_LINE = 'Members can see every job’s command and logs, so keep secrets in the vault.'

const iso = (msAgo: number): string => new Date(Date.now() - msAgo).toISOString()

function run(over: Json = {}): Json {
  return {
    id: 'r1',
    startedAt: iso(124_000),
    endedAt: iso(120_000),
    outcome: 'ok',
    trigger: 'schedule',
    exitCode: 0,
    bytes: 1,
    startedBy: 'daemon',
    stoppedBy: null,
    slotAt: null,
    startError: null,
    hasLog: true,
    ...over,
  }
}

function job(name: string, ws: [string, string], over: Json = {}): Json {
  return {
    id: `id-${name}`,
    name,
    workspaceId: ws[0],
    workspace: ws[1],
    schedule: 'every 15m',
    scheduleText: 'Every 15m',
    command: `./${name}.sh`,
    argv: [`./${name}.sh`],
    cwd: '',
    timeoutSecs: 600,
    enabled: true,
    createdBy: 'owner',
    createdAt: iso(86_400_000),
    updatedBy: 'owner',
    updatedAt: iso(86_400_000),
    running: null,
    next: new Date(Date.now() + 14 * 60_000).toISOString(),
    lastRun: run(),
    ...over,
  }
}

const WEB: [string, string] = ['p-web', 'web-app']
const OPS: [string, string] = ['p-ops', 'ops']

function list(jobs: Json[], over: Json = {}): Json {
  return { jobs, paused: false, pausedBy: null, pausedAt: null, canManage: true, canPauseAll: true, ...over }
}

function runsFor(name: string): Json[] {
  return name === 'sync-prices'
    ? [run({ id: `${name}-1`, outcome: 'failed', exitCode: 1, startedAt: iso(60_000), endedAt: iso(55_000) })]
    : [run({ id: `${name}-1` })]
}

/** `jobs/list?all=1&runs=20`: each job carries its newest runs. The sheet
 *  still reads `show`. */
function seed(jobs: Json[], over: Json = {}): void {
  daemon.list = list(
    jobs.map((j) => ({ ...j, runs: runsFor(String(j.name)) })),
    over,
  )
  for (const j of jobs) {
    const name = String(j.name)
    daemon.shows[name] = {
      job: { ...j, runs: runsFor(name), grants: [] },
      canManage: over.canManage ?? true,
      canPauseAll: over.canPauseAll ?? true,
    }
  }
}

beforeEach(() => {
  daemon.list = null
  daemon.shows = {}
  daemon.calls = []
  env.supports = true
  env.focus = null
  env.projects = []
  resetJobsStoresForTests()
})

afterEach(() => {
  cleanup()
})

describe('Settings → Logs → Jobs', () => {
  it('has the Beta title and Design’s header line', async () => {
    seed([])
    const view = render(<JobsSection />)
    expect(view.getByRole('heading', { level: 2 }).textContent).toBe('JobsBeta')
    expect(view.getByText('Jobs run a script on a schedule, without an agent. Here you see every job on this server, pause or resume them, and find out why one didn’t run.')).toBeTruthy()
    await waitFor(() => expect(view.getByTestId('jobs-list-empty')).toBeTruthy())
  })

  it('groups every workspace’s jobs, with Pause all jobs for owners and admins and its own Recent runs', async () => {
    seed([job('collect-ovh', WEB), job('sync-prices', WEB), job('pull-reports', OPS)])
    const view = render(<JobsSection />)
    await waitFor(() => expect(view.container.querySelectorAll('[data-job-row]').length).toBe(3))
    expect(daemon.calls.find(([, r]) => r === 'jobs/list')?.[2]).toEqual({ all: 1, runs: 20 })
    // Steward + K2 Design (0.46.19): "Your jobs" says to keep secrets in the vault.
    expect(within(view.getByTestId('jobs-list')).getByText(SECRETS_LINE)).toBeTruthy()
    const groups = [...view.container.querySelectorAll<HTMLElement>('[data-jobs-workspace]')]
    expect(groups.map((g) => g.getAttribute('data-jobs-workspace'))).toEqual(['p-ops', 'p-web'])
    expect(groups[1].textContent).toContain('web-app2 jobs')
    expect(groups[0].textContent).toContain('ops1 job')
    expect(view.getByTestId('jobs-pause-all').textContent).toBe('Pause all jobs')

    // Recent runs: job runs only, newest first, in Design's words.
    await waitFor(() => expect(view.container.querySelectorAll('[data-job-run-row]').length).toBe(3))
    const runs = view.getByTestId('jobs-runs')
    expect(runs.textContent).toContain(`What ${PRODUCT_NAME} did each time a job was due, newest first. Open a run to see why.`)
    expect(runs.querySelector('[data-job-run-row]')?.textContent).toContain('sync-prices in web-appFailed (exit 1)')
    expect(within(runs).getByText('Problems (1)')).toBeTruthy()
    expect(runs.textContent).toContain('The last 3 runs. Updates every few seconds.')
    // One request for the jobs and their runs: no show per job.
    expect(daemon.calls.filter(([, r]) => r === 'jobs/show')).toEqual([])
    expect(daemon.calls.filter(([, r]) => r === 'jobs/list').length).toBe(1)

    await act(async () => {
      fireEvent.click(view.getByTestId('jobs-pause-all'))
    })
    expect(daemon.calls.find(([m, r]) => m === 'POST' && r === 'jobs/pause')?.[2]).toEqual({ all: true })
  })

  it('empty: Design’s words and no Pause all', async () => {
    seed([])
    const view = render(<JobsSection />)
    const empty = await waitFor(() => view.getByTestId('jobs-list-empty'))
    expect(empty.textContent).toContain('No jobs yet')
    expect(empty.textContent).toContain(`A job runs a script on a schedule, without an agent. Agents add them with ${CLI_NAME} job add; see ${CLI_NAME} study jobs.`)
    expect(view.queryByTestId('jobs-pause-all')).toBeNull()
    await waitFor(() => expect(view.getByTestId('jobs-runs-empty').textContent).toContain(`Each time a job is due, what ${PRODUCT_NAME} did shows here: ran, skipped or failed, and why.`))
  })

  it('all paused: the callout with Resume all jobs, and Run now off with the reason', async () => {
    seed([job('collect-ovh', WEB)], { paused: true, pausedBy: 'connect:admin', pausedAt: iso(60_000) })
    const view = render(<JobsSection />)
    const callout = await waitFor(() => {
      const el = view.container.querySelector<HTMLElement>('[data-jobs-paused]')
      if (!el) throw new Error('expected the paused callout')
      return el
    })
    expect(callout.textContent).toMatch(/^All jobs are paused, by admin at \d{1,2}:\d\d (AM|PM)\. None will run until an owner or admin resumes them\.Resume all jobs$/)
    // The callout holds Resume all jobs; the header doesn't repeat it.
    expect(view.queryByTestId('jobs-pause-all')).toBeNull()
    await act(async () => {
      fireEvent.click(within(callout).getByText('Resume all jobs'))
    })
    expect(daemon.calls.find(([m, r]) => m === 'POST' && r === 'jobs/resume')?.[2]).toEqual({ all: true })
    const runNow = within(view.container.querySelector('[data-job-row="collect-ovh"]') as HTMLElement).getByText('Run now') as HTMLButtonElement
    expect(runNow.disabled).toBe(true)
    expect(runNow.title).toBe('All jobs are paused, so this one can’t run now.')
    expect(view.container.querySelector('[data-job-row="collect-ovh"]')?.textContent).toContain('All jobs are paused')
  })

  it('a Member reads every job with no controls: no Pause all, Run now, ⋯ or switch', async () => {
    seed([job('collect-ovh', WEB), job('pull-reports', OPS)], { canManage: false, canPauseAll: false })
    const view = render(<JobsSection />)
    await waitFor(() => expect(view.container.querySelectorAll('[data-job-row]').length).toBe(2))
    expect(view.queryByTestId('jobs-pause-all')).toBeNull()
    expect(view.queryByText('Run now')).toBeNull()
    expect(view.queryByRole('switch')).toBeNull()
    expect(view.queryByLabelText(/More for/)).toBeNull()
    expect(view.container.querySelector('[data-job-row="collect-ovh"]')?.textContent).toContain('Ran 2m ago')
    // Steward + K2 Design (0.46.19): Members see the same vault line.
    expect(within(view.getByTestId('jobs-list')).getByText(SECRETS_LINE)).toBeTruthy()
  })

  it('a server without jobs-ui-v1 says it can’t list them yet, and is asked nothing', async () => {
    env.supports = false
    const view = render(<JobsSection />)
    expect(view.getByTestId('jobs-old-server').textContent).toContain('This server can’t list its jobs here yet')
    await act(async () => {})
    expect(daemon.calls).toEqual([])
  })

  it('opening a row shows its sheet, with the workspace’s folder when this window knows it', async () => {
    env.projects = [{ id: 'p-web', name: 'web-app', path: '/work/web-app', workspaces: [] }]
    seed([job('collect-ovh', WEB)])
    const view = render(<JobsSection />)
    await waitFor(() => expect(view.container.querySelector('[data-job-row="collect-ovh"]')).toBeTruthy())
    fireEvent.click(view.container.querySelector('[data-job-row="collect-ovh"]') as HTMLElement)
    const sheet = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-testid="job-sheet"]')
      if (!el) throw new Error('expected the sheet')
      return el
    })
    expect(sheet.querySelector('[data-job-facts]')?.textContent).toContain('Folder/work/web-app')
  })

  it('rows and runs take the keyboard ring; the switch names the job and its workspace; a paused job’s Run now says why', async () => {
    seed([job('collect-ovh', WEB), job('weekly-export', WEB, { enabled: false, next: null })])
    const view = render(<JobsSection />)
    await waitFor(() => expect(view.container.querySelectorAll('[data-job-row]').length).toBe(2))
    const r = view.container.querySelector('[data-job-row="collect-ovh"]') as HTMLElement
    expect(r.hasAttribute('data-k2-focus')).toBe(true)
    expect(within(r).getByRole('switch').getAttribute('aria-label')).toBe('Run collect-ovh in web-app')
    expect(within(r).getByLabelText('More for collect-ovh')).toBeTruthy()
    expect(r.querySelector('[data-job-status]')?.outerHTML).not.toContain('truncate')
    await waitFor(() => expect(view.container.querySelectorAll('[data-job-run-row]').length).toBe(2))
    for (const b of Array.from(view.container.querySelectorAll('[data-job-run-row] button'))) expect(b.hasAttribute('data-k2-focus')).toBe(true)
    const off = within(view.container.querySelector('[data-job-row="weekly-export"]') as HTMLElement).getByText('Run now') as HTMLButtonElement
    expect(off.disabled).toBe(true)
    expect(off.title).toBe('This job is paused, so it can’t run now. Turn it on first.')
  })
})

describe('Settings search finds the Jobs page', () => {
  // K2 Design (0.46.19): "secrets" and "vault" lead to the page that says
  // to keep them in the vault.
  it.each(['secrets', 'vault'])('%s', (word) => {
    expect(searchManifest(JOBS_MANIFEST, word).map((e) => e.id)).toEqual(['jobs.list'])
  })
})

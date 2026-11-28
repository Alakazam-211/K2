// @vitest-environment jsdom
// Heartbeat S4 (prd-heartbeat-firing-v1 HB26–HB30, T6): the drawer row
// renders the daemon's `nextFireAt` + `waitReason`. It does no schedule
// math, never shows a bare "now" or "0m 0s", and a server without
// `heartbeat-next-fire` shows the schedule text only. S5's wait copy
// (empty WAKEUP.md, invalid schedule) is kept. Fail loud — no skips, no
// daemon.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => {
    throw new Error('the row must not call the daemon while rendering')
  }),
  daemonCliPostQuery: vi.fn(async () => ({ success: true })),
}))
vi.mock('@/lib/heartbeat-launch', () => ({ launchHeartbeat: vi.fn(async () => undefined) }))
vi.mock('@/components/common/HeartbeatSessionPicker', () => ({ openHeartbeatTarget: vi.fn(async () => undefined) }))
vi.mock('@/stores/heartbeat-sessions', () => ({
  useHeartbeatSessionsStore: { getState: () => ({ refresh: vi.fn() }) },
}))

import { HeartbeatEntryRow, heartbeatToggleNeedsAdmin } from './HeartbeatEntry'
import { daemonCliGet, daemonCliPostQuery } from '@/lib/daemon-cli'
import { openHeartbeatTarget } from '@/components/common/HeartbeatSessionPicker'
import { setPoolStatusSource, type PoolHostStatus } from '@/lib/pool-hooks'
import type { HeartbeatEntry, HeartbeatRow } from '@/stores/heartbeat-sessions'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { fakeScope } from '@/test-utils/fake-scope'
import type { ServerScope } from '@/kessel/server-scope'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '../../../..')
const REASONS: string[] = JSON.parse(
  readFileSync(join(ROOT, 'crates/k2-core/src/heartbeats/fixtures/wait-reasons.json'), 'utf8'),
)

// Fixed local clock: 2026-10-07 14:00:00.
const NOW = new Date(2026, 9, 7, 14, 0, 0).getTime()
const iso = (t: number): string => new Date(t).toISOString()
const MIN = 60_000
const HOUR = 3_600_000

/** B: a server on a version with `heartbeat-next-fire`. */
const scopeNew: ServerScope = fakeScope('b.k2.dev')
/** C: a server older than `heartbeat-next-fire`. */
const scopeOld: ServerScope = {
  ...fakeScope('old.k2.dev'),
  serverSupports: (f) => f !== 'heartbeat-next-fire',
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval', 'setTimeout', 'clearTimeout'] })
  vi.setSystemTime(NOW)
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

function entry(row: Partial<HeartbeatRow>): HeartbeatEntry {
  return {
    row: {
      id: 'id',
      projectId: 'p',
      name: 'hb',
      frequency: 'hourly',
      specJson: JSON.stringify({ frequency: 'hourly', every_seconds: 900 }),
      // The daemon's words (k2-core's describer); the row prints them as-is.
      scheduleText: 'Every 15m',
      wakeupPath: '.k2/heartbeats/hb/WAKEUP.md',
      enabled: true,
      lastFired: null,
      lastSessionId: null,
      archivedAt: null,
      createdAt: Math.floor((NOW - 10_000) / 1000),
      ...row,
    },
    state: 'scheduled',
    liveTerminalId: null,
  }
}

function renderRow(e: HeartbeatEntry, scope: ServerScope = scopeNew): ReturnType<typeof renderInRoom> {
  return renderInRoom(
    testRoom({ tabs: {}, scope, isPrimary: false, localCommands: false }),
    <HeartbeatEntryRow entry={e} projectPath="/ws/proj" />,
  )
}

/** The status line's text (fails loudly when there is none). */
function statusText(view: ReturnType<typeof renderInRoom>): string {
  const el = view.container.querySelector('[data-heartbeat-status]')
  if (!el) throw new Error('expected a heartbeat status line')
  const text = el.textContent
  if (text === null) throw new Error('status line has no text')
  return text
}

describe('T6: the row renders the daemon next fire, never "now"', () => {
  it('a heartbeat that has never fired shows the daemon nextFireAt as a countdown', () => {
    // createdAt = now − 10 s, every 900 s → the daemon stores createdAt + 900.
    const view = renderRow(entry({ waitReason: 'scheduled', nextFireAt: iso(NOW - 10_000 + 900_000) }))
    expect(statusText(view)).toBe('Next run: in 14m 50s')
    expect(view.queryByText(/^now$/)).toBeNull()
    act(() => {
      vi.advanceTimersByTime(1000)
    })
    expect(statusText(view)).toBe('Next run: in 14m 49s')
  })

  it('reaching nextFireAt reads "firing…", not "now" or "0m 0s"', () => {
    const view = renderRow(entry({ waitReason: 'scheduled', nextFireAt: iso(NOW + 2000) }))
    expect(statusText(view)).toBe('Next run: in 2s')
    act(() => {
      vi.advanceTimersByTime(2000)
    })
    expect(statusText(view)).toBe('firing…')
    act(() => {
      vi.advanceTimersByTime(60_000)
    })
    expect(statusText(view)).toBe('firing…')
  })

  it('a later fire shows the daemon calendar label', () => {
    const view = renderRow(
      entry({
        frequency: 'daily',
        specJson: JSON.stringify({ frequency: 'daily', time: '07:00' }),
        waitReason: 'scheduled',
        nextFireAt: iso(new Date(2026, 9, 8, 7, 0).getTime()),
      }),
    )
    expect(statusText(view)).toBe('Next run: Tomorrow 7:00 AM')
  })

  it('an overdue row shows how late and the gate', () => {
    const view = renderRow(
      entry({
        waitReason: 'overdue',
        waitDetail: 'not_fired: the scheduler is ticking but has not fired this slot',
        nextFireAt: iso(NOW - 6 * MIN),
      }),
    )
    expect(statusText(view)).toBe('overdue 6m: scheduler ticking, slot not fired')
  })

  it('a server that stopped ticking says so, with how long', () => {
    const view = renderRow(
      entry({
        waitReason: 'no_ticks',
        waitDetail: 'no scheduler tick since x',
        waitSince: iso(NOW - 8 * HOUR),
        nextFireAt: iso(NOW - 7 * HOUR),
      }),
    )
    expect(statusText(view)).toBe('waiting: scheduler not ticking (8h)')
  })

  it('every wait_reason the daemon sends renders text, never "now" or "0m 0s"', () => {
    for (const reason of REASONS) {
      const disabled = reason.startsWith('disabled:')
      for (const next of [iso(NOW - 3 * MIN), iso(NOW), null]) {
        const view = renderRow(entry({ enabled: !disabled, waitReason: reason, nextFireAt: next }))
        const text = statusText(view)
        expect(text.length, `${reason} @ ${next}`).toBeGreaterThan(0)
        expect(text, `${reason} @ ${next}`).not.toMatch(/\bnow\b/)
        expect(text, `${reason} @ ${next}`).not.toMatch(/0m 0s|0m 00s/)
        expect(text, `${reason} @ ${next}`).not.toBe(`waiting: ${reason}`)
        cleanup()
      }
    }
  })
})

describe('S5 copy is kept', () => {
  it('an empty WAKEUP.md row stays enabled and says it is waiting', () => {
    const view = renderRow(entry({ waitReason: 'wakeup_empty', waitDetail: 'needs instructions', nextFireAt: iso(NOW + HOUR) }))
    expect(statusText(view)).toBe('waiting: WAKEUP.md is empty')
    expect(view.queryByText(/Next run/)).toBeNull()
    expect(view.getByRole('switch').getAttribute('aria-checked')).toBe('true')
  })

  it("Reggie's row reads invalid schedule with the daemon's detail", () => {
    const view = renderRow(
      entry({
        frequency: 'list',
        specJson: '{}',
        waitReason: 'schedule_error',
        waitDetail: "unknown frequency 'list'",
        scheduleError: "unknown frequency 'list'",
      }),
    )
    expect(statusText(view)).toBe("invalid schedule: unknown frequency 'list'")
  })
})

describe('HB30: a server older than heartbeat-next-fire', () => {
  it('shows the schedule text only: no countdown, no "now"', () => {
    // A stray nextFireAt from such a server is never shown.
    const view = renderRow(entry({ lastFired: iso(NOW - 20 * MIN), nextFireAt: iso(NOW - MIN) }), scopeOld)
    expect(view.getByText('Every 15m')).toBeTruthy()
    expect(view.container.querySelector('[data-heartbeat-status]')).toBeNull()
    expect(view.queryByText(/Next run|now|firing/)).toBeNull()
  })

  it('still names a stored schedule error', () => {
    const view = renderRow(entry({ scheduleError: 'bad spec' }), scopeOld)
    expect(statusText(view)).toBe('invalid schedule: bad spec')
  })
})

describe('HB26: the guesswork is gone', () => {
  it('HeartbeatEntry.tsx has no schedule math and no "now" literal', () => {
    const src = readFileSync(join(ROOT, 'src/renderer/components/HeartbeatsPanel/HeartbeatEntry.tsx'), 'utf8')
    expect(src).not.toContain('describeNextRun')
    expect(src).not.toContain('matchesScheduleDay')
    expect(src).not.toMatch(/return 'now'/)
    expect(src).toContain('<HeartbeatStatusLine')
  })
})

describe('0.46.6: pausing a heartbeat on another server needs an Admin there', () => {
  /** The connection pool's view of B, with this login's role (whoami). */
  function poolSays(role: string | null): () => void {
    const entries: Record<string, PoolHostStatus> = {
      [scopeNew.hostKey]: { reach: 'online', auth: 'ok', role, checkedAt: NOW },
    }
    return setPoolStatusSource({ getState: () => ({ entries }), subscribe: () => () => {} })
  }

  function toggle(view: ReturnType<typeof renderInRoom>): HTMLButtonElement {
    const el = view.container.querySelector('button[role="switch"]')
    if (!(el instanceof HTMLButtonElement)) throw new Error('expected the heartbeat toggle')
    return el
  }

  afterEach(() => {
    vi.mocked(daemonCliPostQuery).mockClear()
  })

  it('a Member in a room on B sees the toggle off with the hint, and a click sends nothing', async () => {
    const off = poolSays('member')
    try {
      const view = renderRow(entry({ enabled: true }))
      const t = toggle(view)
      expect(t.disabled).toBe(true)
      expect(t.title).toBe('An Admin can pause this heartbeat')
      expect(view.getByText('An Admin can pause this heartbeat')).toBeTruthy()
      await act(async () => {
        fireEvent.click(t)
      })
      expect(daemonCliPostQuery).not.toHaveBeenCalled()
      cleanup()
      const paused = renderRow(entry({ enabled: false }))
      expect(toggle(paused).disabled).toBe(true)
      expect(paused.getByText('An Admin can resume this heartbeat')).toBeTruthy()
    } finally {
      off()
    }
  })

  it('an Admin in a room on B toggles it as before', async () => {
    const off = poolSays('admin')
    try {
      const view = renderRow(entry({ enabled: true }))
      const t = toggle(view)
      expect(t.disabled).toBe(false)
      expect(view.queryByText(/An Admin can/)).toBeNull()
      await act(async () => {
        fireEvent.click(t)
      })
      expect(daemonCliPostQuery).toHaveBeenCalledTimes(1)
      expect(vi.mocked(daemonCliPostQuery).mock.calls[0]?.[1]).toBe('heartbeat/enable')
    } finally {
      off()
    }
  })

  it('the rule: the window\'s own server and a role not read yet leave it to the daemon', () => {
    expect(heartbeatToggleNeedsAdmin({ isPrimary: false }, 'member')).toBe(true)
    expect(heartbeatToggleNeedsAdmin({ isPrimary: false }, 'viewer')).toBe(true)
    expect(heartbeatToggleNeedsAdmin({ isPrimary: false }, 'admin')).toBe(false)
    expect(heartbeatToggleNeedsAdmin({ isPrimary: false }, 'owner')).toBe(false)
    expect(heartbeatToggleNeedsAdmin({ isPrimary: false }, null)).toBe(false)
    expect(heartbeatToggleNeedsAdmin({ isPrimary: true }, 'member')).toBe(false)
  })
})

describe('the live indicator', () => {
  it('a live heartbeat shows the braille spinner, hidden from screen readers', () => {
    const view = renderRow({ ...entry({}), state: 'live', liveTerminalId: 't1' })
    const spinner = view.container.querySelector('.braille-spinner')
    expect(spinner).not.toBeNull()
    expect(spinner?.getAttribute('aria-hidden')).toBe('true')
  })

  it('a row that isn’t live has no spinner', () => {
    const view = renderRow(entry({}))
    expect(view.container.querySelector('.braille-spinner')).toBeNull()
  })
})

// A wake-when heartbeat (prd-heartbeat-when-v1; K2 Design §4): the check's
// schedule words beside the name, the When line, the check's own status line
// in place of "Next run", and View log opening the heartbeat's sheet on the
// failed check (its runs read with checks=1).
describe('a wake-when row', () => {
  const at = (h: number, m: number): string => new Date(2026, 9, 7, h, m, 0).toISOString()
  const WHEN = {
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
    nextCheckAt: at(14, 5),
    running: null,
    lastCheck: { at: at(13, 58), result: 'nothing', exitCode: 1, durationMs: 400, runId: 'r9' },
    lastFoundAt: null,
    lastWokeAt: null,
    cooldownUntil: null,
    held: null,
    failures: 0,
    failingSince: null,
    allJobsPaused: false,
    grants: [],
    stateFile: '',
    status: 'last check 2m ago: nothing new',
  }
  const wakeWhen = (over: Record<string, unknown> = {}, row: Partial<HeartbeatRow> = {}): HeartbeatEntry =>
    entry({
      name: 'new-mail',
      frequency: 'when',
      specJson: JSON.stringify({ frequency: 'when' }),
      scheduleText: 'when its check finds something',
      waitReason: 'waiting_for_check',
      ...row,
      ...({ when: { ...WHEN, ...over } } as Partial<HeartbeatRow>),
    })

  it('shows "Checks every 5m", the When line and the check’s status, not "Next run"', () => {
    const view = renderRow(wakeWhen())
    expect(view.getByText('Checks every 5m')).toBeTruthy()
    expect(view.container.querySelector('[data-heartbeat-when]')?.textContent).toBe('When ./scripts/new-mail.sh finds something')
    expect(view.container.querySelector('[data-heartbeat-when-status]')?.textContent).toBe('Checked 2m ago: nothing new · Next check 2:05 PM')
    expect(view.container.querySelector('[data-heartbeat-status]')).toBeNull()
  })

  it('paused: the heartbeat’s own paused line, with the When line kept', () => {
    const view = renderRow(wakeWhen({}, { enabled: false, waitReason: 'disabled:user' }))
    expect(view.container.querySelector('[data-heartbeat-when]')).not.toBeNull()
    expect(view.container.querySelector('[data-heartbeat-when-status]')).toBeNull()
    expect(statusText(view)).toBe('disabled')
  })

  it('a missing check job is a problem line, with no schedule words beside the name', () => {
    const view = renderRow(entry({ name: 'new-mail', frequency: 'when', scheduleText: 'When', ...({ when: { missing: true } } as Partial<HeartbeatRow>) }))
    expect(view.container.querySelector('[data-heartbeat-when-status]')?.textContent).toBe('Its check job (new-mail.when) is missing.')
    expect(view.queryByText('When')).toBeNull()
  })

  it('the row and Launch take the keyboard ring; the When line is a named link', () => {
    const view = renderRow(wakeWhen())
    const row = view.container.querySelector('[role="button"][tabindex="0"]')
    expect(row?.hasAttribute('data-k2-focus')).toBe(true)
    expect(view.getByText('Launch').hasAttribute('data-k2-focus')).toBe(true)
    expect(view.getByRole('button', { name: 'Details for new-mail' }).hasAttribute('data-k2-focus')).toBe(true)
  })

  it('a running check: Checking now… with the live spinner', () => {
    const view = renderRow(wakeWhen({ running: 'r10' }))
    const st = view.container.querySelector('[data-heartbeat-when-status]')
    expect(st?.textContent).toBe('Checking now…')
    expect(st?.querySelector('.braille-spinner')).not.toBeNull()
  })

  it('View log opens the sheet on the failed check, without opening the chat', async () => {
    const before = vi.mocked(daemonCliGet).getMockImplementation()
    vi.mocked(openHeartbeatTarget).mockClear()
    vi.mocked(daemonCliGet).mockImplementation(async (_s: unknown, route: string) => {
      if (route === 'jobs/show') return { job: { id: 'j1', name: 'new-mail.when', runs: [] }, canManage: false, canPauseAll: false }
      throw new Error(`unexpected GET ${route}`)
    })
    try {
      const view = renderRow(wakeWhen({ failures: 3, lastCheck: { at: at(13, 50), result: 'failed', exitCode: 2, durationMs: 300, runId: 'r7' } }))
      expect(view.container.querySelector('[data-heartbeat-when-status]')?.textContent).toBe(
        'The check failed 3 times in a row (exit 2), so the agent was told. · View log',
      )
      await act(async () => {
        fireEvent.click(view.getByText('View log'))
      })
      expect(document.querySelector('[data-testid="heartbeat-when-sheet"]')).not.toBeNull()
      expect(vi.mocked(daemonCliGet).mock.calls[0]?.slice(1)).toEqual(['jobs/show', { workspace: 'p', name: 'new-mail.when', checks: 1, runs: 20 }])
      expect(vi.mocked(openHeartbeatTarget)).not.toHaveBeenCalled()
    } finally {
      vi.mocked(daemonCliGet).mockClear()
      if (before) vi.mocked(daemonCliGet).mockImplementation(before)
    }
  })
})

// @vitest-environment jsdom
// A wake-when heartbeat's When line and status line (K2 Design,
// jobs-beside-heartbeats §4): the command in mono, the status in the design's
// words with its tone, View log opening the failed run, Edit instructions
// when the find waits for instructions, no status while it's off, and the
// problem line when the check job is gone. Fail loud, no daemon.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render } from '@testing-library/react'
import { WakeWhenLines } from './WakeWhenLines'
import type { HeartbeatWhen } from '@/lib/heartbeat-when'

const NOW = new Date(2026, 10, 27, 15, 30, 0).getTime()
const at = (h: number, m: number): string => new Date(2026, 10, 27, h, m, 0).toISOString()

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
    stateFile: '',
    status: '',
    ...over,
  }
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval'] })
  vi.setSystemTime(NOW)
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

function status(c: HTMLElement): HTMLElement {
  const el = c.querySelector<HTMLElement>('[data-heartbeat-when-status]')
  if (!el) throw new Error('expected a wake-when status line')
  return el
}

describe('WakeWhenLines', () => {
  it('the When line names the command in mono, and opens the sheet', () => {
    const onOpen = vi.fn()
    const v = render(<WakeWhenLines when={when()} heartbeat="new-mail" enabled size="drawer" onOpen={onOpen} />)
    const line = v.container.querySelector('[data-heartbeat-when]')
    expect(line?.textContent).toBe('When ./scripts/new-mail.sh finds something')
    expect(v.getByText('./scripts/new-mail.sh').className).toContain('font-mono')
    fireEvent.click(v.getByText('./scripts/new-mail.sh'))
    expect(onOpen).toHaveBeenCalledWith(null)
    // A link: named for the heartbeat, the keyboard ring, underlined on hover.
    const open = v.getByRole('button', { name: 'Details for new-mail' })
    expect(open.hasAttribute('data-k2-focus')).toBe(true)
    expect(open.className).toContain('hover:underline')
    expect(open.className).toContain('cursor-pointer')
    expect(status(v.container).textContent).toBe('Checked 2m ago: nothing new · Next check 3:45 PM')
  })

  it('a failing check is warn, and View log opens the failed run', () => {
    const onOpen = vi.fn()
    const w = when({ failures: 3, lastCheck: { at: at(15, 20), result: 'failed', exitCode: 2, durationMs: 300, runId: 'r7' } })
    const v = render(<WakeWhenLines when={w} heartbeat="invoice-watch" enabled size="settings" onOpen={onOpen} />)
    const el = status(v.container)
    expect(el.dataset.heartbeatWhenStatus).toBe('warn')
    expect(el.textContent).toBe('The check failed 3 times in a row (exit 2), so the agent was told. · View log')
    expect(el.querySelector('[data-job-glyph="fail"]')).not.toBeNull()
    fireEvent.click(v.getByText('View log'))
    expect(onOpen).toHaveBeenCalledWith('r7')
  })

  it('held for instructions names the existing Edit instructions', () => {
    const edit = vi.fn()
    const w = when({ lastFoundAt: at(15, 8), held: { since: at(15, 8), bytes: 10, why: 'instructions', until: null } })
    const v = render(<WakeWhenLines when={w} heartbeat="new-mail" enabled size="settings" onEditInstructions={edit} />)
    expect(status(v.container).textContent).toBe(
      'Found something at 3:08 PM, but this heartbeat has no instructions, so it’s waiting. Edit its instructions.',
    )
    fireEvent.click(v.getByText('Edit its instructions'))
    expect(edit).toHaveBeenCalledTimes(1)
  })

  it('a running check: the live spinner and Checking now…, muted', () => {
    const w = when({ running: 'r10' })
    const v = render(<WakeWhenLines when={w} heartbeat="new-mail" enabled size="drawer" onOpen={vi.fn()} />)
    const el = status(v.container)
    expect(el.dataset.heartbeatWhenStatus).toBe('muted')
    expect(el.textContent).toBe('Checking now…')
    expect(el.querySelector('[data-heartbeat-when-checking].braille-spinner')).not.toBeNull()
    expect(el.querySelector('[data-job-glyph]')).toBeNull()
    // The run ends: the result words come back, no spinner.
    v.rerender(<WakeWhenLines when={when()} heartbeat="new-mail" enabled size="drawer" onOpen={vi.fn()} />)
    expect(status(v.container).textContent).toBe('Checked 2m ago: nothing new · Next check 3:45 PM')
    expect(v.container.querySelector('[data-heartbeat-when-checking]')).toBeNull()
  })

  it('all jobs paused reads muted', () => {
    const v = render(<WakeWhenLines when={when({ allJobsPaused: true })} heartbeat="new-mail" enabled size="drawer" />)
    expect(status(v.container).dataset.heartbeatWhenStatus).toBe('muted')
    expect(status(v.container).textContent).toBe('All jobs are paused, so the check isn’t running.')
  })

  it('off: the When line stays, the caller’s paused line speaks', () => {
    const v = render(<WakeWhenLines when={when()} heartbeat="new-mail" enabled={false} size="drawer" />)
    expect(v.container.querySelector('[data-heartbeat-when]')).not.toBeNull()
    expect(v.container.querySelector('[data-heartbeat-when-status]')).toBeNull()
  })

  it('a missing check job is a problem row', () => {
    const v = render(<WakeWhenLines when={{ missing: true }} heartbeat="new-mail" enabled size="drawer" />)
    expect(status(v.container).textContent).toBe('Its check job (new-mail.when) is missing.')
    expect(v.container.querySelector('[data-heartbeat-when]')).toBeNull()
  })
})

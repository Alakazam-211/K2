// @vitest-environment jsdom
// K5's first screen as brand k5 (0.47.3, the real K2 0.46.20 → K5 0.47.3
// switch): the takeover finished but the screen stayed on "Switching from
// K2…", because the takeover's call waited on the address book
// (connectHostsLoaded), which only ConnectionGate loads and this screen
// runs without. K5FirstScreen.test.tsx runs as brand k2, where that wait
// returned at once, so it missed it. Here: the restart after a finished
// switch, a failed restart (k11-restart-failed), and the watchdog
// (k11-still). The K.11 states and their words: K5FirstScreen.k11.test.tsx.
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))
vi.mock('@/lib/brand', async (orig) => ({ ...(await orig<typeof import('@/lib/brand')>()), BRAND_ID: 'k5' }))
// The first screen's address book: never loaded (no ConnectionGate).
vi.mock('@/stores/connect-host', async (orig) => ({
  ...(await orig<typeof import('@/stores/connect-host')>()),
  connectHostsLoaded: vi.fn(() => new Promise<void>(() => {})),
}))

import { invoke } from '@tauri-apps/api/core'
import K5FirstScreen, { WAIT_POLL_MS, WATCHDOG_MS } from './K5FirstScreen'
import { F } from '@/lib/k5-first/words'
import { BRAND_ID } from '@/lib/brand'
import { connectHostsLoaded } from '@/stores/connect-host'

let answer: (cmd: string, args?: unknown) => unknown

function calls(cmd: string): unknown[] {
  return vi.mocked(invoke).mock.calls.filter((c) => c[0] === cmd).map((c) => c[1])
}

function platform(value: string): void {
  Object.defineProperty(window.navigator, 'platform', { value, configurable: true })
}

function phase(): string | null {
  return screen.getByTestId('k5-first-screen').getAttribute('data-phase')
}

/** Linux: Switch from K2, the password, Confirm. */
async function confirmOnLinux(): Promise<void> {
  platform('Linux x86_64')
  render(<K5FirstScreen />)
  fireEvent.click(screen.getByTestId('k5-first-switch'))
  fireEvent.change(screen.getByLabelText(F.loginPassword), { target: { value: 'right horse' } })
  await act(async () => {
    fireEvent.submit(screen.getByTestId('k5-first-password'))
  })
}

/** A promise that never settles: a call still running (or a restart that
 *  worked: the process exits and the call never answers). */
const never = (): Promise<never> => new Promise<never>(() => {})

beforeEach(() => {
  vi.mocked(invoke).mockReset()
  vi.mocked(connectHostsLoaded).mockClear()
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => answer(cmd, args))
  answer = (cmd) => {
    throw new Error(`unexpected invoke ${cmd}`)
  }
})

/** The screen's two reads when it opens: no failed switch, K2 not armed. */
function opening(cmd: string): unknown {
  if (cmd === 'k5_switch_failed') return null
  if (cmd === 'k5_switch_wait') return { state: 'waiting' }
  return undefined
}
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('a finished switch starts the app again (brand k5)', () => {
  it('runs as brand k5 here', () => {
    expect(BRAND_ID).toBe('k5')
  })

  it('a Mac: armed, done, then restart_app exactly once, with the address book never loaded', async () => {
    vi.useFakeTimers()
    platform('MacIntel')
    let armed = false
    answer = (cmd) => {
      if (cmd === 'k5_switch_failed') return null
      if (cmd === 'k5_switch_wait') return { state: armed ? 'armed' : 'waiting' }
      if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
      if (cmd === 'k5_home_choose') return null
      if (cmd === 'restart_app') return never()
      throw new Error(`unexpected invoke ${cmd}`)
    }
    render(<K5FirstScreen />)
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    armed = true
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WAIT_POLL_MS)
    })
    expect(calls('k5_takeover_start')).toEqual([{ password: null }])
    expect(calls('restart_app')).toHaveLength(1)
    expect(connectHostsLoaded).not.toHaveBeenCalled()
    expect(calls('k5_import_record')).toEqual([])
  })

  it('Linux: done, then restart_app exactly once', async () => {
    answer = (cmd) => {
      if (opening(cmd) !== undefined) return opening(cmd)
      if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
      if (cmd === 'restart_app') return never()
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    expect(calls('k5_takeover_start')).toEqual([{ password: 'right horse' }])
    expect(calls('restart_app')).toHaveLength(1)
    expect(connectHostsLoaded).not.toHaveBeenCalled()
  })

  it('the restart fails: k11-restart-failed, whose Restart K5 tries again', async () => {
    let restarts = 0
    answer = (cmd) => {
      if (opening(cmd) !== undefined) return opening(cmd)
      if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
      if (cmd === 'restart_app') {
        restarts++
        if (restarts === 1) throw 'relaunch failed'
        return never()
      }
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    expect(phase()).toBe('reopen')
    expect(screen.queryByTestId('k5-first-working')).toBe(null)
    expect(screen.getByTestId('k5-first-title').textContent).toBe(F.doneTitle)
    expect(screen.getByTestId('k5-first-reopen').textContent).toContain(F.restartFailed)
    // The switch is done: nothing goes back to the choice.
    expect(screen.queryByTestId('k5-first-switch')).toBe(null)
    const open = screen.getByTestId('k5-first-open')
    expect(open.textContent).toBe(F.restart)
    await act(async () => {
      fireEvent.click(open)
    })
    expect(calls('restart_app')).toHaveLength(2)
  })
})

describe('the watchdog on Switching from K2…', () => {
  it('the record says finished: restart_app (the restart was lost)', async () => {
    vi.useFakeTimers()
    answer = (cmd) => {
      // The takeover's call never answers, as in the field.
      if (cmd === 'k5_takeover_start') return never()
      if (cmd === 'k5_takeover_status') return { finished: true, started: true }
      if (cmd === 'restart_app') return never()
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    expect(phase()).toBe('working')
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS - 1)
    })
    expect(calls('k5_takeover_status')).toEqual([])
    expect(calls('restart_app')).toEqual([])
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1)
    })
    expect(calls('k5_takeover_status')).toHaveLength(1)
    expect(calls('restart_app')).toHaveLength(1)
    // Still no app: the watchdog asks again and restarts again.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS)
    })
    expect(calls('k5_takeover_status')).toHaveLength(2)
    expect(calls('restart_app')).toHaveLength(2)
    expect(connectHostsLoaded).not.toHaveBeenCalled()
  })

  it('the record says not finished: k11-still, with Restart K5 and no Back', async () => {
    vi.useFakeTimers()
    let finishTakeover: (a: { outcome: string; detail: string }) => void = () => {
      throw new Error('the takeover never started')
    }
    answer = (cmd) => {
      if (opening(cmd) !== undefined) return opening(cmd)
      if (cmd === 'k5_takeover_start') return new Promise((r) => (finishTakeover = r))
      if (cmd === 'k5_takeover_status') return { finished: false, started: true }
      if (cmd === 'restart_app') return never()
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS)
    })
    expect(calls('k5_takeover_status')).toHaveLength(1)
    expect(calls('restart_app')).toEqual([])
    expect(phase()).toBe('still')
    expect(screen.getByTestId('k5-first-title').textContent).toBe(F.stillTitle)
    expect(screen.getByTestId('k5-first-still').textContent).toContain(F.stillBody)
    expect(screen.getByTestId('k5-first-still').textContent).toContain(F.stillHint)
    expect(screen.getByTestId('k5-first-open').textContent).toBe(F.restart)
    expect(screen.queryByText('Back')).toBe(null)
    // The switch fails late: back to the choice with k11-undone, no restart.
    await act(async () => {
      finishTakeover({ outcome: 'rolled-back', detail: 'x' })
    })
    expect(phase()).toBe('choice')
    expect(screen.getByTestId('k5-first-note-text').textContent).toBe(F.undone)
    expect(calls('restart_app')).toEqual([])
  })

  it('not finished, and the switch call already answered: still no Back; Restart K5 restarts', async () => {
    vi.useFakeTimers()
    answer = (cmd) => {
      if (opening(cmd) !== undefined) return opening(cmd)
      if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
      if (cmd === 'k5_takeover_status') return { finished: false, started: true }
      // The restart hangs: the call neither exits nor answers.
      if (cmd === 'restart_app') return never()
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    expect(calls('restart_app')).toHaveLength(1)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS)
    })
    expect(phase()).toBe('still')
    expect(screen.queryByText('Back')).toBe(null)
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-open'))
    })
    expect(calls('restart_app')).toHaveLength(2)
  })

  it('the record can\'t be read: Still switching, never a restart on a guess', async () => {
    vi.useFakeTimers()
    answer = (cmd) => {
      if (opening(cmd) !== undefined) return opening(cmd)
      if (cmd === 'k5_takeover_start') return never()
      if (cmd === 'k5_takeover_status') throw 'the progress record can\'t be read'
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS)
    })
    expect(phase()).toBe('still')
    expect(calls('restart_app')).toEqual([])
  })

  it('a switch that answers before the watchdog never asks the record', async () => {
    vi.useFakeTimers()
    answer = (cmd) => {
      if (opening(cmd) !== undefined) return opening(cmd)
      if (cmd === 'k5_takeover_start') return { outcome: 'rolled-back', detail: 'x' }
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await confirmOnLinux()
    expect(phase()).toBe('choice')
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS * 2)
    })
    expect(calls('k5_takeover_status')).toEqual([])
  })
})

describe('static guard: the first screen\'s takeover never waits on the address book', () => {
  const here = dirname(fileURLToPath(import.meta.url))
  const screenSrc = readFileSync(join(here, 'K5FirstScreen.tsx'), 'utf8')
  const applySrc = readFileSync(join(here, '..', '..', 'lib', 'k5-k2-import-apply.ts'), 'utf8')

  /** The body of `export async function <name>(` / `export function <name>(`. */
  function body(src: string, name: string): string {
    const at = src.search(new RegExp(`export (async )?function ${name}\\(`))
    expect(at, `${name} not found`).toBeGreaterThanOrEqual(0)
    const open = src.indexOf('{\n', at)
    const end = src.indexOf('\n}\n', open)
    expect(end, `${name}'s end not found`).toBeGreaterThan(open)
    return src.slice(open, end)
  }

  it('startK2Takeover only asks k5_takeover_start', () => {
    const b = body(applySrc, 'startK2Takeover')
    expect(b).toContain("'k5_takeover_start'")
    for (const bad of ['applyK2Import', 'connectHostsLoaded', 'loaded(', 'defaultStore']) expect(b).not.toContain(bad)
  })

  it('the screen neither imports nor calls the address book or the import', () => {
    // Comments may name them; code may not.
    const code = screenSrc
      .split('\n')
      .filter((l) => !l.trim().startsWith('//') && !l.trim().startsWith('*') && !l.trim().startsWith('/**'))
      .join('\n')
    for (const bad of ['connectHostsLoaded', 'applyK2Import', 'connect-host', 'hydrateFromDisk']) expect(code).not.toContain(bad)
  })
})

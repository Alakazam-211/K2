// @vitest-environment jsdom
// K5's first screen beside an idle K2 home: Switch from K2
// with its one confirm (Linux: the login password here; a Mac: K2's own,
// then the takeover once K2 armed it), or Start fresh.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))

import { invoke } from '@tauri-apps/api/core'
import K5FirstScreen, { WAIT_POLL_MS } from './K5FirstScreen'
import { F } from '@/lib/k5-first/words'
import { firstScreenWaiting, K5FirstScreenLazy } from '@/lib/k5-first/entry'
import { BRAND_ID } from '@/lib/brand'

let answer: (cmd: string, args?: unknown) => unknown

function calls(cmd: string): unknown[] {
  return vi.mocked(invoke).mock.calls.filter((c) => c[0] === cmd).map((c) => c[1])
}

function platform(value: string): void {
  Object.defineProperty(window.navigator, 'platform', { value, configurable: true })
}

beforeEach(() => {
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => answer(cmd, args))
  answer = (cmd) => {
    if (cmd === 'k5_switch_failed') return null
    if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
    if (cmd === 'restart_app' || cmd === 'k5_home_choose') return null
    throw new Error(`unexpected invoke ${cmd}`)
  }
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('Linux: Switch from K2 asks the login password once', () => {
  beforeEach(() => platform('Linux x86_64'))

  it('one password field, Confirm with your password, then the takeover and a restart', async () => {
    render(<K5FirstScreen />)
    fireEvent.click(screen.getByTestId('k5-first-switch'))
    expect(screen.getByTestId('k5-first-password')).toBeTruthy()
    expect(screen.getByTestId('k5-first-confirm').textContent).toBe(F.confirmWithPassword)
    expect(document.querySelectorAll('input[type=password]')).toHaveLength(1)
    // Linux never opens K2: K5 takes over itself.
    expect(calls('k5_home_choose')).toEqual([])
    const input = screen.getByLabelText(F.loginPassword) as HTMLInputElement
    fireEvent.change(input, { target: { value: 'right horse' } })
    await act(async () => {
      fireEvent.submit(screen.getByTestId('k5-first-password'))
    })
    expect(calls('k5_takeover_start')).toEqual([{ password: 'right horse' }])
    expect(calls('restart_app')).toHaveLength(1)
  })

  it('a wrong password changes nothing and asks again, with the plain line', async () => {
    answer = (cmd) => {
      if (cmd === 'k5_switch_failed') return null
      if (cmd === 'k5_takeover_start') throw 'Not confirmed, so nothing was changed.'
      throw new Error(`unexpected invoke ${cmd}`)
    }
    render(<K5FirstScreen />)
    fireEvent.click(screen.getByTestId('k5-first-switch'))
    fireEvent.change(screen.getByLabelText(F.loginPassword), { target: { value: 'wrong horse' } })
    await act(async () => {
      fireEvent.submit(screen.getByTestId('k5-first-password'))
    })
    expect(calls('k5_takeover_start')).toHaveLength(1)
    expect(calls('restart_app')).toEqual([])
    expect(screen.getByTestId('k5-first-password')).toBeTruthy()
    // The field is cleared.
    expect((screen.getByLabelText(F.loginPassword) as HTMLInputElement).value).toBe('')
    expect(screen.getByTestId('k5-first-password-note').textContent).toBe('Not confirmed, so nothing was changed.')
  })
})

describe('a Mac: Switch from K2 is K2\'s own confirm, then the takeover', () => {
  beforeEach(() => platform('MacIntel'))

  it('opens K2, waits for its arm, then takes over with no prompt of its own and restarts', async () => {
    vi.useFakeTimers()
    let armed = false
    answer = (cmd) => {
      if (cmd === 'k5_switch_failed') return null
      if (cmd === 'k5_switch_wait') return { state: armed ? 'armed' : 'waiting' }
      if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
      if (cmd === 'restart_app' || cmd === 'k5_home_choose') return null
      throw new Error(`unexpected invoke ${cmd}`)
    }
    render(<K5FirstScreen />)
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(calls('k5_home_choose')).toEqual([{ choice: 'switch' }])
    expect(screen.getByTestId('k5-first-waiting')).toBeTruthy()
    expect(document.querySelectorAll('input[type=password]')).toHaveLength(0)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WAIT_POLL_MS)
    })
    expect(calls('k5_takeover_start')).toEqual([])
    armed = true
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WAIT_POLL_MS)
    })
    expect(calls('k5_takeover_start')).toEqual([{ password: null }])
    expect(calls('restart_app')).toHaveLength(1)
  })

  it('K2 cancelled: back to the choice with k11-cancelled, nothing changed', async () => {
    vi.useFakeTimers()
    let pressed = false
    answer = (cmd) => {
      if (cmd === 'k5_switch_failed') return null
      if (cmd === 'k5_switch_wait') return { state: pressed ? 'cancelled' : 'waiting' }
      if (cmd === 'k5_home_choose') return null
      throw new Error(`unexpected invoke ${cmd}`)
    }
    render(<K5FirstScreen />)
    pressed = true
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WAIT_POLL_MS)
    })
    expect(screen.getByTestId('k5-first-switch')).toBeTruthy()
    expect(screen.getByTestId('k5-first-note-text').textContent).toBe(F.cancelled)
    expect(screen.getByTestId('k5-first-note').getAttribute('data-tone')).toBe('info')
    expect(calls('k5_takeover_start')).toEqual([])
  })
})

describe('Start fresh and the other brands', () => {
  it('Start fresh asks first (k11-fresh-confirm), then records the choice and takes nothing over', async () => {
    platform('Linux x86_64')
    render(<K5FirstScreen />)
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-fresh'))
    })
    expect(calls('k5_home_choose')).toEqual([])
    expect(screen.getByRole('dialog').textContent).toContain(F.freshConfirmBody)
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-fresh-confirm-button'))
    })
    expect(calls('k5_home_choose')).toEqual([{ choice: 'fresh' }])
    expect(calls('k5_takeover_start')).toEqual([])
  })

  it('no confirm on the screen names the vault password', () => {
    for (const w of Object.values(F)) expect(w.toLowerCase()).not.toContain('vault password')
  })

  it('a build of another brand has no first screen and never waits on it', async () => {
    // The tests build brand k2's renderer (brand.generated.ts): the entry
    // folds to nothing there.
    expect(BRAND_ID).toBe('k2')
    expect(K5FirstScreenLazy).toBe(null)
    expect(await firstScreenWaiting()).toBe(false)
    expect(calls('k5_home_waiting')).toEqual([])
  })
})

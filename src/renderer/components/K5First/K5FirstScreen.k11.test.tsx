// @vitest-environment jsdom
// K5's first screen as K.11 draws it (K5 Design, the restart flow, 0.47.5):
// each state's words word for word (this app named by PRODUCT_NAME), the
// new Start fresh confirm, the already-armed check, the last failed
// switch's reason when the screen opens, and K2's raw code never on screen.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))
vi.mock('@/lib/brand', async (orig) => ({ ...(await orig<typeof import('@/lib/brand')>()), BRAND_ID: 'k5' }))

import { invoke } from '@tauri-apps/api/core'
import K5FirstScreen, { HANDING_POLL_MS, WAIT_POLL_MS, WATCHDOG_MS } from './K5FirstScreen'
import { F, updateK2First } from '@/lib/k5-first/words'
import { PRODUCT_NAME, SUPPORT_EMAIL } from '@/lib/brand'

const P = PRODUCT_NAME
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

function title(): string | null {
  return screen.getByTestId('k5-first-title').textContent
}

function noteText(): string | null {
  return screen.getByTestId('k5-first-note-text').textContent
}

const never = (): Promise<never> => new Promise<never>(() => {})

/** Every answer a Mac screen needs, with `over` taking precedence. */
function mac(over: Record<string, (args?: unknown) => unknown> = {}): void {
  platform('MacIntel')
  answer = (cmd, args) => {
    if (over[cmd]) return over[cmd](args)
    if (cmd === 'k5_switch_failed') return null
    if (cmd === 'k5_switch_wait') return { state: 'waiting' }
    if (cmd === 'k5_home_choose') return null
    if (cmd === 'restart_app') return never()
    throw new Error(`unexpected invoke ${cmd}`)
  }
}

/** Open the screen and let its two reads answer. */
async function open(props: { unfinished?: boolean } = {}): Promise<void> {
  await act(async () => {
    render(<K5FirstScreen {...props} />)
  })
}

/** Switch from K2, then let the wait poll once. */
async function switchAndPoll(): Promise<void> {
  await act(async () => {
    fireEvent.click(screen.getByTestId('k5-first-switch'))
  })
  await act(async () => {
    await vi.advanceTimersByTimeAsync(WAIT_POLL_MS)
  })
}

beforeEach(() => {
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => answer(cmd, args))
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('the words, word for word as K.11.2', () => {
  it('every state\'s title, line and buttons', () => {
    expect(F.titleMac).toBe('K2 is on this Mac')
    expect(F.titleOther).toBe('K2 is on this computer')
    expect(`${F.switchLead} ${F.switchBodyMac}`).toBe(`Switch from K2: confirm once in K2, and ${P} takes over your server list, sign-ins and vault, then restarts.`)
    expect(`${F.freshLead} ${F.freshBody}`).toBe(`Start fresh: ${P} starts empty, and K2 stays as it is.`)
    expect([F.fresh, F.switchFromK2]).toEqual(['Start fresh', 'Switch from K2'])
    expect([F.freshConfirmTitle, F.freshConfirmBody]).toEqual(['Start fresh?', 'K2 stays as it is, but you can’t switch from it later.'])
    expect(F.confirmInK2Title).toBe('Confirm the switch in K2')
    expect(`${F.stepOneBefore}${F.stepOneBold}${F.stepOneAfter}`).toBe(`In K2, choose Download ${P}. It uses this copy, so nothing downloads.`)
    expect(F.stepTwo).toBe('Confirm with Touch ID or your password.')
    expect(F.carriesOn).toBe(`${P} carries on by itself.`)
    expect(F.waitingForK2).toBe('Waiting for K2…')
    expect([F.switchingTitle, F.switchingBody]).toEqual(['Switching from K2…', `K2 closes while ${P} takes over. Then ${P} restarts by itself.`])
    expect([F.doneTitle, F.restartFailed, F.restart]).toEqual(['The switch is done', `${P} couldn’t restart by itself.`, `Restart ${P}`])
    expect([F.stillTitle, F.stillBody, F.stillHint]).toEqual([
      'Still switching from K2…',
      `This is taking longer than usual. ${P} restarts by itself when it’s done.`,
      `You can also restart ${P} now: it finishes the switch, or undoes it, as it opens.`,
    ])
    expect([F.unfinishedTitle, F.unfinishedBody, F.unfinishedSafe, F.unfinishedHelp]).toEqual([
      'The switch from K2 isn’t finished',
      `${P} couldn’t finish the switch, or put K2 back as it was. Each time ${P} opens, it tries again to put K2 back.`,
      'Nothing of yours was deleted: K2 is still on this computer with your chats and settings, and your agents’ own folders weren’t touched.',
      `If it stops here again, tell us what happened: write to ${SUPPORT_EMAIL}.`,
    ])
  })

  it('only K2 is written out: this app\'s name always comes from PRODUCT_NAME', async () => {
    const { readFileSync } = await import('node:fs')
    const { dirname, join } = await import('node:path')
    const { fileURLToPath } = await import('node:url')
    const src = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'lib', 'k5-first', 'words.ts'), 'utf8')
    const code = src.split('\n').filter((l) => !/^\s*(\/\/|\*|\/\*\*)/.test(l))
    expect(code.filter((l) => /\bK5\b/.test(l))).toEqual([])
  })
})

describe('k11-choice and k11-fresh-confirm', () => {
  it('a Mac: the title, both lines, both buttons, the marks and the bar\'s mark', async () => {
    mac()
    await open()
    expect(phase()).toBe('choice')
    expect(title()).toBe(F.titleMac)
    const choice = screen.getByTestId('k5-first-choice').textContent
    expect(choice).toContain(`${F.switchLead} ${F.switchBodyMac}`)
    expect(choice).toContain(`${F.freshLead} ${F.freshBody}`)
    expect(screen.getByRole('button', { name: 'Start fresh' })).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Switch from K2' })).toBeTruthy()
    expect(screen.getByTestId('k5-first-marks').querySelectorAll('img')).toHaveLength(2)
    expect(screen.getByTestId('k5-first-bar-mark')).toBeTruthy()
    expect(screen.queryByTestId('k5-first-note')).toBe(null)
  })

  it("guard: the marks keep the logos' own corner, a fifth of their size, as the other half of the switch draws the pair", async () => {
    mac()
    await open()
    const marks = [...screen.getByTestId('k5-first-marks').querySelectorAll('img')]
    expect(marks.map((m) => m.style.borderRadius)).toEqual(['13px', '13px'])
    // No corner role: a container's corner cuts into the artwork.
    for (const m of marks) expect(m.className).not.toMatch(/rounded/)
    const { renderToStaticMarkup } = await import('react-dom/server')
    const { BridgeMarks } = await import('../K5Bridge/BridgeMarks')
    expect(renderToStaticMarkup(<BridgeMarks size={64} />).match(/border-radius:13px/g)).toHaveLength(2)
  })

  it('Linux: "this computer", and the confirm is the login password', async () => {
    platform('Linux x86_64')
    answer = (cmd) => {
      if (cmd === 'k5_switch_failed') return null
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await open()
    expect(title()).toBe(F.titleOther)
    expect(screen.getByTestId('k5-first-choice').textContent).toContain(F.switchBodyLinux)
    // Linux has no K2 arm: the screen never asks the wait.
    expect(calls('k5_switch_wait')).toEqual([])
  })

  it('Start fresh asks first; Cancel and Esc change nothing; Start fresh in the dialog chooses', async () => {
    mac()
    await open()
    fireEvent.click(screen.getByTestId('k5-first-fresh'))
    expect(phase()).toBe('fresh-confirm')
    const dialog = screen.getByRole('dialog')
    expect(dialog.textContent).toContain(F.freshConfirmTitle)
    expect(dialog.textContent).toContain(F.freshConfirmBody)
    fireEvent.click(screen.getByTestId('k5-first-fresh-cancel'))
    expect(phase()).toBe('choice')
    fireEvent.click(screen.getByTestId('k5-first-fresh'))
    fireEvent.keyDown(document, { key: 'Escape' })
    expect(phase()).toBe('choice')
    expect(calls('k5_home_choose')).toEqual([])
    fireEvent.click(screen.getByTestId('k5-first-fresh'))
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-fresh-confirm-button'))
    })
    expect(calls('k5_home_choose')).toEqual([{ choice: 'fresh' }])
    expect(calls('k5_takeover_start')).toEqual([])
  })
})

describe('k11-confirm-in-k2 and k11-switching (a Mac)', () => {
  it('the steps, the wait, Cancel back to the choice with no line', async () => {
    vi.useFakeTimers()
    mac()
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(phase()).toBe('waiting')
    expect(title()).toBe(F.confirmInK2Title)
    // guard: the two steps' numbers are cut chips in Terminal, like every other small label.
    const steps = [...screen.getByTestId('k5-first-waiting').querySelectorAll<HTMLElement>('ol [data-k2-chamfer]')]
    expect(steps.map((el) => [el.textContent, el.dataset.k2Chamfer])).toEqual([['1', 'chip'], ['2', 'chip']])
    expect(screen.getByTestId('k5-first-screen').innerHTML).not.toContain('rounded-full')
    const w = screen.getByTestId('k5-first-waiting').textContent ?? ''
    for (const line of [`${F.stepOneBefore}${F.stepOneBold}${F.stepOneAfter}`, F.stepTwo, F.carriesOn, F.waitingForK2]) expect(w).toContain(line)
    fireEvent.click(screen.getByTestId('k5-first-cancel'))
    expect(phase()).toBe('choice')
    expect(screen.queryByTestId('k5-first-note')).toBe(null)
  })

  it('armed: k11-switching, its title and line, no buttons', async () => {
    vi.useFakeTimers()
    let pressed = false
    mac({ k5_switch_wait: () => ({ state: pressed ? 'armed' : 'waiting' }), k5_takeover_start: () => never() })
    await open()
    pressed = true
    await switchAndPoll()
    expect(phase()).toBe('working')
    expect(title()).toBe(F.switchingTitle)
    expect(screen.getByTestId('k5-first-working').textContent).toBe(F.switchingBody)
    expect(screen.queryAllByRole('button')).toEqual([])
  })

  it('K2 already armed when the screen opened (answer 4): Switch from K2 takes over at once, no bounce to K2', async () => {
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_takeover_start: () => ({ outcome: 'done', detail: '' }) })
    await open()
    expect(calls('k5_switch_wait')).toHaveLength(1)
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(calls('k5_home_choose')).toEqual([])
    expect(calls('k5_takeover_start')).toEqual([{ password: null }])
    expect(calls('restart_app')).toHaveLength(1)
  })

  it('not armed when it opened: K2 opens (the confirm there), as before', async () => {
    mac()
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(calls('k5_home_choose')).toEqual([{ choice: 'switch' }])
    expect(calls('k5_takeover_start')).toEqual([])
  })
})

describe('the returns to the choice, each with its Callout', () => {
  const waits: [string, string, 'info' | 'warn'][] = [
    ['cancelled', 'The switch was cancelled in K2.', 'info'],
    ['timed-out', 'The switch didn’t start in K2 within 10 minutes.', 'info'],
    ['k2-closed', 'K2 was closed before the switch started.', 'info'],
    ['expired', `K2 stopped waiting for ${P}.`, 'info'],
  ]
  it.each(waits)('wait %s', async (state, text, tone) => {
    vi.useFakeTimers()
    let pressed = false
    mac({ k5_switch_wait: () => ({ state: pressed ? state : 'waiting' }) })
    await open()
    pressed = true
    await switchAndPoll()
    expect(phase()).toBe('choice')
    expect(noteText()).toBe(text)
    expect(screen.getByTestId('k5-first-note').getAttribute('data-tone')).toBe(tone)
    expect(screen.getByRole('button', { name: 'Switch from K2' })).toBeTruthy()
  })

  it('k11-k2-stopped: the reason clause, never K2\'s raw code', async () => {
    vi.useFakeTimers()
    let pressed = false
    mac({ k5_switch_wait: () => (pressed ? { state: 'failed', reason: 'peer-check:flags', code: 'k5-not-genuine', item: null } : { state: 'waiting' }) })
    await open()
    pressed = true
    await switchAndPoll()
    expect(phase()).toBe('choice')
    expect(noteText()).toBe(`The switch stopped: K2 couldn’t confirm that this copy of ${P} is genuine.`)
    expect(screen.getByTestId('k5-first-screen').textContent).not.toContain('peer-check')
  })

  it('k11-k2-stopped with a code K.11 has no clause: "The switch stopped in K2.", raw code nowhere', async () => {
    vi.useFakeTimers()
    let pressed = false
    mac({ k5_switch_wait: () => (pressed ? { state: 'failed', reason: 'some-new-k2-code', code: 'unexpected' } : { state: 'waiting' }) })
    await open()
    pressed = true
    await switchAndPoll()
    expect(noteText()).toBe('The switch stopped in K2.')
    expect(screen.getByTestId('k5-first-screen').textContent).not.toContain('some-new-k2-code')
  })

  it('k11-undone: rolled back by the takeover', async () => {
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_takeover_start: () => ({ outcome: 'rolled-back', detail: 'start-new: the engine said x' }) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(phase()).toBe('choice')
    expect(noteText()).toBe(`The switch didn’t finish, so ${P} put K2 back as it was.`)
    expect(screen.getByTestId('k5-first-screen').textContent).not.toContain('the engine said')
  })

  it('k11-refused: the generic line, never the engine\'s text; and when the call throws', async () => {
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_takeover_start: () => ({ outcome: 'refused', detail: 'the plan names no daemon job' }) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(noteText()).toBe(`${P} couldn’t start the switch, so nothing was changed.`)
    expect(screen.getByTestId('k5-first-screen').textContent).not.toContain('daemon job')
    cleanup()
    vi.mocked(invoke).mockClear()
    mac({
      k5_switch_wait: () => ({ state: 'armed' }),
      k5_takeover_start: () => {
        throw 'this app runs from a temporary place; install it first'
      },
    })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(noteText()).toBe(`Move ${P} to your Applications folder, then open it again.`)
  })

  it('Linux: a refusal the call throws (not the password) goes back to the choice', async () => {
    platform('Linux x86_64')
    answer = (cmd) => {
      if (cmd === 'k5_switch_failed') return null
      if (cmd === 'k5_takeover_start') throw 'an AppImage can\'t take over'
      throw new Error(`unexpected invoke ${cmd}`)
    }
    await open()
    fireEvent.click(screen.getByTestId('k5-first-switch'))
    fireEvent.change(screen.getByLabelText(F.loginPassword), { target: { value: 'right horse' } })
    await act(async () => {
      fireEvent.submit(screen.getByTestId('k5-first-password'))
    })
    expect(phase()).toBe('choice')
    expect(noteText()).toBe(F.refused)
  })
})

describe('the last failed switch when the screen opens (answer 2)', () => {
  it('K2 refused it: its reason line on the choice', async () => {
    mac({ k5_switch_failed: () => ({ code: 'k5-too-old', item: null, fromK2: true, rollbackIncomplete: false, at: 1, k2Bridge: '0.46.20' }) })
    await open()
    expect(calls('k5_switch_failed')).toHaveLength(1)
    expect(noteText()).toBe(`The switch stopped: this copy of ${P} is older than K2 accepts.`)
  })

  it('K2 too old: the update line leads and Switch from K2 goes quiet, still in its place and pressable', async () => {
    mac({ k5_switch_failed: () => ({ code: 'k2-too-old', item: null, fromK2: false, rollbackIncomplete: false, at: 1, k2Bridge: '0.46.21' }) })
    await open()
    expect(noteText()).toBe(updateK2First('0.46.21'))
    const sw = screen.getByTestId('k5-first-switch') as HTMLButtonElement
    expect(sw.className).toContain('bg-transparent')
    expect(sw.className).not.toContain('accent-fill')
    expect(sw.disabled).toBe(false)
    expect(sw.textContent).toBe(F.switchFromK2)
    const row = [...sw.parentElement!.querySelectorAll('button')].map((b) => b.getAttribute('data-testid'))
    expect(row).toEqual(['k5-first-fresh', 'k5-first-switch'])
    await act(async () => {
      fireEvent.click(sw)
    })
    expect(phase()).toBe('waiting')
  })

  it('any other note keeps Switch from K2 the main button', async () => {
    mac({ k5_switch_failed: () => ({ code: 'k5-too-old', item: null, fromK2: true, rollbackIncomplete: false, at: 1, k2Bridge: '0.46.21' }) })
    await open()
    expect(screen.getByTestId('k5-first-switch').className).toContain('accent-fill')
  })

  it('a switch pressed before the read answers keeps its own state', async () => {
    let answerRead: (v: unknown) => void = () => {
      throw new Error('never read')
    }
    mac({ k5_switch_failed: () => new Promise((r) => (answerRead = r)) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    await act(async () => {
      answerRead({ code: 'undone', fromK2: false, rollbackIncomplete: false })
    })
    expect(phase()).toBe('waiting')
    expect(screen.queryByTestId('k5-first-note')).toBe(null)
  })
})

describe('k11-unfinished', () => {
  it('the takeover\'s rollback-incomplete: its title, line and Restart K5', async () => {
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_takeover_start: () => ({ outcome: 'rollback-incomplete', detail: 'start-new: x; not undone: y' }) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(phase()).toBe('unfinished')
    expect(title()).toBe(F.unfinishedTitle)
    expect(screen.getByTestId('k5-first-unfinished').textContent).toContain(F.unfinishedBody)
    // What is safe, then where to get help, then Restart K5 (still the one button, the main one).
    const lines = [...screen.getByTestId('k5-first-unfinished').querySelectorAll('p')].map((p) => p.textContent)
    expect(lines).toEqual([F.unfinishedBody, F.unfinishedSafe, F.unfinishedHelp])
    expect(screen.getByTestId('k5-first-unfinished').querySelectorAll('button')).toHaveLength(1)
    expect(screen.getByTestId('k5-first-open').className).toContain('accent-fill')
    expect(screen.getByTestId('k5-first-screen').textContent).not.toContain('not undone')
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: F.restart }))
    })
    expect(calls('restart_app')).toHaveLength(1)
  })

  it('the launch\'s hold: the same state, and the screen reads nothing', async () => {
    mac()
    await open({ unfinished: true })
    expect(phase()).toBe('unfinished')
    expect(title()).toBe(F.unfinishedTitle)
    expect(screen.getByTestId('k5-first-unfinished-safe').textContent).toBe(F.unfinishedSafe)
    expect(screen.getByTestId('k5-first-unfinished-help').textContent).toBe(F.unfinishedHelp)
    expect(calls('k5_switch_failed')).toEqual([])
    expect(calls('k5_switch_wait')).toEqual([])
  })

  it('a restart that fails leaves k11-unfinished as it is', async () => {
    mac({
      restart_app: () => {
        throw 'relaunch failed'
      },
    })
    await open({ unfinished: true })
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-open'))
    })
    expect(phase()).toBe('unfinished')
  })
})

describe('the switch waits for K2 to hand over (a Mac)', () => {
  it('says so while it waits, and the watchdog doesn\'t call it stuck', async () => {
    vi.useFakeTimers()
    let waiting = true
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_takeover_start: () => never(), k5_switch_waiting_for_k2: () => waiting, k5_takeover_status: () => ({ finished: false, started: true }) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(screen.getByTestId('k5-first-working').textContent).toBe(F.switchingBody)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(HANDING_POLL_MS)
    })
    expect(screen.getByTestId('k5-first-working').textContent).toBe(F.handingOver)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS * 2)
    })
    expect(phase()).toBe('working')
    expect(calls('k5_takeover_status')).toEqual([])
    waiting = false
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS)
    })
    expect(phase()).toBe('still')
  })

  it('gave up: the choice, with what to do next', async () => {
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_switch_waiting_for_k2: () => false, k5_takeover_start: () => ({ outcome: 'rolled-back', detail: 'receive-handover: k2-not-handed-over: x' }) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    expect(phase()).toBe('choice')
    expect(noteText()).toBe(F.notHandedOver)
  })
})

describe('k11-still has no Back (the watchdog)', () => {
  it('Restart K5 only, quiet', async () => {
    vi.useFakeTimers()
    mac({ k5_switch_wait: () => ({ state: 'armed' }), k5_takeover_start: () => never(), k5_takeover_status: () => ({ finished: false, started: true }) })
    await open()
    await act(async () => {
      fireEvent.click(screen.getByTestId('k5-first-switch'))
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(WATCHDOG_MS)
    })
    expect(phase()).toBe('still')
    expect(screen.getAllByRole('button').map((b) => b.textContent)).toEqual([F.restart])
  })
})

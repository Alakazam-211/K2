// @vitest-environment jsdom
// Settings → Accessibility: each macOS permission in one card row with its
// status and one action. Full Disk Access has four answers (all, some folders,
// none, can't tell). The page asks macOS when it opens and once per return to
// the front, never on a timer; a failed read is said once, and a failed open on
// its row.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, waitFor, fireEvent, cleanup, within, act } from '@testing-library/react'

const invoke = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke }))

import { PermissionsSection, PERMISSIONS_MANIFEST } from './PermissionsSection'

type Disk = 'all' | 'some' | 'none' | 'unknown'
type Status = { fullDiskAccess: Disk; accessibility: boolean; microphone: boolean }
let status: Status | Error
let requestReply: unknown
let requestError: string | null

function setUp(): void {
  invoke.mockImplementation(async (cmd: string) => {
    if (cmd === 'permissions_get_status') {
      if (status instanceof Error) throw status.message
      return status
    }
    if (requestError) throw requestError
    return requestReply
  })
}

const row = (id: string): HTMLElement => {
  const el = document.querySelector<HTMLElement>(`[data-settings-id="permissions-${id}"]`)
  if (!el) throw new Error(`no row ${id}`)
  return el
}
const statusOf = (id: string): string | null =>
  row(id).querySelector('[data-permission-status]')?.getAttribute('data-permission-status') ?? null

/** Full Disk Access after its button, every answer but some folders. */
const FULL_DISK_AFTER =
  'In System Settings, go to Privacy & Security → Full Disk Access and turn on K2. If K2 isn’t in the list, click + below it and choose K2 from Applications. If macOS asks whether to choose folders instead, it’s your choice. We suggest Bypass System Protections, so your agents can work anywhere on this Mac. Choose Folders is enough for workspaces inside the folders you pick. This row updates when you come back to K2.'

const asked = (): number => invoke.mock.calls.filter(([cmd]) => cmd === 'permissions_get_status').length
const disk = (fullDiskAccess: Disk): Status => ({ fullDiskAccess, accessibility: true, microphone: true })

let hidden = false
const send = (what: 'focus' | 'blur' | 'visible' | 'hidden'): void => {
  if (what === 'focus' || what === 'blur') {
    window.dispatchEvent(new Event(what))
    return
  }
  hidden = what === 'hidden'
  document.dispatchEvent(new Event('visibilitychange'))
}
/** Another app comes to the front, then this window again. */
const leaveAndReturn = async (): Promise<void> => {
  await act(async () => send('blur'))
  await act(async () => send('focus'))
}

beforeEach(() => {
  hidden = false
  Object.defineProperty(document, 'hidden', { configurable: true, get: () => hidden })
  vi.spyOn(document, 'hasFocus').mockReturnValue(true)
  status = disk('none')
  requestReply = null
  requestError = null
  invoke.mockReset()
  setUp()
})
afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  Reflect.deleteProperty(document, 'hidden')
  vi.useRealTimers()
})

describe('PermissionsSection', () => {
  it('shows each permission with its status and an action only where one is needed', async () => {
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('microphone')).toBe('allowed'))
    expect(statusOf('full-disk-access')).toBe('not-allowed')
    expect(statusOf('accessibility')).toBe('allowed')
    expect(statusOf('apple-events')).toBe('unknown')
    expect(statusOf('local-network')).toBe('unknown')
    expect(within(row('full-disk-access')).getByText('Not allowed')).toBeTruthy()
    expect(within(row('apple-events')).getByText('Can’t tell')).toBeTruthy()

    // Allowed rows have nothing to press; the rest open System Settings.
    expect(within(row('microphone')).queryByRole('button')).toBeNull()
    expect(within(row('accessibility')).queryByRole('button')).toBeNull()
    expect(within(row('full-disk-access')).getByRole('button').textContent).toBe('Open System Settings')
    expect(within(row('local-network')).getByRole('button').textContent).toBe('Open System Settings')

    // Can't tell is explained once, under the card, not on every row.
    expect(screen.getByTestId('permissions-cant-tell').textContent).toBe(
      'Automation and Local Network always show Can’t tell: macOS doesn’t let apps check them. Open System Settings to see whether K2 has them.',
    )
    expect(screen.queryByText(/TCC|Fn-Fn|Programmatic|Apple Events/)).toBeNull()
    expect(document.body.textContent).not.toMatch(/—/)
  })

  it('offers Allow… for a microphone that is not allowed, and says when macOS is asking', async () => {
    status = { fullDiskAccess: 'none', accessibility: false, microphone: false }
    requestReply = { granted: false, openedSettings: false }
    render(<PermissionsSection />)
    const button = await waitFor(() => within(row('microphone')).getByRole('button', { name: 'Allow…' }))
    fireEvent.click(button)
    await waitFor(() =>
      expect(within(row('microphone')).getByRole('status').textContent).toBe(
        'macOS is asking you now. Choose Allow in its window, and this row updates when you’re back in K2.',
      ),
    )
    expect(invoke).toHaveBeenCalledWith('permissions_request_microphone')
    status = { fullDiskAccess: 'none', accessibility: false, microphone: true }
    await leaveAndReturn()
    expect(statusOf('microphone')).toBe('allowed')
    expect(row('microphone').textContent).toMatch(/Microphone is on\. Nothing else to do\./)
  })

  const ANSWERS: [Disk, kind: string, word: string, dot: string, line: string | null, button: 'none' | 'filled' | 'quiet'][] = [
    ['all', 'allowed', 'Allowed', 'ok', null, 'none'],
    ['some', 'some', 'Some folders', 'neutral', 'K2 can open workspaces in the folders you allowed under Privacy & Security → Files & Folders. For your agents to work anywhere on this Mac, turn on Full Disk Access for K2.', 'quiet'],
    ['none', 'not-allowed', 'Not allowed', 'warn', 'Workspaces in Documents, Downloads, Desktop or iCloud Drive may not open.', 'filled'],
    ['unknown', 'unknown', 'Can’t tell', 'neutral', 'K2 couldn’t check this one. System Settings shows what it can open.', 'quiet'],
  ]
  it.each(ANSWERS)('guard: Full Disk Access, %s: its word, dot, line and button', async (answer, kind, word, dot, line, button) => {
    status = disk(answer)
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe(kind))
    const el = row('full-disk-access')
    expect(el.querySelector('[data-permission-status]')?.textContent).toBe(word)
    expect(el.querySelector('[data-health-dot]')?.getAttribute('data-health-dot')).toBe(dot)
    for (const [, , , , other] of ANSWERS) if (other) expect([other, el.textContent?.includes(other)]).toEqual([other, other === line])
    // A row nobody can check always has the quiet button: the same one, or the filled one.
    const quiet = within(row('local-network')).getByRole('button').className
    const b = within(el).queryByRole('button')
    expect(b === null ? 'none' : b.className === quiet ? 'quiet' : 'filled').toBe(button)
    if (b) expect(b.textContent).toBe('Open System Settings')
    // It speaks of the two rows macOS never answers for, whatever this one says.
    expect(screen.getByTestId('permissions-cant-tell').textContent).toMatch(/^Automation and Local Network always show Can’t tell/)
  })

  it('guard: after its button, each row says where to go and when it updates', async () => {
    status = { fullDiskAccess: 'none', accessibility: false, microphone: false }
    requestReply = { granted: false, openedSettings: true }
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('microphone')).toBe('not-allowed'))
    const go = (name: string): string => `In System Settings, go to Privacy & Security → ${name} and turn on K2.`
    const back = 'This row updates when you come back to K2.'
    const never =
      'If K2 isn’t listed yet, macOS asks you the first time it’s needed. macOS doesn’t tell apps about this one, so this row stays at Can’t tell.'
    const WANT: [id: string, text: string][] = [
      ['microphone', `${go('Microphone')} ${back}`],
      ['full-disk-access', FULL_DISK_AFTER],
      ['accessibility', `${go('Accessibility')} ${back}`],
      ['apple-events', `${go('Automation')} ${never}`],
      ['local-network', `${go('Local Network')} ${never}`],
    ]
    for (const [id, text] of WANT) {
      fireEvent.click(within(row(id)).getByRole('button'))
      await waitFor(() => expect([id, within(row(id)).queryByRole('status')?.textContent]).toEqual([id, text]))
    }
  })

  it('opens System Settings, then shows Allowed when the window comes back', async () => {
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('not-allowed'))
    fireEvent.click(within(row('full-disk-access')).getByRole('button', { name: 'Open System Settings' }))
    await waitFor(() => expect(within(row('full-disk-access')).getByRole('status')).toBeTruthy())
    expect(invoke).toHaveBeenCalledWith('permissions_request_full_disk_access')
    // Back with nothing changed: the line stays.
    await leaveAndReturn()
    expect(within(row('full-disk-access')).getByRole('status').textContent).toMatch(/turn on K2/)

    status = disk('all')
    await leaveAndReturn()
    expect(statusOf('full-disk-access')).toBe('allowed')
    expect(within(row('full-disk-access')).queryByRole('button')).toBeNull()
    expect(row('full-disk-access').textContent).toMatch(/Full Disk Access is on\. Nothing else to do\./)
  })

  it.each<[Disk, string]>([
    ['none', FULL_DISK_AFTER],
    ['unknown', FULL_DISK_AFTER],
    ['some', 'In System Settings, go to Privacy & Security → Full Disk Access and turn on K2. This row updates when you come back to K2.'],
  ])('guard: Full Disk Access at %s, after its button: how to add K2, and that folders instead are the person’s choice, unless some are allowed already', async (answer, want) => {
    status = disk(answer)
    render(<PermissionsSection />)
    // The rows show once macOS has answered.
    fireEvent.click(await waitFor(() => within(row('full-disk-access')).getByRole('button')))
    const line = await waitFor(() => within(row('full-disk-access')).getByRole('status').textContent ?? '')
    expect([answer, line]).toEqual([answer, want])
  })

  it.each<[string, unknown]>([
    ['still not allowed', { fullDiskAccess: 'none', accessibility: true, microphone: false }],
    ['a read that fails', new Error('busy')],
    ['a wrong shape', {}],
  ])('guard: "macOS is asking you now" ends with the first answer after a return (%s)', async (_name, answer) => {
    status = { fullDiskAccess: 'none', accessibility: true, microphone: false }
    requestReply = { granted: false, openedSettings: false }
    render(<PermissionsSection />)
    const line = (): string | null | undefined => within(row('microphone')).queryByRole('status')?.textContent
    fireEvent.click(await waitFor(() => within(row('microphone')).getByRole('button', { name: 'Allow…' })))
    // The question the button asks is answered while macOS's window is up: not the end.
    await waitFor(() => expect([asked(), line()]).toEqual([2, expect.stringMatching(/^macOS is asking you now/)]))
    await act(async () => send('blur'))
    expect(line()).toMatch(/^macOS is asking you now/)
    status = answer as typeof status
    await act(async () => send('focus'))
    expect([asked(), statusOf('microphone'), line()]).toEqual([
      3,
      'not-allowed',
      'In System Settings, go to Privacy & Security → Microphone and turn on K2. This row updates when you come back to K2.',
    ])
  })

  it('guard: some folders is not "is on", and the line of the step before goes', async () => {
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('not-allowed'))
    fireEvent.click(within(row('full-disk-access')).getByRole('button'))
    await waitFor(() => expect(within(row('full-disk-access')).getByRole('status')).toBeTruthy())
    status = disk('some')
    await leaveAndReturn()
    expect(statusOf('full-disk-access')).toBe('some')
    expect(row('full-disk-access').textContent).not.toMatch(/is on|turn on K2/)
  })

  it('guard: no timer: nothing is asked while the page just stays open', async () => {
    vi.useFakeTimers()
    render(<PermissionsSection />)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000)
    })
    expect(statusOf('full-disk-access')).toBe('not-allowed')
    expect(asked()).toBe(1)
  })

  it.each<[string, ('focus' | 'blur' | 'visible' | 'hidden')[]]>([
    ['focus alone', ['blur', 'focus']],
    ['visible alone', ['hidden', 'visible']],
    ['focus, then visible', ['blur', 'hidden', 'focus', 'visible']],
    ['visible, then focus', ['blur', 'hidden', 'visible', 'focus']],
    ['focus twice', ['blur', 'focus', 'focus']],
  ])('guard: one question per return to the front (%s)', async (_name, events) => {
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('not-allowed'))
    for (const round of [1, 2]) {
      // Each event on its own, with time for an answer in between.
      for (const e of events) await act(async () => send(e))
      expect([round, asked()]).toEqual([round, 1 + round])
    }
  })

  it('guard: seen behind another window is not back: it asks once it is in front', async () => {
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('not-allowed'))
    for (const e of ['blur', 'hidden', 'visible'] as const) await act(async () => send(e))
    expect(asked()).toBe(1)
    await act(async () => send('focus'))
    expect(asked()).toBe(2)
  })

  describe('a slow macOS', () => {
    let answers: ((s: unknown) => void)[]
    beforeEach(() => {
      answers = []
      invoke.mockImplementation((cmd: string) => (cmd === 'permissions_get_status' ? new Promise((resolve) => answers.push(resolve)) : Promise.resolve(null)))
    })

    it('guard: a return asks nothing while a question is out, and once it is answered', async () => {
      render(<PermissionsSection />)
      await leaveAndReturn()
      await leaveAndReturn()
      expect(asked()).toBe(1)
      await act(async () => answers[0](disk('none')))
      expect(asked()).toBe(2)
      await act(async () => answers[1](disk('all')))
      expect(statusOf('full-disk-access')).toBe('allowed')
      expect(asked()).toBe(2)
    })

    it('guard: "macOS is asking you now" outlives a return from before the button', async () => {
      const mic = { fullDiskAccess: 'none', accessibility: true, microphone: false }
      invoke.mockImplementation((cmd: string) =>
        cmd === 'permissions_get_status' ? new Promise((resolve) => answers.push(resolve)) : Promise.resolve({ granted: false, openedSettings: false }),
      )
      render(<PermissionsSection />)
      await act(async () => answers[0](mic))
      await leaveAndReturn()
      await act(async () => {
        fireEvent.click(within(row('microphone')).getByRole('button'))
      })
      await act(async () => answers[1](mic))
      await act(async () => answers[2](mic))
      expect(within(row('microphone')).getByRole('status').textContent).toMatch(/^macOS is asking you now/)
      await leaveAndReturn()
      await act(async () => answers[3](mic))
      expect(within(row('microphone')).getByRole('status').textContent).toMatch(/^In System Settings/)
    })

    it('guard: a late answer never takes the place of a newer one', async () => {
      render(<PermissionsSection />)
      await act(async () => answers[0](disk('none')))
      await leaveAndReturn()
      // The button asks again without waiting for the return's question.
      await act(async () => {
        fireEvent.click(within(row('full-disk-access')).getByRole('button'))
      })
      expect(asked()).toBe(3)
      await act(async () => answers[2](disk('all')))
      await act(async () => answers[1](disk('none')))
      expect(statusOf('full-disk-access')).toBe('allowed')
    })
  })

  it('guard: an answer of the wrong shape counts as none: Can’t tell at first, later the last good one stays', async () => {
    const WRONG: unknown[] = [{}, null, 'all', [], { ...disk('all'), fullDiskAccess: true }, { ...disk('all'), fullDiskAccess: 'most' }, { ...disk('all'), microphone: 'yes' }]
    for (const wrong of WRONG) {
      status = wrong as Status
      render(<PermissionsSection />)
      await screen.findByTestId('permissions-read-failed')
      expect([wrong, statusOf('full-disk-access'), statusOf('microphone')]).toEqual([wrong, 'unknown', 'unknown'])
      // Said once, above the card.
      expect(row('full-disk-access').textContent).not.toMatch(/couldn’t check/)
      cleanup()
    }
    status = disk('some')
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('some'))
    for (const wrong of [...WRONG, new Error('busy')]) {
      status = wrong as Status
      await leaveAndReturn()
      expect([statusOf('full-disk-access'), screen.queryByTestId('permissions-read-failed')]).toEqual(['some', null])
    }
  })

  it('guard: a screen reader hears a status change once, and nothing on a return without one', async () => {
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('not-allowed'))
    const said = screen.getByTestId('permissions-said')
    expect([said.getAttribute('role'), said.textContent]).toEqual(['status', ''])
    let changes = 0
    const watch = new MutationObserver((list) => (changes += list.length))
    watch.observe(said, { childList: true, characterData: true, subtree: true })
    await leaveAndReturn()
    expect([said.textContent, changes]).toEqual(['', 0])
    status = disk('some')
    await leaveAndReturn()
    expect([said.textContent, changes]).toEqual(['Full Disk Access: Some folders.', 1])
    await leaveAndReturn()
    await leaveAndReturn()
    expect(changes).toBe(1)
    // With its line below, Allowed is still said in one place only.
    fireEvent.click(within(row('full-disk-access')).getByRole('button'))
    await waitFor(() => expect(within(row('full-disk-access')).getByRole('status')).toBeTruthy())
    status = disk('all')
    await leaveAndReturn()
    expect([said.textContent, changes]).toEqual(['Full Disk Access: Allowed.', 2])
    expect(within(row('full-disk-access')).queryByRole('status')).toBeNull()
    watch.disconnect()
  })

  it('says once when macOS could not be read, shows Can’t tell, and tries again', async () => {
    status = new Error('permission check is not available here')
    render(<PermissionsSection />)
    const banner = await screen.findByTestId('permissions-read-failed')
    expect(banner.textContent).toMatch(/couldn.t read these permissions/)
    expect(banner.textContent).toMatch(/Reason: permission check is not available here\./)
    for (const id of ['microphone', 'full-disk-access', 'accessibility', 'apple-events', 'local-network']) {
      expect(statusOf(id)).toBe('unknown')
    }
    expect(screen.queryByTestId('permissions-cant-tell')).toBeNull()

    status = disk('all')
    fireEvent.click(within(banner).getByRole('button', { name: 'Try again' }))
    await waitFor(() => expect(screen.queryByTestId('permissions-read-failed')).toBeNull())
    expect(statusOf('microphone')).toBe('allowed')
  })

  it('says on the row when System Settings would not open', async () => {
    requestError = 'failed to open System Settings: no such app'
    render(<PermissionsSection />)
    await waitFor(() => expect(statusOf('full-disk-access')).toBe('not-allowed'))
    fireEvent.click(within(row('full-disk-access')).getByRole('button', { name: 'Open System Settings' }))
    const alert = await waitFor(() => within(row('full-disk-access')).getByRole('alert'))
    expect(alert.textContent).toMatch(/Couldn.t open System Settings\. Open it yourself, then go to Privacy & Security → Full Disk Access\./)
    expect(alert.textContent).toMatch(/Reason: failed to open System Settings: no such app\./)
    // Turned on by hand: the old refusal goes with the old status.
    status = disk('all')
    await leaveAndReturn()
    expect(within(row('full-disk-access')).queryByRole('alert')).toBeNull()
  })

  it('shows a loading card until macOS answers', async () => {
    invoke.mockImplementation(() => new Promise(() => {}))
    render(<PermissionsSection />)
    expect(screen.getByTestId('permissions-loading').textContent).toMatch(/Checking permissions/)
  })

  it('keeps the search entries plain', () => {
    expect(PERMISSIONS_MANIFEST.map((e) => e.label)).toEqual([
      'Microphone',
      'Full Disk Access',
      'Accessibility',
      'Automation',
      'Local Network',
    ])
    for (const e of PERMISSIONS_MANIFEST) expect(e.description).not.toMatch(/TCC|~\/|Programmatic|LAN/)
  })

  it('guard: Full Disk Access says what agents can reach, the same in the row and in search', async () => {
    const said = 'So your agents can work anywhere on this Mac, including Documents, Downloads, Desktop and iCloud Drive.'
    expect(PERMISSIONS_MANIFEST.find((e) => e.id === 'permissions-full-disk-access')?.description).toBe(said)
    render(<PermissionsSection />)
    await waitFor(() => expect(within(row('full-disk-access')).getByText(said)).toBeTruthy())
  })
})

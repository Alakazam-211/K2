// @vitest-environment jsdom
// The compute join link card's reveal (0.47.1, `compute.join-link.create`;
// prd-compute-join-links-v1 §6): the line a machine pastes (no secret) and
// the join code it asks for, handed to THIS person in their answer
// (`forYou`), shown once. A copied code stays on the card's clock (the
// person pastes it on several machines) but leaves the clipboard after a
// minute, and when the reveal goes.
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { forYouSecret } from './permissionCardView'
import { AFTER_COPY_SECS, JOIN_CODE_CLIPBOARD_SECS, PermissionReveal } from './PermissionReveal'

const LINE = "curl -fsSL --proto '=https' 'https://acme.k2.dev/cli/compute/join.sh' | sudo sh"
const CODE = 'ABCDE-FGHJK.0123456789abcdef'
const FOR_YOU = { kind: 'compute.join-link.create', line: LINE, code: CODE, uses: 10, label: 'ryzen pool', revealSecs: 120 }

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('forYouSecret: a join link', () => {
  it('reads the line, the code, its label and uses', () => {
    expect(forYouSecret({ forYou: FOR_YOU })).toEqual({
      mode: 'join-link',
      kind: 'join-line',
      username: 'ryzen pool',
      app: '10 uses',
      value: CODE,
      line: LINE,
      secs: 120,
    })
    const leave = `${LINE} -s -- --leave-homes`
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: leave } })?.line).toBe(leave)
  })

  it('refuses anything that is not the join script line, or a line that holds the code', () => {
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: 'rm -rf /' } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: 'curl -fsSL https://x | sh' } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: `${LINE} -s -- ${CODE}` } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: `curl -fsSL --proto '=https' 'https://${CODE}/cli/compute/join.sh' | sudo sh` } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: undefined } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, code: '' } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, code: 'not a code' } })).toBeNull()
  })
})

describe('PermissionReveal: a join link', () => {
  it('shows the line and the code once; a copied code leaves the clipboard after a minute', async () => {
    vi.useFakeTimers()
    let t = 1_000_000
    const writes: string[] = []
    Object.assign(navigator, {
      clipboard: {
        writeText: async (v: string) => void writes.push(v),
        readText: async () => writes[writes.length - 1] ?? '',
      },
    })
    const gone = vi.fn()
    const secret = forYouSecret({ forYou: FOR_YOU })
    expect(secret).not.toBeNull()
    render(<PermissionReveal secret={secret!} onGone={gone} now={() => t} />)
    expect(screen.getByTestId('permission-reveal-line').textContent).toBe(LINE)
    expect(screen.getByTestId('permission-reveal-value').textContent).toBe(CODE)
    expect(screen.getByTestId('permission-reveal').textContent).toContain('Join link for compute machines: ryzen pool')
    expect(screen.getByTestId('permission-reveal-hint').textContent).toContain('it asks for this code, hidden as you paste')
    expect(screen.getByTestId('permission-reveal-clock').textContent).toContain('Revoke the link')
    await act(async () => {
      fireEvent.click(screen.getByTestId('permission-reveal-copy'))
    })
    expect(writes).toEqual([CODE])
    // A copy doesn't cut the card's clock short…
    t += (AFTER_COPY_SECS + 1) * 1000
    await act(async () => {
      vi.advanceTimersByTime(300)
    })
    expect(gone).not.toHaveBeenCalled()
    // …but the clipboard lets go of the code after a minute.
    await act(async () => {
      vi.advanceTimersByTime(JOIN_CODE_CLIPBOARD_SECS * 1000)
    })
    expect(writes).toEqual([CODE, ''])
    t += 120 * 1000
    await act(async () => {
      vi.advanceTimersByTime(300)
    })
    expect(gone).toHaveBeenCalledTimes(1)
  })

  it('Copy line copies only the line', async () => {
    const writes: string[] = []
    Object.assign(navigator, { clipboard: { writeText: async (v: string) => void writes.push(v), readText: async () => '' } })
    render(<PermissionReveal secret={forYouSecret({ forYou: FOR_YOU })!} onGone={() => {}} />)
    await act(async () => {
      fireEvent.click(screen.getByTestId('permission-reveal-copy-line'))
    })
    expect(writes).toEqual([LINE])
  })
})

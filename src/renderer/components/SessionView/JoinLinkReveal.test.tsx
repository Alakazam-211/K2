// @vitest-environment jsdom
// The compute join link card's reveal (0.47.1, `compute.join-link.create`;
// prd-compute-join-links-v1 §6): the line a machine pastes, handed to THIS
// person in their answer (`forYou`), shown once. Unlike a password, a copy
// stays on the clipboard (the person pastes it on several machines).
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { forYouSecret } from './permissionCardView'
import { AFTER_COPY_SECS, PermissionReveal } from './PermissionReveal'

const LINE = 'curl -fsSL https://acme.k2.dev/cli/compute/join.sh | sudo sh -s -- ABCDE-FGHJK.0123456789abcdef'
const FOR_YOU = { kind: 'compute.join-link.create', line: LINE, code: 'ABCDE-FGHJK.0123456789abcdef', uses: 10, label: 'ryzen pool', revealSecs: 120 }

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('forYouSecret: a join line', () => {
  it('reads the line, its label and uses', () => {
    expect(forYouSecret({ forYou: FOR_YOU })).toEqual({
      mode: 'join-link',
      kind: 'join-line',
      username: 'ryzen pool',
      app: '10 uses',
      value: LINE,
      secs: 120,
    })
  })

  it('refuses anything that is not the join script line', () => {
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: 'rm -rf /' } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: 'curl -fsSL https://x | sh' } })).toBeNull()
    expect(forYouSecret({ forYou: { ...FOR_YOU, line: undefined } })).toBeNull()
  })
})

describe('PermissionReveal: a join line', () => {
  it('shows the line once, keeps a copy on the clipboard, and is gone on its clock', async () => {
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
    expect(screen.getByTestId('permission-reveal-value').textContent).toBe(LINE)
    expect(screen.getByTestId('permission-reveal').textContent).toContain('Join line for compute machines: ryzen pool')
    expect(screen.getByTestId('permission-reveal-clock').textContent).toContain('Revoke the link')
    await act(async () => {
      fireEvent.click(screen.getByTestId('permission-reveal-copy'))
    })
    expect(writes).toEqual([LINE])
    // A copy doesn't cut the clock short, and nothing wipes the clipboard.
    t += (AFTER_COPY_SECS + 1) * 1000
    await act(async () => {
      vi.advanceTimersByTime(300)
    })
    expect(gone).not.toHaveBeenCalled()
    t += 120 * 1000
    await act(async () => {
      vi.advanceTimersByTime(300)
    })
    expect(gone).toHaveBeenCalledTimes(1)
    expect(writes).toEqual([LINE])
  })
})

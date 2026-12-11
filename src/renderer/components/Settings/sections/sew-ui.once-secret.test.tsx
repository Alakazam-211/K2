// @vitest-environment jsdom
// The Chat recovery key follows the vault's rule: masked when the dialog
// opens, Show reveals it for 30 seconds and then it masks again. There is
// no Copy: a recovery key is written down, and the clipboard is the leak.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))

import { OnceSecret } from './sew-ui'

const KEY = 'alpha-bravo-charlie-delta-echo'

beforeEach(() => {
  vi.useFakeTimers()
})
afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

function draw(): void {
  render(<OnceSecret title="Chat recovery key" note="It stays in the vault." warning="Keep it safe." secret={KEY} onDone={() => {}} />)
}

const shown = (): boolean => (document.body.textContent ?? '').includes(KEY)

describe('guard: the Chat recovery key gets the vault’s rule', () => {
  it('guard: masked when it opens', () => {
    draw()
    expect(shown()).toBe(false)
  })

  it('guard: Show reveals it, and it masks again after 30 seconds', () => {
    draw()
    fireEvent.click(screen.getByRole('button', { name: 'Show' }))
    expect(shown()).toBe(true)
    act(() => {
      vi.advanceTimersByTime(29_000)
    })
    expect(shown()).toBe(true)
    act(() => {
      vi.advanceTimersByTime(2_000)
    })
    expect(shown()).toBe(false)
  })

  it('guard: no Copy for the recovery key (it is written down; the clipboard is the leak)', () => {
    draw()
    expect(screen.queryByRole('button', { name: /copy/i })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Show' }))
    expect(screen.queryByRole('button', { name: /copy/i })).toBeNull()
  })
})

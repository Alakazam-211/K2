// @vitest-environment jsdom
// The Chat recovery key follows the vault's rule: masked when the dialog
// opens, Show reveals it for 30 seconds and then it masks again, and Copy
// takes it off the clipboard 2 minutes later (if the clipboard still holds
// it). The clipboard is mocked.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(), daemonCliPost: vi.fn() }))

import { OnceSecret } from './sew-ui'

const KEY = 'alpha-bravo-charlie-delta-echo'

let clip: { text: string; writeText: ReturnType<typeof vi.fn>; readText: ReturnType<typeof vi.fn> }

beforeEach(() => {
  vi.useFakeTimers()
  clip = {
    text: '',
    writeText: vi.fn(async (t: string) => {
      clip.text = t
    }),
    readText: vi.fn(async () => clip.text),
  }
  Object.defineProperty(navigator, 'clipboard', { value: clip, configurable: true })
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

  it('guard: Copy clears the clipboard 2 minutes later', async () => {
    draw()
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: /^Copy/ }))
    })
    expect(clip.writeText).toHaveBeenCalledWith(KEY)
    expect(clip.text).toBe(KEY)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(119_000)
    })
    expect(clip.text).toBe(KEY)
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000)
    })
    expect(clip.readText).toHaveBeenCalled()
    expect(clip.text).toBe('')
  })
})

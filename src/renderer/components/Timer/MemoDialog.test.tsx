// @vitest-environment jsdom
// The note after a timed session: Esc skips it, a press outside does not.
import { afterEach, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useTimerStore } from '@/stores/timer'
import MemoDialog from './MemoDialog'

afterEach(cleanup)

it('guard: a press outside keeps a half-written note; Esc skips it, once', () => {
  const dismissMemoDialog = vi.fn()
  useTimerStore.setState({ showMemoDialog: true, stoppedElapsed: 60_000, dismissMemoDialog })
  render(<MemoDialog />)
  const note = screen.getByPlaceholderText('What did you work on?')
  fireEvent.change(note, { target: { value: 'half' } })
  fireEvent.pointerDown(document.body)
  expect(dismissMemoDialog).not.toHaveBeenCalled()
  expect((note as HTMLInputElement).value).toBe('half')
  fireEvent.keyDown(note, { key: 'Escape' })
  expect(dismissMemoDialog).toHaveBeenCalledTimes(1)
})

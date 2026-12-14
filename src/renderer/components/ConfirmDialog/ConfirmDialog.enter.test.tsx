// @vitest-environment jsdom
// Enter belongs to the focused button. With focus on Cancel, Enter cancels
// (the browser presses the focused button) and never runs the confirm, a
// destructive one included. Enter with focus on the confirm button, or
// nowhere in the dialog, still confirms.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import ConfirmDialog from './ConfirmDialog'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { noteAsked } from '@/lib/dialog-keys'

// The dialogs here were asked for (a press, a menu item); one that opens by
// itself is lib/dialog-keys.test.tsx.
beforeEach(() => noteAsked())

vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

afterEach(() => {
  cleanup()
  useConfirmDialogStore.setState({ isOpen: false, onResolve: null, choices: null, onChoose: null, safeDefault: false, cancelLabel: 'Cancel' })
})

/** Enter as a browser handles it on a focused button: the keydown, then,
 *  unless a handler took it (preventDefault), a click on that button. */
function pressEnterOn(el: HTMLElement): void {
  el.focus()
  const notTaken = fireEvent.keyDown(el, { key: 'Enter' })
  if (notTaken && el.tagName === 'BUTTON') fireEvent.click(el)
}

function ask(destructive: boolean): { answers: boolean[] } {
  render(<ConfirmDialog />)
  const answers: boolean[] = []
  act(() => {
    void useConfirmDialogStore
      .getState()
      .confirm({ title: 'Remove the file?', message: 'It goes to the Trash.', confirmLabel: 'Remove', destructive })
      .then((a) => answers.push(a))
  })
  screen.getByText('Remove the file?')
  return { answers }
}

const flush = (): Promise<void> => act(async () => {})

describe('guard: Enter on a focused Cancel cancels, never confirms', () => {
  it('guard: a plain confirm: Enter on Cancel resolves false', async () => {
    const { answers } = ask(false)
    pressEnterOn(screen.getByRole('button', { name: 'Cancel' }))
    await flush()
    expect(answers).toEqual([false])
    expect(useConfirmDialogStore.getState().isOpen).toBe(false)
  })

  it('guard: a destructive confirm: Enter on Cancel resolves false', async () => {
    const { answers } = ask(true)
    pressEnterOn(screen.getByRole('button', { name: 'Cancel' }))
    await flush()
    expect(answers).toEqual([false])
    expect(useConfirmDialogStore.getState().isOpen).toBe(false)
  })

  it('Enter on the confirm button still confirms', async () => {
    const { answers } = ask(true)
    pressEnterOn(screen.getByRole('button', { name: 'Remove' }))
    await flush()
    expect(answers).toEqual([true])
  })
})

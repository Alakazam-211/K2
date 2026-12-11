// @vitest-environment jsdom
//
// A popup's own Esc (dialog-cancel) leaves the press to an anchored menu
// open inside it, even with focus elsewhere in the popup (not in the menu
// or on its trigger): one Esc closes only the menu, the next the popup.
// The same goes for a right-click menu (ContextMenu) opened over the popup.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useState } from 'react'

vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))

import { DialogFrame } from '@/components/ui'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { useContextMenuStore } from '@/stores/context-menu'

afterEach(() => {
  act(() => useContextMenuStore.getState().close())
  cleanup()
})

/** A menu inside the popup, open from the start; its trigger carries no
 *  aria-expanded, so only the open menu itself can keep the Esc. */
function MenuInside(): React.JSX.Element {
  const [open, setOpen] = useState(true)
  const menu = useAnchoredMenu<HTMLSpanElement>({ open, onClose: () => setOpen(false) })
  return (
    <span ref={menu.anchorRef}>
      <button type="button" data-testid="menu-trigger">
        Options
      </button>
      {open && menu.portal(<div ref={menu.menuRef} style={menu.style} data-testid="test-menu" />)}
    </span>
  )
}

describe('dialog-cancel and an open anchored menu', () => {
  it('guard: with a menu open inside the dialog and focus elsewhere in it, Esc closes only the menu; a second Esc closes the dialog', async () => {
    const onCancel = vi.fn()
    render(
      <DialogFrame onCancel={onCancel}>
        <input data-testid="field" />
        <MenuInside />
      </DialogFrame>,
    )
    await screen.findByTestId('test-menu')
    const field = screen.getByTestId('field')
    field.focus()

    act(() => {
      fireEvent.keyDown(field, { key: 'Escape' })
    })
    expect(screen.queryByTestId('test-menu')).toBeNull()
    expect(onCancel).not.toHaveBeenCalled()

    act(() => {
      fireEvent.keyDown(field, { key: 'Escape' })
    })
    expect(onCancel).toHaveBeenCalledTimes(1)
  })
})

describe('dialog-cancel and a right-click menu over it', () => {
  it('guard: with a right-click menu open over the dialog, Esc closes only the menu; a second Esc closes the dialog', () => {
    const onCancel = vi.fn()
    render(
      <>
        <DialogFrame onCancel={onCancel}>
          <input data-testid="field" />
        </DialogFrame>
        <ContextMenu />
      </>,
    )
    const field = screen.getByTestId('field')
    field.focus()
    act(() => {
      void useContextMenuStore.getState().show(40, 40, [
        { id: 'copy', label: 'Copy' },
        { id: 'paste', label: 'Paste' },
      ])
    })
    expect(document.querySelector('[data-context-menu]')).not.toBeNull()

    act(() => {
      fireEvent.keyDown(field, { key: 'Escape' })
    })
    expect(document.querySelector('[data-context-menu]')).toBeNull()
    expect(onCancel).not.toHaveBeenCalled()

    act(() => {
      fireEvent.keyDown(field, { key: 'Escape' })
    })
    expect(onCancel).toHaveBeenCalledTimes(1)
  })
})

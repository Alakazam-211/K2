// @vitest-environment jsdom
//
// An anchored menu claims the Esc it closes on (preventDefault +
// stopPropagation), so the page under it doesn't close on the same press.
// With no menu open, Esc goes on untouched.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'
import { useState } from 'react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { useAnchoredMenu } from './useAnchoredMenu'
import { anchoredMenuOpen } from './anchored-menu-open'

function Menu({ initial }: { initial: boolean }): React.JSX.Element {
  const [open, setOpen] = useState(initial)
  const menu = useAnchoredMenu<HTMLDivElement>({ open, onClose: () => setOpen(false) })
  return (
    <div ref={menu.anchorRef}>
      <button type="button" data-testid="trigger" onClick={() => setOpen((o) => !o)}>
        Open
      </button>
      {open && menu.portal(<div ref={menu.menuRef} style={menu.style} data-testid="menu" />)}
    </div>
  )
}

/** Press Esc on `target`; returns the event and whether the window saw it. */
function pressEsc(target: Element): { event: KeyboardEvent; reachedWindow: boolean } {
  let reachedWindow = false
  const onWindow = (): void => {
    reachedWindow = true
  }
  window.addEventListener('keydown', onWindow)
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
  act(() => {
    target.dispatchEvent(event)
  })
  window.removeEventListener('keydown', onWindow)
  return { event, reachedWindow }
}

afterEach(cleanup)

describe('useAnchoredMenu and Esc', () => {
  it('guard: an Esc with the menu open closes it and is claimed (defaultPrevented, not on to the window)', () => {
    render(<Menu initial />)
    expect(screen.getByTestId('menu')).toBeTruthy()
    expect(anchoredMenuOpen()).toBe(true)
    const { event, reachedWindow } = pressEsc(screen.getByTestId('trigger'))
    expect(screen.queryByTestId('menu')).toBeNull()
    expect(event.defaultPrevented).toBe(true)
    expect(reachedWindow).toBe(false)
    expect(anchoredMenuOpen()).toBe(false)
  })

  it('guard: an Esc with the menu closed passes through untouched', () => {
    render(<Menu initial={false} />)
    expect(anchoredMenuOpen()).toBe(false)
    const { event, reachedWindow } = pressEsc(screen.getByTestId('trigger'))
    expect(event.defaultPrevented).toBe(false)
    expect(reachedWindow).toBe(true)
  })

  it('guard: a menu that unmounts while open is no longer counted as open', () => {
    const { unmount } = render(<Menu initial />)
    expect(anchoredMenuOpen()).toBe(true)
    unmount()
    expect(anchoredMenuOpen()).toBe(false)
  })
})

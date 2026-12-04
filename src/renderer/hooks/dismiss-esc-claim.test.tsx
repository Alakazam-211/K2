// @vitest-environment jsdom
//
// The shared popover hooks claim the Esc they close on (preventDefault +
// stopPropagation), so a page, panel or drawer under them that listens for
// Esc doesn't close on the same press. Closed, they leave Esc alone.

import { useRef } from 'react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useDismiss } from './useDismiss'
import { useDismissOnOutside } from './useDismissOnOutside'

function DismissHarness({ open, close }: { open: boolean; close: () => void }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useDismiss(ref, close, open)
  return <div ref={ref} />
}

function OutsideHarness({ open, close }: { open: boolean; close: () => void }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useDismissOnOutside(ref, open, close)
  return <div ref={ref} />
}

/** Press Esc on the page; returns the event and whether the page's own
 *  (bubble-phase) window listener saw it. */
function pressEsc(): { event: KeyboardEvent; reachedPage: boolean } {
  let reachedPage = false
  const page = (): void => {
    reachedPage = true
  }
  window.addEventListener('keydown', page)
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
  act(() => {
    document.body.dispatchEvent(event)
  })
  window.removeEventListener('keydown', page)
  return { event, reachedPage }
}

afterEach(cleanup)

describe.each([
  ['useDismiss', DismissHarness],
  ['useDismissOnOutside', OutsideHarness],
] as const)('%s and Esc', (_name, Harness) => {
  it('guard: open, Esc closes it and is claimed (defaultPrevented, not on to the page)', () => {
    const close = vi.fn()
    render(<Harness open close={close} />)
    const { event, reachedPage } = pressEsc()
    expect(close).toHaveBeenCalledOnce()
    expect(event.defaultPrevented).toBe(true)
    expect(reachedPage).toBe(false)
  })

  it('guard: closed, Esc passes through untouched', () => {
    const close = vi.fn()
    render(<Harness open={false} close={close} />)
    const { event, reachedPage } = pressEsc()
    expect(close).not.toHaveBeenCalled()
    expect(event.defaultPrevented).toBe(false)
    expect(reachedPage).toBe(true)
  })
})

// The layer of a dialog at work that can't be closed (a clone, a merge).
//
// Before the work starts it is an app dialog, above every page. Once it starts
// it stays there, with its progress and then its result, for as long as the
// page that was showing then is still showing. A page opened after that covers
// it: it drops to the pages' own layer (WORKING_DIALOG_Z), box and dim together,
// and says so (COVERED_BY_PAGE_ATTR), so nothing waits on it there: no Esc, and
// no shortcut held for it (lib/dialog-keys.ts). It is `inert` there too, so Tab,
// Enter and Space can't reach a button behind the page; the cursor it had then
// comes back to it when the workspace does. Back on the workspace it is on top
// again, with whatever it has to say.

import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react'
import { COVERED_BY_PAGE_ATTR, currentPageOver, onPageOver } from '@/lib/dialog-keys'
import { WORKING_DIALOG_Z } from '@/lib/overlay-layers'

/** On the element that holds the dialog's scrim and box (WorkingLayer.marks). */
export const WORKING_LAYER_ATTR = 'data-working-layer'

export interface WorkingLayer {
  /** For the dialog's scrim and frame: undefined is their own (top) layer. */
  zIndex: number | undefined
  /** Spread on the one element that holds the scrim and the frame. */
  marks: Record<string, string | boolean>
}

/** `started`: the work has begun (it stays true through the result). */
export function useWorkingLayer(started: boolean): WorkingLayer {
  const id = useId()
  const [covered, setCovered] = useState(false)
  /** What had the cursor in the dialog as a page covered it. */
  const had = useRef<HTMLElement | null>(null)
  useEffect(() => {
    if (!started) {
      setCovered(false)
      return undefined
    }
    // The page showing as the work started; the workspace once it is back.
    let base = currentPageOver()
    const look = (): void => {
      const now = currentPageOver()
      if (now === null) base = null
      const cover = now !== null && now !== base
      if (cover) {
        // Before it goes inert, which takes the cursor out of it.
        const holder = [...document.querySelectorAll(`[${WORKING_LAYER_ATTR}]`)].find((e) => e.getAttribute(WORKING_LAYER_ATTR) === id)
        const at = document.activeElement
        if (holder && at instanceof HTMLElement && holder.contains(at)) had.current = at
      }
      setCovered(cover)
    }
    look()
    return onPageOver(look)
  }, [started, id])
  // Uncovered: the cursor goes back where it was in the dialog.
  useLayoutEffect(() => {
    if (covered) return
    const at = had.current
    had.current = null
    if (at?.isConnected && !at.closest('[inert]')) at.focus({ preventScroll: true })
  }, [covered])
  return covered
    ? { zIndex: WORKING_DIALOG_Z, marks: { [WORKING_LAYER_ATTR]: id, [COVERED_BY_PAGE_ATTR]: '', inert: true } }
    : { zIndex: undefined, marks: { [WORKING_LAYER_ATTR]: id } }
}

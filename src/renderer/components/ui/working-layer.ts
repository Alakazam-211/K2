// The layer of a dialog at work that can't be closed (a clone, a merge).
//
// Before the work starts it is an app dialog, above every page. Once it starts
// it stays there, with its progress and then its result, for as long as the
// page that was showing then is still showing. A page opened after that covers
// it: it drops to the pages' own layer (WORKING_DIALOG_Z), box and dim together,
// and says so (COVERED_BY_PAGE_ATTR), so nothing waits on it there: no Esc, and
// no shortcut held for it (lib/dialog-keys.ts). Back on the workspace it is on
// top again, with whatever it has to say.

import { useEffect, useState } from 'react'
import { COVERED_BY_PAGE_ATTR, currentPageOver, onPageOver } from '@/lib/dialog-keys'
import { WORKING_DIALOG_Z } from '@/lib/overlay-layers'

export interface WorkingLayer {
  /** For the dialog's scrim and frame: undefined is their own (top) layer. */
  zIndex: number | undefined
  /** Spread on the scrim and the frame. */
  marks: Record<string, string>
}

const TOP: WorkingLayer = { zIndex: undefined, marks: {} }
const COVERED: WorkingLayer = { zIndex: WORKING_DIALOG_Z, marks: { [COVERED_BY_PAGE_ATTR]: '' } }

/** `started`: the work has begun (it stays true through the result). */
export function useWorkingLayer(started: boolean): WorkingLayer {
  const [covered, setCovered] = useState(false)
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
      setCovered(now !== null && now !== base)
    }
    look()
    return onPageOver(look)
  }, [started])
  return covered ? COVERED : TOP
}

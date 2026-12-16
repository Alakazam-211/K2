// Short guides on two setup rows (Choose your server handle, Connect your phone).
// Each row already opens its Settings page; the guide then rings the one or
// two controls on that page that do the step.
//
// A guide starts by itself whenever its row is clicked (`first-run-openers`):
// the click is the person asking for that step, and the row is there only
// while the step is still to do. It waits for the page to draw first, so a
// step's `when` can read what the page shows (signed in or not, a code
// already up or not); a page that never draws (another server's view, a
// read that failed) starts nothing.
//
// Guides keep no progress on the daemon: they're short, and they have no
// daemon tour id. They run untracked (`startTour(…, {track: false})`).

import type { Tour } from './types'
import { startTour } from './runner'
import { toursOn } from './switch'

/** How long a guide waits for its page to draw. */
export const GUIDE_READY_WAIT_MS = 5000
const GUIDE_READY_TICK_MS = 100

/** Any of `selectors` is in the document. */
export function anyPresent(selectors: readonly string[]): boolean {
  return selectors.some((sel) => document.querySelector(sel) !== null)
}

/** Resolves true once `ready` says so (any of its selectors is in the
 *  document, or the function is true), false after `waitMs` without. */
export function waitForPage(ready: readonly string[] | (() => boolean), waitMs: number = GUIDE_READY_WAIT_MS): Promise<boolean> {
  const isReady = typeof ready === 'function' ? ready : (): boolean => anyPresent(ready)
  if (isReady()) return Promise.resolve(true)
  return new Promise((resolve) => {
    const started = Date.now()
    const timer = setInterval(() => {
      if (isReady()) {
        clearInterval(timer)
        resolve(true)
      } else if (Date.now() - started >= waitMs) {
        clearInterval(timer)
        resolve(false)
      }
    }, GUIDE_READY_TICK_MS)
  })
}

/** Start the guide `build` makes once its page is `ready`.
 *  True when it started. Never while tours are off (`switch.ts`): the
 *  row then only opens its page. */
export async function startGuideWhenReady(build: () => Tour, ready: readonly string[] | (() => boolean)): Promise<boolean> {
  if (!toursOn()) return false
  if (!(await waitForPage(ready)) || !toursOn()) return false
  await startTour(build(), { step: 0, track: false })
  return true
}

/** `[data-tour="<id>"]`. */
export const tourAnchor = (id: string): string => `[data-tour="${id}"]`

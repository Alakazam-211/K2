// Where the Sessions pane may float, measured from the Chat tab's shown body:
//   - the bottom of the header's button row (its right group): the pane sits
//     12px under it;
//   - the top of the message box: the pane stops 12px above it;
//   - the free margin right of the Thread's message column, which never
//     moves for the pane.
// Re-measured when the column resizes and when the body's contents change
// (a view switch, the header or message box mounting).

import { useLayoutEffect, useState, type RefObject } from 'react'

export interface DockMeasure {
  /** px from the dock's top to the header's button row bottom. */
  headerBottom: number
  /** px from the dock's top to the message box top (null: no message box). */
  boxTop: number | null
  /** px between the message column's right edge and the dock's right edge
   *  (0 when there is no Thread column: Terminal and Chatter views). */
  margin: number
  width: number
  height: number
}

/** A tab id as a quoted attribute value. */
function bodySelector(tabId: string): string {
  return `[data-tab-id="${tabId.replace(/["\\]/g, '\\$&')}"]`
}

const SAME = (a: DockMeasure | null, b: DockMeasure): boolean =>
  !!a && a.headerBottom === b.headerBottom && a.boxTop === b.boxTop && a.margin === b.margin && a.width === b.width && a.height === b.height

/** The measure, read from the DOM under `host` for the shown body `bodyTabId`. */
export function measureDock(host: HTMLElement, bodyTabId: string | null): DockMeasure {
  const h = host.getBoundingClientRect()
  // The dock is a layer beside the tab bodies, over the same column: look
  // for the shown body in the column that holds both.
  const root = host.parentElement ?? host
  const body = bodyTabId ? root.querySelector<HTMLElement>(bodySelector(bodyTabId)) : null
  const header = body?.querySelector<HTMLElement>('[data-session-header]') ?? null
  const right = header?.lastElementChild instanceof HTMLElement ? header.lastElementChild : header
  // The button row's bottom: the group's buttons (the group itself can be as
  // tall as the name's object beside it, or hold a note under the buttons).
  const kids = right ? Array.from(right.querySelectorAll('button')).map((c) => c.getBoundingClientRect()).filter((r) => r.height > 0) : []
  const rr = kids.length > 0 ? { bottom: Math.max(...kids.map((r) => r.bottom)), height: 1 } : right?.getBoundingClientRect()
  const box = body?.querySelector<HTMLElement>('[data-testid="agent-session-thread-compose-box"]') ?? null
  const br = box?.getBoundingClientRect()
  // The message box carries the column's cap, centred: its right edge is the
  // column's. Hidden (display:none) boxes measure 0 wide.
  const margin = br && br.width > 0 ? Math.max(0, Math.round(h.right - br.right)) : 0
  return {
    headerBottom: rr && rr.height > 0 ? Math.round(rr.bottom - h.top) : 44,
    boxTop: br && br.height > 0 ? Math.round(br.top - h.top) : null,
    margin,
    width: Math.round(h.width),
    height: Math.round(h.height),
  }
}

export function useDockMeasure(host: RefObject<HTMLElement | null>, bodyTabId: string | null, enabled: boolean): DockMeasure | null {
  const [m, setM] = useState<DockMeasure | null>(null)
  useLayoutEffect(() => {
    const el = host.current
    if (!enabled || !el) {
      setM(null)
      return
    }
    let raf = 0
    const run = (): void => {
      raf = 0
      const next = measureDock(el, bodyTabId)
      setM((prev) => (SAME(prev, next) ? prev : next))
    }
    const soon = (): void => {
      if (!raf) raf = requestAnimationFrame(run)
    }
    run()
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(soon)
    ro?.observe(el)
    const body = bodyTabId ? (el.parentElement ?? el).querySelector<HTMLElement>(bodySelector(bodyTabId)) : null
    if (body) ro?.observe(body)
    const mo = typeof MutationObserver === 'undefined' ? null : new MutationObserver(soon)
    mo?.observe(body ?? el, { childList: true, subtree: true, attributes: true, attributeFilter: ['style', 'class'] })
    window.addEventListener('resize', soon)
    return () => {
      if (raf) cancelAnimationFrame(raf)
      ro?.disconnect()
      mo?.disconnect()
      window.removeEventListener('resize', soon)
    }
  }, [host, bodyTabId, enabled])
  return m
}

// Does a scroller's content overflow it? Told once per change, not once per
// DOM mutation.
//
// The tab strip's DOM changes often while agents work (status marks, titles).
// Reading `scrollWidth` forces a layout, so reading it right after each
// mutation cost a layout per mutation. Here mutations only schedule one read
// for the next frame, however many arrive; a resize reads at once (the
// ResizeObserver runs after layout, so the read is free there). `onChange`
// runs only when the answer changes.

type Frame = { request: (cb: () => void) => number; cancel: (id: number) => void }

function frameApi(): Frame {
  if (typeof requestAnimationFrame === 'function' && typeof cancelAnimationFrame === 'function') {
    return { request: (cb) => requestAnimationFrame(cb), cancel: (id) => cancelAnimationFrame(id) }
  }
  return {
    request: (cb) => setTimeout(cb, 16) as unknown as number,
    cancel: (id) => clearTimeout(id as unknown as ReturnType<typeof setTimeout>),
  }
}

/** Calls `onChange(true | false)` now and whenever `el` starts or stops
 *  overflowing horizontally (more than 1px, so sub-pixel rounding is not
 *  overflow). Returns the stop function. */
export function watchOverflow(el: HTMLElement, onChange: (overflow: boolean) => void): () => void {
  const frame = frameApi()
  let pending: number | null = null
  let last: boolean | null = null
  const read = (): void => {
    if (pending !== null) {
      frame.cancel(pending)
      pending = null
    }
    const next = el.scrollWidth > el.clientWidth + 1
    if (next === last) return
    last = next
    onChange(next)
  }
  const schedule = (): void => {
    if (pending !== null) return
    pending = frame.request(() => {
      pending = null
      read()
    })
  }
  read()
  const ro = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(read) : null
  ro?.observe(el)
  const mo = typeof MutationObserver !== 'undefined' ? new MutationObserver(schedule) : null
  mo?.observe(el, { childList: true, subtree: true, characterData: true })
  return () => {
    ro?.disconnect()
    mo?.disconnect()
    if (pending !== null) frame.cancel(pending)
    pending = null
  }
}

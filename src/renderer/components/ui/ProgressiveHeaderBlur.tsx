import { useEffect, useRef } from 'react'
import { BAND_BLUR_LAYER_COUNT } from './glassBands'

/** The edge of a header above a scrolling list: one masked blur layer under
 *  the page's tint (four, the phone's header stack, with the dev-only classic
 *  switch: glassBands.ts). Place it at the top of a `relative` box holding the
 *  list, marked `data-band-ground`: the group that keeps the fade inside a
 *  rounded clip (corners-squircle.css). Only Glass draws it (globals.css,
 *  .k2-header-blur), and only once the list has scrolled, so the first row is
 *  never dimmed at rest. Live blur over a scrolling list is expensive: at most
 *  two on screen. `early` and `heavy` are the phone's variants. */
export function ProgressiveHeaderBlur({ variant }: { variant?: 'early' | 'heavy' }): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = ref.current
    const host = el?.parentElement
    if (!el || !host) return
    const onScroll = (e: Event): void => {
      const t = e.target
      // Not every scroll is the list: a wide code block scrolls sideways.
      if (!(t instanceof HTMLElement) || t.scrollHeight <= t.clientHeight) return
      el.dataset.scrolled = t.scrollTop > 0 ? '1' : '0'
    }
    host.addEventListener('scroll', onScroll, { capture: true, passive: true })
    return () => host.removeEventListener('scroll', onScroll, { capture: true })
  }, [])
  return (
    <div ref={ref} aria-hidden="true" className={variant ? `k2-header-blur k2-header-blur--${variant}` : 'k2-header-blur'}>
      {Array.from({ length: BAND_BLUR_LAYER_COUNT }, (_, i) => (
        <span key={i} className={`k2-header-blur-${i + 1}`} />
      ))}
      <span className="k2-header-tint" />
    </div>
  )
}

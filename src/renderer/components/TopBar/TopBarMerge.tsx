import { useId, useLayoutEffect, useRef, type JSX } from 'react'
import { startBarMerge } from './top-bar-merge-engine'
import './top-bar-merge.css'

/**
 * The Home | Server bar's merged glass (top-bar-merge.ts, its engine
 * top-bar-merge-engine.ts). First in the bar's left cluster (DesktopChromeLeft
 * draws it, with the bar's switch on), so every piece after it paints over
 * it. Every bar with the cluster has one: the Agents and Home bar, the
 * pages' bars and the connecting bar.
 *
 * Glass: the frosted layer (fill, rim, light catch, drop) and, during a
 * swap, the old shape on its way out (no blur of its own). Terminal: the
 * joined bar.
 *
 * Glass draws no merged glass in the top bar (TOP_BAR_GLASS_MERGE): the
 * page tabs, the people and the right cluster sit on the bar with no glass
 * of their own, and only the server picker is a frost pill
 * (top-bar-merge.css). The engine then runs only while the look is
 * Terminal, so Glass does no measuring at all. Thread view's merged glass
 * is its own and unchanged.
 */
export const TOP_BAR_GLASS_MERGE = false

export default function TopBarMerge({ glass = TOP_BAR_GLASS_MERGE }: { glass?: boolean } = {}): JSX.Element {
  const rootRef = useRef<HTMLDivElement>(null)
  const clipId = `k2-bar-merge-clip-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`
  useLayoutEffect(() => {
    const root = rootRef.current
    if (!root) return undefined
    if (glass) return startBarMerge(root)
    // Terminal's joined bar only: on while the look is Terminal.
    let stop: (() => void) | null = null
    const sync = (): void => {
      const terminal = document.documentElement.getAttribute('data-style') === 'terminal'
      if (terminal && !stop) stop = startBarMerge(root)
      else if (!terminal && stop) {
        stop()
        stop = null
      }
    }
    sync()
    const look = new MutationObserver(sync)
    look.observe(document.documentElement, { attributes: true, attributeFilter: ['data-style'] })
    return () => {
      look.disconnect()
      stop?.()
    }
  }, [glass])
  return (
    <div
      ref={rootRef}
      className="top-bar-merge"
      data-k2-merge-layer=""
      data-glass-merge={glass ? '' : undefined}
      data-testid="top-bar-merge"
      aria-hidden="true"
    >
      <div data-k2-merge="glass">
        <div data-k2-merge="shadow" />
        <div data-k2-merge="fill" />
        <div data-k2-merge="edge" />
        <div data-k2-merge="sheen" />
      </div>
      <div data-k2-merge="leave" hidden>
        <div data-k2-merge="shadow" />
        <div data-k2-merge="leave-fill" />
        <div data-k2-merge="edge" />
        <div data-k2-merge="sheen" />
      </div>
      <svg data-k2-merge="bar" focusable="false">
        <defs>
          <clipPath id={clipId}>
            <path />
          </clipPath>
        </defs>
        <path data-k2-merge="bar-fill" clipPath={`url(#${clipId})`} />
        <path data-k2-merge="bar-dividers" />
      </svg>
    </div>
  )
}

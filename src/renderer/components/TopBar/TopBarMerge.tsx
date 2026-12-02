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
 */
export default function TopBarMerge(): JSX.Element {
  const rootRef = useRef<HTMLDivElement>(null)
  const clipId = `k2-bar-merge-clip-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`
  useLayoutEffect(() => {
    const root = rootRef.current
    return root ? startBarMerge(root) : undefined
  }, [])
  return (
    <div ref={rootRef} className="top-bar-merge" data-k2-merge-layer="" data-testid="top-bar-merge" aria-hidden="true">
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

import { useId, useLayoutEffect, useRef, type JSX } from 'react'
import { startMergeLayer, type MergeSpec } from './merged-glass-engine'

/**
 * A merged-glass layer (merged-glass-engine.ts): Glass's one frosted fill,
 * its edge, its light catch and (Veil) its drop, each cut by a mask; and
 * Terminal's joined bar, an SVG path. Which pieces it draws under is the
 * spec's. Its CSS (where it sits, when each part shows) is the caller's
 * `className`; the parts' paint is shared (globals.css, "Merged and joined
 * objects").
 *
 * `spec` is read once, on mount.
 */
export function MergedGlass({ spec, className, testId }: { spec: MergeSpec; className: string; testId?: string }): JSX.Element {
  const rootRef = useRef<HTMLDivElement>(null)
  const clipId = `k2-merge-clip-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`
  const specRef = useRef(spec)
  useLayoutEffect(() => {
    const root = rootRef.current
    return root ? startMergeLayer(root, specRef.current) : undefined
  }, [])
  return (
    <div ref={rootRef} className={className} data-k2-merge-layer="" data-testid={testId} aria-hidden="true">
      <div data-k2-merge="glass">
        <div data-k2-merge="shadow" />
        <div data-k2-merge="fill" />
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

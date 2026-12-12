// The matched corner of a box that may be short (a one-line callout, a card
// with one row), where the engine has no corner-shape.
//
// A corner never takes more than half its box: native corner-shape holds a
// 24px corner to half the height first, then draws the curve. A matched corner
// is a plain radius, 0.723 of that corner, and CSS only holds it to half the
// height, so a box under 48px comes out too round and one under 35px as a full
// pill. The share of half the height needs the height, which CSS has only for
// a box with a fixed one (corners-squircle-match.css). A box that may hold one
// line or ten is measured here instead.
//
// Only a short box is marked: data-k2-short, with its height in --k2-match-h.
// A taller one carries nothing and keeps its role's corner. Engines with
// corner-shape are never watched.

import { squircleEngine } from './squircle-mode'

/** From this height (px) every box has room for its role's whole corner, at
 *  any Corners setting: twice the box role at 28. */
export const SHORT_BOX_PX = 84

let watcher: ResizeObserver | null = null

function mark(el: HTMLElement, height: number): void {
  const short = height > 0 && height < SHORT_BOX_PX
  el.toggleAttribute('data-k2-short', short)
  if (short) el.style.setProperty('--k2-match-h', `${Math.round(height * 100) / 100}px`)
  else el.style.removeProperty('--k2-match-h')
}

/** A ref for the box: `<div ref={shortBox}>`. The first measure lands before
 *  the first paint, so the corner never jumps. */
export function shortBox(el: HTMLElement | null): (() => void) | undefined {
  if (!el || typeof ResizeObserver !== 'function' || squircleEngine() !== 'fallback') return undefined
  watcher ??= new ResizeObserver((entries) => {
    for (const e of entries) mark(e.target as HTMLElement, e.borderBoxSize?.[0]?.blockSize ?? (e.target as HTMLElement).offsetHeight)
  })
  watcher.observe(el, { box: 'border-box' })
  return () => watcher?.unobserve(el)
}

// Live pane box for TerminalPane's scale-to-fit layout.
//
// The ResizeObserver fires on every frame of a drawer slide, sidebar
// drag or window resize. Setting the box as React state each time
// re-rendered the whole terminal pane per frame. This keeps it to:
//   - at most one state update per animation frame (raf-coalesce);
//   - none when the size is unchanged;
//   - none while the new box would draw the same layout (a shrinking
//     1:1 pane stays at offset 0, so nothing on screen moves);
//   - the exact box always, once the resize settles (`settle`), so the
//     state never stays stale after the layout-equal skips.

import { createRafCoalescer, sameBox } from '../lib/raf-coalesce'
import {
  computeScaleLayout,
  sameScaleLayout,
  type ScaleLayoutInput,
  type ScaleLayoutResult,
} from './scaleLayout'

export interface Box {
  width: number
  height: number
}

export type ScaleInputsWithoutBox = Omit<ScaleLayoutInput, 'containerWidth' | 'containerHeight'>

export interface LiveBoxSizeOptions {
  /** Sets the box state (callers bail when it equals the current one). */
  setSize: (size: Box) => void
  /** Current layout inputs other than the box. */
  inputs: () => ScaleInputsWithoutBox
  /** The layout on screen now (before any size this helper set). */
  currentLayout: () => ScaleLayoutResult
  raf?: (cb: () => void) => number
  caf?: (id: number) => void
}

export interface LiveBoxSize {
  /** A live observer measurement. */
  measure: (size: Box) => void
  /** The resize has settled: commit this exact box. */
  settle: (size: Box) => void
  dispose: () => void
}

export function createLiveBoxSize(opts: LiveBoxSizeOptions): LiveBoxSize {
  // The last box this helper set: React may not have rendered it yet,
  // so compare against it rather than the (possibly older) screen.
  let requested: Box | null = null
  const layoutAt = (size: Box): ScaleLayoutResult =>
    computeScaleLayout({ ...opts.inputs(), containerWidth: size.width, containerHeight: size.height })
  const set = (size: Box): void => {
    requested = size
    opts.setSize(size)
  }
  const frames = createRafCoalescer<Box>({
    same: sameBox,
    raf: opts.raf,
    caf: opts.caf,
    commit: (size) => {
      const shown = requested ? layoutAt(requested) : opts.currentLayout()
      if (!sameScaleLayout(layoutAt(size), shown)) set(size)
    },
  })
  return {
    measure: (size) => frames.push(size),
    settle: (size) => {
      frames.cancel()
      if (!requested || !sameBox(requested, size)) set(size)
    },
    dispose: () => frames.cancel(),
  }
}

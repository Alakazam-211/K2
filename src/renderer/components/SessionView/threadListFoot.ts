// The room under a Thread list's newest message. The message box floats
// over the list's foot (ThreadOverlayColumn); the list pads its bottom by
// the box's height plus a small gap, so its end always clears the box: a
// one-line draft, a long draft, a row of attachments, the activity ear.
//
// "The box" is the whole dock over the list's foot: the bar's slot (the
// activity ear, chips, notes and the field are all in its flow) and the
// see-through band behind it, which can start a few px above the slot.
//
// One CSS variable carries it: the list sets it from the dock's measured
// height, and both its bottom padding (where the end rests) and its
// scroll-padding-bottom (where a jump to a message lands) read it.
//
// The box is measured with getBoundingClientRect, which reports window px.
// Under the app zoom (Cmd+= / Cmd+-, the web client too) a CSS px draws
// `zoom` window px, so the height is turned back into CSS px before it
// becomes a padding: at 80% a 60px box measures 48, and a 48px padding
// would draw 38, leaving the last lines under the box.

import { measuredScale } from '@/lib/app-zoom'

/** The list's bottom room (px): the box's height, the gap and any rest. */
export const THREAD_LIST_FOOT_VAR = '--thread-list-foot'

/** Between the newest message and the top of the box. */
export const THREAD_LIST_FOOT_GAP_PX = 8

/** A window-px length (a getBoundingClientRect size) in CSS px, rounded up
 *  so a fractional box never leaves its last pixel uncovered. */
export function windowToCssPx(windowPx: number, scale: number = measuredScale()): number {
  if (!(windowPx > 0)) return 0
  const css = scale > 0 ? windowPx / scale : windowPx
  // 54 / 0.9 is 60.000000000000004: don't let float noise add a pixel.
  return Math.ceil(css - 0.001)
}

/** How much of the list's foot the bottom dock covers (window px): the
 *  message box's slot, `slotPx` tall, and the see-through band behind it,
 *  whose top is `bandTopPx` from the slot's top (negative: above it). The
 *  band is part of what overlays the list, so where it reaches above the
 *  slot, the list's end has to clear it too. `band` false: no band is
 *  drawn (a foot below the list). An empty slot covers nothing. */
export function threadDockOverlayPx(slotPx: number, bandTopPx: number, band = true): number {
  if (!(slotPx > 0)) return 0
  return band ? slotPx - Math.min(0, bandTopPx) : slotPx
}

/** The list's bottom room for a box `boxPx` tall (CSS px; 0 with no box
 *  over the list), at least `tilePx` (a call tile over the foot), plus a
 *  host's extra rest. */
export function threadListFootPx(boxPx: number, tilePx = 0, restPx = 0): number {
  return Math.max(THREAD_LIST_FOOT_GAP_PX + Math.max(0, boxPx), tilePx) + restPx
}

// A label cut off with an ellipsis (CSS `truncate`) shows its full text when
// the pointer rests on it. That text is the name itself, not a hint, so it
// shows whatever "Show hover tips" says and does not go through tip()
// (lib/tip.ts). A label whose whole text is visible gets no title.
//
// Widths are read only on hover, never while rendering: on mouseenter the
// element's `title` is set when its text overflows (scrollWidth >
// clientWidth) and removed when it fits. React leaves the attribute alone,
// as long as the element has no `title` prop of its own.
//
//   <span className="truncate" onMouseEnter={showTitleIfCutOff}>{name}</span>

import type { MouseEvent } from 'react'

/** Set `el`'s title to `full` (by default its own text) when the text is
 *  cut off; remove it when the text fits. */
export function syncCutOffTitle(el: HTMLElement, full: string = el.textContent ?? ''): void {
  if (full !== '' && el.scrollWidth > el.clientWidth) el.title = full
  else el.removeAttribute('title')
}

/** onMouseEnter for a truncated label: its own text as its title, only
 *  while it is cut off. */
export function showTitleIfCutOff(e: MouseEvent<HTMLElement>): void {
  syncCutOffTitle(e.currentTarget)
}

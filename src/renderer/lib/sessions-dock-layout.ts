// The Sessions pane's rhythm: one 12px gap under the header's buttons, from
// the right edge and above the message box; 280px wide, narrowing to 240px to
// keep 32px clear of the Thread's message column, which never moves for it.

export const PANE_GAP = 12
export const PANE_MAX_W = 280
export const PANE_MIN_W = 240
export const PANE_CLEAR = 32

/** The margin the pane needs to float: its narrowest width, the edge gap and
 *  the clearance from the column. */
export const PANE_ROOM = PANE_MIN_W + PANE_GAP + PANE_CLEAR

/** So the pane doesn't flap at the edge: an icon waits for this much more. */
export const PANE_HYSTERESIS = 8

export type DockMode = 'pane' | 'icon'

/** Pane or icon, and the pane's width, from the free margin right of the
 *  message column (0 when there is none: Terminal and Chatter views; a few px
 *  when the column fills the body: Full width, Split). Minimized is always
 *  the icon. */
export function sessionsDockLayout(opts: { margin: number; minimized: boolean; prev: DockMode | null }): { mode: DockMode; width: number } {
  const { margin, minimized, prev } = opts
  const need = prev === 'icon' ? PANE_ROOM + PANE_HYSTERESIS : PANE_ROOM
  if (minimized || margin < need) return { mode: 'icon', width: PANE_MIN_W }
  const width = Math.max(PANE_MIN_W, Math.min(PANE_MAX_W, Math.round(margin - PANE_GAP - PANE_CLEAR)))
  return { mode: 'pane', width }
}

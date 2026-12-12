// The room rule: the pane floats in the free margin right of the Thread's
// message column while it fits (240px + the 12px edge gap + 32px clear),
// flexing from 280px down to 240px; otherwise the header's Sessions button.

import { describe, expect, it } from 'vitest'
import { PANE_ROOM, sessionsDockLayout } from './sessions-dock-layout'

describe('sessionsDockLayout', () => {
  it('guard: pane shows only with free space ≥ 284', () => {
    expect(PANE_ROOM).toBe(284)
    expect(sessionsDockLayout({ margin: 284, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 240 })
    expect(sessionsDockLayout({ margin: 283, minimized: false, prev: null }).mode).toBe('icon')
    // 1440 wide, left nav hidden: about 301px of margin, about 257px wide.
    expect(sessionsDockLayout({ margin: 301, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 257 })
    // Wide windows stop at 280.
    expect(sessionsDockLayout({ margin: 600, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 280 })
  })

  it('guard: Full width, Split, Terminal, Chatter → icon (no margin beside a message column)', () => {
    // measureDock reports 0 when there is no Thread message box (Terminal,
    // Chatter) and a few px when the column fills the body (Full width, Split).
    for (const margin of [0, 8, 24]) expect(sessionsDockLayout({ margin, minimized: false, prev: null }).mode).toBe('icon')
  })

  it('guard: minimized always draws the icon', () => {
    expect(sessionsDockLayout({ margin: 900, minimized: true, prev: 'pane' }).mode).toBe('icon')
  })

  it('guard: 8px of hysteresis: an icon waits for 292 before floating, a pane stays down to 284', () => {
    expect(sessionsDockLayout({ margin: 288, minimized: false, prev: 'icon' }).mode).toBe('icon')
    expect(sessionsDockLayout({ margin: 292, minimized: false, prev: 'icon' }).mode).toBe('pane')
    expect(sessionsDockLayout({ margin: 285, minimized: false, prev: 'pane' }).mode).toBe('pane')
  })
})

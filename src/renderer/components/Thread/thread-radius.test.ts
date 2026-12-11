// The desktop Thread's corners are the style's thread and bubble roles, not
// px of its own: Glass keeps 14px and 18px at the default Corners setting and
// follows the dial; Terminal (base 0) draws the Thread square. A Garden sets
// its own --zen-radius, so a Thread inside one keeps the Garden's shape.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { THREAD_TAIL_CSS, THREAD_ZEN_DESKTOP_TOKENS } from './ThreadZenKit'

const src = readFileSync(join(__dirname, 'ThreadZenKit.tsx'), 'utf8')
const tokens = THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>

describe('the Thread on the radius roles', () => {
  it('guard: the desktop Thread reads --radius-thread and --radius-bubble', () => {
    expect(tokens['--zen-radius']).toBe('var(--radius-thread)')
    expect(tokens['--zen-bubble-radius']).toBe('var(--radius-bubble)')
    const literal = Object.entries(tokens).filter(([k, v]) => /radius/.test(k) && /^\s*\d/.test(String(v)))
    expect(literal).toEqual([])
  })

  it('guard: the tail corners follow the roles (no px radius in the tail rules)', () => {
    expect(THREAD_TAIL_CSS).not.toMatch(/radius:\s*\d+(\.\d+)?px/)
    // The Thread's radius, never wider than the tail's 14px base, so no
    // sliver of the page shows where bubble and tail meet at a large setting.
    expect(THREAD_TAIL_CSS).toMatch(/\[data-zen-tail="mine"\][^{]*\{[^}]*border-bottom-right-radius:\s*min\(var\(--zen-radius\), 14px\)/)
    expect(THREAD_TAIL_CSS).toMatch(/\[data-zen-tail="theirs"\][^{]*\{[^}]*border-bottom-left-radius:\s*min\(var\(--zen-radius\), 14px\)/)
  })

  it("guard: a bubble's tail-side corner is a third of the bubble radius, not a fixed 6px", () => {
    expect(src).not.toMatch(/border(Bottom(Left|Right))?Radius:\s*mine \? 6\b/)
    expect(src).not.toMatch(/:\s*6,\s*\n\s*background: mine/)
    // On the desktop a third of the bubble role; a Garden sets no such token
    // and keeps its 6px.
    expect(tokens['--zen-bubble-tail-radius']).toBe('calc(var(--radius-bubble) / 3)')
    expect(src).toMatch(/borderBottomRightRadius: mine \? 'var\(--zen-bubble-tail-radius, 6px\)'/)
    expect(src).toMatch(/borderBottomLeftRadius: mine \? 'var\(--zen-bubble-radius\)' : 'var\(--zen-bubble-tail-radius, 6px\)'/)
  })
})

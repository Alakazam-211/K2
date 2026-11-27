// @vitest-environment jsdom
// The two bottom pills (the remote reconnect note and the local busy note)
// share one surface: the toast's raised fill with the theme's text colour,
// so neither is dark-on-dark in a light look. Neither paints its own
// background.

import { afterEach, describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { cleanup, render, screen } from '@testing-library/react'
import { STATUS_PILL_SURFACE, StatusPill } from './StatusPill'
import { overlayClaims, resetBrowserOverlaysForTest } from '@/lib/browser-overlay'

const dir = dirname(fileURLToPath(import.meta.url))
const gate = readFileSync(join(dir, 'ConnectionGate.tsx'), 'utf8')

/** The source of one top-level function, up to the next top-level item. */
function body(name: string): string {
  const start = gate.search(new RegExp(`^(?:export )?function ${name}\\(`, 'm'))
  expect(start).toBeGreaterThan(-1)
  const rest = gate.slice(start + 1)
  const end = rest.search(/^(?:export |function |interface |const |type |\/\*\*)/m)
  return end === -1 ? rest : rest.slice(0, end)
}

afterEach(cleanup)

describe('status pills', () => {
  it('both ConnectionGate pills draw on StatusPill and paint no background of their own', () => {
    for (const name of ['LocalHealthNote', 'RecoveryBanner']) {
      const src = body(name)
      expect(src, name).toContain('<StatusPill')
      expect(src, name).not.toMatch(/rgba?\(/)
      expect(src, name).not.toMatch(/#[0-9a-fA-F]{3,8}\b/)
    }
  })

  it('the reconnect pill’s Restart and Sign in are the shared Button, small, with no hand-drawn style', () => {
    const src = body('RecoveryBanner')
    expect(src).not.toContain('<button')
    expect(src.match(/<Button\b/g)).toHaveLength(2)
    expect(src.match(/variant="accent"/g)).toHaveLength(2)
    expect(src.match(/size="sm"/g)).toHaveLength(2)
    expect(src).not.toMatch(/style=\{/)
    expect(src).toContain('Restart {PRODUCT_NAME}')
    expect(src).toContain('Sign in')
  })

  it('the pill names no font: it inherits the look’s font token, as the toast does', () => {
    render(
      <StatusPill tone="warn" attrs={{ 'data-testid': 'pill' }}>
        <span>Reconnecting…</span>
      </StatusPill>,
    )
    const pill = screen.getByTestId('pill').querySelector<HTMLElement>('[data-status-pill]')!
    expect(pill.style.fontFamily).toBe('')
  })

  it('the pill is the toast surface: raised material, elevated fill, primary text, the shared shadow', () => {
    render(
      <StatusPill tone="warn" attrs={{ 'data-testid': 'pill' }}>
        <span>Reconnecting…</span>
      </StatusPill>,
    )
    const strip = screen.getByTestId('pill')
    const pill = strip.querySelector<HTMLElement>('[data-status-pill]')!
    expect(strip.getAttribute('data-k2-chamfer-float')).toBe('menu')
    expect(strip.style.pointerEvents).toBe('none')
    expect(pill.getAttribute('data-material')).toBe('raised')
    expect(pill.getAttribute('data-floating')).toBe('menu')
    expect(pill.getAttribute('data-k2-chamfer')).toBe('surface')
    expect(pill.className).toBe(STATUS_PILL_SURFACE)
    for (const token of ['--color-bg-elevated', '--color-text-primary', '--color-border', '--shadow-2']) {
      expect(STATUS_PILL_SURFACE).toContain(`var(${token})`)
    }
    // The surface comes from the class (and the Glass material), never inline.
    expect(pill.style.background).toBe('')
    expect(pill.style.color).toBe('')
    expect(pill.style.pointerEvents).toBe('none')
  })

  it('the dot is the status token: amber while retrying, red when it needs the user', () => {
    const { unmount } = render(
      <StatusPill tone="warn" attrs={{ 'data-testid': 'warn' }}>
        x
      </StatusPill>,
    )
    const warnDot = screen.getByTestId('warn').querySelector<HTMLElement>('[data-status-pill-dot]')!
    expect(warnDot.style.background).toBe('var(--color-status-warn)')
    unmount()
    render(
      <StatusPill tone="error" interactive attrs={{ 'data-testid': 'error' }}>
        x
      </StatusPill>,
    )
    const pill = screen.getByTestId('error').querySelector<HTMLElement>('[data-status-pill]')!
    expect(pill.style.pointerEvents).toBe('auto')
    expect(pill.querySelector<HTMLElement>('[data-status-pill-dot]')!.style.background).toBe('var(--color-status-error)')
  })

  // The pill floats over the live app, so over a Browser page too: it claims
  // its own box in the overlay arbiter while it is shown (the page gives way
  // under it) and lets go when it is gone.
  it('claims its box over a Browser page while shown, and lets go when gone', () => {
    resetBrowserOverlaysForTest()
    const { unmount } = render(
      <StatusPill tone="warn" attrs={{ 'data-testid': 'claim' }}>
        x
      </StatusPill>,
    )
    const pill = screen.getByTestId('claim').querySelector<HTMLElement>('[data-status-pill]')!
    const mine = overlayClaims().filter((c) => c.kind === 'toast')
    expect(mine).toHaveLength(1)
    expect(mine[0].element).toBe(pill)
    unmount()
    expect(overlayClaims().filter((c) => c.kind === 'toast')).toEqual([])
  })
})

// @vitest-environment jsdom
// The web client's version bar takes its whole look from the theme, as the
// status pill it sits above does: the same surface, and the shared Button.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { STATUS_PILL_SURFACE } from '@/components/StatusPill'
import type { BundleBar } from './bundle-version'
import { WebBundleBarView } from './WebBundleBar'

const src = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'WebBundleBar.tsx'), 'utf8')
const UPDATED: BundleBar = { kind: 'updated', version: '9.8.4', target: '/app/9.8.4/index.html', via: 'direct' }
const MISSING: BundleBar = { kind: 'missing', version: '9.8.4', bundleVersion: '9.8.3' }

function show(bar: BundleBar, onDismiss = (): void => {}): { strip: HTMLElement; box: HTMLElement } {
  render(<WebBundleBarView bar={bar} onDismiss={onDismiss} />)
  const strip = screen.getByRole('status')
  return { strip, box: strip.firstElementChild as HTMLElement }
}

afterEach(cleanup)

describe('the web version bar', () => {
  it('guard: no fixed colour behind theme-coloured text, not even as a fallback', () => {
    // A fixed ground under the theme's text is dark on dark in a light theme.
    // The theme's own defaults (:root) cover a page with no theme chosen yet.
    expect(src).not.toMatch(/(?:rgb|hsl|okl(?:ab|ch)|color-mix)a?\(/)
    expect(src).not.toMatch(/#[0-9a-fA-F]{3,8}\b/)
  })

  it('guard: the bar is the status pill’s surface, with nothing painted by hand', () => {
    const { strip, box } = show(UPDATED)
    for (const c of STATUS_PILL_SURFACE.split(' ')) expect(box.classList.contains(c), c).toBe(true)
    expect(box.getAttribute('data-material')).toBe('raised')
    expect(box.getAttribute('data-floating')).toBe('menu')
    // Terminal's drop shadow comes from the strip. The bar itself stays square there.
    expect(strip.getAttribute('data-k2-chamfer-float')).toBe('menu')
    expect(box.hasAttribute('data-k2-chamfer')).toBe(false)
    for (const p of ['background', 'color', 'border', 'borderRadius', 'boxShadow', 'fontFamily', 'fontSize'] as const) {
      expect([p, box.style[p]]).toEqual([p, ''])
    }
  })

  it('guard: Reload and Dismiss are the shared small Button, and Dismiss keeps its name', () => {
    expect(src).not.toContain('<button')
    const onDismiss = vi.fn()
    show(UPDATED, onDismiss)
    const buttons = screen.getAllByRole('button')
    expect(buttons.map((b) => b.getAttribute('aria-label') ?? b.textContent)).toEqual(['Reload', 'Dismiss'])
    for (const b of buttons) {
      expect(b.getAttribute('data-k2-button')).toBe('sm')
      expect(b.getAttribute('style')).toBeNull()
    }
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }))
    expect(onDismiss).toHaveBeenCalledTimes(1)
  })

  it('guard: the note about an unpublished client offers only Dismiss', () => {
    show(MISSING)
    expect(screen.getAllByRole('button').map((b) => b.getAttribute('aria-label'))).toEqual(['Dismiss'])
  })

  it('guard: it stays above the status pill, and only the bar itself takes clicks', () => {
    const { strip, box } = show(UPDATED)
    expect(strip.style.position).toBe('fixed')
    expect(strip.style.bottom).toBe('3.75rem')
    expect(strip.style.pointerEvents).toBe('none')
    expect(box.style.pointerEvents).toBe('auto')
  })
})

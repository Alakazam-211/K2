// @vitest-environment jsdom
//
// The Home | Server top bar is on by default (0.47.5): an unset switch is on,
// '0' on this computer turns it off (the earlier bar), '1' is on. It still
// never applies where Zen doesn't exist: the hosted web client, a Focus
// window or a ticket window. Settings → General → Troubleshooting → "Home
// and Server top bar" is the switch, shown only where the bar can apply.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, renderHook, screen } from '@testing-library/react'

const h = vi.hoisted(() => ({ web: false, label: 'main' as string | null }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => {
    if (h.label === null) throw new Error('not in Tauri')
    return { label: h.label }
  },
}))
vi.mock('@/web/features', async (orig) => {
  const real = await orig<typeof import('@/web/features')>()
  return {
    ...real,
    webFeatures: new Proxy(real.webFeatures, {
      get: (t, k) => (k === 'zen' ? !h.web : Reflect.get(t, k)),
    }),
  }
})

import { NAV_HOME_SERVER_KEY, homeServerNavOn, useHomeServerNav } from './nav-mode'
import { __resetZenAvailableForTests } from '@/lib/zen/zen-platform'
import { HOME_SERVER_BAR_LABEL, HomeServerBarRow } from '@/components/Settings/sections/HomeServerBarRow'

function windowIs(hash: string, label: string | null = 'main', web = false): void {
  h.web = web
  h.label = label
  window.location.hash = hash
  __resetZenAvailableForTests()
}

beforeEach(() => {
  localStorage.removeItem(NAV_HOME_SERVER_KEY)
  windowIs('')
})

afterEach(() => {
  cleanup()
  localStorage.removeItem(NAV_HOME_SERVER_KEY)
  windowIs('')
})

describe('on by default', () => {
  it('unset is on; "0" is the earlier bar; "1" is on', () => {
    expect(homeServerNavOn()).toBe(true)
    const { result, rerender } = renderHook(() => useHomeServerNav())
    expect(result.current).toBe(true)
    localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
    expect(homeServerNavOn()).toBe(false)
    localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
    expect(homeServerNavOn()).toBe(true)
    localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
    rerender()
    expect(result.current).toBe(false)
  })

  it('never in the hosted web client, a Focus window or a ticket window, even unset', () => {
    windowIs('', 'main', true)
    expect(homeServerNavOn()).toBe(false)
    windowIs('#focus=w1')
    expect(homeServerNavOn()).toBe(false)
    windowIs('', 'focus-w1')
    expect(homeServerNavOn()).toBe(false)
    windowIs('#ticket=t1')
    expect(homeServerNavOn()).toBe(false)
    windowIs('', 'window-ticket-t1')
    expect(homeServerNavOn()).toBe(false)
    // "1" doesn't make it apply there either.
    localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
    expect(homeServerNavOn()).toBe(false)
    // A plain window outside Tauri (a regular one).
    windowIs('', null)
    expect(homeServerNavOn()).toBe(true)
  })
})

describe('Settings → General: "Home and Server top bar"', () => {
  it('on when unset; off stores "0" (the earlier bar); on again clears it', () => {
    render(<HomeServerBarRow />)
    const toggle = screen.getByRole('switch', { name: HOME_SERVER_BAR_LABEL })
    expect(toggle.getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText(/Off: the earlier top bar\./)).toBeTruthy()
    act(() => void fireEvent.click(toggle))
    expect(localStorage.getItem(NAV_HOME_SERVER_KEY)).toBe('0')
    expect(homeServerNavOn()).toBe(false)
    expect(screen.getByRole('switch', { name: HOME_SERVER_BAR_LABEL }).getAttribute('aria-checked')).toBe('false')
    act(() => void fireEvent.click(screen.getByRole('switch', { name: HOME_SERVER_BAR_LABEL })))
    expect(localStorage.getItem(NAV_HOME_SERVER_KEY)).toBeNull()
    expect(homeServerNavOn()).toBe(true)
  })

  it('not offered where the bar can’t apply (hosted web, Focus and ticket windows)', () => {
    for (const [hash, label, web] of [
      ['', 'main', true],
      ['#focus=w1', 'main', false],
      ['#ticket=t1', 'main', false],
    ] as const) {
      windowIs(hash, label, web)
      const { container } = render(<HomeServerBarRow />)
      expect(container.innerHTML).toBe('')
      cleanup()
    }
  })
})

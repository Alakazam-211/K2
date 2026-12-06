// @vitest-environment jsdom

// The Usage page's Antigravity card: it renders the daemon's two switches
// (limits on and tokens off by default) and sends the owner's flip.

import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (...a: unknown[]) => h.daemonCliGet(...a),
  daemonCliPost: (...a: unknown[]) => h.daemonCliPost(...a),
}))

import { AGY_ROUTE, AGY_SET_ROUTE, AntigravitySettings, MAC_DEFAULT_NOTE, limitsNote, parseAntigravityStatus } from './AntigravitySettings'
import type { ServerScope } from '@/kessel/server-scope'

const scope = { key: 'local' } as unknown as ServerScope

function status(
  over: { limits?: boolean; defaultOn?: boolean; tokens?: boolean; found?: boolean; version?: string | null; supported?: boolean | null; unreadable?: number } = {},
): unknown {
  return {
    airgap: false,
    limits: {
      enabled: over.limits ?? true,
      defaultOn: over.defaultOn ?? true,
      agy: { found: over.found ?? true, version: over.version === undefined ? '1.5.25' : over.version, supported: over.supported ?? true, minVersion: '1.5.22' },
      row: null,
    },
    tokens: {
      enabled: over.tokens ?? false,
      unreadable: Array.from({ length: over.unreadable ?? 0 }, (_, i) => ({ file: `c${i}.db`, reason: 'step 0: unsupported wire type 7' })),
    },
  }
}

function toggle(name: string): HTMLButtonElement {
  return screen.getByRole('switch', { name }) as HTMLButtonElement
}

beforeEach(() => {
  cleanup()
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
})

describe('AntigravitySettings', () => {
  it('shows limits on and token history off by default, as the daemon says', async () => {
    h.daemonCliGet.mockResolvedValue(status())
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(toggle('Show Antigravity limits').getAttribute('aria-checked')).toBe('true'))
    expect(toggle('Read Antigravity token history').getAttribute('aria-checked')).toBe('false')
    expect(h.daemonCliGet).toHaveBeenCalledWith(scope, AGY_ROUTE)
    expect(screen.getByTestId('usage-antigravity-limits-note').textContent).toBe('Using agy 1.5.25.')
  })

  it('turning token history on posts only that key and shows the daemon’s answer', async () => {
    h.daemonCliGet.mockResolvedValue(status())
    h.daemonCliPost.mockResolvedValue(status({ tokens: true }))
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(toggle('Read Antigravity token history')).toBeTruthy())
    fireEvent.click(toggle('Read Antigravity token history'))
    await waitFor(() => expect(toggle('Read Antigravity token history').getAttribute('aria-checked')).toBe('true'))
    expect(h.daemonCliPost).toHaveBeenCalledTimes(1)
    expect(h.daemonCliPost).toHaveBeenCalledWith(scope, AGY_SET_ROUTE, { tokens: true })
  })

  it('turning limits off posts limits:false', async () => {
    h.daemonCliGet.mockResolvedValue(status())
    h.daemonCliPost.mockResolvedValue(status({ limits: false }))
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(toggle('Show Antigravity limits')).toBeTruthy())
    fireEvent.click(toggle('Show Antigravity limits'))
    await waitFor(() => expect(toggle('Show Antigravity limits').getAttribute('aria-checked')).toBe('false'))
    expect(h.daemonCliPost).toHaveBeenCalledWith(scope, AGY_SET_ROUTE, { limits: false })
    expect(screen.getByTestId('usage-antigravity-limits-note').textContent).toBe('Off: agy is never run for limits.')
  })

  it('a refusal shows the daemon’s words and keeps the switch as it was', async () => {
    h.daemonCliGet.mockResolvedValue(status())
    h.daemonCliPost.mockRejectedValue(new Error('only the server’s owner turns Antigravity usage on or off'))
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(toggle('Read Antigravity token history')).toBeTruthy())
    fireEvent.click(toggle('Read Antigravity token history'))
    await waitFor(() => expect(screen.getByTestId('usage-antigravity-error').textContent).toContain('owner'))
    expect(toggle('Read Antigravity token history').getAttribute('aria-checked')).toBe('false')
  })

  it('says when history files couldn’t be read, and only while token history is on', async () => {
    h.daemonCliGet.mockResolvedValue(status({ tokens: true, unreadable: 2 }))
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(screen.getByTestId('usage-antigravity-unreadable').textContent).toContain('2 files'))
    cleanup()
    h.daemonCliGet.mockResolvedValue(status({ tokens: false, unreadable: 2 }))
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(toggle('Read Antigravity token history')).toBeTruthy())
    expect(screen.queryByTestId('usage-antigravity-unreadable')).toBeNull()
  })

  it('read-only for anyone who may not write, and no card on a daemon without the route', async () => {
    h.daemonCliGet.mockResolvedValue(status())
    render(<AntigravitySettings scope={scope} canEdit={false} />)
    await waitFor(() => expect(toggle('Show Antigravity limits').disabled).toBe(true))
    expect(toggle('Read Antigravity token history').disabled).toBe(true)
    expect(screen.getByTestId('usage-antigravity-owner-only')).toBeTruthy()
    cleanup()
    h.daemonCliGet.mockRejectedValue(new Error('404'))
    const { container } = render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(h.daemonCliGet).toHaveBeenCalledTimes(2))
    expect(container.querySelector('[data-testid="usage-antigravity"]')).toBeNull()
  })

  it('on a Mac server (limits off by default) the row says why; elsewhere it says nothing extra', async () => {
    h.daemonCliGet.mockResolvedValue(status({ limits: false, defaultOn: false }))
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(screen.getByTestId('usage-antigravity-mac-default').textContent).toBe(MAC_DEFAULT_NOTE))
    expect(MAC_DEFAULT_NOTE).toBe('Off by default on Mac until we’ve confirmed it never asks for your Keychain.')
    expect(toggle('Show Antigravity limits').getAttribute('aria-checked')).toBe('false')
    cleanup()
    h.daemonCliGet.mockResolvedValue(status())
    render(<AntigravitySettings scope={scope} canEdit />)
    await waitFor(() => expect(toggle('Show Antigravity limits')).toBeTruthy())
    expect(screen.queryByTestId('usage-antigravity-mac-default')).toBeNull()
  })

  it('the limits note names what the server sees', () => {
    const s = (o: Parameters<typeof status>[0]) => parseAntigravityStatus(status(o))!
    expect(limitsNote(s({ found: false }))).toBe('agy is not installed on this server, so there is nothing to show.')
    expect(limitsNote(s({ version: '1.5.21', supported: false }))).toBe('Needs agy 1.5.22 or newer (this server has 1.5.21).')
    expect(parseAntigravityStatus({ harnesses: [] })).toBeNull()
  })
})

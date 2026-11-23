// @vitest-environment jsdom
// Multi-zone A2b: on a box whose address its provider manages (the daemon's
// /cli/tunnel/status reports a names list whose primary zone is not ours),
// Settings → Tunnel offers no address to pick: the daemon refuses a switch
// or a re-bind there. A box on our zone keeps the picker, as before.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) =>
    cmd === 'k2_account_session_get' ? JSON.stringify({ refreshToken: 'rt-1', email: 'owner@acme.example' }) : null,
  ),
}))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 1, token: 'tok' })),
  getLocalDaemonWs: vi.fn(async () => ({ port: 1, token: 'tok' })),
  daemonHttpBase: () => 'http://daemon.test',
  invalidateDaemonWs: vi.fn(),
}))
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onTunnelIdentityChanged: () => () => undefined,
}))
vi.mock('./TunnelUrlsPanel', () => ({ TunnelUrlsPanel: () => <div data-testid="tunnel-sites" /> }))
// Signed in to the account, with one address.
vi.mock('../lib/k2-account', async (orig) => ({
  ...(await orig<typeof import('../lib/k2-account')>()),
  refreshSession: vi.fn(async () => ({ accessToken: 'at-1', refreshToken: 'rt-1', email: 'owner@acme.example' })),
  listSubdomains: vi.fn(async () => [{ label: 'alex', status: 'active', tunnel_token: 'tt-1' }]),
}))

import { K2ConnectSection } from './K2ConnectSection'
import { MANAGED_BY_PROVIDER_HINT } from '../lib/tunnel-switch'

class FakeResizeObserver {
  observe(): void {}
  disconnect(): void {}
  unobserve(): void {}
}

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
}

let primaryZone: string | undefined

beforeEach(() => {
  primaryZone = undefined
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string) => {
      const path = new URL(url).pathname
      if (path === '/cli/auth/whoami') return json({ owner: true, role: 'owner' })
      if (path === '/cli/tunnel/config') {
        return json({ serverAddr: '', serverPort: 0, subdomain: 'alex', tokenSet: true, publicUrl: null, autoStart: true, e2e: true, e2eEffective: true, enabled: true, released: false })
      }
      if (path === '/cli/tunnel/status') {
        return json({
          running: true,
          public_url: primaryZone ? `https://alex.${primaryZone}` : 'https://alex.k2.dev',
          frpc_installed: true,
          enabled: true,
          released: false,
          subdomain: 'alex',
          names_mode: primaryZone && primaryZone !== 'k2.dev' ? 'on' : 'off',
          ...(primaryZone ? { primary_zone: primaryZone } : {}),
        })
      }
      throw new Error(`unexpected fetch ${path}`)
    }),
  )
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('Tunnel: an address the provider manages', () => {
  it('a partner primary zone: no address picker, the plain hint instead', async () => {
    primaryZone = 'partner.example'
    render(<K2ConnectSection panel="tunnel" />)
    await screen.findByText(MANAGED_BY_PROVIDER_HINT)
    expect(screen.queryByRole('button', { name: 'Address' })).toBeNull()
  })

  it('our zone (a k2.dev primary, or no list): the picker, as before', async () => {
    for (const zone of ['k2.dev', undefined]) {
      primaryZone = zone
      render(<K2ConnectSection panel="tunnel" />)
      expect(await screen.findByRole('button', { name: 'Address' })).toBeTruthy()
      expect(screen.queryByText(MANAGED_BY_PROVIDER_HINT)).toBeNull()
      cleanup()
    }
  })
})

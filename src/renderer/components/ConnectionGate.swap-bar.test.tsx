// @vitest-environment jsdom
//
// Which bar the connecting screen draws: through the real ConnectionGate,
// GateChrome is told `swap` only when the window was on another server first
// (a server picked while connected). The first connect at startup is not a
// swap. GateChrome itself (the pending Home | Server bar) is tested in
// TopBar/PendingNavBar.test.tsx.
//
// The sign-in page (RemoteSignIn) is told the same: a sign-in once a bar was
// up draws the pending bar for its server (`signInTo`); the startup sign-in
// doesn't. And the hand-off from connecting to signing in draws both bars in
// one commit, so there is no frame without one.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.hoisted(() => {
  // Stores evaluated on import fetch at once; nothing here reaches a network.
  globalThis.fetch = (async () => new Response('{}', { status: 200 })) as typeof fetch
})

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'daemon_ws_url') return { state: 'available', port: 4100, token: 'own' }
    return null
  }),
}))
vi.mock('@tauri-apps/api/app', () => ({ getVersion: async () => '9.9.9' }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/components/TopBar/GateChrome', () => ({
  default: ({ swap, signInTo }: { swap?: boolean; signInTo?: { id: string } }) => (
    <div data-gate-chrome="" data-swap={swap ? 'yes' : 'no'} data-sign-in-to={signInTo ? signInTo.id : ''} />
  ),
}))
vi.mock('@/App', () => ({
  default: () => <div data-stub-app="" />,
  HomeRoomsHost: () => null,
  ZenHost: () => null,
  CallRingHost: () => null,
}))

import { act, cleanup, render, waitFor } from '@testing-library/react'
import { ConnectionGate } from './ConnectionGate'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const C: ConnectHost = {
  id: 'id-c', label: 'Box C', hostname: 'c.k2.dev', port: 443, secure: true,
  token: 'tok-c', remember: false, lastConnectedAt: null,
} as ConnectHost

/** A saved server with no session and no username: picking it opens the sign-in. */
const D: ConnectHost = {
  id: 'id-d', label: 'Box D', hostname: 'd.example.test', port: 443, secure: true,
  token: '', remember: false, lastConnectedAt: null,
} as ConnectHost

const bars = (root: ParentNode): Array<{ swap: string | null; signInTo: string | null }> =>
  Array.from(root.querySelectorAll('[data-gate-chrome]')).map((b) => ({
    swap: b.getAttribute('data-swap'),
    signInTo: b.getAttribute('data-sign-in-to'),
  }))

/** This computer answers ready; Box C stays on its migration (never ready). */
function stubServers(): void {
  vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/boot-status')) {
      const phase = url.includes('c.k2.dev') ? 'migrating' : 'ready'
      return new Response(JSON.stringify({ version: '9.9.9', protocol: 1, phase, detail: '' }), { status: 200 })
    }
    return new Response('{}', { status: 200 })
  })
}

beforeEach(() => {
  stubServers()
  useConnectHostStore.setState({
    hosts: [C, D],
    activeHost: 'local',
    pendingSignIn: null,
    hydrateFromDisk: async () => undefined,
  } as never)
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], pendingSignIn: null } as never)
})

describe('the connecting screen tells GateChrome when it is a server swap', () => {
  it('startup is not a swap; picking another server once connected is', async () => {
    const view = render(<ConnectionGate />)
    // Startup: the first connect.
    expect(view.container.querySelector('[data-gate-chrome]')?.getAttribute('data-swap')).toBe('no')
    await waitFor(() => expect(view.container.querySelector('[data-stub-app]')).not.toBe(null), { timeout: 5_000 })

    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    await waitFor(() => expect(view.container.querySelector('[data-gate-chrome]')).not.toBe(null), { timeout: 5_000 })
    expect(view.container.querySelector('[data-stub-app]')).toBe(null)
    expect(view.container.querySelector('[data-gate-chrome]')?.getAttribute('data-swap')).toBe('yes')
  })

  it('a first connect straight to a saved server (startup on a remote) is not a swap', async () => {
    useConnectHostStore.setState({ activeHost: C } as never)
    const view = render(<ConnectionGate />)
    await new Promise((r) => setTimeout(r, 300))
    expect(view.container.querySelector('[data-stub-app]')).toBe(null)
    expect(view.container.querySelector('[data-gate-chrome]')?.getAttribute('data-swap')).toBe('no')
  })
})

describe('the sign-in page\'s bar', () => {
  it('a server picked once connected that needs a password: the sign-in draws the pending bar for it', async () => {
    const view = render(<ConnectionGate />)
    await waitFor(() => expect(view.container.querySelector('[data-stub-app]')).not.toBe(null), { timeout: 5_000 })
    expect(bars(view.container)).toEqual([])
    act(() => {
      useConnectHostStore.getState().pickHost(D)
    })
    await waitFor(() => expect(bars(view.container)).toEqual([{ swap: 'no', signInTo: 'id-d' }]), { timeout: 5_000 })
    // The window is still on this computer underneath.
    expect(view.container.querySelector('[data-stub-app]')).not.toBe(null)
  })

  it('the startup sign-in (no bar shown yet) keeps today\'s bar', async () => {
    useConnectHostStore.setState({ activeHost: D } as never)
    const view = render(<ConnectionGate />)
    await waitFor(() => expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('id-d'), { timeout: 5_000 })
    await waitFor(() => expect(bars(view.container)).toHaveLength(2))
    expect(bars(view.container)).toEqual([
      { swap: 'no', signInTo: '' },
      { swap: 'no', signInTo: '' },
    ])
  })

  it('connecting, then sign-in (the session was refused): both bars in the same commit, never none', async () => {
    const view = render(<ConnectionGate />)
    await waitFor(() => expect(view.container.querySelector('[data-stub-app]')).not.toBe(null), { timeout: 5_000 })
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    await waitFor(() => expect(bars(view.container)).toEqual([{ swap: 'yes', signInTo: '' }]), { timeout: 5_000 })
    // The first-connect probe's answer for a dead session.
    act(() => {
      useConnectHostStore.getState().expireSession(C.id)
    })
    // Right after the commit that raised the sign-in: the connecting bar is
    // still drawn under the page, and the page draws the pending bar for C.
    expect(bars(view.container)).toEqual([
      { swap: 'yes', signInTo: '' },
      { swap: 'no', signInTo: 'id-c' },
    ])
  })
})

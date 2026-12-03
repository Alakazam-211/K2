// @vitest-environment jsdom
//
// A server switch through the real ConnectionGate keeps the last screen up
// (a still copy, lib/server-swap-curtain) until the new server's app paints
// its first content, then takes it down; a failed connect or a sign-in
// takes it down at once; nothing reaches the old app meanwhile; and a cold
// start mounts the app once with no curtain.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => {
  // Stores evaluated on import fetch at once; nothing here reaches a network.
  globalThis.fetch = (async () => new Response('{}', { status: 200 })) as typeof fetch
  return {
    mounts: [] as string[],
    unmounts: [] as string[],
    clicks: 0,
    keys: 0,
    /** Box C's /boot-status: answers ready, or the request fails. */
    cDown: false,
    /** This computer's /boot-status never says ready (a startup that waits). */
    localWaits: false,
  }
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
// A stand-in App: says which server it was mounted for, uses the real
// first-paint hook, and has content once the test says so.
vi.mock('@/App', async () => {
  const React = await import('react')
  const { create } = await import('zustand')
  const { useHostSwitchPaints } = await import('@/hooks/useHostSwitchPaints')
  const { activeHostKey, useConnectHostStore } = await import('@/stores/connect-host')
  const useContent = create<{ ready: Record<string, boolean> }>(() => ({ ready: {} }))
  function App(): React.JSX.Element {
    const [key] = React.useState(() => activeHostKey(useConnectHostStore.getState().activeHost))
    const ready = useContent((s) => s.ready[key] === true)
    useHostSwitchPaints(ready)
    React.useEffect(() => {
      h.mounts.push(key)
      return () => {
        h.unmounts.push(key)
      }
    }, [key])
    return (
      <div data-stub-app={key}>
        <button type="button" data-old-button="" onClick={() => { h.clicks += 1 }}>Open</button>
        <input data-old-input="" onKeyDown={() => { h.keys += 1 }} />
      </div>
    )
  }
  return { default: App, HomeRoomsHost: () => null, ZenHost: () => null, CallRingHost: () => null, useContent }
})

import { act, cleanup, render, waitFor } from '@testing-library/react'
import { ConnectionGate } from './ConnectionGate'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { SWAP_CURTAIN_MAX_MS, resetSwapCurtainForTests } from '@/lib/server-swap-curtain'
import { setPerfCountSink } from '@/lib/perf/perf-count'
import { getSwitchTimings, resetSwitchTimingForTests } from '@/lib/switch-timing'
import * as AppStub from '@/App'

const useContent = (AppStub as unknown as { useContent: { setState(s: { ready: Record<string, boolean> }): void } }).useContent

const C: ConnectHost = {
  id: 'id-c', label: 'Box C', hostname: 'c.k2.dev', port: 443, secure: true,
  token: 'tok-c', remember: false, lastConnectedAt: null,
} as ConnectHost
const C_KEY = 'id-c:c.k2.dev:443'
/** A saved server with no session: switching to it needs a password. */
const D: ConnectHost = {
  id: 'id-d', label: 'Box D', hostname: 'd.example.test', port: 443, secure: true,
  token: '', remember: false, lastConnectedAt: null,
} as ConnectHost

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms))
const curtain = (): HTMLElement | null => document.querySelector('[data-server-swap-curtain]')

let root: HTMLElement
let counts: Record<string, number>
/** Every curtain that ever went up in this test. */
let raised: number
let watch: MutationObserver

beforeEach(() => {
  h.mounts.length = 0
  h.unmounts.length = 0
  h.clicks = 0
  h.keys = 0
  h.cDown = false
  h.localWaits = false
  counts = {}
  setPerfCountSink((name, n) => {
    counts[name] = (counts[name] ?? 0) + n
  })
  resetSwitchTimingForTests()
  useContent.setState({ ready: {} })
  vi.stubGlobal('fetch', async (input: RequestInfo | URL) => {
    const url = String(input)
    if (url.includes('/boot-status')) {
      const remote = url.includes('c.k2.dev')
      if (remote && h.cDown) throw new TypeError('Failed to fetch')
      const phase = !remote && h.localWaits ? 'migrating' : 'ready'
      return new Response(JSON.stringify({ version: '9.9.9', protocol: 1, phase, detail: '' }), { status: 200 })
    }
    return new Response('{}', { status: 200 })
  })
  useConnectHostStore.setState({
    hosts: [C, D],
    activeHost: 'local',
    pendingSignIn: null,
    hydrateFromDisk: async () => undefined,
  } as never)
  root = document.createElement('div')
  root.id = 'root'
  document.body.appendChild(root)
  raised = 0
  watch = new MutationObserver((records) => {
    for (const r of records) {
      for (const n of Array.from(r.addedNodes)) {
        if (n instanceof HTMLElement && n.hasAttribute('data-server-swap-curtain')) raised += 1
      }
    }
  })
  watch.observe(document.body, { childList: true })
})

afterEach(() => {
  watch.disconnect()
  cleanup()
  resetSwapCurtainForTests()
  setPerfCountSink(null)
  root.remove()
  vi.unstubAllGlobals()
  delete (HTMLElement.prototype as { animate?: unknown }).animate
  useConnectHostStore.setState({ activeHost: 'local', hosts: [], pendingSignIn: null } as never)
})

/** Start on this computer with its app up. */
async function startOnLocal(): Promise<void> {
  render(<ConnectionGate />, { container: root })
  await waitFor(() => expect(h.mounts).toEqual(['local']), { timeout: 5_000 })
}

describe('a server switch keeps the last screen up until the new server has content', () => {
  it('the old screen stays (a still copy) through connect and first paint, and goes on first content', async () => {
    await startOnLocal()
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    // The old app is gone at once (its sockets close as before) ...
    expect(h.unmounts).toEqual(['local'])
    expect(root.querySelector('[data-stub-app]')).toBe(null)
    // ... and its picture is up, outside the app's root.
    const c = curtain()
    expect(c?.querySelector('[data-stub-app="local"]')).not.toBe(null)
    expect(root.contains(c)).toBe(false)

    // The new app mounts once (never against the old server's accept).
    await waitFor(() => expect(h.mounts).toEqual(['local', C_KEY]), { timeout: 5_000 })
    await sleep(120)
    expect(h.mounts).toEqual(['local', C_KEY])
    expect(counts['serverswitch.mount']).toBe(2)
    // First paint, no content yet: still up.
    expect(curtain()).toBe(c)

    act(() => {
      useContent.setState({ ready: { [C_KEY]: true } })
    })
    await waitFor(() => expect(curtain()).toBe(null), { timeout: 300 })
    expect(root.querySelector(`[data-stub-app="${C_KEY}"]`)).not.toBe(null)

    const host = getSwitchTimings().find((t) => t.kind === 'host')
    expect(host?.target).toBe(C_KEY)
    for (const s of ['old_unmount', 'gate_ready', 'app_paint', 'content_paint'] as const) {
      expect(host?.stages[s]).toBeGreaterThanOrEqual(0)
    }
    expect(host!.stages.old_unmount!).toBeLessThanOrEqual(host!.stages.gate_ready!)
    expect(host!.stages.app_paint!).toBeLessThanOrEqual(host!.stages.content_paint!)
  })

  it('a new app with no content yet: the copy goes soon after its first paint, well before the cap', async () => {
    await startOnLocal()
    const t0 = performance.now()
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    expect(curtain()).not.toBe(null)
    await waitFor(() => expect(h.mounts).toEqual(['local', C_KEY]), { timeout: 5_000 })
    await waitFor(() => expect(curtain()).toBe(null), { timeout: 2_000 })
    expect(performance.now() - t0).toBeLessThan(SWAP_CURTAIN_MAX_MS)
  })

  it('nothing reaches the old app while its picture fades out', async () => {
    // A fade that runs until the test ends.
    ;(HTMLElement.prototype as { animate?: unknown }).animate = vi.fn(() => ({ onfinish: null, oncancel: null }))
    await startOnLocal()
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    const c = curtain()!
    expect(c.firstElementChild?.hasAttribute('inert')).toBe(true)
    expect(c.getAttribute('aria-hidden')).toBe('true')
    expect(c.style.pointerEvents).toBe('auto')
    await waitFor(() => expect(h.mounts).toEqual(['local', C_KEY]), { timeout: 5_000 })
    act(() => {
      useContent.setState({ ready: { [C_KEY]: true } })
    })
    await waitFor(() => expect(c.style.opacity).toBe('0'))
    expect(c.isConnected).toBe(true)
    // Clicks and keys on the fading picture do nothing.
    ;(c.querySelector('[data-old-button]') as HTMLButtonElement).click()
    c.querySelector('[data-old-input]')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }))
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'b', bubbles: true }))
    expect(h.clicks).toBe(0)
    expect(h.keys).toBe(0)
    // The old app was unmounted at the click; only the new one is live.
    expect(h.unmounts).toEqual(['local'])
  })
})

describe('the gate and sign-in screens still show when needed', () => {
  it('a failed connect: the copy goes at the first failed answer, and the connecting screen shows', async () => {
    h.cDown = true
    await startOnLocal()
    const t0 = performance.now()
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    expect(curtain()).not.toBe(null)
    await waitFor(() => expect(curtain()).toBe(null), { timeout: 1_500 })
    expect(performance.now() - t0).toBeLessThan(SWAP_CURTAIN_MAX_MS / 2)
    expect(root.querySelector('[data-gate-chrome]')?.getAttribute('data-swap')).toBe('yes')
    expect(h.mounts).toEqual(['local'])
  })

  it('the server asks to sign in: the copy goes in that same change, before the sign-in paints', async () => {
    await startOnLocal()
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    expect(curtain()).not.toBe(null)
    act(() => {
      useConnectHostStore.getState().expireSession(C.id)
    })
    expect(curtain()).toBe(null)
    expect(root.querySelector('[data-gate-chrome][data-sign-in-to="id-c"]')).not.toBe(null)
  })

  it('a switch to a server that needs a password raises nothing', async () => {
    await startOnLocal()
    act(() => {
      useConnectHostStore.getState().selectHost(D)
    })
    await waitFor(() => expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('id-d'), { timeout: 5_000 })
    expect(raised).toBe(0)
  })

  it('finishing a sign-in switches with no copy of the sign-in page left up', async () => {
    await startOnLocal()
    act(() => {
      useConnectHostStore.getState().pickHost(D)
    })
    await waitFor(() => expect(root.querySelector('[data-gate-chrome][data-sign-in-to="id-d"]')).not.toBe(null))
    // What RemoteSignIn does once the password is accepted.
    act(() => {
      useConnectHostStore.getState().selectHost({ ...D, token: 'tok-d' })
    })
    expect(curtain()).toBe(null)
    // Let the body watcher's records arrive.
    await sleep(20)
    expect(raised).toBe(0)
  })
})

describe('cold start', () => {
  it('mounts the app once, with no curtain', async () => {
    await startOnLocal()
    await sleep(300)
    expect(h.mounts).toEqual(['local'])
    expect(counts['serverswitch.mount']).toBe(1)
    expect(raised).toBe(0)
  })

  it('a server picked before anything was on screen raises nothing, and its app mounts once', async () => {
    h.localWaits = true
    render(<ConnectionGate />, { container: root })
    await sleep(100)
    act(() => {
      useConnectHostStore.getState().selectHost(C)
    })
    await waitFor(() => expect(h.mounts).toEqual([C_KEY]), { timeout: 5_000 })
    await sleep(100)
    expect(h.mounts).toEqual([C_KEY])
    expect(raised).toBe(0)
  })
})

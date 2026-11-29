// @vitest-environment jsdom
// Settings → Logs → Compliance reads the server the window shows: switching
// servers reads and shows the new server's card, never the one before it,
// even when the old server's answer arrives after the switch.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, cleanup, act, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

const h = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: h.get, daemonCliPost: h.post }))

import { ComplianceSection } from './ComplianceSection'
import { loadComplianceFixture } from './compliance-fixtures'
import type { ComplianceCard } from './compliance-api'
import { useComplianceLocation, useComplianceSource } from './compliance-location'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const SERVER_02 = {
  id: 'h-server-02',
  label: 'server-02',
  hostname: 'server-02.k2.dev',
  port: 443,
  secure: true,
  token: '',
} as ConnectHost

let base: ComplianceCard
/** Each card read: the host the scope named at the time of the call. */
let asked: string[]
/** The first server's answer, held until the test lets it go. */
let releaseFirst: (() => void) | null

function heading(): string {
  return screen.getByTestId('compliance-heading').textContent ?? ''
}

beforeEach(async () => {
  cleanup()
  base = (await loadComplianceFixture('expected-current-build')).card
  asked = []
  releaseFirst = null
  useComplianceLocation.setState({ href: 'compliance' })
  useComplianceSource.setState({ fixture: null })
  useConnectHostStore.setState({ activeHost: 'local' })
  h.get.mockReset()
  h.post.mockReset()
  h.get.mockImplementation(async (scope: ServerScope, route: string) => {
    if (route !== 'compliance/card') throw new Error(`unexpected route ${route}`)
    const host = scope.hostKey
    asked.push(host)
    const card = { ...structuredClone(base), server: host === 'local' ? 'server-01' : 'server-02' }
    return card
  })
})

afterEach(() => {
  cleanup()
})

describe('Compliance follows the server the window shows', () => {
  it('reads through the scope it is given', async () => {
    render(<ComplianceSection scope={primaryScope()} />)
    await waitFor(() => expect(heading()).toContain('server-01'))
    expect(h.get.mock.calls.every((c) => c[0] === primaryScope())).toBe(true)
  })

  it('switching servers reads and shows that server’s card, not the one before', async () => {
    render(<ComplianceSection scope={primaryScope()} />)
    await waitFor(() => expect(heading()).toContain('server-01'))
    expect(asked).toEqual(['local'])

    act(() => useConnectHostStore.setState({ activeHost: SERVER_02 }))
    await waitFor(() => expect(heading()).toContain('server-02'))
    expect(asked).toEqual(['local', 'server-02.k2.dev'])
    expect(heading()).not.toContain('server-01')
  })

  it('an answer from the server before the switch, arriving late, is never shown', async () => {
    const answer = h.get.getMockImplementation()!
    h.get.mockImplementation(async (scope: ServerScope, route: string, query?: unknown, opts?: unknown) => {
      const card = await answer(scope, route, query, opts)
      if ((card as ComplianceCard).server === 'server-01') await new Promise<void>((r) => (releaseFirst = r))
      return card
    })
    render(<ComplianceSection scope={primaryScope()} />)
    await waitFor(() => expect(releaseFirst).not.toBeNull())

    act(() => useConnectHostStore.setState({ activeHost: SERVER_02 }))
    await waitFor(() => expect(heading()).toContain('server-02'))

    await act(async () => {
      releaseFirst?.()
      await new Promise((r) => setTimeout(r, 10))
    })
    expect(heading()).toContain('server-02')
    expect(heading()).not.toContain('server-01')
  })
})

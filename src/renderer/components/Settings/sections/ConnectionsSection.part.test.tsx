// @vitest-environment jsdom
// Connected Servers, `part="saved-list"` (the profile panel): this
// computer's saved servers alone, never the agents on other servers or the
// window's server's paired servers. With no part it is the whole page.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { clearSectionCache } from '../section-cache'
import { cleanup, render, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => undefined }))
vi.mock('./FederationOverview', () => ({ FederationOverview: () => <div data-testid="federation-overview" /> }))
vi.mock('@/lib/host-pool-instance', () => ({ signOutOfHost: vi.fn(async () => undefined) }))
vi.mock('@/lib/host-ops', async (orig) => ({
  ...(await orig<typeof import('@/lib/host-ops')>()),
  hostOpGet: vi.fn(async () => ({ federationEnabled: true })),
  hostBootStatus: vi.fn(async () => ({ phase: 'ready', version: '1.0.0' })),
}))
const fed = vi.hoisted(() => ({ listFederationPeers: vi.fn() }))
vi.mock('@/lib/federation', async (orig) => ({
  ...(await orig<typeof import('@/lib/federation')>()),
  isTrustedPeerHost: vi.fn(async () => false),
  listFederationPeers: fed.listFederationPeers,
}))

import { ConnectionsSection } from './ConnectionsSection'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const HOST: ConnectHost = {
  id: 'h1',
  label: 'z3',
  hostname: 'z3.k2.dev',
  port: 443,
  secure: true,
  username: 'rosson',
  token: 't',
  remember: true,
  lastConnectedAt: null,
}
const REMOTE: ConnectHost = { ...HOST, id: 'h2', label: 'box', hostname: 'box.example.test' }

beforeEach(() => {
  fed.listFederationPeers.mockReset()
  fed.listFederationPeers.mockResolvedValue({ available: true, data: [] })
})
afterEach(cleanup)
afterEach(() => clearSectionCache())

describe('Connected Servers, saved list only', () => {
  it('shows the saved servers and Add, with no agents column', async () => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [HOST], connectionStatus: 'connected' })
    render(<ConnectionsSection part="saved-list" />)
    await waitFor(() => expect(document.querySelector('[data-server-row="z3"]')).not.toBeNull())
    expect(document.querySelector('[data-settings-id="connections.add"]')).not.toBeNull()
    expect(document.querySelector('[data-servers-column="agents"]')).toBeNull()
    expect(document.querySelector('[data-testid="federation-overview"]')).toBeNull()
  })

  it('on another server’s window, shows none of that server’s peers and never reads them', async () => {
    useConnectHostStore.setState({ activeHost: REMOTE, hosts: [HOST, REMOTE], connectionStatus: 'connected' })
    render(<ConnectionsSection part="saved-list" />)
    await new Promise((r) => setTimeout(r, 0))
    expect(document.querySelector('[data-settings-id="connections.active-host-peers"]')).toBeNull()
    expect(document.querySelector('[data-testid="federation-overview"]')).toBeNull()
    expect(fed.listFederationPeers).not.toHaveBeenCalled()
  })

  it('with no part, the whole page as before: peers on another server, agents beside them', async () => {
    useConnectHostStore.setState({ activeHost: REMOTE, hosts: [HOST, REMOTE], connectionStatus: 'connected' })
    render(<ConnectionsSection />)
    await waitFor(() => expect(fed.listFederationPeers).toHaveBeenCalled())
    expect(document.querySelector('[data-settings-id="connections.active-host-peers"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="federation-overview"]')).not.toBeNull()
  })
})

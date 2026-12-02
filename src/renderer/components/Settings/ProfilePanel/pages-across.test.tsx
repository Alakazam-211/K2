// @vitest-environment jsdom
//
// Profile panel → Across your servers: each page mounts Settings' own
// component, Connected Servers asks for the saved list alone, and the App
// Approvals summary counts what waits on each server (none on a server with
// nothing waiting) with the total on the nav badge.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import type { ApprovalServer } from '@/lib/app-approvals-servers'
import type { ServerScope } from '@/kessel/server-scope'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('../sections/K2ConnectSection', async (orig) => ({
  ...(await orig<typeof import('../sections/K2ConnectSection')>()),
  K2ConnectSection: () => <div data-testid="k2-connect-stub" />,
}))
vi.mock('../sections/HomesSyncSection', () => ({
  HomesSyncSection: () => <div data-testid="homes-sync-section" />,
}))
vi.mock('../sections/ConnectionsSection', () => ({
  ConnectionsSection: ({ part }: { part?: string }) => <div data-testid="connections-section" data-part={part ?? 'all'} />,
}))
vi.mock('../sections/ComputeAccessParts', () => ({
  MachinesPart: ({ list }: { list: { controller: string } }) => (
    <div data-testid="machines-part" data-controller={list.controller} />
  ),
}))
const compute = vi.hoisted(() => ({ fetchComputeNodes: vi.fn() }))
vi.mock('../sections/compute-api', async (orig) => ({
  ...(await orig<typeof import('../sections/compute-api')>()),
  fetchComputeNodes: compute.fetchComputeNodes,
}))
vi.mock('../sections/compute-packages-api', async (orig) => ({
  ...(await orig<typeof import('../sections/compute-packages-api')>()),
  onComputeSync: () => () => undefined,
}))
// The approvals badge store and the pool, with the servers set per test.
const approvals = vi.hoisted(() => ({ servers: [] as ApprovalServer[], refresh: vi.fn(async () => undefined) }))
vi.mock('@/stores/app-approvals', async () => {
  const { create } = await import('zustand')
  return {
    useAppApprovalsStore: create(() => ({
      pending: 0,
      windowPending: 0,
      otherPending: 0,
      revision: 0,
      byServer: {} as Record<string, { pending: number; canApprove: boolean }>,
      refresh: approvals.refresh,
    })),
    currentApprovalServers: () => approvals.servers,
  }
})
vi.mock('@/lib/host-pool-instance', async () => {
  const { createStore } = await import('zustand/vanilla')
  return { hostPool: { store: createStore(() => ({ entries: {} })) } }
})

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import ProfilePanel from './ProfilePanel'
import { profilePanelNav } from './profile-panel-pages'
import { useAppApprovalsStore } from '@/stores/app-approvals'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { resetServerIntent } from './server-switch-intent'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const server = (hostKey: string, label: string, isWindow = false): ApprovalServer => ({
  hostKey,
  label,
  isWindow,
  scope: { hostKey, label } as ServerScope,
})

const calls = { close: vi.fn(), server: vi.fn(), own: vi.fn() }

function open(page: string): void {
  render(
    <ProfilePanel
      serverName="This computer"
      onClose={calls.close}
      onOpenServerSettings={calls.server}
      onOpenOwnProfile={calls.own}
      initialPage={page}
    />,
  )
}

/** The window's server (an approver there) with 1 waiting; box with 2; a
 *  server with none waiting; one that hasn't answered yet. */
function fourServers(windowApproves = true): void {
  approvals.servers = [
    server('local', 'This computer', true),
    server('box.example.test', 'box'),
    server('quiet.example.test', 'quiet'),
    server('late.example.test', 'late'),
  ]
  useAppApprovalsStore.setState({
    // The store's own total counts other things too; the badge sums the rows.
    pending: 9,
    windowPending: 1,
    byServer: {
      local: { pending: 7, canApprove: windowApproves },
      'box.example.test': { pending: 2, canApprove: true },
      'quiet.example.test': { pending: 0, canApprove: true },
    },
  })
}

beforeEach(() => {
  for (const f of Object.values(calls)) f.mockReset()
  approvals.refresh.mockClear()
  approvals.servers = []
  useAppApprovalsStore.setState({ pending: 0, windowPending: 0, byServer: {} })
  compute.fetchComputeNodes.mockReset()
  compute.fetchComputeNodes.mockResolvedValue({ nodes: [], waitingCodes: [], controller: 'rosson.k2.dev' })
  useConnectHostStore.setState({ hosts: [] as ConnectHost[], activeHost: 'local' })
})

const realOpenSettings = useSettingsStore.getState().openSettings
const realPickHost = useConnectHostStore.getState().pickHost

afterEach(() => {
  cleanup()
  useSettingsStore.setState({ openSettings: realOpenSettings })
  useConnectHostStore.setState({ pickHost: realPickHost })
})

describe('Across your servers', () => {
  it('lists Home Sync, Connected Servers, App Approvals and Your computers', () => {
    const across = profilePanelNav().find((g) => g.id === 'across')
    expect(across?.pages.map((p) => p.label)).toEqual(['Home Sync', 'Connected Servers', 'App Approvals', 'Your computers'])
  })

  it('Home Sync mounts Settings’ own Home Sync page', async () => {
    open('home-sync')
    expect(await screen.findByTestId('homes-sync-section')).not.toBeNull()
  })

  it('Connected Servers mounts the saved list alone, hinted as saved on this computer', async () => {
    open('connected-servers')
    const section = await screen.findByTestId('connections-section')
    expect(section.getAttribute('data-part')).toBe('saved-list')
    expect(screen.getByTestId('profile-panel-connected-servers').textContent).toContain('saved on this computer')
  })

  it('Connected Servers on another server’s window shows no peers, only the way back', async () => {
    const box: ConnectHost = {
      id: 'h1',
      label: 'box',
      hostname: 'box.example.test',
      port: 443,
      secure: true,
      username: 'me',
      token: 't',
      remember: true,
      lastConnectedAt: null,
    }
    useConnectHostStore.setState({ activeHost: box, hosts: [box] })
    open('connected-servers')
    expect(await screen.findByTestId('profile-panel-servers-elsewhere')).not.toBeNull()
    expect(screen.queryByTestId('connections-section')).toBeNull()
  })

  it('Your computers mounts the Machines card with the window’s server’s nodes, read once on open', async () => {
    open('your-computers')
    expect((await screen.findByTestId('machines-part')).getAttribute('data-controller')).toBe('rosson.k2.dev')
    expect(compute.fetchComputeNodes).toHaveBeenCalledTimes(1)
  })

  it('Your computers says so when compute is off on the server', async () => {
    compute.fetchComputeNodes.mockRejectedValue(new Error(JSON.stringify({ error: { code: 'compute_disabled', hint: 'preview' } })))
    open('your-computers')
    await waitFor(() => expect(screen.getByTestId('profile-panel-computers').textContent).toContain('Compute is off on This computer'))
    expect(screen.queryByTestId('machines-part')).toBeNull()
  })
})

describe('App Approvals waiting on your servers', () => {
  it('counts per server, shows no count where nothing waits, and refreshes once on open', async () => {
    fourServers()
    open('app-approvals')
    await screen.findByTestId('profile-panel-approvals-servers')
    const rows = Array.from(document.querySelectorAll<HTMLElement>('[data-approvals-server]'))
    expect(rows.map((r) => r.dataset.approvalsServer)).toEqual([
      'local',
      'box.example.test',
      'quiet.example.test',
      'late.example.test',
    ])
    const count = (key: string): string | null =>
      document.querySelector(`[data-approvals-count="${key}"]`)?.textContent ?? null
    // The window's server counts by its push, not its last read.
    expect(count('local')).toBe('1 waiting')
    expect(count('box.example.test')).toBe('2 waiting')
    expect(count('quiet.example.test')).toBeNull()
    expect(count('late.example.test')).toBeNull()
    expect(rows[2].textContent).not.toMatch(/\d/)
    expect(approvals.refresh).toHaveBeenCalledTimes(1)
  })

  it('the nav badge shows the total of the rows', async () => {
    fourServers()
    open('home-sync')
    await screen.findByTestId('homes-sync-section')
    expect(document.querySelector('[data-profile-badge="app-approvals"]')?.textContent).toBe('3')
    act(() => useAppApprovalsStore.setState({ windowPending: 4 }))
    expect(document.querySelector('[data-profile-badge="app-approvals"]')?.textContent).toBe('6')
  })

  it('leaves out the window’s server where this login doesn’t approve', async () => {
    fourServers(false)
    open('app-approvals')
    await screen.findByTestId('profile-panel-approvals-servers')
    expect(document.querySelector('[data-approvals-server="local"]')).toBeNull()
    expect(document.querySelector('[data-profile-badge="app-approvals"]')?.textContent).toBe('2')
  })

  it('no badge when nothing waits', async () => {
    approvals.servers = [server('local', 'This computer', true)]
    useAppApprovalsStore.setState({ windowPending: 0, byServer: { local: { pending: 0, canApprove: true } } })
    open('home-sync')
    await screen.findByTestId('homes-sync-section')
    expect(document.querySelector('[data-profile-badge="app-approvals"]')).toBeNull()
  })

  it('the window’s server opens its own App Approvals here', async () => {
    fourServers()
    useSettingsStore.setState({ activeSection: 'general' })
    open('app-approvals')
    await screen.findByTestId('profile-panel-approvals-servers')
    act(() => void fireEvent.click(document.querySelector('[data-approvals-server="local"]') as HTMLElement))
    expect(calls.server).toHaveBeenCalledTimes(1)
    expect(useSettingsStore.getState().activeSection).toBe('app-approvals')
  })

  it('another server’s row switches the window there, then opens its App Approvals', async () => {
    const box = { id: 'h-box', label: 'box', hostname: 'box.example.test', port: 443, secure: true, token: 'sess' } as ConnectHost
    const pickHost = vi.fn()
    const openSettings = vi.fn()
    useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected', hosts: [box], pickHost })
    fourServers()
    open('app-approvals')
    await screen.findByTestId('profile-panel-approvals-servers')
    useSettingsStore.setState({ openSettings })
    act(() => void fireEvent.click(document.querySelector('[data-approvals-server="box.example.test"]') as HTMLElement))
    expect(calls.server).not.toHaveBeenCalled()
    expect(calls.close).toHaveBeenCalledTimes(1)
    expect(pickHost).toHaveBeenCalledWith(box)
    expect(openSettings).not.toHaveBeenCalled()
    act(() => useConnectHostStore.setState({ activeHost: box, connectionStatus: 'connected' }))
    expect(openSettings).toHaveBeenCalledWith('app-approvals')
    resetServerIntent()
  })

  it('a row for a server no longer saved here does nothing', async () => {
    const pickHost = vi.fn()
    useConnectHostStore.setState({ hosts: [], pickHost })
    fourServers()
    open('app-approvals')
    await screen.findByTestId('profile-panel-approvals-servers')
    act(() => void fireEvent.click(document.querySelector('[data-approvals-server="late.example.test"]') as HTMLElement))
    expect(pickHost).not.toHaveBeenCalled()
    expect(calls.close).not.toHaveBeenCalled()
  })
})

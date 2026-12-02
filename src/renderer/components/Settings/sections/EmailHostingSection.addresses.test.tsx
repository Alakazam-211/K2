// @vitest-environment jsdom
//
// Settings → Email hosting → Addresses with a long list: opening the tab reads
// the list and the access catalog, nothing per row. A row's access panel (and
// its wake read) mounts only when someone opens it; the workspace list comes
// from the shared projects store, never a read per row; a mail event rereads
// only the open rows; retired addresses wait behind "Show retired (N)". The
// mail API is mocked; nothing reaches a daemon.

import { describe, it, expect, beforeEach, vi, afterEach } from 'vitest'
import { act, render, screen, fireEvent, cleanup, waitFor, within } from '@testing-library/react'
import type { AddressRow, Inbox } from './email-api'

const h = vi.hoisted(() => ({
  fetchAllAddresses: vi.fn(),
  fetchInboxes: vi.fn(),
  fetchInboxWatchers: vi.fn(),
  mailListeners: new Set<() => void>(),
}))

vi.mock('./email-api', async (orig) => ({
  ...(await orig<typeof import('./email-api')>()),
  fetchMailStatus: () =>
    Promise.resolve({
      ok: true, consistent: true, supported: true, state: 'running', version: '0.16.25', pinnedVersion: '0.16.25',
      hostname: 'mail.example.com', portPlan: 'tls-alpn', enableProgress: null, lastError: null, health: null,
    }),
  fetchDomains: () => Promise.resolve([]),
  fetchApprovals: () => Promise.resolve([]),
  fetchInboxes: (...a: unknown[]) => h.fetchInboxes(...a),
  fetchAllAddresses: (...a: unknown[]) => h.fetchAllAddresses(...a),
  onWindowServerMailChanged: (fn: () => void) => {
    h.mailListeners.add(fn)
    return () => h.mailListeners.delete(fn)
  },
}))
vi.mock('./mail-watch-api', async (orig) => ({
  ...(await orig<typeof import('./mail-watch-api')>()),
  fetchInboxWatchers: (...a: unknown[]) => h.fetchInboxWatchers(...a),
}))

import { EmailHostingSection } from './EmailHostingSection'
import { useProjectsStore } from '@/stores/projects'

const N = 50
const addr = (i: number): string => `agent${i}@example.com`

function row(i: number, status: 'active' | 'retired' = 'active'): AddressRow {
  return { id: `r${i}`, address: addr(i), status, createdAt: 1751510000, retiredAt: status === 'retired' ? 1751600000 : null, holderProjectId: `p${i % 3}`, holderWorkspace: `ws${i % 3}` }
}

function inbox(i: number): Inbox {
  return {
    address: addr(i), source: 'hosted', displayName: null, status: 'running',
    primary: { projectId: `p${i % 3}`, workspace: `ws${i % 3}`, level: 'read', canManage: false, canDelete: false },
    grants: [], yourLevel: null, maxLevel: 'send',
  } as Inbox
}

const fetchProjects = vi.fn(async () => undefined)
const settle = (): Promise<void> => act(() => new Promise<void>((r) => setTimeout(r, 20)))
const watcherCalls = (): string[] => h.fetchInboxWatchers.mock.calls.map((c) => c[0] as string)
const rowEl = (i: number): HTMLElement => screen.getAllByTestId('hosting-address-row').find((el) => el.getAttribute('data-address') === addr(i))!

async function openAddresses(): Promise<void> {
  render(<EmailHostingSection />)
  await screen.findByText('Running')
  fireEvent.click(screen.getByRole('tab', { name: 'Addresses' }))
  await screen.findAllByTestId('hosting-address-row')
  await settle()
}

beforeEach(() => {
  h.fetchAllAddresses.mockReset()
  h.fetchInboxes.mockReset()
  h.fetchInboxWatchers.mockReset()
  h.mailListeners.clear()
  fetchProjects.mockClear()
  const rows = Array.from({ length: N }, (_, i) => row(i))
  h.fetchAllAddresses.mockResolvedValue(rows)
  h.fetchInboxes.mockResolvedValue(rows.map((_, i) => inbox(i)))
  h.fetchInboxWatchers.mockResolvedValue({ agents: [] })
  useProjectsStore.setState({
    projects: [{ id: 'p0', name: 'ws0' }, { id: 'p1', name: 'ws1' }, { id: 'p2', name: 'ws2' }] as never,
    fetchProjects,
  })
})
afterEach(cleanup)

describe('Addresses tab requests', () => {
  it('makes no per-row reads when the tab opens with 50 addresses', async () => {
    await openAddresses()
    expect(screen.getAllByTestId('hosting-address-row')).toHaveLength(N)
    expect(h.fetchAllAddresses).toHaveBeenCalledTimes(1)
    expect(h.fetchInboxes).toHaveBeenCalledTimes(1)
    expect(h.fetchInboxWatchers).not.toHaveBeenCalled()
    expect(fetchProjects).not.toHaveBeenCalled()
    expect(screen.queryByText('Workspace access')).toBeNull()
  })

  it('opening a row reads only that row, and the workspace list is never read per row', async () => {
    await openAddresses()
    const btn = within(rowEl(7)).getByRole('button', { name: 'Access' })
    expect(btn.getAttribute('aria-expanded')).toBe('false')
    fireEvent.click(btn)
    expect(btn.getAttribute('aria-expanded')).toBe('true')
    await waitFor(() => expect(watcherCalls()).toEqual([addr(7)]))
    expect(within(rowEl(7)).getByText('Workspace access')).toBeTruthy()
    fireEvent.click(within(rowEl(12)).getByRole('button', { name: 'Access' }))
    await settle()
    expect(watcherCalls()).toEqual([addr(7), addr(12)])
    expect(screen.getAllByText('Workspace access')).toHaveLength(2)
    // Both panels take the workspaces from the one shared store.
    expect(fetchProjects).not.toHaveBeenCalled()
    // Closing a row unmounts its panel.
    fireEvent.click(within(rowEl(7)).getByRole('button', { name: 'Access' }))
    expect(within(rowEl(7)).queryByText('Workspace access')).toBeNull()
  })

  it('a mail event rereads only the open rows', async () => {
    await openAddresses()
    fireEvent.click(within(rowEl(3)).getByRole('button', { name: 'Access' }))
    fireEvent.click(within(rowEl(40)).getByRole('button', { name: 'Access' }))
    await settle()
    h.fetchInboxWatchers.mockClear()
    act(() => {
      for (const fn of [...h.mailListeners]) fn()
    })
    await settle()
    expect(watcherCalls().sort()).toEqual([addr(3), addr(40)].sort())
  })
})

describe('Retired addresses', () => {
  it('wait behind Show retired (N), closed by default', async () => {
    const rows = [...Array.from({ length: 5 }, (_, i) => row(i)), row(90, 'retired'), row(91, 'retired')]
    h.fetchAllAddresses.mockResolvedValue(rows)
    await openAddresses()
    expect(screen.getAllByTestId('hosting-address-row')).toHaveLength(5)
    const toggle = screen.getByTestId('hosting-address-retired-toggle')
    expect(toggle.textContent).toBe('Show retired (2)')
    expect(toggle.getAttribute('aria-expanded')).toBe('false')
    fireEvent.click(toggle)
    expect(toggle.textContent).toBe('Hide retired (2)')
    expect(toggle.getAttribute('aria-expanded')).toBe('true')
    expect(screen.getAllByTestId('hosting-address-row')).toHaveLength(7)
    expect(within(screen.getByTestId('hosting-address-retired')).getAllByText('Retired')).toHaveLength(2)
  })

  it('shows no toggle when nothing is retired', async () => {
    await openAddresses()
    expect(screen.queryByTestId('hosting-address-retired-toggle')).toBeNull()
  })
})

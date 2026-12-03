// @vitest-environment jsdom
// Connected Servers: each server shows one button at most, and every action
// the old tile had is still reachable from that button or the row's menu,
// with the same disabled rules. Remove asks first.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { clearSectionCache } from '../section-cache'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => undefined }))
vi.mock('./FederationOverview', () => ({ FederationOverview: () => null }))
vi.mock('@/lib/host-pool-instance', () => ({ signOutOfHost: vi.fn(async () => undefined) }))

const net = vi.hoisted(() => ({ federation: true as boolean, paired: false, online: true }))
vi.mock('@/lib/host-ops', async (orig) => ({
  ...(await orig<typeof import('@/lib/host-ops')>()),
  hostOpGet: vi.fn(async () => ({ federationEnabled: net.federation })),
  hostBootStatus: vi.fn(async () => (net.online ? { phase: 'ready', version: '1.0.0' } : null)),
}))
vi.mock('@/lib/federation', async (orig) => ({
  ...(await orig<typeof import('@/lib/federation')>()),
  isTrustedPeerHost: vi.fn(async () => net.paired),
}))

import { ConnectionsSection } from './ConnectionsSection'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'

const base: ConnectHost = {
  id: 'h1',
  label: 'z3',
  hostname: 'z3.k2.dev',
  port: 443,
  secure: true,
  username: 'rosita',
  token: 't',
  remember: true,
  lastConnectedAt: null,
}

function show(host: ConnectHost): void {
  useConnectHostStore.setState({ activeHost: 'local', hosts: [host], connectionStatus: 'connected' })
  render(<ConnectionsSection />)
}

function row(): HTMLElement {
  return document.querySelector<HTMLElement>('[data-server-row="z3"]')!
}

async function menuLabels(): Promise<string[]> {
  fireEvent.click(within(row()).getByRole('button', { name: 'More actions for z3' }))
  return screen.getAllByRole('menuitem').map((b) => b.firstChild?.textContent ?? '')
}

async function pickRemove(): Promise<void> {
  await waitFor(() => within(row()).getByText('Online'))
  await menuLabels()
  fireEvent.click(screen.getByRole('menuitem', { name: 'Remove' }))
}

beforeEach(() => {
  useConfirmDialogStore.setState({ isOpen: false, onResolve: null })
  net.federation = true
  net.paired = false
  net.online = true
})
afterEach(cleanup)

// Each test starts with no section remembered from the one before.
afterEach(() => clearSectionCache())

describe('Connected Servers row actions', () => {
  it('signed in, not paired: Pair is the button and the rest are in the menu', async () => {
    show(base)
    await waitFor(() => within(row()).getByRole('button', { name: 'Pair' }))
    expect(within(row()).getByText('Online')).toBeTruthy()
    expect(await menuLabels()).toEqual(['Restart', 'Check for updates', 'Sign out', 'Edit', 'Remove'])
  })

  it('already paired: no button, Check pairing is in the menu', async () => {
    net.paired = true
    show(base)
    await waitFor(() => within(row()).getByText('Paired'))
    expect(within(row()).queryByRole('button', { name: 'Pair' })).toBeNull()
    expect(await menuLabels()).toEqual(['Check pairing', 'Restart', 'Check for updates', 'Sign out', 'Edit', 'Remove'])
  })

  it('federation off: Pair stays in the menu, disabled, and says why', async () => {
    net.federation = false
    show(base)
    await waitFor(() => within(row()).getByText('Agents across servers off'))
    await waitFor(() => expect(within(row()).queryByText('Checking…')).toBeNull())
    await menuLabels()
    const pair = screen.getAllByRole('menuitem')[0]
    expect(pair.getAttribute('aria-disabled')).toBe('true')
    expect(pair.textContent).toContain('First turn on Connect agents across servers (in Tunnel) on this computer and on this server')
  })

  it('signed out: Sign in is the button; only Edit and Remove are in the menu', async () => {
    show({ ...base, token: '' })
    await waitFor(() => within(row()).getByText('Signed out'))
    within(row()).getByRole('button', { name: 'Sign in' })
    expect(await menuLabels()).toEqual(['Edit', 'Remove'])
  })

  it('offline: says so, offers Try again, and keeps every action in the menu', async () => {
    net.online = false
    show(base)
    await waitFor(() => within(row()).getByText('Offline'))
    within(row()).getByRole('button', { name: 'Try again' })
    expect(await menuLabels()).toEqual(['Pair', 'Restart', 'Check for updates', 'Sign out', 'Edit', 'Remove'])
  })

  it('puts the address on the name line and its state in words below, always in one order', async () => {
    net.paired = true
    show(base)
    await waitFor(() => within(row()).getByText('Paired'))
    const facts = Array.from(row().querySelectorAll<HTMLElement>('[data-server-status]'))
    expect(facts.map((c) => c.dataset.serverStatus)).toEqual(['health', 'saved', 'paired'])
    expect(facts.map((c) => c.textContent)).toEqual(['Online', 'Password saved', 'Paired'])
    expect(facts.map((c) => c.dataset.tone)).toEqual(['ok', 'quiet', 'quiet'])
    // Words, not badges: no chip shapes, and agents across servers only
    // shows when it is off.
    expect(row().querySelector('.k2-tag')).toBeNull()
    expect(within(row()).queryByText(/across servers/)).toBeNull()
    // The address sits on the first line with the name, not among the facts.
    const address = within(row()).getByText('z3.k2.dev')
    expect(facts.some((c) => c.contains(address))).toBe(false)
  })

  it('says Not paired and Agents across servers off, quietly', async () => {
    net.federation = false
    show({ ...base, remember: false })
    await waitFor(() => within(row()).getByText('Agents across servers off'))
    await waitFor(() => within(row()).getByText('Not paired'))
    const facts = Array.from(row().querySelectorAll<HTMLElement>('[data-server-status]'))
    expect(facts.map((c) => [c.dataset.serverStatus, c.dataset.tone])).toEqual([
      ['health', 'ok'],
      ['paired', 'quiet'],
      ['federation', 'quiet'],
    ])
  })

  it('Remove asks first, names the server and says what happens', async () => {
    show(base)
    await pickRemove()
    const dialog = useConfirmDialogStore.getState()
    expect(dialog.isOpen).toBe(true)
    expect(dialog.confirmDestructive).toBe(true)
    expect(dialog.confirmLabel).toBe('Remove')
    expect(dialog.title).toBe('Remove z3?')
    expect(dialog.message).toContain('K2 forgets z3 on this computer')
    expect(useConnectHostStore.getState().hosts).toHaveLength(1)
  })

  it('cancelling Remove keeps the server', async () => {
    show(base)
    await pickRemove()
    act(() => useConfirmDialogStore.getState().close())
    await act(async () => {})
    expect(useConnectHostStore.getState().hosts).toHaveLength(1)
  })

  it('confirming Remove removes the server and says so', async () => {
    show(base)
    await pickRemove()
    act(() => useConfirmDialogStore.getState().onResolve?.(true))
    await waitFor(() => expect(useConnectHostStore.getState().hosts).toEqual([]))
    expect(screen.getByTestId('connections-notice').textContent).toContain('Removed z3 from this computer.')
  })

  it('no servers: says so, and the one Add a server opens the dialog', () => {
    useConnectHostStore.setState({ activeHost: 'local', hosts: [], connectionStatus: 'connected' })
    render(<ConnectionsSection />)
    expect(within(screen.getByTestId('connections-empty')).getByText('No other servers yet')).toBeTruthy()
    expect(within(screen.getByTestId('connections-empty')).queryByRole('button')).toBeNull()
    const adds = screen.getAllByRole('button', { name: 'Add a server' })
    expect(adds).toHaveLength(1)
    fireEvent.click(adds[0])
    expect(screen.getByRole('dialog', { name: 'Add a server' })).toBeTruthy()
  })
})

describe('Edit on a server saved with only its key (Kessel Steward N1)', () => {
  it('typing a username without signing in drops the saved token (the owner key never passes as that login)', async () => {
    const keyOnly: ConnectHost = { ...base, username: undefined, token: 'raw-owner-key' }
    show(keyOnly)
    await menuLabels()
    fireEvent.click(screen.getByRole('menuitem', { name: 'Edit' }))
    fireEvent.change(await screen.findByLabelText('Username'), { target: { value: 'zoe' } })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Save' }))
    })
    await waitFor(() => expect(useConnectHostStore.getState().hosts[0]?.username).toBe('zoe'))
    expect(useConnectHostStore.getState().hosts[0]?.token).toBe('')
  })

  it('a new address without signing in drops the saved token too', async () => {
    show(base)
    await menuLabels()
    fireEvent.click(screen.getByRole('menuitem', { name: 'Edit' }))
    fireEvent.change(await screen.findByLabelText('Address'), { target: { value: 'other.k2.dev' } })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Save' }))
    })
    await waitFor(() => expect(useConnectHostStore.getState().hosts[0]?.hostname).toBe('other.k2.dev'))
    expect(useConnectHostStore.getState().hosts[0]?.token).toBe('')
  })

  it('another window’s edit (new username or address) drops this window’s token for it', () => {
    const other: ConnectHost = { ...base, id: 'h2', hostname: 'b.k2.dev', token: 'tb' }
    const third: ConnectHost = { ...base, id: 'h3', hostname: 'c.k2.dev', token: 'tc' }
    useConnectHostStore.setState({ activeHost: base, hosts: [base, other, third] } as never)
    const strip = ({ token: _t, ...rest }: ConnectHost) => rest
    useConnectHostStore
      .getState()
      .applyExternalHosts(JSON.stringify([strip({ ...base, username: 'zoe' }), strip({ ...other, hostname: 'x.k2.dev' }), strip({ ...third, label: 'C' })]))
    const st = useConnectHostStore.getState()
    expect(st.hosts.map((h) => h.token)).toEqual(['', '', 'tc'])
    expect(st.activeHost !== 'local' && st.activeHost.token).toBe('')
  })

  // The window on that very server (a remote activeHost): Settings there
  // shows its peers, not this list, so this is the store's own rule, which
  // every caller of addHost (this section's Save among them) goes through.
  it('the window’s own server saved with a new address or username and no token: the window drops its token too', () => {
    for (const edited of [
      { ...base, hostname: 'other.k2.dev', token: '' },
      { ...base, port: 8443, token: '' },
      { ...base, username: 'zoe', token: '' },
    ]) {
      useConnectHostStore.setState({ activeHost: base, hosts: [base] } as never)
      expect(useConnectHostStore.getState().addHost(edited)).toBe(true)
      const active = useConnectHostStore.getState().activeHost
      expect(active !== 'local' && active.hostname).toBe(edited.hostname)
      expect(active !== 'local' && active.token, JSON.stringify(edited)).toBe('')
    }
  })

  it('the window’s own server saved with the same login and address (a rename) keeps the window’s session', () => {
    useConnectHostStore.setState({ activeHost: base, hosts: [base] } as never)
    useConnectHostStore.getState().addHost({ ...base, label: 'z3 box', token: '' })
    const active = useConnectHostStore.getState().activeHost
    expect(active !== 'local' && active.label).toBe('z3 box')
    expect(active !== 'local' && active.token).toBe('t')
    // A fresh sign-in's token is always taken.
    useConnectHostStore.getState().addHost({ ...base, hostname: 'other.k2.dev', token: 'fresh' })
    const after = useConnectHostStore.getState().activeHost
    expect(after !== 'local' && after.token).toBe('fresh')
  })

  it('an edit that keeps the same login keeps its session', async () => {
    show(base)
    await menuLabels()
    fireEvent.click(screen.getByRole('menuitem', { name: 'Edit' }))
    fireEvent.change(await screen.findByLabelText('Name'), { target: { value: 'z3 box' } })
    await act(async () => {
      fireEvent.click(screen.getByRole('button', { name: 'Save' }))
    })
    await waitFor(() => expect(useConnectHostStore.getState().hosts[0]?.label).toBe('z3 box'))
    expect(useConnectHostStore.getState().hosts[0]?.token).toBe('t')
  })
})

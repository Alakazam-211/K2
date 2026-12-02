// @vitest-environment jsdom
//
// The profile panel: its pages come from the registry (one file per group).
// The Profile group has three pages: Home Server (your home server and your
// profile there, where the panel opens), Server Profiles (your profile on
// every server, and your account) and Notifications (yours on every
// server). The foot links to the server's own Settings.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
// No server answers here (each row's own tests are ServerProfiles.test.tsx).
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(() => new Promise(() => {})),
  daemonCliPost: vi.fn(() => new Promise(() => {})),
}))
// A page added the way a later slice adds one: a line in pages-computer.ts
// (its real pages have their own test, client-preferences.test.tsx).
vi.mock('./pages-computer', () => ({
  COMPUTER_PAGES: [
    {
      id: 'test-computer',
      group: 'computer',
      label: 'Test computer',
      page: () => <div data-testid="test-computer-page">Computer page</div>,
    },
  ],
}))
// Profile's rows have their own tests (YourProfileSection.test.tsx).
// Home Server has its own tests (ServerProfiles.test.tsx).
vi.mock('./pages/OwnProfilePage', () => ({ default: () => <div data-testid="own-profile-stub" /> }))
vi.mock('../sections/K2ConnectSection', async (orig) => ({
  ...(await orig<typeof import('../sections/K2ConnectSection')>()),
  K2ConnectSection: ({ panel }: { panel?: string }) => <div data-testid="k2-connect-stub" data-panel={panel} />,
}))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import ProfilePanel from './ProfilePanel'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { COMPUTER_GROUP_LABEL, PROFILE_PANEL_GROUPS, profilePanelNav } from './profile-panel-pages'
import { profileServerRows } from './profile-servers'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const host = (id: string, label: string): ConnectHost =>
  ({ id, label, hostname: `${id}.example.com`, port: 443, secure: true }) as ConnectHost

const calls = { close: vi.fn(), server: vi.fn() }

function open(initialPage?: string): void {
  render(
    <ProfilePanel serverName="This computer" onClose={calls.close} onOpenServerSettings={calls.server} initialPage={initialPage} />,
  )
}

const serverRows = (): HTMLElement[] => Array.from(document.querySelectorAll<HTMLElement>('[data-profile-server]'))

beforeEach(() => {
  calls.close.mockReset()
  calls.server.mockReset()
  useConnectHostStore.setState({ hosts: [host('h-beta', 'beta'), host('h-alpha', 'alpha')], activeHost: 'local' })
})

afterEach(() => {
  cleanup()
})

describe('profile panel registry', () => {
  it('groups pages in nav order', () => {
    const nav = profilePanelNav()
    expect(nav.map((g) => g.title)).toEqual(['Profile', COMPUTER_GROUP_LABEL.title])
    expect(nav[1].pages.map((p) => p.id)).toEqual(['test-computer'])
  })

  it('names the this-computer group from its one label, with its line; there is no Across group', () => {
    expect(PROFILE_PANEL_GROUPS.map((g) => g.title)).toEqual(['Profile', COMPUTER_GROUP_LABEL.title])
    expect(PROFILE_PANEL_GROUPS.find((g) => g.id === 'computer')?.hint).toBe(COMPUTER_GROUP_LABEL.hint)
  })

  it('the Profile group has three pages, in order: Home Server, Server Profiles, then Notifications', () => {
    const profile = profilePanelNav()[0]
    expect(profile.pages.map((p) => [p.id, p.label])).toEqual([
      ['profile', 'Home Server'],
      ['server-profiles', 'Server Profiles'],
      ['notifications', 'Notifications'],
    ])
  })

  it('renders a page added to pages-computer.ts under Client Preferences', async () => {
    open()
    const group = document.querySelector('[data-profile-group="computer"]') as HTMLElement
    expect(group.textContent).toContain(COMPUTER_GROUP_LABEL.title)
    const row = group.querySelector('[data-profile-nav="test-computer"]') as HTMLElement
    expect(row.textContent).toBe('Test computer')
    act(() => void fireEvent.click(row))
    expect(row.getAttribute('aria-current')).toBe('page')
    expect((await screen.findByTestId('test-computer-page')).textContent).toBe('Computer page')
  })
})

describe('profile panel shell', () => {
  it('is a modal dialog in the Settings shell, opening on Home Server', async () => {
    open()
    const panel = screen.getByTestId('profile-panel')
    expect(panel.getAttribute('role')).toBe('dialog')
    expect(panel.getAttribute('aria-modal')).toBe('true')
    expect(panel.querySelector('[data-settings-shell]')).not.toBeNull()
    const navRows = Array.from(panel.querySelectorAll<HTMLElement>('[data-profile-group="profile"] [data-profile-nav]'))
    expect(navRows.map((r) => r.textContent)).toEqual(['Home Server', 'Server Profiles', 'Notifications'])
    expect(navRows[0].getAttribute('aria-current')).toBe('page')
    expect(document.activeElement).toBe(navRows[0])
    expect(await screen.findByTestId('own-profile-stub')).not.toBeNull()
    expect(screen.queryByTestId('profile-panel-server-profiles')).toBeNull()
  })

  it('Esc and the × close it', () => {
    open()
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(calls.close).toHaveBeenCalledTimes(1)
    act(() => void fireEvent.click(screen.getByTestId('profile-panel-close')))
    expect(calls.close).toHaveBeenCalledTimes(2)
  })

  it('Tab wraps inside it', () => {
    open()
    const panel = screen.getByTestId('profile-panel')
    const stops = Array.from(panel.querySelectorAll<HTMLElement>('button:not([disabled])'))
    const last = stops[stops.length - 1]
    last.focus()
    act(() => void fireEvent.keyDown(last, { key: 'Tab' }))
    expect(document.activeElement).toBe(stops[0])
  })

  it('the foot opens the server’s own Settings', () => {
    open()
    const link = screen.getByTestId('profile-panel-server-settings')
    expect(link.textContent).toBe('Settings for This computer→')
    act(() => void fireEvent.click(link))
    expect(calls.server).toHaveBeenCalledTimes(1)
  })
})

describe('Server Profiles page', () => {
  it('shows the account card alone, kept on this computer: sign in, and no tunnel status, addresses or policies', async () => {
    open('server-profiles')
    const card = await screen.findByTestId('tunnel-account')
    expect(screen.getByTestId('profile-panel-account').contains(card)).toBe(true)
    expect(screen.getByTestId('profile-panel-account').textContent).toContain('Kept on this computer')
    // Nobody is signed in (the keychain is empty here): the sign-in form.
    expect(card.querySelector('form[data-settings-id="k2-connect.account-login"]')).not.toBeNull()
    expect(screen.getByRole('button', { name: 'Sign in' })).not.toBeNull()
    for (const id of ['tunnel-status', 'tunnel-status-loading', 'tunnel-addresses', 'tunnel-halves', 'tunnel-right', 'tunnel-remote']) {
      expect(document.querySelector(`[data-testid="${id}"]`), id).toBeNull()
    }
  })

  it('shows the account on a remote window too (it is this computer’s)', async () => {
    useConnectHostStore.setState({ activeHost: { ...host('h-alpha', 'alpha'), token: 'sess' } as ConnectHost })
    open('server-profiles')
    const card = await screen.findByTestId('tunnel-account')
    expect(card.querySelector('form[data-settings-id="k2-connect.account-login"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="tunnel-remote"]')).toBeNull()
  })

  it('lists every server, the window’s own included, before the account card', async () => {
    open('server-profiles')
    const group = await screen.findByTestId('profile-panel-servers')
    expect(serverRows().map((r) => r.getAttribute('data-profile-server'))).toEqual(['local', 'h-alpha', 'h-beta'])
    expect(serverRows().map((r) => r.querySelector('[data-server-name]')?.textContent)).toEqual(['This computer', 'alpha', 'beta'])
    const account = screen.getByTestId('profile-panel-account')
    expect(group.compareDocumentPosition(account) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('on a saved server’s window, this computer and that server are both listed', async () => {
    const alpha = { ...host('h-alpha', 'alpha'), token: 'sess' } as ConnectHost
    useConnectHostStore.setState({ hosts: [host('h-beta', 'beta'), alpha], activeHost: alpha })
    open('server-profiles')
    await screen.findByTestId('profile-panel-servers')
    expect(serverRows().map((r) => r.getAttribute('data-profile-server'))).toEqual(['local', 'h-alpha', 'h-beta'])
  })

  it('with only this computer, its row shows and nothing else', async () => {
    useConnectHostStore.setState({ hosts: [] })
    open('server-profiles')
    await screen.findByTestId('profile-panel-servers')
    expect(serverRows().map((r) => r.getAttribute('data-profile-server'))).toEqual(['local'])
  })

  it('profileServerRows marks the window’s own server', () => {
    const alpha = host('h-alpha', 'alpha')
    const rows = profileServerRows([host('h-beta', 'beta'), alpha], alpha, false)
    expect(rows.map((r) => [r.key, r.own])).toEqual([
      ['local', false],
      ['h-alpha', true],
      ['h-beta', false],
    ])
    // The hosted web client has no This computer row.
    expect(profileServerRows([alpha], alpha, true).map((r) => r.key)).toEqual(['h-alpha'])
  })
})

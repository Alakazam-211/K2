// @vitest-environment jsdom
//
// The profile panel: its pages come from the registry (one file per group),
// the Profile page lists your profile on each server, and the foot links to
// the server's own Settings.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
// A page added the way a later slice adds one: a line in pages-across.ts.
vi.mock('./pages-across', () => ({
  ACROSS_PAGES: [
    {
      id: 'test-across',
      group: 'across',
      label: 'Test across',
      page: () => <div data-testid="test-across-page">Across page</div>,
      useBadge: () => 3,
    },
  ],
}))
// This computer's pages have their own tests (pages/computer-pages.test.tsx).
vi.mock('./pages-computer', () => ({ COMPUTER_PAGES: [] }))
vi.mock('../sections/K2ConnectSection', async (orig) => ({
  ...(await orig<typeof import('../sections/K2ConnectSection')>()),
  K2ConnectSection: ({ panel }: { panel?: string }) => <div data-testid="k2-connect-stub" data-panel={panel} />,
}))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import ProfilePanel from './ProfilePanel'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { profilePanelNav } from './profile-panel-pages'
import { profileServerRows } from './profile-servers'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const host = (id: string, label: string): ConnectHost =>
  ({ id, label, hostname: `${id}.example.com`, port: 443, secure: true }) as ConnectHost

const calls = { close: vi.fn(), server: vi.fn(), own: vi.fn() }

function open(): void {
  render(
    <ProfilePanel
      serverName="This computer"
      onClose={calls.close}
      onOpenServerSettings={calls.server}
      onOpenOwnProfile={calls.own}
    />,
  )
}

beforeEach(() => {
  calls.close.mockReset()
  calls.server.mockReset()
  calls.own.mockReset()
  useConnectHostStore.setState({ hosts: [host('h-beta', 'beta'), host('h-alpha', 'alpha')], activeHost: 'local' })
})

afterEach(() => {
  cleanup()
})

describe('profile panel registry', () => {
  it('groups pages in nav order, leaving out a group with none yet', () => {
    const nav = profilePanelNav()
    expect(nav.map((g) => g.title)).toEqual(['Profile', 'Across your servers'])
    expect(nav[1].pages.map((p) => p.id)).toEqual(['test-across'])
  })

  it('renders a page added to pages-across.ts under Across your servers, with its badge', async () => {
    open()
    const group = document.querySelector('[data-profile-group="across"]') as HTMLElement
    expect(group.textContent).toContain('Across your servers')
    const row = group.querySelector('[data-profile-nav="test-across"]') as HTMLElement
    expect(row.textContent).toContain('Test across')
    expect(row.querySelector('[data-profile-badge="test-across"]')?.textContent).toBe('3')
    act(() => void fireEvent.click(row))
    expect(row.getAttribute('aria-current')).toBe('page')
    expect((await screen.findByTestId('test-across-page')).textContent).toBe('Across page')
  })
})

describe('profile panel shell', () => {
  it('is a modal dialog in the Settings shell, opening on Profile with the account card', async () => {
    open()
    const panel = screen.getByTestId('profile-panel')
    expect(panel.getAttribute('role')).toBe('dialog')
    expect(panel.getAttribute('aria-modal')).toBe('true')
    expect(panel.querySelector('[data-settings-shell]')).not.toBeNull()
    expect(panel.querySelector('[data-profile-nav="profile"]')?.getAttribute('aria-current')).toBe('page')
    expect(document.activeElement).toBe(panel.querySelector('[data-profile-nav="profile"]'))
    await screen.findByTestId('tunnel-account')
    expect(screen.getByTestId('profile-panel-profile').textContent).toContain('kept on this computer')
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
    expect(link.textContent).toContain('Server settings for This computer')
    act(() => void fireEvent.click(link))
    expect(calls.server).toHaveBeenCalledTimes(1)
  })
})

describe('Profile page', () => {
  it('shows the account card alone: sign in, and no tunnel status, addresses or policies', async () => {
    open()
    const card = await screen.findByTestId('tunnel-account')
    expect(screen.getByTestId('profile-panel-account').contains(card)).toBe(true)
    // Nobody is signed in (the keychain is empty here): the sign-in form.
    expect(card.querySelector('form[data-settings-id="k2-connect.account-login"]')).not.toBeNull()
    expect(screen.getByRole('button', { name: 'Sign in' })).not.toBeNull()
    for (const id of ['tunnel-status', 'tunnel-status-loading', 'tunnel-addresses', 'tunnel-halves', 'tunnel-right', 'tunnel-remote']) {
      expect(document.querySelector(`[data-testid="${id}"]`), id).toBeNull()
    }
  })

  it('shows the account on a remote window too (it is this computer’s)', async () => {
    useConnectHostStore.setState({ activeHost: { ...host('h-alpha', 'alpha'), token: 'sess' } as ConnectHost })
    open()
    const card = await screen.findByTestId('tunnel-account')
    expect(card.querySelector('form[data-settings-id="k2-connect.account-login"]')).not.toBeNull()
    expect(document.querySelector('[data-testid="tunnel-remote"]')).toBeNull()
  })

  it('lists your profile on each server: this computer, then each saved one', async () => {
    open()
    await screen.findByTestId('profile-panel-servers')
    const rows = Array.from(document.querySelectorAll<HTMLElement>('[data-profile-server]'))
    expect(rows.map((r) => r.textContent)).toEqual([
      'Your profile on This computer→',
      'Your profile on alpha→',
      'Your profile on beta→',
    ])
    expect(rows.map((r) => r.hasAttribute('data-own'))).toEqual([true, false, false])
  })

  it('this window’s server opens its profile; another server does nothing yet', async () => {
    open()
    await screen.findByTestId('profile-panel-servers')
    act(() => void fireEvent.click(document.querySelector('[data-profile-server="h-alpha"]') as HTMLElement))
    expect(calls.own).not.toHaveBeenCalled()
    act(() => void fireEvent.click(document.querySelector('[data-profile-server="local"]') as HTMLElement))
    expect(calls.own).toHaveBeenCalledTimes(1)
  })

  it('on a saved server’s window, that server is the one that opens here', () => {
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

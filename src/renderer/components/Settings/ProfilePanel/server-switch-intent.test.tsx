// @vitest-environment jsdom
//
// Settings split: "Open this server" from the profile panel (Server
// Profiles, a server where this computer holds the owner key) switches the
// window to that server the server picker's way (`pickHost`), then opens
// Your profile there (the profile panel's Home Server page), once the window
// is connected there. The page waits as a small intent that only a
// click sets, that only that server's connection reads, and that is gone
// after about 30 seconds.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('./pages-computer', () => ({ COMPUTER_PAGES: [] }))
// Every server answers as the owner key (an old server saved with its key).
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => (route === 'auth/whoami' ? { owner: true, role: 'owner' } : {})),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('../sections/K2AccountCard', async (orig) => ({
  ...(await orig<typeof import('../sections/K2AccountCard')>()),
  K2AccountCard: () => <div data-testid="k2-account-stub" />,
}))

import { act, cleanup, fireEvent, render, screen, waitFor, within, configure } from '@testing-library/react'
// The panel's pages load lazily; a busy test node can take over a second
// to resolve the first one (the AgentChatPane and PdfTab tests do the same).
configure({ asyncUtilTimeout: 5_000 })
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import ProfilePanel from './ProfilePanel'
import { PROFILE_PANEL_FLAG } from './profile-panel-flag'
import { registerPanelHost, type PanelOpenRequest } from './panel-open'
import { installSettingsOpenRoute } from '../settings-open-router'
import { setSettingsOpenRoute } from '../settings-open-route'
import {
  INTENT_TTL_MS,
  pendingServerIntent,
  resetServerIntent,
  switchServerThen,
  takeServerIntent,
} from './server-switch-intent'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const alpha = { id: 'h-alpha', label: 'alpha', hostname: 'alpha.example.com', port: 443, secure: true, token: 'sess' } as ConnectHost
const beta = { id: 'h-beta', label: 'beta', hostname: 'beta.example.com', port: 443, secure: true, token: 'sess' } as ConnectHost

const pickHost = vi.fn<(host: 'local' | ConnectHost) => void>()
const openSettings = vi.fn()
const realOpenSettings = useSettingsStore.getState().openSettings
const calls = { close: vi.fn(), server: vi.fn() }

/** The window lands on `host`: first connecting, then connected. */
function lands(host: 'local' | ConnectHost): void {
  act(() => useConnectHostStore.setState({ activeHost: host, connectionStatus: 'connecting' }))
  act(() => useConnectHostStore.setState({ connectionStatus: 'connected' }))
}

beforeEach(() => {
  pickHost.mockReset()
  openSettings.mockReset()
  calls.close.mockReset()
  resetServerIntent()
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected', hosts: [alpha, beta], pickHost })
  useSettingsStore.setState({ openSettings })
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  resetServerIntent()
})

describe('the intent', () => {
  it('switches the picker’s way, then opens that server’s page once connected there', () => {
    switchServerThen(alpha, 'your-profile')
    expect(pickHost).toHaveBeenCalledWith(alpha)
    expect(pendingServerIntent()?.section).toBe('your-profile')
    act(() => useConnectHostStore.setState({ activeHost: alpha, connectionStatus: 'connecting' }))
    expect(openSettings).not.toHaveBeenCalled()
    act(() => useConnectHostStore.setState({ connectionStatus: 'connected' }))
    expect(openSettings).toHaveBeenCalledTimes(1)
    expect(openSettings).toHaveBeenCalledWith('your-profile')
    // Read once, then gone: a later reconnect opens nothing.
    expect(pendingServerIntent()).toBeNull()
    lands(alpha)
    expect(openSettings).toHaveBeenCalledTimes(1)
  })

  it('another server’s connection leaves it waiting', () => {
    switchServerThen(alpha, 'app-approvals')
    lands(beta)
    expect(openSettings).not.toHaveBeenCalled()
    expect(pendingServerIntent()?.hostKey).toBe('h-alpha')
    lands(alpha)
    expect(openSettings).toHaveBeenCalledWith('app-approvals')
  })

  it('an expired intent does nothing', () => {
    vi.useFakeTimers()
    switchServerThen(alpha, 'your-profile')
    act(() => void vi.advanceTimersByTime(INTENT_TTL_MS + 1))
    lands(alpha)
    expect(openSettings).not.toHaveBeenCalled()
    expect(pendingServerIntent()).toBeNull()
  })

  it('an expired intent is dropped when read', () => {
    switchServerThen(alpha, 'your-profile')
    const at = pendingServerIntent()!.at
    expect(takeServerIntent('h-alpha', at + INTENT_TTL_MS + 1)).toBeNull()
    expect(pendingServerIntent()).toBeNull()
  })

  it('nothing switches or opens without a click', () => {
    lands(alpha)
    lands('local')
    expect(pickHost).not.toHaveBeenCalled()
    expect(openSettings).not.toHaveBeenCalled()
  })
})

describe('Server Profiles → open another server where this computer holds the owner key', () => {
  let unhost: (() => void) | null = null
  afterEach(() => {
    unhost?.()
    unhost = null
    setSettingsOpenRoute(null)
    useSettingsStore.setState({ openSettings: realOpenSettings, settingsOpen: false })
    window.localStorage.clear()
  })

  function openPanel(): void {
    render(<ProfilePanel serverName="This computer" onClose={calls.close} onOpenServerSettings={calls.server} initialPage="server-profiles" />)
  }

  it('closes the panel, switches to that server, and the panel opens on Profile there, not the cog', async () => {
    // The switch on, the routing installed, and an avatar to draw the panel.
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    installSettingsOpenRoute()
    const opened: PanelOpenRequest[] = []
    unhost = registerPanelHost({ isOpen: () => false, isShown: () => true, open: (r) => void opened.push(r) })
    useSettingsStore.setState({ openSettings: realOpenSettings, settingsOpen: false })
    openPanel()
    await screen.findByTestId('profile-panel-servers')
    const row = document.querySelector('[data-profile-server="h-alpha"]') as HTMLElement
    await waitFor(() => expect(row.getAttribute('data-profile-status')).not.toBe('loading'))
    act(() => void fireEvent.click(row.querySelector('[data-profile-server-toggle]') as HTMLElement))
    // Opening the row alone switches nothing.
    expect(pickHost).not.toHaveBeenCalled()
    act(() => void fireEvent.click(within(row).getByTestId('server-profile-open-server')))
    expect(calls.close).toHaveBeenCalledTimes(1)
    expect(pickHost).toHaveBeenCalledTimes(1)
    expect(pickHost).toHaveBeenCalledWith(alpha)
    expect(pendingServerIntent()?.section).toBe('your-profile')
    expect(opened).toEqual([])
    lands(alpha)
    expect(opened.map((r) => r.pageId)).toEqual(['profile'])
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
  })
})

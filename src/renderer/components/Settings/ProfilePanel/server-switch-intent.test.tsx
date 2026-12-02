// @vitest-environment jsdom
//
// Settings split: "Your profile on <another server>" from the profile
// panel switches the window to that server the server picker's way
// (`pickHost`), then opens that server's Settings at Your profile, once the
// window is connected there. The page waits as a small intent that only a
// click sets, that only that server's connection reads, and that is gone
// after about 30 seconds.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('./pages-computer', () => ({ COMPUTER_PAGES: [] }))
vi.mock('./pages-across', () => ({ ACROSS_PAGES: [] }))
vi.mock('../sections/K2AccountCard', async (orig) => ({
  ...(await orig<typeof import('../sections/K2AccountCard')>()),
  K2AccountCard: () => <div data-testid="k2-account-stub" />,
}))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import ProfilePanel from './ProfilePanel'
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
const calls = { close: vi.fn(), server: vi.fn(), own: vi.fn() }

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

describe('Profile → Your profile on another server', () => {
  function openPanel(): void {
    render(
      <ProfilePanel serverName="This computer" onClose={calls.close} onOpenServerSettings={calls.server} onOpenOwnProfile={calls.own} />,
    )
  }

  it('closes the panel, switches to that server, and its Your profile opens there', async () => {
    openPanel()
    await screen.findByTestId('profile-panel-servers')
    act(() => void fireEvent.click(document.querySelector('[data-profile-server="h-alpha"]') as HTMLElement))
    expect(calls.close).toHaveBeenCalledTimes(1)
    expect(pickHost).toHaveBeenCalledTimes(1)
    expect(pickHost).toHaveBeenCalledWith(alpha)
    expect(pendingServerIntent()?.section).toBe('your-profile')
    expect(calls.own).not.toHaveBeenCalled()
    lands(alpha)
    expect(openSettings).toHaveBeenCalledWith('your-profile')
  })

  it('this window’s own server opens here, with no switch', async () => {
    openPanel()
    await screen.findByTestId('profile-panel-servers')
    act(() => void fireEvent.click(document.querySelector('[data-profile-server="local"]') as HTMLElement))
    expect(calls.own).toHaveBeenCalledTimes(1)
    expect(pickHost).not.toHaveBeenCalled()
    expect(pendingServerIntent()).toBeNull()
  })
})

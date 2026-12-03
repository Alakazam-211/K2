// @vitest-environment jsdom
//
// The Home | Server bar's Usage footer (switch on): "Open Subs / Tokens on
// <server>". From Home, with a room on server B focused while the window (the
// Server mode's server) is this computer, the click closes the popover, picks
// B, lands in Server mode and opens Settings → Subs / Tokens. With the switch
// off there is no footer, and the tooltips are today's.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { createStore } from 'zustand/vanilla'

const h = vi.hoisted(() => {
  const settings = { openSettings: vi.fn(), settingsOpen: false }
  return { settings }
})

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@/lib/daemon-cli', () => {
  const doc = {
    harnesses: [
      { harness: 'claude', plan: 'Max', windows: [{ label: 'Weekly', used: 0.42, resetsAt: '2099-01-01T00:00:00Z' }], checkedAt: new Date().toISOString(), status: '' },
    ],
  }
  return { daemonCliGet: async () => doc, daemonCliGetText: async () => '', daemonCliPost: async () => doc }
})
vi.mock('@/stores/settings', () => {
  const useSettingsStore = (sel: (s: typeof h.settings) => unknown) => sel(h.settings)
  useSettingsStore.getState = () => h.settings
  useSettingsStore.subscribe = () => () => {}
  return { useSettingsStore }
})
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})

import UsageButton from './UsageButton'
import { SUBS_TOKENS_SECTION, subsTokensLinkLabel } from './usage-subs-link'
import { TopBarFollowRoomContext } from '@/components/TopBar/top-bar-scope'
import { remoteRoomScope, scopeForHost, __resetServerScopesForTests } from '@/kessel/server-scope'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { usePageViewStore } from '@/stores/page-view'
import { useWindowRoomStore, __resetWindowRoomForTests } from '@/stores/window-room'
import { setPoolStatusSource, type PoolHostStatus } from '@/lib/pool-hooks'
import { resetSubscriptionUsageForTests } from '@/stores/subscription-usage'
import { NAV_HOME_SERVER_KEY, useNavModeStore } from '@/stores/nav-mode'
import type { Room } from '@/stores/room'

const B: ConnectHost = {
  id: 'id-b',
  label: 'Studio',
  hostname: '127.0.0.1',
  port: 59_998,
  secure: false,
  token: 'tok-b',
  remember: false,
  lastConnectedAt: null,
}
const B_KEY = '127.0.0.1:59998'

const pool = createStore<{ entries: Record<string, PoolHostStatus> }>(() => ({
  entries: { [B_KEY]: { reach: 'live', auth: 'ok', role: 'member', checkedAt: 1 } },
}))

function roomOnB(): Room {
  return { key: `${B_KEY}|p1:w1`, isPrimary: false, scope: remoteRoomScope(scopeForHost(B)), readOnly: false } as unknown as Room
}

const pickHost = vi.fn()

beforeEach(() => {
  __resetServerScopesForTests()
  __resetWindowRoomForTests()
  resetSubscriptionUsageForTests()
  setPoolStatusSource(pool)
  h.settings.openSettings.mockClear()
  pickHost.mockClear()
  useConnectHostStore.setState({ hosts: [B], activeHost: 'local', pickHost } as never)
  useNavModeStore.setState({ mode: 'home', last: { home: 'home', server: null } })
})

afterEach(() => {
  cleanup()
  setPoolStatusSource(null)
  localStorage.clear()
})

function renderOnHomeWithRoomOnB(): void {
  const room = roomOnB()
  act(() => {
    usePageViewStore.setState({ page: 'home' })
    useWindowRoomStore.setState({ shown: [room], focused: room })
  })
  render(
    <TopBarFollowRoomContext.Provider value>
      <UsageButton />
    </TopBarFollowRoomContext.Provider>,
  )
}

describe('Usage: Open Subs / Tokens on the shown server', () => {
  it('from Home on a room on B: closes, picks B, Server mode, Settings → Subs / Tokens', async () => {
    localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
    renderOnHomeWithRoomOnB()
    const chip = screen.getByTestId('subscription-usage')
    // Home follows the focused room, as today, and the tooltip names it.
    await waitFor(() => expect(chip.getAttribute('title')?.split('\n')[0]).toBe("Studio's subscription usage"))
    fireEvent.click(chip)
    const link = await screen.findByTestId('subscription-usage-open-subs')
    expect(link.textContent).toBe(subsTokensLinkLabel('Studio'))
    expect(link.textContent).toBe('Open Subs / Tokens on Studio')
    fireEvent.click(link)
    expect(screen.queryByTestId('subscription-usage-open-subs')).toBeNull()
    expect(pickHost).toHaveBeenCalledTimes(1)
    expect(pickHost.mock.calls[0][0]).toMatchObject({ id: 'id-b' })
    expect(h.settings.openSettings).toHaveBeenCalledWith(SUBS_TOKENS_SECTION)
    expect(SUBS_TOKENS_SECTION).toBe('llm-tokens')
    expect(useNavModeStore.getState().mode).toBe('server')
  })

  it('on the window\'s own server: no switch, just Settings → Subs / Tokens', async () => {
    localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
    act(() => usePageViewStore.setState({ page: 'agents' }))
    render(
      <TopBarFollowRoomContext.Provider value>
        <UsageButton />
      </TopBarFollowRoomContext.Provider>,
    )
    const chip = screen.getByTestId('subscription-usage')
    await waitFor(() => expect(chip.getAttribute('title')?.split('\n')[0]).toBe("This computer's subscription usage"))
    fireEvent.click(chip)
    fireEvent.click(await screen.findByTestId('subscription-usage-open-subs'))
    expect(pickHost).not.toHaveBeenCalled()
    expect(h.settings.openSettings).toHaveBeenCalledWith('llm-tokens')
  })

  it('switch off: no footer, and the window\'s tooltip names no server, as today', async () => {
    act(() => usePageViewStore.setState({ page: 'agents' }))
    render(<UsageButton />)
    const chip = screen.getByTestId('subscription-usage')
    await waitFor(() => expect(chip.getAttribute('title')).toBeTruthy())
    expect(chip.getAttribute('title')).not.toContain('This computer')
    fireEvent.click(chip)
    await screen.findByTestId('subscription-usage-refresh')
    expect(screen.queryByTestId('subscription-usage-open-subs')).toBeNull()
  })
})

// The earlier top bar: these tests are about it. The Home | Server bar is on
// by default; '0' on this computer turns it off (stores/nav-mode.ts).
beforeEach(() => {
  localStorage.setItem('k2.nav.homeServer', '0')
})

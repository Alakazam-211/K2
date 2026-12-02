// @vitest-environment jsdom
//
// Settings split, routing: with the profile panel's switch on, a link to a
// page the panel holds (Themes, Voice, Accessibility, Gardens, Home Sync)
// opens the panel at that page; with it off, the cog as before. A split
// page stays in the cog unless the link names a moved row. "Add a server…"
// lands on the panel's Connected Servers, even for a Member on another
// server. ⌘, opens the panel in Home mode and the cog in Server mode.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/remote-session', () => ({ reviveRemoteSession: vi.fn() }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
}))
// A desktop Mac with Gardens: every This computer page is there.
vi.mock('@/lib/zen/zen-platform', async (orig) => ({
  ...(await orig<typeof import('@/lib/zen/zen-platform')>()),
  zenAvailable: () => true,
}))
vi.mock('@/web/features', async (orig) => {
  const real = await orig<typeof import('@/web/features')>()
  return { ...real, webFeatures: { ...real.webFeatures, permissions: true, computeLocal: true } }
})
// The avatar's own reads (its Profile page isn't opened here).
vi.mock('@/components/TopBar/admin-profile-api', async (orig) => ({
  ...(await orig<typeof import('@/components/TopBar/admin-profile-api')>()),
  loadAdminProfile: vi.fn(() => new Promise(() => {})),
}))
vi.mock('@/kessel/server-scope', async (orig) => {
  const real = await orig<typeof import('@/kessel/server-scope')>()
  const scope = { id: 'primary', hostKey: 'local', label: 'This computer', isRemote: false, connectHost: () => null }
  return { ...real, primaryScope: () => scope }
})
vi.mock('./ProfilePanel/pages/HomeSyncPage', () => ({ default: () => <div data-testid="home-sync-stub" /> }))
vi.mock('./ProfilePanel/pages/ThemesPage', () => ({ default: () => <div data-testid="themes-stub" /> }))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useSettingsStore, type SettingsSection } from '@/stores/settings'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useServerSwitcherStore } from '@/stores/server-switcher'
import { useAddServerFocusStore } from '@/stores/add-server-focus'
import { NAV_HOME_SERVER_KEY, useNavModeStore } from '@/stores/nav-mode'
import ServerSwitcher from '@/components/TopBar/ServerSwitcher'
import AdminProfileButton from '@/components/TopBar/AdminProfileButton'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'
import { registerPanelHost, type PanelOpenRequest } from './ProfilePanel/panel-open'
import { installSettingsOpenRoute, openSettingsForMode, panelTargetFor } from './settings-open-router'
import { routeSettingsRow, setSettingsOpenRoute } from './settings-open-route'
import { publishCogRoleRead, resetCogRoleRead } from './settings-cog-role'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

/** Every page the panel holds whole, and the panel page it opens. */
const MOVED: Array<[SettingsSection, string]> = [
  ['styles', 'themes'],
  ['voice', 'voice'],
  ['permissions', 'accessibility'],
  ['zen-gardens', 'gardens'],
  ['zen-widget-data', 'gardens'],
  ['homes-sync', 'home-sync'],
  ['your-profile', 'profile'],
]

const alpha: ConnectHost = {
  id: 'h-alpha',
  label: 'alpha',
  hostname: 'alpha.example.com',
  port: 443,
  secure: true,
  token: 'sess',
  remember: false,
  lastConnectedAt: null,
} as ConnectHost

let opened: PanelOpenRequest[] = []
let unhost: (() => void) | null = null

/** A stand-in for the avatar, which draws the panel. */
function fakeHost(): void {
  unhost = registerPanelHost({ isOpen: () => false, isShown: () => true, open: (r) => void opened.push(r) })
}

function flags(panel: boolean, homeServer = false): void {
  window.localStorage.setItem(PROFILE_PANEL_FLAG, panel ? '1' : '0')
  window.localStorage.setItem(NAV_HOME_SERVER_KEY, homeServer ? '1' : '0')
}

beforeEach(() => {
  window.localStorage.clear()
  opened = []
  installSettingsOpenRoute()
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'timer' })
  useConnectHostStore.setState({ activeHost: 'local', hosts: [alpha] })
  useNavModeStore.setState({ mode: 'server' })
  Element.prototype.scrollIntoView = vi.fn()
})

afterEach(() => {
  cleanup()
  unhost?.()
  unhost = null
  setSettingsOpenRoute(null)
  resetCogRoleRead()
})

describe('which page a link lands on', () => {
  it.each(MOVED)('%s is the panel’s %s page', (section, page) => {
    expect(panelTargetFor(section)).toEqual({ pageId: page })
  })

  it('a split page stays in the cog unless the link names a moved row', () => {
    expect(panelTargetFor('terminal')).toBeNull()
    expect(panelTargetFor('terminal', 'terminal.font-family')).toBeNull()
    expect(panelTargetFor('terminal', 'terminal.painter')).toEqual({ pageId: 'terminal-display', rowId: 'terminal.painter' })
    expect(panelTargetFor('general', 'general.app-version')).toEqual({ pageId: 'computer-general', rowId: 'general.app-version' })
    expect(panelTargetFor('connections')).toBeNull()
    expect(panelTargetFor('connections', 'connections.add')).toEqual({ pageId: 'connected-servers', rowId: 'connections.add' })
    expect(panelTargetFor('k2-connect', 'k2-connect.account-login')).toEqual({ pageId: 'server-profiles', rowId: 'k2-connect.account-login' })
    expect(panelTargetFor('k2-connect', 'k2-connect.start-stop')).toBeNull()
  })

  it('the cog’s own pages stay in the cog', () => {
    for (const id of ['timer', 'app-approvals', 'agents', 'compute'] as SettingsSection[]) {
      expect(panelTargetFor(id), id).toBeNull()
    }
  })
})

describe('deep links through openSettings', () => {
  it.each(MOVED)('switch on: %s opens the panel at %s, not the cog', (section, page) => {
    flags(true)
    fakeHost()
    useSettingsStore.getState().openSettings(section)
    expect(opened.map((r) => r.pageId)).toEqual([page])
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    expect(useSettingsStore.getState().activeSection).toBe('timer')
  })

  it.each(MOVED)('switch off: %s opens the cog there, as before', (section) => {
    flags(false)
    fakeHost()
    useSettingsStore.getState().openSettings(section)
    expect(opened).toEqual([])
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe(section)
  })

  it('switch on: a split page, a cog page and Settings with no page open the cog', () => {
    flags(true)
    fakeHost()
    for (const section of ['terminal', 'timer', undefined] as Array<SettingsSection | undefined>) {
      useSettingsStore.setState({ settingsOpen: false })
      useSettingsStore.getState().openSettings(section)
      expect(useSettingsStore.getState().settingsOpen, String(section)).toBe(true)
    }
    expect(opened).toEqual([])
  })

  it('a link that names a moved row opens the panel there; a server row stays', () => {
    flags(true)
    fakeHost()
    expect(routeSettingsRow('terminal', 'terminal.painter')).toBe(true)
    expect(opened).toEqual([expect.objectContaining({ pageId: 'terminal-display', rowId: 'terminal.painter' })])
    expect(routeSettingsRow('terminal', 'terminal.font-family')).toBe(false)
    flags(false)
    expect(routeSettingsRow('terminal', 'terminal.painter')).toBe(false)
    expect(opened).toHaveLength(1)
  })

  it('with no avatar in the window to draw the panel, the cog opens', () => {
    flags(true)
    useSettingsStore.getState().openSettings('styles')
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('styles')
  })

  it('the avatar draws the panel at the linked page, and moves to the next link', async () => {
    flags(true)
    render(<AdminProfileButton />)
    act(() => useSettingsStore.getState().openSettings('homes-sync'))
    const panel = await screen.findByTestId('profile-panel')
    expect(panel.querySelector('[data-profile-page]')?.getAttribute('data-profile-page')).toBe('home-sync')
    expect(await screen.findByTestId('home-sync-stub')).not.toBeNull()
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    act(() => useSettingsStore.getState().openSettings('styles'))
    expect(await screen.findByTestId('themes-stub')).not.toBeNull()
    expect(panel.querySelector('[data-profile-nav="themes"]')?.getAttribute('aria-current')).toBe('page')
  })
})

describe('"Add a server…" in the server picker', () => {
  function addServer(): void {
    render(<ServerSwitcher />)
    act(() => useServerSwitcherStore.getState().setOpen(true))
    const add = Array.from(document.querySelectorAll('button')).find((b) => b.textContent === 'Add a server…')
    if (!add) throw new Error('no Add a server…')
    act(() => void fireEvent.click(add))
  }

  it('switch on, a Member on another server: the panel’s Connected Servers, not General', () => {
    flags(true)
    fakeHost()
    useConnectHostStore.setState({ activeHost: alpha })
    publishCogRoleRead('h-alpha', { kind: 'known', role: 'member' } as never)
    const seq = useAddServerFocusStore.getState().requestSeq
    addServer()
    expect(opened).toEqual([expect.objectContaining({ pageId: 'connected-servers', rowId: 'connections.add' })])
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    // The add form still asks for focus once it shows.
    expect(useAddServerFocusStore.getState().requestSeq).toBe(seq + 1)
  })

  it('switch off: Settings → Connected Servers, as before', () => {
    flags(false)
    fakeHost()
    addServer()
    expect(opened).toEqual([])
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('connections')
  })
})

describe('⌘, follows the Home | Server nav', () => {
  it('Home mode opens the profile panel', () => {
    flags(true, true)
    fakeHost()
    useNavModeStore.setState({ mode: 'home' })
    openSettingsForMode()
    expect(opened).toHaveLength(1)
    expect(opened[0].pageId).toBeUndefined()
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
  })

  it('Server mode opens the cog', () => {
    flags(true, true)
    fakeHost()
    useNavModeStore.setState({ mode: 'server' })
    openSettingsForMode()
    expect(opened).toEqual([])
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
  })

  it('the cog as today with the nav’s switch off, or the panel’s', () => {
    fakeHost()
    useNavModeStore.setState({ mode: 'home' })
    for (const [panel, nav] of [
      [true, false],
      [false, true],
    ]) {
      flags(panel, nav)
      useSettingsStore.setState({ settingsOpen: false })
      openSettingsForMode()
      expect(useSettingsStore.getState().settingsOpen).toBe(true)
    }
    expect(opened).toEqual([])
  })
})

// @vitest-environment jsdom
//
// Settings split, routing: with the profile panel's switch on, a link to a
// page the panel holds (Home Sync, Themes, Voice, Key Bindings, Accessibility, Gardens,
// Profile) opens the panel at that page; with it off, the cog as before.
// Every other page (General, Terminal, Compute, Connected Servers, …) opens
// the cog, whole, as before the split, and so does "Add a server…". ⌘,
// opens the panel in Home mode and the cog in Server mode.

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
// A desktop Mac with Gardens: every page that used to move is there.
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
import { foldsIntoGardens, installSettingsOpenRoute, openSettingsForMode, panelTargetFor } from './settings-open-router'
import { useGardensLandingStore } from './gardens-landing'
import { routeSettingsRow, setSettingsOpenRoute } from './settings-open-route'
import { publishCogRoleRead, resetCogRoleRead } from './settings-cog-role'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

/** Every page the panel holds whole, and the panel page it opens. */
const MOVED: Array<[SettingsSection, string]> = [
  ['homes-sync', 'home-sync'],
  ['styles', 'themes'],
  ['voice', 'voice'],
  ['keybindings', 'keybindings'],
  ['permissions', 'accessibility'],
  ['zen-gardens', 'gardens'],
  ['zen-widget-data', 'gardens'],
  ['your-profile', 'profile'],
]

/** The pages the panel held before Preferences: the cog's again.
 *  Voice Rooms is the cog's too (only its Join muted row is the panel's). */
const BACK: SettingsSection[] = [
  'general', 'terminal', 'projects',
  'compute', 'multiplayer', 'connections', 'app-approvals', 'voice-rooms',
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
  useGardensLandingStore.setState({ landing: null })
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

  it('the pages that came back stay in the cog, whichever row the link names', () => {
    for (const id of BACK) expect(panelTargetFor(id), id).toBeNull()
    expect(panelTargetFor('terminal', 'terminal.painter')).toBeNull()
    expect(panelTargetFor('general', 'general.app-version')).toBeNull()
    expect(panelTargetFor('connections', 'connections.add')).toBeNull()
    expect(panelTargetFor('compute', 'compute.this-computer')).toBeNull()
    expect(panelTargetFor('multiplayer', 'multiplayer.new-markdown-editor')).toBeNull()
  })

  it('of a page the cog keeps, only Voice Rooms’ Join muted goes to the panel; Tunnel, account and all, stays', () => {
    expect(panelTargetFor('k2-connect', 'k2-connect.account-login')).toBeNull()
    expect(panelTargetFor('k2-connect')).toBeNull()
    expect(panelTargetFor('k2-connect', 'k2-connect.start-stop')).toBeNull()
    expect(panelTargetFor('voice-rooms', 'voice-rooms.join-muted')).toEqual({ pageId: 'voice', rowId: 'voice-rooms.join-muted' })
    expect(panelTargetFor('voice-rooms', 'voice-rooms.count')).toBeNull()
    expect(panelTargetFor('voice-rooms')).toBeNull()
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

  it("switch on: openSettings('compute') opens the cog at Compute", () => {
    flags(true)
    fakeHost()
    useSettingsStore.getState().openSettings('compute')
    expect(opened).toEqual([])
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('compute')
  })

  it("switch on: openSettings('homes-sync') opens the panel at Home Sync", () => {
    flags(true)
    fakeHost()
    useSettingsStore.getState().openSettings('homes-sync')
    expect(opened.map((r) => r.pageId)).toEqual(['home-sync'])
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
  })

  it('switch on: every page that came back, a cog page and Settings with no page open the cog', () => {
    flags(true)
    fakeHost()
    for (const section of [...BACK, 'timer', undefined] as Array<SettingsSection | undefined>) {
      useSettingsStore.setState({ settingsOpen: false })
      useSettingsStore.getState().openSettings(section)
      expect(useSettingsStore.getState().settingsOpen, String(section)).toBe(true)
    }
    expect(opened).toEqual([])
  })

  it('a link that names a row the panel holds opens the panel there; any other row stays', () => {
    flags(true)
    fakeHost()
    // The account's sign-in is Tunnel's, in the cog.
    expect(routeSettingsRow('k2-connect', 'k2-connect.account-login')).toBe(false)
    expect(routeSettingsRow('terminal', 'terminal.painter')).toBe(false)
    expect(routeSettingsRow('general', 'general.app-version')).toBe(false)
    expect(routeSettingsRow('voice-rooms', 'voice-rooms.join-muted')).toBe(true)
    expect(opened).toEqual([expect.objectContaining({ pageId: 'voice', rowId: 'voice-rooms.join-muted' })])
    flags(false)
    expect(routeSettingsRow('k2-connect', 'k2-connect.account-login')).toBe(false)
    expect(routeSettingsRow('voice-rooms', 'voice-rooms.join-muted')).toBe(false)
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

// External Data (and Local Data) fold into Gardens on a client that shows
// Gardens, and Gardens is the panel's: a link to them lands there, not on a
// Gardens page inside the cog.
describe('External Data and Local Data links', () => {
  it('fold into Gardens only where Gardens shows', () => {
    expect(foldsIntoGardens('data-sources', true)).toBe(true)
    expect(foldsIntoGardens('zen-widget-data', true)).toBe(true)
    expect(foldsIntoGardens('data-sources', false)).toBe(false)
    expect(foldsIntoGardens('timer', true)).toBe(false)
  })

  it('switch on: External Data opens the panel’s Gardens at the sources, and the cog stays shut', () => {
    flags(true)
    fakeHost()
    useSettingsStore.getState().openSettings('data-sources')
    expect(opened.map((r) => r.pageId)).toEqual(['gardens'])
    expect(useGardensLandingStore.getState().landing).toEqual({ garden: null, part: 'sources' })
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    expect(useSettingsStore.getState().activeSection).toBe('timer')
  })

  it('switch on: Local Data opens the panel’s Gardens at the data', () => {
    flags(true)
    fakeHost()
    useSettingsStore.getState().openSettings('zen-widget-data')
    expect(opened.map((r) => r.pageId)).toEqual(['gardens'])
    expect(useGardensLandingStore.getState().landing).toEqual({ garden: null, part: 'data' })
  })

  it('switch off: External Data opens the cog, as before', () => {
    flags(false)
    fakeHost()
    useSettingsStore.getState().openSettings('data-sources')
    expect(opened).toEqual([])
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('data-sources')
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

  it('switch on, a Member on another server: the cog’s Connected Servers, as before', () => {
    flags(true)
    fakeHost()
    useConnectHostStore.setState({ activeHost: alpha })
    publishCogRoleRead('h-alpha', { kind: 'known', role: 'member' } as never)
    const seq = useAddServerFocusStore.getState().requestSeq
    addServer()
    expect(opened).toEqual([])
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('connections')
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

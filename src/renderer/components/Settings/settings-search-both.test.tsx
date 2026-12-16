// @vitest-environment jsdom
//
// Settings split, search: with the profile panel's switch on, the cog's
// search (⌘F) and the panel's find the same results. The cog's are
// labelled with the server's name and follow your role there; the panel's
// say "Your settings". Picking a panel result from the cog opens the panel
// at that page and row; picking a cog result from the panel closes it and
// opens the cog there. Off, the cog's search is exactly as before.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    label: 'main',
    startDragging: async () => undefined,
    isMaximized: async () => false,
    maximize: async () => undefined,
    unmaximize: async () => undefined,
    minimize: async () => undefined,
    close: async () => undefined,
    listen: async () => () => undefined,
    onResized: async () => () => undefined,
    onFocusChanged: async () => () => undefined,
  }),
}))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useSettingsStore } from '@/stores/settings'
import Settings, { allSettingEntries } from './Settings'
import ProfilePanel from './ProfilePanel/ProfilePanel'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'
import { registerPanelHost, type PanelOpenRequest } from './ProfilePanel/panel-open'
import { PANEL_SEARCH_SCOPE, pickPanelEntry, searchBoth } from './settings-search-both'
import { useGardensLandingStore } from './gardens-landing'
import { DATA_SOURCES_MANIFEST } from './sections/DataSourcesSection'
import type { CogRole } from './settings-role-filter'
import { TERMINAL_MANIFEST } from './sections/TerminalSection'
import { VOICE_MANIFEST } from './sections/VoiceSection'
import { VOICE_ROOMS_MANIFEST } from './sections/VoiceRoomsSection'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const MEMBER: CogRole = { on: true, role: 'member', settled: true }
const OWNER: CogRole = { on: true, role: 'owner', settled: true }
const LETTER_SPACING = TERMINAL_MANIFEST.find((e) => e.label === 'Letter spacing')!
const NOISE = VOICE_MANIFEST.find((e) => e.label === 'Noise removal')!

let opened: PanelOpenRequest[] = []
let unhost: (() => void) | null = null

beforeEach(() => {
  window.localStorage.clear()
  opened = []
  Element.prototype.scrollIntoView = vi.fn()
})

afterEach(() => {
  cleanup()
  unhost?.()
  unhost = null
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
})

describe('the results', () => {
  it('switch off: the cog’s, unlabelled, exactly as before', () => {
    const all = allSettingEntries()
    expect(searchBoth(all, { panelOn: false, cog: { on: false }, serverName: 'alpha' })).toEqual(all)
  })

  it('switch on: the cog’s under the server’s name, the panel’s as Your settings', () => {
    const found = searchBoth(allSettingEntries(), { panelOn: true, cog: MEMBER, serverName: 'alpha' })
    const byId = new Map(found.map((e) => [e.id, e]))
    expect(byId.get(NOISE.id)).toMatchObject({ scope: PANEL_SEARCH_SCOPE, panelPage: 'voice' })
    // A row of a page that came back to the cog is the cog's.
    expect(byId.get(LETTER_SPACING.id)).toMatchObject({ scope: 'alpha' })
    expect(byId.get(LETTER_SPACING.id)?.panelPage).toBeUndefined()
    expect(byId.get('terminal.natural-text-editing')).toMatchObject({ scope: 'alpha' })
    expect(byId.get('terminal.natural-text-editing')?.panelPage).toBeUndefined()
    // The k2.dev account's sign-in is Server handle's, in the cog (an admin's page).
    const owner = new Map(searchBoth(allSettingEntries(), { panelOn: true, cog: OWNER, serverName: 'alpha' }).map((e) => [e.id, e]))
    expect(owner.get('k2-connect.account-login')).toMatchObject({ scope: 'alpha' })
    expect(owner.get('k2-connect.account-login')?.panelPage).toBeUndefined()
    // Your saved servers are the cog's Connected Servers again.
    expect(byId.get('connections.add')).toMatchObject({ scope: 'alpha' })
    expect(byId.get('connections.add')?.panelPage).toBeUndefined()
    // Panel results are only the panel's pages: Preferences'
    // and the Profile group's, nothing of the pages that came back.
    const panelSections = new Set(found.filter((e) => e.panelPage).map((e) => e.section))
    for (const id of ['homes-sync', 'styles', 'voice']) expect(panelSections.has(id as never), id).toBe(true)
    // General's one panel row: Keep running, on the Background page.
    expect(found.filter((e) => e.panelPage && e.section === 'general').map((e) => [e.id, e.panelPage])).toEqual([['general.keep-daemon-on-quit', 'background']])
    for (const id of ['terminal', 'projects', 'compute', 'multiplayer', 'connections', 'app-approvals']) {
      expect(panelSections.has(id as never), id).toBe(false)
    }
    // Voice Rooms: Join muted is the panel's Voice page; the rooms the cog's.
    const rooms = searchBoth(VOICE_ROOMS_MANIFEST, { panelOn: true, cog: MEMBER, serverName: 'alpha' })
    expect(rooms.map((e) => [e.id, e.scope, e.panelPage])).toEqual([
      ['voice-rooms.count', 'alpha', undefined],
      ['voice-rooms.join-muted', PANEL_SEARCH_SCOPE, 'voice'],
    ])
    // Each result once.
    expect(new Set(found.map((e) => e.id)).size).toBe(found.length)
  })

  it('External Data results are the panel’s Gardens’ where Gardens shows, else the cog’s', () => {
    const id = DATA_SOURCES_MANIFEST[0].id
    const withGardens = searchBoth(allSettingEntries(), { panelOn: true, cog: MEMBER, serverName: 'alpha', gardensShown: true })
    const hit = withGardens.filter((e) => e.id === id)
    expect(hit).toEqual([expect.objectContaining({ scope: PANEL_SEARCH_SCOPE, panelPage: 'gardens' })])
    expect(new Set(withGardens.map((e) => e.id)).size).toBe(withGardens.length)
    const without = searchBoth(allSettingEntries(), { panelOn: true, cog: MEMBER, serverName: 'alpha', gardensShown: false })
    expect(without.filter((e) => e.id === id)).toEqual([expect.objectContaining({ scope: 'alpha' })])
    expect(without.find((e) => e.id === id)?.panelPage).toBeUndefined()
  })

  it('picking an External Data result opens the panel’s Gardens at the sources', () => {
    unhost = registerPanelHost({ isOpen: () => false, isShown: () => true, open: (r) => void opened.push(r) })
    useGardensLandingStore.setState({ landing: null })
    const entry = searchBoth(allSettingEntries(), { panelOn: true, cog: MEMBER, serverName: 'alpha', gardensShown: true }).find(
      (e) => e.id === DATA_SOURCES_MANIFEST[0].id,
    )!
    expect(pickPanelEntry(entry)).toBe(true)
    expect(opened).toEqual([expect.objectContaining({ pageId: 'gardens' })])
    expect(useGardensLandingStore.getState().landing).toEqual({ garden: entry.garden ?? null, part: 'sources' })
  })

  it('the cog’s results follow your role there', () => {
    const member = searchBoth(allSettingEntries(), { panelOn: true, cog: MEMBER, serverName: 'alpha' }).map((e) => e.id)
    const owner = searchBoth(allSettingEntries(), { panelOn: true, cog: OWNER, serverName: 'alpha' }).map((e) => e.id)
    expect(member).not.toContain('k2-access.password-rules')
    expect(owner).toContain('k2-access.password-rules')
  })
})

describe('the cog’s search', () => {
  async function openCog(): Promise<void> {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    useSettingsStore.setState({ settingsOpen: true, activeSection: 'timer' })
    render(<Settings />)
    await act(async () => {
      await Promise.resolve()
    })
  }

  function search(query: string): HTMLElement[] {
    fireEvent.keyDown(window, { key: 'f', metaKey: true })
    fireEvent.change(screen.getByPlaceholderText(/Search settings/), { target: { value: query } })
    return Array.from(document.querySelectorAll<HTMLElement>('[data-result-index]'))
  }

  it('finds a panel row, labelled Your settings, and picking it opens the panel there', async () => {
    // Preferred over the cog's own avatar (it says the panel is open there).
    unhost = registerPanelHost({ isOpen: () => true, isShown: () => true, open: (r) => void opened.push(r) })
    await openCog()
    const row = search('Noise removal').find((el) => el.textContent?.includes('Noise removal'))!
    expect(row.querySelector('[data-result-scope="panel"]')?.textContent).toBe(PANEL_SEARCH_SCOPE)
    const server = search('Letter spacing').find((el) => el.textContent?.includes('Letter spacing'))!
    expect(server.querySelector('[data-result-scope="cog"]')?.textContent).toBe('This computer')
    act(() => void fireEvent.click(search('Noise removal').find((el) => el.textContent?.includes('Noise removal'))!))
    expect(opened).toEqual([expect.objectContaining({ pageId: 'voice', rowId: NOISE.id })])
    // The cog stays where it was.
    expect(useSettingsStore.getState().activeSection).toBe('timer')
  })
})

describe('the panel’s search', () => {
  const calls = { close: vi.fn(), server: vi.fn() }

  async function openPanel(): Promise<HTMLElement> {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    render(
      <ProfilePanel serverName="This computer" onClose={calls.close} onOpenServerSettings={calls.server} />,
    )
    const panel = screen.getByTestId('profile-panel')
    act(() => void fireEvent.keyDown(window, { key: 'f', metaKey: true }))
    await screen.findByTestId('profile-panel-search', undefined, { timeout: 5000 })
    return panel
  }

  function type(query: string): HTMLElement[] {
    fireEvent.change(screen.getByPlaceholderText(/Search settings/), { target: { value: query } })
    return Array.from(document.querySelectorAll<HTMLElement>('[data-result-index]'))
  }

  beforeEach(() => {
    for (const f of Object.values(calls)) f.mockReset()
  })

  it('⌘F opens it; a panel result moves the panel to its page', async () => {
    const panel = await openPanel()
    const row = type('Noise removal').find((el) => el.textContent?.includes('Noise removal'))!
    act(() => void fireEvent.click(row))
    expect(screen.queryByTestId('profile-panel-search')).toBeNull()
    expect(panel.querySelector('[data-profile-nav="voice"]')?.getAttribute('aria-current')).toBe('page')
    expect(calls.close).not.toHaveBeenCalled()
  })

  it('a cog result closes the panel and opens the cog at its page', async () => {
    await openPanel()
    // Terminal is the cog's again, whole: its display rows too.
    const row = type('Letter spacing').find((el) => el.textContent?.includes('Letter spacing'))!
    expect(row.querySelector('[data-result-scope="cog"]')?.textContent).toBe('This computer')
    act(() => void fireEvent.click(row))
    // Closed before the cog opens (and again as it opens; closing is idempotent).
    expect(calls.close).toHaveBeenCalled()
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(useSettingsStore.getState().activeSection).toBe('terminal')
  })
})

// @vitest-environment jsdom
//
// The Settings cog through the real router, with the profile panel's switch
// on and off: on, only the panel's pages (Home Sync, Themes, Voice, Key Bindings,
// Accessibility, Gardens and Your profile) leave the nav and search, Voice
// Rooms leaves out only Join muted (the panel's Voice page has it), and
// every other page renders exactly as it does with the switch off. Confirms
// on those pages still ask before they act. The daemon and Tauri are faked
// at the edges.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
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
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const mod = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...mod,
    daemonCliGet: vi.fn(async () => ({})),
    daemonCliPost: vi.fn(async () => ({})),
  }
})
// A desktop Mac: Compute has its This computer tab, Accessibility shows.
vi.mock('@/web/features', async (orig) => {
  const mod = await orig<typeof import('@/web/features')>()
  return { ...mod, webFeatures: { ...mod.webFeatures, permissions: true, computeLocal: true } }
})
// Compute's shared-machines card reads a list the faked daemon doesn't give.
vi.mock('./sections/ComputeShareParts', async (orig) => ({
  ...(await orig<typeof import('./sections/ComputeShareParts')>()),
  SharedWithYou: () => null,
}))
// Connected Servers' edges (its row health and the agents column).
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => undefined }))
vi.mock('./sections/FederationOverview', () => ({ FederationOverview: () => null }))
vi.mock('@/lib/host-pool-instance', async (orig) => ({
  ...(await orig<typeof import('@/lib/host-pool-instance')>()),
  signOutOfHost: vi.fn(async () => undefined),
}))
vi.mock('@/lib/host-ops', async (orig) => ({
  ...(await orig<typeof import('@/lib/host-ops')>()),
  hostOpGet: vi.fn(async () => ({ federationEnabled: true })),
  hostBootStatus: vi.fn(async () => ({ phase: 'ready', version: '1.0.0' })),
}))
vi.mock('@/lib/federation', async (orig) => ({
  ...(await orig<typeof import('@/lib/federation')>()),
  isTrustedPeerHost: vi.fn(async () => false),
}))

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { useSettingsStore, type SettingsSection } from '@/stores/settings'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import Settings, { settingsNav } from './Settings'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'
import { clearSectionCache } from './section-cache'
import { K5_CLI_IS_DEFAULT } from './sections/K5CliBetaRow'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

async function openCog(section: SettingsSection, panelOn: boolean | 'default'): Promise<void> {
  if (panelOn === 'default') window.localStorage.removeItem(PROFILE_PANEL_FLAG)
  else window.localStorage.setItem(PROFILE_PANEL_FLAG, panelOn ? '1' : '0')
  useSettingsStore.setState({ settingsOpen: true, activeSection: section })
  render(<Settings />)
  await act(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve()
    await new Promise((r) => setTimeout(r, 0))
  })
}

/** General's Advanced tab (Reset all has been there since 0.47.6). */
async function openGeneralAdvanced(): Promise<void> {
  await act(async () => {
    fireEvent.click(screen.getByRole('tab', { name: 'Advanced' }))
    await Promise.resolve()
  })
}

function navIds(): string[] {
  return Array.from(document.querySelectorAll('[data-settings-nav]')).map((el) => el.getAttribute('data-settings-nav') ?? '')
}

function rowIds(): string[] {
  return Array.from(document.querySelectorAll('[data-settings-id]')).map((el) => el.getAttribute('data-settings-id') ?? '')
}

/** What a page shows: its rows, headings, tabs and the parts the split
 *  used to take out (Compute's This computer tab, the preview switches). */
function pageShape(): Record<string, string[]> {
  const page = document.querySelector('[data-settings-shown]')!
  const texts = (sel: string): string[] => Array.from(page.querySelectorAll(sel)).map((el) => el.textContent ?? '')
  return {
    rows: rowIds(),
    headings: texts('h2, h3'),
    tabs: texts('[role="tab"]'),
    parts: ['compute-tab-local', 'editor-preview-switches', 'keys-layout'].filter((id) => page.querySelector(`[data-testid="${id}"]`)),
  }
}

function results(query: string): string[] {
  fireEvent.keyDown(window, { key: 'f', metaKey: true })
  fireEvent.change(screen.getByPlaceholderText(/Search settings/), { target: { value: query } })
  return Array.from(document.querySelectorAll('[data-result-index]')).map((el) => el.textContent ?? '')
}

/** What the nav draws for these switches: every shown page, in order. */
function drawn(zenGardens: boolean, notifications: boolean): string[] {
  return settingsNav({ zenGardens, notifications }).flatMap((b) =>
    b.kind === 'item' ? [b.id] : b.items.filter((i) => !i.hide && !i.soon && i.id).map((i) => i.id as string),
  )
}

/** The panel's pages: all that leaves the cog. */
const PANEL_WHOLE = ['styles', 'voice', 'keybindings', 'homes-sync', 'permissions', 'zen-gardens']

const example: ConnectHost = {
  id: 'h1',
  label: 'example',
  hostname: 'example.k2.dev',
  port: 443,
  secure: true,
  username: 'alice',
  token: 't',
  remember: true,
  lastConnectedAt: null,
} as ConnectHost

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn()
  useConfirmDialogStore.setState({ isOpen: false, onResolve: null })
  useConnectHostStore.setState({ activeHost: 'local', hosts: [example], connectionStatus: 'connected' })
})
afterEach(() => {
  cleanup()
  clearSectionCache()
  window.localStorage.clear()
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
})

describe('the cog with the panel switch off', () => {
  it('draws the full nav, exactly as the nav list says', async () => {
    await openCog('timer', false)
    const off = navIds()
    expect(off).toEqual(drawn(off.includes('zen-gardens'), off.includes('notifications')))
    expect(off).toContain('styles')
    expect(off).toContain('voice')
  })

  it('shows Terminal and Key Bindings whole, and search finds their rows', async () => {
    await openCog('terminal', false)
    for (const id of ['terminal.font-family', 'terminal.font-size', 'terminal.painter']) expect(rowIds()).toContain(id)
    expect(results('Letter spacing').some((t) => t.includes('Letter spacing'))).toBe(true)
    cleanup()
    await openCog('keybindings', false)
    expect(rowIds()).toContain('keybindings.shortcut-layout')
  })
})

describe('the switch is on by default', () => {
  it('with nothing stored, the cog is the switched-on cog; a stored "0" brings back the full nav', async () => {
    await openCog('timer', true)
    const on = navIds()
    cleanup()
    await openCog('timer', 'default')
    expect(navIds()).toEqual(on)
    for (const id of PANEL_WHOLE) expect(on).not.toContain(id)
    cleanup()
    await openCog('timer', false)
    const off = navIds()
    expect(off).toEqual(drawn(off.includes('zen-gardens'), off.includes('notifications')))
    for (const id of ['styles', 'voice']) expect(off).toContain(id)
  })
})

describe('the cog with the panel switch on', () => {
  it('leaves only the panel’s pages out of the nav and keeps the rest in order', async () => {
    await openCog('timer', false)
    const off = navIds()
    cleanup()
    await openCog('timer', true)
    const on = navIds()
    for (const id of PANEL_WHOLE) expect(on).not.toContain(id)
    // Your profile is the panel's first page, never the cog's: General heads it.
    expect(on).not.toContain('your-profile')
    expect(on[0]).toBe('general')
    expect(on).toEqual(off.filter((id) => !PANEL_WHOLE.includes(id)))
    for (const id of ['general', 'terminal', 'projects', 'compute', 'multiplayer', 'connections']) {
      expect(on).toContain(id)
    }
    // Key Bindings are kept on this device: the panel's page, not the cog's.
    expect(on).not.toContain('keybindings')
  })

  it('a cog left at Your profile (no avatar took the link) shows no profile and lands on General', async () => {
    await openCog('your-profile', true)
    expect(document.querySelector('[data-testid="your-profile"]')).toBeNull()
    expect(useSettingsStore.getState().activeSection).toBe('general')
    expect(document.querySelector('[data-settings-nav="general"]')?.getAttribute('aria-current')).toBe('page')
  })

  // The owner's shape: the pages the panel gave back render whole, exactly
  // as with the switch off: no server half, no "in your settings" links.
  it.each<SettingsSection>(['general', 'terminal', 'compute', 'multiplayer', 'connections'])(
    '%s renders the same rows as with the switch off',
    async (section) => {
      await openCog(section, false)
      const off = pageShape()
      cleanup()
      clearSectionCache()
      await openCog(section, true)
      const on = pageShape()
      expect(off.rows.length + off.headings.length).toBeGreaterThan(0)
      // The page itself drew (not the section's error card).
      expect(off.headings).not.toContain('Something went wrong')
      expect(on).toEqual(off)
      expect(document.body.textContent).not.toMatch(/in your settings/i)
    },
  )

  it('the parts the split used to take out are back in the cog', async () => {
    await openCog('general', true)
    // Brand k5 has no command card (K5_CLI_IS_DEFAULT): its PATH row shows only when missing.
    const cli = K5_CLI_IS_DEFAULT ? [] : ['general.cli-version']
    for (const id of ['general.app-version', ...cli, 'general.start-page', 'general.owner-timezone']) {
      expect(rowIds(), id).toContain(id)
    }
    await openGeneralAdvanced()
    expect(rowIds()).toContain('general.reset-all')
    cleanup()
    await openCog('terminal', true)
    for (const id of ['terminal.font-family', 'terminal.font-size', 'terminal.painter', 'terminal.link-click-mode']) expect(rowIds(), id).toContain(id)
    cleanup()
    await openCog('compute', true)
    expect(pageShape().parts).toContain('compute-tab-local')
    cleanup()
    await openCog('multiplayer', true)
    expect(pageShape().parts).toContain('editor-preview-switches')
  })

  // One search over both (P7): the panel's rows are found as Your settings
  // (they open the profile panel); every other row under the server.
  it('search finds only the panel’s rows as Your settings, and the rest under the server', async () => {
    await openCog('timer', true)
    const panel = results('Noise removal').filter((t) => t.includes('Noise removal'))
    expect(panel.length).toBeGreaterThan(0)
    for (const t of panel) expect(t).toContain('Your settings')
    const cog = [...results('Letter spacing'), ...results('Mac text shortcuts')].filter((t) => /Letter spacing|Mac text shortcuts/.test(t))
    expect(cog.length).toBeGreaterThanOrEqual(2)
    for (const t of cog) expect(t).not.toContain('Your settings')
  })

  it('Voice Rooms keeps its rooms and leaves Join muted to the panel; with the switch off it has it', async () => {
    useSettingsStore.setState({ voiceRoomsPreview: true })
    try {
      await openCog('voice-rooms', false)
      const off = pageShape()
      expect(document.querySelector('[data-testid="voice-join-muted"]')).not.toBeNull()
      expect(off.rows).toContain('voice-rooms.join-muted')
      cleanup()
      await openCog('voice-rooms', true)
      const on = pageShape()
      expect(document.querySelector('[data-testid="voice-join-muted"]')).toBeNull()
      expect(on.rows).toEqual(off.rows.filter((id) => id !== 'voice-rooms.join-muted'))
      expect(on.headings).toEqual(off.headings.filter((h) => h !== 'On this computer'))
    } finally {
      useSettingsStore.setState({ voiceRoomsPreview: false })
    }
  })
})

describe('guard: confirms intact', () => {
  it('General → Reset all asks first, with the switch on, and resets only when confirmed', async () => {
    const reset = vi.fn(async () => undefined)
    useSettingsStore.setState({ resetAllSettings: reset })
    await openCog('general', true)
    await openGeneralAdvanced()
    const row = document.querySelector<HTMLElement>('[data-settings-id="general.reset-all"]')!
    await act(async () => {
      fireEvent.click(within(row).getByRole('button', { name: 'Reset…' }))
    })
    const dialog = useConfirmDialogStore.getState()
    expect(dialog.isOpen).toBe(true)
    expect(dialog.title).toBe('Reset all settings?')
    expect(dialog.confirmDestructive).toBe(true)
    expect(reset).not.toHaveBeenCalled()
    await act(async () => {
      useConfirmDialogStore.getState().onResolve?.(true)
    })
    await waitFor(() => expect(reset).toHaveBeenCalledTimes(1))
  })

  it('Connected Servers → Remove asks first, with the switch on, and removes only when confirmed', async () => {
    await openCog('connections', true)
    const row = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-server-row="example"]')
      if (!el) throw new Error('no row yet')
      return el
    })
    fireEvent.click(within(row).getByRole('button', { name: 'More actions for example' }))
    fireEvent.click(screen.getByRole('menuitem', { name: 'Remove' }))
    const dialog = useConfirmDialogStore.getState()
    expect(dialog.isOpen).toBe(true)
    expect(dialog.title).toBe('Remove example?')
    expect(dialog.confirmDestructive).toBe(true)
    expect(useConnectHostStore.getState().hosts).toHaveLength(1)
    await act(async () => {
      useConfirmDialogStore.getState().onResolve?.(true)
    })
    await waitFor(() => expect(useConnectHostStore.getState().hosts).toEqual([]))
  })
})

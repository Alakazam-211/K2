// @vitest-environment jsdom
// Settings → General's two tabs: "Server" (versions and updates on top, then
// the page's preferences) and "Advanced" (the server's own service and
// switches, an Admin's in the cog). The tab ids stay 'general' and 'server',
// so links and search results land on the same rows as before.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'get_current_version') return '0.46.11'
    if (cmd === 'cli_install_status') return { installed: true, installedVersion: '0.46.11', bundledVersion: '0.46.11', updateAvailable: false }
    if (cmd === 'daemon_status') return { state: 'running', version: '0.46.11', uptime_secs: 3600, pid: 42, port: 7777 }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async () => ({ owner: true, role: 'owner' })),
    daemonCliPost: vi.fn(async () => ({})),
  }
})
vi.mock('@/lib/daemon-settings', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-settings')>()
  return { ...actual, settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})) }
})
vi.mock('@/lib/git-tools', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/git-tools')>()
  return { ...actual, fetchGitTools: vi.fn(async () => Promise.reject(new Error('older server'))) }
})
vi.mock('./useNotifyPrefs', () => ({ threadPushAvailable: () => false }))

import { GeneralSection, GENERAL_MANIFEST } from './GeneralSection'
import { POSTAL_SERVER_MANIFEST } from './PostalServerSwitch'
import { CogRoleContext } from '../settings-cog-part'
import { COG_ROLE_OFF, entriesForRole, type CogRole } from '../settings-role-filter'
import { searchPickPage } from '../searchManifest'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { PRODUCT_NAME } from '@/lib/brand'

const as = (role: 'member' | 'admin' | 'owner'): CogRole => ({ on: true, role, settled: true })

function mount(cog: CogRole | null): void {
  const page = <GeneralSection />
  render(cog ? <CogRoleContext.Provider value={cog}>{page}</CogRoleContext.Provider> : page)
}

const tabs = (): string[] => screen.getAllByRole('tab').map((t) => t.textContent ?? '')
const selected = (): string | null =>
  screen.getAllByRole('tab').find((t) => t.getAttribute('aria-selected') === 'true')?.textContent ?? null
const has = (id: string): boolean => document.querySelector(`[data-settings-id="${id}"]`) !== null

// Versions and updates: this computer's app and command, and the connected
// server's restart and update.
const VERSION_ROWS = ['general.app-version', 'general.cli-version', 'general.release-notes']
const UPDATE_SEARCH = [
  'general.app-version',
  'general.auto-update-checks',
  'general.cli-version',
  'general.git-tools',
  'general.release-notes',
  'general.restart-host',
  'general.update-host',
]
// The former Server tab's rows that are always drawn.
const ADVANCED_ROWS = ['general.daemon', 'general.agents-survive-restarts', 'general.clone-personal-computers']

const settle = async (): Promise<void> => {
  await act(async () => {
    await Promise.resolve()
  })
}

beforeEach(() => {
  useSettingsStore.setState({ generalSubTab: null })
  useConnectHostStore.setState({ activeHost: 'local' })
})
afterEach(() => cleanup())

describe('Settings → General tabs', () => {
  it('read "Server" then "Advanced", with the switch off, on, and outside the cog', () => {
    for (const cog of [null, COG_ROLE_OFF, as('owner'), as('admin')]) {
      mount(cog)
      expect(tabs()).toEqual(['Server', 'Advanced'])
      expect(selected()).toBe('Server')
      expect(screen.getByRole('heading', { name: 'General' })).toBeTruthy()
      cleanup()
    }
  })

  it('the first tab opens on the version and update card', async () => {
    mount(null)
    await settle()
    const groups = screen.getAllByRole('heading', { level: 3 }).map((h) => h.textContent)
    expect(groups[0]).toBe(PRODUCT_NAME)
    for (const id of VERSION_ROWS) expect(has(id), id).toBe(true)
    // Nothing of Advanced's is on the first tab.
    for (const id of ADVANCED_ROWS) expect(has(id), id).toBe(false)
  })

  it("the connected server's restart and update show on the first tab", () => {
    const remote: ConnectHost = {
      id: 'id-lab',
      label: 'Lab Mac',
      hostname: 'lab.example.dev',
      port: 443,
      secure: true,
      username: 'sam',
      token: 'tok',
      remember: true,
      lastConnectedAt: null,
    }
    useConnectHostStore.setState({ activeHost: remote, hosts: [remote], serverVersion: '0.30.0', serverProtocol: 1 })
    mount(as('member'))
    expect(selected()).toBe('Server')
    expect(screen.getByRole('heading', { name: 'Connected server' })).toBeTruthy()
  })

  it('search sends version and update rows to the first tab', () => {
    for (const id of UPDATE_SEARCH) {
      const entry = GENERAL_MANIFEST.find((e) => e.id === id)
      expect(entry, id).toBeTruthy()
      expect(entry?.group, id).toBe('Server')
      expect(searchPickPage(entry!), id).toEqual({ generalSubTab: 'general' })
    }
  })

  it('Advanced holds the former Server tab rows and is hidden from a Member', async () => {
    mount(as('admin'))
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await settle()
    expect(selected()).toBe('Advanced')
    for (const id of ADVANCED_ROWS) expect(has(id), id).toBe(true)
    for (const id of VERSION_ROWS) expect(has(id), id).toBe(false)
    cleanup()

    mount(as('member'))
    expect(tabs()).toEqual(['Server'])
    for (const id of ADVANCED_ROWS) expect(has(id), id).toBe(false)
    // Search follows: a Member finds no Advanced row, but does find updates.
    const found = entriesForRole([...GENERAL_MANIFEST, ...POSTAL_SERVER_MANIFEST], as('member')).map((e) => e.id)
    for (const id of [...ADVANCED_ROWS, 'general.k5-cli-beta', 'general.postal']) expect(found, id).not.toContain(id)
    for (const id of UPDATE_SEARCH) expect(found, id).toContain(id)
  })

  it('a search hit for a row in Advanced opens that tab', async () => {
    for (const entry of [
      GENERAL_MANIFEST.find((e) => e.id === 'general.daemon')!,
      GENERAL_MANIFEST.find((e) => e.id === 'general.agents-survive-restarts')!,
      POSTAL_SERVER_MANIFEST.find((e) => e.id === 'general.postal')!,
    ]) {
      expect(entry.group, entry.id).toBe('Advanced')
      const page = searchPickPage(entry)
      expect(page, entry.id).toEqual({ generalSubTab: 'server' })
      useSettingsStore.setState({ generalSubTab: page.generalSubTab })
      mount(as('admin'))
      await settle()
      expect(selected(), entry.id).toBe('Advanced')
      expect(has('general.daemon'), entry.id).toBe(true)
      cleanup()
    }
  })
})

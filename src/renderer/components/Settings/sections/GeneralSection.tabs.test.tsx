// @vitest-environment jsdom
// Settings → General's two tabs: "Server" (versions and updates on top, then
// the page's preferences) and "Advanced" (the server's own service and
// switches, an Admin's in the cog). The tab ids stay 'general' and 'server',
// so links and search results land on the same rows as before.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'get_current_version') return '0.46.11'
    if (cmd === 'cli_install_status') return { installed: true, installedVersion: '0.46.11', bundledVersion: '0.46.11', updateAvailable: false }
    if (cmd === 'daemon_status') return { state: 'running', version: '0.46.11', uptime_secs: 3600, pid: 42, port: 7777 }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
// What `GET /cli/<route>` answers, by route (else the owner's whoami).
const routes = vi.hoisted(() => ({ answers: {} as Record<string, unknown> }))

vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async (_scope: unknown, route: string) =>
      route in routes.answers ? routes.answers[route] : { owner: true, role: 'owner' },
    ),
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

import { agentsSurviveRestartsOffered, GeneralSection, GENERAL_MANIFEST } from './GeneralSection'
import { POSTAL_SERVER_MANIFEST } from './PostalServerSwitch'
import { CogRoleContext } from '../settings-cog-part'
import { COG_ROLE_OFF, entriesForRole, type CogRole } from '../settings-role-filter'
import { searchPickPage } from '../searchManifest'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { PRODUCT_NAME } from '@/lib/brand'
import { K5_CLI_IS_DEFAULT, K5_CLI_LABEL, SHELL_SCRIPT_LABEL } from './K5CliBetaRow'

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
// Brand k5 has no command card (its "Add to PATH" row shows only when the
// command is missing), so no cli-version row or search entry.
const CLI_ROW: string[] = K5_CLI_IS_DEFAULT ? [] : ['general.cli-version']
const VERSION_ROWS = ['general.app-version', ...CLI_ROW, 'general.release-notes']
const UPDATE_SEARCH = [
  'general.app-version',
  'general.auto-update-checks',
  ...CLI_ROW,
  'general.release-notes',
  'general.restart-host',
  'general.update-host',
]
// Advanced's rows that are always drawn: the former Server tab's, and (0.47.6)
// the settings file and Reset all.
const ADVANCED_ROWS = ['general.daemon', 'general.agents-survive-restarts', 'general.clone-personal-computers', 'general.config-location']
// Rows that moved into Advanced in 0.47.6: search sends them there, and a
// Member finds none. Git shows on the first tab only while it needs action.
const MOVED_TO_ADVANCED = ['general.git-tools', 'general.config-location', 'general.reset-all']

const settle = async (): Promise<void> => {
  await act(async () => {
    await Promise.resolve()
  })
}

beforeEach(() => {
  routes.answers = {}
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
    for (const id of [...ADVANCED_ROWS, ...MOVED_TO_ADVANCED, 'general.k5-cli-beta', 'general.shell-script', 'general.postal']) expect(found, id).not.toContain(id)
    for (const id of UPDATE_SEARCH) expect(found, id).toContain(id)
  })

  it('a search hit for a row in Advanced opens that tab', async () => {
    for (const entry of [
      GENERAL_MANIFEST.find((e) => e.id === 'general.daemon')!,
      GENERAL_MANIFEST.find((e) => e.id === 'general.agents-survive-restarts')!,
      ...MOVED_TO_ADVANCED.map((id) => GENERAL_MANIFEST.find((e) => e.id === id)!),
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

  it.runIf(K5_CLI_IS_DEFAULT)('brand k5: Advanced has "Use the old k2 shell script" for the owner, inverted, with no Beta and no Early features card', async () => {
    routes.answers['k5-cli'] = { on: true, runs: 'binary', note: null }
    mount(as('owner'))
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await settle()
    const sw = await screen.findByRole('switch', { name: SHELL_SCRIPT_LABEL })
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(has('general.shell-script')).toBe(true)
    expect(has('general.k5-cli-beta')).toBe(false)
    expect(screen.queryByTestId('k5-cli-card')).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Early features' })).toBeNull()
    expect(screen.queryByRole('switch', { name: K5_CLI_LABEL })).toBeNull()
    expect(screen.getByTestId('shell-script-row').textContent).not.toMatch(/beta/i)
    // And the first tab has no command card or version.
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Server' })))
    await settle()
    expect(has('general.cli-version')).toBe(false)
    expect(has('general.cli-path')).toBe(false)
  })

  it.runIf(!K5_CLI_IS_DEFAULT)('brand k2: unchanged, the "New k5 command (Beta)" Early features card and the command card', async () => {
    routes.answers['k5-cli'] = { on: false, runs: 'script', note: null }
    mount(as('owner'))
    await settle()
    expect(has('general.cli-version')).toBe(true)
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await settle()
    const sw = await screen.findByRole('switch', { name: K5_CLI_LABEL })
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(screen.getByTestId('k5-cli-card').textContent).toContain('Early features')
    expect(screen.getByTestId('k5-cli-card').textContent).toContain('Off by default')
    expect(has('general.shell-script')).toBe(false)
    expect(screen.queryByRole('switch', { name: SHELL_SCRIPT_LABEL })).toBeNull()
  })

  // k2-ptyd runs on macOS and Linux only. The server says its OS (fs/info),
  // so a Windows server's Advanced has no switch that does nothing there.
  it('a Windows server shows no "Agents keep running through updates and restarts"', async () => {
    routes.answers['fs/info'] = { home: 'C:\\Users\\pat', separator: '\\', os: 'windows' }
    mount(as('owner'))
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await settle()
    expect(has('general.daemon')).toBe(true)
    expect(has('general.agents-survive-restarts')).toBe(false)
    expect(screen.queryByRole('switch', { name: 'Agents keep running through updates and restarts' })).toBeNull()
    cleanup()

    for (const os of ['macos', 'linux']) {
      routes.answers['fs/info'] = { home: '/home/pat', separator: '/', os }
      mount(as('owner'))
      act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
      await settle()
      expect(has('general.agents-survive-restarts'), os).toBe(true)
      cleanup()
    }
  })

  it('the switch shows once the server has said, unless it says Windows (an older server that cannot say keeps it)', () => {
    expect(agentsSurviveRestartsOffered('windows')).toBe(false)
    expect(agentsSurviveRestartsOffered('macos')).toBe(true)
    expect(agentsSurviveRestartsOffered('linux')).toBe(true)
    expect(agentsSurviveRestartsOffered(null)).toBe(true)
    // Not yet answered: nothing, so a Windows server never flashes it.
    expect(agentsSurviveRestartsOffered(undefined)).toBe(false)
  })

  // Switching servers in Settings keeps this page mounted: what Advanced
  // shows (the server's OS, the k5 switch) must be read again from the new
  // server, never kept from the old one.
  it('a live server switch reads the new server: its OS and its k5 switch', async () => {
    routes.answers['fs/info'] = { home: '/home/pat', separator: '/', os: 'linux' }
    routes.answers['k5-cli'] = { on: true, runs: 'binary', note: null }
    mount(as('owner'))
    act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
    await settle()
    expect(has('general.agents-survive-restarts')).toBe(true)
    const label = K5_CLI_IS_DEFAULT ? SHELL_SCRIPT_LABEL : K5_CLI_LABEL
    const before = K5_CLI_IS_DEFAULT ? 'false' : 'true'
    expect((await screen.findByRole('switch', { name: label })).getAttribute('aria-checked')).toBe(before)

    const remote: ConnectHost = {
      id: 'id-win',
      label: 'Win box',
      hostname: 'win.example.dev',
      port: 443,
      secure: true,
      username: 'sam',
      token: 'tok',
      remember: true,
      lastConnectedAt: null,
    }
    routes.answers['fs/info'] = { home: 'C:\\Users\\sam', separator: '\\', os: 'windows' }
    routes.answers['k5-cli'] = { on: false, runs: 'script', note: null }
    act(() => useConnectHostStore.setState({ activeHost: remote, hosts: [remote], serverVersion: '0.47.6', serverProtocol: 1 }))
    await settle()
    await settle()
    expect(has('general.agents-survive-restarts')).toBe(false)
    const after = K5_CLI_IS_DEFAULT ? 'true' : 'false'
    await waitFor(() => expect(screen.getByRole('switch', { name: label }).getAttribute('aria-checked')).toBe(after))
  })
})

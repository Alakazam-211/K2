// @vitest-environment jsdom
// Settings → General's order (0.47.6): most used first; rare or risky rows in
// Advanced, this computer's rare ones in Troubleshooting. Guards: the order
// of each tab's cards and rows; Troubleshooting and Versions hide when none
// of their rows shows; Git is on the first tab only while it needs action,
// and in Advanced (where its search result goes) always; Reset all is
// Advanced's last row and the Owner's alone.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const env = vi.hoisted(() => ({
  answers: {} as Record<string, unknown>,
  git: null as Record<string, unknown> | null,
  devTools: true,
  zen: true,
  web: false,
  cli: { installed: true, installedVersion: '0.47.6', bundledVersion: '0.47.6', updateAvailable: false } as Record<string, unknown>,
}))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'get_current_version') return '0.47.6'
    if (cmd === 'cli_install_status') return env.cli
    if (cmd === 'daemon_status') return { state: 'running', version: '0.47.6', uptime_secs: 3600, pid: 42, port: 7777 }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async (_scope: unknown, route: string) => (route in env.answers ? env.answers[route] : { owner: true, role: 'owner' })),
    daemonCliPost: vi.fn(async () => ({})),
  }
})
vi.mock('@/lib/daemon-settings', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-settings')>()
  return { ...actual, settingsGet: vi.fn(async () => ({})), settingsUpdate: vi.fn(async () => ({})) }
})
vi.mock('@/lib/git-tools', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/git-tools')>()
  return { ...actual, fetchGitTools: vi.fn(async () => (env.git ? actual.asGitToolsStatus(env.git) : Promise.reject(new Error('older server')))) }
})
vi.mock('@/web/features', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/web/features')>()
  const webFeatures = new Proxy(actual.webFeatures, {
    get: (t, k) => (k === 'appDevTools' ? env.devTools : (t as Record<string | symbol, unknown>)[k]),
  })
  return { ...actual, webFeatures }
})
vi.mock('@/lib/zen/zen-platform', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/zen/zen-platform')>()
  return { ...actual, zenAvailable: () => env.zen }
})
vi.mock('@/lib/is-web', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/is-web')>()
  return { ...actual, isWebClient: () => env.web }
})
vi.mock('./useNotifyPrefs', () => ({ threadPushAvailable: () => false }))

import { GeneralSection, GENERAL_MANIFEST } from './GeneralSection'
import { searchPickPage } from '../searchManifest'
import { CogRoleContext } from '../settings-cog-part'
import type { CogRole } from '../settings-role-filter'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'
import { PRODUCT_NAME } from '@/lib/brand'
import { K5_CLI_IS_DEFAULT } from './K5CliBetaRow'

const as = (role: 'member' | 'admin' | 'owner'): CogRole => ({ on: true, role, settled: true })

function mount(role: 'member' | 'admin' | 'owner' = 'owner'): void {
  render(
    <CogRoleContext.Provider value={as(role)}>
      <GeneralSection />
    </CogRoleContext.Provider>,
  )
}
const settle = async (): Promise<void> => {
  for (let i = 0; i < 3; i++) {
    await act(async () => {
      await Promise.resolve()
    })
  }
}
const openAdvanced = async (): Promise<void> => {
  act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
  await settle()
}
/** The visible cards' headings, top to bottom (a hidden group isn't read). */
const headings = (): string[] => screen.getAllByRole('heading', { level: 3 }).map((h) => h.textContent ?? '')
/** The rows on the page, top to bottom. */
const rows = (): string[] =>
  [...document.querySelectorAll<HTMLElement>('[data-settings-id^="general."]')].filter((e) => !e.closest('[hidden]')).map((e) => e.dataset.settingsId ?? '')
/** `ids` appear in this order (each present). */
function inOrder(ids: string[]): void {
  const all = rows()
  const at = ids.map((id) => all.indexOf(id))
  ids.forEach((id, i) => expect(at[i], `${id} in ${all.join(', ')}`).toBeGreaterThanOrEqual(0))
  expect(at).toEqual([...at].sort((a, b) => a - b))
}
const has = (id: string): boolean => rows().includes(id)
const shown = (testId: string): boolean => {
  const el = screen.queryByTestId(testId)
  return !!el && !el.hidden
}

const GIT_READY = { os: 'macos', state: 'ready', needs: null, gitPath: '/usr/bin/git', gitVersion: 'git 2.47.1', gitError: null, canInstall: false, installStartedAt: null }
const GIT_MISSING = { ...GIT_READY, state: 'not_installed', needs: 'apple_clt', gitPath: null, gitVersion: null, canInstall: true }
const CHANNEL = { channel: 'stable', beta: false, set: false, default: false, available: true, appliesHere: true }

beforeEach(() => {
  env.answers = {}
  env.git = GIT_READY
  env.devTools = true
  env.zen = true
  env.web = false
  env.cli = { installed: true, installedVersion: '0.47.6', bundledVersion: '0.47.6', updateAvailable: false }
  useSettingsStore.setState({ generalSubTab: null })
  useConnectHostStore.setState({ activeHost: 'local' })
})
afterEach(() => cleanup())

describe('Settings → General order (0.47.6)', () => {
  it('Server tab: the app card, Text, This computer, You, Send feedback, then Troubleshooting', async () => {
    mount()
    await settle()
    expect(headings()).toEqual([PRODUCT_NAME, 'Text', 'This computer', 'You', 'Send feedback', 'Troubleshooting'])
    const cli = K5_CLI_IS_DEFAULT ? [] : ['general.cli-version']
    inOrder(['general.app-version', 'general.release-notes', 'general.auto-update-checks', ...cli, 'general.font-family'])
    inOrder(['general.start-page', 'general.hover-tips', 'general.link-copy-button', 'general.owner-timezone'])
    inOrder(['general.devtools', 'general.home-server-bar'])
    // Nothing rare or risky on the first tab.
    for (const id of ['general.config-location', 'general.reset-all', 'general.daemon', 'general.git-tools']) expect(has(id), id).toBe(false)
  })

  it('Advanced tab: the server card, Versions, Permissions, then Saved settings last', async () => {
    env.answers['daemon/update/channel'] = CHANNEL
    env.answers['k5-cli'] = { on: K5_CLI_IS_DEFAULT, runs: 'script', note: null }
    mount()
    await settle()
    await openAdvanced()
    await waitFor(() => expect(headings()).toContain('Versions'))
    if (!K5_CLI_IS_DEFAULT) await waitFor(() => expect(headings()).toContain('Early features'))
    const h = headings()
    const order = [`${PRODUCT_NAME} server`, 'Versions', 'Permissions', 'Saved settings']
    expect(order.map((t) => h.indexOf(t))).toEqual(order.map((t) => h.indexOf(t)).sort((a, b) => a - b))
    expect(h[h.length - 1]).toBe('Saved settings')
    if (!K5_CLI_IS_DEFAULT) expect(h.indexOf('Early features')).toBe(h.length - 2)
    inOrder(['general.daemon', 'general.agents-survive-restarts', 'general.keep-daemon-on-quit', 'general.git-tools', 'general.clone-personal-computers'])
  })

  it('Reset all is the last row of Advanced, and the Owner\'s alone', async () => {
    mount('owner')
    await settle()
    await openAdvanced()
    const all = rows()
    expect(all[all.length - 1]).toBe('general.reset-all')
    expect(all[all.length - 2]).toBe('general.config-location')
    cleanup()
    mount('admin')
    await settle()
    await openAdvanced()
    expect(has('general.config-location')).toBe(true)
    expect(has('general.reset-all')).toBe(false)
  })

  it('Git is in the app card only while it needs action; Advanced has it in every state', async () => {
    env.git = GIT_MISSING
    mount()
    await waitFor(() => expect(has('general.git-tools')).toBe(true))
    inOrder(['general.app-version', 'general.release-notes', 'general.git-tools', 'general.font-family'])
    expect(screen.getByTestId('general-app-card').contains(document.querySelector('[data-settings-id="general.git-tools"]'))).toBe(true)
    await openAdvanced()
    await waitFor(() => expect(has('general.git-tools')).toBe(true))
    expect(screen.getByTestId('general-server-card').contains(document.querySelector('[data-settings-id="general.git-tools"]'))).toBe(true)
    cleanup()

    env.git = { ...GIT_MISSING, state: 'installing' }
    mount()
    await waitFor(() => expect(has('general.git-tools')).toBe(true))
    cleanup()

    env.git = GIT_READY
    mount()
    await settle()
    expect(has('general.git-tools')).toBe(false)
    await openAdvanced()
    await waitFor(() => expect(has('general.git-tools')).toBe(true))
    expect(screen.getByTestId('general-server-card').contains(document.querySelector('[data-settings-id="general.git-tools"]'))).toBe(true)
  })

  // A search result opens its tab and scrolls to its row: the row must be
  // there, whatever git's state, or the pick lands on nothing.
  it('a search for Git opens a tab that has the Git row, in every state of git', async () => {
    const entry = GENERAL_MANIFEST.find((e) => e.id === 'general.git-tools')!
    for (const git of [GIT_READY, GIT_MISSING, { ...GIT_MISSING, state: 'installing' }, { ...GIT_READY, state: 'git_broken', needs: 'fix_git', gitError: 'bad' }]) {
      env.git = git
      useSettingsStore.setState({ generalSubTab: searchPickPage(entry).generalSubTab ?? null })
      mount('admin')
      await settle()
      await waitFor(() => expect(has('general.git-tools'), git.state).toBe(true))
      cleanup()
    }
  })

  it('Troubleshooting hides when none of its rows shows', async () => {
    mount()
    await settle()
    expect(shown('general-troubleshooting')).toBe(true)
    cleanup()
    // The hosted web client: no inspector, no top bar switch, no macOS underlay.
    env.devTools = false
    env.zen = false
    mount()
    await settle()
    await waitFor(() => expect(shown('general-troubleshooting')).toBe(false))
    expect(headings()).not.toContain('Troubleshooting')
  })

  it('Versions hides when none of its rows shows', async () => {
    // No beta channel (or an older server) and no shell-script switch for this login.
    // (k5-cli's answer here is a whoami, not a switch: the row draws nothing.)
    env.answers['daemon/update/channel'] = { ...CHANNEL, available: false }
    mount('admin')
    await settle()
    await openAdvanced()
    await waitFor(() => expect(shown('general-versions')).toBe(false))
    expect(headings()).not.toContain('Versions')
    cleanup()
    env.answers['daemon/update/channel'] = CHANNEL
    mount('admin')
    await settle()
    await openAdvanced()
    await waitFor(() => expect(shown('general-versions')).toBe(true))
  })

  it.runIf(K5_CLI_IS_DEFAULT)('brand k5: Versions hides when the shell-script switch is fixed and there is no beta channel', async () => {
    env.answers['k5-cli'] = { on: true, runs: 'binary', note: null, fixed: true }
    env.answers['daemon/update/channel'] = { ...CHANNEL, available: false }
    mount('owner')
    await settle()
    await openAdvanced()
    await waitFor(() => expect(shown('general-versions')).toBe(false))
    expect(has('general.shell-script')).toBe(false)
    cleanup()
    env.answers['daemon/update/channel'] = CHANNEL
    mount('owner')
    await settle()
    await openAdvanced()
    await waitFor(() => expect(shown('general-versions')).toBe(true))
    expect(has('general.shell-script')).toBe(false)
  })

  it.runIf(K5_CLI_IS_DEFAULT)('brand k5, web client: no "Add to PATH" row, and Troubleshooting hides', async () => {
    const missing = { installed: true, path: { userBin: '/home/pat/.local/bin', shell: 'zsh', startupFile: '/home/pat/.zshrc', newTerminalsFindIt: false } }
    env.cli = missing
    mount()
    await waitFor(() => expect(has('general.cli-path')).toBe(true))
    inOrder(['general.auto-update-checks', 'general.cli-path'])
    cleanup()
    env.web = true
    env.devTools = false
    env.zen = false
    mount()
    await settle()
    expect(has('general.cli-path')).toBe(false)
    await waitFor(() => expect(shown('general-troubleshooting')).toBe(false))
    expect(headings()[0]).toBe(PRODUCT_NAME)
  })
})

// @vitest-environment jsdom
// Settings → General inside the cog, for your role on the picked server (the
// Settings split): the Advanced tab is an Admin's and Reset all (in it,
// last, since 0.47.6) the Owner's. Without the cog's role (its own tests, the
// profile panel), both show.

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

import { GeneralSection } from './GeneralSection'
import { CogRoleContext } from '../settings-cog-part'
import { COG_ROLE_OFF, type CogRole } from '../settings-role-filter'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'

const as = (role: 'member' | 'admin' | 'owner'): CogRole => ({ on: true, role, settled: true })

function mount(cog: CogRole | null): void {
  const page = <GeneralSection />
  render(cog ? <CogRoleContext.Provider value={cog}>{page}</CogRoleContext.Provider> : page)
}

const tabs = (): string[] => screen.getAllByRole('tab').map((t) => t.textContent ?? '')
const has = (id: string): boolean => document.querySelector(`[data-settings-id="${id}"]`) !== null
const openAdvanced = (): void => {
  act(() => void fireEvent.click(screen.getByRole('tab', { name: 'Advanced' })))
}

beforeEach(() => {
  useSettingsStore.setState({ generalSubTab: null })
  useConnectHostStore.setState({ activeHost: 'local' })
})
afterEach(() => cleanup())

describe('Settings → General in the cog, by role', () => {
  it('without the cog, or with the switch off, both tabs and Reset all show (as today)', () => {
    for (const cog of [null, COG_ROLE_OFF]) {
      mount(cog)
      expect(tabs()).toEqual(['Server', 'Advanced'])
      expect(has('general.reset-all')).toBe(false)
      openAdvanced()
      expect(has('general.reset-all')).toBe(true)
      cleanup()
    }
  })

  it('a Member sees no Advanced tab, so no Saved settings; a link to the Advanced tab stays on the first', async () => {
    mount(as('member'))
    expect(tabs()).toEqual(['Server'])
    expect(has('general.reset-all')).toBe(false)
    expect(has('general.config-location')).toBe(false)
    cleanup()
    useSettingsStore.setState({ generalSubTab: 'server' })
    mount(as('member'))
    await act(async () => {
      await Promise.resolve()
    })
    expect(has('general.daemon')).toBe(false)
    expect(has('general.config-location')).toBe(false)
    expect(has('general.start-page')).toBe(true)
  })

  it('an Admin sees the Advanced tab but not Reset all; an Owner sees both', async () => {
    mount(as('admin'))
    expect(tabs()).toEqual(['Server', 'Advanced'])
    openAdvanced()
    expect(has('general.config-location')).toBe(true)
    expect(has('general.reset-all')).toBe(false)
    cleanup()
    mount(as('owner'))
    expect(tabs()).toEqual(['Server', 'Advanced'])
    openAdvanced()
    expect(has('general.reset-all')).toBe(true)
    cleanup()
    useSettingsStore.setState({ generalSubTab: 'server' })
    mount(as('admin'))
    await act(async () => {
      await Promise.resolve()
    })
    expect(has('general.daemon')).toBe(true)
  })
})

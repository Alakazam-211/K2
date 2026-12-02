// @vitest-environment jsdom
// "Keep server running when the window is closed" (`keepDaemonOnQuit`) with
// the Settings split's switch on: the profile panel's Background page and the
// cog's General → Advanced tab (this computer's window only) both read and
// write this computer's own server through the same settings routes, never
// the window's server. Off, the cog's row is as before. The web client, with
// no server of its own, has no Background page.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const io = vi.hoisted(() => ({ gets: [] as Array<[unknown, string]>, posts: [] as Array<[unknown, string, unknown]> }))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'get_current_version') return '0.46.20'
    if (cmd === 'daemon_status') return { state: 'running', version: '0.46.20', uptime_secs: 60, pid: 42, port: 7777 }
    return null
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...actual,
    daemonCliGet: vi.fn(async (scope: unknown, route: string) => {
      io.gets.push([scope, route])
      if (route === 'settings/get') return { keepDaemonOnQuit: true }
      return { owner: true, role: 'owner' }
    }),
    daemonCliPost: vi.fn(async (scope: unknown, route: string, body: unknown) => {
      io.posts.push([scope, route, body])
      return {}
    }),
  }
})
vi.mock('@/lib/daemon-settings', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/daemon-settings')>()
  return { ...actual, settingsGet: vi.fn(async () => ({ keepDaemonOnQuit: true })), settingsUpdate: vi.fn(async () => ({})) }
})
vi.mock('@/lib/git-tools', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/lib/git-tools')>()
  return { ...actual, fetchGitTools: vi.fn(async () => Promise.reject(new Error('older server'))) }
})
vi.mock('./useNotifyPrefs', () => ({ threadPushAvailable: () => false }))

import { settingsUpdate } from '@/lib/daemon-settings'
import { scopeForHost } from '@/kessel/server-scope'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { webFeatures } from '@/web/features'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { PROFILE_PANEL_FLAG } from '../ProfilePanel/profile-panel-flag'
import { profilePanelPages } from '../ProfilePanel/profile-panel-pages'
import { panelTargetFor } from '../settings-open-router'
import BackgroundPage, { BACKGROUND_HINT } from '../ProfilePanel/pages/BackgroundPage'
import { GeneralSection } from './GeneralSection'
import { keepRunningInCog } from './keep-running'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const LABEL = 'Keep server running when the window is closed'
const REMOTE = { id: 'h1', label: 'alpha', hostname: 'alpha.example.com', port: 443, secure: true, username: 'a', token: 't', remember: true, lastConnectedAt: null } as ConnectHost

const settingsWrites = () => io.posts.filter(([, route]) => route === 'settings/update')
const keepRow = () => document.querySelector('[data-settings-id="general.keep-daemon-on-quit"]')

async function flip(): Promise<void> {
  await act(async () => {
    fireEvent.click(screen.getByRole('switch', { name: LABEL }))
  })
}

async function cogServerTab(): Promise<void> {
  render(<GeneralSection />)
  await act(async () => {
    fireEvent.click(screen.getByRole('tab', { name: 'Advanced' }))
  })
}

beforeEach(() => {
  io.gets = []
  io.posts = []
  vi.mocked(settingsUpdate).mockClear()
  useSettingsStore.setState({ generalSubTab: null })
  useConnectHostStore.setState({ activeHost: 'local' })
})
// The switch is on by default: each test starts with it off (a stored '0'),
// as these were written, and turns it on itself.
beforeEach(() => {
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
})

afterEach(() => {
  cleanup()
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
  useConnectHostStore.setState({ activeHost: 'local' })
})

describe('the Background page (switch on)', () => {
  it("from another server's window: reads and writes this computer's own server, never the window's", async () => {
    setLocalFlag(PROFILE_PANEL_FLAG, true, true)
    useConnectHostStore.setState({ activeHost: REMOTE })
    render(<BackgroundPage />)
    expect(screen.getByText(BACKGROUND_HINT)).toBeTruthy()
    await waitFor(() => expect(io.gets.some(([s, r]) => r === 'settings/get' && s === scopeForHost('local'))).toBe(true))
    await flip()
    await waitFor(() => expect(keepRow()?.querySelector('[data-save-note]')?.textContent).toBe('Saved'))
    expect(settingsWrites()).toEqual([[scopeForHost('local'), 'settings/update', { keepDaemonOnQuit: false }]])
    expect(io.gets.filter(([, r]) => r === 'settings/get').every(([s]) => s === scopeForHost('local'))).toBe(true)
    expect(settingsUpdate).not.toHaveBeenCalled()
  })

  it('is a This Device page, and a search for the row opens it', () => {
    expect(profilePanelPages().find((p) => p.id === 'background')?.group).toBe('device')
    expect(panelTargetFor('general', 'general.keep-daemon-on-quit')).toEqual({ pageId: 'background', rowId: 'general.keep-daemon-on-quit' })
    expect(panelTargetFor('general')).toBeNull()
  })

  it('the web client, with no server of its own, has no Background page and its cog row is as before', () => {
    const features = webFeatures as { localDaemon: boolean }
    const was = features.localDaemon
    features.localDaemon = false
    try {
      expect(profilePanelPages().some((p) => p.id === 'background')).toBe(false)
      expect(keepRunningInCog(true, false)).toBe(true)
    } finally {
      features.localDaemon = was
    }
    expect(profilePanelPages().some((p) => p.id === 'background')).toBe(true)
  })
})

describe("the cog's General → Advanced tab", () => {
  it("switch on, this computer's window: the row is there and writes this computer's server", async () => {
    setLocalFlag(PROFILE_PANEL_FLAG, true, true)
    await cogServerTab()
    expect(keepRow()).not.toBeNull()
    await flip()
    await waitFor(() => expect(settingsWrites()).toHaveLength(1))
    expect(settingsWrites()[0]).toEqual([scopeForHost('local'), 'settings/update', { keepDaemonOnQuit: false }])
    expect(settingsUpdate).not.toHaveBeenCalled()
  })

  it("switch on, another server's window: the row is absent", async () => {
    setLocalFlag(PROFILE_PANEL_FLAG, true, true)
    useConnectHostStore.setState({ activeHost: REMOTE })
    await cogServerTab()
    expect(screen.getByText('Agents keep running through updates and restarts')).toBeTruthy()
    expect(keepRow()).toBeNull()
    expect(screen.queryByRole('switch', { name: LABEL })).toBeNull()
  })

  it("switch off: as before, on any window, written to the window's server", async () => {
    useConnectHostStore.setState({ activeHost: REMOTE })
    await cogServerTab()
    expect(keepRow()).not.toBeNull()
    await flip()
    await waitFor(() => expect(settingsUpdate).toHaveBeenCalledWith({ keepDaemonOnQuit: false }))
    expect(settingsWrites()).toEqual([])
  })
})

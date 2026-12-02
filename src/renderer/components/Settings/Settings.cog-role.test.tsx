// @vitest-environment jsdom
//
// The Settings cog for your role on the picked server (the Settings split,
// switch `k2.settings.profilePanel`), through the real Settings router: the
// nav and search hide what's above your role, a Member gets the foot line,
// the title names the picked server, and a hidden page falls back to the
// first one you can see. With the switch off, the nav is today's for every
// role. The role read (useActiveHostRole) and the daemon are faked.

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
const who = vi.hoisted(() => ({ state: { kind: 'checking' } as { kind: string; role?: string }, mounts: 0 }))
vi.mock('./sections/useActiveHostRole', () => ({
  useActiveHostRole: () => {
    who.mounts += 1
    return { role: who.state, recheck: vi.fn() }
  },
}))
// General is the fallback page; its own tests cover it. Here it is a stub,
// so a remote window's General needs nothing from the server.
vi.mock('./sections/GeneralSection', async (importOriginal) => {
  const { createElement } = await import('react')
  return {
    ...(await importOriginal<typeof import('./sections/GeneralSection')>()),
    GeneralSection: () => createElement('div', { 'data-testid': 'general-stub' }),
  }
})

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { useSettingsStore, type SettingsSection } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'
import { setLocalFlag } from '@/lib/editor/local-flag'
import Settings from './Settings'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'
import { resetCogRoleRead } from './settings-cog-role'
import { COG_FOOT_LINE } from './settings-role-filter'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const REMOTE = { id: 'studio', label: 'studio.example', hostname: 'studio.example', port: 443, secure: true, token: 't', remember: false }

/** Hidden from a Member (the audit's list, as nav pages). */
const MEMBER_HIDDEN: SettingsSection[] = [
  'k2-access',
  'people',
  'user-templates',
  'api-tokens',
  'permission-cards',
  'remote-desktop',
  'k2-connect',
  'domains',
  'token-usage',
  'access-audit',
  'email-hosting',
  'email-notifications',
  'org-chart',
  'local-grokbots',
  'app-approvals',
]
const MEMBER_SHOWN: SettingsSection[] = [
  'general',
  'getting-started',
  'projects',
  'project-groups',
  'tickets',
  'vault',
  'llm-tokens',
  'agents',
  'terminal',
  'wake-scheduler',
  'jobs',
  'timer',
  'compliance',
  'email-reader-log',
  'email-link',
  'data',
  'sew',
  'skin-access',
  // Back in the cog whole (their own switches are everyone's).
  'multiplayer',
  'compute',
  'connections',
]

function navIds(): string[] {
  return [...document.querySelectorAll<HTMLElement>('[data-settings-nav]')].map((el) => el.dataset.settingsNav ?? '')
}

async function open(
  section: SettingsSection,
  opts: { on: boolean; host: 'local' | typeof REMOTE; role?: 'member' | 'admin' | 'owner' },
): Promise<void> {
  // The switch is on by default, so off is stored as '0'.
  setLocalFlag(PROFILE_PANEL_FLAG, opts.on, true)
  who.state = opts.role ? { kind: 'known', role: opts.role } : { kind: 'checking' }
  useConnectHostStore.setState({ activeHost: opts.host as never })
  useSettingsStore.setState({ settingsOpen: true, activeSection: section })
  render(<Settings />)
  await act(async () => {
    await Promise.resolve()
  })
}

async function searchLabels(query: string): Promise<string[]> {
  fireEvent.keyDown(window, { key: 'f', metaKey: true })
  const box = screen.getByPlaceholderText(/Search settings/) as HTMLInputElement
  fireEvent.change(box, { target: { value: query } })
  return [...document.querySelectorAll<HTMLElement>('[data-result-index] .font-medium')].map((el) => el.textContent ?? '')
}

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn()
  who.mounts = 0
  resetCogRoleRead()
})
afterEach(() => {
  cleanup()
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
  resetCogRoleRead()
  useConnectHostStore.setState({ activeHost: 'local' })
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
})

describe('the Settings cog for your role (switch on)', () => {
  it("a Member's nav lacks every hidden page and ends with the foot line", async () => {
    await open('timer', { on: true, host: REMOTE, role: 'member' })
    const ids = navIds()
    for (const id of MEMBER_HIDDEN) expect(ids, id).not.toContain(id)
    for (const id of MEMBER_SHOWN) expect(ids, id).toContain(id)
    // 3rd Party Bots has nothing left for a Member, so its title goes too.
    expect(screen.queryByText('3rd Party Bots')).toBeNull()
    expect(screen.getByTestId('settings-cog-foot').textContent).toBe(COG_FOOT_LINE)
  })

  it("an Admin's nav has the admin pages, not the owner's, and no foot line", async () => {
    await open('timer', { on: true, host: REMOTE, role: 'admin' })
    const ids = navIds()
    for (const id of ['k2-access', 'people', 'k2-connect', 'domains', 'token-usage', 'email-hosting', 'multiplayer', 'app-approvals'] as const) {
      expect(ids, id).toContain(id)
    }
    expect(ids).not.toContain('api-tokens')
    expect(ids).not.toContain('access-audit')
    expect(screen.queryByTestId('settings-cog-foot')).toBeNull()
  })

  it("this computer's own server is the owner's: every page, Owner-only ones too", async () => {
    await open('timer', { on: true, host: 'local' })
    const ids = navIds()
    for (const id of ['api-tokens', 'access-audit', 'k2-access', ...MEMBER_SHOWN]) expect(ids, id).toContain(id)
    expect(screen.queryByTestId('settings-cog-foot')).toBeNull()
  })

  it('a role not read yet shows the Member pages, without the foot line', async () => {
    await open('timer', { on: true, host: REMOTE })
    const ids = navIds()
    expect(ids).toContain('timer')
    expect(ids).not.toContain('k2-access')
    expect(screen.queryByTestId('settings-cog-foot')).toBeNull()
  })

  it('search follows the same rules', async () => {
    await open('timer', { on: true, host: REMOTE, role: 'member' })
    expect(await searchLabels('API Keys')).not.toContain('API Keys')
    expect(await searchLabels('Reset all settings')).not.toContain('Reset all settings')
    cleanup()
    await open('timer', { on: true, host: REMOTE, role: 'admin' })
    expect(await searchLabels('API Keys')).not.toContain('API Keys')
    expect(await searchLabels('Restart connected server')).toContain('Restart connected server')
    cleanup()
    await open('timer', { on: true, host: 'local' })
    expect(await searchLabels('API Keys')).toContain('API Keys')
    expect(await searchLabels('Reset all settings')).toContain('Reset all settings')
  })

  it("the title shows the picked server's name and its picker icon", async () => {
    await open('timer', { on: true, host: REMOTE, role: 'member' })
    const title = screen.getByTestId('settings-cog-title')
    expect(screen.getByTestId('settings-cog-title-name').textContent).toBe(`Settings for ${REMOTE.label}`)
    expect(title.querySelector('[data-testid="server-status-icon"]')).not.toBeNull()
    cleanup()
    await open('timer', { on: true, host: 'local' })
    expect(screen.getByTestId('settings-cog-title-name').textContent).toBe('Settings for This computer')
  })

  it("a page hidden for your role (a deep link) falls back to the first one you can see", async () => {
    await open('api-tokens', { on: true, host: REMOTE, role: 'member' })
    // General, a page every role sees (Your profile heads the nav above it).
    await waitFor(() => expect(useSettingsStore.getState().activeSection).toBe('general'))
    expect(navIds()).toContain('general')
    expect(navIds()).not.toContain('api-tokens')
  })

  it("an Admin's deep link isn't dropped while the role is still being read", async () => {
    await open('k2-access', { on: true, host: REMOTE })
    expect(useSettingsStore.getState().activeSection).toBe('k2-access')
  })
})

describe('the Settings cog with the switch off', () => {
  it('the nav is the full list for every role, with the plain title, no foot line and no role read', async () => {
    const lists: string[][] = []
    for (const role of ['member', 'admin', 'owner'] as const) {
      await open('timer', { on: false, host: REMOTE, role })
      lists.push(navIds())
      expect(screen.queryByTestId('settings-cog-foot')).toBeNull()
      expect(screen.queryByTestId('settings-cog-title')).toBeNull()
      expect(document.querySelector('[data-settings-shell] .uppercase.tracking-wider')?.textContent?.trim()).toBe('Settings')
      cleanup()
    }
    expect(who.mounts).toBe(0)
    for (const ids of lists) {
      expect(ids).toEqual(lists[0])
      for (const id of [...MEMBER_HIDDEN.filter((i) => i !== 'remote-desktop' && i !== 'local-grokbots'), 'api-tokens']) {
        expect(ids, id).toContain(id)
      }
    }
    await open('api-tokens', { on: false, host: REMOTE, role: 'member' })
    expect(useSettingsStore.getState().activeSection).toBe('api-tokens')
    expect(await searchLabels('API Keys')).toContain('API Keys')
  })
})

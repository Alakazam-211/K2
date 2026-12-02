// @vitest-environment jsdom
//
// Your profile (the Settings split, behind the local switch
// `k2.settings.profilePanel`): the profile modal's rows as a page, the
// profile panel's Profile page: the header, picture, colour, names, Your
// account (owner key), password, recent sign-ins (Owner only), then your
// phones. The cog has no such page: a cog left there moves on, to the
// panel's Profile with the switch on, else to General.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ profile: null as unknown, fail: null as string | null, loads: 0 }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    throw new Error(`unexpected route ${route}`)
  }),
  daemonCliPost: vi.fn(async () => {
    throw new Error('unexpected POST')
  }),
}))
vi.mock('@/components/TopBar/admin-profile-api', async (orig) => ({
  ...(await orig<typeof import('@/components/TopBar/admin-profile-api')>()),
  loadAdminProfile: vi.fn(async () => {
    h.loads += 1
    if (h.fail) throw new Error(h.fail)
    return h.profile
  }),
}))
vi.mock('@/components/Presence/PersonNameFields', async (orig) => ({
  ...(await orig<typeof import('@/components/Presence/PersonNameFields')>()),
  usePersonName: () => ({
    state: { kind: 'ok', view: { firstName: 'Sam', lastName: 'Lee' } },
    busy: false,
    writeError: null,
    save: async () => {},
  }),
}))
// The rows' own controls are the modal's (tested with it); here they stand in.
vi.mock('@/components/Presence/PersonColorPicker', async (orig) => ({
  ...(await orig<typeof import('@/components/Presence/PersonColorPicker')>()),
  PersonColorPicker: () => <div data-testid="color-picker-stub" />,
}))
vi.mock('@/components/Presence/PersonPictureControl', () => ({
  PersonPictureControl: () => <div data-testid="picture-stub" />,
}))
vi.mock('@/components/Presence/PresenceChip', () => ({
  PresenceChip: () => <span data-presence-chip="" />,
}))
vi.mock('@/lib/person-pictures', async (orig) => ({
  ...(await orig<typeof import('@/lib/person-pictures')>()),
  usePersonPicture: () => null,
}))
vi.mock('@/components/Settings/shared/PhonePairing', () => ({
  PhonePairing: ({ mode }: { mode: string }) => <div data-testid="phone-pairing-stub" data-mode={mode} />,
}))
vi.mock('@/kessel/server-scope', async (orig) => {
  const real = await orig<typeof import('@/kessel/server-scope')>()
  const scope = { id: 'primary', hostKey: 'local', label: 'This computer', isRemote: false, connectHost: () => null }
  return { ...real, primaryScope: () => scope }
})

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import { YourProfilePage, YourProfileSection } from './YourProfileSection'
import { PROFILE_PANEL_FLAG } from '../ProfilePanel/profile-panel-flag'
import { registerPanelHost, type PanelOpenRequest } from '../ProfilePanel/panel-open'
import { useSettingsStore } from '@/stores/settings'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const USERS = [
  { username: 'rosson-phone', createdAt: '2026-08-01T12:00:00Z', role: 'admin', disabled: false },
  { username: 'sam', createdAt: '2026-09-02T12:00:00Z', role: 'member', disabled: false },
]
const SIGN_INS = [
  { ts: '2026-10-13T09:00:00Z', event: 'login', user: 'rosson-phone', outcome: 'ok', ingress: 'lan', ip: '192.168.1.7' },
]

/** The owner key on this computer, with an account picked. */
const OWNER_KEY = {
  ownerToken: true,
  username: null,
  role: 'owner',
  linked: { kind: 'ok', value: ['rosson-phone'] },
  accounts: { kind: 'ok', value: [USERS[0]] },
  signIns: { kind: 'ok', value: SIGN_INS },
  publicUrl: null,
  allUsers: { kind: 'ok', value: USERS },
  audit: { kind: 'ok', value: SIGN_INS },
}

/** A Connect login whose role here is Owner. */
const OWNER_LOGIN = {
  ownerToken: false,
  username: 'rosson-phone',
  role: 'owner',
  linked: { kind: 'role', needs: 'the owner' },
  accounts: { kind: 'ok', value: [USERS[0]] },
  signIns: { kind: 'ok', value: SIGN_INS },
  publicUrl: null,
  allUsers: { kind: 'ok', value: USERS },
  audit: { kind: 'role', needs: 'the owner' },
}

const MEMBER = {
  ownerToken: false,
  username: 'sam',
  role: 'member',
  linked: { kind: 'role', needs: 'an admin' },
  accounts: { kind: 'ok', value: [USERS[1]] },
  signIns: { kind: 'ok', value: [] },
  publicUrl: null,
  allUsers: { kind: 'role', needs: 'an admin' },
  audit: { kind: 'role', needs: 'the owner' },
}

const q = (id: string): HTMLElement | null => document.querySelector(`[data-testid="${id}"]`)

/** The page's rows in document order, by their test ids. */
function rowOrder(): string[] {
  const ids = [
    'admin-profile-header',
    'admin-profile-picture',
    'admin-profile-color',
    'admin-profile-first-name',
    'admin-profile-last-name',
    'admin-profile-your-account',
    'admin-profile-password',
    'admin-profile-security',
    'admin-profile-phones',
  ]
  const shown = ids.map((id) => q(id)).filter((el): el is HTMLElement => el !== null)
  shown.sort((a, b) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))
  return shown.map((el) => el.getAttribute('data-testid') as string)
}

beforeEach(() => {
  window.localStorage.clear()
  h.profile = OWNER_KEY
  h.fail = null
  h.loads = 0
  useSettingsStore.setState({ settingsOpen: true, activeSection: 'your-profile' })
})

afterEach(() => {
  cleanup()
})

describe('Your profile, the page', () => {
  it('the owner key: every row, top to bottom, with recent sign-ins above the phones', async () => {
    render(<YourProfilePage />)
    expect(screen.getByRole('heading', { name: 'Your profile' })).not.toBeNull()
    await screen.findByTestId('your-profile-card')
    expect(q('admin-profile-name')?.textContent).toBe('Sam Lee')
    expect(q('admin-profile-role')?.textContent).toBe('Admin')
    expect(rowOrder()).toEqual([
      'admin-profile-header',
      'admin-profile-picture',
      'admin-profile-color',
      'admin-profile-first-name',
      'admin-profile-last-name',
      'admin-profile-your-account',
      'admin-profile-password',
      'admin-profile-security',
      'admin-profile-phones',
    ])
    // Your own phones, as in the modal.
    expect(q('phone-pairing-stub')?.getAttribute('data-mode')).toBe('mine')
    // A page, not a dialog: no close button.
    expect(q('admin-profile-close')).toBeNull()
    expect(h.loads).toBe(1)
  })

  it('an Owner sees recent sign-ins (behind Security, as in the modal)', async () => {
    h.profile = OWNER_LOGIN
    render(<YourProfilePage />)
    await screen.findByTestId('your-profile-card')
    const toggle = screen.getByTestId('admin-profile-security-toggle')
    act(() => void fireEvent.click(toggle))
    expect(q('admin-profile-sign-ins')?.textContent).toContain('Recent sign-ins')
    expect(document.querySelectorAll('[data-testid="admin-profile-sign-in"]').length).toBe(1)
    // A Connect login has no owner-key row.
    expect(q('admin-profile-your-account')).toBeNull()
  })

  it('a Member sees their own rows and phones, and no recent sign-ins or Your account', async () => {
    h.profile = MEMBER
    render(<YourProfilePage />)
    await screen.findByTestId('your-profile-card')
    expect(q('admin-profile-role')?.textContent).toBe('Member')
    expect(rowOrder()).toEqual([
      'admin-profile-header',
      'admin-profile-picture',
      'admin-profile-color',
      'admin-profile-first-name',
      'admin-profile-last-name',
      'admin-profile-phones',
    ])
    expect(q('admin-profile-security')).toBeNull()
    expect(q('admin-profile-sign-ins')).toBeNull()
    expect(q('admin-profile-your-account')).toBeNull()
  })

  it('a failed read says so, with the server’s reason', async () => {
    h.fail = 'whoami refused'
    render(<YourProfilePage />)
    const err = await screen.findByTestId('your-profile-error')
    expect(err.textContent).toContain('Couldn’t read who you are on This computer')
    expect(err.textContent).toContain('whoami refused')
  })
})

describe('the cog left at Your profile', () => {
  let unhost: (() => void) | null = null
  afterEach(() => {
    unhost?.()
    unhost = null
  })

  it('switch off: shows nothing, reads nothing, and lands on General', () => {
    // The switch is on by default; off is a stored '0'.
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    render(<YourProfileSection />)
    expect(q('your-profile')).toBeNull()
    expect(h.loads).toBe(0)
    expect(useSettingsStore.getState().activeSection).toBe('general')
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
  })

  it('switch on: the panel opens on Profile and the cog closes, on General for next time', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    const opened: PanelOpenRequest[] = []
    unhost = registerPanelHost({ isOpen: () => false, isShown: () => true, open: (r) => void opened.push(r) })
    render(<YourProfileSection />)
    expect(q('your-profile')).toBeNull()
    expect(h.loads).toBe(0)
    expect(opened.map((r) => r.pageId)).toEqual(['profile'])
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
    expect(useSettingsStore.getState().activeSection).toBe('general')
  })

  it('switch on, with no avatar to draw the panel: lands on General', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    render(<YourProfileSection />)
    expect(q('your-profile')).toBeNull()
    expect(useSettingsStore.getState().activeSection).toBe('general')
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
  })
})

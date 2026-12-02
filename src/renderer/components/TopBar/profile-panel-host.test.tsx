// @vitest-environment jsdom
//
// Settings split: the avatar and the profile panel sit behind the local
// switch `k2.settings.profilePanel`, on by default. Off (a stored '0'), the
// avatar opens today's profile modal and nothing else. On, the avatar opens the profile panel straight on
// its Home Server page (no menu first). Server Profiles holds every server,
// the window's own included (its row opens to your rows there, by role). A
// link to Your profile from anywhere opens Home Server. A profile confirm (a
// phone's remove) shows in the panel and stays reachable. Esc closes the
// panel, and focus goes back to the avatar.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  profile: null as null | Promise<unknown>,
  loads: 0,
  openSettings: vi.fn(),
  revoke: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => (route === 'auth/whoami' ? { username: 'sam', role: 'member' } : {})),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('./admin-profile-api', async (orig) => ({
  ...(await orig<typeof import('./admin-profile-api')>()),
  loadAdminProfile: vi.fn(() => {
    h.loads += 1
    return h.profile ?? new Promise(() => {})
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
vi.mock('@/components/Presence/PresenceChip', async (orig) => ({
  ...(await orig<typeof import('@/components/Presence/PresenceChip')>()),
  PresenceChip: () => <span data-presence-chip="" />,
}))
vi.mock('@/lib/person-pictures', async (orig) => ({
  ...(await orig<typeof import('@/lib/person-pictures')>()),
  usePersonPicture: () => null,
}))
// Your phones: the real PhonePairing, its routes faked at the edge.
vi.mock('@/components/Settings/shared/phone-pairing-api', async (orig) => ({
  ...(await orig<typeof import('@/components/Settings/shared/phone-pairing-api')>()),
  fetchPairedPhones: vi.fn(async () => ({
    ok: true,
    value: {
      devices: [
        {
          id: 'phone-1',
          username: 'sam',
          deviceId: 'd1',
          name: 'Sam’s phone',
          createdAt: '2026-11-01T12:00:00Z',
          expiresAt: '',
          maxExpiresAt: '',
          pairedBy: null,
          pairedWithPresence: true,
          pairAgain: false,
          grandfathered: false,
          lastUsedAt: '',
          current: false,
        },
      ],
      pairAs: { user: 'sam', source: null, needsPassword: false, choices: null, error: null, needsConfirm: false, confirm: null },
    },
  })),
  revokePairedPhone: vi.fn(async (id: string, ...rest: unknown[]) => {
    h.revoke(id, ...rest)
    return { ok: true, value: id }
  }),
}))
vi.mock('@/components/Settings/sections/K2AccountCard', async (orig) => ({
  ...(await orig<typeof import('@/components/Settings/sections/K2AccountCard')>()),
  K2AccountCard: () => <div data-testid="k2-account-stub" />,
}))
vi.mock('@/kessel/server-scope', async (orig) => {
  const real = await orig<typeof import('@/kessel/server-scope')>()
  const scope = { id: 'primary', hostKey: 'local', label: 'This computer', isRemote: false, connectHost: () => null }
  return { ...real, primaryScope: () => scope }
})

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import AdminProfileButton from './AdminProfileButton'
import { PROFILE_PANEL_FLAG, profilePanelOn } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import { setSettingsOpenRoute } from '@/components/Settings/settings-open-route'
import { focusablesIn } from '@/components/Settings/ProfilePanel/panel-layers'
import { PANEL_GROUP_TITLES } from '@/components/Settings/ProfilePanel/profile-panel-pages'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const USERS = [{ username: 'sam', createdAt: '2026-09-02T12:00:00Z', role: 'owner', disabled: false }]
const SIGN_INS = [{ ts: '2026-10-13T09:00:00Z', event: 'login', user: 'sam', outcome: 'ok', ingress: 'lan', ip: '192.168.1.7' }]

/** A login whose role here is Owner. */
const OWNER_LOGIN = {
  ownerToken: false,
  username: 'sam',
  role: 'owner',
  linked: { kind: 'role', needs: 'the owner' },
  accounts: { kind: 'ok', value: USERS },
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
  accounts: { kind: 'ok', value: [] },
  signIns: { kind: 'ok', value: [] },
  publicUrl: null,
  allUsers: { kind: 'role', needs: 'an admin' },
  audit: { kind: 'role', needs: 'the owner' },
}

const realOpenSettings = useSettingsStore.getState().openSettings
const host = (id: string, label: string): ConnectHost =>
  ({ id, label, hostname: `${id}.example.com`, port: 443, secure: true }) as ConnectHost

function avatar(): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>('[data-admin-profile]')
  if (!el) throw new Error('no avatar button')
  return el
}

const q = (id: string): HTMLElement | null => document.querySelector(`[data-testid="${id}"]`)

/** The switch on, the avatar mounted and pressed: the panel, on Profile. */
async function openFromAvatar(): Promise<HTMLElement> {
  window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
  render(<AdminProfileButton />)
  act(() => void fireEvent.click(avatar()))
  return screen.findByTestId('profile-panel')
}

/** Server Profiles, with the window's own server's row open. */
async function openOwnRow(panel: HTMLElement): Promise<void> {
  act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="server-profiles"]') as HTMLElement))
  const row = await waitFor(() => {
    const r = panel.querySelector<HTMLElement>('[data-profile-server="local"]')
    expect(r?.getAttribute('data-profile-status')).toBe('home')
    return r as HTMLElement
  })
  act(() => void fireEvent.click(row.querySelector('[data-profile-server-toggle]') as HTMLElement))
}

beforeEach(() => {
  window.localStorage.clear()
  h.profile = null
  h.loads = 0
  h.openSettings.mockReset()
  h.revoke.mockReset()
  useSettingsStore.setState({ openSettings: h.openSettings, settingsOpen: false })
  useConnectHostStore.setState({ hosts: [host('h-alpha', 'alpha')], activeHost: 'local' })
  Element.prototype.scrollIntoView = vi.fn()
})

afterEach(() => {
  cleanup()
  setSettingsOpenRoute(null)
  useSettingsStore.setState({ openSettings: realOpenSettings })
})

describe('the profile panel switch: on by default, off with a stored "0"', () => {
  it('nothing stored: on, and the avatar opens the panel, not the modal', async () => {
    h.profile = Promise.resolve(MEMBER)
    expect(window.localStorage.getItem(PROFILE_PANEL_FLAG)).toBeNull()
    expect(profilePanelOn()).toBe(true)
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    expect(await screen.findByTestId('profile-panel')).not.toBeNull()
    expect(q('admin-profile-dialog')).toBeNull()
  })

  it('a stored "0": today’s profile modal and no panel', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    expect(profilePanelOn()).toBe(false)
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    expect(q('admin-profile-dialog')).not.toBeNull()
    expect(q('profile-panel')).toBeNull()
    expect(avatar().getAttribute('aria-expanded')).toBe('true')
  })
})

describe('avatar with the profile panel switch on', () => {
  it('opens the panel straight on Profile: no menu first, no modal', async () => {
    h.profile = Promise.resolve(MEMBER)
    const panel = await openFromAvatar()
    expect(q('admin-profile-dialog')).toBeNull()
    expect(document.querySelector('[role="menu"]')).toBeNull()
    expect(panel.getAttribute('aria-modal')).toBe('true')
    expect(panel.querySelector('[data-profile-nav="profile"]')?.getAttribute('aria-current')).toBe('page')
    expect(panel.querySelector('[data-profile-page]')?.getAttribute('data-profile-page')).toBe('profile')
    expect(panel.contains(await screen.findByTestId('profile-panel-own'))).toBe(true)
    expect(avatar().getAttribute('aria-expanded')).toBe('true')
    // The three groups, in order, each heading alone (no line under it).
    expect(Array.from(panel.querySelectorAll<HTMLElement>('[data-profile-group]')).map((g) => g.firstElementChild?.textContent)).toEqual([
      PANEL_GROUP_TITLES.profile,
      PANEL_GROUP_TITLES.preferences,
      PANEL_GROUP_TITLES.device,
    ])
    expect(panel.querySelector('[data-profile-group-hint]')).toBeNull()
  })

  it('Server Profiles: this server’s row opens to your rows here; a Member has no recent sign-ins', async () => {
    h.profile = Promise.resolve(MEMBER)
    await openOwnRow(await openFromAvatar())
    await screen.findByTestId('server-profile-card')
    expect(q('admin-profile-role')?.textContent).toBe('Member')
    for (const id of ['admin-profile-picture', 'admin-profile-color', 'admin-profile-first-name', 'admin-profile-phones']) {
      expect(q(id), id).not.toBeNull()
    }
    expect(q('admin-profile-security')).toBeNull()
    expect(q('admin-profile-sign-ins')).toBeNull()
  })

  it('an Owner sees recent sign-ins in this server’s row', async () => {
    h.profile = Promise.resolve(OWNER_LOGIN)
    await openOwnRow(await openFromAvatar())
    await screen.findByTestId('server-profile-card')
    act(() => void fireEvent.click(screen.getByTestId('admin-profile-security-toggle')))
    expect(q('admin-profile-sign-ins')?.textContent).toContain('Recent sign-ins')
  })

  it('Server Profiles, the second page, holds every server and no account card', async () => {
    const panel = await openFromAvatar()
    act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="server-profiles"]') as HTMLElement))
    const servers = await screen.findByTestId('profile-panel-servers')
    expect(q('profile-panel-account')).toBeNull()
    expect(q('k2-account-stub')).toBeNull()
    expect(Array.from(servers.querySelectorAll('[data-profile-server]')).map((r) => r.getAttribute('data-profile-server'))).toEqual([
      'local',
      'h-alpha',
    ])
  })

  it('Esc closes the panel and focus goes back to the avatar', async () => {
    const panel = await openFromAvatar()
    expect(panel.contains(document.activeElement)).toBe(true)
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(q('profile-panel')).toBeNull()
    expect(document.activeElement).toBe(avatar())
  })

  it('the panel’s foot opens the server’s Settings (the cog) and closes the panel', async () => {
    await openFromAvatar()
    const link = await screen.findByTestId('profile-panel-server-settings')
    expect(link.textContent).toBe('Settings for This computer→')
    act(() => void fireEvent.click(link))
    expect(q('profile-panel')).toBeNull()
    expect(h.openSettings).toHaveBeenCalledTimes(1)
    expect(h.openSettings).toHaveBeenCalledWith()
  })

  it('openSettings(’your-profile’) from anywhere opens the panel on Profile, not the cog', async () => {
    useSettingsStore.setState({ openSettings: realOpenSettings })
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    render(<AdminProfileButton />)
    act(() => useSettingsStore.getState().openSettings('your-profile'))
    const panel = await screen.findByTestId('profile-panel')
    expect(panel.querySelector('[data-profile-nav="profile"]')?.getAttribute('aria-current')).toBe('page')
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
  })

  it('a phone’s remove asks in the panel, on top and reachable, and removes through the same route', async () => {
    h.profile = Promise.resolve(MEMBER)
    const panel = await openFromAvatar()
    await openOwnRow(panel)
    const remove = await screen.findByText('Remove…')
    expect(panel.contains(remove)).toBe(true)
    act(() => void fireEvent.click(remove))
    const ask = document.querySelector<HTMLElement>('[data-pair-remove-ask]')
    expect(ask).not.toBeNull()
    // Inside the panel's own box: nothing of the app's is drawn over it.
    expect(panel.contains(ask)).toBe(true)
    expect(document.querySelector('[data-scrim]:not([data-profile-panel-layer])')).toBeNull()
    // It takes focus, and both its buttons are stops in the panel's Tab trap.
    const buttons = Array.from(ask!.querySelectorAll('button'))
    const cancel = buttons.find((b) => b.textContent === 'Cancel')!
    const confirm = buttons.find((b) => b.textContent === 'Remove')!
    expect(document.activeElement).toBe(cancel)
    const stops = focusablesIn(panel)
    expect(stops).toContain(cancel)
    expect(stops).toContain(confirm)
    // Tab from the panel's last stop wraps inside it, never out to the page.
    const last = stops[stops.length - 1]
    last.focus()
    act(() => void fireEvent.keyDown(last, { key: 'Tab' }))
    expect(document.activeElement).toBe(stops[0])
    // The panel stays open while it asks, and Remove goes through.
    await act(async () => void fireEvent.click(confirm))
    await waitFor(() => expect(h.revoke).toHaveBeenCalledTimes(1))
    expect(h.revoke).toHaveBeenCalledWith('phone-1', expect.objectContaining({ hostKey: 'local' }), undefined)
    expect(q('profile-panel')).not.toBeNull()
  })
})

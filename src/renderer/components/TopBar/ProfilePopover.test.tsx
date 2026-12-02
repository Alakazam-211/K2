// @vitest-environment jsdom
//
// Settings split: the avatar's popover and the profile panel sit behind the
// local switch `k2.settings.profilePanel`. Off, the avatar opens today's
// profile modal and nothing else; on, a popover (name and role, "Your
// profile on <server>", "Settings…"), and "Settings…" opens the panel. Esc
// closes either, and focus goes back to the avatar.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  profile: null as null | Promise<unknown>,
  loads: 0,
  openSettings: vi.fn(),
}))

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
// The Profile page mounts the k2.dev account card.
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
import { PROFILE_PANEL_FLAG } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import { useSettingsStore } from '@/stores/settings'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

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

function avatar(): HTMLButtonElement {
  const el = document.querySelector<HTMLButtonElement>('[data-admin-profile]')
  if (!el) throw new Error('no avatar button')
  return el
}

const q = (id: string): HTMLElement | null => document.querySelector(`[data-testid="${id}"]`)

beforeEach(() => {
  window.localStorage.clear()
  h.profile = null
  h.loads = 0
  h.openSettings.mockReset()
  useSettingsStore.setState({ openSettings: h.openSettings })
})

afterEach(() => {
  cleanup()
})

describe('avatar with the profile panel switch off (the default)', () => {
  it('opens today’s profile modal and no popover', () => {
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    expect(q('admin-profile-dialog')).not.toBeNull()
    expect(q('profile-popover')).toBeNull()
    expect(q('profile-panel')).toBeNull()
    expect(avatar().getAttribute('aria-expanded')).toBe('true')
  })

  it('a stored "0" is off too', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    expect(q('admin-profile-dialog')).not.toBeNull()
    expect(q('profile-popover')).toBeNull()
  })
})

describe('avatar with the profile panel switch on', () => {
  beforeEach(() => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
  })

  it('opens the popover with your name and role on this server, not the modal', async () => {
    h.profile = Promise.resolve(MEMBER)
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    expect(q('profile-popover')).not.toBeNull()
    expect(q('admin-profile-dialog')).toBeNull()
    await waitFor(() => expect(q('profile-popover-name')?.textContent).toBe('Sam Lee'))
    expect(q('profile-popover-role')?.textContent).toBe('Member')
    expect(q('profile-popover-profile')?.textContent).toBe('Your profile on This computer')
    expect(q('profile-popover-settings')?.textContent).toBe('Settings…')
    // The modal has no sign-out, so the popover has none.
    expect(q('profile-popover')?.textContent).not.toMatch(/sign out/i)
    expect(avatar().getAttribute('aria-expanded')).toBe('true')
  })

  it('Esc closes the popover and focus goes back to the avatar', () => {
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    expect(document.activeElement).toBe(q('profile-popover-profile'))
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(q('profile-popover')).toBeNull()
    expect(document.activeElement).toBe(avatar())
  })

  it('"Your profile on <server>" opens Settings at Your profile, not the modal', () => {
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    act(() => void fireEvent.click(q('profile-popover-profile') as HTMLElement))
    expect(q('profile-popover')).toBeNull()
    expect(q('admin-profile-dialog')).toBeNull()
    expect(h.openSettings).toHaveBeenCalledTimes(1)
    expect(h.openSettings).toHaveBeenCalledWith('your-profile')
  })

  it('the panel’s "Your profile on" row for this window’s server opens the same page and closes the panel', async () => {
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    act(() => void fireEvent.click(q('profile-popover-settings') as HTMLElement))
    await screen.findByTestId('profile-panel-servers')
    act(() => void fireEvent.click(document.querySelector('[data-profile-server="local"]') as HTMLElement))
    expect(q('profile-panel')).toBeNull()
    expect(q('admin-profile-dialog')).toBeNull()
    expect(h.openSettings).toHaveBeenCalledWith('your-profile')
  })

  it('Settings… opens the profile panel; Esc closes it and focus goes back to the avatar', async () => {
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    act(() => void fireEvent.click(q('profile-popover-settings') as HTMLElement))
    expect(q('profile-popover')).toBeNull()
    const panel = await screen.findByTestId('profile-panel')
    expect(panel.getAttribute('aria-modal')).toBe('true')
    expect(panel.querySelector('[data-profile-nav="profile"]')?.getAttribute('aria-current')).toBe('page')
    await screen.findByTestId('profile-panel-profile')
    expect(panel.contains(document.activeElement)).toBe(true)
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(q('profile-panel')).toBeNull()
    expect(document.activeElement).toBe(avatar())
  })

  it('the panel’s foot opens today’s Settings and closes the panel', async () => {
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(avatar()))
    act(() => void fireEvent.click(q('profile-popover-settings') as HTMLElement))
    const link = await screen.findByTestId('profile-panel-server-settings')
    expect(link.textContent).toContain('Server settings for This computer')
    act(() => void fireEvent.click(link))
    expect(q('profile-panel')).toBeNull()
    expect(h.openSettings).toHaveBeenCalledTimes(1)
  })
})

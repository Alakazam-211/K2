// @vitest-environment jsdom
//
// The Home | Server bar ends with your own avatar (variant F): the profile
// button shows your picture on this server, else your initials on your
// colour (the same colour the presence roster gives you), and the old
// person icon while that isn't known yet. With the bar's switch off the
// button is exactly today's icon.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  self: 'owner',
  gets: [] as string[],
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/zen/zen-platform', async () => {
  const actual = await vi.importActual<typeof import('@/lib/zen/zen-platform')>('@/lib/zen/zen-platform')
  return { ...actual, zenAvailable: () => true }
})
// Every daemon read is counted and never answers (the modal stays loading).
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn((_scope: unknown, route: string) => {
    h.gets.push(route)
    return new Promise(() => undefined)
  }),
  daemonCliPost: vi.fn(() => new Promise(() => undefined)),
}))
vi.mock('@/components/Presence/self-presence', () => ({ useSelfPresenceUser: () => h.self }))

import { act } from 'react'
import { cleanup, fireEvent, render } from '@testing-library/react'
import AdminProfileButton from './AdminProfileButton'
import { PROFILE_PANEL_FLAG } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import { ProfileAvatarFace } from './ProfileAvatar'
import PresenceRoster from '@/components/Presence/PresenceRoster'
import { personColor } from '@/components/Presence/PresenceChip'
import { windowTopBarTarget } from './top-bar-scope'
import { NAV_HOME_SERVER_KEY } from '@/stores/nav-mode'
import { usePresenceStore, type RosterUser } from '@/stores/presence'
import { resetPersonPicturesForTests, usePersonPicturesStore, type PicturesStatus } from '@/lib/person-pictures'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const PIC = 'data:image/jpeg;base64,QUJD'

function user(name: string, role: RosterUser['role'], extra: Partial<RosterUser> = {}): RosterUser {
  return { user: name, role, windowCount: 1, workspaces: [], connectedAt: 1, ...extra }
}

function hostKey(): string {
  return windowTopBarTarget().scope.hostKey
}

/** The pictures this window already read for its server. */
function pictures(status: PicturesStatus, byLogin: Record<string, string> = {}, urls: Record<string, string> = {}): void {
  const key = hostKey()
  usePersonPicturesStore.setState({
    hosts: { [key]: { status, byLogin } },
    urls: Object.fromEntries(Object.entries(urls).map(([hash, url]) => [`${key}|${hash}`, url])),
  })
}

function trigger(): HTMLElement {
  const el = document.querySelector('[data-admin-profile]')
  if (!(el instanceof HTMLElement)) throw new Error('no profile button')
  return el
}

function chipIn(el: Element): HTMLElement | null {
  return el.querySelector<HTMLElement>('[data-presence-chip]')
}

function fill(chip: HTMLElement): HTMLElement {
  const el = chip.querySelector<HTMLElement>('span[aria-hidden]:not([data-you-ring])')
  if (!el) throw new Error('no chip fill')
  return el
}

function hasIcon(el: Element): boolean {
  return el.querySelector('[data-k2-icon="admin"]') !== null
}

function switchOn(on: boolean): void {
  if (on) localStorage.setItem(NAV_HOME_SERVER_KEY, '1')
  // Off is '0' (unset is on since 0.47.0).
  else localStorage.setItem(NAV_HOME_SERVER_KEY, '0')
}

beforeEach(() => {
  h.self = 'owner'
  h.gets = []
  localStorage.clear()
  // Today's profile modal: the profile panel's switch (on by default) off.
  window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
  resetPersonPicturesForTests()
  usePresenceStore.setState({ roster: [], supported: true, colors: {}, names: {} })
})

afterEach(() => {
  cleanup()
  localStorage.clear()
})

describe('the profile button on the Home | Server bar', () => {
  it('with a picture: shows your picture on this server, not the icon', () => {
    switchOn(true)
    pictures('ok', { owner: 'h1' }, { h1: PIC })
    usePresenceStore.setState({ roster: [user('owner', 'owner', { color: '#c45a86' })] })
    render(<AdminProfileButton />)
    const chip = chipIn(trigger())
    expect(chip, 'an avatar in the button').not.toBeNull()
    expect(chip?.hasAttribute('data-person-picture')).toBe(true)
    expect(fill(chip as HTMLElement).style.backgroundImage).toContain(PIC)
    expect(fill(chip as HTMLElement).textContent, 'no initials over a picture').toBe('')
    expect(hasIcon(trigger())).toBe(false)
    expect(h.gets, 'the cached picture: nothing re-read').toEqual([])
  })

  it('no picture: your initials on the colour the presence roster gives you', () => {
    switchOn(true)
    pictures('ok')
    usePresenceStore.setState({
      roster: [user('owner', 'owner', { color: '#c45a86', firstName: 'Rosita', lastName: 'Long' }), user('sam', 'member')],
    })
    render(
      <>
        <PresenceRoster />
        <AdminProfileButton />
      </>,
    )
    const mine = chipIn(trigger())
    expect(mine).not.toBeNull()
    expect(mine?.hasAttribute('data-person-picture')).toBe(false)
    expect(fill(mine as HTMLElement).textContent).toBe('RL')
    const rosterYou = document.querySelector('[data-testid="presence-roster"] [data-you]')
    expect(rosterYou, 'the roster rings you').not.toBeNull()
    expect(mine?.getAttribute('data-person-color')).toBe('#c45a86')
    expect(mine?.getAttribute('data-person-color')).toBe(rosterYou?.getAttribute('data-person-color'))
    expect(hasIcon(trigger())).toBe(false)
  })

  it('a Connect login with no colour on its row gets the roster’s hash, like its roster chip', () => {
    switchOn(true)
    h.self = 'sam'
    pictures('ok')
    usePresenceStore.setState({ roster: [user('owner', 'owner'), user('sam', 'member')], colors: { sam: '#3a87a8' } })
    render(
      <>
        <PresenceRoster />
        <AdminProfileButton />
      </>,
    )
    const rosterYou = document.querySelector('[data-testid="presence-roster"] [data-you]')
    const mine = chipIn(trigger())?.getAttribute('data-person-color')
    expect(mine).toBe(rosterYou?.getAttribute('data-person-color'))
    expect(mine).toBe(personColor('sam'))
    expect(mine, 'not the map: the roster chip ignores it').not.toBe('#3a87a8')
  })

  it('off the roster: the roster’s colour and names maps', () => {
    switchOn(true)
    h.self = 'sam'
    pictures('unsupported')
    usePresenceStore.setState({ roster: [user('owner', 'owner')], colors: { sam: '#3a87a8' }, names: { sam: { firstName: 'Sam', lastName: 'Ode' } } })
    render(<AdminProfileButton />)
    const chip = chipIn(trigger()) as HTMLElement
    expect(chip.getAttribute('data-person-color')).toBe('#3a87a8')
    expect(fill(chip).textContent).toBe('SO')
  })

  const UNKNOWN: Array<{ why: string; setup: () => void; roster: RosterUser[] }> = [
    { why: 'pictures still listing', setup: () => pictures('loading'), roster: [user('owner', 'owner')] },
    { why: 'your picture’s bytes still loading', setup: () => pictures('ok', { owner: 'h1' }), roster: [user('owner', 'owner')] },
    { why: 'no roster yet', setup: () => pictures('ok'), roster: [] },
  ]
  it.each(UNKNOWN)('while unknown ($why): the person icon, no avatar', ({ setup, roster }) => {
    switchOn(true)
    setup()
    usePresenceStore.setState({ roster })
    render(<AdminProfileButton />)
    expect(hasIcon(trigger())).toBe(true)
    expect(chipIn(trigger())).toBeNull()
  })

  it('switch off: today’s icon, and no picture or roster read', () => {
    switchOn(false)
    pictures('ok', { owner: 'h1' }, { h1: PIC })
    usePresenceStore.setState({ roster: [user('owner', 'owner', { color: '#c45a86' })] })
    render(<AdminProfileButton />)
    expect(hasIcon(trigger())).toBe(true)
    expect(chipIn(trigger())).toBeNull()
    expect(trigger().getAttribute('aria-label')).toBe('Admin profile')
    expect(h.gets).toEqual([])
  })

  const FACES: Array<{ face: string; on: boolean }> = [
    { face: 'avatar', on: true },
    { face: 'icon', on: false },
  ]
  it.each(FACES)('the $face opens the profile and closing it returns focus to the button', ({ on }) => {
    switchOn(on)
    pictures('ok', { owner: 'h1' }, { h1: PIC })
    usePresenceStore.setState({ roster: [user('owner', 'owner')] })
    render(<AdminProfileButton />)
    expect(trigger().getAttribute('aria-label')).toBe('Admin profile')
    expect(chipIn(trigger()) !== null).toBe(on)
    act(() => void fireEvent.click(trigger()))
    expect(document.querySelector('[data-testid="admin-profile-dialog"]')).not.toBeNull()
    expect(trigger().getAttribute('aria-expanded')).toBe('true')
    act(() => void fireEvent.click(document.querySelector('[data-testid="admin-profile-close"]') as HTMLElement))
    expect(document.querySelector('[data-testid="admin-profile-dialog"]')).toBeNull()
    expect(document.activeElement).toBe(trigger())
  })
})

describe('the connecting bar’s profile (live={false})', () => {
  it('shows your picture only when it is already in memory, and asks nothing', () => {
    pictures('ok', { owner: 'h1' }, { h1: PIC })
    const { container } = render(<ProfileAvatarFace live={false} />)
    expect(chipIn(container)?.hasAttribute('data-person-picture')).toBe(true)
    expect(h.gets).toEqual([])
  })

  it('else the person icon, and still asks nothing (the server is not up yet)', () => {
    usePresenceStore.setState({ roster: [user('owner', 'owner', { color: '#c45a86' })] })
    const { container } = render(<ProfileAvatarFace live={false} />)
    expect(hasIcon(container)).toBe(true)
    expect(chipIn(container)).toBeNull()
    expect(h.gets).toEqual([])
    expect(usePersonPicturesStore.getState().hosts[hostKey()], 'no listing started').toBeUndefined()
  })
})

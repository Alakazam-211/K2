// @vitest-environment jsdom
//
// Rosson 2026-12-02: no role corner mark on the faces in the top bar (the
// profile avatar, the people roster, the Home | Server bar's people bubble)
// nor in the people panel a click on them opens. Everywhere else the chip
// keeps its mark (filled = owner, hollow = admin).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
// Daemon reads (the panel's Kick buttons ask who you are) never answer.
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(() => new Promise(() => undefined)),
  daemonCliPost: vi.fn(() => new Promise(() => undefined)),
}))
vi.mock('@/components/Presence/self-presence', () => ({ useSelfPresenceUser: () => 'owner' }))

import { act } from 'react'
import { cleanup, fireEvent, render } from '@testing-library/react'
import PresenceRoster from '@/components/Presence/PresenceRoster'
import PresenceAvatar from '@/components/Presence/PresenceAvatar'
import { PresenceAvatarCluster } from '@/components/Presence/PresenceWorkspaceAvatars'
import NavPeopleBubble from './NavPeopleBubble'
import { ProfileAvatarFace } from './ProfileAvatar'
import { windowTopBarTarget } from './top-bar-scope'
import { usePresenceStore, type RosterUser } from '@/stores/presence'
import { resetPersonPicturesForTests, usePersonPicturesStore } from '@/lib/person-pictures'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

function user(name: string, role: RosterUser['role']): RosterUser {
  return { user: name, role, windowCount: 1, workspaces: [], connectedAt: 1 }
}

/** An owner and an admin: both would carry a mark. */
const PEOPLE = [user('owner', 'owner'), user('ada', 'admin'), user('sam', 'member')]

function marks(root: ParentNode): number {
  return root.querySelectorAll('[data-role-mark]').length
}

function chips(root: ParentNode): number {
  return root.querySelectorAll('[data-presence-chip]').length
}

/** The people panel (portalled to <body>). */
function panelRows(): HTMLElement {
  const dialog = document.body.querySelector<HTMLElement>('[data-dialog-placement]')
  if (!dialog) throw new Error('the people panel did not open')
  return dialog
}

beforeEach(() => {
  resetPersonPicturesForTests()
  usePresenceStore.setState({ roster: PEOPLE, supported: true, colors: {}, names: {} })
})

afterEach(() => {
  cleanup()
  usePresenceStore.setState({ roster: [], supported: true, colors: {}, names: {} })
})

describe('no role mark in the top bar', () => {
  it('the top-bar roster: faces, no marks', () => {
    const { getByTestId } = render(<PresenceRoster />)
    const roster = getByTestId('presence-roster')
    expect(chips(roster)).toBe(3)
    expect(marks(roster)).toBe(0)
  })

  it('the Home | Server bar people bubble: faces, no marks', () => {
    const { container } = render(<NavPeopleBubble />)
    const bubble = container.querySelector('[data-nav-people]') as HTMLElement
    expect(bubble).not.toBeNull()
    expect(chips(bubble)).toBe(3)
    expect(marks(bubble)).toBe(0)
  })

  it('the profile avatar: a face, no mark', () => {
    usePersonPicturesStore.setState({ hosts: { [windowTopBarTarget().scope.hostKey]: { status: 'ok', byLogin: {} } } })
    const { container } = render(<ProfileAvatarFace />)
    expect(chips(container)).toBe(1)
    expect(marks(container)).toBe(0)
  })
})

describe('no role mark in the people panel the top bar opens', () => {
  it('from the roster: every row a face, no marks', () => {
    const { getByTestId } = render(<PresenceRoster />)
    act(() => {
      fireEvent.click(getByTestId('presence-roster'))
    })
    const panel = panelRows()
    expect(chips(panel)).toBe(3)
    expect(marks(panel)).toBe(0)
  })

  it('from the people bubble: every row a face, no marks', () => {
    const { container } = render(<NavPeopleBubble />)
    act(() => {
      fireEvent.click(container.querySelector('[data-testid="nav-people"]') as HTMLElement)
    })
    const panel = panelRows()
    expect(chips(panel)).toBe(3)
    expect(marks(panel)).toBe(0)
  })
})

describe('everywhere else the mark stays', () => {
  it('a workspace row’s people (Sidebar, Home): owner filled, admin hollow', () => {
    const { container } = render(<PresenceAvatarCluster users={PEOPLE} />)
    expect([...container.querySelectorAll('[data-role-mark]')].map((m) => m.getAttribute('data-role-mark'))).toEqual(['owner', 'admin'])
  })

  it('a person avatar by default (the voice room list): marked', () => {
    const { container } = render(<PresenceAvatar name="owner" role="owner" size={20} />)
    expect(container.querySelector('[data-role-mark="owner"]')).not.toBeNull()
  })
})

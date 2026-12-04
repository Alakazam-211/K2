// The tour context reads the window as the app draws it; here, the
// one-server shape, from the same saved-server list NavLeft reads.

import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: async () => 'owner' }))
vi.mock('@/components/Mail/mail-tab', () => ({
  fetchMailPresence: async () => null,
  mailRoleAllows: () => false,
  mailTabShownFor: () => false,
}))
vi.mock('@/stores/settings', () => ({ useSettingsStore: { getState: () => ({ orgChart: false }) } }))
vi.mock('@/stores/nav-mode', () => ({ homeServerNavOn: () => true }))
const h = vi.hoisted(() => ({ hosts: [] as { id: string; access?: string }[] }))
vi.mock('@/stores/connect-host', () => ({ useConnectHostStore: { getState: () => ({ hosts: h.hosts }) } }))

import { readTourContext } from './context'

afterEach(() => {
  h.hosts = []
})

describe('readTourContext', () => {
  it('one server when no other is saved; several once one is', async () => {
    expect((await readTourContext()).oneServer).toBe(true)
    h.hosts = [{ id: 'studio' }]
    expect((await readTourContext()).oneServer).toBe(false)
  })

  it('a Voice & Chat-only server doesn’t count, as on the bar', async () => {
    h.hosts = [{ id: 'room', access: 'voice_chat' }]
    expect((await readTourContext()).oneServer).toBe(true)
  })
})

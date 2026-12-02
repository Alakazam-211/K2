// @vitest-environment jsdom
// Your profile is the profile panel's first page (Profile), never the cog's:
// the cog's nav never lists it, with the switch on or off, and with the
// switch on the panel takes it whole, so the nav filter and the router send
// it to the panel.
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
import { settingsNav } from '../Settings'
import { PROFILE_PANEL_FLAG } from '../ProfilePanel/profile-panel-flag'
import { placementOf } from '../settings-placement'
import { panelTakes, visibleSettingsNav } from '../settings-nav-filter'
import { SECTION_LABELS } from '../searchManifest'

function navIds(panelOn: boolean): string[] {
  const ids: string[] = []
  for (const block of visibleSettingsNav(settingsNav({ zenGardens: true, notifications: true }), { panelOn })) {
    if (block.kind === 'item') ids.push(block.id)
    else for (const leaf of block.items) if (leaf.id) ids.push(leaf.id)
  }
  return ids
}

beforeEach(() => {
  window.localStorage.clear()
})

describe('Your profile and the cog', () => {
  it('switch off: not in the cog’s nav', () => {
    expect(navIds(false)).not.toContain('your-profile')
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    expect(navIds(false)).not.toContain('your-profile')
  })

  it('switch on: not in the cog’s nav, which starts at General; the panel takes it whole', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    const ids = navIds(true)
    expect(ids).not.toContain('your-profile')
    expect(ids[0]).toBe('general')
    expect(panelTakes().whole.has('your-profile')).toBe(true)
    expect(SECTION_LABELS['your-profile']).toBe('Your profile')
  })

  it('is placed in the panel’s Profile group, for every role', () => {
    expect(placementOf('your-profile')).toEqual({ side: 'panel', group: 'profile', minRole: 'member' })
  })
})

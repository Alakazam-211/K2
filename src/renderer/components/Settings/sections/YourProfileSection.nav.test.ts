// @vitest-environment jsdom
// Settings → Your profile is the cog's first page with the profile panel
// switch on, for every role (placed in the cog at the Member floor), and is
// not in the nav at all with it off.
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
import { settingsNav } from '../Settings'
import { PROFILE_PANEL_FLAG } from '../ProfilePanel/profile-panel-flag'
import { placementOf } from '../settings-placement'
import { SECTION_LABELS } from '../searchManifest'

function navIds(): string[] {
  const ids: string[] = []
  for (const block of settingsNav({ zenGardens: true, notifications: true })) {
    if (block.kind === 'item') ids.push(block.id)
    else for (const leaf of block.items) if (leaf.id) ids.push(leaf.id)
  }
  return ids
}

beforeEach(() => {
  window.localStorage.clear()
})

describe('Settings → Your profile in the nav', () => {
  it('switch off (the default): no nav entry', () => {
    expect(navIds()).not.toContain('your-profile')
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    expect(navIds()).not.toContain('your-profile')
  })

  it('switch on: the first page, once, labelled Your profile', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    const nav = settingsNav({ zenGardens: false })
    expect(nav[0]).toEqual({ kind: 'item', id: 'your-profile', label: 'Your profile' })
    expect(navIds().filter((id) => id === 'your-profile')).toHaveLength(1)
    expect(SECTION_LABELS['your-profile']).toBe('Your profile')
  })

  it('is placed in the cog for every role', () => {
    expect(placementOf('your-profile')).toEqual({ side: 'cog', minRole: 'member' })
  })
})

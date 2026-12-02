// @vitest-environment jsdom
//
// The Settings cog while the profile panel's switch is on: what the panel
// has whole (Home Sync, Themes, Voice, Key Bindings, Accessibility, Gardens) leaves the
// cog's nav and search, and every other page stays in the cog, whole. With
// the switch off everything is handed back as it was.

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
// Every page that used to move is present, whatever this test machine is.
vi.mock('@/web/features', async (orig) => {
  const mod = await orig<typeof import('@/web/features')>()
  return { ...mod, webFeatures: { ...mod.webFeatures, permissions: true, computeLocal: true } }
})
vi.mock('@/lib/zen/zen-platform', async (orig) => ({
  ...(await orig<typeof import('@/lib/zen/zen-platform')>()),
  zenAvailable: () => true,
}))

import { settingsNav } from './Settings'
import { panelTakes, visibleSettingEntries, visibleSettingsNav } from './settings-nav-filter'
import type { SettingEntry } from './searchManifest'
import { STYLES_MANIFEST } from './sections/StylesSection'
import { VOICE_MANIFEST } from './sections/VoiceSection'
import { TERMINAL_MANIFEST } from './sections/TerminalSection'
import { GENERAL_MANIFEST } from './sections/GeneralSection'
import { TIMER_MANIFEST } from './sections/TimerSection'
import { COMPUTE_MANIFEST } from './sections/ComputeSection'
import { COMPUTER_PAGES } from './ProfilePanel/pages-computer'
import type { SettingsSection } from '@/stores/settings'

type Nav = ReturnType<typeof settingsNav>

function leafIds(nav: Nav): string[] {
  return nav.flatMap((b) => (b.kind === 'item' ? [b.id] : b.items.map((i) => i.id ?? `soon:${i.label}`)))
}

const WHOLE: SettingsSection[] = ['styles', 'voice', 'keybindings', 'homes-sync', 'permissions', 'zen-gardens']
/** The pages the panel held before Preferences and This Device: the cog's again. */
const BACK: SettingsSection[] = ['general', 'terminal', 'projects', 'compute', 'multiplayer', 'connections', 'voice-rooms']

describe('the cog with the panel off', () => {
  it('hands the nav back untouched: the same list, every page', () => {
    for (const zenGardens of [true, false]) {
      const nav = settingsNav({ zenGardens, notifications: true })
      expect(visibleSettingsNav(nav, { panelOn: false })).toBe(nav)
      expect(leafIds(visibleSettingsNav(nav, { panelOn: false }))).toEqual(leafIds(settingsNav({ zenGardens, notifications: true })))
    }
  })

  it('hands search back untouched', () => {
    const entries = [...STYLES_MANIFEST, ...TERMINAL_MANIFEST]
    expect(visibleSettingEntries(entries, { panelOn: false })).toBe(entries)
  })
})

describe('the cog with the panel on', () => {
  it('leaves only Home Sync, Themes, Voice, Key Bindings, Accessibility and Gardens out of the nav, and keeps every other page in order', () => {
    const nav = settingsNav({ zenGardens: true, notifications: true })
    const before = leafIds(nav)
    const after = leafIds(visibleSettingsNav(nav, { panelOn: true }))
    for (const id of WHOLE) {
      expect(before).toContain(id)
      expect(after).not.toContain(id)
    }
    expect(after).toEqual(before.filter((id) => !WHOLE.includes(id as SettingsSection)))
    for (const id of BACK) expect(after).toContain(id)
  })

  it('the panel takes no part of a page that came back, besides Voice Rooms’ Join muted and Keep running', () => {
    const { whole, settingIds } = panelTakes()
    for (const id of WHOLE) expect(whole.has(id), id).toBe(true)
    for (const id of BACK) expect(whole.has(id), id).toBe(false)
    // Rows it takes are Join muted and Keep running (always this computer's
    // own server); Tunnel's account is the cog's.
    const back = new Set(BACK.map(String))
    expect([...settingIds].filter((id) => back.has(id.split('.')[0]))).toEqual(['voice-rooms.join-muted', 'general.keep-daemon-on-quit'])
  })

  it('search leaves out the panel’s pages and rows, and keeps every other row of the pages that came back', () => {
    const back = [...TERMINAL_MANIFEST, ...GENERAL_MANIFEST, ...COMPUTE_MANIFEST, ...TIMER_MANIFEST]
    const entries: SettingEntry[] = [...STYLES_MANIFEST, ...VOICE_MANIFEST, ...back]
    const kept = visibleSettingEntries(entries, { panelOn: true }).map((e) => e.id)
    expect(kept).toEqual(back.map((e) => e.id).filter((id) => id !== 'general.keep-daemon-on-quit'))
  })

  it('Preferences lists Themes, Key Bindings, Voice and Accessibility, and This Device Home Sync, Gardens and Background, in that order', () => {
    expect(COMPUTER_PAGES.map((p) => [p.id, p.group])).toEqual([
      ['themes', 'preferences'],
      ['keybindings', 'preferences'],
      ['voice', 'preferences'],
      ['accessibility', 'preferences'],
      ['home-sync', 'device'],
      ['gardens', 'device'],
      ['background', 'device'],
    ])
  })
})

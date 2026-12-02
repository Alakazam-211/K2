// @vitest-environment jsdom
//
// The Settings cog while the profile panel's switch is on: what the panel
// has whole leaves the cog's nav and search, a split page shows its server
// half, and with the switch off everything is handed back as it was.

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
// Every This computer page present, whatever this test machine is.
vi.mock('@/web/features', async (orig) => {
  const mod = await orig<typeof import('@/web/features')>()
  return { ...mod, webFeatures: { ...mod.webFeatures, permissions: true, computeLocal: true } }
})
vi.mock('@/lib/zen/zen-platform', async (orig) => ({
  ...(await orig<typeof import('@/lib/zen/zen-platform')>()),
  zenAvailable: () => true,
}))

import { settingsNav } from './Settings'
import { cogHalf, panelTakes, visibleSettingEntries, visibleSettingsNav } from './settings-nav-filter'
import type { SettingEntry } from './searchManifest'
import { STYLES_MANIFEST } from './sections/StylesSection'
import { VOICE_MANIFEST } from './sections/VoiceSection'
import { TERMINAL_MANIFEST } from './sections/TerminalSection'
import { GENERAL_MANIFEST } from './sections/GeneralSection'
import { TIMER_MANIFEST } from './sections/TimerSection'
import { COMPUTER_PAGES } from './ProfilePanel/pages-computer'
import type { SettingsSection } from '@/stores/settings'

type Nav = ReturnType<typeof settingsNav>

function leafIds(nav: Nav): string[] {
  return nav.flatMap((b) => (b.kind === 'item' ? [b.id] : b.items.map((i) => i.id ?? `soon:${i.label}`)))
}

const WHOLE: SettingsSection[] = ['styles', 'voice', 'permissions', 'zen-gardens', 'homes-sync']
const SPLIT: SettingsSection[] = ['general', 'terminal', 'keybindings', 'projects', 'compute', 'multiplayer']

describe('the cog with the panel off', () => {
  it('hands the nav back untouched: the same list, every page', () => {
    for (const zenGardens of [true, false]) {
      const nav = settingsNav({ zenGardens, notifications: true })
      expect(visibleSettingsNav(nav, { panelOn: false })).toBe(nav)
      expect(leafIds(visibleSettingsNav(nav, { panelOn: false }))).toEqual(leafIds(settingsNav({ zenGardens, notifications: true })))
    }
  })

  it('hands search back untouched, and shows every page whole', () => {
    const entries = [...STYLES_MANIFEST, ...TERMINAL_MANIFEST]
    expect(visibleSettingEntries(entries, { panelOn: false })).toBe(entries)
    for (const id of [...WHOLE, ...SPLIT]) expect(cogHalf(id, { panelOn: false })).toBeUndefined()
  })
})

describe('the cog with the panel on', () => {
  it('leaves the pages the panel has whole out of the nav, and keeps every other page in order', () => {
    const nav = settingsNav({ zenGardens: true, notifications: true })
    const before = leafIds(nav)
    const after = leafIds(visibleSettingsNav(nav, { panelOn: true }))
    for (const id of WHOLE) {
      expect(before).toContain(id)
      expect(after).not.toContain(id)
    }
    expect(after).toEqual(before.filter((id) => !WHOLE.includes(id as SettingsSection)))
    for (const id of SPLIT) expect(after).toContain(id)
    // Groups keep their titles; an empty one renders nothing as before.
    expect(visibleSettingsNav(nav, { panelOn: true }).filter((b) => b.kind === 'group').length).toBe(
      nav.filter((b) => b.kind === 'group').length,
    )
  })

  it('shows the server half of each split page, and the rest whole', () => {
    for (const id of SPLIT) expect(cogHalf(id, { panelOn: true })).toBe('server')
    for (const id of ['agents', 'timer', 'voice-rooms'] as SettingsSection[]) expect(cogHalf(id, { panelOn: true })).toBeUndefined()
  })

  it('search leaves out the whole pages and the moved rows, and keeps the rest', () => {
    const entries: SettingEntry[] = [...STYLES_MANIFEST, ...VOICE_MANIFEST, ...TERMINAL_MANIFEST, ...GENERAL_MANIFEST, ...TIMER_MANIFEST]
    const kept = visibleSettingEntries(entries, { panelOn: true }).map((e) => e.id)
    expect(kept.filter((id) => id.startsWith('styles.') || id.startsWith('voice.'))).toEqual([])
    for (const gone of ['terminal.font-size', 'terminal.painter', 'general.cli-version', 'general.start-page']) expect(kept).not.toContain(gone)
    for (const stays of ['terminal.font-family', 'terminal.natural-text-editing', 'general.owner-timezone', 'general.reset-all', ...TIMER_MANIFEST.map((e) => e.id)]) {
      expect(kept).toContain(stays)
    }
  })

  it('a page this client lacks takes nothing from the cog', () => {
    const compute = COMPUTER_PAGES.find((p) => p.id === 'compute')!
    expect(panelTakes([compute]).split.has('compute')).toBe(true)
    expect(panelTakes([]).split.has('compute')).toBe(false)
    expect(compute.shown?.()).toBe(true)
  })
})

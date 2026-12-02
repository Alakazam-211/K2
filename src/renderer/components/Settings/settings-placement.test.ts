// @vitest-environment jsdom
// Every Settings nav page has a place once Settings splits: the profile
// panel or the cog, and the lowest role that sees it. The ids come from the
// real nav (settingsNav, every switch both ways) and from its source, so a
// page behind a build switch (Accessibility, the dev lab) is checked too.
import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { settingsNav } from './Settings'
import type { SettingsSection } from '@/stores/settings'
import { SETTINGS_PLACEMENT, placementOf, roleMeets, type MinRole } from './settings-placement'

const src = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'Settings.tsx'), 'utf8')

function navIds(): Set<string> {
  const ids = new Set<string>()
  for (const zenGardens of [true, false]) {
    for (const notifications of [true, false]) {
      for (const block of settingsNav({ zenGardens, notifications })) {
        if (block.kind === 'item') ids.add(block.id)
        else for (const leaf of block.items) if (leaf.id) ids.add(leaf.id)
      }
    }
  }
  // The nav function's own source, and the bot table it reads: ids behind a
  // build switch (webFeatures, import.meta.env.DEV) show up here.
  const from = src.indexOf('export const THIRD_PARTY_BOTS')
  const to = src.indexOf('// ── Main Settings component')
  expect(from).toBeGreaterThan(0)
  expect(to).toBeGreaterThan(from)
  for (const m of src.slice(from, to).matchAll(/\bid: '([a-z0-9-]+)'/g)) ids.add(m[1])
  return ids
}

describe('settings placement', () => {
  it('places every nav page (a new page needs a row in settings-placement.ts)', () => {
    const ids = navIds()
    expect(ids.size).toBeGreaterThan(40)
    const missing = [...ids].filter((id) => placementOf(id as SettingsSection) === undefined)
    expect(missing).toEqual([])
  })

  it('names no page the nav does not have (besides Local Data, which folds into Gardens, and Your profile, the panel’s own)', () => {
    const ids = navIds()
    const extra = Object.keys(SETTINGS_PLACEMENT).filter((id) => !ids.has(id) && id !== 'zen-widget-data' && id !== 'your-profile')
    expect(extra).toEqual([])
  })

  it('Your profile is the panel’s, in its Profile group, for every role, and the cog’s nav never lists it', () => {
    expect(placementOf('your-profile')).toEqual({ side: 'panel', group: 'profile', minRole: 'member' })
    expect(navIds().has('your-profile')).toBe(false)
  })

  it('a panel page or part names its group, and a part moving to the panel leaves a cog part behind', () => {
    for (const [id, p] of Object.entries(SETTINGS_PLACEMENT)) {
      if (!p) continue
      if (p.side === 'panel') {
        expect(['profile', 'preferences', 'device'], id).toContain(p.group)
        continue
      }
      if (!p.parts) continue
      // Notifications' parts split by role only, both in the cog.
      expect(p.parts.some((x) => x.side === 'cog'), id).toBe(true)
      for (const part of p.parts) if (part.side === 'panel') expect(['profile', 'preferences', 'device'], id).toContain(part.group)
    }
  })

  it('only General and Voice Rooms are split: Keep running and Join muted to the panel; Tunnel is the cog’s, whole, the account included', () => {
    const split = Object.entries(SETTINGS_PLACEMENT)
      .filter(([, p]) => p?.side === 'cog' && p.parts?.some((x) => x.side === 'panel'))
      .map(([id]) => id)
    expect(split).toEqual(['general', 'voice-rooms'])
    expect(placementOf('k2-connect')).toEqual({ side: 'cog', minRole: 'admin' })
    const rooms = placementOf('voice-rooms')
    expect(rooms?.side === 'cog' && rooms.parts?.find((x) => x.part === 'join-muted')).toMatchObject({ side: 'panel', group: 'preferences' })
    const general = placementOf('general')
    expect(general?.side === 'cog' && general.parts?.find((x) => x.part === 'keep-running')).toMatchObject({ side: 'panel', group: 'device' })
  })

  it('Preferences is Themes, Key Bindings, Voice and Accessibility; This Device is Home Sync and Gardens; the rest is the cog’s, whole', () => {
    const inGroup = (g: string): string[] =>
      Object.entries(SETTINGS_PLACEMENT)
        .filter(([, p]) => p?.side === 'panel' && p.group === g)
        .map(([id]) => id)
        .sort()
    expect(inGroup('preferences')).toEqual(['keybindings', 'permissions', 'styles', 'voice'])
    expect(inGroup('device')).toEqual(['homes-sync', 'zen-gardens', 'zen-widget-data'])
    // General's only panel part: Keep running, always this computer's own server.
    const general = placementOf('general')
    expect(general?.side === 'cog' ? (general.parts ?? []).filter((x) => x.side === 'panel').map((x) => x.part) : []).toEqual(['keep-running'])
    const back: SettingsSection[] = [
      'terminal', 'projects', 'dictation-lab',
      'compute', 'multiplayer', 'connections', 'app-approvals',
    ]
    for (const id of back) {
      const p = placementOf(id)
      expect(p?.side, id).toBe('cog')
      expect(p?.side === 'cog' ? (p.parts ?? []).filter((x) => x.side === 'panel') : [], id).toEqual([])
    }
    // Everyone keeps the pages that hold their own switches: the saved
    // servers, the preview switches.
    for (const id of ['general', 'terminal', 'compute', 'multiplayer', 'connections'] as SettingsSection[]) {
      expect(placementOf(id)?.minRole, id).toBe('member')
    }
  })

  it('shows Members their pages and hides the rest (presentation only)', () => {
    const member: SettingsSection[] = [
      'notifications', 'projects', 'project-groups', 'tickets', 'getting-started', 'vault', 'llm-tokens', 'agents',
      'terminal', 'code-editor', 'keybindings', 'editors', 'wake-scheduler', 'jobs', 'timer', 'compliance',
      'email-reader-log', 'email-link', 'data', 'sew', 'skin-access',
    ]
    for (const id of member) expect(placementOf(id)?.minRole, id).toBe('member')
    const hidden: SettingsSection[] = [
      'k2-access', 'people', 'user-templates', 'api-tokens', 'permission-cards', 'remote-desktop', 'k2-connect',
      'domains', 'token-usage', 'access-audit', 'email-hosting', 'email-notifications', 'org-chart',
      'local-grokbots', 'app-approvals',
    ]
    for (const id of hidden) expect(placementOf(id)?.minRole, id).not.toBe('member')
    const general = placementOf('general')
    const serverTab = general?.side === 'cog' ? general.parts?.find((x) => x.part === 'server-tab') : undefined
    expect(serverTab?.minRole).toBe('admin')
  })

  it('roleMeets ranks member < admin < owner', () => {
    const roles: MinRole[] = ['member', 'admin', 'owner']
    expect(roles.filter((r) => roleMeets(r, 'admin'))).toEqual(['admin', 'owner'])
    expect(roleMeets(null, 'member')).toBe(true)
    expect(roleMeets(null, 'admin')).toBe(false)
  })
})

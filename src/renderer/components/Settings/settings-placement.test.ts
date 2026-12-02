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
        expect(['profile', 'across', 'computer'], id).toContain(p.group)
        continue
      }
      if (!p.parts) continue
      // Notifications' parts split by role only, both in the cog.
      expect(p.parts.some((x) => x.side === 'cog'), id).toBe(true)
      for (const part of p.parts) if (part.side === 'panel') expect(['profile', 'across', 'computer'], id).toContain(part.group)
    }
  })

  it('splits the mixed pages', () => {
    const mixed: SettingsSection[] = [
      'general',
      'projects',
      'terminal',
      'k2-connect',
      'connections',
      'compute',
      'multiplayer',
      'voice-rooms',
      'app-approvals',
    ]
    for (const id of mixed) {
      const p = placementOf(id)
      expect(p?.side, id).toBe('cog')
      const parts = p?.side === 'cog' ? p.parts ?? [] : []
      expect(parts.some((x) => x.side === 'panel'), id).toBe(true)
      expect(parts.some((x) => x.side === 'cog'), id).toBe(true)
    }
    const account = placementOf('k2-connect')
    expect(account?.side === 'cog' && account.parts?.find((x) => x.part === 'account')).toMatchObject({ side: 'panel', group: 'profile' })
  })

  it('keeps what follows you or stays on this computer in the panel', () => {
    expect(placementOf('styles')).toMatchObject({ side: 'panel', group: 'computer' })
    expect(placementOf('zen-gardens')).toMatchObject({ side: 'panel', group: 'computer' })
    expect(placementOf('voice')).toMatchObject({ side: 'panel', group: 'computer' })
    expect(placementOf('homes-sync')).toMatchObject({ side: 'panel', group: 'across' })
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
      'domains', 'token-usage', 'access-audit', 'email-hosting', 'email-notifications', 'org-chart', 'multiplayer',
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

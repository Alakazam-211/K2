// @vitest-environment jsdom
// The cog's role filter (the Settings split): what each role on the picked
// server sees in the nav and in search, which parts of a page show, the
// foot line and the fallback. Off, everything comes back as given.
import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
import { settingsNav } from './Settings'
import type { SettingsSection } from '@/stores/settings'
import type { SettingEntry } from './searchManifest'
import { GENERAL_MANIFEST } from './sections/GeneralSection'
import { SAVE_IMMEDIATELY_MANIFEST } from './sections/MultiplayerSection'
import { API_TOKENS_MANIFEST } from './sections/ApiTokensSection'
import { TIMER_MANIFEST } from './sections/TimerSection'
import {
  COG_ROLE_OFF,
  cogFootShown,
  cogRoleFrom,
  entriesForRole,
  fallbackSection,
  navForRole,
  partShownForRole,
  type CogRole,
} from './settings-role-filter'
import type { MinRole } from './settings-placement'

const as = (role: MinRole | null, settled = role !== null): CogRole => ({ on: true, role, settled })

function fullNav(): ReturnType<typeof settingsNav> {
  return settingsNav({ zenGardens: true, notifications: true })
}

function ids(nav: ReturnType<typeof settingsNav>): string[] {
  return nav.flatMap((b) => (b.kind === 'item' ? [b.id] : b.items.flatMap((i) => (i.id ? [i.id] : []))))
}

const ADMIN_PAGES: SettingsSection[] = [
  'k2-access',
  'people',
  'user-templates',
  'permission-cards',
  'remote-desktop',
  'k2-connect',
  'domains',
  'token-usage',
  'email-hosting',
  'email-notifications',
  'org-chart',
  'multiplayer',
  'local-grokbots',
  'app-approvals',
]
const OWNER_PAGES: SettingsSection[] = ['api-tokens', 'access-audit']

describe('navForRole', () => {
  it("a Member's nav lacks every admin and owner page; empty groups go", () => {
    const nav = navForRole(fullNav(), as('member'))
    const got = ids(nav)
    for (const id of [...ADMIN_PAGES, ...OWNER_PAGES]) expect(got, id).not.toContain(id)
    for (const id of ['general', 'notifications', 'tickets', 'vault', 'llm-tokens', 'agents', 'timer', 'compliance', 'skin-access']) {
      expect(got, id).toContain(id)
    }
    expect(nav.some((b) => b.kind === 'group' && b.title === '3rd Party Bots')).toBe(false)
    expect(nav.every((b) => b.kind === 'item' || b.items.length > 0)).toBe(true)
  })

  it("an Admin's has the admin pages, not the owner's; an Owner's has everything", () => {
    const admin = ids(navForRole(fullNav(), as('admin')))
    for (const id of ADMIN_PAGES) expect(admin, id).toContain(id)
    for (const id of OWNER_PAGES) expect(admin, id).not.toContain(id)
    expect(ids(navForRole(fullNav(), as('owner')))).toEqual(ids(fullNav()))
  })

  it('a role not read yet sees the Member pages', () => {
    expect(ids(navForRole(fullNav(), as(null)))).toEqual(ids(navForRole(fullNav(), as('member'))))
  })

  it('off, the nav comes back as given (the same list)', () => {
    const nav = fullNav()
    expect(navForRole(nav, COG_ROLE_OFF)).toBe(nav)
  })

  it('General is first for every role', () => {
    for (const role of ['member', 'admin', 'owner', null] as const) {
      expect(ids(navForRole(fullNav(), as(role)))[0]).toBe('general')
    }
  })
})

describe('parts with their own role', () => {
  it("General's Server tab is an Admin's; Reset all and Save every change immediately are the Owner's", () => {
    const shown = (part: [SettingsSection, string]): Array<boolean> =>
      (['member', 'admin', 'owner'] as const).map((r) => partShownForRole(part[0], part[1], r))
    expect(shown(['general', 'server-tab'])).toEqual([false, true, true])
    expect(shown(['general', 'reset-all'])).toEqual([false, false, true])
    expect(shown(['multiplayer', 'save-immediately'])).toEqual([false, false, true])
    expect(shown(['general', 'timezone'])).toEqual([true, true, true])
  })
})

describe('entriesForRole: search follows the nav', () => {
  const all: SettingEntry[] = [...GENERAL_MANIFEST, ...SAVE_IMMEDIATELY_MANIFEST, ...API_TOKENS_MANIFEST, ...TIMER_MANIFEST]
  const has = (entries: SettingEntry[], pred: (e: SettingEntry) => boolean): boolean => entries.some(pred)
  const server = (e: SettingEntry): boolean => e.section === 'general' && e.group === 'Server'

  it('a Member finds neither the Server tab nor Reset all nor any page above their role', () => {
    const got = entriesForRole(all, as('member'))
    expect(has(got, server)).toBe(false)
    expect(has(got, (e) => e.id === 'general.reset-all')).toBe(false)
    expect(has(got, (e) => e.section === 'api-tokens')).toBe(false)
    expect(has(got, (e) => e.id === 'multiplayer.save-immediately')).toBe(false)
    expect(has(got, (e) => e.section === 'timer')).toBe(true)
    expect(has(got, (e) => e.id === 'general.owner-timezone')).toBe(true)
  })

  it('an Admin finds the Server tab, not the Owner-only rows', () => {
    const got = entriesForRole(all, as('admin'))
    expect(has(got, server)).toBe(true)
    expect(has(got, (e) => e.id === 'general.reset-all')).toBe(false)
    expect(has(got, (e) => e.section === 'api-tokens')).toBe(false)
  })

  it('an Owner finds everything; off returns the same list', () => {
    expect(entriesForRole(all, as('owner'))).toEqual(all)
    expect(entriesForRole(all, COG_ROLE_OFF)).toBe(all)
  })
})

describe('the role, the foot line and the fallback', () => {
  const known = (role: 'member' | 'admin' | 'owner') => ({ kind: 'known' as const, role })

  it("this computer's own server is the owner's; a remote is what it said; another server's read doesn't count", () => {
    expect(cogRoleFrom(false, 'local', null)).toBe(COG_ROLE_OFF)
    expect(cogRoleFrom(true, 'local', null)).toEqual({ on: true, role: 'owner', settled: true })
    expect(cogRoleFrom(true, 'h1', { hostKey: 'h1', state: known('admin') })).toEqual({ on: true, role: 'admin', settled: true })
    expect(cogRoleFrom(true, 'h2', { hostKey: 'h1', state: known('admin') })).toEqual({ on: true, role: null, settled: false })
    expect(cogRoleFrom(true, 'h1', { hostKey: 'h1', state: { kind: 'checking' } })).toEqual({ on: true, role: null, settled: false })
  })

  it('the foot line is for a known Member only', () => {
    expect(cogFootShown(as('member'))).toBe(true)
    expect(cogFootShown(as('admin'))).toBe(false)
    expect(cogFootShown(as(null))).toBe(false)
    expect(cogFootShown(COG_ROLE_OFF)).toBe(false)
  })

  it('a hidden page falls back to General once the role is known, and not before', () => {
    expect(fallbackSection('api-tokens', as('member'))).toBe('general')
    expect(fallbackSection('api-tokens', as('admin'))).toBe('general')
    expect(fallbackSection('api-tokens', as('owner'))).toBeNull()
    expect(fallbackSection('k2-access', as(null))).toBeNull()
    expect(fallbackSection('timer', as('member'))).toBeNull()
    expect(fallbackSection('api-tokens', COG_ROLE_OFF)).toBeNull()
  })
})

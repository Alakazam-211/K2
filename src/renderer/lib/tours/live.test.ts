// @vitest-environment jsdom
// The window readers the tours use: the toggle's chord as its own tooltip
// writes it, and the drawers' sides.

import { describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ mac: true, listed: [] as string[], gets: 0, fail: false }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<object>()), isMacPlatform: () => h.mac }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<object>()),
  daemonCliGet: async (_s: unknown, route: string) => {
    h.gets += 1
    if (route !== 'admin-agent/list') throw new Error(`unexpected GET ${route}`)
    if (h.fail) throw new Error('down')
    return { ok: true, agents: h.listed.map((workspace) => ({ workspace })) }
  },
}))

import { drawerOpenFor, drawerSideOf, leadIsAdminAgent, navToggleChord } from './live'
import { parseFirstRunDoc, useFirstRunStore } from '@/stores/first-run'
import { primaryScope } from '@/kessel/server-scope'
import { pageComboLabel } from '@/lib/page-shortcuts'
import { effectiveKeybinding } from '@shared/hotkeys'
import { usePanelsStore } from '@/stores/panels'

describe('live', () => {
  it('the Switch Home / Server chord reads as the toggle’s tooltip writes it', () => {
    for (const mac of [true, false]) {
      h.mac = mac
      const bound = effectiveKeybinding({}, 'toggleNavMode', mac)
      expect(bound).toBeTruthy()
      expect(navToggleChord()).toBe(pageComboLabel(bound as string, mac))
    }
  })

  it('a drawer tab’s side, and whether its drawer is open', () => {
    usePanelsStore.setState({ leftPanelTabs: ['files', 'workspace'], rightPanelTabs: ['history', 'agent'], leftPanelOpen: false, rightPanelOpen: true })
    expect(drawerSideOf('files')).toBe('left')
    expect(drawerSideOf('agent')).toBe('right')
    expect(drawerOpenFor('files')).toBe(false)
    expect(drawerOpenFor('history')).toBe(true)
  })

  it('the lead agent is an admin agent when the admin-agent list names its workspace', async () => {
    const scope = primaryScope()
    const supports = vi.spyOn(scope, 'serverSupports').mockImplementation((f) => f === 'admin-agents-v1')
    const seed = (doc: unknown): void =>
      useFirstRunStore.setState({ entries: { [scope.id]: { doc: parseFirstRunDoc(doc), error: null } } })
    seed({})
    h.gets = 0
    expect(await leadIsAdminAgent()).toBe(false)
    expect(h.gets).toBe(0)
    seed({ kessel: { workspaceId: 'w-lead', name: 'Lead', path: '/w/lead' } })
    h.listed = ['w-other']
    expect(await leadIsAdminAgent()).toBe(false)
    h.listed = ['w-other', 'w-lead']
    expect(await leadIsAdminAgent()).toBe(true)
    h.fail = true
    expect(await leadIsAdminAgent()).toBe(false)
    h.fail = false
    supports.mockImplementation(() => false)
    h.gets = 0
    expect(await leadIsAdminAgent()).toBe(false)
    expect(h.gets).toBe(0)
    supports.mockRestore()
  })
})

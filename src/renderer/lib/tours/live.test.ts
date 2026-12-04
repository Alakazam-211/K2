// @vitest-environment jsdom
// The window readers the tours use: the toggle's chord as its own tooltip
// writes it, and the drawers' sides.

import { describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ mac: true }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<object>()), isMacPlatform: () => h.mac }))

import { drawerOpenFor, drawerSideOf, navToggleChord } from './live'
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
})

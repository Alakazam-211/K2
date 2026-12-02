// @vitest-environment jsdom
//
// Key Bindings in the profile panel (the Settings split's switch on): a
// This computer page, whole; the cog no longer lists it and an open of it
// lands in the panel. The header says where the shortcuts are kept: this
// device with the switch on, this server with it off (as before).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    label: 'main',
    listen: async () => () => undefined,
    onResized: async () => () => undefined,
    onFocusChanged: async () => () => undefined,
  }),
}))
vi.mock('@/lib/daemon-settings', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-settings')>()),
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => ({})),
}))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
}))

import { cleanup, render } from '@testing-library/react'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { PRODUCT_NAME } from '@/lib/brand'
import { useSettingsStore } from '@/stores/settings'
import { PROFILE_PANEL_FLAG } from '../profile-panel-flag'
import { profilePanelNav } from '../profile-panel-pages'
import { settingsNav } from '../../Settings'
import { visibleSettingsNav, visibleSettingEntries } from '../../settings-nav-filter'
import { panelTargetFor } from '../../settings-open-router'
import { KEYBINDINGS_MANIFEST } from '../../sections/KeybindingsSection'
import KeybindingsPage from './KeybindingsPage'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

type Nav = ReturnType<typeof settingsNav>
const leafIds = (nav: Nav): string[] => nav.flatMap((b) => (b.kind === 'item' ? [b.id] : b.items.map((i) => i.id ?? '')))
const rowIds = (): string[] => Array.from(document.querySelectorAll('[data-settings-id]')).map((el) => el.getAttribute('data-settings-id') ?? '')
const header = (): string => document.querySelector('[data-testid="keybindings-page"] header p')?.textContent ?? ''

beforeEach(() => {
  useSettingsStore.setState({ keybindings: {} })
})
// The switch is on by default: each test starts with it off (a stored '0'),
// as these were written, and turns it on itself.
beforeEach(() => {
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
})

afterEach(() => {
  cleanup()
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
  window.localStorage.clear()
})

describe('Key Bindings moves to This computer', () => {
  it('the cog lists Key Bindings with the switch off, and not with it on; its search leaves the rows out', () => {
    const nav = settingsNav({ zenGardens: true, notifications: true })
    expect(leafIds(visibleSettingsNav(nav, { panelOn: false }))).toContain('keybindings')
    expect(leafIds(visibleSettingsNav(nav, { panelOn: true }))).not.toContain('keybindings')
    expect(visibleSettingEntries(KEYBINDINGS_MANIFEST, { panelOn: true })).toEqual([])
    expect(visibleSettingEntries(KEYBINDINGS_MANIFEST, { panelOn: false })).toBe(KEYBINDINGS_MANIFEST)
  })

  it('the panel has it in its Preferences group, and an open of the page or a shortcut row lands there', () => {
    const preferences = profilePanelNav().find((g) => g.id === 'preferences')
    expect(preferences?.pages.find((p) => p.id === 'keybindings')?.label).toBe('Key Bindings')
    expect(panelTargetFor('keybindings')).toEqual({ pageId: 'keybindings' })
    expect(panelTargetFor('keybindings', 'keybindings.openMobile')).toEqual({ pageId: 'keybindings', rowId: 'keybindings.openMobile' })
    expect(panelTargetFor('keybindings', 'keybindings.reset-all')).toEqual({ pageId: 'keybindings', rowId: 'keybindings.reset-all' })
  })

  it('the page is whole: the layout, every shortcut and Reset all', () => {
    setLocalFlag(PROFILE_PANEL_FLAG, true, true)
    render(<KeybindingsPage />)
    const ids = rowIds()
    for (const id of ['keybindings.shortcut-layout', 'keybindings.reset-all', 'keybindings.openMobile', 'keybindings.newTab']) expect(ids).toContain(id)
    expect(document.querySelector('[data-testid="keys-reset"]')).not.toBeNull()
  })

  it('switch on: kept on this device, the same on every server', () => {
    setLocalFlag(PROFILE_PANEL_FLAG, true, true)
    render(<KeybindingsPage />)
    expect(header()).toContain(`Shortcuts for ${PRODUCT_NAME}, kept on this device. They’re the same on every server.`)
    expect(header()).not.toContain('saved on this server')
  })

  it('switch off: the words are as before', () => {
    render(<KeybindingsPage />)
    expect(header()).toContain(`Shortcuts for ${PRODUCT_NAME}, saved on this server.`)
    expect(header()).not.toContain('this device')
  })
})

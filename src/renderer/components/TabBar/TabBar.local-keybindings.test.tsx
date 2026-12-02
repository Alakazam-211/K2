// @vitest-environment jsdom
// Shortcuts kept on this device (the Settings split's switch on): the tab
// bar's + menu and the ⌘⇧M handler (openMobile) follow this device's
// binding, not the server's, after a real settings read; off, the server's.

const setPlatform = vi.hoisted(() => {
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})
void setPlatform

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent } from '@testing-library/react'

const io = vi.hoisted(() => ({ server: { openMobile: 'Meta+Ctrl+M' } as Record<string, string> }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
vi.mock('@/lib/daemon-settings', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-settings')>()),
  settingsGet: vi.fn(async () => ({ terminal: {}, keybindings: { ...io.server }, projectSettings: {}, editor: {} })),
  settingsUpdate: vi.fn(async () => ({ terminal: {}, keybindings: { ...io.server }, projectSettings: {}, editor: {} })),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const actual = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
  return {
    ...actual,
    daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
      if (route === 'git/info') return { isRepo: false, currentBranch: 'main', ahead: 0, behind: 0, changedFiles: 0, untrackedFiles: 0 }
      throw new Error(`unexpected GET ${route}`)
    }),
    daemonCliPost: vi.fn(async () => ({})),
  }
})

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

import ContextMenu from '@/components/ContextMenu/ContextMenu'
import { TabBar } from '@/components/TabBar/TabBar'
import { useTerminalShortcuts } from '@/hooks/useTerminalShortcuts'
import { __resetServerScopesForTests, noteServerVersion } from '@/kessel/server-scope'
import { useContextMenuStore } from '@/stores/context-menu'
import { __resetGitChangesForTests } from '@/stores/git-changes'
import { usePresetsStore } from '@/stores/presets'
import { primaryRoom } from '@/stores/room'
import { useSettingsStore } from '@/stores/settings'
import { useTabsStore, type Tab } from '@/stores/tabs'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { setLocalFlag } from '@/lib/editor/local-flag'
import { PROFILE_PANEL_FLAG } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import { LS_KEYBINDINGS, __resetLocalKeybindingsForTests } from '@/lib/local-keybindings'
import { formatKeyCombo } from '@shared/hotkeys'

const realFetch = usePresetsStore.getState().fetchPresets

function resetTabs(): void {
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0, activeWorkspaceKey: null })
}

function Shortcuts(): null {
  useTerminalShortcuts(primaryRoom(), '/w/docs')
  return null
}

function renderBar(): void {
  renderInPrimaryRoom(
    <>
      <TabBar cwd="/w/docs" groupIndex={0} />
      <ContextMenu />
      <Shortcuts />
    </>,
  )
}

async function openPlus(): Promise<void> {
  const add = document.querySelector('[data-tab-add]') as HTMLButtonElement | null
  if (!add) throw new Error('no + button')
  await act(async () => {
    fireEvent.click(add)
  })
  await act(async () => {
    for (let i = 0; i < 5; i++) await Promise.resolve()
  })
}

const mobileChord = (): string | undefined => useContextMenuStore.getState().items.find((i) => i.id === 'mobile')?.shortcut

function mobileTabs(): Tab[] {
  return useTabsStore.getState().tabs.filter((t) => Array.from(t.paneGroups.values()).some((pg) => pg.items.some((i) => i.type === 'mobile')))
}

beforeEach(() => {
  window.localStorage.clear()
  __resetLocalKeybindingsForTests()
  __resetServerScopesForTests()
  __resetGitChangesForTests()
  resetTabs()
  usePresetsStore.setState({ presets: [], fetchPresets: vi.fn(async () => {}) })
  useSettingsStore.setState({ keybindings: {} })
  useContextMenuStore.getState().close()
  noteServerVersion('local', '0.46.6', ['mobile-sim-v1'])
})

// The switch is on by default: each test starts with it off (a stored '0'),
// as these were written, and turns it on itself.
beforeEach(() => {
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
})

afterEach(() => {
  cleanup()
  useContextMenuStore.getState().close()
  resetTabs()
  usePresetsStore.setState({ presets: [], fetchPresets: realFetch })
  setLocalFlag(PROFILE_PANEL_FLAG, false, true)
  window.localStorage.clear()
  useSettingsStore.setState({ keybindings: {} })
  __resetServerScopesForTests()
})

describe('the tab bar reads the bindings in force', () => {
  it("switch on: this device's ⌘⌥M, not the server's, in the + menu and the key", async () => {
    setLocalFlag(PROFILE_PANEL_FLAG, true, true)
    window.localStorage.setItem(LS_KEYBINDINGS, JSON.stringify({ openMobile: 'Meta+Alt+M' }))
    await act(async () => {
      await useSettingsStore.getState().fetchSettings()
    })
    renderBar()
    await openPlus()
    expect(mobileChord()).toBe('⌘⌥M')
    useContextMenuStore.getState().close()
    act(() => {
      fireEvent.keyDown(window, { key: 'M', code: 'KeyM', metaKey: true, ctrlKey: true })
    })
    expect(mobileTabs()).toHaveLength(0)
    act(() => {
      fireEvent.keyDown(window, { key: 'M', code: 'KeyM', metaKey: true, altKey: true })
    })
    expect(mobileTabs()).toHaveLength(1)
  })

  it("switch off: the server's own chord", async () => {
    window.localStorage.setItem(LS_KEYBINDINGS, JSON.stringify({ openMobile: 'Meta+Alt+M' }))
    await act(async () => {
      await useSettingsStore.getState().fetchSettings()
    })
    renderBar()
    await openPlus()
    expect(mobileChord()).toBe(formatKeyCombo('Meta+Ctrl+M', true))
    useContextMenuStore.getState().close()
    act(() => {
      fireEvent.keyDown(window, { key: 'M', code: 'KeyM', metaKey: true, altKey: true })
    })
    expect(mobileTabs()).toHaveLength(0)
    act(() => {
      fireEvent.keyDown(window, { key: 'M', code: 'KeyM', metaKey: true, ctrlKey: true })
    })
    expect(mobileTabs()).toHaveLength(1)
  })
})

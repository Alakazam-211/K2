// @vitest-environment jsdom
//
// Profile panel → This computer: each page shows the rows kept on this
// computer and not the ones saved on the server; each page's `takes` agree
// with the placement map; and the cog's half of a split page shows the rest.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-settings', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-settings')>()),
  settingsGet: vi.fn(async () => ({})),
  settingsUpdate: vi.fn(async () => ({})),
}))

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { ProfilePanelContext, type ProfilePanelActions } from '../profile-panel-context'
import { COMPUTER_PAGES } from '../pages-computer'
import { SETTINGS_PLACEMENT } from '../../settings-placement'
import { useSettingsStore } from '@/stores/settings'
import type { SettingEntry } from '../../searchManifest'
import { GENERAL_MANIFEST } from '../../sections/GeneralSection'
import { TERMINAL_MANIFEST, TerminalSection } from '../../sections/TerminalSection'
import { KEYBINDINGS_MANIFEST, KeybindingsSection } from '../../sections/KeybindingsSection'
import { WORKSPACE_SETTINGS_MANIFEST, WorkspaceBehaviorRows } from '../../sections/WorkspaceSettingsPage'
import { COMPUTE_MANIFEST } from '../../sections/ComputeSection'
import { EDITOR_PREVIEW_MANIFEST } from '@/components/Editor/EditorPreviewSwitch'
import TerminalDisplayPage from './TerminalDisplayPage'
import WorkspacesViewPage from './WorkspacesViewPage'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const panel = { close: vi.fn(), openServerSettings: vi.fn(), openOwnProfile: vi.fn() }

function inPanel(node: React.ReactNode): void {
  const actions: ProfilePanelActions = { serverName: 'This computer', ...panel }
  render(<ProfilePanelContext.Provider value={actions}>{node}</ProfilePanelContext.Provider>)
}

function ids(): string[] {
  return Array.from(document.querySelectorAll('[data-settings-id]')).map((el) => el.getAttribute('data-settings-id') ?? '')
}

const TERMINAL_LOCAL = ['terminal.font-size', 'terminal.line-height', 'terminal.char-tracking', 'terminal.painter', 'terminal.link-click-mode', 'terminal.open-links-in-split']
const TERMINAL_SERVER = ['terminal.font-family', 'terminal.natural-text-editing']
const VIEW_LOCAL = ['general.workspace-switch-focus', 'general.new-agent-view', 'general.thread-text-width', 'general.link-previews-send', 'general.remote-rooms-preview']
const VIEW_SERVER = ['general.active-window-hours', 'projects.focus-groups', 'general.completion-sound', 'general.completion-sound-choice', 'general.completion-sound-volume']

beforeEach(() => {
  panel.openServerSettings.mockReset()
  useSettingsStore.setState({ activeSection: 'general' })
})
afterEach(() => cleanup())

describe('This computer pages: takes', () => {
  const manifests: SettingEntry[] = [
    ...GENERAL_MANIFEST,
    ...TERMINAL_MANIFEST,
    ...KEYBINDINGS_MANIFEST,
    ...WORKSPACE_SETTINGS_MANIFEST,
    ...COMPUTE_MANIFEST,
    ...EDITOR_PREVIEW_MANIFEST,
  ]

  it('every take is a page or part the placement map sends to This computer', () => {
    const takes = COMPUTER_PAGES.flatMap((p) => p.takes ?? [])
    expect(takes.length).toBeGreaterThan(0)
    for (const take of takes) {
      const place = SETTINGS_PLACEMENT[take.section]
      if (!take.part) {
        expect([take.section, place?.side, place?.side === 'panel' ? place.group : null]).toEqual([take.section, 'panel', 'computer'])
        continue
      }
      expect(place?.side, take.section).toBe('cog')
      const part = place?.side === 'cog' ? place.parts?.find((p) => p.part === take.part) : undefined
      expect([take.section, take.part, part?.side, part?.side === 'panel' ? part.group : null]).toEqual([take.section, take.part, 'panel', 'computer'])
    }
  })

  it("every moved search id is a real row of that take's page", () => {
    for (const take of COMPUTER_PAGES.flatMap((p) => p.takes ?? [])) {
      for (const id of take.settingIds ?? []) {
        expect([id, manifests.find((e) => e.id === id)?.section]).toEqual([id, take.section])
      }
    }
  })
})

describe('This computer → Terminal display', () => {
  it('shows size, spacing, the GPU, links and Workspace numbers; not the font, Mac shortcuts or key bindings', () => {
    inPanel(<TerminalDisplayPage />)
    const shown = ids()
    for (const id of [...TERMINAL_LOCAL, 'keybindings.shortcut-layout']) expect(shown).toContain(id)
    for (const id of TERMINAL_SERVER) expect(shown).not.toContain(id)
    expect(document.querySelector('[data-testid="keys-reset"]')).toBeNull()
    expect(document.querySelector('[data-testid="keys-navigation"]')).toBeNull()
    expect(document.querySelector('h2')?.textContent).toBe('Terminal display')
  })

  it('links to the font and shortcuts in the cog: closes the panel onto Settings → Terminal', () => {
    inPanel(<TerminalDisplayPage />)
    act(() => void fireEvent.click(document.querySelector('[data-cog-link="terminal"]') as HTMLElement))
    expect(useSettingsStore.getState().activeSection).toBe('terminal')
    expect(panel.openServerSettings).toHaveBeenCalledTimes(1)
  })

  it("the cog's Terminal and Key Bindings show the rest, and the whole pages are unchanged", () => {
    render(<TerminalSection only="server" />)
    let shown = ids()
    for (const id of TERMINAL_SERVER) expect(shown).toContain(id)
    for (const id of TERMINAL_LOCAL) expect(shown).not.toContain(id)
    cleanup()
    render(<KeybindingsSection only="server" />)
    expect(ids()).not.toContain('keybindings.shortcut-layout')
    expect(ids()).toContain('keybindings.reset-all')
    cleanup()
    render(
      <>
        <TerminalSection />
        <KeybindingsSection />
      </>,
    )
    shown = ids()
    for (const id of [...TERMINAL_LOCAL, ...TERMINAL_SERVER, 'keybindings.shortcut-layout', 'keybindings.reset-all']) expect(shown).toContain(id)
  })
})

describe('This computer → Workspaces / Agents', () => {
  it('shows the view preferences, not the Active bar, Focus Groups or the sound', () => {
    inPanel(<WorkspacesViewPage />)
    const shown = ids()
    for (const id of VIEW_LOCAL) expect(shown).toContain(id)
    for (const id of VIEW_SERVER) expect(shown).not.toContain(id)
    act(() => void fireEvent.click(document.querySelector('[data-cog-link="agent-skills"]') as HTMLElement))
    expect(useSettingsStore.getState().activeSection).toBe('projects')
    expect(useSettingsStore.getState().projectsPage).toBe('workspace-settings')
    expect(panel.openServerSettings).toHaveBeenCalledTimes(1)
  })

  it("the cog's Workspace settings show the rest; the whole list is unchanged", () => {
    render(<WorkspaceBehaviorRows only="server" />)
    let shown = ids()
    for (const id of VIEW_SERVER) expect(shown).toContain(id)
    for (const id of VIEW_LOCAL) expect(shown).not.toContain(id)
    cleanup()
    render(<WorkspaceBehaviorRows />)
    shown = ids()
    for (const id of [...VIEW_SERVER, ...VIEW_LOCAL]) expect(shown).toContain(id)
  })
})

// @vitest-environment jsdom
//
// The profile panel's Client Preferences (the owner's shape, 12-02): only
// Home Sync, Themes, Voice (with Voice Rooms’ Join muted), Key Bindings,
// Accessibility, Gardens and Background (desktop only), kept on this computer whichever server the window is on. A
// client without Accessibility or Gardens skips them. Every other page is
// the Settings cog's again, and there is no Across your servers group.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const client = vi.hoisted(() => ({ zen: true, permissions: true }))
const prefs = vi.hoisted(() => ({ joinMuted: false, set: [] as Array<Record<string, unknown>> }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/web/features', async (orig) => {
  const mod = await orig<typeof import('@/web/features')>()
  const webFeatures = new Proxy(mod.webFeatures, {
    get: (t, k) => (k === 'permissions' ? client.permissions : k === 'computeLocal' ? true : Reflect.get(t, k)),
  })
  return { ...mod, webFeatures }
})
vi.mock('@/lib/zen/zen-platform', async (orig) => ({
  ...(await orig<typeof import('@/lib/zen/zen-platform')>()),
  zenAvailable: () => client.zen,
}))
// Join muted's store: this computer's voice prefs.
vi.mock('@/stores/voice', async (orig) => {
  const mod = await orig<typeof import('@/stores/voice')>()
  return {
    ...mod,
    useVoice: (sel: (s: { prefs: { joinMuted: boolean } }) => unknown) => sel({ prefs: { joinMuted: prefs.joinMuted } }),
    voice: {
      ...mod.voice,
      setPrefs: (p: Record<string, unknown>) => {
        prefs.set.push(p)
      },
    },
  }
})
// The pages' own content has its own tests; Voice is real (with Join muted)
// but its Voice section stands in.
vi.mock('./pages/OwnProfilePage', () => ({ default: () => <div data-testid="own-profile-stub" /> }))
vi.mock('./pages/HomeSyncPage', () => ({ default: () => <div data-testid="home-sync-stub" /> }))
vi.mock('./pages/ThemesPage', () => ({ default: () => <div data-testid="themes-stub" /> }))
vi.mock('../sections/VoiceSection', async (orig) => ({
  ...(await orig<typeof import('../sections/VoiceSection')>()),
  VoiceSection: () => <div data-testid="voice-stub" />,
}))
vi.mock('./pages/KeybindingsPage', () => ({ default: () => <div data-testid="keybindings-stub" /> }))
vi.mock('./pages/BackgroundPage', () => ({ default: () => <div data-testid="background-stub" /> }))
vi.mock('./pages/AccessibilityPage', () => ({ default: () => <div data-testid="accessibility-stub" /> }))
vi.mock('./pages/GardensPage', () => ({ default: () => <div data-testid="gardens-stub" /> }))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import ProfilePanel from './ProfilePanel'
import { COMPUTER_GROUP_LABEL } from './profile-panel-pages'
import { panelTargetFor } from '../settings-open-router'
import { COMPUTER_PAGES } from './pages-computer'
import { SETTINGS_PLACEMENT } from '../settings-placement'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

beforeEach(() => {
  client.zen = true
  client.permissions = true
  prefs.joinMuted = false
  prefs.set = []
})
afterEach(cleanup)

function open(): HTMLElement {
  render(<ProfilePanel serverName="This computer" onClose={vi.fn()} onOpenServerSettings={vi.fn()} />)
  return screen.getByTestId('profile-panel')
}

function rows(panel: HTMLElement): Array<[string | null, string | null]> {
  const group = panel.querySelector<HTMLElement>('[data-profile-group="computer"]')!
  return Array.from(group.querySelectorAll<HTMLElement>('[data-profile-nav]')).map((r) => [r.getAttribute('data-profile-nav'), r.textContent])
}

const ALL: Array<[string, string]> = [
  ['home-sync', 'Home Sync'],
  ['themes', 'Themes'],
  ['voice', 'Voice'],
  ['keybindings', 'Key Bindings'],
  ['accessibility', 'Accessibility'],
  ['gardens', 'Gardens'],
  ['background', 'Background'],
]

describe('Client Preferences', () => {
  it('is the group’s new name, with its line', () => {
    expect(COMPUTER_GROUP_LABEL).toEqual({ title: 'Client Preferences', hint: "Kept on this computer, whichever server you're on." })
  })

  it('lists exactly Home Sync, Themes, Voice, Key Bindings, Accessibility, Gardens and Background, under that name; no Across group', () => {
    const panel = open()
    const group = panel.querySelector<HTMLElement>('[data-profile-group="computer"]')!
    expect(group.firstElementChild?.textContent).toBe('Client Preferences')
    expect(group.querySelector('[data-profile-group-hint]')?.textContent).toBe("Kept on this computer, whichever server you're on.")
    expect(rows(panel)).toEqual(ALL)
    expect(panel.querySelector('[data-profile-group="across"]')).toBeNull()
    expect(Array.from(panel.querySelectorAll('[data-profile-group]')).map((g) => g.getAttribute('data-profile-group'))).toEqual(['profile', 'computer'])
    for (const gone of ['computer-general', 'terminal-display', 'workspaces-view', 'compute', 'previews', 'connected-servers', 'app-approvals', 'your-computers']) {
      expect(panel.querySelector(`[data-profile-nav="${gone}"]`), gone).toBeNull()
    }
    // Their links land on them.
    expect(panelTargetFor('permissions')).toEqual({ pageId: 'accessibility' })
    expect(panelTargetFor('keybindings')).toEqual({ pageId: 'keybindings' })
    expect(panelTargetFor('general', 'general.keep-daemon-on-quit')).toEqual({ pageId: 'background', rowId: 'general.keep-daemon-on-quit' })
    expect(panelTargetFor('general')).toBeNull()
    expect(panelTargetFor('zen-gardens')).toEqual({ pageId: 'gardens' })
    expect(panelTargetFor('zen-widget-data')).toEqual({ pageId: 'gardens' })
  })

  it('without Gardens (web, Windows): skips it, and Gardens links stay with the cog', () => {
    client.zen = false
    expect(rows(open())).toEqual(ALL.filter(([id]) => id !== 'gardens'))
    expect(panelTargetFor('zen-gardens')).toBeNull()
    expect(panelTargetFor('data-sources')).toBeNull()
  })

  it('without Accessibility: skips it', () => {
    client.permissions = false
    expect(rows(open())).toEqual(ALL.filter(([id]) => id !== 'accessibility'))
    expect(panelTargetFor('permissions')).toBeNull()
  })

  it('without either: Home Sync, Themes, Voice, Key Bindings and Background', () => {
    client.zen = false
    client.permissions = false
    expect(rows(open()).map(([id]) => id)).toEqual(['home-sync', 'themes', 'voice', 'keybindings', 'background'])
  })

  it('each row opens its page', async () => {
    const panel = open()
    for (const [id, stub] of [
      ['home-sync', 'home-sync-stub'],
      ['themes', 'themes-stub'],
      ['voice', 'voice-stub'],
      ['keybindings', 'keybindings-stub'],
      ['accessibility', 'accessibility-stub'],
      ['gardens', 'gardens-stub'],
      ['background', 'background-stub'],
    ]) {
      act(() => void fireEvent.click(panel.querySelector(`[data-profile-nav="${id}"]`) as HTMLElement))
      expect(await screen.findByTestId(stub)).not.toBeNull()
    }
  })
})

describe('takes', () => {
  it('every whole page a Client Preferences page takes is one the placement map sends to it', () => {
    for (const take of COMPUTER_PAGES.flatMap((p) => p.takes ?? []).filter((t) => !t.part)) {
      const place = SETTINGS_PLACEMENT[take.section]
      expect([take.section, place?.side, place?.side === 'panel' ? place.group : null]).toEqual([take.section, 'panel', 'computer'])
    }
    expect(COMPUTER_PAGES.find((p) => p.id === 'keybindings')?.takes).toEqual([{ section: 'keybindings' }])
  })
})

describe('Voice page', () => {
  it('shows Voice, then Join muted; turning it on sets this computer’s pref', async () => {
    const panel = open()
    act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="voice"]') as HTMLElement))
    const voiceStub = await screen.findByTestId('voice-stub')
    const toggle = screen.getByTestId('voice-join-muted')
    expect(voiceStub.compareDocumentPosition(toggle) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(panel.querySelector('[data-settings-id="voice-rooms.join-muted"]')?.textContent).toContain('Join with my microphone off')
    act(() => void fireEvent.click(toggle))
    expect(prefs.set).toEqual([{ joinMuted: true }])
  })
})

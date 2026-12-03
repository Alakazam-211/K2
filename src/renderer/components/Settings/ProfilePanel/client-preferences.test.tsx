// @vitest-environment jsdom
//
// The profile panel's Preferences and This Device groups (the owner's
// shape, 12-02): Preferences is Notifications, Themes, Key Bindings, Voice
// (with Voice Rooms' Join muted) and Accessibility; This Device is Home
// Sync, Gardens and Background (desktop only). Kept on this device
// whichever server the window is on. No line under either heading.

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
vi.mock('./pages/NotificationsPage', () => ({ default: () => <div data-testid="notifications-stub" /> }))
vi.mock('./pages/BackgroundPage', () => ({ default: () => <div data-testid="background-stub" /> }))
vi.mock('./pages/AccessibilityPage', () => ({ default: () => <div data-testid="accessibility-stub" /> }))
vi.mock('./pages/GardensPage', () => ({ default: () => <div data-testid="gardens-stub" /> }))

import { act, cleanup, fireEvent, render, screen, configure } from '@testing-library/react'
// The panel's pages load lazily; a busy test node can take over a second
// to resolve the first one (the AgentChatPane and PdfTab tests do the same).
configure({ asyncUtilTimeout: 5_000 })
import ProfilePanel from './ProfilePanel'
import { PANEL_GROUP_TITLES, PROFILE_PANEL_GROUPS } from './profile-panel-pages'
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

/** The Preferences and This Device rows, in nav order (Notifications,
 *  Preferences' first page, is from the Profile file and stubbed out here). */
function rows(panel: HTMLElement): Array<[string | null, string | null]> {
  const groups = ['preferences', 'device'].map((g) => panel.querySelector<HTMLElement>(`[data-profile-group="${g}"]`)!)
  return groups
    .flatMap((group) => Array.from(group.querySelectorAll<HTMLElement>('[data-profile-nav]')))
    .map((r) => [r.getAttribute('data-profile-nav'), r.textContent] as [string | null, string | null])
    .filter(([id]) => id !== 'notifications')
}

const ALL: Array<[string, string]> = [
  ['themes', 'Themes'],
  ['keybindings', 'Key Bindings'],
  ['voice', 'Voice'],
  ['accessibility', 'Accessibility'],
  ['home-sync', 'Home Sync'],
  ['gardens', 'Gardens'],
  ['background', 'Background'],
]

describe('Preferences and This Device', () => {
  it('are the groups after Profile, in that order, with no line under any heading', () => {
    expect(PROFILE_PANEL_GROUPS.map((g) => [g.id, g.title])).toEqual([
      ['profile', 'Profile'],
      ['preferences', 'Preferences'],
      ['device', 'This Device'],
    ])
    expect(PANEL_GROUP_TITLES).toEqual({ profile: 'Profile', preferences: 'Preferences', device: 'This Device' })
  })

  it('Preferences: Notifications, Themes, Key Bindings, Voice, Accessibility; This Device: Home Sync, Gardens, Background; no Across group', () => {
    const panel = open()
    const prefsGroup = panel.querySelector<HTMLElement>('[data-profile-group="preferences"]')!
    const device = panel.querySelector<HTMLElement>('[data-profile-group="device"]')!
    expect(prefsGroup.firstElementChild?.textContent).toBe('Preferences')
    expect(device.firstElementChild?.textContent).toBe('This Device')
    expect(Array.from(prefsGroup.querySelectorAll('[data-profile-nav]')).map((r) => r.getAttribute('data-profile-nav'))).toEqual([
      'notifications', 'themes', 'keybindings', 'voice', 'accessibility',
    ])
    expect(Array.from(device.querySelectorAll('[data-profile-nav]')).map((r) => r.getAttribute('data-profile-nav'))).toEqual([
      'home-sync', 'gardens', 'background',
    ])
    expect(panel.querySelector('[data-profile-group-hint]')).toBeNull()
    expect(rows(panel)).toEqual(ALL)
    expect(panel.querySelector('[data-profile-group="across"]')).toBeNull()
    expect(Array.from(panel.querySelectorAll('[data-profile-group]')).map((g) => g.getAttribute('data-profile-group'))).toEqual(['profile', 'preferences', 'device'])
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

  it('without either: Themes, Key Bindings, Voice, Home Sync and Background', () => {
    client.zen = false
    client.permissions = false
    expect(rows(open()).map(([id]) => id)).toEqual(['themes', 'keybindings', 'voice', 'home-sync', 'background'])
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
  it('every whole page a Preferences or This Device page takes is one the placement map sends to that group', () => {
    for (const page of COMPUTER_PAGES) {
      for (const take of (page.takes ?? []).filter((t) => !t.part)) {
        const place = SETTINGS_PLACEMENT[take.section]
        expect([take.section, place?.side, place?.side === 'panel' ? place.group : null]).toEqual([take.section, 'panel', page.group])
      }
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

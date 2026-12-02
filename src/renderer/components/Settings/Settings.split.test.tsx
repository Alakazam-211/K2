// @vitest-environment jsdom
//
// The Settings cog through the real router, with the profile panel's switch
// on and off: on, the pages the panel has whole leave the nav and search,
// and a split page shows only its server rows; off, the nav and pages are
// exactly as before. The daemon and Tauri are faked at the edges.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    label: 'main',
    startDragging: async () => undefined,
    isMaximized: async () => false,
    maximize: async () => undefined,
    unmaximize: async () => undefined,
    minimize: async () => undefined,
    close: async () => undefined,
    listen: async () => () => undefined,
    onResized: async () => () => undefined,
    onFocusChanged: async () => () => undefined,
  }),
}))
vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const mod = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return {
    ...mod,
    daemonCliGet: vi.fn(async () => ({})),
    daemonCliPost: vi.fn(async () => ({})),
  }
})

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useSettingsStore, type SettingsSection } from '@/stores/settings'
import Settings, { settingsNav } from './Settings'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

async function openCog(section: SettingsSection, panelOn: boolean): Promise<void> {
  window.localStorage.setItem(PROFILE_PANEL_FLAG, panelOn ? '1' : '0')
  useSettingsStore.setState({ settingsOpen: true, activeSection: section })
  render(<Settings />)
  await act(async () => {
    await Promise.resolve()
  })
}

function navIds(): string[] {
  return Array.from(document.querySelectorAll('[data-settings-nav]')).map((el) => el.getAttribute('data-settings-nav') ?? '')
}

function rowIds(): string[] {
  return Array.from(document.querySelectorAll('[data-settings-id]')).map((el) => el.getAttribute('data-settings-id') ?? '')
}

function results(query: string): string[] {
  fireEvent.keyDown(window, { key: 'f', metaKey: true })
  fireEvent.change(screen.getByPlaceholderText(/Search settings/), { target: { value: query } })
  return Array.from(document.querySelectorAll('[data-result-index]')).map((el) => el.textContent ?? '')
}

/** What the nav draws for these switches: every shown page, in order. */
function drawn(zenGardens: boolean, notifications: boolean): string[] {
  return settingsNav({ zenGardens, notifications }).flatMap((b) =>
    b.kind === 'item' ? [b.id] : b.items.filter((i) => !i.hide && !i.soon && i.id).map((i) => i.id as string),
  )
}

const MOVED_WHOLE = ['styles', 'voice', 'permissions', 'zen-gardens', 'homes-sync']

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn()
})
afterEach(() => {
  cleanup()
  window.localStorage.clear()
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
})

describe('the cog with the panel switch off', () => {
  it('draws the full nav, exactly as the nav list says', async () => {
    await openCog('timer', false)
    const off = navIds()
    expect(off).toEqual(drawn(off.includes('zen-gardens'), off.includes('notifications')))
    expect(off).toContain('styles')
    expect(off).toContain('voice')
  })

  it('shows Terminal and Key Bindings whole, and search finds their rows', async () => {
    await openCog('terminal', false)
    for (const id of ['terminal.font-family', 'terminal.font-size', 'terminal.painter']) expect(rowIds()).toContain(id)
    expect(results('Letter spacing').some((t) => t.includes('Letter spacing'))).toBe(true)
    cleanup()
    await openCog('keybindings', false)
    expect(rowIds()).toContain('keybindings.shortcut-layout')
  })
})

describe('the cog with the panel switch on', () => {
  it('leaves the panel’s whole pages out of the nav and keeps the rest in order', async () => {
    await openCog('timer', false)
    const off = navIds()
    cleanup()
    await openCog('timer', true)
    const on = navIds()
    for (const id of ['styles', 'voice']) expect(on).not.toContain(id)
    // Your profile is the panel's first page, never the cog's: General heads it.
    expect(on).not.toContain('your-profile')
    expect(on[0]).toBe('general')
    expect(on).toEqual(off.filter((id) => !MOVED_WHOLE.includes(id)))
    for (const id of ['general', 'terminal', 'keybindings', 'projects', 'compute', 'multiplayer']) expect(on).toContain(id)
  })

  it('a cog left at Your profile (no avatar took the link) shows no profile and lands on General', async () => {
    await openCog('your-profile', true)
    expect(document.querySelector('[data-testid="your-profile"]')).toBeNull()
    expect(useSettingsStore.getState().activeSection).toBe('general')
    expect(document.querySelector('[data-settings-nav="general"]')?.getAttribute('aria-current')).toBe('page')
  })

  it('shows only the server rows of Terminal and Key Bindings', async () => {
    await openCog('terminal', true)
    const shown = rowIds()
    for (const id of ['terminal.font-family', 'terminal.natural-text-editing']) expect(shown).toContain(id)
    for (const id of ['terminal.font-size', 'terminal.line-height', 'terminal.painter', 'terminal.link-click-mode']) expect(shown).not.toContain(id)
    cleanup()
    await openCog('keybindings', true)
    expect(rowIds()).not.toContain('keybindings.shortcut-layout')
    expect(rowIds()).toContain('keybindings.reset-all')
  })

  // One search over both (P7): the moved rows and pages are found too, as
  // Your settings (they open the profile panel); the rest under the server.
  it('search finds the moved rows and pages as Your settings, and the rest under the server', async () => {
    await openCog('timer', true)
    const moved = [...results('Letter spacing'), ...results('Noise removal')].filter((t) => /Letter spacing|Noise removal/.test(t))
    expect(moved.length).toBeGreaterThanOrEqual(2)
    for (const t of moved) expect(t).toContain('Your settings')
    const kept = results('Mac text shortcuts').filter((t) => t.includes('Mac text shortcuts'))
    expect(kept.length).toBeGreaterThan(0)
    for (const t of kept) expect(t).not.toContain('Your settings')
  })
})

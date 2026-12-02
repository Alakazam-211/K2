// @vitest-environment jsdom
//
// Settings split, a narrow window (under 720 px): the profile panel and the
// cog each show their nav as a list (larger rows, chevrons, badges); a row
// drills in, with a back button ("Your settings" / "Settings") and the
// page's title; Esc goes back to the list first, then closes. Wide, and
// with the switch off, nothing changes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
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
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('./ProfilePanel/pages-across', () => ({
  ACROSS_PAGES: [
    { id: 'waiting', group: 'across', label: 'Waiting', page: () => <div data-testid="waiting-page" />, useBadge: () => 2 },
    { id: 'quiet', group: 'across', label: 'Quiet', page: () => <div data-testid="quiet-page" /> },
  ],
}))
vi.mock('./ProfilePanel/pages-computer', () => ({ COMPUTER_PAGES: [] }))
vi.mock('./ProfilePanel/pages-profile', () => ({ PROFILE_PAGES: [] }))

import { act } from 'react'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { useSettingsStore } from '@/stores/settings'
import Settings from './Settings'
import ProfilePanel from './ProfilePanel/ProfilePanel'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const WIDE = window.innerWidth

function windowWidth(px: number): void {
  Object.defineProperty(window, 'innerWidth', { configurable: true, value: px })
  act(() => void window.dispatchEvent(new Event('resize')))
}

const q = (sel: string): HTMLElement | null => document.querySelector<HTMLElement>(sel)
const hidden = (el: HTMLElement | null): boolean => !!el && el.classList.contains('hidden')
const esc = (): void => void act(() => void fireEvent.keyDown(document.activeElement ?? window, { key: 'Escape' }))

beforeEach(() => {
  window.localStorage.clear()
  window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
  Element.prototype.scrollIntoView = vi.fn()
})

afterEach(() => {
  cleanup()
  windowWidth(WIDE)
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
})

describe('the profile panel in a narrow window', () => {
  const calls = { close: vi.fn(), server: vi.fn(), own: vi.fn() }
  beforeEach(() => {
    for (const f of Object.values(calls)) f.mockReset()
  })

  function open(initialPage?: string): HTMLElement {
    render(
      <ProfilePanel
        serverName="This computer"
        onClose={calls.close}
        onOpenServerSettings={calls.server}
        onOpenOwnProfile={calls.own}
        initialPage={initialPage}
      />,
    )
    return screen.getByTestId('profile-panel')
  }

  it('at 600 px: the list, with larger rows, chevrons and the badge; no page yet', () => {
    windowWidth(600)
    const panel = open()
    expect(panel.hasAttribute('data-narrow')).toBe(true)
    expect(hidden(panel.querySelector('[data-drill-pane="list"]'))).toBe(false)
    expect(hidden(panel.querySelector('[data-drill-pane="page"]'))).toBe(true)
    const row = panel.querySelector<HTMLElement>('[data-profile-nav="waiting"]')!
    expect(row.querySelector('[data-drill-chevron]')).not.toBeNull()
    expect(row.querySelector('[data-profile-badge="waiting"]')?.textContent).toBe('2')
    expect(row.className).toContain('type-heading')
    expect(q('[data-drill-back]')).toBeNull()
  })

  it('a row drills in; Esc goes back to the list, then closes', async () => {
    windowWidth(600)
    const panel = open()
    act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="quiet"]')!))
    expect(await screen.findByTestId('quiet-page')).not.toBeNull()
    expect(hidden(panel.querySelector('[data-drill-pane="list"]'))).toBe(true)
    expect(hidden(panel.querySelector('[data-drill-pane="page"]'))).toBe(false)
    const back = q('[data-drill-back]')!
    expect(back.textContent).toBe('Your settings')
    expect(q('[data-drill-title]')?.textContent).toBe('Quiet')
    expect(document.activeElement).toBe(back)

    esc()
    expect(calls.close).not.toHaveBeenCalled()
    expect(q('[data-drill-back]')).toBeNull()
    expect(hidden(panel.querySelector('[data-drill-pane="list"]'))).toBe(false)
    expect(document.activeElement).toBe(panel.querySelector('[data-profile-nav="quiet"]'))

    esc()
    expect(calls.close).toHaveBeenCalledTimes(1)
  })

  it('the back button goes back to the list', () => {
    windowWidth(600)
    const panel = open()
    act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="waiting"]')!))
    act(() => void fireEvent.click(q('[data-drill-back]')!))
    expect(hidden(panel.querySelector('[data-drill-pane="list"]'))).toBe(false)
    expect(calls.close).not.toHaveBeenCalled()
  })

  it('a deep link opens on its page, with the way back', () => {
    windowWidth(600)
    open('quiet')
    expect(q('[data-drill-title]')?.textContent).toBe('Quiet')
    expect(document.activeElement).toBe(q('[data-drill-back]'))
  })

  it('wide, the nav and the page sit side by side, and Esc closes', () => {
    const panel = open()
    expect(panel.hasAttribute('data-narrow')).toBe(false)
    expect(hidden(panel.querySelector('[data-drill-pane="page"]'))).toBe(false)
    expect(panel.querySelector('[data-drill-chevron]')).toBeNull()
    act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="quiet"]')!))
    expect(q('[data-drill-back]')).toBeNull()
    esc()
    expect(calls.close).toHaveBeenCalledTimes(1)
  })
})

describe('the cog in a narrow window', () => {
  async function openCog(section?: 'timer'): Promise<HTMLElement> {
    useSettingsStore.setState({ activeSection: 'timer' })
    act(() => useSettingsStore.getState().openSettings(section))
    render(<Settings />)
    await act(async () => {
      await Promise.resolve()
    })
    return document.querySelector<HTMLElement>('[data-settings-shell]')!
  }

  it('at 600 px: the list; a row drills in; Esc goes back, then closes Settings', async () => {
    windowWidth(600)
    const shell = await openCog()
    expect(shell.hasAttribute('data-narrow')).toBe(true)
    expect(hidden(shell.querySelector('[data-drill-pane="page"]'))).toBe(true)
    const row = shell.querySelector<HTMLElement>('[data-settings-nav="timer"]')!
    expect(row.querySelector('[data-drill-chevron]')).not.toBeNull()

    act(() => void fireEvent.click(row))
    expect(hidden(shell.querySelector('[data-drill-pane="list"]'))).toBe(true)
    expect(hidden(shell.querySelector('[data-drill-pane="page"]'))).toBe(false)
    expect(q('[data-drill-back]')?.textContent).toBe('Settings')
    expect(q('[data-drill-title]')?.textContent).toBe('Timer')
    expect(document.activeElement).toBe(q('[data-drill-back]'))

    esc()
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(q('[data-drill-back]')).toBeNull()
    expect(document.activeElement).toBe(shell.querySelector('[data-settings-nav="timer"]'))

    esc()
    expect(useSettingsStore.getState().settingsOpen).toBe(false)
  })

  it('a deep link opens on its page', async () => {
    windowWidth(600)
    await openCog('timer')
    expect(q('[data-drill-title]')?.textContent).toBe('Timer')
  })

  it('wide again, side by side', async () => {
    windowWidth(600)
    const shell = await openCog()
    windowWidth(1200)
    expect(shell.hasAttribute('data-narrow')).toBe(false)
    expect(hidden(shell.querySelector('[data-drill-pane="page"]'))).toBe(false)
  })

  it('switch off: no list, no back button, at any width', async () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    windowWidth(600)
    const shell = await openCog('timer')
    expect(shell.hasAttribute('data-narrow')).toBe(false)
    expect(shell.querySelector('[data-drill-chevron]')).toBeNull()
    expect(q('[data-drill-back]')).toBeNull()
    expect(hidden(shell.querySelector('[data-drill-pane="page"]'))).toBe(false)
  })
})

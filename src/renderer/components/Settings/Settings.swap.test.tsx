// @vitest-environment jsdom
//
// Settings section swap: a click in the nav paints the nav at once and the
// content follows in a transition, so the old section stays up until the new
// one has rendered (no frame with neither), and a search result still
// scrolls to its row once the new section is in. The daemon and Tauri are
// faked at the edges.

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

import React, { Profiler, act } from 'react'
import { cleanup, fireEvent, render, waitFor } from '@testing-library/react'
import { useSettingsStore } from '@/stores/settings'
import Settings from './Settings'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'
import { revealSetting } from './settings-reveal'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

type Frame = { navTimer: boolean; navKeys: boolean; timer: boolean; keys: boolean }

function heading(text: string): boolean {
  return Array.from(document.querySelectorAll('h2')).some((h) => h.textContent === text)
}

function navActive(id: string): boolean {
  return document.querySelector(`[data-settings-nav="${id}"]`)?.getAttribute('aria-current') === 'page'
}

beforeEach(() => {
  // Today's Settings: the profile panel's switch (on by default) off.
  window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
  Element.prototype.scrollIntoView = vi.fn()
})
afterEach(() => {
  cleanup()
  useSettingsStore.setState({ settingsOpen: false, activeSection: 'general' })
})

describe('Settings section swap', () => {
  it('paints the nav first, keeps the old section up until the new one commits, and never shows neither', async () => {
    useSettingsStore.setState({ settingsOpen: true, activeSection: 'timer' })
    const frames: Frame[] = []
    const snap = (): void => {
      frames.push({ navTimer: navActive('timer'), navKeys: navActive('keybindings'), timer: heading('Timer'), keys: heading('Key Bindings') })
    }
    render(
      <Profiler id="settings" onRender={snap}>
        <Settings />
      </Profiler>,
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(heading('Timer')).toBe(true)
    frames.length = 0

    fireEvent.click(document.querySelector('[data-settings-nav="keybindings"]')!)
    await act(async () => {
      await Promise.resolve()
    })

    expect(heading('Key Bindings')).toBe(true)
    expect(heading('Timer')).toBe(false)
    // The nav moved in a commit of its own, while Timer was still the page.
    const navFirst = frames.findIndex((f) => f.navKeys && f.timer && !f.keys)
    const swapped = frames.findIndex((f) => f.keys)
    expect(navFirst).toBeGreaterThanOrEqual(0)
    expect(swapped).toBeGreaterThan(navFirst)
    // Every commit shows exactly one section: no empty frame.
    for (const f of frames) expect(Number(f.timer) + Number(f.keys)).toBe(1)
    // The nav never shows both, or neither, selected.
    for (const f of frames) expect(Number(f.navTimer) + Number(f.navKeys)).toBe(1)
  })

  it('a page that reads the section keeps its own tab while the next page loads', async () => {
    useSettingsStore.setState({ settingsOpen: true, activeSection: 'connections' })
    const seen: string[] = []
    const snap = (): void => {
      for (const t of ['Connected Servers', 'Server handle', 'Timer']) if (heading(t)) seen.push(t)
    }
    render(
      <Profiler id="settings" onRender={snap}>
        <Settings />
      </Profiler>,
    )
    await act(async () => {
      await Promise.resolve()
    })
    expect(heading('Connected Servers')).toBe(true)
    seen.length = 0
    fireEvent.click(document.querySelector('[data-settings-nav="timer"]')!)
    await act(async () => {
      await Promise.resolve()
    })
    expect(heading('Timer')).toBe(true)
    // Connected Servers until Timer is in; never a flash of the Server handle page.
    expect(seen).not.toContain('Server handle')
    expect(seen[0]).toBe('Connected Servers')
  })

  it('a search result still scrolls to its row after the swap', async () => {
    useSettingsStore.setState({ settingsOpen: true, activeSection: 'timer' })
    render(<Settings />)
    await act(async () => {
      await Promise.resolve()
    })
    // The palette scrolls its own list too; keep only the settings rows.
    const rows: { id: string; timerUp: boolean }[] = []
    Element.prototype.scrollIntoView = function (this: HTMLElement) {
      const id = this.getAttribute('data-settings-id')
      if (id) rows.push({ id, timerUp: heading('Timer') })
    }
    fireEvent.keyDown(window, { key: 'f', metaKey: true })
    const input = document.querySelector<HTMLInputElement>('input[placeholder*="Search settings"]')!
    fireEvent.change(input, { target: { value: 'Letter spacing' } })
    fireEvent.keyDown(input, { key: 'Enter' })
    await waitFor(() => expect(rows).toEqual([{ id: 'terminal.char-tracking', timerUp: false }]))
    expect(document.querySelector('[data-settings-id="terminal.char-tracking"]')?.classList.contains('settings-search-pulse')).toBe(true)
  })
})

describe('revealSetting', () => {
  it('waits for the content to catch up with the picked section before it looks for the row', async () => {
    useSettingsStore.setState({ activeSection: 'terminal' })
    // The old section is still up, and happens to hold a row with the same id.
    const pane = document.createElement('div')
    pane.setAttribute('data-settings-shown', 'timer')
    const stale = document.createElement('div')
    stale.setAttribute('data-settings-id', 'shared.row')
    pane.appendChild(stale)
    document.body.appendChild(pane)
    const scroll = vi.fn()
    Element.prototype.scrollIntoView = scroll
    try {
      revealSetting('shared.row')
      await new Promise((r) => setTimeout(r, 120))
      expect(scroll).not.toHaveBeenCalled()
      // The new section commits.
      pane.setAttribute('data-settings-shown', 'terminal')
      await waitFor(() => expect(scroll).toHaveBeenCalledTimes(1))
    } finally {
      pane.remove()
    }
  })
})

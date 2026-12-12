// @vitest-environment jsdom
// The K5 bridge's views: the confirm view's words and buttons (coordinator
// decision (c)), the 5′ screen's offers (decision (d)), the auto-open rule,
// and the web client getting none of it.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async (cmd: string) => (cmd === 'k5_bridge_has_touch_id' ? true : null)) }))
// The window's own buttons (Windows, Linux) need a real Tauri window; the
// screens' words are what these tests read.
vi.mock('@/components/TopBar/DesktopChromeLeft', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }))
vi.mock('@/lib/daemon-cli', () => ({ localDaemonCliPost: vi.fn(), localDaemonCliGet: vi.fn() }))

import K5BridgeSheet from './K5BridgeSheet'
import K5BridgeScreen from './K5BridgeScreen'
import { mayAutoOpen, typingNow } from './K5BridgeHost'
import { __resetK5BridgeForTests, useK5BridgeStore } from '@/stores/k5-bridge'
import { __resetK5BridgeScreenForTests, useK5BridgeScreenStore } from '@/stores/k5-bridge-screen'
import { W } from '@/lib/k5-bridge/words'

beforeEach(() => {
  __resetK5BridgeForTests()
  __resetK5BridgeScreenForTests()
  // macOS chrome: the window's own buttons are the system's.
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})
afterEach(() => cleanup())

describe('the confirm view (4a′)', () => {
  it('is a button view: the list, Cancel and Confirm with Touch ID', () => {
    useK5BridgeStore.setState({ view: 'confirm', authKind: 'touch-id', ready: { k5App: '/Applications/K5.app', alreadyInstalled: false, version: '0.47.0' } })
    render(<K5BridgeSheet />)
    expect(screen.getByText(W.confirmTitle)).toBeTruthy()
    expect(screen.getByTestId('k5-confirm').textContent).toBe(W.confirmTouchId)
    expect(screen.getByTestId('k5-confirm-cancel')).toBeTruthy()
    for (const item of [W.itemServerList, W.itemSignIns, W.itemConnect, W.itemVault, W.itemServer]) {
      expect(screen.getByText(item)).toBeTruthy()
    }
    expect(screen.queryByTestId('dialog-close')).toBeNull()
  })

  it('names the password when this Mac has no Touch ID, and stays put with the not-confirmed line', () => {
    useK5BridgeStore.setState({ view: 'confirm', authKind: 'password', note: 'not-confirmed' })
    render(<K5BridgeSheet />)
    expect(screen.getByTestId('k5-confirm').textContent).toBe(W.confirmPassword)
    expect(screen.getByTestId('k5-confirm-note').textContent).toBe(W.notConfirmed)
  })

  it('the move has no Cancel and says not to quit', () => {
    useK5BridgeStore.setState({ view: 'move' })
    render(<K5BridgeSheet />)
    expect(screen.getByTestId('k5-dont-quit').textContent).toBe(W.dontQuit)
    expect(screen.queryByText(W.cancel)).toBeNull()
  })
})

describe('5′', () => {
  it('K5 finishing the switch: Open K5 only, never Restore', () => {
    render(<K5BridgeScreen status={{ mode: 'pending', pending: { offer: 'k5-finishing', k5Installed: true, restore: true }, moved: null, cleanup: null }} />)
    expect(screen.getByText(W.finishingTitle)).toBeTruthy()
    expect(screen.getByTestId('k5-screen-open')).toBeTruthy()
    expect(screen.queryByTestId('k5-screen-restore')).toBeNull()
  })

  it('interrupted with K5 gone: Download K5, and Restore K2 when the facts allow it', () => {
    render(<K5BridgeScreen status={{ mode: 'pending', pending: { offer: 'interrupted', k5Installed: false, restore: true }, moved: null, cleanup: null }} />)
    expect(screen.getByText(W.interruptedGoneBody)).toBeTruthy()
    expect(screen.getByTestId('k5-screen-download')).toBeTruthy()
    expect(screen.getByTestId('k5-screen-restore')).toBeTruthy()
    expect(screen.getByText(W.restoreMuted)).toBeTruthy()
  })

  it('interrupted, Restore not allowed: Open K5 only', () => {
    render(<K5BridgeScreen status={{ mode: 'pending', pending: { offer: 'interrupted', k5Installed: true, restore: false }, moved: null, cleanup: null }} />)
    expect(screen.getByTestId('k5-screen-open')).toBeTruthy()
    expect(screen.queryByTestId('k5-screen-restore')).toBeNull()
  })
})

describe('5′ Restore on every system (Steward V3)', () => {
  const status = { mode: 'pending' as const, pending: { offer: 'interrupted' as const, k5Installed: true, restore: true }, moved: null, cleanup: null }
  for (const [platform, kind, label] of [
    ['MacIntel', 'touch-id', W.restoreTouchId],
    ['Win32', 'windows-hello', W.restoreWindowsHello],
    ['Linux x86_64', 'password', W.restorePassword],
  ] as const) {
    it(`shows Restore on ${platform}`, async () => {
      Object.defineProperty(window.navigator, 'platform', { value: platform, configurable: true })
      render(<K5BridgeScreen status={status} />)
      await vi.waitFor(() => expect(useK5BridgeScreenStore.getState().authKind).toBe(kind))
      expect((await screen.findByTestId('k5-screen-restore')).textContent).toBe(label)
    })
  }

  it('Linux: the password field is a password field, and the screen shows it instead of the buttons', async () => {
    Object.defineProperty(window.navigator, 'platform', { value: 'Linux x86_64', configurable: true })
    render(<K5BridgeScreen status={status} />)
    await vi.waitFor(() => expect(useK5BridgeScreenStore.getState().authKind).toBe('password'))
    act(() => useK5BridgeScreenStore.setState({ askingFor: 'restore' }))
    const field = (await screen.findByTestId('k5-screen-password')).querySelector('input')
    expect(field?.getAttribute('type')).toBe('password')
    expect(screen.queryByTestId('k5-screen-restore')).toBeNull()
  })

  it('a failed check shows the not-changed line', async () => {
    render(<K5BridgeScreen status={status} />)
    await vi.waitFor(() => expect(useK5BridgeScreenStore.getState().authKind).toBe('touch-id'))
    act(() => useK5BridgeScreenStore.setState({ restoreError: W.restoreNotConfirmed }))
    expect((await screen.findByTestId('k5-screen-restore-note')).textContent).toBe(W.restoreNotConfirmed)
  })
})

describe('5′ v2.4: mid-switch and Move back', () => {
  const MID = {
    mode: 'pending' as const,
    pending: { offer: 'interrupted' as const, k5Installed: true, restore: true, midSwitch: true, moveBack: true },
    moved: null,
    cleanup: null,
  }

  it('midSwitch changes the heading only; Move back shows beside Open K5', async () => {
    render(<K5BridgeScreen status={MID} />)
    expect((await screen.findByTestId('k5-screen-title')).textContent).toBe(W.midSwitchTitle)
    expect(screen.getByTestId('k5-screen-open')).toBeTruthy()
    expect(screen.getByTestId('k5-screen-move-back').textContent).toBe(W.moveBack)
  })

  it('no Move back when the status doesn’t offer it, or while K5 is finishing', async () => {
    render(<K5BridgeScreen status={{ ...MID, pending: { ...MID.pending, moveBack: false, midSwitch: false } }} />)
    expect((await screen.findByTestId('k5-screen-title')).textContent).toBe(W.interruptedTitle)
    expect(screen.queryByTestId('k5-screen-move-back')).toBeNull()
    cleanup()
    render(<K5BridgeScreen status={{ ...MID, pending: { ...MID.pending, offer: 'k5-finishing' } }} />)
    expect(await screen.findByText(W.finishingTitle)).toBeTruthy()
    expect(screen.queryByTestId('k5-screen-move-back')).toBeNull()
  })

  it('the second confirm view: the question, Cancel and Restore K2', async () => {
    render(<K5BridgeScreen status={MID} />)
    await screen.findByTestId('k5-screen-title')
    act(() => useK5BridgeScreenStore.setState({ secondConfirm: true }))
    expect((await screen.findByTestId('k5-screen-second-confirm')).textContent).toContain(W.secondConfirm)
    expect(screen.getByTestId('k5-screen-second-cancel')).toBeTruthy()
    expect(screen.getByTestId('k5-screen-second-restore').textContent).toBe(W.restore)
  })
})

describe('the sheet opens by itself', () => {
  const base = { offered: true, page: 'home', typing: false, reminded: false, already: false, open: false }
  it('only on Home, not typing, not reminded, once, when offered', () => {
    expect(mayAutoOpen(base)).toBe(true)
    expect(mayAutoOpen({ ...base, page: 'agents' })).toBe(false)
    expect(mayAutoOpen({ ...base, typing: true })).toBe(false)
    expect(mayAutoOpen({ ...base, reminded: true })).toBe(false)
    expect(mayAutoOpen({ ...base, already: true })).toBe(false)
    expect(mayAutoOpen({ ...base, offered: false })).toBe(false)
  })

  it('a text field or a terminal counts as typing', () => {
    const input = document.createElement('input')
    document.body.appendChild(input)
    expect(typingNow(input)).toBe(true)
    const term = document.createElement('div')
    term.className = 'xterm'
    const inner = document.createElement('textarea')
    term.appendChild(inner)
    expect(typingNow(inner)).toBe(true)
    expect(typingNow(document.body)).toBe(false)
  })
})

describe('the bridge marks', () => {
  it('draw K5 as its logo, not a text tile', async () => {
    const { BridgeMarks } = await import('./BridgeMarks')
    render(<BridgeMarks size={28} />)
    const mark = screen.getByTestId('k5-bridge-k5-mark')
    expect(mark.tagName).toBe('IMG')
    expect(mark.getAttribute('src')).toMatch(/k5-logo/)
    expect(screen.getByTestId('k5-bridge-marks').textContent).toBe('')
  })
})

// @vitest-environment jsdom
//
// Closing the Settings cog puts focus back in the box you were typing in,
// caret and selection as they were. The harness draws what App draws: the
// page under Settings hidden while it is open, and Settings on top with a
// field of its own that takes focus. With the profile panel's switch off
// ('0'), closing does what it did before (nothing moves focus).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { act, useEffect, useRef } from 'react'
import { cleanup, render } from '@testing-library/react'
import { useSettingsStore } from '@/stores/settings'
import { PROFILE_PANEL_FLAG } from './ProfilePanel/profile-panel-flag'
import { useSettingsFocusReturn } from './settings-focus-return'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

function FakeSettings(): React.JSX.Element {
  const ref = useRef<HTMLInputElement>(null)
  useEffect(() => ref.current?.focus(), [])
  return <input ref={ref} data-testid="settings-search" />
}

function Harness(): React.JSX.Element {
  const open = useSettingsStore((s) => s.settingsOpen)
  useSettingsFocusReturn(open)
  return (
    <>
      <div style={open ? { display: 'none' } : undefined}>
        <textarea data-testid="message-box" defaultValue="hello world" />
      </div>
      {open ? <FakeSettings /> : null}
    </>
  )
}

const box = (): HTMLTextAreaElement => document.querySelector('[data-testid="message-box"]') as HTMLTextAreaElement

function typeIn(): void {
  box().focus()
  box().setSelectionRange(2, 7)
}

beforeEach(() => {
  window.localStorage.clear()
  useSettingsStore.setState({ settingsOpen: false })
})
afterEach(() => {
  cleanup()
  useSettingsStore.setState({ settingsOpen: false })
})

describe('closing the Settings cog', () => {
  it('puts focus back in the message box, caret and selection as they were', () => {
    render(<Harness />)
    typeIn()
    act(() => useSettingsStore.getState().openSettings('timer'))
    expect(document.activeElement?.getAttribute('data-testid')).toBe('settings-search')
    // Something inside Settings moved the box's selection meanwhile.
    box().setSelectionRange(0, 0)
    act(() => useSettingsStore.getState().closeSettings())
    expect(document.activeElement).toBe(box())
    expect([box().selectionStart, box().selectionEnd]).toEqual([2, 7])
  })

  it('with the switch off (a stored "0"), closing moves no focus, as before', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    render(<Harness />)
    typeIn()
    act(() => useSettingsStore.getState().openSettings('timer'))
    act(() => useSettingsStore.getState().closeSettings())
    expect(document.activeElement).not.toBe(box())
  })
})

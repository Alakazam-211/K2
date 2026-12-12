// @vitest-environment jsdom
//
// The server switcher claims the Esc it closes on (preventDefault +
// stopPropagation), so the page it sits over (Library, Settings) stays
// open. Every mounted copy still closes the one shared menu.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useConnectHostStore } from '@/stores/connect-host'
import { useServerSwitcherStore } from '@/stores/server-switcher'

vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { openSettings: () => void }) => unknown) => sel({ openSettings: () => {} }),
}))
vi.mock('@/lib/remote-session', () => ({ reviveRemoteSession: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import ServerSwitcher from './ServerSwitcher'

function pressEsc(): { event: KeyboardEvent; reachedPage: boolean } {
  let reachedPage = false
  const page = (): void => {
    reachedPage = true
  }
  window.addEventListener('keydown', page)
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true })
  act(() => {
    document.body.dispatchEvent(event)
  })
  window.removeEventListener('keydown', page)
  return { event, reachedPage }
}

describe('server switcher and Esc', () => {
  beforeEach(() => {
    Element.prototype.scrollIntoView = () => {}
    act(() => {
      useServerSwitcherStore.setState({ open: false })
      useConnectHostStore.setState({ activeHost: 'local', hosts: [] })
    })
  })

  afterEach(() => {
    cleanup()
    act(() => {
      useServerSwitcherStore.setState({ open: false })
    })
  })

  it('guard: open, Esc closes it and is claimed (defaultPrevented, not on to the page)', () => {
    render(
      <>
        <ServerSwitcher />
        <ServerSwitcher />
      </>,
    )
    act(() => {
      useServerSwitcherStore.getState().setOpen(true)
    })
    const { event, reachedPage } = pressEsc()
    expect(useServerSwitcherStore.getState().open).toBe(false)
    expect(event.defaultPrevented).toBe(true)
    expect(reachedPage).toBe(false)
  })

  it('guard: closed, Esc passes through untouched', () => {
    render(<ServerSwitcher />)
    const { event, reachedPage } = pressEsc()
    expect(event.defaultPrevented).toBe(false)
    expect(reachedPage).toBe(true)
  })
})

// The earlier top bar: these tests are about it. The Home | Server bar is on
// by default; '0' on this computer turns it off (stores/nav-mode.ts).
beforeEach(() => {
  localStorage.setItem('k2.nav.homeServer', '0')
})

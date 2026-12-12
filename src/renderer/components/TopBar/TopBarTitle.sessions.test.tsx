// @vitest-environment jsdom
// Sessions in the Thread: the title bar names the session the Chat tab shows
// (the body-follows rule), and goes back to the workspace's own name with
// Back to Primary.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'

vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { openSettings: () => void }) => unknown) => sel({ openSettings: () => {} }),
}))
vi.mock('@/lib/remote-session', () => ({ reviveRemoteSession: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))

import TopBarTitle from './TopBarTitle'
import { setWindowShownSession, windowTitleSession } from '@/stores/sessions-dock'

afterEach(() => {
  cleanup()
  act(() => setWindowShownSession(null))
})

describe('the title bar follows the shown session', () => {
  it('guard: a sidecar shown in the Chat tab names itself after the workspace; Primary shows the workspace as today', () => {
    render(<TopBarTitle agent="website" branch="main" />)
    expect(screen.getByTestId('top-bar-title-branch').textContent).toBe('main')
    act(() => setWindowShownSession('test-runner'))
    expect(screen.getByTestId('top-bar-title-branch').textContent).toBe('test-runner')
    // Back to Primary.
    act(() => setWindowShownSession(null))
    expect(screen.getByTestId('top-bar-title-branch').textContent).toBe('main')
  })


  it('guard: with the switch on, Primary shown in the Chat tab reads Primary, not the workspace label', () => {
    // The dock (mounted only with the switch on and the Chat tab active)
    // publishes windowTitleSession(null) for Primary.
    expect(windowTitleSession(null)).toBe('Primary')
    expect(windowTitleSession('test-runner')).toBe('test-runner')
    render(<TopBarTitle agent="website" branch="main" />)
    act(() => setWindowShownSession(windowTitleSession(null)))
    expect(screen.getByTestId('top-bar-title-branch').textContent).toBe('Primary')
    // Switch off (or another tab): the dock is gone, the title is today's.
    act(() => setWindowShownSession(null))
    expect(screen.getByTestId('top-bar-title-branch').textContent).toBe('main')
  })
})

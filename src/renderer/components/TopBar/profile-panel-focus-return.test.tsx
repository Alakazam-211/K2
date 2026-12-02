// @vitest-environment jsdom
//
// Closing the profile panel (Esc, the ×, the avatar again) puts focus back
// where the person was before it opened, caret and selection as they were:
// usually the message box they were typing in. If that box is gone, focus
// goes to the avatar, as before.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('./admin-profile-api', async (orig) => ({
  ...(await orig<typeof import('./admin-profile-api')>()),
  loadAdminProfile: vi.fn(() => new Promise(() => {})),
}))
// The panel opens on Profile; its rows have their own tests.
vi.mock('@/components/Settings/ProfilePanel/pages/OwnProfilePage', () => ({ default: () => <div data-testid="own-profile-stub" /> }))

import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'
import AdminProfileButton from './AdminProfileButton'
import { PROFILE_PANEL_FLAG } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import { setSettingsOpenRoute } from '@/components/Settings/settings-open-route'
import { requestProfilePanel } from '@/components/Settings/ProfilePanel/panel-open'
import { rememberFocus } from '@/lib/focus-return'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

function avatar(): HTMLButtonElement {
  return document.querySelector<HTMLButtonElement>('[data-admin-profile]')!
}

/** The app: a message box with a caret at 5, and the avatar. */
function mount(): HTMLTextAreaElement {
  window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
  render(
    <div>
      <textarea data-testid="compose" defaultValue="Hello there, team" />
      <AdminProfileButton />
    </div>,
  )
  const box = screen.getByTestId('compose') as HTMLTextAreaElement
  box.focus()
  box.setSelectionRange(5, 5)
  return box
}

async function panelOpen(): Promise<HTMLElement> {
  const panel = await screen.findByTestId('profile-panel')
  // The panel took focus.
  expect(panel.contains(document.activeElement)).toBe(true)
  return panel
}

beforeEach(() => {
  window.localStorage.clear()
  Element.prototype.scrollIntoView = vi.fn()
})
afterEach(() => {
  cleanup()
  setSettingsOpenRoute(null)
})

describe('closing the profile panel puts focus back', () => {
  it('Esc: the message box again, caret at 5', async () => {
    const box = mount()
    act(() => void fireEvent.click(avatar()))
    await panelOpen()
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(screen.queryByTestId('profile-panel')).toBeNull()
    expect(document.activeElement).toBe(box)
    expect(box.selectionStart).toBe(5)
    expect(box.selectionEnd).toBe(5)
  })

  it('a pressed avatar that took focus first still returns to the box, selection kept', async () => {
    const box = mount()
    box.setSelectionRange(2, 7)
    // A browser that focuses a pressed button moves focus before the click.
    act(() => {
      fireEvent.pointerDown(avatar())
      avatar().focus()
      box.setSelectionRange(0, 0)
      fireEvent.click(avatar())
    })
    await panelOpen()
    act(() => void fireEvent.click(screen.getByTestId('profile-panel-close')))
    expect(document.activeElement).toBe(box)
    expect([box.selectionStart, box.selectionEnd]).toEqual([2, 7])
  })

  it('the avatar again closes it and returns to the box', async () => {
    const box = mount()
    act(() => void fireEvent.click(avatar()))
    await panelOpen()
    act(() => void fireEvent.click(avatar()))
    expect(screen.queryByTestId('profile-panel')).toBeNull()
    expect(document.activeElement).toBe(box)
    expect(box.selectionStart).toBe(5)
  })

  it('opened by a link (⌘,) rather than the avatar: back to the box too', async () => {
    const box = mount()
    act(() => void requestProfilePanel())
    await panelOpen()
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(document.activeElement).toBe(box)
    expect(box.selectionStart).toBe(5)
  })

  it('the box gone meanwhile: the avatar, as before', async () => {
    const box = mount()
    act(() => void fireEvent.click(avatar()))
    await panelOpen()
    box.remove()
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(document.activeElement).toBe(avatar())
  })

  it('nothing focused before: the avatar, as before', async () => {
    mount()
    ;(document.activeElement as HTMLElement).blur()
    act(() => void fireEvent.click(avatar()))
    await panelOpen()
    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(document.activeElement).toBe(avatar())
  })
})

describe('rememberFocus', () => {
  it('puts a contenteditable selection back', () => {
    const ed = document.createElement('div')
    ed.contentEditable = 'true'
    ed.textContent = 'abcdefgh'
    // jsdom neither focuses a contenteditable nor has isContentEditable; a
    // browser does both.
    ed.tabIndex = 0
    Object.defineProperty(ed, 'isContentEditable', { value: true })
    document.body.appendChild(ed)
    ed.focus()
    const range = document.createRange()
    range.setStart(ed.firstChild!, 3)
    range.collapse(true)
    window.getSelection()!.removeAllRanges()
    window.getSelection()!.addRange(range)
    const saved = rememberFocus()!
    const other = document.createElement('button')
    document.body.appendChild(other)
    other.focus()
    window.getSelection()!.removeAllRanges()
    expect(saved.restore()).toBe(true)
    expect(document.activeElement).toBe(ed)
    expect(window.getSelection()!.getRangeAt(0).startOffset).toBe(3)
    ed.remove()
    other.remove()
  })
})

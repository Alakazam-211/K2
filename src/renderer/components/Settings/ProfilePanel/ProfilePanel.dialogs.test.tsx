// @vitest-environment jsdom
//
// The profile panel and the app's dialogs. A confirm asked for by a page in
// the panel must open over it, take focus and keys, and leave the panel
// open; when it closes, focus comes back into the panel. Opening the
// server's Settings from a page closes the panel, so the cog shows.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ removed: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
// A page that asks the app's confirm through its usual API, and one that
// links to the server's Settings, the way a mounted section does.
vi.mock('./pages-computer', async () => {
  const { useConfirmDialogStore } = await import('@/stores/confirm-dialog')
  const { useSettingsStore } = await import('@/stores/settings')
  const Page = (): React.JSX.Element => (
    <div>
      <button
        type="button"
        data-testid="ask"
        onClick={async () => {
          const ok = await useConfirmDialogStore
            .getState()
            .confirm({ title: 'Remove it?', message: 'It goes for good.', confirmLabel: 'Remove', destructive: true })
          if (ok) h.removed()
        }}
      >
        Ask
      </button>
      <button type="button" data-testid="open-cog" onClick={() => useSettingsStore.getState().openSettings('compute')}>
        Open Compute
      </button>
    </div>
  )
  return { COMPUTER_PAGES: [{ id: 'test-confirm', group: 'device', label: 'Test confirm', page: Page }] }
})
// The panel opens on Profile; its rows have their own tests.
vi.mock('./pages/OwnProfilePage', () => ({ default: () => <div data-testid="own-profile-stub" /> }))
vi.mock('../sections/K2ConnectSection', async (orig) => ({
  ...(await orig<typeof import('../sections/K2ConnectSection')>()),
  K2ConnectSection: () => <div data-testid="k2-connect-stub" />,
}))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import ProfilePanel from './ProfilePanel'
import ConfirmDialog from '@/components/ConfirmDialog/ConfirmDialog'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useSettingsStore } from '@/stores/settings'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const calls = { close: vi.fn(), server: vi.fn() }

/** The panel portaled to <body>, and the app's confirm in the app root, as
 *  in App.tsx. */
async function openOnConfirmPage(): Promise<{ panel: HTMLElement; ask: HTMLElement }> {
  render(
    <>
      <ProfilePanel serverName="This computer" onClose={calls.close} onOpenServerSettings={calls.server} />
      <ConfirmDialog />
    </>,
  )
  const panel = screen.getByTestId('profile-panel')
  act(() => void fireEvent.click(panel.querySelector('[data-profile-nav="test-confirm"]') as HTMLElement))
  const ask = await screen.findByTestId('ask')
  return { panel, ask }
}

async function askConfirm(ask: HTMLElement): Promise<HTMLElement> {
  ask.focus()
  await act(async () => void fireEvent.click(ask))
  await screen.findByText('Remove it?')
  return document.querySelector('[data-dialog-placement]') as HTMLElement
}

const z = (el: Element | null): number => Number((el as HTMLElement).style.zIndex)
const foreignScrim = (): HTMLElement | null => document.querySelector('[data-scrim]:not([data-profile-panel-layer])')

beforeEach(() => {
  calls.close.mockReset()
  calls.server.mockReset()
  h.removed.mockReset()
  useSettingsStore.setState({ settingsOpen: false })
})

afterEach(() => {
  cleanup()
  useConfirmDialogStore.setState({ isOpen: false, onResolve: null, choices: null, onChoose: null, safeDefault: false, cancelLabel: 'Cancel' })
})

describe('a confirm from a page in the panel', () => {
  it('opens over the panel, takes focus, and its button runs the action with the panel left open', async () => {
    const { panel, ask } = await openOnConfirmPage()
    const frame = await askConfirm(ask)

    // Over the panel: its frame and its scrim both draw above the panel's.
    const panelScrim = screen.getByTestId('profile-panel-scrim')
    expect(z(frame)).toBeGreaterThan(z(panel))
    expect(z(foreignScrim())).toBeGreaterThan(z(panel))
    expect(z(panel)).toBeGreaterThan(z(panelScrim))

    // Focus goes into the confirm, on its no-op answer first.
    await waitFor(() => expect(frame.contains(document.activeElement)).toBe(true))
    expect(document.activeElement?.textContent).toBe('Cancel')

    // Tab moves through the confirm and wraps inside it.
    const stops = Array.from(frame.querySelectorAll<HTMLElement>('button:not([disabled])'))
    stops[stops.length - 1].focus()
    act(() => void fireEvent.keyDown(stops[stops.length - 1], { key: 'Tab' }))
    expect(document.activeElement).toBe(stops[0])
    // From the panel behind it, Tab goes to the confirm too.
    ask.focus()
    act(() => void fireEvent.keyDown(ask, { key: 'Tab' }))
    expect(frame.contains(document.activeElement)).toBe(true)

    // A press and click on Remove: it runs, and the panel stays.
    const remove = screen.getByRole('button', { name: 'Remove' })
    await act(async () => {
      fireEvent.pointerDown(remove)
      fireEvent.click(remove)
    })
    await waitFor(() => expect(h.removed).toHaveBeenCalledTimes(1))
    expect(screen.queryByText('Remove it?')).toBeNull()
    expect(calls.close).not.toHaveBeenCalled()
    expect(screen.getByTestId('profile-panel')).toBe(panel)

    // Focus comes back to the button that asked.
    await waitFor(() => expect(document.activeElement).toBe(ask))
  })

  it('Esc closes only the confirm; the next Esc closes the panel', async () => {
    const { ask } = await openOnConfirmPage()
    const frame = await askConfirm(ask)
    await waitFor(() => expect(frame.contains(document.activeElement)).toBe(true))

    await act(async () => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(screen.queryByText('Remove it?')).toBeNull()
    expect(h.removed).not.toHaveBeenCalled()
    expect(calls.close).not.toHaveBeenCalled()
    expect(screen.queryByTestId('profile-panel')).not.toBeNull()
    await waitFor(() => expect(document.activeElement).toBe(ask))

    act(() => void fireEvent.keyDown(document.activeElement as HTMLElement, { key: 'Escape' }))
    expect(calls.close).toHaveBeenCalledTimes(1)
  })

  it('a dialog drawn under the panel’s layer steps the panel down under it while it is open', async () => {
    const { panel, ask } = await openOnConfirmPage()
    const before = z(panel)
    ask.focus()
    // A sheet with its own low z-index (like "Confirm it's you").
    const sheet = document.createElement('div')
    sheet.setAttribute('data-scrim', '')
    sheet.style.position = 'fixed'
    sheet.style.zIndex = '70'
    const ok = document.createElement('button')
    ok.textContent = 'Confirm'
    sheet.appendChild(ok)
    await act(async () => void document.body.appendChild(sheet))
    await waitFor(() => expect(z(panel)).toBeLessThan(70))
    expect(z(screen.getByTestId('profile-panel-scrim'))).toBeLessThan(z(panel))
    expect(document.activeElement).toBe(ok)

    await act(async () => void sheet.remove())
    await waitFor(() => expect(z(panel)).toBe(before))
    expect(document.activeElement).toBe(ask)
  })

  it('a dialog shown or hidden by its hidden attribute (not added or removed) is noticed too', async () => {
    const { panel, ask } = await openOnConfirmPage()
    const before = z(panel)
    ask.focus()
    // Kept in the page, hidden until it is needed.
    const sheet = document.createElement('div')
    sheet.setAttribute('data-scrim', '')
    sheet.hidden = true
    sheet.style.position = 'fixed'
    sheet.style.zIndex = '70'
    const ok = document.createElement('button')
    ok.textContent = 'Confirm'
    sheet.appendChild(ok)
    await act(async () => void document.body.appendChild(sheet))
    expect(z(panel)).toBe(before)

    await act(async () => void (sheet.hidden = false))
    await waitFor(() => expect(z(panel)).toBeLessThan(70))
    expect(document.activeElement).toBe(ok)

    await act(async () => void (sheet.hidden = true))
    await waitFor(() => expect(z(panel)).toBe(before))
    expect(document.activeElement).toBe(ask)
    sheet.remove()
  })
})

describe('opening the server’s Settings from a page in the panel', () => {
  it('closes the panel, so the cog shows', async () => {
    await openOnConfirmPage()
    act(() => void fireEvent.click(screen.getByTestId('open-cog')))
    expect(useSettingsStore.getState().settingsOpen).toBe(true)
    expect(calls.close).toHaveBeenCalledTimes(1)
  })

  it('leaves the panel open when the cog was already open under it', async () => {
    useSettingsStore.setState({ settingsOpen: true })
    await openOnConfirmPage()
    act(() => void useSettingsStore.setState({ activeSection: 'general' }))
    expect(calls.close).not.toHaveBeenCalled()
  })
})

// @vitest-environment jsdom
//
// The "Confirm it's you" sheet over the layers it is raised from (0.47.3).
// At z-index 70 it opened hidden behind Settings (200) and Create an agent
// (a DialogFrame, the dialog layer), and the next click (on the scrim in
// front of it) cancelled it: a remote owner could never turn an agent's
// switches on. It now sits above every one of them, its password field
// takes focus, Enter confirms, and Esc or a press cancel only it, never the
// dialog it was raised from. Real ConfirmStep; only the daemon is faked.

import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ daemonCliPost: vi.fn() }))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return { daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)) }
})

import { act } from 'react'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { PresenceConfirmHost } from './PresenceConfirmHost'
import { DialogFrame, DialogScrim } from '@/components/ui'
import { presenceHost } from '@/lib/presence-confirm'
import { primaryScope } from '@/kessel/server-scope'
import {
  ADD_WORKSPACE_Z,
  CALL_EXPANDED_Z,
  CALL_RING_Z,
  CALL_TILE_Z,
  DIALOG_FRAME_Z,
  DIALOG_SCRIM_Z,
  HOST_PICKER_Z,
  PRESENCE_CONFIRM_Z,
  TOUR_DIM_Z,
  TOUR_CALLOUT_Z,
  REMOVE_WORKSPACE_Z,
  SETTINGS_OVERLAY_Z,
} from '@/lib/overlay-layers'
import { PANEL_Z } from '@/components/Settings/ProfilePanel/panel-layers'
import { SWAP_CURTAIN_Z } from '@/lib/server-swap-curtain'

const ASK = { action: 'agent-access-on', secretId: 'ws1:batch:agents_hire,compute' }

afterEach(() => {
  cleanup()
  h.daemonCliPost.mockReset()
})

function fakeDaemon(): void {
  h.daemonCliPost.mockImplementation(async (route: string, body: Record<string, unknown>) => {
    if (route === 'vault/confirm/start') return { methods: ['connect-password'], login: 'owner' }
    if (route === 'vault/confirm/finish') {
      if (body.password !== 'pw-1') throw new Error(`wrong password ${String(body.password)}`)
      return { token: 'tok_1' }
    }
    throw new Error(`unexpected route ${route}`)
  })
}

/** Create an agent's sheet (a default DialogScrim + DialogFrame), with the
 *  presence host mounted beside it as in App.tsx, then the confirm raised. */
async function raiseOverSheet(): Promise<{ answer: () => Promise<string | null>; sheetCancel: ReturnType<typeof vi.fn> }> {
  fakeDaemon()
  const sheetCancel = vi.fn()
  render(
    <>
      <DialogScrim data-testid="sheet-scrim" />
      <DialogFrame onCancel={sheetCancel} data-testid="sheet-frame">
        <button type="button">Create</button>
      </DialogFrame>
      <PresenceConfirmHost />
    </>,
  )
  const host = presenceHost()
  if (!host) throw new Error('PresenceConfirmHost did not register')
  let answer: Promise<string | null> | null = null
  act(() => {
    answer = host(primaryScope(), ASK)
  })
  await waitFor(() => expect(screen.getByTestId('sources-confirm-password')).toBeTruthy())
  return {
    answer: () => {
      if (!answer) throw new Error('the confirm was never asked')
      return answer
    },
    sheetCancel,
  }
}

function zOf(el: Element | null): number {
  if (!(el instanceof HTMLElement)) throw new Error('no element')
  const z = Number(el.style.zIndex)
  if (!Number.isFinite(z) || el.style.zIndex === '') throw new Error(`no numeric z-index: "${el.style.zIndex}"`)
  return z
}

describe('PRESENCE_CONFIRM_Z', () => {
  it('is above every layer the confirm can be raised from', () => {
    const below = {
      SETTINGS_OVERLAY_Z,
      DIALOG_SCRIM_Z,
      DIALOG_FRAME_Z,
      PANEL_Z,
      HOST_PICKER_Z,
      REMOVE_WORKSPACE_Z,
      ADD_WORKSPACE_Z,
      CALL_TILE_Z,
      CALL_EXPANDED_Z,
      CALL_RING_Z,
      SWAP_CURTAIN_Z,
      TOUR_DIM_Z,
      TOUR_CALLOUT_Z,
    }
    const notAbove = Object.entries(below).filter(([, z]) => !(PRESENCE_CONFIRM_Z > z))
    expect(notAbove).toEqual([])
  })

  it('is what the sheet draws at, above a default DialogScrim and DialogFrame', async () => {
    await raiseOverSheet()
    const presenceScrim = screen.getByTestId('presence-confirm-sheet').closest('[data-scrim]')
    expect(zOf(presenceScrim)).toBe(PRESENCE_CONFIRM_Z)
    const sheetScrim = zOf(screen.getByTestId('sheet-scrim'))
    const sheetFrame = zOf(screen.getByTestId('sheet-frame').closest('[data-dialog-placement]'))
    expect([sheetScrim, sheetFrame]).toEqual([DIALOG_SCRIM_Z, DIALOG_FRAME_Z])
    expect(zOf(presenceScrim)).toBeGreaterThan(Math.max(sheetScrim, sheetFrame))
  })
})

describe('PresenceConfirmHost over a dialog', () => {
  it('focuses the password field when it opens, and Enter confirms', async () => {
    const { answer, sheetCancel } = await raiseOverSheet()
    const pw = screen.getByTestId('sources-confirm-password') as HTMLInputElement
    await waitFor(() => expect(document.activeElement).toBe(pw))
    fireEvent.change(pw, { target: { value: 'pw-1' } })
    // Enter in the field submits its form (jsdom has no implicit submit).
    fireEvent.submit(pw.form!)
    expect(await answer()).toBe('tok_1')
    expect(h.daemonCliPost).toHaveBeenCalledWith('vault/confirm/finish', expect.objectContaining({ action: 'agent-access-on', secretId: ASK.secretId, method: 'connect-password', password: 'pw-1' }))
    await waitFor(() => expect(screen.queryByTestId('presence-confirm-sheet')).toBeNull())
    expect(sheetCancel).not.toHaveBeenCalled()
    expect(screen.getByTestId('sheet-frame')).toBeTruthy()
  })

  it('Esc cancels the confirm only, not the sheet under it', async () => {
    const { answer, sheetCancel } = await raiseOverSheet()
    fireEvent.keyDown(screen.getByTestId('sources-confirm-password'), { key: 'Escape' })
    expect(await answer()).toBeNull()
    await waitFor(() => expect(screen.queryByTestId('presence-confirm-sheet')).toBeNull())
    expect(sheetCancel).not.toHaveBeenCalled()
  })

  it('a press inside the confirm keeps it open; one on its own scrim cancels only it', async () => {
    const { answer, sheetCancel } = await raiseOverSheet()
    fireEvent.pointerDown(screen.getByTestId('sources-confirm-password'))
    fireEvent.pointerDown(screen.getByTestId('presence-confirm-reason'))
    expect(screen.getByTestId('presence-confirm-sheet')).toBeTruthy()
    const presenceScrim = screen.getByTestId('presence-confirm-sheet').closest('[data-scrim]')!
    fireEvent.pointerDown(presenceScrim)
    expect(await answer()).toBeNull()
    await waitFor(() => expect(screen.queryByTestId('presence-confirm-sheet')).toBeNull())
    expect(sheetCancel).not.toHaveBeenCalled()
  })
})

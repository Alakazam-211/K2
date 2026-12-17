// @vitest-environment jsdom
// The Clone dialog's options panel: Enter on a focused Cancel closes it and
// never also starts the clone.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@/stores/projects', () => ({
  useProjectsStore: { getState: () => ({ projects: [], fetchProjects: vi.fn(), setActiveProject: vi.fn() }) },
}))

import CloneToDialog from './CloneToDialog'
import { useCloneToDialogStore } from '../../stores/clone-to-dialog'
import { normalizePreview } from '../../lib/clone-options'
import { commandHeld, noteAsked } from '@/lib/dialog-keys'
import { watchCoveredRoom } from '@/lib/covered-room-focus'
import { usePageViewStore } from '@/stores/page-view'
import { SETTINGS_OVERLAY_Z, WORKING_DIALOG_Z } from '@/lib/overlay-layers'

// The dialogs here were asked for (a press, a menu item); one that opens by
// itself is lib/dialog-keys.test.tsx.
beforeEach(() => noteAsked())

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0))

async function open(): Promise<void> {
  useCloneToDialogStore.getState().start({
    projectPath: '/w',
    projectName: 'sales',
    host: null,
    pull: true,
    onConfirm: vi.fn(),
    optionDeps: {
      lookupTarget: async () => ({ target: { recipient: 'age1dest', vault_id: 'vault-d', label: 'This computer' } }),
      fetchPreview: async () =>
        normalizePreview({
          threads: { available: false },
          secrets: { available: true, rows: [], notCarried: [] },
          envFiles: [],
          callerCanCopySecrets: true,
        }),
      carryConfirm: async () => 'c',
    },
  })
  await flush()
  await flush()
}

beforeEach(() => useCloneToDialogStore.getState().close())
afterEach(() => cleanup())

describe('guard: CloneToDialog Enter on Cancel', () => {
  it('guard: Enter on the focused Cancel closes and never calls confirm()', async () => {
    await open()
    render(<CloneToDialog />)
    const confirm = vi.fn(async () => {})
    act(() => useCloneToDialogStore.setState({ confirm }))
    const cancel = screen.getByRole('button', { name: 'Cancel' })
    cancel.focus()
    // A browser presses the focused button on Enter unless a handler took it.
    const notTaken = fireEvent.keyDown(cancel, { key: 'Enter' })
    if (notTaken) fireEvent.click(cancel)
    await act(async () => {})
    expect(confirm).not.toHaveBeenCalled()
    expect(useCloneToDialogStore.getState().isOpen).toBe(false)
  })
})

it('guard: started over a page, the clone stays above it with its progress and result; a page opened after that covers it, and nothing waits on it there', async () => {
  const stop = watchCoveredRoom()
  try {
    await open()
    render(<CloneToDialog />)
    const confirm = vi.fn(async () => {})
    act(() => useCloneToDialogStore.setState({ confirm }))
    const layers = (): number[] => [...document.querySelectorAll<HTMLElement>('[data-testid="clone-dialog-scrim"], [data-dialog-box]')].map((e) => Number((e.style.zIndex ? e : e.closest<HTMLElement>('[style*="z-index"]'))!.style.zIndex))
    expect(Math.min(...layers())).toBeGreaterThan(SETTINGS_OVERLAY_Z)
    act(() => usePageViewStore.setState({ page: 'projects' }))
    fireEvent.keyDown(document.body, { key: 'Enter' })
    expect(confirm).toHaveBeenCalledTimes(1)
    // The page it started on stays under it: progress, then the result, in sight.
    for (const stage of ['uploading', 'done', 'error'] as const) {
      act(() => useCloneToDialogStore.setState({ phase: 'running', stage }))
      expect([stage, Math.min(...layers()) > SETTINGS_OVERLAY_Z]).toEqual([stage, true])
    }
    expect(commandHeld()).toBe(true)
    // The cursor in it, on one of its buttons.
    const button = document.querySelector<HTMLElement>('[data-testid="clone-dialog"] button')!
    button.focus()
    const inert = (): boolean[] => ['[data-testid="clone-dialog-scrim"]', '[data-dialog-box]'].map((sel) => document.querySelector(sel)!.closest('[inert]') !== null)
    expect(inert()).toEqual([false, false])
    // Another page opens over it: it lies under the pages, dim and box, and nothing waits on it there.
    act(() => usePageViewStore.setState({ page: 'wiki' }))
    expect(layers()).toEqual([WORKING_DIALOG_Z, WORKING_DIALOG_Z])
    expect(commandHeld()).toBe(false)
    // Nor can a key reach it: scrim and box are inert behind the page.
    expect(inert()).toEqual([true, true])
    button.blur()
    // Back on the workspace it is on top again, its result asked about first, and the cursor is where it was.
    act(() => usePageViewStore.setState({ page: 'agents' }))
    expect(Math.min(...layers())).toBeGreaterThan(SETTINGS_OVERLAY_Z)
    expect(commandHeld()).toBe(true)
    expect(inert()).toEqual([false, false])
    expect(document.activeElement).toBe(button)
  } finally {
    stop()
    act(() => usePageViewStore.setState({ page: 'agents' }))
  }
})

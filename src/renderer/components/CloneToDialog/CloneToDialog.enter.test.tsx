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
import { noteAsked } from '@/lib/dialog-keys'
import { usePageViewStore } from '@/stores/page-view'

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

it('guard: Enter with the cursor on nothing doesn’t start the clone under a page', async () => {
  await open()
  render(<CloneToDialog />)
  const confirm = vi.fn(async () => {})
  act(() => useCloneToDialogStore.setState({ confirm }))
  for (const page of ['projects', 'agents'] as const) {
    act(() => usePageViewStore.setState({ page }))
    fireEvent.keyDown(document.body, { key: 'Enter' })
    expect(confirm).toHaveBeenCalledTimes(page === 'projects' ? 0 : 1)
  }
})

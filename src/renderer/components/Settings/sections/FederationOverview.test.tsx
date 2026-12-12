// @vitest-environment jsdom
// "Couldn't read the list" is not the same as "no agents", and Try again
// reads it again. Removing a connection asks first.
import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearSectionCache } from '../section-cache'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
const list = vi.hoisted(() => vi.fn())
const remove = vi.hoisted(() => vi.fn(async () => undefined))
vi.mock('@/lib/federation', async (orig) => ({
  ...(await orig<typeof import('@/lib/federation')>()),
  listAllRemoteConnections: list,
  removeRemoteConnection: remove,
}))

import { FederationOverview } from './FederationOverview'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'

const CONN = {
  remote: true,
  address: 'ai::partner.k2.dev',
  host: 'partner.k2.dev',
  agent: 'ai',
  gone: false,
  sourceWorkspace: 'Corvina',
  sourcePath: '/srv/corvina',
}

async function clickRemove(): Promise<void> {
  list.mockResolvedValue([CONN])
  render(<FederationOverview />)
  fireEvent.click(await screen.findByRole('button', { name: 'Remove ai::partner.k2.dev from Corvina' }))
  await waitFor(() => expect(useConfirmDialogStore.getState().isOpen).toBe(true))
}

afterEach(() => {
  cleanup()
  list.mockReset()
  remove.mockClear()
  useConfirmDialogStore.setState({ isOpen: false, onResolve: null })
})

// Each test starts with no section remembered from the one before.
afterEach(() => clearSectionCache())

describe('FederationOverview', () => {
  it('says the list could not be read, and Try again recovers', async () => {
    list.mockRejectedValueOnce(new Error('internal error'))
    list.mockResolvedValueOnce([])
    render(<FederationOverview />)
    await waitFor(() => screen.getByText('Couldn’t load agents on other servers'))
    expect(screen.getByText('The server said: internal error.')).toBeTruthy()
    expect(screen.queryByText('No agents connected yet')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }))
    await waitFor(() => screen.getByText('No agents connected yet'))
  })

  it('Remove asks first, names the agent with its server and says what happens', async () => {
    await clickRemove()
    const dialog = useConfirmDialogStore.getState()
    expect(dialog.confirmDestructive).toBe(true)
    expect(dialog.confirmLabel).toBe('Remove')
    // A remote agent is always named with its server (its name is the
    // peer's to choose, and may look like an agent here).
    expect(dialog.title).toBe('Remove ai::partner.k2.dev from Corvina?')
    expect(dialog.message).toContain('Corvina stops being able to message ai::partner.k2.dev.')
    expect(dialog.message).toContain('The server stays paired')
    expect(remove).not.toHaveBeenCalled()
  })

  it('cancelling keeps the connection', async () => {
    await clickRemove()
    act(() => useConfirmDialogStore.getState().close())
    await act(async () => {})
    expect(remove).not.toHaveBeenCalled()
  })

  it('confirming removes the connection and says so', async () => {
    await clickRemove()
    list.mockResolvedValue([])
    act(() => useConfirmDialogStore.getState().onResolve?.(true))
    await waitFor(() => expect(remove).toHaveBeenCalledWith('/srv/corvina', 'ai::partner.k2.dev'))
    await waitFor(() => screen.getByText('Removed ai::partner.k2.dev from Corvina.'))
  })

  it('a gone agent says where to add it again, with a link to that tab', async () => {
    const open = vi.fn()
    const prevOpen = useSettingsStore.getState().openSettings
    useSettingsStore.setState({ openSettings: open } as never)
    useProjectsStore.setState({ projects: [{ id: 'p-corvina', name: 'Corvina', path: '/srv/corvina' }] } as never)
    try {
      list.mockResolvedValue([{ ...CONN, gone: true }])
      render(<FederationOverview />)
      const note = await screen.findByText(/Add it again from Corvina’s Connections tab\./)
      expect(note.textContent).toContain('Its workspace is no longer on partner.k2.dev.')
      fireEvent.click(screen.getByRole('button', { name: 'Open Corvina’s Connections tab' }))
      expect(open).toHaveBeenCalledWith('projects', 'p-corvina', 'connections')
    } finally {
      useSettingsStore.setState({ openSettings: prevOpen } as never)
      useProjectsStore.setState({ projects: [] } as never)
    }
  })

  it('a Remove that fails says so on the row and keeps it', async () => {
    remove.mockRejectedValueOnce(new Error('database is locked'))
    await clickRemove()
    act(() => useConfirmDialogStore.getState().onResolve?.(true))
    const problem = await screen.findByTestId('connections-agent-remove-error')
    expect(problem.textContent).toContain('Couldn’t remove ai::partner.k2.dev.')
    expect(problem.textContent).toContain('The server said: database is locked.')
    expect(document.querySelector('[data-agent-row="ai::partner.k2.dev"]')).not.toBeNull()
  })
})

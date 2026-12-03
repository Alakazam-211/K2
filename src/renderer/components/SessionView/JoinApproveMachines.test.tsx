// @vitest-environment jsdom
// The `compute.join.approve` card's machines (0.47.1): the name the server
// made from the hostname, beside the hostname the machine reported, and a
// Rename before Allow (the owner's own rename call).

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'

vi.mock('@/lib/daemon-cli', async (importOriginal) => {
  const orig = await importOriginal<typeof import('@/lib/daemon-cli')>()
  return { ...orig, daemonCliPost: vi.fn() }
})

import { daemonCliPost } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import type { PermissionItem } from './permissionCardView'
import { JoinApproveMachines, joinApproveMachines } from './JoinApproveMachines'

const post = vi.mocked(daemonCliPost)
const SCOPE = { serverSupports: () => true } as unknown as ServerScope

function item(): PermissionItem {
  return {
    action: 'compute.join.approve',
    values: [
      { key: 'workspace', value: 'builder' },
      { key: 'nodes', value: 'alexs-macbook-pro' },
      { key: 'alexs-macbook-pro', value: 'from hostname Alexs-MacBook_Pro.local · says: macos 15.2 arm64 (unverified) · joined 14:02 by ’ci pool’ over lan' },
    ],
  } as unknown as PermissionItem
}

beforeEach(() => {
  post.mockReset()
  post.mockResolvedValue({ ok: true, node: 'alex-mbp' })
})
afterEach(cleanup)

describe('the join approval card’s machines', () => {
  it('lists only the machines, each with the name and the reported hostname', () => {
    expect(joinApproveMachines(item()).map((m) => m.name)).toEqual(['alexs-macbook-pro'])
    render(<JoinApproveMachines item={item()} scope={null} />)
    const row = screen.getByTestId('join-approve-machine-alexs-macbook-pro')
    expect(row.textContent).toContain('alexs-macbook-pro')
    expect(row.textContent).toContain('from hostname Alexs-MacBook_Pro.local')
    // No scope (not the owner, or answered): no Rename.
    expect(within(row).queryByRole('button', { name: 'Rename alexs-macbook-pro' })).toBeNull()
  })

  it('the owner renames before Allow: a bad name is caught here, a good one is sent', async () => {
    render(<JoinApproveMachines item={item()} scope={SCOPE} />)
    fireEvent.click(screen.getByRole('button', { name: 'Rename alexs-macbook-pro' }))
    const input = screen.getByRole('textbox', { name: 'New name for alexs-macbook-pro' }) as HTMLInputElement
    fireEvent.change(input, { target: { value: 'my mac' } })
    fireEvent.click(screen.getByTestId('join-approve-save'))
    expect(screen.getByTestId('join-approve-rename-error').textContent).toContain('1 to 32 of a–z, 0–9 and -')
    expect(post).not.toHaveBeenCalled()
    fireEvent.change(input, { target: { value: 'Alex-MBP' } })
    fireEvent.click(screen.getByTestId('join-approve-save'))
    await waitFor(() => expect(post).toHaveBeenCalledWith(SCOPE, 'compute/nodes/rename', { node: 'alexs-macbook-pro', name: 'alex-mbp' }))
    await waitFor(() => expect(screen.getByTestId('join-approve-machine-alex-mbp')).toBeTruthy())
    expect(screen.getByTestId('join-approve-machine-alex-mbp').textContent).toContain('from hostname Alexs-MacBook_Pro.local')
  })

  it('a taken name says so', async () => {
    post.mockRejectedValueOnce(new Error(JSON.stringify({ error: { code: 'name_taken', hint: "'mini' is taken" } })))
    render(<JoinApproveMachines item={item()} scope={SCOPE} />)
    fireEvent.click(screen.getByRole('button', { name: 'Rename alexs-macbook-pro' }))
    fireEvent.change(screen.getByRole('textbox', { name: 'New name for alexs-macbook-pro' }), { target: { value: 'mini' } })
    fireEvent.click(screen.getByTestId('join-approve-save'))
    await waitFor(() => expect(screen.getByTestId('join-approve-rename-error').textContent).toBe('mini is taken by another machine.'))
  })
})

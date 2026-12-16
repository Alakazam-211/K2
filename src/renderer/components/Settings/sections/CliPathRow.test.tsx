// @vitest-environment jsdom
// Brand k5's command row (0.47.6): no version, no install card. The app and
// the daemon put the command on PATH themselves; Settings shows one "Add to
// PATH" row only while a new Terminal window won't find it.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const tauri = vi.hoisted(() => ({
  calls: [] as string[],
  status: null as unknown,
  statusError: null as Error | null,
  after: null as unknown,
  installError: null as Error | null,
  web: false,
}))

vi.mock('@/lib/is-web', () => ({ isWebClient: () => tauri.web }))

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    tauri.calls.push(cmd)
    if (cmd === 'cli_install_status') {
      if (tauri.statusError) throw tauri.statusError
      return tauri.status
    }
    if (cmd === 'cli_install') {
      if (tauri.installError) throw tauri.installError
      tauri.status = tauri.after
      return '/Users/pat/.local/bin/k5'
    }
    throw new Error(`unexpected command ${cmd}`)
  }),
}))

import { CliPathRow, cliPathGap, type CliPathStatus } from './CliPathRow'
import { useToastStore } from '@/stores/toast'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'

const path = (over: Partial<NonNullable<CliPathStatus['path']>> = {}): NonNullable<CliPathStatus['path']> => ({
  userBin: '/Users/pat/.local/bin',
  shell: '/bin/zsh',
  startupFile: '/Users/pat/.zprofile',
  newTerminalsFindIt: true,
  ...over,
})
const found: CliPathStatus = { installed: true, path: path() }
const unlinked: CliPathStatus = { installed: true, path: path({ newTerminalsFindIt: false }) }

const rowEl = (): HTMLElement | null => document.querySelector<HTMLElement>('[data-settings-id="general.cli-path"]')
const settle = async (): Promise<void> => {
  await act(async () => {
    await Promise.resolve()
  })
}

beforeEach(() => {
  tauri.calls = []
  tauri.status = found
  tauri.statusError = null
  tauri.after = found
  tauri.installError = null
  tauri.web = false
  useToastStore.setState({ toasts: [] })
})
afterEach(cleanup)

describe('cliPathGap', () => {
  it('nothing while new Terminal windows find the command, or before the status is read', () => {
    expect(cliPathGap(null)).toBeNull()
    expect(cliPathGap(found)).toBeNull()
    // Windows reports no PATH facts: installed is the whole answer.
    expect(cliPathGap({ installed: true })).toBeNull()
    expect(cliPathGap({ installed: true, path: null })).toBeNull()
  })

  it('missing: one click adds it, unless the shell is one the app cannot set PATH for', () => {
    expect(cliPathGap({ installed: false })).toEqual({ line: "New Terminal windows won't find it.", canAdd: true })
    expect(cliPathGap(unlinked)).toEqual({ line: "New Terminal windows won't find it.", canAdd: true })
    expect(cliPathGap({ installed: true, path: path({ newTerminalsFindIt: false, startupFile: null, shell: '/bin/nu' }) })).toEqual({
      line: `New Terminal windows won't find it: ${PRODUCT_NAME} can't set PATH for /bin/nu. Add /Users/pat/.local/bin to your PATH.`,
      canAdd: false,
    })
  })
})

describe('CliPathRow', () => {
  it('draws nothing (no version, no status) while the command is on PATH', async () => {
    const { container } = render(<CliPathRow primary />)
    await settle()
    expect(tauri.calls).toEqual(['cli_install_status'])
    expect(container.innerHTML).toBe('')
  })

  it('draws nothing when the status cannot be read', async () => {
    tauri.statusError = new Error('no such command')
    const { container } = render(<CliPathRow primary />)
    await settle()
    expect(container.innerHTML).toBe('')
  })

  it('missing from PATH: Add to PATH runs the no-admin install, then the row goes', async () => {
    tauri.status = unlinked
    render(<CliPathRow primary />)
    const add = await screen.findByRole('button', { name: 'Add to PATH' })
    expect(rowEl()?.textContent).toContain(`${CLI_NAME} command`)
    expect(rowEl()?.textContent).toContain("New Terminal windows won't find it.")
    expect(rowEl()?.textContent).not.toMatch(/version|beta/i)
    await act(async () => {
      fireEvent.click(add)
    })
    expect(tauri.calls).toContain('cli_install')
    expect(tauri.calls).not.toContain('cli_install_system')
    await waitFor(() => expect(rowEl()).toBeNull())
    expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(
      `Added the ${CLI_NAME} command to your PATH. Open a new Terminal window to use it.`,
    )
  })

  it('a failed add says why and keeps the row', async () => {
    tauri.status = { installed: false, path: path({ newTerminalsFindIt: false }) }
    tauri.installError = new Error('~/.local/bin/k5 is a folder, so it was left alone')
    render(<CliPathRow primary={false} />)
    fireEvent.click(await screen.findByRole('button', { name: 'Add to PATH' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('is a folder, so it was left alone'))
    expect(rowEl()).not.toBeNull()
  })

  // The hosted web client's tauri shim answers cli_install_status with
  // {installed: false} and cli_install with null: no row there, nothing asked.
  it('the web client draws nothing and asks nothing', async () => {
    tauri.web = true
    tauri.status = { installed: false }
    const { container } = render(<CliPathRow primary />)
    await settle()
    expect(container.innerHTML).toBe('')
    expect(tauri.calls).toEqual([])
  })

  it('an add that leaves new Terminal windows still without it says so, never a success toast', async () => {
    tauri.status = unlinked
    tauri.after = unlinked
    render(<CliPathRow primary />)
    fireEvent.click(await screen.findByRole('button', { name: 'Add to PATH' }))
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain("New Terminal windows still won't find it"))
    expect(useToastStore.getState().toasts).toEqual([])
  })

  it('a shell the app cannot set PATH for: the line says what to do, with no button', async () => {
    tauri.status = { installed: true, path: path({ newTerminalsFindIt: false, startupFile: null, shell: '/bin/nu' }) }
    render(<CliPathRow primary />)
    await waitFor(() => expect(rowEl()?.textContent).toContain('Add /Users/pat/.local/bin to your PATH.'))
    expect(screen.queryByRole('button')).toBeNull()
  })
})

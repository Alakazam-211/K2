// @vitest-environment jsdom
// Home → Projects: the Add picker (H4; K2 Design's spec §2.2). Your other
// servers on the left with their state; the chosen server's projects on
// the right. Already-added ones are checked and locked; a server that
// can't list says why and is never read; Add writes only your Homes items.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import React from 'react'
import type { ProjectGroup } from './projects-api'

const h = vi.hoisted(() => ({
  lists: [] as string[],
  signIn: vi.fn(),
  servers: [] as { hostKey: string; label: string }[],
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/components/Home/room/RoomFailure', () => ({
  roomFailureActions: (hostKey: string) => ({ signIn: () => h.signIn(hostKey), retry: vi.fn(), openServer: vi.fn() }),
}))
vi.mock('@/stores/home-projects-live-instance', async () => {
  const { createHomeProjectsLive } = await import('@/stores/home-projects-live')
  const group = (id: string, name: string, memberCount: number): ProjectGroup => ({
    id,
    name,
    pocWorkspaceId: null,
    pinned: false,
    color: null,
    sortOrder: 0,
    createdAt: 1,
    updatedAt: 1,
    memberCount,
  })
  const engine = createHomeProjectsLive({
    label: (k) => (k === 'lab.example' ? 'lab' : 'studio'),
    prepare: async (k) => (k === 'studio.example' ? { state: 'sign-in', detail: 'Sign in to see its projects.' } : null),
    fetchGroups: async (k) => {
      h.lists.push(k)
      return [group('g1', 'Launch film', 3), group('g2', 'Ops', 1)]
    },
    fetchCounts: async () => null,
    now: () => 1,
  })
  return { homeProjectsLive: () => engine, pickerServers: () => h.servers }
})

import { AddProjectsPicker } from './AddProjectsPicker'
import { useHomeProjectsStore } from '@/stores/home-projects'

beforeEach(() => {
  h.lists = []
  h.signIn.mockReset()
  h.servers = [
    { hostKey: 'lab.example', label: 'lab' },
    { hostKey: 'studio.example', label: 'studio' },
  ]
  useHomeProjectsStore.setState({ projects: [{ address: 'g2::lab.example', label: 'Ops' }] })
})

afterEach(() => {
  cleanup()
})

function open(): { onClose: ReturnType<typeof vi.fn>; onAdded: ReturnType<typeof vi.fn> } {
  const onClose = vi.fn()
  const onAdded = vi.fn()
  render(<AddProjectsPicker onClose={onClose} onAdded={onAdded} />)
  return { onClose, onAdded }
}

describe('the Add picker', () => {
  it('lists the chosen server’s projects; one already on your Home is checked, locked and says so', async () => {
    open()
    expect(screen.getByRole('dialog', { name: 'Add projects from another server' })).toBeTruthy()
    const servers = screen.getByRole('listbox', { name: 'Your other servers' })
    expect(servers.querySelectorAll('[role="option"]')).toHaveLength(2)
    await waitFor(() => expect(screen.getByRole('option', { name: 'Launch film, 3 agents' })).toBeTruthy())
    const ops = screen.getByRole('option', { name: 'Ops, 1 agent, on your Home' })
    expect(ops.getAttribute('aria-disabled')).toBe('true')
    expect(ops.getAttribute('aria-selected')).toBe('true')
    expect(ops.textContent).toContain('On your Home')
    expect(screen.getByRole('option', { name: 'lab, 2 projects' })).toBeTruthy()
  })

  it('tick, then Add: only your Homes item is written (address and label), the dialog closes and names what it added', async () => {
    const { onClose, onAdded } = open()
    const launch = await screen.findByRole('option', { name: 'Launch film, 3 agents' })
    const add = (): HTMLButtonElement => screen.getByRole('button', { name: /^Add/ }) as HTMLButtonElement
    expect(add().disabled).toBe(true)
    expect(add().textContent).toBe('Add')
    fireEvent.click(launch)
    expect(add().textContent).toBe('Add 1 project')
    // A locked row doesn't tick.
    fireEvent.click(screen.getByRole('option', { name: 'Ops, 1 agent, on your Home' }))
    expect(add().textContent).toBe('Add 1 project')
    fireEvent.click(add())
    expect(useHomeProjectsStore.getState().projects).toEqual([
      { address: 'g2::lab.example', label: 'Ops' },
      { address: 'g1::lab.example', label: 'Launch film' },
    ])
    expect(onClose).toHaveBeenCalled()
    expect(onAdded).toHaveBeenCalledWith(['g1::lab.example'])
  })

  it('a server that says sign in: its note and that server’s own sign-in; it is never read', async () => {
    open()
    await screen.findByRole('option', { name: 'Launch film, 3 agents' })
    fireEvent.click(screen.getByRole('option', { name: /^studio/ }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Sign in to studio to see its projects.'))
    fireEvent.click(screen.getByRole('button', { name: 'Sign in' }))
    expect(h.signIn).toHaveBeenCalledWith('studio.example')
    expect(h.lists).not.toContain('studio.example')
  })

  it('opens on the server picked last; keys: ↓ moves between servers, Space ticks a project, ⌘Enter adds', async () => {
    const { onAdded } = open()
    // The test before picked studio: this open starts there.
    expect(screen.getByRole('option', { name: /^studio/ }).getAttribute('aria-selected')).toBe('true')
    const lab = screen.getByRole('option', { name: /^lab/ })
    act(() => {
      fireEvent.keyDown(screen.getByRole('option', { name: /^studio/ }), { key: 'ArrowUp' })
    })
    await screen.findByRole('option', { name: 'Launch film, 3 agents' })
    act(() => {
      fireEvent.keyDown(lab, { key: 'ArrowDown' })
    })
    expect(screen.getByRole('option', { name: /^studio/ }).getAttribute('aria-selected')).toBe('true')
    act(() => {
      fireEvent.keyDown(screen.getByRole('option', { name: /^studio/ }), { key: 'ArrowUp' })
    })
    await screen.findByRole('option', { name: 'Launch film, 3 agents' })
    fireEvent.keyDown(screen.getByRole('option', { name: 'Launch film, 3 agents' }), { key: ' ' })
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Enter', metaKey: true })
    expect(onAdded).toHaveBeenCalledWith(['g1::lab.example'])
  })

  it('focus starts on the selected server; Esc closes from a server row and from a project row', async () => {
    const first = open()
    const selected = screen.getAllByRole('option').find((o) => o.getAttribute('aria-selected') === 'true' && o.closest('[data-picker-servers]'))
    expect(document.activeElement).toBe(selected)
    fireEvent.keyDown(document.activeElement as Element, { key: 'Escape' })
    expect(first.onClose).toHaveBeenCalledTimes(1)
    cleanup()
    const second = open()
    fireEvent.click(screen.getByRole('option', { name: /^lab/ }))
    const launch = await screen.findByRole('option', { name: 'Launch film, 3 agents' })
    launch.focus()
    fireEvent.keyDown(launch, { key: 'Escape' })
    expect(second.onClose).toHaveBeenCalledTimes(1)
  })

  it('ticks carry across servers: Add stays lit on a server that can’t list, and adds only the ticked project', async () => {
    const { onAdded } = open()
    fireEvent.click(screen.getByRole('option', { name: /^lab/ }))
    fireEvent.click(await screen.findByRole('option', { name: 'Launch film, 3 agents' }))
    const add = (): HTMLButtonElement => screen.getByRole('button', { name: /^Add/ }) as HTMLButtonElement
    expect(add().textContent).toBe('Add 1 project')
    // studio says sign in (it can't list): nothing of it shows, the tick stays.
    fireEvent.click(screen.getByRole('option', { name: /^studio/ }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Sign in to studio'))
    expect(add().textContent).toBe('Add 1 project')
    expect(add().disabled).toBe(false)
    fireEvent.click(add())
    expect(onAdded).toHaveBeenCalledWith(['g1::lab.example'])
    expect(useHomeProjectsStore.getState().projects).toEqual([
      { address: 'g2::lab.example', label: 'Ops' },
      { address: 'g1::lab.example', label: 'Launch film' },
    ])
    expect(h.lists).not.toContain('studio.example')
  })

  it('no other servers: says so', () => {
    h.servers = []
    open()
    expect(screen.getByText('No other servers are saved on this computer.')).toBeTruthy()
  })
})

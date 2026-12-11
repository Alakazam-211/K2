// @vitest-environment jsdom
// Every open dialog says it is one: role="dialog" (alertdialog for a
// destructive confirm), aria-modal and a name from its title. A workspace
// switch reads this (isModalOpen) to leave focus in the dialog rather than
// move it to the terminal behind it.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'

vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: () => {} }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => []) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/components/GitTools/GitToolsNotice', () => ({ GitToolsBanner: () => null }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'git/info') return { currentBranch: 'main' }
    if (route === 'app/list') return { ok: true, apps: [] }
    return []
  }),
  daemonCliGetText: vi.fn(async () => ''),
  daemonCliPost: vi.fn(async () => ({})),
  RecoveringError: class RecoveringError extends Error {},
}))
vi.mock('@/stores/projects', async (importOriginal) => {
  const state = {
    projects: [{ id: 'p1', name: 'acme', path: '/w/acme', workspaces: [] }],
    fetchProjects: async () => {},
    removeProject: async () => {},
  }
  const useProjectsStore = Object.assign((sel: (s: typeof state) => unknown) => sel(state), {
    getState: () => state,
    setState: () => {},
    subscribe: () => () => {},
  })
  return { ...(await importOriginal<Record<string, unknown>>()), useProjectsStore, revealAddedProject: () => {} }
})

import { isModalOpen } from '@/lib/workspace-switch-focus'
import ConfirmDialog from './ConfirmDialog/ConfirmDialog'
import AgentCloseDialog from './AgentCloseDialog/AgentCloseDialog'
import RemoveWorkspaceDialog from './RemoveWorkspaceDialog/RemoveWorkspaceDialog'
import MergeDialog, { useMergeDialogStore } from './MergeDialog/MergeDialog'
import GitInitDialog from './GitInitDialog/GitInitDialog'
import AddWorkspaceDialog from './AddWorkspaceDialog/AddWorkspaceDialog'
import HeartbeatScheduleDialog from './HeartbeatScheduleDialog/HeartbeatScheduleDialog'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useRemoveWorkspaceDialogStore } from '@/stores/remove-workspace-dialog'
import { useGitInitDialogStore } from '@/stores/git-init-dialog'
import { useAddWorkspaceDialogStore } from '@/stores/add-workspace-dialog'
import { useHeartbeatScheduleStore } from '@/stores/heartbeat-schedule'
import type { ActiveAgent } from '@/stores/active-agents'

afterEach(() => {
  cleanup()
  useConfirmDialogStore.setState({ isOpen: false, onResolve: null, choices: null, onChoose: null })
  useRemoveWorkspaceDialogStore.setState({ isOpen: false })
  useMergeDialogStore.setState({ open: false })
  useGitInitDialogStore.setState({ isOpen: false })
  useAddWorkspaceDialogStore.setState({ isOpen: false })
  useHeartbeatScheduleStore.setState({ isOpen: false, projectId: null })
})

function expectModal(role: 'dialog' | 'alertdialog', name: string | RegExp): void {
  expect(isModalOpen()).toBe(true)
  const el = screen.getByRole(role, { name })
  expect(el.getAttribute('aria-modal')).toBe('true')
}

describe('guard: open dialogs are modal dialogs with a name', () => {
  it('guard: ConfirmDialog (plain: dialog)', () => {
    render(<ConfirmDialog />)
    act(() => void useConfirmDialogStore.getState().confirm({ title: 'Rename the tab?', message: 'Rename it.', confirmLabel: 'Rename' }))
    expectModal('dialog', 'Rename the tab?')
  })

  it('guard: ConfirmDialog (destructive: alertdialog)', () => {
    render(<ConfirmDialog />)
    act(() => void useConfirmDialogStore.getState().confirm({ title: 'Remove it?', message: 'It goes.', confirmLabel: 'Remove', destructive: true }))
    expectModal('alertdialog', 'Remove it?')
  })

  it('guard: AgentCloseDialog (alertdialog)', () => {
    const agents = [{ terminalId: 't1', command: 'claude', tabTitle: 'Tab 1' }] as unknown as ActiveAgent[]
    render(<AgentCloseDialog agents={agents} mode="tab" onConfirm={() => {}} onCancel={() => {}} />)
    expectModal('alertdialog', /claude/)
  })

  it('guard: RemoveWorkspaceDialog (alertdialog)', () => {
    render(<RemoveWorkspaceDialog />)
    act(() => useRemoveWorkspaceDialogStore.getState().open({ projectId: 'p1', projectName: 'acme', projectPath: '/w/acme' }))
    expectModal('alertdialog', /Remove/)
  })

  it('guard: MergeDialog (dialog)', () => {
    render(<MergeDialog />)
    act(() => useMergeDialogStore.getState().show('feature', '/w/acme', 'p1', null))
    expectModal('dialog', /Merge/)
  })

  it('guard: GitInitDialog (dialog)', () => {
    render(<GitInitDialog />)
    act(() => useGitInitDialogStore.getState().open('/w/acme', 'acme'))
    expectModal('dialog', /Workspace/)
  })

  it('guard: AddWorkspaceDialog (dialog)', () => {
    render(<AddWorkspaceDialog />)
    act(() => useAddWorkspaceDialogStore.getState().open({ path: '/w/acme', onConfirm: async () => {} }))
    expectModal('dialog', /Add Workspace/)
  })

  it('guard: HeartbeatScheduleDialog (dialog)', () => {
    useHeartbeatScheduleStore.setState({ isOpen: true, projectId: 'p1' })
    render(<HeartbeatScheduleDialog />)
    expectModal('dialog', /Heartbeat/)
  })
})

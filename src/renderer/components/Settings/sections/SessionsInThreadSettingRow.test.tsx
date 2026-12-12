// @vitest-environment jsdom
// "Sessions in the Thread" (prd-sessions-in-the-thread S1, 0356), fail loud:
// the switch sits in the Workspace group, is marked experimental and off by
// default (a missing value from an older daemon is off), a flip stores 0 or
// 1 through /cli/workspace/set and mirrors it into the window's projects
// list, and a failed write shows the error and changes nothing.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: vi.fn(async () => ({ ok: true })) }))
vi.mock('./FolderTrustRow', () => ({ FolderTrustRow: () => <div data-testid="folder-trust" /> }))
vi.mock('@/stores/focus-groups', async () => {
  const { create } = await import('zustand')
  return {
    useFocusGroupsStore: create(() => ({ focusGroups: [], focusGroupsEnabled: false, assignProjectToGroup: async () => {} })),
  }
})
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return {
    useProjectsStore: create<{ projects: { id: string; path: string; sessionsInThread?: number }[]; fetchProjects: () => Promise<void> }>(() => ({
      projects: [{ id: 'p-website', path: '/w/website' }],
      fetchProjects: async () => {},
    })),
  }
})

import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliPost } from '@/lib/daemon-cli'
import { useProjectsStore } from '@/stores/projects'
import { SESSIONS_IN_THREAD_SETTINGS_ID } from '@/lib/sessions-in-thread-setting'
import { SessionsInThreadSettingRow } from './SessionsInThreadSettingRow'
import { WorkspaceGroupSettings } from './WorkspaceGroupSettings'

function scope(): ServerScope {
  return { id: 'primary', isPrimary: true, isRemote: false, serverSupports: () => true } as unknown as ServerScope
}

function theSwitch(): HTMLElement {
  return screen.getByRole('switch', { name: 'Sessions in the Thread' })
}

beforeEach(() => {
  vi.mocked(daemonCliPost).mockClear()
  useProjectsStore.setState({ projects: [{ id: 'p-website', path: '/w/website' }] as never })
})

afterEach(() => cleanup())

describe('Sessions in the Thread switch', () => {
  it('guard: sits in the Workspace group, experimental, off when the row has no value', () => {
    render(<WorkspaceGroupSettings scope={scope()} project={{ id: 'p-website', name: 'website', path: '/w/website', focusGroupId: null }} />)
    expect(screen.getByText('Workspace')).toBeTruthy()
    expect(screen.getByTestId('folder-trust')).toBeTruthy()
    const sw = theSwitch()
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect(sw.getAttribute('data-settings-id')).toBe(SESSIONS_IN_THREAD_SETTINGS_ID)
    expect(screen.getByText('Experimental', { selector: '[data-experimental-tag]' })).toBeTruthy()
  })

  it('guard: the switch writes the field and patches the row', async () => {
    render(<SessionsInThreadSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website', sessionsInThread: 0 }} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(expect.objectContaining({ isPrimary: true }), 'workspace/set', {
      project: '/w/website',
      fields: { sessions_in_thread: '1' },
    })
    expect(useProjectsStore.getState().projects[0].sessionsInThread).toBe(1)
  })

  it('on reads on; flipping stores 0', async () => {
    render(<SessionsInThreadSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website', sessionsInThread: 1 }} />)
    expect(theSwitch().getAttribute('aria-checked')).toBe('true')
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(expect.anything(), 'workspace/set', {
      project: '/w/website',
      fields: { sessions_in_thread: '0' },
    })
    expect(useProjectsStore.getState().projects[0].sessionsInThread).toBe(0)
  })

  it('a failed write shows the error and changes nothing', async () => {
    vi.mocked(daemonCliPost).mockImplementationOnce(async () => {
      throw new Error('forbidden')
    })
    render(<SessionsInThreadSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website' }} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(screen.getByRole('alert').textContent).toBe('forbidden')
    expect(useProjectsStore.getState().projects[0].sessionsInThread).toBeUndefined()
  })
})

// @vitest-environment jsdom
// "Messages wait while the agent asks something" (0357), fail loud: the
// switch sits in the Workspace group with its words, is on by default (a
// missing value from an older daemon is on), a flip stores 0 or 1 through
// /cli/workspace/set and mirrors it into the window's projects list, and a
// refused write (a Member, say) shows the server's words and changes nothing.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}) }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: vi.fn(async () => ({ ok: true })) }))
vi.mock('./FolderTrustRow', () => ({ FolderTrustRow: () => <div data-testid="folder-trust" /> }))
vi.mock('./BypassConsentRow', () => ({ BypassConsentRow: () => <div data-testid="bypass-consent" /> }))
vi.mock('@/stores/focus-groups', async () => {
  const { create } = await import('zustand')
  return {
    useFocusGroupsStore: create(() => ({ focusGroups: [], focusGroupsEnabled: false, assignProjectToGroup: async () => {} })),
  }
})
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return {
    useProjectsStore: create<{ projects: { id: string; path: string; holdMessagesAtPrompt?: number }[]; fetchProjects: () => Promise<void> }>(() => ({
      projects: [{ id: 'p-website', path: '/w/website' }],
      fetchProjects: async () => {},
    })),
  }
})

import type { ServerScope } from '@/kessel/server-scope'
import { daemonCliPost } from '@/lib/daemon-cli'
import { useProjectsStore } from '@/stores/projects'
import { HOLD_MESSAGES_HINT, HOLD_MESSAGES_LABEL, HOLD_MESSAGES_SETTINGS_ID } from '@/lib/hold-messages-setting'
import { HoldMessagesSettingRow } from './HoldMessagesSettingRow'
import { WorkspaceGroupSettings } from './WorkspaceGroupSettings'

function scope(): ServerScope {
  return { id: 'primary', isPrimary: true, isRemote: false, serverSupports: () => true } as unknown as ServerScope
}

function theSwitch(): HTMLElement {
  return screen.getByRole('switch', { name: HOLD_MESSAGES_LABEL })
}

beforeEach(() => {
  vi.mocked(daemonCliPost).mockClear()
  useProjectsStore.setState({ projects: [{ id: 'p-website', path: '/w/website' }] as never })
})

afterEach(() => cleanup())

describe('Messages wait while the agent asks something', () => {
  it('sits in the Workspace group with its words, on when the row has no value', () => {
    render(<WorkspaceGroupSettings scope={scope()} project={{ id: 'p-website', name: 'website', path: '/w/website', focusGroupId: null }} />)
    const sw = theSwitch()
    expect(sw.getAttribute('aria-checked')).toBe('true')
    expect(sw.getAttribute('data-settings-id')).toBe(HOLD_MESSAGES_SETTINGS_ID)
    expect(screen.getByText(HOLD_MESSAGES_LABEL)).toBeTruthy()
    expect(screen.getByText(HOLD_MESSAGES_HINT)).toBeTruthy()
    expect(HOLD_MESSAGES_LABEL).toBe('Messages wait while the agent asks something')
    expect(HOLD_MESSAGES_HINT).toBe('Off: messages go in right away, as before 0.47.5. A message could then answer the agent’s question.')
  })

  it('turning it off stores 0 and patches the row; on again stores 1', async () => {
    const { rerender } = render(<HoldMessagesSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website' }} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(vi.mocked(daemonCliPost)).toHaveBeenCalledWith(expect.objectContaining({ isPrimary: true }), 'workspace/set', {
      project: '/w/website',
      fields: { hold_messages_at_prompt: '0' },
    })
    expect(useProjectsStore.getState().projects[0].holdMessagesAtPrompt).toBe(0)
    rerender(<HoldMessagesSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website', holdMessagesAtPrompt: 0 }} />)
    expect(theSwitch().getAttribute('aria-checked')).toBe('false')
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(vi.mocked(daemonCliPost)).toHaveBeenLastCalledWith(expect.anything(), 'workspace/set', {
      project: '/w/website',
      fields: { hold_messages_at_prompt: '1' },
    })
    expect(useProjectsStore.getState().projects[0].holdMessagesAtPrompt).toBe(1)
  })

  it('a refused write shows why and changes nothing', async () => {
    vi.mocked(daemonCliPost).mockImplementationOnce(async () => {
      throw new Error('Changing the agent switch needs an admin login on this server.')
    })
    render(<HoldMessagesSettingRow scope={scope()} project={{ id: 'p-website', path: '/w/website' }} />)
    await act(async () => {
      fireEvent.click(theSwitch())
    })
    expect(screen.getByRole('alert').textContent).toContain('admin login')
    expect(useProjectsStore.getState().projects[0].holdMessagesAtPrompt).toBeUndefined()
    expect(theSwitch().getAttribute('aria-checked')).toBe('true')
  })
})

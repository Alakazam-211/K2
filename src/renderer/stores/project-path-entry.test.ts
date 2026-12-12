// The room path index's entry (both the window's and each pinned room's):
// "Sessions in the Thread" (0356) maps a missing value to off, fail loud.

import { describe, expect, it } from 'vitest'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { isSessionsInThreadOn } from '@/lib/sessions-in-thread-setting'
import { projectPathEntry } from './project-path-entry'

function website(extra: Partial<ProjectWithWorkspaces> = {}): ProjectWithWorkspaces {
  return {
    id: 'p-website',
    path: '/w/website',
    workspaces: [
      { id: 'w-2', tabOrder: 2 },
      { id: 'w-1', tabOrder: 1 },
    ],
    ...extra,
  } as unknown as ProjectWithWorkspaces
}

describe('projectPathEntry', () => {
  it('guard: path index maps missing to off', () => {
    const entry = projectPathEntry(website())
    expect(entry.sessionsInThread).toBe(false)
    expect(entry.primaryWorkspaceId).toBe('w-1')
    expect(projectPathEntry(website({ sessionsInThread: 0 })).sessionsInThread).toBe(false)
    expect(projectPathEntry(website({ sessionsInThread: 1 })).sessionsInThread).toBe(true)
  })

  it('keeps the neighbouring switches as they were', () => {
    const entry = projectPathEntry(website({ designModeEnabled: 0, mobileTabEnabled: null, hideApiSessions: 1 }))
    expect(entry).toEqual({
      id: 'p-website',
      path: '/w/website',
      primaryWorkspaceId: 'w-1',
      hideApiSessions: true,
      designMode: false,
      mobileTab: null,
      sessionsInThread: false,
    })
  })

  it('reads the index boolean and the row number alike; null is off', () => {
    expect(isSessionsInThreadOn(undefined)).toBe(false)
    expect(isSessionsInThreadOn({ sessionsInThread: null })).toBe(false)
    expect(isSessionsInThreadOn({ sessionsInThread: true })).toBe(true)
    expect(isSessionsInThreadOn({ sessionsInThread: false })).toBe(false)
  })
})

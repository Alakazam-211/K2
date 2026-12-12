// @vitest-environment jsdom
// Moving a pane to another conversation (a session swap in the Chat tab, a
// conversation switch, a respawn the server names) shows that conversation's
// saved view in the first render for it: never one frame of the previous
// view or the "New agents open in" default first.
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { renderHook } from '@testing-library/react'

vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: (sel: (s: { activeHost: 'local' }) => unknown) => sel({ activeHost: 'local' }),
  activeHostKey: () => 'local',
}))

import { useSessionViewTab } from './useSessionViewTab'

const PRIMARY = { isPrimary: true, hostKey: 'local' }

describe('useSessionViewTab: the first frame', () => {
  beforeEach(() => localStorage.clear())

  it('guard: swapping the key renders the saved view on the first render, with no intermediate view', () => {
    localStorage.setItem('local|k2:session-view-tab:conv-a', 'terminal')
    localStorage.setItem('local|k2:session-view-tab:conv-b', 'thread')
    const seen: Array<[string, string]> = []
    const hook = renderHook(
      ({ key }: { key: string }) => {
        const v = useSessionViewTab(key, PRIMARY)
        seen.push([key, v.viewTab])
        return v
      },
      { initialProps: { key: 'conv-a' } },
    )
    expect(hook.result.current.viewTab).toBe('terminal')
    hook.rerender({ key: 'conv-b' })
    expect(hook.result.current.viewTab).toBe('thread')
    // Every render for conv-b already had its view.
    expect(seen.filter(([k]) => k === 'conv-b').map(([, v]) => v).every((v) => v === 'thread')).toBe(true)
    hook.rerender({ key: 'conv-a' })
    expect(seen.filter(([k]) => k === 'conv-a').map(([, v]) => v).every((v) => v === 'terminal')).toBe(true)
  })

  it('guard: a conversation with no saved view shows the new-agent default at once, and remembers it', () => {
    localStorage.setItem('local|k2:session-view-tab:conv-a', 'terminal')
    const seen: Array<[string, string]> = []
    const hook = renderHook(
      ({ key }: { key: string }) => {
        const v = useSessionViewTab(key, PRIMARY)
        seen.push([key, v.viewTab])
        return v
      },
      { initialProps: { key: 'conv-a' } },
    )
    hook.rerender({ key: 'conv-new' })
    const views = new Set(seen.filter(([k]) => k === 'conv-new').map(([, v]) => v))
    expect(views.size).toBe(1)
    expect(views.has('terminal')).toBe(false)
    expect(localStorage.getItem('local|k2:session-view-tab:conv-new')).toBe(hook.result.current.viewTab)
  })
})

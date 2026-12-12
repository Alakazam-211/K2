// @vitest-environment jsdom
// A sidecar shown in the Chat tab: its own header (it isn't the workspace's
// primary session), plus "Back to Primary", which only that swap shows.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, screen } from '@testing-library/react'

vi.mock('@/components/Thread/ThreadSenderAvatars', () => ({
  AgentAvatar: () => <span data-testid="avatar" />,
}))

import { renderInRoom, testRoom } from '@/test-utils/room'
import { primaryScope } from '@/kessel/server-scope'
import { SidecarSessionHeader, sessionHeaderShows } from '@/components/SessionView/AgentSessionChrome'
import type { SessionViewTab } from '@/components/SessionView/sessionViewTab'
import { SessionsSwapContext, type SessionsSwap } from './sessionsSwap'

afterEach(cleanup)

const room = testRoom({ tabs: {}, scope: primaryScope() })

function header(viewTab: SessionViewTab, swap: SessionsSwap | null) {
  return (
    <SessionsSwapContext.Provider value={swap}>
      <SidecarSessionHeader
        title="reviewer"
        addr="website/reviewer"
        terminalRevealed={false}
        onToggleTerminal={() => {}}
        terminalAvailable
        viewTab={viewTab}
        splitLeft="terminal"
        splitRight="thread"
        onViewTabChange={() => {}}
        onSplitLeft={() => {}}
        onSplitRight={() => {}}
        onRefresh={() => {}}
        refreshing={false}
      />
    </SessionsSwapContext.Provider>
  )
}

describe('a sidecar in the Chat tab', () => {
  it('guard: sidecar header has no history control and says Refresh session', () => {
    for (const view of ['thread', 'terminal', 'split', 'chatter'] as const) {
      renderInRoom(room, header(view, { back: () => {}, name: 'reviewer' }))
      expect(screen.queryByRole('button', { name: 'Switch pinned chat session' })).toBeNull()
      expect(screen.queryByRole('button', { name: /Switch Primary/ })).toBeNull()
      expect(screen.getByRole('button', { name: 'Refresh session' })).not.toBeNull()
      cleanup()
    }
  })

  it('guard: Back to Primary shows only in the Chat tab swap', () => {
    const back = vi.fn()
    for (const view of ['thread', 'terminal', 'split', 'chatter'] as const) {
      renderInRoom(room, header(view, { back, name: 'reviewer' }))
      const btn = screen.getByRole('button', { name: 'Back to Primary' })
      fireEvent.click(btn)
      cleanup()
      // The same sidecar in its own tab (popped out, or the switch off): none.
      renderInRoom(room, header(view, null))
      expect(screen.queryByRole('button', { name: 'Back to Primary' })).toBeNull()
      cleanup()
    }
    expect(back).toHaveBeenCalledTimes(4)
  })

  it('guard: Back leads the right group (before Token and restart); in split view it ends the bar\'s left group', () => {
    renderInRoom(room, header('thread', { back: () => {}, name: 'reviewer' }))
    let back = screen.getByRole('button', { name: 'Back to Primary' })
    expect(back.parentElement?.firstElementChild).toBe(back)
    expect(back.parentElement?.contains(screen.getByRole('button', { name: 'Refresh session' }))).toBe(true)
    cleanup()
    renderInRoom(room, header('split', { back: () => {}, name: 'reviewer' }))
    back = screen.getByRole('button', { name: 'Back to Primary' })
    expect(back.parentElement?.getAttribute('data-split-bar-group')).toBe('left')
    expect(back.parentElement?.lastElementChild).toBe(back)
  })

  it('the back and sessions objects are drawn in every view', () => {
    for (const view of ['thread', 'terminal', 'split', 'chatter'] as const) {
      expect(sessionHeaderShows('back', view)).toBe(true)
      expect(sessionHeaderShows('sessions', view)).toBe(true)
    }
  })
})

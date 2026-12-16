// Shared non-mock helpers for the AgentChatPane test suite.
// Imported statically by AgentChatPane*.test.tsx (never dynamically inside vi.mock).

import { expect, vi } from 'vitest'
import { cleanup, configure, screen, waitFor } from '@testing-library/react'
import { createStore } from 'zustand/vanilla'
import { testRoom } from '@/test-utils/room'
import type { PresenceView } from '@/stores/server-view'

export function configureAgentChatPaneTest(): void {
  // Many tests here wait on real-time async renders (2-5 s under load), so
  // keep a 15 s test timeout and 5 s Testing Library async timeout.
  vi.setConfig({ testTimeout: 15_000 })
  configure({ asyncUtilTimeout: 5_000 })
}

export interface AgentChatPaneHarness {
  supported: { value: boolean }
  daemonCliPost: ReturnType<typeof vi.fn<(route: string, body?: unknown) => Promise<unknown>>>
  daemonCliGet: ReturnType<typeof vi.fn<(route: string, params?: unknown) => Promise<unknown>>>
  sessionHandlers: {
    current: null | {
      onAdded?: (e: unknown) => void
      onRemoved?: (e: unknown) => void
    }
  }
  unsubscribe: ReturnType<typeof vi.fn>
  terminalProps: { current: null | Record<string, unknown> }
  terminalMountCount: { value: number }
  activeIds: { value: Set<string> }
  setChatSession: ReturnType<typeof vi.fn<(project: string, sessionId: string, provider?: string, thread?: string) => Promise<void>>>
  resumeChatArgs: ReturnType<typeof vi.fn>
  stampAgentSessionId: ReturnType<typeof vi.fn>
  addTabToGroup: ReturnType<typeof vi.fn>
  alive: { value: boolean }
  lookups: { value: number }
}

export function resetAgentChatPaneHarness(h: AgentChatPaneHarness): void {
  cleanup()
  h.supported.value = true
  h.daemonCliPost.mockClear()
  h.daemonCliGet.mockClear()
  h.setChatSession.mockClear()
  h.resumeChatArgs.mockClear()
  h.stampAgentSessionId.mockClear()
  h.addTabToGroup.mockClear()
  h.unsubscribe.mockClear()
  h.sessionHandlers.current = null
  h.terminalProps.current = null
  h.terminalMountCount.value = 0
  h.activeIds.value = new Set()
  h.alive.value = true
  h.lookups.value = 0
}

export class FakeWS {
  url: string
  onmessage: ((ev: { data: string }) => void) | null = null
  constructor(url: string) {
    this.url = url
  }
  close() {}
}

export const EMPTY_PRESENCE = createStore<PresenceView>(() => ({ roster: [], supported: true }))

export function createAgentChatRoom(
  tabs: unknown,
  h: AgentChatPaneHarness,
  project: Record<string, unknown> = { id: 'proj-1', path: '/ws', workspaces: [] },
) {
  return testRoom({
    tabs: tabs as never,
    projects: [project as never],
    activity: { setViewing: vi.fn() },
    activeSet: {
      getState: () => ({ activeProjectIds: h.activeIds.value }),
      getInitialState: () => ({ activeProjectIds: h.activeIds.value }),
      subscribe: () => () => {},
    },
    presence: EMPTY_PRESENCE,
  })
}

export function makeEnsureHelpers(h: AgentChatPaneHarness) {
  function ensureBodies(): Array<Record<string, unknown>> {
    return h.daemonCliPost.mock.calls
      .filter((c) => c[0] === 'workspace/ensure-pinned-chat')
      .map((c) => (c[1] ?? {}) as Record<string, unknown>)
  }

  function lastEnsureCall(): Record<string, unknown> | null {
    const bodies = ensureBodies()
    return bodies.length === 0 ? null : bodies[bodies.length - 1]
  }

  async function waitPost(
    route: string,
    match: (body: Record<string, unknown>) => boolean = () => true,
  ): Promise<[string, unknown?]> {
    return waitFor(() => {
      const call = h.daemonCliPost.mock.calls.find(
        (c) => c[0] === route && match((c[1] ?? {}) as Record<string, unknown>),
      )
      expect(call).toBeTruthy()
      return call!
    })
  }

  return { ensureBodies, lastEnsureCall, waitPost }
}

export async function waitAttached(): Promise<void> {
  await waitFor(() => expect(screen.getByTestId('terminal-pane').getAttribute('data-hold')).toBe('false'))
}

export function mountEnsure(over: Record<string, unknown> = {}) {
  return {
    sessionId: 'sess-1',
    claudeSessionId: 'claude-1',
    resumedExisting: true,
    command: 'claude',
    args: ['--resume', 'claude-1'],
    cols: 80,
    rows: 24,
    reused: false,
    provider: 'claude',
    ...over,
  }
}

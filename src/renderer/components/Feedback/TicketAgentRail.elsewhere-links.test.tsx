// @vitest-environment jsdom
// A ticket from another server, opened on Home: a file link in its
// discussion opens in that ticket's agent room on ITS server (Home shows
// it), never in the window's own room, whose files are another server's.
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'window-test' }) }))
const h = vi.hoisted(() => ({
  elsewhere: true,
  openRoom: undefined as undefined | (() => Promise<unknown>),
  asked: [] as Array<{ agent: unknown; hostKey: string }>,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('./ticket-scope', async (orig) => ({
  ...(await orig<typeof import('./ticket-scope')>()),
  useTicketIsElsewhere: () => h.elsewhere,
  useTicketScope: () => ({ hostKey: 'studio.example', isRemote: true, isWindowHost: () => !h.elsewhere, serverSupports: () => false }),
}))
vi.mock('@/components/common/WorkspaceFileLinks', () => ({
  WorkspaceFileLinks: ({ openRoom, children }: { openRoom?: () => Promise<unknown>; children: unknown }) => {
    h.openRoom = openRoom
    return children
  },
}))
vi.mock('@/components/Projects/open-agent-on-home', () => ({
  remoteFileRoom: vi.fn(async (agent: unknown, hostKey: string) => {
    h.asked.push({ agent, hostKey })
    return 'studio-room'
  }),
}))
vi.mock('@/kessel-term/TerminalPane', () => ({ TerminalPane: () => <div /> }))

import { cleanup, render } from '@testing-library/react'
import { TicketAgentRail } from './TicketAgentRail'
import type { FeedbackShow } from './feedback-api'

const ITEM = {
  id: 't1',
  projectId: 'p1',
  sessionId: null,
  sessionKind: null,
  agentName: 'ada',
  kind: 'question',
  title: 'Which DB?',
  body: 'Pick one.',
  options: null,
  priority: 0,
  status: 'waiting',
  answer: null,
  createdAt: 1,
  updatedAt: 1,
  answeredAt: null,
  commentCount: 0,
  assignees: ['owner'],
  workspace: 'Alpha',
  projectPath: '/ws',
  canonicalSessionId: null,
  comments: [],
} as unknown as FeedbackShow

function show(): void {
  render(
    <TicketAgentRail
      feedbackId="t1"
      item={ITEM}
      error={null}
      nowSec={2}
      options={[]}
      optionsLive
      onChanged={() => {}}
      projectId="p1"
      projectPath="/ws"
      sessionId={null}
      sessionKind={null}
      canonicalSessionId={null}
    />,
  )
}

afterEach(() => {
  cleanup()
  h.openRoom = undefined
  h.asked = []
})

describe('file links in a ticket from another server', () => {
  it('open in its agent’s room on that server', async () => {
    h.elsewhere = true
    show()
    expect(h.openRoom).toBeTypeOf('function')
    await expect(h.openRoom?.()).resolves.toBe('studio-room')
    expect(h.asked).toEqual([{ agent: { name: 'Alpha', workspaceId: 'p1', label: 'ada' }, hostKey: 'studio.example' }])
  })

  it('a ticket on the window’s own server keeps the window’s room', () => {
    h.elsewhere = false
    show()
    expect(h.openRoom).toBeUndefined()
  })
})

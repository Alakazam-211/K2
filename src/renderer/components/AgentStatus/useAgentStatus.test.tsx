// @vitest-environment jsdom
//
// A workspace row's status redraws only when what it shows changes. The
// activity view updates up to 10 times a second per working session; an
// update for workspace A must not redraw workspace B's row, and an update
// that changes nothing A shows (fresh evidence, the same rollup restated)
// must not redraw A's row either.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}))
import type { ServerScope } from '@/kessel/server-scope'
import { useAgentStatus } from '@/components/AgentStatus/useAgentStatus'
import { __resetActivityForTests, __seedActivityForTests, type ActivityRow, type ActivityWorkspace } from '@/stores/activity'
import type { ActivityDisplay } from '@/stores/session-events'

const SCOPE = { id: 'host:status-test', isPrimary: false, serverSupports: () => true } as unknown as ServerScope

function row(sessionId: string, projectId: string, display: ActivityDisplay, extra: Partial<ActivityRow> = {}): ActivityRow {
  return {
    sessionId,
    agentName: `tab-${sessionId}`,
    projectId,
    workspacePath: `/${projectId}`,
    harness: 'claude',
    display,
    lead: { state: display === 'working' ? 'working' : 'idle', outcome: 'none', since: 0, promptId: null },
    children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: 5,
    evidenceAt: 1,
    evidenceSource: 'hook',
    reason: 'turn_running',
    staleSince: null,
    confirmed: true,
    rev: 1,
    ...extra,
  }
}

/** A fresh rollup object each call (as each frame / snapshot brings). */
function rollup(projectId: string, display: ActivityDisplay): ActivityWorkspace {
  const counts = { working: 0, monitoring: 0, waiting: 0, unverifiable: 0, idle: 0 }
  counts[display] = 1
  return { projectId, workspacePath: `/${projectId}`, display, counts, since: display === 'working' ? 5 : null, live: 1, busy: display === 'working' ? 1 : 0 }
}

const renders: Record<string, number> = {}
const titles: Record<string, string> = {}

function Probe({ projectId }: { projectId: string }): React.JSX.Element {
  renders[projectId] = (renders[projectId] ?? 0) + 1
  const view = useAgentStatus(SCOPE, { projectId, path: `/${projectId}` })
  titles[projectId] = view.working ? view.workingTitle : view.title
  return <span data-status={view.status} />
}

function seed(aRow: ActivityRow): void {
  act(() => {
    __seedActivityForTests(SCOPE, {
      supported: true,
      // B's row and rollup are new objects that say the same thing.
      rows: [aRow, row('b1', 'pB', 'idle')],
      workspaces: [rollup('pA', aRow.display), rollup('pB', 'idle')],
    })
  })
}

beforeEach(() => {
  __resetActivityForTests()
  for (const k of Object.keys(renders)) delete renders[k]
})

afterEach(() => {
  cleanup()
  __resetActivityForTests()
})

describe('useAgentStatus: redraw only on a visible change', () => {
  it('updates for workspace A never redraw workspace B', () => {
    seed(row('a1', 'pA', 'working'))
    render(
      <>
        <Probe projectId="pA" />
        <Probe projectId="pB" />
      </>,
    )
    const bAfterMount = renders.pB
    for (let i = 0; i < 20; i++) {
      seed(row('a1', 'pA', 'working', { reason: i % 2 ? 'thinking' : 'tool_running', evidenceAt: 10 + i }))
    }
    expect(renders.pB).toBe(bAfterMount)
    // A still follows its reason (the working tooltip names it).
    expect(titles.pA).toBe('Working · Thinking')
  })

  it("updates that change nothing A shows don't redraw A", () => {
    seed(row('a1', 'pA', 'working'))
    render(<Probe projectId="pA" />)
    const afterMount = renders.pA
    for (let i = 0; i < 20; i++) {
      seed(row('a1', 'pA', 'working', { evidenceAt: 100 + i, rev: 2 + i }))
    }
    expect(renders.pA).toBe(afterMount)
    expect(titles.pA).toBe('Working · Working on a turn')
  })

  it('"no update in Nm" still follows the evidence time', () => {
    const now = Date.now()
    seed(row('a1', 'pA', 'unverifiable', { evidenceAt: now - 34 * 60_000, reason: 'stale' }))
    render(<Probe projectId="pA" />)
    expect(titles.pA).toMatch(/^No update in 34m/)
    seed(row('a1', 'pA', 'unverifiable', { evidenceAt: now - 40 * 60_000, reason: 'stale' }))
    expect(titles.pA).toMatch(/^No update in 40m/)
  })
})

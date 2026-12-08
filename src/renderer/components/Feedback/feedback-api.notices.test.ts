// 0.47.1 (Kessel Steward 12-07): the server's own notices (disk, Apps,
// security; filed on the `_orphan` sentinel) are shown where the Owner looks
// and counted like the badge counts them. They used to land under
// "Workspace removed" and out of "Waiting on you", while the badge left them
// out: an owner-only security notice nobody saw counted.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const cli = vi.hoisted(() => ({
  get: vi.fn(),
  supports: { 'tickets-list-all': true } as Record<string, boolean>,
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: cli.get,
  daemonCliPost: vi.fn(),
}))

vi.mock('@/kessel/server-scope', () => {
  const scope = {
    serverSupports: (f: string) => {
      if (!(f in cli.supports)) throw new Error(`unexpected feature check: ${f}`)
      return cli.supports[f]
    },
  }
  return { primaryScope: () => scope }
})

import {
  fetchAllFeedback,
  filterByScope,
  groupByStatus,
  isNotice,
  isNoticeMine,
  isUnlinked,
  isWorkspaceRemoved,
  NOTICE_WORKSPACE_LABEL,
  UNLINKED_WORKSPACE_LABEL,
  unlinkedLabel,
  type FeedbackStatus,
} from './feedback-api'
import { rowsForWorkspaceFilter, UNLINKED_FILTER_VALUE } from './WorkspaceFilterDropdown'
import { PRODUCT_NAME } from '@/lib/brand'

beforeEach(() => {
  cli.get.mockReset()
})

type Row = { id: string; status: FeedbackStatus; assignees: string[]; linked: boolean; notice?: boolean; projectId: string }

const rows: Row[] = [
  // A security notice for the Owner login olga.
  { id: 'n-olga', status: 'waiting', assignees: ['olga'], linked: false, notice: true, projectId: '_orphan' },
  // A notice filed with no Owner login on the server.
  { id: 'n-none', status: 'needs_discussion', assignees: [], linked: false, notice: true, projectId: '_orphan' },
  { id: 'n-ana', status: 'waiting', assignees: ['ana'], linked: false, notice: true, projectId: '_orphan' },
  { id: 'n-done', status: 'resolved', assignees: ['olga'], linked: false, notice: true, projectId: '_orphan' },
  { id: 'gone', status: 'waiting', assignees: ['olga'], linked: false, projectId: 'gone-ws' },
  { id: 'ws', status: 'waiting', assignees: ['olga'], linked: true, projectId: 'ws-a' },
]
const ids = (xs: { id: string }[]): string[] => xs.map((r) => r.id)

describe('server notices on the Tickets board', () => {
  it('list-all keeps the notice flag; an older server sends none', async () => {
    const base = { sessionId: null, sessionKind: null, agentName: 'k5-security', kind: 'fyi', title: 't', body: null, options: null, priority: 2, status: 'waiting', answer: null, answeredAt: null, commentCount: 1, assignees: ['olga'] }
    cli.get.mockResolvedValueOnce({
      ok: true,
      items: [
        { ...base, id: 'n', projectId: '_orphan', createdAt: 20, updatedAt: 20, projectName: null, projectPath: null, linked: false, notice: true },
        { ...base, id: 'g', projectId: 'gone', createdAt: 10, updatedAt: 10, projectName: null, projectPath: null, linked: false },
      ],
    })
    const got = await fetchAllFeedback([])
    expect(got.map((r) => [r.id, r.linked, r.notice])).toEqual([
      ['n', false, true],
      ['g', false, false],
    ])
  })

  it('a notice is unlinked (read-only view) but not a removed workspace', () => {
    expect([isUnlinked(rows[0]), isNotice(rows[0]), isWorkspaceRemoved(rows[0])]).toEqual([true, true, false])
    expect([isUnlinked(rows[4]), isNotice(rows[4]), isWorkspaceRemoved(rows[4])]).toEqual([true, false, true])
    expect(isWorkspaceRemoved(rows[5])).toBe(false)
    expect(unlinkedLabel(rows[0])).toBe(NOTICE_WORKSPACE_LABEL)
    expect(NOTICE_WORKSPACE_LABEL).toBe(`${PRODUCT_NAME} notice`)
    expect(unlinkedLabel(rows[4])).toBe(UNLINKED_WORKSPACE_LABEL)
  })

  it('whose a notice is: assigned to me, to nobody, or I am the owner person (k2-core notice_is_mine)', () => {
    expect(isNoticeMine({ assignees: ['olga'] }, ['olga'])).toBe(true)
    expect(isNoticeMine({ assignees: [' OLGA '] }, ['olga'])).toBe(true)
    expect(isNoticeMine({ assignees: [] }, ['mo'])).toBe(true)
    expect(isNoticeMine({ assignees: ['olga'] }, ['owner', 'alex'])).toBe(true)
    expect(isNoticeMine({ assignees: ['olga'] }, ['ana'])).toBe(false)
    expect(isNoticeMine({ assignees: ['olga'] }, [])).toBe(false)
  })

  it('Waiting on you holds the open notices that are mine, never a removed workspace', () => {
    expect(ids(filterByScope(rows, 'waiting', ['olga']))).toEqual(['n-olga', 'n-none', 'ws'])
    // The owner token: every open notice.
    expect(ids(filterByScope(rows, 'waiting', ['owner']))).toEqual(['n-olga', 'n-none', 'n-ana'])
    expect(ids(filterByScope(rows, 'waiting', ['ana']))).toEqual(['n-none', 'n-ana'])
    expect(ids(filterByScope(rows, 'mine', ['olga']))).toEqual(['n-olga', 'n-none', 'n-done', 'gone', 'ws'])
  })

  it('open notices group by status; only removed workspaces go under Workspace removed', () => {
    const g = groupByStatus(rows)
    expect(ids(g.waiting)).toEqual(['n-olga', 'n-ana', 'ws'])
    expect(ids(g.needs_discussion)).toEqual(['n-none'])
    expect(ids(g.unlinked)).toEqual(['gone'])
    expect(ids(g.closed)).toEqual(['n-done'])
  })

  it('the Workspace removed filter leaves notices out', () => {
    expect(ids(rowsForWorkspaceFilter(rows, UNLINKED_FILTER_VALUE, null))).toEqual(['gone'])
  })
})

// The Sessions pane's rows: the roster's list, live state from the activity
// view, unread from the unread store.

import { describe, expect, it } from 'vitest'
import { buildSessionsModel, shortAge, type SessionsModelInput } from './sessions-model'
import type { RosterRow } from '@/stores/session-roster'
import type { ActivityRow } from '@/stores/session-events'
import type { UnseenDone } from '@/stores/activity'
import type { UnreadEntry } from '@/stores/unread'

const NOW = 1_800_000_000_000

function row(over: Partial<RosterRow>): RosterRow {
  return {
    address: null,
    handle: null,
    role: 'sidecar',
    cli: 'claude',
    preset: 'claude',
    state: 'idle',
    lastActiveAt: null,
    title: null,
    brief: null,
    conversationId: null,
    sessionId: null,
    agentName: 'tab-x',
    paneGroupId: null,
    worktree: null,
    branch: null,
    openedBy: null,
    attached: false,
    you: false,
    ...over,
  }
}

function act(agentName: string, display: ActivityRow['display'], since = NOW - 3 * 60_000): ActivityRow {
  return {
    sessionId: `s-${agentName}`,
    agentName,
    projectId: 'p-website',
    workspacePath: '/work/website',
    harness: 'claude',
    display,
    lead: { state: display === 'waiting' ? 'waiting' : display === 'working' ? 'working' : 'idle', outcome: 'none', since, promptId: null },
    children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: since,
    evidenceAt: since,
    evidenceSource: 'hook',
    reason: '',
    staleSince: null,
    confirmed: true,
    rev: 1,
  }
}

function unread(id: string, over: Partial<UnreadEntry>): UnreadEntry {
  return { kind: 'thread', id, projectId: 'p-website', lastReadSeq: 0, lastSeq: 1, unread: 0, waiting: 0, muted: false, mutedUntil: null, ...over }
}

const PRIMARY = row({ role: 'main', agentName: 'p-website', address: 'website', conversationId: 'c-main', lastActiveAt: (NOW - 60_000) / 1000, title: 'Building the new pricing page' })
const REVIEWER = row({ agentName: 'tab-pg1', handle: 'reviewer', address: 'website/reviewer', paneGroupId: 'pg1', conversationId: 'c-rev', state: 'working' })
const RUNNER = row({ agentName: 'tab-pg2', handle: 'test-runner', address: 'website/test-runner', paneGroupId: 'pg2', cli: 'codex', conversationId: 'c-run' })
const DOCS = row({ agentName: 'tab-pg3', handle: 'docs', role: 'chat', paneGroupId: 'pg3', lastActiveAt: (NOW - 12 * 60_000) / 1000, title: 'brief: Changelog draft is ready' })
const TREE = row({ agentName: 'tab-pg4', handle: 'fix-nav', role: 'worktree', paneGroupId: 'pg4', branch: 'fix/nav' })
const BEAT = row({ agentName: 'p-website:hb:nightly', handle: 'hb:nightly', role: 'heartbeat' })
// An older or odd server's api row: never listed.
const API = row({ agentName: 'api-1', role: 'api' as RosterRow['role'] })

function input(over: Partial<SessionsModelInput> = {}): SessionsModelInput {
  return {
    rows: [PRIMARY, REVIEWER, RUNNER, DOCS, TREE, BEAT, API],
    ended: [],
    sidecars: { live: 3, cap: 8 },
    activity: { rows: new Map(), unseenDone: new Map() },
    unread: () => null,
    nowMs: NOW,
    ...over,
  }
}

function seed(rows: ActivityRow[]): SessionsModelInput['activity'] {
  return { rows: new Map(rows.map((r) => [r.sessionId, r])), unseenDone: new Map() }
}

describe('sessions model', () => {
  it('guard: chat role groups with Sidecars, worktree and heartbeat under Other, api never', () => {
    const m = buildSessionsModel(input())
    expect(m.primary?.agentName).toBe('p-website')
    expect(m.primary?.name).toBe('Primary')
    expect(m.sidecars.map((s) => s.name)).toEqual(['reviewer', 'test-runner', 'docs'])
    expect(m.other.map((s) => s.name)).toEqual(['fix-nav', 'hb:nightly'])
    expect(m.all.some((s) => (s.role as string) === 'api')).toBe(false)
    expect(m.all.map((s) => s.agentName)).toEqual(['p-website', 'tab-pg1', 'tab-pg2', 'tab-pg3', 'tab-pg4', 'p-website:hb:nightly'])
  })

  it('guard: state comes from activity rows, not the roster word', () => {
    // The roster said "working" for the reviewer; the activity view says idle.
    const m = buildSessionsModel(input({ activity: seed([act('tab-pg1', 'idle'), act('tab-pg2', 'working')]) }))
    const by = (n: string) => m.all.find((s) => s.agentName === n)
    expect(by('tab-pg1')?.state).toBe('idle')
    expect(by('tab-pg2')?.state).toBe('working')
    expect(by('tab-pg2')?.stateText).toBe('Working')
    expect(by('tab-pg2')?.age).toBe('3m')
    // Monitoring (only background work left) still reads as Working.
    const mon = buildSessionsModel(input({ activity: seed([act('tab-pg2', 'monitoring')]) }))
    expect(mon.all.find((s) => s.agentName === 'tab-pg2')?.state).toBe('working')
  })

  it('guard: with no activity row yet, the roster word is the first paint', () => {
    const m = buildSessionsModel(input())
    expect(m.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('working')
    expect(m.all.find((s) => s.agentName === 'tab-pg3')?.stateText).toBe('Idle 12m')
    expect(m.primary?.stateText).toBe('Idle 1m')
  })

  it('guard: waiting card counts as Needs you', () => {
    const byWaiting = buildSessionsModel(input({ activity: seed([act('tab-pg1', 'waiting')]) }))
    expect(byWaiting.all.find((s) => s.agentName === 'tab-pg1')?.state).toBe('needs-you')
    expect(byWaiting.all.find((s) => s.agentName === 'tab-pg1')?.stateText).toBe('Needs you')

    const byCard = buildSessionsModel(
      input({ activity: seed([act('tab-pg2', 'idle')]), unread: (id) => (id === 'c-run' ? unread(id, { waiting: 1 }) : null) }),
    )
    expect(byCard.all.find((s) => s.agentName === 'tab-pg2')?.state).toBe('needs-you')
    expect(byCard.needsYou).toBe(1)
  })

  it('guard: unread comes from the Thread conversation; muted is kept apart', () => {
    const m = buildSessionsModel(
      input({
        unread: (id) =>
          id === 'c-rev' ? unread(id, { unread: 4 }) : id === 'c-main' ? unread(id, { unread: 2, muted: true }) : null,
      }),
    )
    expect(m.all.find((s) => s.agentName === 'tab-pg1')).toMatchObject({ unread: 4, unreadMuted: false })
    expect(m.primary).toMatchObject({ unread: 2, unreadMuted: true })
    expect(m.all.find((s) => s.agentName === 'tab-pg2')?.unread).toBe(0)
  })

  it('guard: line 2 is the CLI and model, or the CLI and branch for a worktree; CLI only without a model', () => {
    const m = buildSessionsModel(input({ rows: [PRIMARY, { ...REVIEWER, model: 'Opus 5.5' }, RUNNER, TREE] }))
    expect(m.all.find((s) => s.agentName === 'tab-pg1')?.detail).toBe('Claude · Opus 5.5')
    expect(m.all.find((s) => s.agentName === 'tab-pg2')?.detail).toBe('Codex')
    expect(m.all.find((s) => s.agentName === 'tab-pg4')?.detail).toBe('Claude · fix/nav')
  })

  it('guard: line 3 is the brief title, without its "brief:" word', () => {
    const m = buildSessionsModel(input())
    expect(m.all.find((s) => s.agentName === 'tab-pg3')?.line3).toBe('Changelog draft is ready')
    expect(m.primary?.line3).toBe('Building the new pricing page')
    expect(m.all.find((s) => s.agentName === 'tab-pg2')?.line3).toBeNull()
  })

  it('guard: a row that left the roster reads Ended, after the live rows of its group', () => {
    const m = buildSessionsModel(input({ rows: [PRIMARY, RUNNER], ended: [REVIEWER], sidecars: { live: 1, cap: 8 } }))
    expect(m.sidecars.map((s) => [s.name, s.state])).toEqual([
      ['test-runner', 'idle'],
      ['reviewer', 'ended'],
    ])
    expect(m.sidecars[1].stateText).toBe('Ended')
  })

  it('guard: footer reads live of cap from the roster', () => {
    expect(buildSessionsModel(input()).footer).toBe('3 of 8 sidecars')
    expect(buildSessionsModel(input({ sidecars: { live: 1, cap: 8 } })).footer).toBe('1 of 8 sidecars')
    expect(buildSessionsModel(input({ sidecars: null })).footer).toBeNull()
  })

  it('guard: a done-but-unseen turn marks its row', () => {
    const unseen = new Map<string, UnseenDone>([['s-tab-pg1', { at: NOW, agentName: 'tab-pg1', projectId: 'p-website', workspacePath: '/work/website' }]])
    const m = buildSessionsModel(input({ activity: { rows: new Map(), unseenDone: unseen } }))
    expect(m.all.find((s) => s.agentName === 'tab-pg1')?.unseen).toBe('done')
  })

  it('guard: no Primary row when the roster has none (asleep and not asked for)', () => {
    const m = buildSessionsModel(input({ rows: [REVIEWER] }))
    expect(m.primary).toBeNull()
    expect(m.sidecars).toHaveLength(1)
  })

  it('short ages', () => {
    expect(shortAge(30_000)).toBe('<1m')
    expect(shortAge(3 * 60_000)).toBe('3m')
    expect(shortAge(2 * 3_600_000 + 5)).toBe('2h')
    expect(shortAge(3 * 86_400_000)).toBe('3d')
  })
})

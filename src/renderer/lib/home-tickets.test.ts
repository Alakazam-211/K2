// Home Tickets across servers: the pure rules (prd-home-cross-server-
// projects-tickets-v1 §5.1, D4; T7, T8).

import { describe, it, expect } from 'vitest'
import {
  classifyTicketsError,
  homeTicketsBadge,
  mergeHomeTickets,
  sameServerKeys,
  showServerTags,
  tagRows,
  waitingCountFromRows,
  withDeadline,
  HomeTicketsTimeoutError,
  type HomeTicketServer,
} from './home-tickets'
import { DaemonHttpError } from './daemon-http-error'
import { ServerRemovedError } from '@/kessel/server-scope'
import { NoTicketIdentityError, type FeedbackListRow, type FeedbackStatus } from '@/components/Feedback/feedback-api'

function row(id: string, status: FeedbackStatus, updatedAt: number, linked = true): FeedbackListRow {
  return {
    id,
    projectId: 'p',
    sessionId: null,
    sessionKind: null,
    agentName: 'scout',
    kind: 'question',
    title: id,
    body: null,
    options: null,
    priority: 0,
    status,
    answer: null,
    createdAt: updatedAt,
    updatedAt,
    answeredAt: null,
    commentCount: 0,
    assignees: ['owner'],
    projectPath: linked ? '/w' : null,
    projectName: linked ? 'w' : null,
    linked,
  }
}

function server(hostKey: string, label: string, state: HomeTicketServer['state'], rows: FeedbackListRow[], count: number | null = null, fetchedAt: number | null = 0): HomeTicketServer {
  return { hostKey, label, state, rows: tagRows(hostKey, label, rows), count, fetchedAt, detail: null }
}

describe('classifyTicketsError', () => {
  it('sign-in, no access, update needed, removed, offline', () => {
    expect(classifyTicketsError(new DaemonHttpError('nope', 401, null)).state).toBe('sign-in')
    expect(classifyTicketsError(new DaemonHttpError('Invalid or missing auth token', 403, null)).state).toBe('sign-in')
    expect(classifyTicketsError(new DaemonHttpError('role_required', 403, 'role_required')).state).toBe('no-access')
    expect(classifyTicketsError(new NoTicketIdentityError()).state).toBe('no-access')
    expect(classifyTicketsError(new DaemonHttpError('not found', 404, null)).state).toBe('update-needed')
    expect(classifyTicketsError(new ServerRemovedError('b')).state).toBe('removed')
    expect(classifyTicketsError(new DaemonHttpError('boom', 500, null)).state).toBe('offline')
    expect(classifyTicketsError(new TypeError('fetch failed')).state).toBe('offline')
    expect(classifyTicketsError(new HomeTicketsTimeoutError('x', 5000)).state).toBe('offline')
  })
})

describe('mergeHomeTickets', () => {
  it('Waiting on you first, then Answered; newest updatedAt first; a tie by server label', () => {
    const servers = {
      local: server('local', 'This computer', 'live', [row('a', 'waiting', 10), row('b', 'answered', 50), row('c', 'needs_discussion', 30)]),
      b: server('b', 'Atlas', 'live', [row('d', 'waiting', 30), row('e', 'resolved', 99)]),
    }
    const g = mergeHomeTickets(servers, ['local', 'b'])
    expect(g.waiting.map((r) => r.id)).toEqual(['d', 'c', 'a'])
    expect(g.answered.map((r) => r.id)).toEqual(['b'])
    expect(g.closed.map((r) => r.id)).toEqual(['e'])
    expect(g.waiting[0].serverLabel).toBe('Atlas')
    expect(g.waiting[0].rowKey).toBe('b|d')
  })

  it('a ticket id on one server never hides another server’s row with the same id (no shadowing)', () => {
    const servers = {
      local: server('local', 'This computer', 'live', [row('x', 'waiting', 1)]),
      evil: server('evil', 'evil', 'live', [row('x', 'waiting', 1), row('y', 'waiting', 2)]),
    }
    const g = mergeHomeTickets(servers, ['local', 'evil'])
    expect(g.waiting.map((r) => r.rowKey).sort()).toEqual(['evil|x', 'evil|y', 'local|x'])
  })

  it('T7: one server by two addresses is one server (same-as adds nothing)', () => {
    const servers = {
      local: server('local', 'This computer', 'live', [row('x', 'waiting', 1)]),
      'r.k2.dev': server('r.k2.dev', 'r.k2.dev', 'same-as', [row('x', 'waiting', 1)]),
    }
    expect(mergeHomeTickets(servers, ['local', 'r.k2.dev']).waiting.map((r) => r.rowKey)).toEqual(['local|x'])
  })

  it('an offline server keeps its last rows; removed and same-as servers add none', () => {
    const servers = {
      a: server('a', 'A', 'offline', [row('1', 'waiting', 1)]),
      b: server('b', 'B', 'removed', [row('2', 'waiting', 1)]),
      c: server('c', 'C', 'same-as', [row('3', 'waiting', 1)]),
    }
    expect(mergeHomeTickets(servers, ['a', 'b', 'c']).waiting.map((r) => r.id)).toEqual(['1'])
  })
})

describe('sameServerKeys', () => {
  it('by serverId, else instanceId; the earlier key wins', () => {
    const ids: Record<string, { serverId: string | null; instanceId: string | null }> = {
      local: { serverId: 'aaaaaaaaaaaaaaaa', instanceId: 'i1' },
      'r.k2.dev': { serverId: 'aaaaaaaaaaaaaaaa', instanceId: null },
      other: { serverId: null, instanceId: 'i1' },
      far: { serverId: 'bbbbbbbbbbbbbbbb', instanceId: 'i9' },
    }
    expect(sameServerKeys(['local', 'r.k2.dev', 'other', 'far'], (k) => ids[k])).toEqual({ 'r.k2.dev': 'local', other: 'local' })
  })
})

describe('the badge (T8: an offline server is never 0; K2 Design §1.4)', () => {
  it('sums each server’s count; offline keeps its last count, marked stale; the tooltip in the spec’s order', () => {
    const servers = {
      local: server('local', 'This computer', 'live', [], 2, 1_000),
      a: server('a', 'atlas', 'live', [], 1, 1_000),
      s: server('s', 'studio', 'live', [], 3, 1_000),
      z: server('z', 'zero', 'live', [], 0, 1_000),
      lab: server('lab', 'lab.k2.dev', 'offline', [], 1, 1_000),
      c: server('c', 'charlie', 'sign-in', [], null, null),
      b: server('b', 'bravo', 'checking', [], null, null),
    }
    const b = homeTicketsBadge(servers, ['local', 'a', 's', 'z', 'lab', 'c', 'b'], 181_000)
    expect(b.badge).toBe(7)
    expect(b.stale).toBe(true)
    expect(b.lines).toEqual([
      '7 waiting on you',
      '2 on This computer',
      '3 on studio',
      '1 on atlas',
      'bravo · checking',
      'charlie · sign in',
      '1 on lab.k2.dev · offline, as of 3 min ago',
    ])
    expect(b.ariaLabel).toBe(
      'Tickets assigned to you, on your servers, 7 waiting on you, last known: 2 on This computer; 3 on studio; 1 on atlas; bravo · checking; charlie · sign in; 1 on lab.k2.dev · offline, as of 3 min ago',
    )
  })

  it('your home server’s line comes first, whichever server is first in the list', () => {
    const servers = {
      local: server('local', 'This computer', 'live', [], 5, 1_000),
      s: server('s', 'studio', 'live', [], 1, 1_000),
    }
    expect(homeTicketsBadge(servers, ['local', 's'], 0, 's').lines).toEqual(['6 waiting on you', '1 on studio', '5 on This computer'])
  })

  it('a server never read is unknown, not 0; none known is ?', () => {
    const servers = { b: server('b', 'B', 'offline', [], null, null) }
    expect(homeTicketsBadge(servers, ['b'], 0)).toMatchObject({ badge: '?', stale: true, lines: ['Nothing waiting on you', 'B · offline'] })
  })

  it('checking adds nothing and is not stale; over six lines fold', () => {
    const servers: Record<string, HomeTicketServer> = { local: server('local', 'This computer', 'live', [], 1) }
    const order = ['local']
    for (let i = 1; i <= 7; i++) {
      servers[`s${i}`] = server(`s${i}`, `s${i}`, 'live', [], i)
      order.push(`s${i}`)
    }
    servers.chk = server('chk', 'chk', 'checking', [], null, null)
    order.push('chk')
    const b = homeTicketsBadge(servers, order, 0)
    expect(b.stale).toBe(false)
    expect(b.badge).toBe(29)
    expect(b.lines).toEqual(['29 waiting on you', '1 on This computer', '7 on s7', '6 on s6', '5 on s5', '4 on s4', 'and 4 more servers'])
  })
})

describe('the rest', () => {
  it('server tags only with more than one server in view', () => {
    expect(showServerTags({ a: server('a', 'A', 'live', []) })).toBe(false)
    expect(showServerTags({ a: server('a', 'A', 'live', []), b: server('b', 'B', 'same-as', []) })).toBe(false)
    expect(showServerTags({ a: server('a', 'A', 'live', []), b: server('b', 'B', 'offline', []) })).toBe(true)
  })

  it('a count from rows: waiting and needs discussion on a linked workspace', () => {
    expect(waitingCountFromRows([row('1', 'waiting', 1), row('2', 'needs_discussion', 1), row('3', 'answered', 1), row('4', 'waiting', 1, false)])).toBe(2)
  })

  it('withDeadline rejects in time and aborts the request', async () => {
    let aborted = false
    const p = withDeadline(20, 'feedback/list-all', (signal) => {
      signal.addEventListener('abort', () => {
        aborted = true
      })
      return new Promise<never>(() => undefined)
    })
    await expect(p).rejects.toBeInstanceOf(HomeTicketsTimeoutError)
    expect(aborted).toBe(true)
  })
})

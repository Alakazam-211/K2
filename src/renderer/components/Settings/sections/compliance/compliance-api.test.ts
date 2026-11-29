// The HTTP client for /cli/compliance/*: exact paths with ids in the query
// string, POST bodies, and how answers sort into what the page shows.

import { describe, expect, it, vi, beforeEach } from 'vitest'

const h = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }))

vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: h.get, daemonCliPost: h.post }))

import { httpComplianceClientOn } from './compliance-api'
import type { ServerScope } from '@/kessel/server-scope'
import { DaemonHttpError } from '@/lib/daemon-http-error'

const SCOPE = { id: 'host:server-01.k2.dev' } as ServerScope
const httpComplianceClient = httpComplianceClientOn(SCOPE)

beforeEach(() => {
  h.get.mockReset()
  h.post.mockReset()
})

describe('routes', () => {
  it('GET card, check?id= and evidence?id=[&raw=1]', async () => {
    h.get.mockResolvedValue({})
    await httpComplianceClient.getCard()
    await httpComplianceClient.getCheck('agents.named_principal')
    await httpComplianceClient.getEvidence('ev_01JDX6VA11')
    await httpComplianceClient.getEvidence('ev_01JDX6VA11', { raw: true })
    expect(h.get.mock.calls.map((c) => [c[1], c[2]])).toEqual([
      ['compliance/card', undefined],
      ['compliance/check', { id: 'agents.named_principal' }],
      ['compliance/evidence', { id: 'ev_01JDX6VA11', raw: undefined }],
      ['compliance/evidence', { id: 'ev_01JDX6VA11', raw: 1 }],
    ])
  })

  it('POST run: an empty body for every check, {check} for one, {persist: false} while off', async () => {
    h.post.mockResolvedValue({ runId: 'cr_1', state: 'running', scope: 'all' })
    await httpComplianceClient.run()
    await httpComplianceClient.run({ check: 'encryption.connect_tls' })
    await httpComplianceClient.run({ persist: false })
    expect(h.post.mock.calls.map((c) => [c[1], c[2]])).toEqual([
      ['compliance/run', {}],
      ['compliance/run', { check: 'encryption.connect_tls' }],
      ['compliance/run', { persist: false }],
    ])
  })

  it('every call goes to the server the client was made for', async () => {
    h.get.mockResolvedValue({})
    h.post.mockResolvedValue({})
    await httpComplianceClient.getCard()
    await httpComplianceClient.getCheck('agents.named_principal')
    await httpComplianceClient.getEvidence('ev_01JDX6VA11')
    await httpComplianceClient.run()
    await httpComplianceClient.setEnabled(true)
    expect([...h.get.mock.calls, ...h.post.mock.calls].map((c) => c[0])).toEqual(Array(5).fill(SCOPE))
  })

  it('POST settings {enabled} (route name to confirm)', async () => {
    h.post.mockResolvedValue({ enabled: true })
    expect(await httpComplianceClient.setEnabled(true)).toEqual({ kind: 'ok', value: { enabled: true } })
    expect(h.post.mock.calls[0].slice(1)).toEqual(['compliance/settings', { enabled: true }])
  })
})

describe('answers', () => {
  it('a body that isn’t a card is an error, never a half-drawn card', async () => {
    h.get.mockResolvedValueOnce({ ok: true })
    expect((await httpComplianceClient.getCard()).kind).toBe('error')
    h.get.mockResolvedValueOnce({ areas: [], viewer: { role: 'admin', scope: 'server' }, summary: { pass: 0, gap: 0, unknown: 0 }, lastRun: null })
    expect((await httpComplianceClient.getCard()).kind).toBe('ok')
  })

  it('404 is not-found (an older server, or an id the viewer can’t see)', async () => {
    h.get.mockRejectedValue(new DaemonHttpError('not found', 404, null))
    expect(await httpComplianceClient.getCard()).toEqual({ kind: 'not-found' })
  })

  it('403 is forbidden; no answer at all is unreachable; others are errors', async () => {
    h.get.mockRejectedValueOnce(new DaemonHttpError('admin_only', 403, 'admin_only'))
    expect(await httpComplianceClient.getCard()).toEqual({ kind: 'forbidden', message: 'admin_only' })
    h.get.mockRejectedValueOnce(new TypeError('Failed to fetch'))
    expect(await httpComplianceClient.getCard()).toEqual({ kind: 'unreachable', message: 'Failed to fetch' })
    h.get.mockRejectedValueOnce(new DaemonHttpError('boom', 500, null))
    expect(await httpComplianceClient.getCard()).toEqual({ kind: 'error', status: 500, message: 'boom' })
  })

  it('an abort the caller made is thrown, not sorted', async () => {
    const ac = new AbortController()
    ac.abort()
    const err = new DOMException('aborted', 'AbortError')
    h.get.mockRejectedValue(err)
    await expect(httpComplianceClient.getCard({ signal: ac.signal })).rejects.toBe(err)
  })
})

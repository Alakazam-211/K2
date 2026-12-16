// The server SDK socket client against a fake gateway: frame projection,
// actor binding, close-code handling (4008, 4013, 4003), and refusal cutoff.

import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

import type { K2Error } from '../src/index.ts'
import { MAX_REFUSED } from '../src/socket.ts'
import { GUEST, useClientFixture } from './client-fixture.ts'
import { until } from './fake-gateway.ts'

const fx = useClientFixture()

describe('sockets', () => {
  it('delivers projected frames as the guest, and unsubscribe closes it', async () => {
    const k2 = fx.client()
    const frames: unknown[] = []
    const off = k2.asGuest(GUEST).thread.events({ conversation: 'conv-1' }, (f) => frames.push(f))
    await until('the socket', () => fx.gw.sockets.length === 1)
    const conn = fx.gw.sockets[0]!
    const u = new URL(conn.url, fx.gw.url)
    expect(u.pathname).toBe('/cli/overlay/events')
    expect(u.searchParams.get('conversation')).toBe('conv-1')
    expect(u.searchParams.get('token')).toBe(GUEST)
    conn.send({ collection: 'thread', seq: 4, id: 'd4', doc: { id: 'd4', kind: 'text', from: 'agent', created_at: 2, inject: 'x' } })
    await until('a frame', () => frames.length === 1)
    expect(frames[0]).toEqual({ collection: 'thread', seq: 4, id: 'd4', doc: { id: 'd4', kind: 'text', from: 'agent', created_at: 2 } })
    off()
    await conn.closedByClient
  })

  it('a socket opened inside withGuest keeps that guest; none bound fails guest_required', async () => {
    const k2 = fx.client()
    expect(() => k2.files.events({ workspace: 'sales' }, () => {})).toThrowError(/guest_required/)
    const off = k2.withGuest(GUEST, () => k2.files.events({ workspace: 'sales' }, () => {}))
    await until('the socket', () => fx.gw.sockets.length === 1)
    expect(new URL(fx.gw.sockets[0]!.url, fx.gw.url).searchParams.get('token')).toBe(GUEST)
    off()
  })

  it('the room stream asks for the counts-only ear (ear=1); thread.events and other sockets never do', async () => {
    const k2 = fx.client()
    const offs = [
      k2.asGuest(GUEST).thread.events({ conversation: 'c1' }, () => {}),
      k2.asGuest(GUEST).thread.stream({ rooms: 'all' }, () => {}),
      k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}),
    ]
    await until('three sockets', () => fx.gw.sockets.length === 3)
    const byPath = Object.fromEntries(fx.gw.sockets.map((s) => { const u = new URL(s.url, fx.gw.url); return [u.pathname, u.searchParams] }))
    expect(byPath['/cli/overlay/events']?.get('ear')).toBeNull()
    expect(byPath['/cli/overlay/events']?.get('conversation')).toBe('c1')
    expect(byPath['/cli/thread/stream']?.get('ear')).toBe('1')
    expect(byPath['/cli/activity/events']?.get('ear')).toBeNull()
    for (const off of offs) off()
  })

  it('a refused socket ends with one failed error and no retry', async () => {
    const k2 = fx.client()
    fx.gw.onUpgrade = () => 403
    const errors: K2Error[] = []
    k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the refusal', () => errors.length === 1)
    await new Promise((r) => setTimeout(r, 800))
    expect(errors.map((e) => e.code)).toEqual(['failed'])
    expect(fx.gw.sockets).toHaveLength(0)
  })

  it('a 4008 lag close says resync and reconnects', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    const off = k2.asApp().activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.sockets[0]!.close(4008)
    await until('the resync', () => errors.length === 1)
    expect(errors[0]?.code).toBe('resync')
    expect(errors[0]?.hint).toMatch(/4008.*refetch with activity\.snapshot/)
    await until('the reconnect', () => fx.gw.sockets.length === 2, 5000)
    off()
  })

  it('a 4013 ends with one access_lost and no retry', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.sockets[0]!.close(4013)
    await until('the end', () => errors.length === 1)
    await new Promise((r) => setTimeout(r, 800))
    expect(errors[0]?.code).toBe('access_lost')
    expect(errors[0]?.hint).toMatch(/me\.get/)
    expect(errors).toHaveLength(1)
    expect(fx.gw.sockets).toHaveLength(1)
    expect(fx.gw.seen.filter((s) => s.url.startsWith('/cli/skin/me'))).toHaveLength(0)
  })

  it('a plain close with a lost room: refused re-dials end in one failed, however the code got lost', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    let dials = 0
    k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.onUpgrade = () => {
      dials += 1
      return 403
    }
    fx.answer = () => ({ status: 200, body: { ok: true, kind: 'guest' } })
    fx.gw.sockets[0]!.close(1000)
    await until('the end', () => errors.some((e) => e.code === 'failed'), 45000)
    await new Promise((r) => setTimeout(r, 1500))
    expect(errors.map((e) => e.code)).toEqual(['resync', 'failed'])
    expect(errors[1]?.hint).toMatch(/keeps refusing/)
    expect(dials).toBe(MAX_REFUSED)
  }, 50000)

  it('a refused re-dial with a dead pass ends in one failed, status 401, after one dial', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    let dials = 0
    k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.onUpgrade = () => {
      dials += 1
      return 401
    }
    fx.answer = () => ({ status: 401, body: { error: 'invalid or revoked skin token' } })
    fx.gw.sockets[0]!.close(1000)
    await until('the end', () => errors.some((e) => e.code === 'failed'), 5000)
    await new Promise((r) => setTimeout(r, 1200))
    expect(errors.map((e) => e.code)).toEqual(['resync', 'failed'])
    expect(errors[1]?.status).toBe(401)
    expect(errors[1]?.hint).toMatch(/pass_invalid/)
    expect(dials).toBe(1)
  })

  it('a 4003 with a dead pass ends at once: no refused upgrade at all', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    let dials = 0
    k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.onUpgrade = () => {
      dials += 1
      return 401
    }
    fx.answer = () => ({ status: 401, body: { error: 'invalid or revoked skin token' } })
    fx.gw.sockets[0]!.close(4003)
    await until('the end', () => errors.length === 1, 5000)
    await new Promise((r) => setTimeout(r, 800))
    expect(errors.map((e) => [e.code, e.status])).toEqual([['failed', 401]])
    expect(dials).toBe(0)
  })

  it('a 4003 on a rotated App pass reopens with the new pass, with no failed', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    let opens = 0
    const off = k2.asApp().subscribe('activity.events', { workspace: 'ops' }, () => {}, (e) => errors.push(e), { onOpen: () => (opens += 1) })
    await until('the socket', () => fx.gw.sockets.length === 1)
    writeFileSync(join(fx.dir, 'pass'), 'k2skn_rotated\n')
    fx.answer = () => ({ status: 200, body: { ok: true } })
    fx.gw.sockets[0]!.close(4003)
    await until('the reconnect', () => fx.gw.sockets.length === 2, 5000)
    await until('the reopen', () => opens === 2)
    expect(new URL(fx.gw.sockets[1]!.url, fx.gw.url).searchParams.get('token')).toBe('k2skn_rotated')
    expect(errors.map((e) => e.code)).toEqual(['resync'])
    off()
  })
})

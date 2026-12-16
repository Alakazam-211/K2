// The server SDK HTTP client against a fake gateway (runtime S23): env,
// actors (guest by default, App written out), the wire (names, query vs JSON),
// projection onto the catalog's closed shapes, pass rotation, refusals, login,
// the App key, and guest room management. Every test fails loudly; no skips.

import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it, vi } from 'vitest'

import { APP_VERBS, K2Error, LEGACY_COOKIES_UNTIL, fromEnv, legacyCookiesOpen } from '../src/index.ts'
import { APP1, APP2, GUEST, bearer, useClientFixture } from './client-fixture.ts'
import type { Answer, Seen } from './fake-gateway.ts'

const fx = useClientFixture()

describe('fromEnv', () => {
  it('reads the gateway, the pass file and the App identity', () => {
    const k2 = fx.client()
    expect(k2.gatewayUrl).toBe(fx.gw.url)
    expect(k2.appId).toBe('svc-jobs-1')
    expect(k2.appName).toBe('jobs')
  })

  it('falls back to K2_HOST/K2_PORT, and refuses with no address at all', () => {
    const k2 = fromEnv({ K2_HOST: '127.0.0.1', K2_PORT: '5555' })
    expect(k2.gatewayUrl).toBe('http://127.0.0.1:5555')
    expect(() => fromEnv({})).toThrowError(/K2_GATEWAY_URL is not set/)
    expect(() => fromEnv({ K2_GATEWAY_URL: 'not a url' })).toThrowError(/gatewayUrl must be/)
  })
})

describe('actors: the guest by default, the App written out', () => {
  it('a call with no guest bound fails guest_required and sends nothing', async () => {
    const k2 = fx.client()
    const err = await k2.thread.page({ addr: 'sales' }).catch((e: unknown) => e)
    expect(err).toBeInstanceOf(K2Error)
    expect((err as K2Error).code).toBe('guest_required')
    expect(fx.gw.seen).toHaveLength(0)
  })

  it('withGuest makes the guest the default for every call inside it (async too)', async () => {
    const k2 = fx.client()
    await k2.withGuest(GUEST, async () => {
      await k2.thread.page({ addr: 'sales' })
      await new Promise((r) => setTimeout(r, 5))
      await k2.me.get()
    })
    expect(fx.gw.seen.map(bearer)).toEqual([GUEST, GUEST])
    expect(k2.currentGuest()).toBeNull()
  })

  it('asApp presents the App pass; asGuest the named guest', async () => {
    const k2 = fx.client()
    await k2.asApp().thread.page({ addr: 'sales' })
    await k2.asGuest(GUEST).thread.page({ addr: 'sales' })
    expect(fx.gw.seen.map(bearer)).toEqual([APP1, GUEST])
    expect(() => k2.asGuest('owner-token')).toThrowError(/guest session pass/)
  })

  it('asApp without a pass file fails no_app_pass', async () => {
    const k2 = fx.client({ K2_PASS_FILE: join(fx.dir, 'none') })
    const err = await k2.asApp().me.get().catch((e: unknown) => e)
    expect((err as K2Error).code).toBe('no_app_pass')
    expect(fx.gw.seen).toHaveLength(0)
  })

  it('middleware binds the request guest from Bearer or the cookie', async () => {
    const k2 = fx.client()
    const mw = k2.middleware()
    await new Promise<void>((done) => mw({ headers: { authorization: `Bearer ${GUEST}` } }, {}, () => void k2.me.get().then(() => done())))
    await new Promise<void>((done) => mw({ headers: { cookie: `a=1; k2_skin_session=${GUEST}` } }, {}, () => void k2.me.get().then(() => done())))
    await new Promise<void>((done) => mw({ headers: { cookie: `a=1; __Host-k2_skin_session=${GUEST}` } }, {}, () => void k2.me.get().then(() => done())))
    expect(fx.gw.seen.map(bearer)).toEqual([GUEST, GUEST, GUEST])
    expect(k2.guestFrom({ headers: { authorization: 'Bearer owner' } })).toBeNull()
    // The host-only name wins over the old one beside it; a named cookie is read alone.
    const other = GUEST.replace('k2skn_', 'k2skn_x')
    expect(k2.guestFrom({ headers: { cookie: `k2_skin_session=${other}; __Host-k2_skin_session=${GUEST}` } })).toBe(GUEST)
    expect(k2.guestFrom({ headers: { cookie: `k2_skin_session=${GUEST}` } })).toBe(GUEST)
    expect(k2.guestFrom({ headers: { cookie: `__Host-k2_skin_session=${GUEST}` } }, 'k2_skin_session')).toBeNull()
  })

  it('reads the old cookie name only until the window ends, by itself', () => {
    const k2 = fx.client()
    const until = Date.parse(LEGACY_COOKIES_UNTIL)
    expect(LEGACY_COOKIES_UNTIL).toBe('2027-02-01T00:00:00Z')
    expect(legacyCookiesOpen(until - 1)).toBe(true)
    expect(legacyCookiesOpen(until)).toBe(false)
    const other = GUEST.replace('k2skn_', 'k2skn_x')
    vi.useFakeTimers()
    try {
      vi.setSystemTime(until - 1000)
      expect(k2.guestFrom({ headers: { cookie: `k2_skin_session=${GUEST}` } })).toBe(GUEST)
      vi.setSystemTime(until)
      expect(k2.guestFrom({ headers: { cookie: `k2_skin_session=${other}` } })).toBeNull()
      expect(k2.guestFrom({ headers: { cookie: `k2_skin_session=${other}; __Host-k2_skin_session=${GUEST}` } })).toBe(GUEST)
      // A cookie the App names itself is still read by that name.
      expect(k2.guestFrom({ headers: { cookie: `k2_skin_session=${GUEST}` } }, 'k2_skin_session')).toBe(GUEST)
    } finally {
      vi.useRealTimers()
    }
  })
})

describe('the wire', () => {
  it('a GET sends every argument in the query under its wire name', async () => {
    const k2 = fx.client()
    await k2.asGuest(GUEST).files.list({ workspace: 'sales', relPath: 'docs', showHidden: true })
    await k2.asGuest(GUEST).thread.latest({ addrs: ['sales', 'ops'] })
    const [a, b] = fx.gw.seen
    expect(a?.method).toBe('GET')
    const u = new URL(a?.url ?? '', fx.gw.url)
    expect(u.pathname).toBe('/cli/fs/read-dir')
    expect(Object.fromEntries(u.searchParams)).toEqual({ workspace: 'sales', path: 'docs', show_hidden: 'true' })
    expect(new URL(b?.url ?? '', fx.gw.url).searchParams.get('addrs')).toBe('sales,ops')
  })

  it('a POST sends JSON under the wire names, with the content type', async () => {
    const k2 = fx.client()
    await k2.asGuest(GUEST).files.uploadChunk({ workspace: 'sales', dir: 'in', filename: 'a.bin', uploadId: 'u1', offset: 0, base64: 'AA==', isLast: true })
    const s = fx.gw.seen[0]
    expect(s?.method).toBe('POST')
    expect(s?.url).toBe('/cli/fs/upload-chunk')
    expect(s?.headers['content-type']).toBe('application/json')
    expect(JSON.parse(s?.body ?? '')).toEqual({ workspace: 'sales', dir: 'in', filename: 'a.bin', upload_id: 'u1', offset: 0, base64: 'AA==', is_last: true })
  })

  it('answers are projected onto the closed shape: banned fields dropped, path renamed', async () => {
    const k2 = fx.client()
    fx.answer = (s) =>
      s.url.startsWith('/cli/thread?')
        ? {
            status: 200,
            body: {
              ok: true, collection: 'thread', addr: 'sales', conversation_id: 'conv-1', has_more: false, pastAddresses: [],
              items: [{ collection: 'thread', seq: 3, id: 'd1', conversation_id: 'conv-1', doc: { id: 'd1', kind: 'text', from: 'dana', created_at: 1, body: 'hi', inject: 'x' } }],
            },
          }
        : s.url.startsWith('/cli/fs/read-dir')
          ? { status: 200, body: [{ name: 'a.txt', path: 'docs/a.txt', isDirectory: false, size: 3, modifiedAt: 5, hostPath: '/home/k2/ws/docs/a.txt' }] }
          : { status: 200, body: { ok: true, table: 'jobs', rows: [{ id: 1, path: '/kept/as/data', nested: { sessionId: 'mine' } }], sessionId: 'host' } }
    const g = k2.asGuest(GUEST)
    const page = await g.thread.page({ addr: 'sales' })
    expect(page).toEqual({
      ok: true, collection: 'thread', addr: 'sales', conversation: 'conv-1', has_more: false, pastAddresses: [],
      items: [{ collection: 'thread', seq: 3, id: 'd1', doc: { id: 'd1', kind: 'text', from: 'dana', created_at: 1, body: 'hi' } }],
    })
    expect(JSON.stringify(page)).not.toContain('conversation_id')
    const entries = await g.files.list({ workspace: 'sales', relPath: 'docs' })
    expect(entries).toEqual([{ name: 'a.txt', relPath: 'docs/a.txt', isDirectory: false, size: 3, modifiedAt: 5 }])
    const rows = await g.db.rows({ workspace: 'sales', table: 'jobs' })
    expect(rows).toEqual({ ok: true, table: 'jobs', rows: [{ id: 1, path: '/kept/as/data', nested: { sessionId: 'mine' } }] })
  })

  it('files.stat (room-scope R3): GET /cli/fs/stat with the room-relative path, answer projected', async () => {
    const k2 = fx.client()
    fx.answer = () => ({
      status: 200,
      body: { name: 'plan.pdf', path: 'jobs/J1/plan.pdf', kind: 'file', size: 81_000_000, modifiedAt: 1.7e12, ext: 'pdf', mime: 'application/pdf', hostPath: '/home/k2/ws/jobs/J1/plan.pdf' },
    })
    const st = await k2.asGuest(GUEST).files.stat({ workspace: 'docs', relPath: 'jobs/J1/plan.pdf' })
    const s = fx.gw.seen[0]
    expect(s?.method).toBe('GET')
    const u = new URL(s?.url ?? '', fx.gw.url)
    expect(u.pathname).toBe('/cli/fs/stat')
    expect(Object.fromEntries(u.searchParams)).toEqual({ workspace: 'docs', path: 'jobs/J1/plan.pdf' })
    expect(st).toEqual({ name: 'plan.pdf', relPath: 'jobs/J1/plan.pdf', kind: 'file', size: 81_000_000, modifiedAt: 1.7e12, ext: 'pdf', mime: 'application/pdf' })
    // A folder outside the login's scope is the missing-cap 403.
    fx.answer = () => ({ status: 403, body: { error: 'missing capability files:read' } })
    const err = (await k2.asGuest(GUEST).files.stat({ workspace: 'docs', relPath: 'jobs/J2/x.pdf' }).catch((e: unknown) => e)) as K2Error
    expect(err).toBeInstanceOf(K2Error)
    expect(err.code).toBe('cap_not_granted')
  })

  it('Thread parity (catalog v16): afterSeq deltas, attachments without a path, catch-up, read cursors, links', async () => {
    const k2 = fx.client()
    const att = { kind: 'file', state: 'ok', path: 'docs/a.png', name: 'a.png', size: 9, mime: 'image/png', modifiedAt: 1.7e12, sha256: 'ab' }
    const item = (seq: number, id: string, attachments: unknown[]) => ({
      collection: 'thread', seq, id, conversation_id: 'conv-1',
      doc: { id, kind: 'text', from: 'dana', created_at: 1, body: 'hi', attachments },
    })
    fx.answer = (s) =>
      s.url.startsWith('/cli/thread?')
        ? {
            status: 200,
            body: {
              ok: true, collection: 'thread', addr: 'sales', conversation_id: 'conv-1', after_seq: 4, has_more: false, pastAddresses: [], rev: 9,
              items: [item(5, 'd5', [att, { kind: 'file', state: 'hidden' }])],
              changed: [item(3, 'd3', [])],
              removed: [{ id: 'd2', seq: 2 }],
            },
          }
        : s.url.startsWith('/cli/thread/catchup')
          ? { status: 200, body: { ok: true, has_more: false, threads: [{ addr: 'sales', conversation_id: 'conv-1', after_seq: 4, items: [], has_more: false, changed: [], removed: [] }, { addr: 'ops', error: { code: 'skin_room', hint: 'x' } }], groups: [] } }
          : s.url.startsWith('/cli/thread/read')
            ? { status: 200, body: { ok: true, changed: true, kind: 'thread', id: 'conv-1', seq: 5, lastReadSeq: 5, lastSeq: 5, unread: 0, waiting: 0, muted: false, addr: 'sales' } }
            : s.url.startsWith('/cli/fs/resolve-links')
              ? { status: 200, body: { links: [{ input: 'docs/a.png', linkable: true, kind: 'file', rel: 'docs/a.png' }, { input: 'x', linkable: false }] } }
              : { status: 200, body: { ok: true, kind: 'image', mime: 'image/jpeg', width: 256, height: 128, base64: 'AA==', state: 'ok', name: 'a.png', size: 9, px: 256 } }
    const g = k2.asGuest(GUEST)

    const delta = await g.thread.page({ addr: 'sales', afterSeq: 4 })
    const u = new URL(fx.gw.seen[0]?.url ?? '', fx.gw.url)
    expect(u.searchParams.get('after_seq')).toBe('4')
    expect(delta).toEqual({
      ok: true, collection: 'thread', addr: 'sales', conversation: 'conv-1', after_seq: 4, has_more: false, pastAddresses: [],
      items: [{ collection: 'thread', seq: 5, id: 'd5', doc: { id: 'd5', kind: 'text', from: 'dana', created_at: 1, body: 'hi', attachments: [
        { kind: 'file', state: 'ok', name: 'a.png', size: 9, mime: 'image/png', modifiedAt: 1.7e12 },
        { kind: 'file', state: 'hidden' },
      ] } }],
      changed: [{ collection: 'thread', seq: 3, id: 'd3', doc: { id: 'd3', kind: 'text', from: 'dana', created_at: 1, body: 'hi', attachments: [] } }],
      removed: [{ id: 'd2', seq: 2 }],
    })
    expect(JSON.stringify(delta)).not.toContain('docs/a.png')

    const thumb = await g.thread.attachmentGet({ addr: 'sales', id: 'd5', n: 0, mode: 'thumb', px: 256 })
    expect(Object.fromEntries(new URL(fx.gw.seen[1]?.url ?? '', fx.gw.url).searchParams)).toEqual({ addr: 'sales', id: 'd5', n: '0', mode: 'thumb', px: '256' })
    expect(thumb).toEqual({ ok: true, kind: 'image', mime: 'image/jpeg', width: 256, height: 128, base64: 'AA==', state: 'ok', name: 'a.png', size: 9 })

    const cu = await g.thread.catchup({ threads: [{ addr: 'sales', afterSeq: 4 }, { addr: 'ops', newest: true }] })
    expect(fx.gw.seen[2]?.method).toBe('POST')
    expect(JSON.parse(fx.gw.seen[2]?.body ?? '')).toEqual({ threads: [{ addr: 'sales', afterSeq: 4 }, { addr: 'ops', newest: true }] })
    expect(cu.threads[0]).toEqual({ addr: 'sales', conversation: 'conv-1', after_seq: 4, items: [], has_more: false, changed: [], removed: [] })
    expect(cu.threads[1]).toEqual({ addr: 'ops', error: { code: 'skin_room', hint: 'x' } })

    const rd = await g.thread.setRead({ addr: 'sales', seq: 5 })
    expect(JSON.parse(fx.gw.seen[3]?.body ?? '')).toEqual({ addr: 'sales', seq: 5 })
    // catalog v17 (app-read-state-v1): the read state carries addr and muted.
    expect(rd).toEqual({ ok: true, changed: true, id: 'conv-1', addr: 'sales', lastReadSeq: 5, lastSeq: 5, unread: 0, waiting: 0, muted: false })

    const links = await g.files.resolveLinks({ workspace: 'sales', paths: ['docs/a.png', 'x'] })
    expect(links).toEqual({ links: [{ input: 'docs/a.png', linkable: true, kind: 'file', rel: 'docs/a.png' }, { input: 'x', linkable: false }] })

    await g.thread.send({ addr: 'sales', text: '', attachments: [{ relPath: 'docs/a.png', line: 2 }] })
    expect(JSON.parse(fx.gw.seen[5]?.body ?? '')).toEqual({ addr: 'sales', text: '', attachments: [{ relPath: 'docs/a.png', line: 2 }] })
  })

  it('app-read-state-v1 (catalog v17): a guest mutes its own Thread and reads its badgeKey and mutes', async () => {
    const k2 = fx.client()
    fx.answer = (s) =>
      s.url.startsWith('/cli/thread/mute')
        ? { status: 200, body: { ok: true, changed: true, kind: 'thread', id: 'conv-1', seq: 4, lastReadSeq: 4, lastSeq: 5, unread: 1, waiting: 0, muted: true, mutedUntil: 1900000000, addr: 'sales', total: 0, waitingTotal: 0 } }
        : { status: 200, body: { ok: true, total: 0, waitingTotal: 0, badgeKey: 'bk-1', person: 'guest:x', byConversation: [{ kind: 'thread', id: 'conv-1', seq: 4, lastReadSeq: 4, lastSeq: 5, unread: 1, waiting: 0, muted: true, mutedUntil: 1900000000, addr: 'sales' }], muted: [{ id: 'conv-1', addr: 'sales', mutedUntil: 1900000000 }] } }
    const g = k2.asGuest(GUEST)
    const m = await g.thread.mute({ addr: 'sales', muted: true, until: 1900000000 })
    expect(fx.gw.seen[0]?.method).toBe('POST')
    expect(new URL(fx.gw.seen[0]?.url ?? '', fx.gw.url).pathname).toBe('/cli/thread/mute')
    expect(JSON.parse(fx.gw.seen[0]?.body ?? '')).toEqual({ addr: 'sales', muted: true, until: 1900000000 })
    expect(m).toEqual({ ok: true, changed: true, id: 'conv-1', addr: 'sales', lastReadSeq: 4, lastSeq: 5, unread: 1, waiting: 0, muted: true, mutedUntil: 1900000000, total: 0, waitingTotal: 0 })
    const u = await g.thread.unread()
    expect(u).toEqual({
      ok: true, total: 0, waitingTotal: 0, badgeKey: 'bk-1',
      byConversation: [{ id: 'conv-1', addr: 'sales', lastReadSeq: 4, lastSeq: 5, unread: 1, waiting: 0, muted: true, mutedUntil: 1900000000 }],
      muted: [{ id: 'conv-1', addr: 'sales', mutedUntil: 1900000000 }],
    })
    expect(JSON.stringify(u)).not.toContain('guest:x')
  })

  it('a browser-only verb and an unknown verb never reach K2', async () => {
    const k2 = fx.client()
    const g = k2.asGuest(GUEST) as unknown as { call: (v: string, a?: unknown) => Promise<unknown> }
    expect(((await g.call('wallet.list', {}).catch((e: unknown) => e)) as K2Error).code).toBe('not_on_link')
    expect(((await g.call('nope.nope').catch((e: unknown) => e)) as K2Error).code).toBe('unknown_verb')
    expect(fx.gw.seen).toHaveLength(0)
  })

  it('every server verb has a named helper on the default actor and on asApp()', () => {
    const k2 = fx.client() as unknown as Record<string, Record<string, unknown>>
    const app = fx.client().asApp() as unknown as Record<string, Record<string, unknown>>
    for (const [verb, row] of Object.entries(APP_VERBS)) {
      const [surface, action] = verb.split('.') as [string, string]
      if (row.door === 'helper') {
        expect(k2[surface]?.[action], verb).toBeUndefined()
        continue
      }
      expect(typeof k2[surface]?.[action], verb).toBe('function')
      expect(typeof app[surface]?.[action], verb).toBe('function')
    }
  })
})

describe('room-scope surfaces (0.46.1): room.members, app.self, app.usage', () => {
  it('room.members is a guest GET with its room; app.self/app.usage go as the App with the App pass', async () => {
    const k2 = fx.client()
    fx.answer = (s) => {
      const u = new URL(s.url, fx.gw.url)
      if (u.pathname === '/cli/skin/members') {
        return {
          status: 200,
          body: {
            workspace: 'sales', room: 'p-1', namesHidden: true, admins: 'admins of this box', count: 1, secret: 'x',
            members: [{ username: null, displayName: null, kind: 'guest', role: 'staff', app: 'jobs', caps: ['room:members'], principalId: 'p-9' }],
          },
        }
      }
      if (u.pathname === '/cli/skin/self') {
        return { status: 200, body: { app: 'jobs', workspace: 'sales', liveSeed: 'ab', health: 'running', state: 'running', deployment: 'd-1', deployedAt: 1760000000, path: '/srv' } }
      }
      return {
        status: 200,
        body: {
          app: 'jobs', hours: 24, quotas: { rps: 50, burst: 200, sockets: 64, bodyBytes: 1, uploadBytes: 2, subscriptions: 256 },
          live: { connections: 1, subscriptions: 0 }, totals: { calls: 2, denied: 1, bytesIn: 3, bytesOut: 4 },
          verbs: [{ verb: 'thread.page', route: 'GET /cli/thread', calls: 2, denied: 1 }],
        },
      }
    }
    const m = await k2.asGuest(GUEST).room.members({ workspace: 'sales' })
    expect(m.members[0]?.username).toBeNull()
    expect(m.admins).toBe('admins of this box')
    expect('secret' in m, 'fields the catalog does not name are dropped').toBe(false)
    expect('principalId' in (m.members[0] ?? {}), 'closed at every depth').toBe(false)
    const me = await k2.asApp().app.self()
    expect(me.health).toBe('running')
    expect('path' in me).toBe(false)
    const use = await k2.asApp().app.usage({ hours: 24 })
    expect(use.verbs[0]?.verb).toBe('thread.page')
    const [a, b, c] = fx.gw.seen
    expect(new URL(a?.url ?? '', fx.gw.url).pathname + '?' + new URL(a?.url ?? '', fx.gw.url).searchParams.toString()).toBe('/cli/skin/members?workspace=sales')
    expect(bearer(a as Seen)).toBe(GUEST)
    expect(b?.url).toBe('/cli/skin/self')
    expect(new URL(c?.url ?? '', fx.gw.url).searchParams.get('hours')).toBe('24')
    expect([b, c].map((s) => bearer(s as Seen))).toEqual([APP1, APP1])
    // The App's own data, never a guest's call by accident.
    const err = await k2.app.self().catch((e: unknown) => e)
    expect((err as K2Error).code).toBe('guest_required')
  })

  it('a not_found for another App and not_exposed for a guest come back as K2Error codes', async () => {
    const k2 = fx.client()
    fx.answer = (s) =>
      s.url.startsWith('/cli/skin/self')
        ? { status: 404, body: { ok: false, error: { code: 'not_found', hint: 'no such App' } } }
        : { status: 403, body: { ok: false, error: { code: 'not_exposed', hint: 'never a guest' } } }
    const nf = await k2.asApp().app.self({ app: 'other' }).catch((e: unknown) => e)
    expect((nf as K2Error).code).toBe('not_found')
    const ne = await k2.asGuest(GUEST).app.usage().catch((e: unknown) => e)
    expect((ne as K2Error).code).toBe('not_exposed')
  })
})

describe('the App pass rotates', () => {
  it('a rewritten pass file is used on the next call', async () => {
    const k2 = fx.client()
    await k2.asApp().me.get()
    writeFileSync(join(fx.dir, 'pass'), `${APP2}\n`)
    await k2.asApp().me.get()
    expect(fx.gw.seen.map(bearer)).toEqual([APP1, APP2])
  })

  it('pass_invalid reads the file again and retries once', async () => {
    const k2 = fx.client()
    await k2.asApp().me.get() // caches APP1
    let rotated = false
    fx.answer = (s) => {
      if (bearer(s) === APP1) {
        if (!rotated) {
          rotated = true
          // K2 rotated the file while the old pass expired.
          writeFileSync(join(fx.dir, 'pass'), `${APP2}\n`)
        }
        return { status: 401, body: { error: { code: 'pass_invalid', hint: 'read K2_PASS_FILE again' } } }
      }
      return { status: 200, body: { ok: true } }
    }
    await k2.asApp().me.get()
    expect(fx.gw.seen.map(bearer).slice(1)).toEqual([APP1, APP2])
  })

  it('a guest pass is never retried', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 401, body: { error: 'invalid or revoked skin token' } })
    const err = (await k2.asGuest(GUEST).me.get().catch((e: unknown) => e)) as K2Error
    expect(err.code).toBe('pass_invalid')
    expect(fx.gw.seen).toHaveLength(1)
  })
})

describe('refusals become one K2Error', () => {
  it('maps every shape K2 answers in', async () => {
    const k2 = fx.client()
    const g = k2.asGuest(GUEST)
    const cases: Array<[Answer, string, Partial<K2Error>]> = [
      [{ status: 403, body: { error: 'missing capability thread:read' } }, 'cap_not_granted', { cap: 'thread:read', status: 403 }],
      [{ status: 403, body: { ok: false, error: { code: 'skin_room', hint: 'this pass cannot use that agent' } } }, 'skin_room', {}],
      [{ status: 404, body: { error: { code: 'not_on_link', hint: 'x', app: 'jobs' } } }, 'not_on_link', {}],
      [{ status: 429, body: { error: 'rate_limited', retryAfterSecs: 30 }, headers: { 'retry-after': '30' } }, 'rate_limited', { retryAfterSecs: 30 }],
      [{ status: 404, body: { error: 'no_such_heartbeat' } }, 'not_found', {}],
      [{ status: 500, body: 'boom' }, 'failed', {}],
    ]
    for (const [a, code, more] of cases) {
      fx.answer = () => a
      const err = (await g.thread.page({ addr: 'sales' }).catch((e: unknown) => e)) as K2Error
      expect(err, code).toBeInstanceOf(K2Error)
      expect(err.code, JSON.stringify(a)).toBe(code)
      expect(err.verb).toBe('thread.page')
      for (const [k, v] of Object.entries(more)) expect((err as unknown as Record<string, unknown>)[k], k).toBe(v)
    }
  })
})

describe('login (must-not-break: the BFF logs its guests in)', () => {
  it('names this App, opens the link with the App pass, and renames token to pass', async () => {
    const k2 = fx.client()
    fx.answer = () => ({
      status: 200,
      body: { ok: true, token: GUEST, username: 'dana', principalId: 'p1', rooms: ['r1'], roomHandles: ['sales'], caps: ['thread:read'], role: null, roomAccess: [{ handle: 'sales', caps: ['thread:read'] }], app: 'svc-jobs-1' },
    })
    const s = await k2.login({ username: 'dana', password: 'pw' })
    if ('mustChangePassword' in s) throw new Error(`a normal login answered must-change: ${JSON.stringify(s)}`)
    expect(s.pass).toBe(GUEST)
    expect(s).not.toHaveProperty('token')
    expect(fx.gw.seen[0]?.url).toBe('/cli/skin/login')
    expect(bearer(fx.gw.seen[0] as Seen)).toBe(APP1)
    expect(JSON.parse(fx.gw.seen[0]?.body ?? '')).toEqual({ username: 'dana', password: 'pw', app: 'svc-jobs-1' })
  })

  it('clientIp goes on the X-K2-Client-IP header, never in the body (K2 0.46.8)', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 200, body: { ok: true, token: GUEST, username: 'dana', principalId: 'p1', rooms: [], roomHandles: [], caps: [], role: null, roomAccess: [], app: 'svc-jobs-1' } })
    await k2.login({ username: 'dana', password: 'pw', clientIp: '203.0.113.7' })
    expect(fx.gw.seen[0]?.headers['x-k2-client-ip']).toBe('203.0.113.7')
    expect(JSON.parse(fx.gw.seen[0]?.body ?? '')).toEqual({ username: 'dana', password: 'pw', app: 'svc-jobs-1' })
    await k2.login({ username: 'dana', password: 'pw' })
    expect(fx.gw.seen[1]?.headers['x-k2-client-ip']).toBeUndefined()
  })

  it('a --cmd service (no pass file) logs in with no credential; 423 carries retryAfterSecs', async () => {
    const k2 = fx.client({ K2_PASS_FILE: join(fx.dir, 'none') })
    fx.answer = () => ({ status: 423, body: { error: 'locked', retryAfterSecs: 900 }, headers: { 'retry-after': '900' } })
    const err = (await k2.login({ username: 'dana', password: 'bad' }).catch((e: unknown) => e)) as K2Error
    expect(err.code).toBe('locked')
    expect(err.retryAfterSecs).toBe(900)
    expect(fx.gw.seen[0]?.headers.authorization).toBeUndefined()
  })
})

describe('guests.refresh (K2 0.46.11): the documented call works with no guest bound', () => {
  const REFRESHED = { ok: true, token: GUEST, refresh: 'k2skr_next', passExpiresAt: 1_900_000_000, refreshExpiresAt: 1_902_000_000, username: 'ada', principalId: 'p1', app: 'svc-jobs-1', device: { id: 'install-1', name: 'Laptop' } }

  it('k2.guests.refresh({refresh}) goes with the App pass, names this App, and renames token to pass', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 200, body: REFRESHED })
    const s = await k2.guests.refresh({ refresh: 'k2skr_old' })
    expect(s.pass).toBe(GUEST)
    expect(s.refresh).toBe('k2skr_next')
    expect(s.passExpiresAt).toBe(1_900_000_000)
    expect(s.refreshExpiresAt).toBe(1_902_000_000)
    expect(fx.gw.seen[0]?.url).toBe('/cli/skin/refresh')
    expect(bearer(fx.gw.seen[0] as Seen)).toBe(APP1)
    expect(JSON.parse(fx.gw.seen[0]?.body ?? '')).toEqual({ refresh: 'k2skr_old', app: 'svc-jobs-1' })
  })

  it('inside withGuest and from asGuest it still presents the App pass (the old pass has usually ended)', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 200, body: REFRESHED })
    await k2.withGuest(GUEST, () => k2.guests.refresh({ refresh: 'k2skr_a' }))
    await k2.asGuest(GUEST).guests.refresh({ refresh: 'k2skr_b' })
    await k2.asApp().guests.refresh({ refresh: 'k2skr_c' })
    expect(fx.gw.seen.map(bearer)).toEqual([APP1, APP1, APP1])
  })

  it('a rotated App pass is read again once on pass_invalid; a refused token is the K2Error', async () => {
    const k2 = fx.client()
    let n = 0
    fx.answer = () => {
      n += 1
      if (n === 1) {
        writeFileSync(join(fx.dir, 'pass'), `${APP2}\n`)
        return { status: 401, body: { ok: false, error: { code: 'pass_invalid', hint: 'rotated' } } }
      }
      if (n === 2) return { status: 200, body: REFRESHED }
      return { status: 401, body: { ok: false, error: { code: 'refresh_reused', hint: 'that refresh token was already used' } } }
    }
    await k2.guests.refresh({ refresh: 'k2skr_x' })
    expect(fx.gw.seen.map(bearer)).toEqual([APP1, APP2])
    const err = (await k2.guests.refresh({ refresh: 'k2skr_x' }).catch((e: unknown) => e)) as K2Error
    expect(err).toBeInstanceOf(K2Error)
    expect(err.code).toBe('refresh_reused')
  })

  it('a --cmd service (no pass file) refreshes with no credential (the main port route is Public)', async () => {
    const k2 = fx.client({ K2_PASS_FILE: join(fx.dir, 'none') })
    fx.answer = () => ({ status: 200, body: REFRESHED })
    await k2.guests.refresh({ refresh: 'k2skr_old' })
    expect(fx.gw.seen[0]?.headers.authorization).toBeUndefined()
  })
})

describe('auth.doorStatus (K2 0.46.11): is the sign-in door on for this App', () => {
  const STATUS = { ok: true, on: true, app: 'jobs', box: true, appOff: false, door: '/.k2/auth', hosts: [{ host: 'jobs.box.example.k2.dev', door: true }] }

  it('k2.auth.doorStatus() is a GET with the App pass, answer projected', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 200, body: { ...STATUS, extra: 'dropped' } })
    const d = await k2.auth.doorStatus()
    expect(d).toEqual(STATUS)
    expect(fx.gw.seen[0]?.method).toBe('GET')
    expect(fx.gw.seen[0]?.url).toBe('/cli/skin/auth/door')
    expect(bearer(fx.gw.seen[0] as Seen)).toBe(APP1)
    await k2.asApp().auth.doorStatus()
    expect(bearer(fx.gw.seen[1] as Seen)).toBe(APP1)
  })

  it('asGuest sends the guest pass as written, and K2 answers not_exposed', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 403, body: { ok: false, error: { code: 'not_exposed', hint: 'never a guest' } } })
    const e2 = (await k2.asGuest(GUEST).auth.doorStatus().catch((e: unknown) => e)) as K2Error
    expect(e2.code).toBe('not_exposed')
    expect(bearer(fx.gw.seen.at(-1) as Seen)).toBe(GUEST)
  })
})

describe('login: must change password (K2 0.46.6, catalog v37)', () => {
  const TOKEN = 'k2chg_' + 'ab12'.repeat(16)
  const mustChange = (extra: Record<string, unknown> = {}): Answer => ({
    status: 403,
    body: {
      ok: false,
      error: { code: 'password_change_required', hint: 'this person must choose a new password before signing in' },
      mustChangePassword: true,
      changeToken: TOKEN,
      changeExpiresAt: 1_900_000_000,
      changePath: '/cli/skin/password/reset',
      changeUrl: `https://box.example/cli/skin/password/set#${TOKEN}`,
      username: 'dana',
      app: 'svc-jobs-1',
      ...extra,
    },
  })

  it('returns mustChangePassword with the change token, never a pass', async () => {
    const k2 = fx.client()
    fx.answer = () => mustChange()
    const s = await k2.login({ username: 'dana', password: 'temp-pw' })
    if (!('mustChangePassword' in s)) throw new Error(`expected must-change, got ${JSON.stringify(s)}`)
    expect(s).toEqual({
      ok: false,
      mustChangePassword: true,
      changeToken: TOKEN,
      changeUrl: `https://box.example/cli/skin/password/set#${TOKEN}`,
      changePath: '/cli/skin/password/reset',
      changeExpiresAt: 1_900_000_000,
      username: 'dana',
      app: 'svc-jobs-1',
    })
    expect(s).not.toHaveProperty('pass')
    // The guest pass is never something a caller could bind from it.
    expect(() => k2.asGuest((s as unknown as { pass: string }).pass)).toThrowError(/asGuest takes a guest session pass/)
  })

  it('changeUrl is null when the box has no front door', async () => {
    const k2 = fx.client()
    fx.answer = () => mustChange({ changeUrl: null })
    const s = await k2.login({ username: 'dana', password: 'temp-pw' })
    if (!('mustChangePassword' in s)) throw new Error('expected must-change')
    expect(s.changeUrl).toBeNull()
    expect(s.changePath).toBe('/cli/skin/password/reset')
  })

  it('an App with no URL: no changeUrl key at all is null; an older K2 page path becomes the reset route', async () => {
    const k2 = fx.client()
    fx.answer = () => {
      const a = mustChange({ changePath: '/cli/skin/password/set' })
      delete (a.body as Record<string, unknown>).changeUrl
      return a
    }
    const s = await k2.login({ username: 'dana', password: 'temp-pw' })
    if (!('mustChangePassword' in s)) throw new Error('expected must-change')
    expect(s.changeUrl).toBeNull()
    expect(s.changePath).toBe('/cli/skin/password/reset')
  })

  it('a malformed must-change answer is a thrown error, never a login', async () => {
    const k2 = fx.client()
    for (const bad of [{ changeToken: 'k2skn_notachangetoken' }, { changeToken: 42 }, { mustChangePassword: false }]) {
      fx.answer = () => mustChange(bad)
      const err = (await k2.login({ username: 'dana', password: 'temp-pw' }).catch((e: unknown) => e)) as K2Error
      expect(err).toBeInstanceOf(K2Error)
      expect(err.code).toBe('password_change_required')
    }
  })

  it('an older server SDK (login = the plain guests.login call) fails closed with the code and the hint', async () => {
    // Before 0.46.6, k2.login was exactly the plain guests.login call:
    // a non-2xx is thrown, so an older BFF never sees a session.
    const k2 = fx.client()
    fx.answer = () => mustChange()
    const err = (await k2.asApp().call('guests.login', { username: 'dana', password: 'temp-pw' }).catch((e: unknown) => e)) as K2Error
    expect(err).toBeInstanceOf(K2Error)
    expect(err.code).toBe('password_change_required')
    expect(err.status).toBe(403)
    expect(err.hint).toMatch(/new password/)
  })
})

describe('users and rooms: the App key', () => {
  it('calls /v1/apps/<K2_APP_ID>/… with the key file, never a pass', async () => {
    const k2 = fx.client()
    const err = (await k2.users.list().catch((e: unknown) => e)) as K2Error
    expect(err.code).toBe('no_app_key')
    expect(fx.gw.seen).toHaveLength(0)
    const { mkdirSync } = await import('node:fs')
    mkdirSync(join(fx.dir, 'secrets'))
    writeFileSync(join(fx.dir, 'secrets', 'K2_APP_KEY'), 'k2sk_appkey\n')
    fx.answer = () => ({ status: 200, body: { ok: true, username: 'dana', app: 'svc-jobs-1', rooms: ['r1'], roomHandles: ['sales'] } })
    await k2.rooms.set({ username: 'dana', rooms: ['sales'] })
    expect(fx.gw.seen[0]?.url).toBe('/v1/apps/svc-jobs-1/users/rooms')
    expect(bearer(fx.gw.seen[0] as Seen)).toBe('k2sk_appkey')
    expect(JSON.parse(fx.gw.seen[0]?.body ?? '')).toEqual({ username: 'dana', rooms: ['sales'] })
    fx.answer = () => ({ status: 404, body: { error: { code: 'not_found', hint: 'not found' } } })
    expect(((await k2.users.list().catch((e: unknown) => e)) as K2Error).code).toBe('not_found')
  })
})

describe('guests.rooms / guests.setRooms (RS-A15: no owner token)', () => {
  const view = {
    ok: true,
    app: 'svc-jobs-1',
    username: 'dana',
    rooms: ['p-acme'],
    roomHandles: ['acme'],
    role: null,
    enabled: true,
    changed: true,
  }

  it('asApp sets a guest’s rooms with the App pass: POST /cli/skin/guests/rooms, JSON body', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 200, body: { ...view, grant: 'dropped by the closed shape' } })
    const v = await k2.asApp().guests.setRooms({ username: 'dana', rooms: ['acme'] })
    expect(v).toEqual(view)
    expect(fx.gw.seen).toHaveLength(1)
    const s = fx.gw.seen[0]!
    expect([s.method, s.url, bearer(s)]).toEqual(['POST', '/cli/skin/guests/rooms', APP1])
    expect(s.headers['content-type']).toBe('application/json')
    expect(JSON.parse(s.body)).toEqual({ username: 'dana', rooms: ['acme'] })
  })

  it('asApp reads one guest: GET with the username in the query', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 200, body: { ...view, changed: false } })
    const v = await k2.asApp().guests.rooms({ username: 'dana' })
    expect(v.changed).toBe(false)
    const s = fx.gw.seen[0]!
    expect(s.method).toBe('GET')
    const u = new URL(s.url, fx.gw.url)
    expect([u.pathname, u.searchParams.get('username'), bearer(s)]).toEqual(['/cli/skin/guests/rooms', 'dana', APP1])
  })

  it('without asApp (no guest bound) it fails guest_required and sends nothing', async () => {
    const k2 = fx.client()
    const err = await k2.guests.setRooms({ username: 'dana', rooms: [] }).catch((e: unknown) => e)
    expect((err as K2Error).code).toBe('guest_required')
    expect(fx.gw.seen).toHaveLength(0)
  })

  it('the refusals are K2Errors with the shared codes', async () => {
    const k2 = fx.client()
    fx.answer = () => ({ status: 403, body: { ok: false, error: { code: 'grant_required', hint: 'ask the owner' } } })
    const err = (await k2.asApp().guests.setRooms({ username: 'dana', rooms: ['acme'] }).catch((e: unknown) => e)) as K2Error
    expect([err.code, err.status]).toEqual(['grant_required', 403])
    fx.answer = () => ({ status: 429, body: { ok: false, error: { code: 'rate_limited', hint: 'slow', retryAfterMs: 900 } }, headers: { 'retry-after': '1' } })
    const limited = (await k2.asApp().guests.rooms({ username: 'dana' }).catch((e: unknown) => e)) as K2Error
    expect(limited.code).toBe('rate_limited')
    expect(APP_VERBS['guests.setRooms'].cap).toBe('guests:rooms')
    expect(APP_VERBS['guests.setRooms'].door).toBe('link')
  })
})

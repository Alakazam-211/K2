// 0.46.19: Settings' people changes that, from the owner key, take this
// computer's own check (making an admin or an owner, turning one back on,
// setting a password). On a Linux server the daemon answers
// vault_presence_required with the step's confirm; userPostChecked asks the
// owner for an owner login's password, trades it for a one-time confirm and
// sends the change again with it.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const cliPosts = vi.hoisted(() => [] as Array<{ route: string; body: unknown }>)
const cliAnswers = vi.hoisted(() => new Map<string, unknown>())
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: unknown) => {
    cliPosts.push({ route, body })
    if (!cliAnswers.has(route)) throw new Error(`unexpected ${route}`)
    return cliAnswers.get(route)
  }),
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ host: '127.0.0.1', port: 1234, token: 'owner-tok' })),
  getLocalDaemonWs: vi.fn(async () => ({ host: '127.0.0.1', port: 1234, token: 'owner-tok' })),
  invalidateDaemonWs: vi.fn(),
  daemonHttpBase: () => 'http://127.0.0.1:1234',
}))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => ({ label: 'This computer', isRemote: false }) }))
vi.mock('@/lib/remote-retry', () => ({ withRemoteRetry: (f: () => Promise<Response>) => f() }))

import { setOwnerCheckAsk, userPostChecked } from './admin-access-api'

type Sent = { url: string; body: unknown }
let sent: Sent[] = []
let answers: Array<{ status: number; body: unknown }> = []

beforeEach(() => {
  sent = []
  cliPosts.length = 0
  cliAnswers.clear()
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init?: RequestInit) => {
      sent.push({ url, body: JSON.parse(String(init?.body ?? 'null')) })
      const a = answers.shift()
      if (!a) throw new Error(`no answer left for ${url}`)
      return new Response(JSON.stringify(a.body), { status: a.status })
    }),
  )
})

afterEach(() => {
  setOwnerCheckAsk(null)
  vi.unstubAllGlobals()
})

const NEEDS_CHECK = {
  status: 403,
  body: { error: { code: 'vault_presence_required', hint: 'needs this computer’s own user check' }, confirm: { action: 'owner-login', secretId: 'admin:ada' } },
}

describe('userPostChecked', () => {
  it('asks for an owner login password, confirms, and sends the change again with the token', async () => {
    answers = [NEEDS_CHECK, { status: 200, body: { success: true } }]
    cliAnswers.set('vault/confirm/start', { methods: ['owner-login-password'], expiresIn: 60, login: 'rosa' })
    cliAnswers.set('vault/confirm/finish', { token: 'k2vc_admin', expiresIn: 60 })
    const asked: unknown[] = []
    setOwnerCheckAsk(async (q) => {
      asked.push(q)
      return { password: 'rosas pw' }
    })
    const res = await userPostChecked('/set-role', { username: 'ada', role: 'admin' })
    expect(res.status).toBe(200)
    expect(asked).toEqual([{ secretId: 'admin:ada', login: 'rosa' }])
    expect(cliPosts).toEqual([
      { route: 'vault/confirm/start', body: { action: 'owner-login', secretId: 'admin:ada' } },
      { route: 'vault/confirm/finish', body: { action: 'owner-login', secretId: 'admin:ada', method: 'owner-login-password', username: 'rosa', password: 'rosas pw' } },
    ])
    expect(sent.map((s) => s.body)).toEqual([
      { username: 'ada', role: 'admin' },
      { username: 'ada', role: 'admin', confirmToken: 'k2vc_admin' },
    ])
    expect(sent[1].url).toContain('/cli/users/set-role')
  })

  it('a cancelled ask leaves the refusal as it was and sends nothing more', async () => {
    answers = [NEEDS_CHECK]
    cliAnswers.set('vault/confirm/start', { methods: ['owner-login-password'], expiresIn: 60, login: 'rosa' })
    setOwnerCheckAsk(async () => null)
    const res = await userPostChecked('/set-role', { username: 'ada', role: 'admin' })
    expect(res.status).toBe(403)
    expect(sent).toHaveLength(1)
    expect(cliPosts.map((p) => p.route)).toEqual(['vault/confirm/start'])
  })

  it('a Mac answer (declined Touch ID, no owner-login password method) comes back as it is', async () => {
    answers = [NEEDS_CHECK]
    cliAnswers.set('vault/confirm/start', { methods: ['local-auth'], expiresIn: 60 })
    setOwnerCheckAsk(async () => {
      throw new Error('never asked')
    })
    const res = await userPostChecked('/set-disabled', { username: 'ada', disabled: false })
    expect(res.status).toBe(403)
    expect(sent).toHaveLength(1)
  })

  it('any other answer passes straight through', async () => {
    answers = [{ status: 200, body: { success: true } }]
    const res = await userPostChecked('/set-role', { username: 'mel', role: 'member' })
    expect(res.status).toBe(200)
    expect(cliPosts).toEqual([])
  })
})

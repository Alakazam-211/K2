// P2 (#632) — data-plane tests for the host-aware daemon-cli layer.
//
// daemon-cli.ts is the single renderer→daemon `/cli/*` chokepoint (Plan B,
// #622): every remote data read/write flows through daemonCliGet/Post,
// which resolve the ACTIVE host's creds at call time and fire `fetch`.
// daemon-ws.test.ts covers the URL HELPERS in isolation; this file covers
// the integration THROUGH daemon-cli — the part that was untested:
//   1. a call hits the active host's base URL and carries its token
//   2. the SAME call site follows the active host across a switch (the
//      "talked to the NEW host" property the host-switch reset relies on)
//   3. a 401 from the active REMOTE host expires its session (local 401
//      does not)
//   4. a connection-level fetch failure (ECONNREFUSED / "Load failed")
//      invalidates creds and retries once; an app-level non-2xx does NOT
//   5. secure/443 URL building end-to-end + `{"error":...}` surfacing
//
// We mock daemon-ws's getDaemonWs/invalidateDaemonWs (so creds are
// scripted) but keep the REAL daemonHttpBase (no URL-shape drift), use the
// REAL connect-host store (so expireSession wiring is exercised), and stub
// global `fetch`.

import { describe, it, expect, beforeEach, vi } from 'vitest'

// localStorage stub so the connect-host store is happy in node.
const mem = new Map<string, string>()
vi.stubGlobal('localStorage', {
  getItem: (k: string) => (mem.has(k) ? mem.get(k)! : null),
  setItem: (k: string, v: string) => void mem.set(k, v),
  removeItem: (k: string) => void mem.delete(k),
  clear: () => mem.clear(),
})

// Scripted creds + a spy on cache invalidation, hoisted so the vi.mock
// factory can reference them safely.
const { getDaemonWsMock, invalidateDaemonWsMock } = vi.hoisted(() => ({
  getDaemonWsMock: vi.fn(),
  invalidateDaemonWsMock: vi.fn(),
}))

// Keep the REAL daemonHttpBase (pure URL builder) — only override the
// creds resolver + invalidation so we control them deterministically.
vi.mock('@/kessel/daemon-ws', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/kessel/daemon-ws')>()
  return {
    ...actual,
    resolveWindowHostCreds: (...a: unknown[]) => getDaemonWsMock(...a),
    invalidateDaemonWs: (...a: unknown[]) => invalidateDaemonWsMock(...a),
  }
})

// Tauri invoke is reached by connect-host (forgetToken on expireSession,
// persistHosts on addHost, resolvePassword during session revival). A fake
// keychain map lets the revival tests seed a remembered password.
const { fakeKeychain } = vi.hoisted(() => ({ fakeKeychain: new Map<string, string>() }))
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case 'k2_secret_get':
        return fakeKeychain.get(`${args!.service}:${args!.account}`) ?? null
      case 'k2_secret_set':
        fakeKeychain.set(`${args!.service}:${args!.account}`, args!.secret as string)
        return null
      case 'k2_secret_delete':
        fakeKeychain.delete(`${args!.service}:${args!.account}`)
        return null
      default:
        return null // connect_hosts_{read,write} etc. — inert in node
    }
  }),
}))

import {
  daemonCliGet,
  daemonCliGetText,
  daemonCliPost,
  daemonCliPostQuery,
  isPreFourFourFourMethod405,
  RecoveringError,
  HostSwitchedError,
} from './daemon-cli'
import * as connectionGateProbe from './connection-gate-probe'
import {
  useConnectHostStore,
  __resetConnectHostStoreForTests,
  K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
  type ConnectHost,
} from '@/stores/connect-host'
import { __resetRemoteSessionForTests } from './remote-session'
import { primaryScope } from '@/kessel/server-scope'
import { DaemonHttpError, httpCodeOf, httpStatusOf } from './daemon-http-error'
import { zenStoreErrorFrom } from './zen/zen-custom-store'
import { setPresenceHost } from './presence-confirm'

const LOCAL_CREDS = { port: 47800, token: 'local-tok', host: '127.0.0.1', secure: false }
const SECURE_CREDS = { port: 443, token: 'remote-tok', host: 'rosson.k2.dev', secure: true }

/** A minimal Response stand-in covering exactly what daemon-cli reads. */
function fakeRes({
  status = 200,
  body = '',
  url = 'http://127.0.0.1:47800/cli/x',
}: {
  status?: number
  body?: string
  url?: string
} = {}): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    url,
    text: async () => body,
  } as unknown as Response
}

function makeRemoteHost(): ConnectHost {
  return {
    id: 'r1',
    label: 'Hosted',
    hostname: 'rosson.k2.dev',
    username: 'rosson',
    port: 443,
    secure: true,
    token: 'remote-tok',
    remember: false,
    lastConnectedAt: null,
  }
}

function lastFetchUrl(fetchMock: ReturnType<typeof vi.fn>): string {
  return fetchMock.mock.calls.at(-1)![0] as string
}

describe('daemonCliGet — hits the active host + carries its token', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  it('local: GETs http://127.0.0.1:<port>/cli/<route> with params + token', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => fakeRes({ body: JSON.stringify({ ok: 1 }) }))
    vi.stubGlobal('fetch', fetchMock)

    const out = await daemonCliGet(primaryScope(), 'fs/read-dir', { path: '/x', n: 2 })
    expect(out).toEqual({ ok: 1 })

    const [url, opts] = fetchMock.mock.calls[0]
    expect(url as string).toContain('http://127.0.0.1:47800/cli/fs/read-dir?')
    expect(url as string).toContain('path=%2Fx')
    expect(url as string).toContain('n=2')
    expect(url as string).toContain('token=local-tok')
    expect(opts).toMatchObject({ method: 'GET' })
  })

  it('secure remote: GETs https://<host>/cli/<route> (443 omitted) with the remote token', async () => {
    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    const fetchMock = vi.fn(async () => fakeRes({ body: JSON.stringify([]) }))
    vi.stubGlobal('fetch', fetchMock)

    await daemonCliGet(primaryScope(), 'projects/list')

    const url = lastFetchUrl(fetchMock)
    expect(url).toContain('https://rosson.k2.dev/cli/projects/list?')
    expect(url).toContain('token=remote-tok')
    expect(url).not.toContain(':443')
    expect(url).not.toContain('local-tok')
  })

  it('the SAME call site follows the active host across a switch', async () => {
    // local → one URL; flip creds to the remote → the next identical call
    // targets the new host. This is the "talked to the NEW host" property
    // the #625 host-switch re-fetch wiring depends on.
    const fetchMock = vi.fn(async () => fakeRes({ body: '[]' }))
    vi.stubGlobal('fetch', fetchMock)

    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    await daemonCliGet(primaryScope(), 'projects/list')
    expect(lastFetchUrl(fetchMock)).toContain('http://127.0.0.1:47800/cli/projects/list')
    expect(lastFetchUrl(fetchMock)).toContain('token=local-tok')

    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    await daemonCliGet(primaryScope(), 'projects/list')
    expect(lastFetchUrl(fetchMock)).toContain('https://rosson.k2.dev/cli/projects/list')
    expect(lastFetchUrl(fetchMock)).toContain('token=remote-tok')
  })

  it('daemonCliGetText returns the RAW body (no JSON parse)', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    // A JSON-array STRING that must reach the caller verbatim (timer export).
    vi.stubGlobal('fetch', vi.fn(async () => fakeRes({ body: '[1,2,3]' })))
    const out = await daemonCliGetText(primaryScope(), 'timer/entries-export', { format: 'json' })
    expect(out).toBe('[1,2,3]')
  })
})

describe('daemonCliPost — body in body, token in query', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  it('POSTs JSON body with Content-Type and ?token= (params NOT in URL)', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => fakeRes({ body: JSON.stringify({ delivered: true }) }))
    vi.stubGlobal('fetch', fetchMock)

    const out = await daemonCliPost(primaryScope(), 'workspace/msg', { workspace: 'k2', body: 'hi' })
    expect(out).toEqual({ delivered: true })

    const [url, opts] = fetchMock.mock.calls[0] as [string, RequestInit]
    // Token rides in the query; the message body does NOT (out of URL logs).
    expect(url).toBe('http://127.0.0.1:47800/cli/workspace/msg?token=local-tok')
    expect(opts.method).toBe('POST')
    expect(opts.headers).toMatchObject({ 'Content-Type': 'application/json' })
    expect(JSON.parse(opts.body as string)).toEqual({ workspace: 'k2', body: 'hi' })
  })

  it('a Garden data refusal keeps its own code through the widget store (resync, not failed)', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const body = JSON.stringify({ error: { code: 'resync', hint: 'your cursor is older than kept history; list again', reapedRev: 209 } })
    vi.stubGlobal('fetch', vi.fn(async () => fakeRes({ status: 409, body })))
    const err = await daemonCliPost(primaryScope(), 'zen/call', { verb: 'store.changes', args: [{ since: 171 }] }).then(
      () => {
        throw new Error('expected a refusal')
      },
      (e: unknown) => e,
    )
    const e = zenStoreErrorFrom(err)
    expect(e.wire.code).toBe('resync')
    expect(e.daemonCode).toBe('resync')
    expect(e.reapedRev).toBe(209)
    expect(e.wire.message).toBe('your cursor is older than kept history; list again')
  })
})

describe('daemonCliPost — turning a switch on asks the app’s confirm sheet once (0.46.20)', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
    setPresenceHost(null)
  })

  const ask = { code: 'vault_confirm_required', hint: 'needs you present', action: 'agent-access-on', secretId: 'w1:batch:agents_hire,compute' }

  it('the sheet’s token goes with the same write, once', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(fakeRes({ status: 403, body: JSON.stringify({ ok: false, error: ask }) }))
      .mockResolvedValueOnce(fakeRes({ body: JSON.stringify({ ok: true }) }))
    vi.stubGlobal('fetch', fetchMock)
    const host = vi.fn(async () => 'tok_9')
    setPresenceHost(host)
    const body = { workspace: 'w1', toggles: ['agents_hire', 'compute'], value: true }
    expect(await daemonCliPost(primaryScope(), 'agent-access/set', body)).toEqual({ ok: true })
    expect(host).toHaveBeenCalledWith(primaryScope(), { action: 'agent-access-on', secretId: ask.secretId })
    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(JSON.parse((fetchMock.mock.calls[1][1] as RequestInit).body as string)).toEqual({ ...body, confirmToken: 'tok_9' })
    setPresenceHost(null)
  })

  it('cancelled: nothing more is sent and the refusal stands', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async () => fakeRes({ status: 403, body: JSON.stringify({ ok: false, error: ask }) }))
    vi.stubGlobal('fetch', fetchMock)
    setPresenceHost(async () => null)
    const err = await daemonCliPost(primaryScope(), 'agent-access/set', { workspace: 'w1', toggle: 'agents_hire', value: true }).then(
      () => {
        throw new Error('expected a refusal')
      },
      (e: unknown) => e,
    )
    expect(httpCodeOf(err)).toBe('vault_confirm_required')
    expect(fetchMock).toHaveBeenCalledTimes(1)
    setPresenceHost(null)
  })
})

describe('daemonCliPostQuery — 0.44.4 state changes go out as POST', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  it('POSTs with the params in the query string and no body', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => fakeRes({ body: '{"success":true}' }))
    vi.stubGlobal('fetch', fetchMock)

    const out = await daemonCliPostQuery(primaryScope(), 'heartbeat/enable', { project: '/w', name: 'hb', enabled: true })
    expect(out).toEqual({ success: true })
    expect(fetchMock).toHaveBeenCalledTimes(1)
    const [url, opts] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(url).toBe('http://127.0.0.1:47800/cli/heartbeat/enable?project=%2Fw&name=hb&enabled=true&token=local-tok')
    expect(opts.method).toBe('POST')
    expect(opts.body).toBeUndefined()
  })

  it('a pre-0.44.4 server’s top-level 405 is replayed once as GET', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async (_url: string, init?: RequestInit) =>
      init?.method === 'POST'
        ? fakeRes({ status: 405, body: '{"error":"method not allowed for this route"}' })
        : fakeRes({ body: '{"success":true}' }),
    )
    vi.stubGlobal('fetch', fetchMock)

    const out = await daemonCliPostQuery(primaryScope(), 'dns-manage', { project: '/w', enable: 1 })
    expect(out).toEqual({ success: true })
    expect(fetchMock.mock.calls.map((c) => (c[1] as RequestInit).method)).toEqual(['POST', 'GET'])
    expect(fetchMock.mock.calls[1][0]).toBe(fetchMock.mock.calls[0][0])
  })

  it('any other 405 (a 0.44.4 server) is NOT replayed as GET', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async () => fakeRes({ status: 405, body: '{"error":"POST required"}' }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliPostQuery(primaryScope(), 'terminal/write', { id: 'x', message: 'y' })).rejects.toThrow('POST required')
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('isPreFourFourFourMethod405 matches only the old top-level guard', () => {
    expect(isPreFourFourFourMethod405(405, '{"error":"method not allowed for this route"}')).toBe(true)
    expect(isPreFourFourFourMethod405(405, '{"error":"POST required"}')).toBe(false)
    expect(isPreFourFourFourMethod405(403, '{"error":"method not allowed for this route"}')).toBe(false)
  })
})

describe('remote auth failures — session revival / expiry through daemon-cli', () => {
  beforeEach(() => {
    mem.clear()
    fakeKeychain.clear()
    __resetConnectHostStoreForTests()
    __resetRemoteSessionForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  /** Mirror the REAL getDaemonWs remote behavior: derive creds from the
   *  store at call time, so a revival-committed token reaches the replay. */
  function credsFollowStore(): void {
    getDaemonWsMock.mockImplementation(async () => {
      const active = useConnectHostStore.getState().activeHost
      if (active === 'local') return LOCAL_CREDS
      return { port: active.port, token: active.token, host: active.hostname, secure: active.secure }
    })
  }

  it('401 from the active REMOTE host with NO remembered password drops its token + raises sign-in', async () => {
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    // Every fetch 401s — the request itself AND the revival's whoami probe,
    // so the session is confirmed dead; with no keychain password the
    // revival expires it (classic path).
    vi.stubGlobal('fetch', vi.fn(async () => fakeRes({ status: 401, body: JSON.stringify({ error: 'session expired' }) })))

    // The call still rejects with the daemon's message...
    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow('session expired')

    // ...and the session was expired: token cleared, sign-in pending.
    const active = useConnectHostStore.getState().activeHost
    expect(active).not.toBe('local')
    expect((active as ConnectHost).token).toBe('')
    expect(useConnectHostStore.getState().pendingSignIn?.id).toBe('r1')
  })

  it('401 while LOCAL is active does NOT raise a remote sign-in', async () => {
    // active stays 'local' (the default after reset)
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async () => fakeRes({ status: 401, body: JSON.stringify({ error: 'nope' }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow('nope')
    expect(useConnectHostStore.getState().activeHost).toBe('local')
    expect(useConnectHostStore.getState().pendingSignIn).toBeNull()
    expect(fetchMock).toHaveBeenCalledTimes(1) // no probe, no replay
  })

  it("the stale-session 403 ('Invalid or missing auth token') silently re-logs-in and REPLAYS the request", async () => {
    // The owner's bug: a remote restart wipes connect-sessions; every /cli/*
    // then 403s with the token-gate body (NOT 401). With a remembered
    // password the call must self-heal: whoami-confirm → re-login → replay
    // with the fresh token — no sign-in overlay, no error surfaced.
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    credsFollowStore()
    fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:r1`, 'hunter2')

    const staleBody = JSON.stringify({ error: 'Invalid or missing auth token' })
    const fetchMock = vi.fn(async (url: string) => {
      if (url.includes('/cli/auth/whoami')) return fakeRes({ status: 403, body: staleBody })
      if (url.includes('/cli/auth/login')) {
        return {
          ...fakeRes({ status: 200, body: '' }),
          json: async () => ({ token: 'fresh-tok', username: 'rosson', expiresAt: 'x' }),
        } as unknown as Response
      }
      // The data route: stale token → 403; fresh token → 200.
      if (url.includes('token=fresh-tok')) return fakeRes({ body: JSON.stringify({ ok: 1 }) })
      return fakeRes({ status: 403, body: staleBody })
    })
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).resolves.toEqual({ ok: 1 })

    // The replay carried the REVIVED token, and no sign-in was raised.
    const dataCalls = fetchMock.mock.calls
      .map(([u]) => u as string)
      .filter((u) => u.includes('projects/list'))
    expect(dataCalls.length).toBe(2)
    expect(dataCalls[0]).toContain('token=remote-tok')
    expect(dataCalls[1]).toContain('token=fresh-tok')
    expect(useConnectHostStore.getState().pendingSignIn).toBeNull()
    expect((useConnectHostStore.getState().activeHost as ConnectHost).token).toBe('fresh-tok')
  })

  it('a 403 whose body is NOT the token gate (role denial etc.) is surfaced without probing', async () => {
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    const fetchMock = vi.fn(async () => fakeRes({ status: 403, body: JSON.stringify({ error: 'peer not allowed' }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow('peer not allowed')
    expect(fetchMock).toHaveBeenCalledTimes(1) // no whoami, no replay
    expect((useConnectHostStore.getState().activeHost as ConnectHost).token).toBe('remote-tok')
  })

  it('a refusal carries its HTTP status and code, so callers branch on them, not on the text (Usage v2 B25)', async () => {
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    const body = JSON.stringify({ error: 'Usage is visible to the server Owner and Admins', code: 'admin_only' })
    vi.stubGlobal('fetch', vi.fn(async () => fakeRes({ status: 403, body })))

    const err = await daemonCliGet(primaryScope(), 'usage/tokens').then(
      () => {
        throw new Error('expected a refusal')
      },
      (e: unknown) => e,
    )
    expect(err).toBeInstanceOf(DaemonHttpError)
    expect(err).toBeInstanceOf(Error)
    expect((err as Error).message).toBe('Usage is visible to the server Owner and Admins')
    expect(httpStatusOf(err)).toBe(403)
    expect(httpCodeOf(err)).toBe('admin_only')
  })
})

describe('withConnRetry — connection-level failures retry (shared withRemoteRetry backoff)', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  it('a "Load failed" fetch error invalidates creds and retries → success', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new Error('Load failed')) // WKWebView ECONNREFUSED shape
      .mockResolvedValueOnce(fakeRes({ body: JSON.stringify({ ok: 2 }) }))
    vi.stubGlobal('fetch', fetchMock)

    const out = await daemonCliGet(primaryScope(), 'projects/list')
    expect(out).toEqual({ ok: 2 })
    expect(fetchMock).toHaveBeenCalledTimes(2)
    // Creds were invalidated before the retry so the second attempt re-reads
    // the daemon's (possibly rotated) port/token.
    expect(invalidateDaemonWsMock).toHaveBeenCalledTimes(1)
  })

  it('a connection error that fails every attempt rejects after the connected one-shot', async () => {
    // Connected `/cli/*` uses delaysMs [0] → 1 initial try + 1 eviction retry.
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn().mockRejectedValue(new Error('Failed to fetch'))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow('Failed to fetch')
    expect(fetchMock).toHaveBeenCalledTimes(2)
    // invalidateDaemonWs fired before the delay-0 retry.
    expect(invalidateDaemonWsMock).toHaveBeenCalledTimes(1)
  })

  it('exhausted REMOTE connection failure reports evidence (probe-first); LOCAL does not', async () => {
    const probe = vi.spyOn(connectionGateProbe, 'reportRemoteFailure').mockImplementation(() => {})
    try {
      const host = makeRemoteHost()
      useConnectHostStore.getState().addHost(host)
      useConnectHostStore.getState().selectHost(host)
      getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
      const remoteFetch = vi.fn().mockRejectedValue(new Error('Load failed'))
      vi.stubGlobal('fetch', remoteFetch)
      await expect(daemonCliGet(primaryScope(), 'terminal/send-message')).rejects.toThrow('Load failed')
      expect(remoteFetch).toHaveBeenCalledTimes(2)
      expect(probe).toHaveBeenCalledTimes(1)

      probe.mockClear()
      __resetConnectHostStoreForTests()
      getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
      const localFetch = vi.fn().mockRejectedValue(new Error('Load failed'))
      vi.stubGlobal('fetch', localFetch)
      await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow('Load failed')
      expect(localFetch).toHaveBeenCalledTimes(2)
      expect(probe).not.toHaveBeenCalled()
    } finally {
      probe.mockRestore()
    }
  })

  it('remote ACAO TypeError is 1 fetch then probe once', async () => {
    const probe = vi.spyOn(connectionGateProbe, 'reportRemoteFailure').mockImplementation(() => {})
    try {
      const host = makeRemoteHost()
      useConnectHostStore.getState().addHost(host)
      useConnectHostStore.getState().selectHost(host)
      getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
      const fetchMock = vi.fn().mockRejectedValue(
        new TypeError(
          'Origin tauri://localhost is not allowed by Access-Control-Allow-Origin. Status code: 404',
        ),
      )
      vi.stubGlobal('fetch', fetchMock)

      await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow(/access-control-allow-origin/i)
      expect(fetchMock).toHaveBeenCalledTimes(1)
      expect(invalidateDaemonWsMock).not.toHaveBeenCalled()
      expect(probe).toHaveBeenCalledTimes(1)
    } finally {
      probe.mockRestore()
    }
  })

  it('an APP-level non-2xx is NOT retried — it surfaces the daemon error verbatim', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    const fetchMock = vi.fn(async () => fakeRes({ status: 400, body: JSON.stringify({ error: 'bad request' }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow('bad request')
    expect(fetchMock).toHaveBeenCalledTimes(1) // no retry
    expect(invalidateDaemonWsMock).not.toHaveBeenCalled()
  })

  it('REMOTE HTTP 400 is not a health probe (Anna 400 is the poll, not cliFetch)', async () => {
    const probe = vi.spyOn(connectionGateProbe, 'reportRemoteFailure').mockImplementation(() => {})
    try {
      const host = makeRemoteHost()
      useConnectHostStore.getState().addHost(host)
      useConnectHostStore.getState().selectHost(host)
      getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
      const fetchMock = vi.fn(async () =>
        fakeRes({ status: 400, body: JSON.stringify({ error: 'bad path' }) }),
      )
      vi.stubGlobal('fetch', fetchMock)

      await expect(daemonCliGet(primaryScope(), 'fs/read-binary', { path: '/var/folders/x/Screenshot.png' })).rejects.toThrow(
        'bad path',
      )
      expect(fetchMock).toHaveBeenCalledTimes(1)
      expect(probe).not.toHaveBeenCalled()
    } finally {
      probe.mockRestore()
    }
  })
})

describe('cliFetch host-key drop — started A, host now B → discarded', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  it('in-flight GET started on local is discarded after selectHost(remote)', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    let resolveFetch: (value: Response) => void = () => {}
    const fetchMock = vi.fn(
      () =>
        new Promise<Response>((resolve) => {
          resolveFetch = resolve
        }),
    )
    vi.stubGlobal('fetch', fetchMock)

    const pending = daemonCliGet(primaryScope(), 'fs/read-binary', {
      path: '/var/folders/zz/abc/T/Screenshot.png',
    })
    await vi.waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1))

    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    resolveFetch(fakeRes({ body: JSON.stringify({ base64: 'abc' }) }))

    await expect(pending).rejects.toBeInstanceOf(HostSwitchedError)
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('does not issue fetch against host B when creds resolve after the switch', async () => {
    let resolveCreds: (value: unknown) => void = () => {}
    getDaemonWsMock.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveCreds = resolve
        }),
    )
    const fetchMock = vi.fn(async () => fakeRes({ body: '{}' }))
    vi.stubGlobal('fetch', fetchMock)

    const pending = daemonCliPost(primaryScope(), 'fs/write-file', { path: '/tmp/x', content: 'hi' })
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    resolveCreds(LOCAL_CREDS)

    await expect(pending).rejects.toBeInstanceOf(HostSwitchedError)
    expect(fetchMock).not.toHaveBeenCalled()
  })
})

// 0.40.48 storm killer — while the ACTIVE remote host is recovering
// (ConnectionGate flipped recovery off 'connected'), every /cli/* call must
// FAIL FAST with RecoveringError instead of issuing a fetch: during the
// wedge incident a dozen retry loops stacked ~11 req/s of guaranteed
// failures through the poisoned pool. Recovery's own traffic (boot-status /
// whoami / login) never rides daemon-cli, so nothing here can starve it.
describe('recovery gate — fail-fast while the active remote is recovering', () => {
  beforeEach(() => {
    mem.clear()
    __resetConnectHostStoreForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  function activateRemote(): void {
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
  }

  it.each([
    [{ kind: 'reconnecting', bootPhase: null } as const],
    [{ kind: 'reconnecting', bootPhase: 'migrating' } as const],
    [{ kind: 'reauthenticating' } as const],
    [{ kind: 'signin-required' } as const],
    [{ kind: 'wedged' } as const],
  ])('active REMOTE in %j → RecoveringError, ZERO network calls', async (recovery) => {
    activateRemote()
    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    useConnectHostStore.getState().setRecovery(recovery)
    const fetchMock = vi.fn(async () => fakeRes({ body: '{}' }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toBeInstanceOf(RecoveringError)
    await expect(daemonCliPost(primaryScope(), 'workspace/msg', { a: 1 })).rejects.toBeInstanceOf(RecoveringError)
    await expect(daemonCliGetText(primaryScope(), 'timer/entries-export')).rejects.toBeInstanceOf(RecoveringError)
    expect(fetchMock).not.toHaveBeenCalled()
    // The fail-fast must NOT be classified as a connection error, so the
    // shared retry never burns its backoff on it (a single throw, no timers).
    expect(invalidateDaemonWsMock).not.toHaveBeenCalled()
  })

  it('recovery returning to connected immediately unblocks traffic (no restart needed)', async () => {
    activateRemote()
    getDaemonWsMock.mockResolvedValue(SECURE_CREDS)
    useConnectHostStore.getState().setRecovery({ kind: 'reconnecting', bootPhase: null })
    const fetchMock = vi.fn(async () => fakeRes({ body: JSON.stringify({ ok: 1 }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toBeInstanceOf(RecoveringError)
    useConnectHostStore.getState().setRecovery({ kind: 'connected' })
    await expect(daemonCliGet(primaryScope(), 'projects/list')).resolves.toEqual({ ok: 1 })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('LOCAL host is NEVER gated — its recovery field is meaningless', async () => {
    // Active stays 'local'; even a weird lingering recovery state (e.g. left
    // over from a host switch race) must not block loopback traffic.
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    useConnectHostStore.getState().setRecovery({ kind: 'reconnecting', bootPhase: null })
    const fetchMock = vi.fn(async () => fakeRes({ body: JSON.stringify({ ok: 3 }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).resolves.toEqual({ ok: 3 })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})

describe('W2 — data-plane 403 password_change_required routes to the rotation step', () => {
  beforeEach(() => {
    mem.clear()
    fakeKeychain.clear()
    __resetConnectHostStoreForTests()
    __resetRemoteSessionForTests()
    getDaemonWsMock.mockReset()
    invalidateDaemonWsMock.mockReset()
  })

  it('active remote: rotation requested with the CURRENT token, no revival probe, no replay; the 403 still surfaces', async () => {
    const host = makeRemoteHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().selectHost(host)
    getDaemonWsMock.mockImplementation(async () => {
      const active = useConnectHostStore.getState().activeHost
      if (active === 'local') return LOCAL_CREDS
      return { port: active.port, token: active.token, host: active.hostname, secure: active.secure }
    })
    const fetchMock = vi.fn(async (_url: string) =>
      fakeRes({ status: 403, body: JSON.stringify({ error: 'password_change_required' }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow(/password_change_required/)

    const s = useConnectHostStore.getState()
    expect(s.signInRotate).toBe(true)
    expect(s.pendingSignIn?.id).toBe('r1')
    expect(s.pendingSignIn?.token).toBe('remote-tok') // kept — the step needs it
    expect((s.activeHost as ConnectHost).token).toBe('remote-tok')
    expect(s.recovery.kind).toBe('signin-required')
    // One data call; no whoami, no login, no replay.
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(fetchMock.mock.calls[0][0]).toContain('projects/list')
  })

  it('local: never a rotation prompt', async () => {
    getDaemonWsMock.mockResolvedValue(LOCAL_CREDS)
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => fakeRes({ status: 403, body: JSON.stringify({ error: 'password_change_required' }) })),
    )
    await expect(daemonCliGet(primaryScope(), 'projects/list')).rejects.toThrow(/password_change_required/)
    expect(useConnectHostStore.getState().signInRotate).toBe(false)
    expect(useConnectHostStore.getState().pendingSignIn).toBeNull()
  })
})

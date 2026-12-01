// Unit tests for the per-host op helpers (Settings → Connections tiles).
// Pure logic only — the fetch wrappers are exercised in the app; here we lock
// the credential resolution + the update-check → display-string mapping + the
// federation badge copy, the bits that must never drift from the daemon shape.

import { describe, it, expect, vi, afterEach } from 'vitest'
import {
  remoteCreds,
  summarizeCheck,
  federationBadgeText,
  hostOpPost,
  hostOpGet,
  hostBootStatus,
  HostOpError,
  type HostCreds,
} from './host-ops'
import type { UpdateCheckResult } from '@/components/Settings/sections/update-host'

/** A minimal Response stand-in covering exactly what host-ops `parse` reads. */
function fakeRes({ status = 200, body = '' }: { status?: number; body?: string } = {}): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => body,
  } as unknown as Response
}

const CREDS: HostCreds = { base: 'https://rosson.k2.dev', token: 'tok' }

describe('remoteCreds — per-host base/token resolution', () => {
  it('builds an https base and omits port 443 for a secure host', () => {
    expect(
      remoteCreds({ hostname: 'rosson.k2.dev', port: 443, secure: true, token: 'tok' }),
    ).toEqual({ base: 'https://rosson.k2.dev', token: 'tok' })
  })

  it('keeps a non-443 port even when secure', () => {
    expect(
      remoteCreds({ hostname: 'rosson.k2.dev', port: 8443, secure: true, token: 'tok' }),
    ).toEqual({ base: 'https://rosson.k2.dev:8443', token: 'tok' })
  })

  it('uses http + explicit port for a plain LAN host', () => {
    expect(
      remoteCreds({ hostname: '192.168.1.5', port: 4622, secure: false, token: 't2' }),
    ).toEqual({ base: 'http://192.168.1.5:4622', token: 't2' })
  })

  it('yields an empty token (signed out) when the host has none', () => {
    expect(
      remoteCreds({ hostname: 'h', port: 443, secure: true, token: '' }).token,
    ).toBe('')
  })
})

describe('summarizeCheck — update-check response → display', () => {
  const base: UpdateCheckResult = { current: '0.40.10', latest: '0.40.10', available: false }

  it('reports up-to-date with the current version', () => {
    const s = summarizeCheck('Hetzner box', base)
    expect(s.kind).toBe('up-to-date')
    expect(s.text).toContain('Hetzner box')
    expect(s.text).toContain('v0.40.10')
  })

  // 0.46.20: a newer version of another product is no update; the daemon's
  // line is shown with "up to date".
  it('shows the other-product line and never offers it', () => {
    const line = '0.47.0 is a different product (K5), not a K2 update: K2 installs only K2 updates. Use Upgrade to K5 instead.'
    const s = summarizeCheck('z3', { current: '0.46.20', latest: '0.47.0', available: false, otherProduct: line })
    expect(s.kind).toBe('up-to-date')
    expect(s.text).toBe(`z3 is up to date (v0.46.20). ${line}`)
  })

  it('reports an available update with the version delta + latest', () => {
    const s = summarizeCheck('Hetzner box', {
      current: '0.40.10',
      latest: '0.40.12',
      available: true,
    })
    expect(s.kind).toBe('available')
    if (s.kind === 'available') {
      expect(s.latest).toBe('0.40.12')
      expect(s.text).toContain('0.40.10')
      expect(s.text).toContain('0.40.12')
    }
  })

  // z3.k2.dev, 2026-11-05: "z3 is up to date (vundefined)".
  it('a reply that is not an update check throws a named error, never "vundefined"', () => {
    for (const body of ['<!doctype html><title>Sign in</title>', { ok: true }, undefined, { latest: '0.46.8', available: false }]) {
      let caught: unknown = null
      try {
        summarizeCheck('z3', body)
      } catch (e) {
        caught = e
      }
      if (!(caught instanceof Error)) throw new Error(`summarizeCheck accepted ${JSON.stringify(body)}`)
      expect(caught.name).toBe('UpdateReplyError')
      expect(caught.message).toContain('Unexpected reply from z3 to the update check')
      expect(caught.message).not.toContain('vundefined')
    }
  })

  it('reports newer-no-artifact distinctly from up-to-date', () => {
    const s = summarizeCheck('Hetzner box', {
      current: '0.40.10',
      latest: '0.40.12',
      available: false,
      newerNoArtifact: true,
      platform: 'linux-aarch64',
    })
    expect(s.kind).toBe('newer-no-artifact')
    expect(s.text).toContain('linux-aarch64')
    expect(s.text.toLowerCase()).not.toContain('up to date')
  })
})

describe('federationBadgeText', () => {
  it('maps each state to its label', () => {
    expect(federationBadgeText('loading')).toBe('Federation …')
    expect(federationBadgeText('on')).toBe('Federation on')
    expect(federationBadgeText('off')).toBe('Federation off')
    expect(federationBadgeText('unknown')).toBe('Federation —')
  })
})

// The tile fix: a remote restart/update leaves a DEAD pooled WKWebView socket
// so the next fetch throws at the network layer. withRemoteRetry must retry
// (the throw evicts the socket; the retry opens a fresh one), but must NOT
// retry an authoritative non-2xx (401 stale token / 403 not-owner).
describe('hostOpPost / hostOpGet — survive a remote restart (retry-on-network-error)', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it('hostOpPost: a connection error then a 200 RESOLVES (retry happened)', async () => {
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new Error('Load failed')) // dead pooled socket
      .mockResolvedValueOnce(fakeRes({ body: JSON.stringify({ ok: true }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostOpPost(CREDS, 'daemon/restart')).resolves.toEqual({ ok: true })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('hostOpGet: a connection error then a 200 RESOLVES (retry happened)', async () => {
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new Error('Failed to fetch'))
      .mockResolvedValueOnce(fakeRes({ body: JSON.stringify({ federationEnabled: true }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostOpGet(CREDS, 'settings/get')).resolves.toEqual({ federationEnabled: true })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('hostOpPost: a 401 is NOT retried — surfaces immediately (single fetch)', async () => {
    const fetchMock = vi.fn(async () =>
      fakeRes({ status: 401, body: JSON.stringify({ error: 'session expired' }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostOpPost(CREDS, 'daemon/restart')).rejects.toThrow('session expired')
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('hostOpPost: defaults body to {} so check/start stay empty-body', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      fakeRes({ body: JSON.stringify({ ok: true }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await hostOpPost(CREDS, 'daemon/update/start', 30000)
    const init = fetchMock.mock.calls[0][1] as RequestInit | undefined
    expect(init?.body).toBe(JSON.stringify({}))
  })

  it('hostOpPost: apply carries { job_id } in the JSON body (Shape B)', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      fakeRes({ body: JSON.stringify({ ok: true }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await hostOpPost(CREDS, 'daemon/update/apply', 30000, { job_id: 'job-1' })
    const call = fetchMock.mock.calls[0] as [string, RequestInit | undefined]
    const init = call[1]
    expect(init?.method).toBe('POST')
    const body = JSON.parse(String(init?.body)) as Record<string, unknown>
    expect(body).toEqual({ job_id: 'job-1' })
    expect(body).not.toHaveProperty('jobId')
    expect(call[0]).toContain('/cli/daemon/update/apply')
    expect(call[0]).toContain('token=tok')
  })

  it('hostOpGet: a 500 app error is NOT retried (single fetch)', async () => {
    const fetchMock = vi.fn(async () =>
      fakeRes({ status: 500, body: JSON.stringify({ error: 'boom' }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostOpGet(CREDS, 'settings/get')).rejects.toThrow('boom')
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  // Every host-op route answers JSON. A 2xx that isn't (an HTML page in
  // front of the daemon) used to come back as a bare string.
  it('a 2xx body that is not JSON throws HostOpError naming the route and the reply', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => fakeRes({ body: '<!doctype html><title>Sign in</title>' })))
    const err = await hostOpPost(CREDS, 'daemon/update/check', 15000).then(
      (v) => {
        throw new Error(`resolved ${JSON.stringify(v)}`)
      },
      (e: unknown) => e,
    )
    if (!(err instanceof HostOpError)) throw new Error(`threw ${String(err)}`)
    expect(err.status).toBe(200)
    expect(err.message).toBe(
      'Unexpected reply to daemon/update/check (HTTP 200, not JSON): "<!doctype html><title>Sign in</title>"',
    )
  })

  it('a non-2xx throws HostOpError with the status and the daemon message (P23)', async () => {
    for (const [status, body, message] of [
      [401, JSON.stringify({ error: 'session expired' }), 'session expired'],
      [403, JSON.stringify({ error: 'role_required' }), 'role_required'],
      [502, '', 'daemon 502'],
    ] as const) {
      vi.stubGlobal('fetch', vi.fn(async () => fakeRes({ status, body })))
      const err = await hostOpGet(CREDS, 'projects/list').then(
        () => {
          throw new Error(`a ${status} resolved`)
        },
        (e: unknown) => e,
      )
      if (!(err instanceof HostOpError)) throw new Error(`a ${status} threw ${String(err)}`)
      expect(err).toBeInstanceOf(Error)
      expect(err.status).toBe(status)
      expect(err.message).toBe(message)
      expect(err.name).toBe('HostOpError')
    }
  })
})

// The state-aware reconnect: after a restart/update the tile polls the host's
// `/boot-status` (a TOP-LEVEL route) until phase === 'ready'. A
// still-restarting host throws at the network layer → hostBootStatus must
// resolve to null ("keep waiting"), never a hard failure; once it answers the
// parsed JSON (incl. version) flows back so the tile can refresh.
// PRD boot-status-ghost (0.46.3): the host's own token rides `?token=` so a
// host that hides its details from strangers still tells US its version.
describe('hostBootStatus — readiness handshake (top-level, host token when signed in)', () => {
  afterEach(() => {
    vi.unstubAllGlobals()
  })

  it("hits <base>/boot-status (NOT /cli) with the host's own token and returns the parsed phase + version", async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      fakeRes({ body: JSON.stringify({ view: 'full', phase: 'ready', version: '0.40.12', protocol: 3 }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostBootStatus(CREDS)).resolves.toEqual({
      view: 'full',
      phase: 'ready',
      version: '0.40.12',
      protocol: 3,
    })
    expect(fetchMock).toHaveBeenCalledTimes(1)
    const url = fetchMock.mock.calls[0][0] as string
    expect(url).toBe(`https://rosson.k2.dev/boot-status?token=${CREDS.token}`)
    expect(url).not.toContain('/cli/')
  })

  it('a signed-out host (empty token) is polled exactly as before: no token', async () => {
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) =>
      fakeRes({ body: JSON.stringify({ view: 'public', phase: 'ready', protocol: 1, protocolMin: 1, instanceId: 'a' }) }),
    )
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostBootStatus({ ...CREDS, token: '' })).resolves.toEqual({
      view: 'public',
      phase: 'ready',
      protocol: 1,
      protocolMin: 1,
      instanceId: 'a',
    })
    expect(fetchMock.mock.calls[0][0]).toBe('https://rosson.k2.dev/boot-status')
  })

  it('a ≤0.46.2 daemon 403s a must-change-password session: retry once without the token', async () => {
    const fetchMock = vi
      .fn()
      .mockResolvedValueOnce(fakeRes({ status: 403, body: JSON.stringify({ error: 'password_change_required' }) }))
      .mockResolvedValueOnce(fakeRes({ body: JSON.stringify({ phase: 'ready', version: '0.46.2', protocol: 1 }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostBootStatus(CREDS)).resolves.toEqual({ phase: 'ready', version: '0.46.2', protocol: 1 })
    expect(fetchMock.mock.calls.map((c) => c[0])).toEqual([
      `https://rosson.k2.dev/boot-status?token=${CREDS.token}`,
      'https://rosson.k2.dev/boot-status',
    ])
  })

  it('a still-restarting connection error resolves to null (keep waiting, not a failure)', async () => {
    const fetchMock = vi.fn(async () => {
      throw new Error('Load failed') // dead pooled socket / host still down
    })
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostBootStatus(CREDS)).resolves.toBeNull()
  })

  it('a connection error THEN a ready 200 resolves ready (the retry evicted the dead socket)', async () => {
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new Error('Load failed'))
      .mockResolvedValueOnce(fakeRes({ body: JSON.stringify({ phase: 'ready' }) }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(hostBootStatus(CREDS)).resolves.toEqual({ phase: 'ready' })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })
})

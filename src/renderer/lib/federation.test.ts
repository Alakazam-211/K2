// GAP #3 — owner-driven cross-server auto-pair + add-remote-connection.
//
// These lock the WIRE behaviour of the renderer half: which daemon each call
// targets (active "local" vs a saved remote host), the auto-pair SEQUENCE
// (mutual trust, SAS read back programmatically), the subdomain each side
// gets pinned with (so the daemon send-gate's reconstructed
// `<agent>::<subdomain>.k2.dev` matches the recorded `<agent>::<host>`),
// idempotency (skip when already mutually trusted), and fail-loud on an
// unknown/signed-out remote host.

import { describe, it, expect, beforeEach, vi } from 'vitest'

// Active ("local") daemon = a fixed loopback base + owner token.
const LOCAL_BASE = 'http://127.0.0.1:9000'
const LOCAL_TOKEN = 'LOCALTOK'
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({
    port: 9000,
    token: LOCAL_TOKEN,
    host: '127.0.0.1',
    secure: false,
  })),
  daemonHttpBase: vi.fn(() => LOCAL_BASE),
}))

// The owner confirms pairing codes (plain-http remotes prompt; 0.45.2).
// Tests that check the prompt itself pass their own `confirmCode`.
const dialogPrompts: Array<{ title: string; message: string }> = []
vi.mock('@/stores/confirm-dialog', () => ({
  useConfirmDialogStore: {
    getState: () => ({
      confirm: async (opts: { title: string; message: string }) => {
        dialogPrompts.push(opts)
        return true
      },
    }),
  },
}))

// Saved remote address book — `rpm.k2.dev` is signed in (has a token).
let hosts: Array<Record<string, unknown>> = []
vi.mock('@/stores/connect-host', () => ({
  useConnectHostStore: { getState: () => ({ hosts }) },
}))

import {
  parseAgentAtHost,
  autoPairWithHost,
  addRemoteConnection,
  removeRemoteConnection,
  listRemoteConnections,
  getPubkey,
  peerMatchesHostname,
  federatedHostFromSubdomain,
  federatedPeerHost,
  sortPeersForPicker,
  sortRosterForPicker,
  emptyRosterNote,
  pairedCurrent,
  repairStepsForPeer,
  type FederationPeer,
  type RosterAgent,
} from '@/lib/federation'

const REMOTE_BASE = 'https://rpm.k2.dev' // secure + port 443 → no :port

function signedInRemote() {
  return [
    {
      id: 'h1',
      label: 'RPM',
      hostname: 'rpm.k2.dev',
      port: 443,
      secure: true,
      token: 'REMOTETOK',
      remember: true,
      lastConnectedAt: null,
    },
  ]
}

interface Recorded {
  url: string
  method: string
  body: unknown
}

/** Default peer roster the LOCAL `federation/peer-roster` seam returns: one
 *  workspace exposes agent `ai` (workspace UUID `WS-AI`). */
const DEFAULT_ROSTER_AGENTS = [
  { workspace_id: 'WS-AI', workspace_name: 'ai', agent: 'ai', address: 'WS-AI::ai' },
]
/** Default REMOTE `projects/list`: maps the `ai` workspace UUID → fs path. */
const DEFAULT_REMOTE_PROJECTS = [{ id: 'WS-AI', name: 'ai', path: '/srv/ai' }]

/** Install a fetch stub that answers each daemon route. `peers` controls the
 *  idempotency state per base. Records every call for assertion. */
function installFetch(opts: {
  localPeers?: unknown[]
  remotePeers?: unknown[]
  /** LOCAL pubkey subdomain (default `mybox`; `''` disables the reverse row). */
  localSubdomain?: string
  /** LOCAL pubkey advertised LAN URL (pair-back `baseUrl`). */
  localBaseUrl?: string
  /** Agents the LOCAL `federation/peer-roster` reports (default the `ai` ws). */
  rosterAgents?: unknown[]
  /** Rows the REMOTE `projects/list` returns (default UUID→`/srv/ai`). */
  remoteProjects?: unknown[]
  /** Make the REMOTE `projects/list` fail with a 500 (reverse soft-fails). */
  failRemoteProjects?: boolean
  /** The REMOTE is a 0.45.1 server: it has no pairing-v2 routes (404). */
  remoteTooOld?: boolean
  /** The code the REMOTE computes at `pair/v2/verify` (default matches). */
  remoteSas?: string
  /** The REMOTE's confirm answers 200 but leaves its row as it was (a
   *  half-finished re-pair). */
  remoteConfirmNoop?: boolean
}): Recorded[] {
  const recorded: Recorded[] = []
  // The peer lists change on a confirm, like a real daemon's store.
  const peers = {
    local: [...((opts.localPeers ?? []) as Array<Record<string, unknown>>)],
    remote: [...((opts.remotePeers ?? []) as Array<Record<string, unknown>>)],
  }
  const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
    const u = new URL(url)
    const isLocal = u.host === '127.0.0.1:9000'
    const method = init?.method ?? 'GET'
    const body = init?.body ? JSON.parse(String(init.body)) : undefined
    recorded.push({ url, method, body })

    const ok = (data: unknown) => ({
      ok: true,
      status: 200,
      text: async () => JSON.stringify(data),
    })

    const path = u.pathname
    if (path === '/cli/federation/pubkey') {
      return ok(
        isLocal
          ? {
              public_key_pem: 'LOCALPEM',
              fingerprint: 'LOCALFP',
              subdomain: opts.localSubdomain ?? 'mybox',
              base_url: opts.localBaseUrl ?? '',
            }
          : {
              public_key_pem: 'REMOTEPEM',
              fingerprint: 'REMOTEFP',
              subdomain: u.hostname.endsWith('.k2.dev') ? 'rpm' : '',
            },
      )
    }
    if (path === '/cli/federation/peers') {
      return ok({ peers: isLocal ? peers.local : peers.remote })
    }
    if (path === '/cli/federation/pair/request') {
      const pair = (body ?? {}) as Record<string, unknown>
      const sub = typeof pair.subdomain === 'string' ? pair.subdomain.trim() : ''
      const url = String(pair.baseUrl || pair.base_url || pair.url || '').trim()
      if (!sub && !url) {
        return {
          ok: false,
          status: 400,
          text: async () => JSON.stringify({ error: 'empty url and subdomain' }),
        }
      }
      return ok({ fingerprint: 'PFP', sas: '424242' })
    }
    if (path === '/cli/federation/pair/v2/init') {
      const b = (body ?? {}) as Record<string, string>
      return ok({
        offer: {
          v: 2,
          session: 'S1',
          fingerprint: 'LOCALFP',
          public_key_pem: 'LOCALPEM',
          commitment: 'C'.repeat(64),
          subdomain: b.subdomain ?? '',
          base_url: b.baseUrl ?? '',
        },
      })
    }
    if (path === '/cli/federation/pair/v2/respond') {
      if (opts.remoteTooOld) return { ok: false, status: 404, text: async () => '{"error":"not found"}' }
      return ok({
        answer: { v: 2, session: 'S1', fingerprint: 'REMOTEFP', public_key_pem: 'REMOTEPEM', nonce: 'B'.repeat(64) },
      })
    }
    if (path === '/cli/federation/pair/v2/reveal') {
      return ok({
        reveal: { v: 2, session: 'S1', fingerprint: 'LOCALFP', nonce: 'A'.repeat(64) },
        sas: '424242',
        peer_fingerprint: 'REMOTEFP',
      })
    }
    if (path === '/cli/federation/pair/v2/verify') {
      return ok({ sas: opts.remoteSas ?? '424242', peer_fingerprint: 'LOCALFP' })
    }
    if (path === '/cli/federation/pair/confirm') {
      const fp = String((body as Record<string, unknown>)?.fingerprint ?? '')
      if (!(opts.remoteConfirmNoop && !isLocal)) {
        const list = isLocal ? peers.local : peers.remote
        const row = list.find((p) => p.fingerprint === fp)
        if (row) Object.assign(row, { trust: 'trusted', pairing_version: 2 })
        else list.push({ fingerprint: fp, trust: 'trusted', pairing_version: 2 })
      }
      return ok({ ok: true })
    }
    // Reverse-row resolution: roster comes from the LOCAL seam, paths from REMOTE.
    if (path === '/cli/federation/peer-roster') {
      return ok({ peer: 'REMOTEFP', roster: { agents: opts.rosterAgents ?? DEFAULT_ROSTER_AGENTS } })
    }
    if (path === '/cli/projects/list') {
      if (opts.failRemoteProjects && !isLocal) {
        return { ok: false, status: 500, text: async () => '{"error":"boom"}' }
      }
      return ok(opts.remoteProjects ?? DEFAULT_REMOTE_PROJECTS)
    }
    if (path === '/cli/connections') {
      return ok({ success: true })
    }
    return { ok: false, status: 404, text: async () => '{"error":"not found"}' }
  })
  vi.stubGlobal('fetch', fetchMock)
  return recorded
}

describe('parseAgentAtHost', () => {
  it('splits a valid agent@host on the last @', () => {
    expect(parseAgentAtHost('ai@rpm.k2.dev')).toEqual({ agent: 'ai', host: 'rpm.k2.dev' })
    expect(parseAgentAtHost('a@b@host.example')).toEqual({ agent: 'a@b', host: 'host.example' })
  })
  it('splits a valid agent::host user form', () => {
    expect(parseAgentAtHost('ai::rpm.k2.dev')).toEqual({ agent: 'ai', host: 'rpm.k2.dev' })
    expect(parseAgentAtHost('bob::127.0.0.1:1')).toEqual({ agent: 'bob', host: '127.0.0.1:1' })
    expect(parseAgentAtHost('ai::192.168.1.50:38471')).toEqual({
      agent: 'ai',
      host: '192.168.1.50:38471',
    })
    expect(parseAgentAtHost('ai::box.ts.net')).toEqual({ agent: 'ai', host: 'box.ts.net' })
  })
  it('rejects non-addresses and wire form', () => {
    expect(parseAgentAtHost('local-workspace')).toBeNull()
    expect(parseAgentAtHost('@host')).toBeNull()
    expect(parseAgentAtHost('agent@')).toBeNull()
    expect(parseAgentAtHost('   ')).toBeNull()
    expect(parseAgentAtHost('agent::localname')).toBeNull()
    expect(parseAgentAtHost('fp::ws-uuid::agent')).toBeNull()
  })
})

describe('peerMatchesHostname', () => {
  const peer = (partial: Partial<FederationPeer>): FederationPeer => ({
    fingerprint: 'abc',
    label: '',
    subdomain: '',
    trust: 'trusted',
    capabilities: [],
    ...partial,
  })

  it('matches subdomain.k2.dev and bare subdomain', () => {
    const p = peer({ subdomain: 'rpm' })
    expect(peerMatchesHostname(p, 'rpm.k2.dev')).toBe(true)
    expect(peerMatchesHostname(p, 'rpm')).toBe(true)
    expect(peerMatchesHostname(p, 'RPM.K2.DEV')).toBe(true)
  })

  it('ignores unrelated hosts', () => {
    const p = peer({ subdomain: 'rpm' })
    expect(peerMatchesHostname(p, 'other.k2.dev')).toBe(false)
    expect(peerMatchesHostname(p, '')).toBe(false)
  })

  it('matches label when subdomain is empty', () => {
    const p = peer({ label: 'my-box.example.com', subdomain: '' })
    expect(peerMatchesHostname(p, 'my-box.example.com')).toBe(true)
  })

  it('matches LAN host:port and base_url without appending .k2.dev', () => {
    const p = peer({
      subdomain: '192.168.1.50:38471',
      base_url: 'http://192.168.1.50:38471',
    })
    expect(peerMatchesHostname(p, '192.168.1.50:38471')).toBe(true)
    expect(peerMatchesHostname(p, '192.168.1.50')).toBe(true)
    expect(peerMatchesHostname(p, 'http://192.168.1.50:38471')).toBe(true)
    expect(peerMatchesHostname(p, '192.168.1.51')).toBe(false)
    expect(JSON.stringify(p)).not.toMatch(/k2\.dev/)
  })
})

describe('federatedHostFromSubdomain / federatedPeerHost', () => {
  it('suffixes Connect labels only — never LAN IP:port.k2.dev', () => {
    expect(federatedHostFromSubdomain('rosita')).toBe('rosita.k2.dev')
    expect(federatedHostFromSubdomain('rpm.k2.dev')).toBe('rpm.k2.dev')
    expect(federatedHostFromSubdomain('192.168.1.50:38471')).toBe('192.168.1.50:38471')
    expect(federatedHostFromSubdomain('10.2.40.28:38471.k2.dev')).toBe('10.2.40.28:38471')
    expect(federatedHostFromSubdomain('box.ts.net')).toBe('box.ts.net')
    expect(federatedHostFromSubdomain('')).toBe('')
  })

  it('prefers peer base_url host:port over subdomain.k2.dev', () => {
    expect(
      federatedPeerHost({
        subdomain: '192.168.1.50:38471',
        base_url: 'http://192.168.1.50:38471',
      }),
    ).toBe('192.168.1.50:38471')
    expect(federatedPeerHost({ subdomain: 'rpm', base_url: '' })).toBe('rpm.k2.dev')
    expect(
      federatedPeerHost({ subdomain: 'rpm', base_url: 'https://rpm.k2.dev' }),
    ).toBe('rpm.k2.dev')
  })

  it("takes the daemon's host for a bare-label peer, whatever this build's zone", () => {
    // The daemon says which zone a bare label is in (k2.dev on a K5 box that
    // kept its k2.dev names, while a K5 build's own zone is k5.dev); the
    // client never builds it. Here the other way round: the daemon's wins.
    expect(federatedPeerHost({ subdomain: 'rosita', base_url: '', host: 'rosita.k5.dev' })).toBe('rosita.k5.dev')
    // An older daemon sends no host: as before.
    expect(federatedPeerHost({ subdomain: 'rosita', base_url: '' })).toBe('rosita.k2.dev')
    // A full name or a base URL is the client's own, as before.
    expect(federatedPeerHost({ subdomain: 'zoe.k5.dev', base_url: '', host: 'other.k2.dev' })).toBe('zoe.k5.dev')
    expect(
      federatedPeerHost({ subdomain: 'rosita', base_url: 'http://192.168.1.50:38471', host: 'rosita.k2.dev' }),
    ).toBe('192.168.1.50:38471')
  })
})

describe('autoPairWithHost', () => {
  beforeEach(() => {
    hosts = signedInRemote()
    vi.unstubAllGlobals()
  })

  it('establishes MUTUAL trust with one pairing-v2 exchange and the right subdomains', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [] })
    await autoPairWithHost('rpm.k2.dev')

    const steps = rec.filter((r) => r.url.includes('/cli/federation/pair/'))
    const at = (r: Recorded) => (r.url.startsWith(LOCAL_BASE) ? 'local' : 'remote')
    expect(steps.map((r) => `${at(r)} ${new URL(r.url).pathname}`)).toEqual([
      'local /cli/federation/pair/v2/init',
      'remote /cli/federation/pair/v2/respond',
      'local /cli/federation/pair/v2/reveal',
      'remote /cli/federation/pair/v2/verify',
      'remote /cli/federation/pair/confirm',
      'local /cli/federation/pair/confirm',
    ])
    expect(steps[1].url.startsWith(REMOTE_BASE)).toBe(true)
    // The old fingerprint-only route is never used.
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/request'))).toBe(false)

    // (a) REMOTE pins LOCAL under LOCAL's own subdomain (carried in the offer).
    expect(steps[0].body).toMatchObject({ subdomain: 'mybox' })
    expect(steps[1].body).toMatchObject({ offer: { fingerprint: 'LOCALFP', subdomain: 'mybox' } })
    // (b) LOCAL pins REMOTE under the host-derived subdomain (`rpm.k2.dev` → `rpm`).
    expect(steps[2].body).toMatchObject({ answer: { fingerprint: 'REMOTEFP' }, peer_subdomain: 'rpm' })
    // Each side confirms the other's key with the code both computed.
    expect(steps[4].body).toEqual({ fingerprint: 'LOCALFP', sas: '424242' })
    expect(steps[5].body).toEqual({ fingerprint: 'REMOTEFP', sas: '424242' })
  })

  it('refuses to trust anything when the two codes differ', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [], remoteSas: '000111' })
    await expect(autoPairWithHost('rpm.k2.dev')).rejects.toThrow(/different pairing codes/i)
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/confirm'))).toBe(false)
  })

  it('tells the user to update an older remote server (no pairing-v2 route)', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [], remoteTooOld: true })
    await expect(autoPairWithHost('rpm.k2.dev')).rejects.toThrow(
      /older K2 .*Update "rpm\.k2\.dev" to K2 0\.45\.2 or later/,
    )
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/confirm'))).toBe(false)
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/request'))).toBe(false)
  })

  it('re-pairs already trusted peers when asked (upgrade a v1 pairing)', async () => {
    const rec = installFetch({
      localPeers: [{ fingerprint: 'REMOTEFP', trust: 'trusted', pairing_version: 1 }],
      remotePeers: [{ fingerprint: 'LOCALFP', trust: 'trusted', pairing_version: 1 }],
    })
    await autoPairWithHost('rpm.k2.dev', { repair: true })
    expect(rec.filter((r) => r.url.includes('/cli/federation/pair/confirm'))).toHaveLength(2)
  })

  it('upgrades a v1 pairing on a plain Pair / Check pairing click (no repair flag)', async () => {
    // "Check pairing" on a saved server used to return here with success
    // while both rows stayed on the older code (0.46.11 bug).
    const rec = installFetch({
      localPeers: [{ fingerprint: 'REMOTEFP', trust: 'trusted', pairing_version: 1 }],
      remotePeers: [{ fingerprint: 'LOCALFP', trust: 'trusted', pairing_version: 2 }],
    })
    await autoPairWithHost('rpm.k2.dev')
    expect(rec.filter((r) => r.url.includes('/cli/federation/pair/confirm'))).toHaveLength(2)
  })

  it('fails loud when a side still shows the older code after the confirms', async () => {
    installFetch({
      localPeers: [{ fingerprint: 'REMOTEFP', trust: 'trusted', pairing_version: 1 }],
      remotePeers: [{ fingerprint: 'LOCALFP', trust: 'trusted', pairing_version: 1 }],
      remoteConfirmNoop: true,
    })
    await expect(autoPairWithHost('rpm.k2.dev', { repair: true })).rejects.toThrow(
      /did not finish on "rpm\.k2\.dev"/,
    )
  })

  it('is idempotent — no pairing when both directions are already trusted', async () => {
    const rec = installFetch({
      localPeers: [{ fingerprint: 'REMOTEFP', trust: 'trusted' }],
      remotePeers: [{ fingerprint: 'LOCALFP', trust: 'trusted' }],
    })
    await autoPairWithHost('rpm.k2.dev')
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/'))).toBe(false)
  })

  it('fails loud when the host is not a saved/signed-in server', async () => {
    hosts = [] // address book empty
    installFetch({})
    await expect(autoPairWithHost('rpm.k2.dev')).rejects.toThrow(/not a saved server/i)
  })

  it('fails with a clear message when this server has no tunnel (no purchased subdomain)', async () => {
    // This Mac / no tunnel: pubkey.subdomain empty and host is loopback.
    // Remote must still be a signed-in address-book host (rpm.k2.dev).
    installFetch({ localPeers: [], remotePeers: [], localSubdomain: '' })
    await expect(autoPairWithHost('rpm.k2.dev')).rejects.toThrow(
      /has no server handle|own server handle \(<name>\.k2\.dev\)/i,
    )
  })

  it('pairs a saved LAN http host:port with baseUrl and no .k2.dev', async () => {
    hosts = [
      {
        id: 'lan1',
        label: 'LAN box',
        hostname: '192.168.1.50',
        port: 38471,
        secure: false,
        token: 'LANTOK',
        remember: true,
        lastConnectedAt: null,
      },
    ]
    const rec = installFetch({
      localPeers: [],
      remotePeers: [],
      localSubdomain: '',
      localBaseUrl: 'http://192.168.1.40:38471',
    })
    const asked: Array<{ code: string; host: string; verifyCommand: string }> = []
    await autoPairWithHost('192.168.1.50', {
      confirmCode: async (req) => {
        asked.push(req)
        return true
      },
    })

    // Plain http: the owner compares codes; the app never trusts the
    // remote's own verify answer (it is not even asked).
    expect(asked).toHaveLength(1)
    expect(asked[0].code).toBe('424242')
    expect(asked[0].host).toBe('192.168.1.50')
    const token = asked[0].verifyCommand.replace(/^k2 fed pair-verify /, '')
    expect(token.startsWith('k2pair3:')).toBe(true)
    const b64 = token.slice('k2pair3:'.length).replace(/-/g, '+').replace(/_/g, '/')
    expect(JSON.parse(atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4)))).toEqual({
      v: 2,
      session: 'S1',
      fingerprint: 'LOCALFP',
      nonce: 'A'.repeat(64),
    })
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/v2/verify'))).toBe(false)
    expect(rec.filter((r) => r.url.includes('/cli/federation/pair/confirm'))).toHaveLength(2)

    // LOCAL pins the REMOTE under the saved LAN host:port (reveal step).
    const reveal = rec.find((r) => r.url.includes('/cli/federation/pair/v2/reveal'))
    expect(reveal?.url.startsWith(LOCAL_BASE)).toBe(true)
    expect(reveal?.body).toMatchObject({
      peer_subdomain: '192.168.1.50:38471',
      peer_base_url: 'http://192.168.1.50:38471',
    })
    expect(JSON.stringify(reveal?.body)).not.toMatch(/k2\.dev/)

    // The REMOTE pins LOCAL from the offer: LAN URL, no subdomain.
    const init = rec.find((r) => r.url.includes('/cli/federation/pair/v2/init'))
    expect(init?.body).toEqual({ baseUrl: 'http://192.168.1.40:38471' })
    const respond = rec.find((r) => r.url.includes('/cli/federation/pair/v2/respond'))
    expect(respond?.url.startsWith('http://192.168.1.50:38471')).toBe(true)
    expect(respond?.body).toMatchObject({ offer: { base_url: 'http://192.168.1.40:38471', subdomain: '' } })
    expect(JSON.stringify(respond?.body)).not.toMatch(/k2\.dev/)
    expect(JSON.stringify(respond?.body)).not.toMatch(/127\.0\.0\.1|localhost/)
  })

  it('trusts nothing over plain http when the owner does not confirm the codes match', async () => {
    hosts = [
      {
        id: 'lan1',
        label: 'LAN box',
        hostname: '192.168.1.50',
        port: 38471,
        secure: false,
        token: 'LANTOK',
        remember: true,
        lastConnectedAt: null,
      },
    ]
    const rec = installFetch({
      localPeers: [],
      remotePeers: [],
      localSubdomain: '',
      localBaseUrl: 'http://192.168.1.40:38471',
    })
    await expect(
      autoPairWithHost('192.168.1.50', { confirmCode: async () => false }),
    ).rejects.toThrow(/codes were not confirmed/)
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/confirm'))).toBe(false)
  })

  it('shows the code, the command for the other machine and why, in the app dialog', async () => {
    hosts = [
      {
        id: 'lan1',
        label: 'LAN box',
        hostname: '192.168.1.50',
        port: 38471,
        secure: false,
        token: 'LANTOK',
        remember: true,
        lastConnectedAt: null,
      },
    ]
    installFetch({ localPeers: [], remotePeers: [], localSubdomain: '', localBaseUrl: 'http://192.168.1.40:38471' })
    dialogPrompts.length = 0
    await autoPairWithHost('192.168.1.50')
    expect(dialogPrompts).toHaveLength(1)
    expect(dialogPrompts[0].title).toBe('Compare pairing codes')
    expect(dialogPrompts[0].message).toContain('424242')
    expect(dialogPrompts[0].message).toContain('k2 fed pair-verify k2pair3:')
    expect(dialogPrompts[0].message).toMatch(/plain http/)
  })

  it('compares codes automatically over https (no prompt)', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [] })
    await autoPairWithHost('rpm.k2.dev', {
      confirmCode: async () => {
        throw new Error('https pairing must not prompt')
      },
    })
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/v2/verify'))).toBe(true)
  })

  it('fails loud when pairing to a LAN host and this Mac has no advertised URL', async () => {
    hosts = [
      {
        id: 'lan1',
        label: 'LAN box',
        hostname: '192.168.1.50',
        port: 38471,
        secure: false,
        token: 'LANTOK',
        remember: true,
        lastConnectedAt: null,
      },
    ]
    const rec = installFetch({ localPeers: [], remotePeers: [], localSubdomain: '' })
    await expect(autoPairWithHost('192.168.1.50')).rejects.toThrow(
      /no advertised LAN URL|Enable LAN listen|advertise URL|air-gap Caddy/i,
    )
    expect(rec.some((r) => r.url.includes('/cli/federation/pair/'))).toBe(false)
  })
})

describe('addRemoteConnection', () => {
  beforeEach(() => {
    hosts = signedInRemote()
    vi.unstubAllGlobals()
  })

  it('pairs then records the connection on the LOCAL daemon for the source workspace', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [] })
    await addRemoteConnection('/Users/me/ws', 'ai@rpm.k2.dev')

    const conn = rec.find((r) => r.url.includes('/cli/connections'))
    expect(conn).toBeDefined()
    expect(conn?.url.startsWith(LOCAL_BASE)).toBe(true)
    const u = new URL(conn!.url)
    expect(u.searchParams.get('project')).toBe('/Users/me/ws')
    expect(u.searchParams.get('action')).toBe('add')
    // Canonical write form is agent::host even when input used @.
    expect(u.searchParams.get('target')).toBe('ai::rpm.k2.dev')
  })

  it('accepts agent::host and writes the same canonical form', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [] })
    await addRemoteConnection('/Users/me/ws', 'ai::rpm.k2.dev')
    const conn = rec.find((r) => r.url.includes('/cli/connections'))
    const u = new URL(conn!.url)
    expect(u.searchParams.get('target')).toBe('ai::rpm.k2.dev')
  })

  it('rejects a malformed target before touching the network', async () => {
    installFetch({})
    await expect(addRemoteConnection('/Users/me/ws', 'not-an-address')).rejects.toThrow(
      /not a valid remote agent address/i,
    )
  })

  it('adds a LAN agent::IP:port against a saved hostname+port — no .k2.dev', async () => {
    hosts = [
      {
        id: 'lan1',
        label: 'LAN box',
        hostname: '192.168.1.50',
        port: 38471,
        secure: false,
        token: 'LANTOK',
        remember: true,
        lastConnectedAt: null,
      },
    ]
    const rec = installFetch({
      localPeers: [],
      remotePeers: [],
      localSubdomain: '',
      localBaseUrl: 'http://192.168.1.40:38471',
    })
    const res = await addRemoteConnection('/Users/me/ws', 'ai::192.168.1.50:38471')
    expect(res.reverseWarning).toBeNull()
    const forward = rec.find(
      (r) => r.url.startsWith(LOCAL_BASE) && r.url.includes('/cli/connections'),
    )
    expect(forward).toBeDefined()
    const u = new URL(forward!.url)
    expect(u.searchParams.get('target')).toBe('ai::192.168.1.50:38471')
    expect(u.searchParams.get('target')).not.toMatch(/k2\.dev/)
    expect(rec.some((r) => r.url.includes('38471.k2.dev'))).toBe(false)
  })

  it('still finds a saved LAN server if UI glued .k2.dev onto IP:port', async () => {
    hosts = [
      {
        id: 'lan1',
        label: 'LAN box',
        hostname: '10.2.40.28',
        port: 38471,
        secure: false,
        token: 'LANTOK',
        remember: true,
        lastConnectedAt: null,
      },
    ]
    installFetch({
      localPeers: [],
      remotePeers: [],
      localSubdomain: '',
      localBaseUrl: 'http://192.168.1.40:38471',
    })
    await expect(
      autoPairWithHost('10.2.40.28:38471.k2.dev'),
    ).resolves.toBeUndefined()
  })
})

describe('addRemoteConnection reverse row', () => {
  beforeEach(() => {
    hosts = signedInRemote()
    vi.unstubAllGlobals()
  })

  // Helper: the reverse `/cli/connections` calls recorded against the REMOTE base.
  const reverseConns = (rec: Recorded[]) =>
    rec.filter((r) => r.url.startsWith(REMOTE_BASE) && r.url.includes('/cli/connections'))

  it('records the reverse row on the REMOTE base (project=/srv/ai, target=corvina::mybox.k2.dev)', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [] })
    const res = await addRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev')
    expect(res.reverseWarning).toBeNull()

    // Forward: LOCAL base, action=add, canonical target=ai::rpm.k2.dev.
    const forward = rec.find(
      (r) => r.url.startsWith(LOCAL_BASE) && r.url.includes('/cli/connections'),
    )
    expect(forward).toBeDefined()
    const fu = new URL(forward!.url)
    expect(fu.searchParams.get('project')).toBe('/Users/me/corvina')
    expect(fu.searchParams.get('action')).toBe('add')
    expect(fu.searchParams.get('target')).toBe('ai::rpm.k2.dev')

    // Reverse call on REMOTE base: project=/srv/ai, action=add, target=corvina::mybox.k2.dev.
    const reverse = reverseConns(rec)
    expect(reverse).toHaveLength(1)
    const ru = new URL(reverse[0].url)
    expect(ru.searchParams.get('project')).toBe('/srv/ai')
    expect(ru.searchParams.get('action')).toBe('add')
    expect(ru.searchParams.get('target')).toBe('corvina::mybox.k2.dev')
  })

  it('refuses to pair (loud) when this server has no tunnel subdomain', async () => {
    // Real daemons fail-closed on empty subdomain; mock pair/request used to
    // succeed, but product is: no purchased tunnel → cannot federate at all
    // (not "pair forward, skip reverse").
    installFetch({ localPeers: [], remotePeers: [], localSubdomain: '' })
    await expect(addRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev')).rejects.toThrow(
      /has no server handle|own server handle \(<name>\.k2\.dev\)/i,
    )
  })

  it('skips the reverse (with a warning) when the agent is ambiguous on the peer', async () => {
    const rec = installFetch({
      localPeers: [],
      remotePeers: [],
      rosterAgents: [
        { workspace_id: 'WS-AI', workspace_name: 'ai', agent: 'ai', address: 'WS-AI::ai' },
        { workspace_id: 'WS-AI2', workspace_name: 'ai-2', agent: 'ai', address: 'WS-AI2::ai' },
      ],
    })
    const res = await addRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev')
    expect(res.reverseWarning).toMatch(/ambiguous/i)
    expect(reverseConns(rec)).toHaveLength(0)
  })

  it('skips the reverse (with a warning) when no peer workspace exposes the agent', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [], rosterAgents: [] })
    const res = await addRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev')
    expect(res.reverseWarning).toMatch(/no workspace.*exposes agent/i)
    // The peer is named by its server.
    expect(res.reverseWarning).toContain('no workspace on rpm.k2.dev exposes agent "ai"')
    expect(reverseConns(rec)).toHaveLength(0)
  })

  it('a reverse failure is non-fatal — resolves with a warning, forward recorded', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [], failRemoteProjects: true })
    const res = await addRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev')
    expect(res.reverseWarning).toMatch(/reverse connection skipped/i)
    // Forward still recorded; no reverse connections add fired.
    expect(
      rec.some((r) => r.url.startsWith(LOCAL_BASE) && r.url.includes('/cli/connections')),
    ).toBe(true)
    expect(reverseConns(rec)).toHaveLength(0)
  })
})

describe('removeRemoteConnection reverse row', () => {
  beforeEach(() => {
    hosts = signedInRemote()
    vi.unstubAllGlobals()
  })

  it('best-effort removes the mirrored reverse row on the REMOTE base', async () => {
    const rec = installFetch({ localPeers: [], remotePeers: [] })
    await removeRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev')

    const reverse = rec.filter(
      (r) => r.url.startsWith(REMOTE_BASE) && r.url.includes('/cli/connections'),
    )
    expect(reverse).toHaveLength(1)
    const ru = new URL(reverse[0].url)
    expect(ru.searchParams.get('project')).toBe('/srv/ai')
    expect(ru.searchParams.get('action')).toBe('remove')
    expect(ru.searchParams.get('target')).toBe('corvina::mybox.k2.dev')
  })

  it('does not reject when the reverse cleanup fails on the remote', async () => {
    installFetch({ localPeers: [], remotePeers: [], failRemoteProjects: true })
    await expect(
      removeRemoteConnection('/Users/me/corvina', 'ai@rpm.k2.dev'),
    ).resolves.toBeUndefined()
  })
})

describe('listRemoteConnections', () => {
  beforeEach(() => {
    hosts = signedInRemote()
    vi.unstubAllGlobals()
  })

  it('returns only remote entries from the connections list', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: true,
        status: 200,
        text: async () =>
          JSON.stringify({
            connections: [
              { projectName: 'LocalWs', remote: false },
              { remote: true, address: 'ai::rpm.k2.dev', host: 'rpm.k2.dev', agent: 'ai' },
            ],
          }),
      })),
    )
    const out = await listRemoteConnections('/Users/me/ws')
    expect(out).toEqual([
      { remote: true, address: 'ai::rpm.k2.dev', host: 'rpm.k2.dev', agent: 'ai', gone: false },
    ])
  })

  it('carries remoteWorkspaceGone as gone (0159)', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => ({
        ok: true,
        status: 200,
        text: async () =>
          JSON.stringify({
            connections: [
              { remote: true, address: 'ai::rpm.k2.dev', host: 'rpm.k2.dev', agent: 'ai', remoteWorkspaceGone: true },
              { remote: true, address: 'bo::rpm.k2.dev', host: 'rpm.k2.dev', agent: 'bo', remoteWorkspaceGone: false },
            ],
          }),
      })),
    )
    const out = await listRemoteConnections('/Users/me/ws')
    expect(out.map((r) => [r.address, r.gone])).toEqual([
      ['ai::rpm.k2.dev', true],
      ['bo::rpm.k2.dev', false],
    ])
  })

  it('returns [] for an empty source path (no network call)', async () => {
    const f = vi.fn()
    vi.stubGlobal('fetch', f)
    expect(await listRemoteConnections('')).toEqual([])
    expect(f).not.toHaveBeenCalled()
  })
})

// The federation client (cliGet/cliPost) must survive a remote restart/update:
// the dead pooled WKWebView socket throws, withRemoteRetry evicts+reopens it.
// A non-2xx (404 federation-off) is authoritative and must NOT be retried.
describe('cliGet retry-on-network-error (via getPubkey)', () => {
  beforeEach(() => {
    hosts = signedInRemote()
    vi.unstubAllGlobals()
  })

  it('a connection error then a 200 RESOLVES (retry happened)', async () => {
    const fetchMock = vi
      .fn()
      .mockRejectedValueOnce(new Error('Load failed')) // dead pooled socket
      .mockResolvedValueOnce({
        ok: true,
        status: 200,
        text: async () =>
          JSON.stringify({ public_key_pem: 'PEM', fingerprint: 'FP', subdomain: 'mybox' }),
      })
    vi.stubGlobal('fetch', fetchMock)

    await expect(getPubkey()).resolves.toMatchObject({ fingerprint: 'FP' })
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('a 404 (federation off) is NOT retried — surfaces immediately (single fetch)', async () => {
    const fetchMock = vi.fn(async () => ({
      ok: false,
      status: 404,
      text: async () => JSON.stringify({ error: 'federation disabled' }),
    }))
    vi.stubGlobal('fetch', fetchMock)

    await expect(getPubkey()).rejects.toThrow(/federation disabled/i)
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('exhausted Failed to fetch is 2 attempts (connected one-shot)', async () => {
    const fetchMock = vi.fn().mockRejectedValue(new Error('Failed to fetch'))
    vi.stubGlobal('fetch', fetchMock)

    await expect(getPubkey()).rejects.toThrow('Failed to fetch')
    expect(fetchMock).toHaveBeenCalledTimes(2)
  })

  it('CORS/ACAO TypeError is 1 attempt', async () => {
    const fetchMock = vi.fn().mockRejectedValue(
      new TypeError(
        'Origin tauri://localhost is not allowed by Access-Control-Allow-Origin. Status code: 404',
      ),
    )
    vi.stubGlobal('fetch', fetchMock)

    await expect(getPubkey()).rejects.toThrow(/access-control-allow-origin/i)
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})

describe('roster slug matcher (D9 / D20)', () => {
  it('hits handle via alias/slug (sales team → sales-team)', async () => {
    const { matchRosterAgents, rosterAgentMatches, slugifyAddressToken } = await import('./federation')
    expect(slugifyAddressToken('Sales Team')).toBe('sales-team')
    expect(slugifyAddressToken('ada_v3')).toBe('ada-v3')
    expect(slugifyAddressToken('sales/1')).toBeNull()

    const sales = {
      workspace_id: 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa',
      workspace_name: 'Sales Team',
      agent: 'sales-team',
      address: 'aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa::sales-team',
      aliases: ['sales team', 'corvina'],
    }
    expect(rosterAgentMatches('sales team', sales)).toBe(true)
    expect(rosterAgentMatches('Sales Team', sales)).toBe(true)
    expect(rosterAgentMatches('sales-team', sales)).toBe(true)
    expect(rosterAgentMatches('corvina', sales)).toBe(true)
    expect(rosterAgentMatches('sales', sales)).toBe(false)
    const hits = matchRosterAgents('sales team', [sales])
    expect(hits).toHaveLength(1)
    expect(hits[0].agent).toBe('sales-team')
  })
})

describe('picker order (0.46.1): A to Z by the name shown, the address breaking ties', () => {
  it('sorts servers by label case-insensitively, then by host; falls back to subdomain', () => {
    const peer = (label: string, subdomain: string, fp: string) =>
      ({ fingerprint: fp, label, subdomain, trust: 'trusted' }) as unknown as FederationPeer
    const peers = [
      peer('zeta', 'zeta', 'fp-z'),
      peer('Alpha', 'alpha-two', 'fp-a2'),
      peer('', 'mango', 'fp-m'),
      peer('alpha', 'alpha-one', 'fp-a1'),
    ]
    const sorted = sortPeersForPicker(peers).map((p) => p.fingerprint)
    expect(sorted).toEqual(['fp-a1', 'fp-a2', 'fp-m', 'fp-z'])
    // The input is not reordered in place.
    expect(peers.map((p) => p.fingerprint)).toEqual(['fp-z', 'fp-a2', 'fp-m', 'fp-a1'])
  })

  it('sorts a server’s agents by handle case-insensitively, then by address', () => {
    const agent = (handle: string, ws: string): RosterAgent => ({
      workspace_id: ws,
      workspace_name: handle,
      agent: handle,
      address: `${ws}::${handle}`,
    })
    const sorted = sortRosterForPicker([agent('sales', 'w3'), agent('Billing', 'w2'), agent('billing', 'w1'), agent('ops', 'w4')])
    expect(sorted.map((a) => a.address)).toEqual(['w1::billing', 'w2::Billing', 'w4::ops', 'w3::sales'])
  })

  it('sorts agents by the name shown first (as the daemon does), the handle only breaking ties', () => {
    const a = (name: string, handle: string, ws: string): RosterAgent => ({
      workspace_id: ws,
      workspace_name: name,
      agent: handle,
      address: `${ws}::${handle}`,
    })
    const sorted = sortRosterForPicker([a('Zed', 'aaa', 'w1'), a('bob', 'zzz', 'w2'), a('', 'carl', 'w3'), a('Bob', 'bob-a', 'w4')])
    expect(sorted.map((x) => x.address)).toEqual(['w4::bob-a', 'w2::zzz', 'w3::carl', 'w1::aaa'])
  })
})

describe('the federated agent picker with nothing to show (0.46.1)', () => {
  it('no answer from the server says it is unreachable, never that a setting is off', () => {
    const note = emptyRosterNote(false, 'rpm')
    expect(note).toContain("Couldn't reach rpm")
    expect(note).toContain('offline or unreachable')
    expect(note).not.toContain('turn on')
  })
  it('an empty answer keeps the settings hint', () => {
    const note = emptyRosterNote(true, 'rpm')
    expect(note).toContain('No connectable agents on this server')
    expect(note).toContain('Let agents on other servers message this agent')
  })
})

describe('re-pair helpers', () => {
  it('counts only a Trusted row on the current code as paired', () => {
    expect(pairedCurrent(undefined)).toBe(false)
    expect(pairedCurrent({ fingerprint: 'F', label: '', subdomain: 'box', trust: 'pending', capabilities: [], pairing_version: 2 })).toBe(false)
    expect(pairedCurrent({ fingerprint: 'F', label: '', subdomain: 'box', trust: 'trusted', capabilities: [], pairing_version: 1 })).toBe(false)
    expect(pairedCurrent({ fingerprint: 'F', label: '', subdomain: 'box', trust: 'trusted', capabilities: [], pairing_version: 2 })).toBe(true)
    // A daemon from before 0.45.2 does not report a version.
    expect(pairedCurrent({ fingerprint: 'F', label: '', subdomain: 'box', trust: 'trusted', capabilities: [] })).toBe(true)
  })

  it('walks both owners through the CLI steps when the app is not signed in there', () => {
    const steps = repairStepsForPeer(
      { fingerprint: 'F', label: '', subdomain: 'box', trust: 'trusted', capabilities: [], pairing_version: 1 },
      'rosita.k2.dev',
    )
    const text = steps.join('\n')
    expect(text).toMatch(/sign in to box\.k2\.dev/)
    for (const cmd of ['k2 fed pair-start', 'k2 fed pair-join', 'k2 fed pair-finish', 'k2 fed pair-verify', 'k2 fed confirm']) {
      expect(text).toContain(cmd)
    }
    expect(text).toMatch(/Both must confirm/)
  })
})

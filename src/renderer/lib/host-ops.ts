// Per-host operations for the Settings → Connections address-book tiles.
//
// Unlike `lib/daemon-cli.ts` (which always targets the ACTIVE daemon via the
// connect-host store), these helpers act on a SPECIFIC saved host — each tile
// in ConnectionsSection drives THAT host's own daemon using the host object's
// own `{base, token}`, never the active connection. This is what lets the
// owner restart / update / inspect a connected server straight from its tile
// without first switching to it.
//
// The owner-gated routes (restart / update/*) accept a session token whose
// account is an Owner/Admin on the target host (the daemon's
// `require_owner_or_admin`); a Member token 403s and the caller surfaces it.
// `settings/get` accepts any valid session token (best-effort, used only for
// the federation badge).

import type { ConnectHost } from '@/stores/connect-host'
import { withRemoteRetry } from '@/lib/remote-retry'
import { bootStatusUrl, shouldRetryWithoutToken } from '@/lib/boot-status-view'
import {
  updateAvailableCopy,
  newerNoArtifactCopy,
  readUpdateCheck,
  replySnippet,
} from '@/components/Settings/sections/update-host'

/** The resolved wire credentials for one saved host. */
export interface HostCreds {
  /** `<scheme>://<host>[:<port>]` — secure+443 omits the port, matching
   *  daemon-ws.ts / connect-host.ts's hostBaseUrl. */
  base: string
  /** The host's in-memory/keychain session token (rides as `?token=`).
   *  Empty string when the host is signed out. */
  token: string
}

/**
 * Build `{base, token}` straight from a saved host object — the same scheme/
 * authority rule the store uses for login (secure ⇒ https, secure+443 omits
 * the port). The token is the host's OWN session token, NOT the active
 * daemon's. An empty token means "signed out" — the caller disables the
 * owner-gated buttons.
 */
export function remoteCreds(
  h: Pick<ConnectHost, 'hostname' | 'port' | 'secure' | 'token'>,
): HostCreds {
  const scheme = h.secure ? 'https' : 'http'
  const authority = h.secure && h.port === 443 ? h.hostname : `${h.hostname}:${h.port}`
  return { base: `${scheme}://${authority}`, token: h.token ?? '' }
}

/** A non-2xx answer from a host op. The message is the daemon's
 *  `{"error":"…"}` text (as before); `status` is the HTTP status, so a
 *  caller can tell a 401 (sign in again) from a 403 (no access) — vs-live
 *  P23. A network failure is not one of these (fetch throws a TypeError). */
export class HostOpError extends Error {
  readonly status: number
  constructor(message: string, status: number) {
    super(message)
    this.name = 'HostOpError'
    this.status = status
  }
}

/** Surface a clean message from a daemon error body (`{"error":"…"}`) or the
 *  raw text, matching daemon-cli's parseDaemonResponse. Every route these
 *  helpers call answers JSON, so a 2xx body that isn't JSON (an HTML page, a
 *  proxy's text) is an error that says so — it used to come back as a bare
 *  string and render as "vundefined" (z3.k2.dev, 2026-11-05). */
async function parse<T>(res: Response, what: string): Promise<T> {
  const text = await res.text()
  if (!res.ok) {
    let msg = text
    try {
      const parsed = JSON.parse(text) as { error?: unknown }
      if (parsed && typeof parsed.error === 'string') msg = parsed.error
    } catch {
      /* fall through with raw text */
    }
    throw new HostOpError(msg || `daemon ${res.status}`, res.status)
  }
  if (text.length === 0) return undefined as unknown as T
  try {
    return JSON.parse(text) as T
  } catch {
    throw new HostOpError(
      `Unexpected reply to ${what} (HTTP ${res.status}, not JSON): ${replySnippet(text)}`,
      res.status,
    )
  }
}

/** POST `<base>/cli/<route>?token=<token>` to a SPECIFIC host. Owner token
 *  rides the query string (the daemon's require_owner_or_admin reads it
 *  there). Body defaults to `{}` so check/start/restart stay empty-body;
 *  apply MUST pass `{ job_id }` (Shape B Linux swap). Throws on non-2xx
 *  with a `{"error":"…"}`-aware message. */
export async function hostOpPost<T = unknown>(
  creds: HostCreds,
  route: string,
  timeoutMs = 30000,
  body: unknown = {},
): Promise<T> {
  // Wrap in withRemoteRetry so a remote restart/update (which leaves a DEAD
  // pooled WKWebView socket) self-heals: the network throw evicts the dead
  // socket and a retry opens a fresh one. The per-attempt AbortSignal.timeout
  // stays INSIDE the op so each attempt gets its own fresh timeout.
  return withRemoteRetry(async () => {
    const url = `${creds.base}/cli/${route}?token=${encodeURIComponent(creds.token)}`
    const res = await fetch(url, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body ?? {}),
      signal: AbortSignal.timeout(timeoutMs),
    })
    return parse<T>(res, route)
  })
}

/** GET `<base>/cli/<route>?…&token=<token>` from a SPECIFIC host. */
export async function hostOpGet<T = unknown>(
  creds: HostCreds,
  route: string,
  params?: Record<string, string | number | boolean | undefined | null>,
  timeoutMs = 8000,
): Promise<T> {
  // See hostOpPost: retry-on-network-error survives a remote restart without
  // an app relaunch; the per-attempt AbortSignal.timeout stays inside the op.
  return withRemoteRetry(async () => {
    const search = new URLSearchParams()
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        if (v !== undefined && v !== null) search.set(k, String(v))
      }
    }
    search.set('token', creds.token)
    const url = `${creds.base}/cli/${route}?${search.toString()}`
    const res = await fetch(url, { method: 'GET', signal: AbortSignal.timeout(timeoutMs) })
    return parse<T>(res, route)
  })
}

// ── Readiness handshake (public, unauthenticated) ────────────────────────

/** A minimal view of a host's `/boot-status` readiness handshake — only the
 *  fields the post-restart/update reconnect poller reads. The full daemon
 *  shape is `{version, protocol, phase, detail?}` (see ConnectionGate). */
export interface HostBootStatus {
  /** 0.46.3+: `public` | `compat` | `full` (absent on older daemons). With
   *  the host's token the daemon answers `full`; a stranger's view may lack
   *  `version` (ghost). See lib/boot-status-view. */
  view?: string
  /** `'starting' | 'migrating' | 'ready' | 'error' | …` — readiness is
   *  ONLY ever `phase === 'ready'`; the poller never assumes a delay. */
  phase?: string
  /** The dark-tunnel draft body (`{version, ready, connectLogin}`) says
   *  ready this way instead of `phase`. Home's status probe accepts both. */
  ready?: boolean
  /** The daemon's running version once it's back (used to refresh the tile). */
  version?: string
  /** Per-process daemon id (0.40.48+): a new id means the daemon restarted. */
  instanceId?: string
}

/**
 * GET `<base>/boot-status` from a SPECIFIC host — the daemon's readiness
 * handshake. This is a TOP-LEVEL route (`<base>/boot-status`), NOT under
 * `/cli/`, so it does NOT go through `hostOpGet`.
 *
 * PRD boot-status-ghost (0.46.3): the host's own token rides `?token=` when
 * the host is signed in, so the daemon answers its FULL body (version
 * included) even when the host hides its details from strangers (ghost).
 * Without a token (signed out) the request is exactly as before. A ≤0.46.2
 * daemon ignores the token, except that it 403s a must-change-password
 * session on every path: then retry once without it.
 *
 * Used to poll a host back to life after the owner triggers a restart/update
 * from its tile: each fetch is wrapped in `withRemoteRetry`, so the
 * throw-then-retry EVICTS the DEAD pooled WKWebView socket and reopens a fresh
 * one — by the time `phase === 'ready'` is observed the connection pool is
 * healthy again. Returns the parsed JSON, or `null` when the host is (still)
 * unreachable: the poller treats null as "not back yet", never a hard failure.
 */
export async function hostBootStatus(
  creds: HostCreds,
  timeoutMs = 4000,
): Promise<HostBootStatus | null> {
  try {
    return await withRemoteRetry(async () => {
      const tokenSent = !!creds.token
      let res = await fetch(bootStatusUrl(creds.base, creds.token), {
        method: 'GET',
        signal: AbortSignal.timeout(timeoutMs),
      })
      if (shouldRetryWithoutToken(tokenSent, res.status)) {
        res = await fetch(bootStatusUrl(creds.base, null), {
          method: 'GET',
          signal: AbortSignal.timeout(timeoutMs),
        })
      }
      return parse<HostBootStatus>(res, 'boot-status')
    })
  } catch {
    // Unreachable / still restarting / dead socket after every retry — the
    // poller interprets null as "keep waiting", not an error to surface.
    return null
  }
}

// ── Update-check → display string ────────────────────────────────────────

/** A digested view of a `POST /cli/daemon/update/check` response, ready to
 *  render on a tile. Reuses the host-named copy from update-host.ts. */
export type CheckSummary =
  | { kind: 'up-to-date'; text: string }
  | { kind: 'available'; text: string; latest: string }
  | { kind: 'newer-no-artifact'; text: string }

/**
 * Fold a check result into one of three display states:
 *   - `available`        → "Update available for <host> — <cur> → <latest>" (+ Update button)
 *   - `newer-no-artifact`→ a newer version exists but no build for this platform
 *   - `up-to-date`       → "<host> is up to date (v<cur>)"
 * Throws `UpdateReplyError` when `body` is not an update check.
 */
export function summarizeCheck(hostLabel: string, body: unknown): CheckSummary {
  // A reply that isn't an update check throws a named UpdateReplyError
  // instead of printing "up to date (vundefined)".
  const r = readUpdateCheck(hostLabel, body)
  if (r.available) {
    return { kind: 'available', text: updateAvailableCopy(hostLabel, r.current, r.latest), latest: r.latest }
  }
  if (r.newerNoArtifact) {
    return { kind: 'newer-no-artifact', text: newerNoArtifactCopy(hostLabel, r.latest, r.platform) }
  }
  // 0.46.20: the newer version is another product's (0.47.0 is K5): no
  // update for this host; the daemon's line says what to use instead.
  if (r.otherProduct) {
    return { kind: 'up-to-date', text: `${hostLabel} is up to date (v${r.current}). ${r.otherProduct}` }
  }
  return { kind: 'up-to-date', text: `${hostLabel} is up to date (v${r.current})` }
}

// ── Federation badge ─────────────────────────────────────────────────────

/** Per-tile federation state: pending fetch, the two known states, or
 *  unknown (signed out / unreachable / federation field absent). */
export type FederationState = 'loading' | 'on' | 'off' | 'unknown'

/** The short chip label for a host's federation state. */
export function federationBadgeText(s: FederationState): string {
  switch (s) {
    case 'loading':
      return 'Federation …'
    case 'on':
      return 'Federation on'
    case 'off':
      return 'Federation off'
    case 'unknown':
      return 'Federation —'
  }
}

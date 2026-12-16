// k2-account.ts — K2 Connect account API (k2.dev / Supabase Auth).
//
// Pure fetch wrappers around the Supabase Auth + REST endpoints that back
// the k2.dev account. The desktop app uses these to sign the user in,
// list the subdomains they've purchased, and bind one to this device's
// tunnel config. No SDK — plain `fetch` against the verified REST shapes.
//
// The ANON key below is the PUBLIC key for the project. It is safe to ship
// in a client: it only authorizes the unauthenticated `anon` role, and all
// row access is scoped by Supabase RLS to the signed-in caller.

import { AIRGAP_TEACHING, isAirgap } from '@/lib/airgap'
import { ACCOUNT_DB, ACCOUNT_DB_ANON_KEY, PRODUCT_NAME } from '@/lib/brand'
import { ZONE_SUFFIX } from '@/lib/hosts'

/** The built-in account server: the brand file's first account database,
 *  the same value as `k2_core::connect_db::DEFAULT_URL` (ours: the Supabase
 *  project behind k2.dev accounts). '' when the brand lists none: this
 *  build then has no account server unless the daemon's owner sets one. */
export const DEFAULT_ACCOUNT_DB_URL: string = ACCOUNT_DB[0] ?? ''

/** The Supabase project: the one base the daemon's check skips
 *  (`k2_client::account_db::SUPABASE_URL`). */
const SUPABASE_ACCOUNT_DB_URL = 'https://ttgcalfrzzgkxnfepkiu.supabase.co'

/** The error when there is no account server, word for word as
 *  `k2_client::account_db::none_set_up`. */
export function noAccountServerLine(): string {
  return `${PRODUCT_NAME} has no account server set up, so there is nothing to sign in to. Nothing was sent anywhere.`
}

/** The built-in account server, or the no-account-server error. */
function builtInAccountDb(): string {
  if (!DEFAULT_ACCOUNT_DB_URL) throw new Error(noAccountServerLine())
  return DEFAULT_ACCOUNT_DB_URL
}

// 0.46.6: the account server address can be set (the `connectDbUrl`
// setting, or K2_CONNECT_DB_URL in the daemon's environment); the default is
// unchanged. The DAEMON resolves it in one place (`k2_core::connect_db`) and
// reports it as `accountDbUrl` on GET /cli/tunnel/config; the Tunnel panel
// registers a loader for that below, so this client and the daemon's lease
// loop always talk to the same server. There is no automatic fallback
// between hosts: a failed lookup is an error, never a silent switch.
type AccountDbBaseLoader = () => Promise<string | null>
let accountDbBaseLoader: AccountDbBaseLoader | null = null

/** Register how to ask the local daemon for the account server address
 *  (K2ConnectSection does, at module load). `null` unregisters. */
export function setAccountDbBaseLoader(loader: AccountDbBaseLoader | null): void {
  accountDbBaseLoader = loader
}

/** The account server base URL (no trailing slash). No loader registered
 *  (tests, a bare web build) → the built-in default. A loader that answers
 *  null (an older daemon without the field) → the built-in default too:
 *  that daemon has no override to honour. A loader that answers '' (the
 *  daemon has no account server: its brand lists none) or no built-in
 *  default → the no-account-server error, and nothing is sent. A loader
 *  that THROWS is an error for the caller — the request is not sent
 *  anywhere else. */
export async function accountDbBase(): Promise<string> {
  if (!accountDbBaseLoader) return builtInAccountDb()
  let url: string | null
  try {
    url = await accountDbBaseLoader()
  } catch (err) {
    throw new Error(
      `Couldn't read the account server address from ${PRODUCT_NAME}: ${err instanceof Error ? err.message : String(err)}`,
    )
  }
  if (url === '') throw new Error(noAccountServerLine())
  const t = (url ?? '').trim().replace(/\/+$/, '')
  return t || builtInAccountDb()
}

// 0.46.19 (connect-db-guard-v1): before a password or refresh token goes to
// an account server that is not the Supabase project, the LOCAL daemon checks
// it is ours (GET <base>/auth/v1/health: a 200 from that very host, the
// `X-K2-DB: 1` header, a GoTrue health body; `k2_core::connect_db`). The
// daemon runs the check, not this window: the header is not readable across
// origins here, and the daemon is the one truth for the base. A failed check
// is an error naming the host; nothing is sent anywhere else. A 401 or 403
// from the account server runs the check again. The check catches a base that
// isn't our account server (a typo, an expired domain, a parked page); it is
// NOT proof against a hostile server, which can send the same header and body.
// Authenticity rests on TLS plus the daemon's exact allow-list (and the owner
// for an override).

/** The daemon's answer to `GET /cli/tunnel/account-db?check=1`. */
export interface AccountDbCheck {
  /** The base the daemon checked. */
  url: string
  ok: boolean
  /** The daemon's line naming the host and what failed (`ok: false`). */
  error: string | null
}

type AccountDbGuard = () => Promise<AccountDbCheck>
let accountDbGuard: AccountDbGuard | null = null

/** Register how to have the local daemon check the account server (App.tsx
 *  does, with the base loader). `null` unregisters. */
export function setAccountDbGuard(guard: AccountDbGuard | null): void {
  accountDbGuard = guard
}

/** Whether `base` must pass the check first: every https:// base but the
 *  Supabase project (a plain-http base is only ever this computer). Same rule
 *  as `k2_client::account_db::guard_applies`. */
export function accountDbNeedsCheck(base: string): boolean {
  return base !== SUPABASE_ACCOUNT_DB_URL && base.startsWith('https://')
}

function hostOf(base: string): string {
  return base.replace(/^[a-z]+:\/\//i, '').split('/')[0] ?? base
}

/** Throws unless `base` needs no check or the daemon's check of it passed
 *  just now. */
async function checkAccountDb(base: string): Promise<void> {
  if (!accountDbNeedsCheck(base)) return
  if (!accountDbGuard) {
    throw new Error(
      `The account server ${hostOf(base)} can't be checked without ${PRODUCT_NAME}; nothing was sent to it.`,
    )
  }
  let r: AccountDbCheck
  try {
    r = await accountDbGuard()
  } catch (err) {
    throw new Error(
      `Couldn't have ${PRODUCT_NAME} check the account server ${hostOf(base)}: ${err instanceof Error ? err.message : String(err)}. Nothing was sent to it.`,
    )
  }
  if (r.url.trim().replace(/\/+$/, '') !== base) {
    throw new Error(
      `The account server changed while signing in (${hostOf(base)} → ${hostOf(r.url)}); try again. Nothing was sent.`,
    )
  }
  if (!r.ok) {
    const why = r.error || `the account server ${hostOf(base)} failed its check`
    throw new Error(why)
  }
}

/** After the account server answered 401 or 403: check it again; a failure
 *  is the error to show instead of the server's answer. */
async function recheckAfterRefusal(base: string, status: number): Promise<void> {
  if (status !== 401 && status !== 403) return
  await checkAccountDb(base)
}

function refuseAirgap(): void {
  if (isAirgap()) throw new Error(AIRGAP_TEACHING)
}

/** The `apikey` header for every account call: the brand file's anon key
 *  (`control.account_db_anon_key`, ACCOUNT_DB_ANON_KEY), or no header at
 *  all when the brand names none (never ours). */
export function anonKeyHeader(key: string | null = ACCOUNT_DB_ANON_KEY): Record<string, string> {
  return key ? { apikey: key } : {}
}

/** A subdomain the signed-in user owns under k2.dev. */
export interface K2Subdomain {
  /**
   * The bare **apex** label, e.g. `rosita` → exposes `rosita.k2.dev`.
   * Must not contain `.` — nested DNS (`staging.zoe`) is routing under an
   * apex tunnel, not a separate frpc tunnel root.
   */
  label: string
  /** Provisioning state, e.g. `active` | `pending`. */
  status: string
  /** The frpc bearer token bound to this subdomain. SECRET. */
  tunnel_token: string
  /** Device id currently holding the live claim/lease, if any. */
  claimed_by?: string | null
  /** ISO timestamp of the last claim heartbeat, if any. */
  claimed_at?: string | null
  /** Human-readable label of the holding device, if any. */
  claimed_label?: string | null
}

/**
 * True when `label` is a tunnelable apex purchase (single DNS label under
 * `k2.dev`). Nested names (`api.zoe`, `rosita.rekall`) are **not**
 * tunnel roots — they are routes under an apex tunnel.
 */
export function isApexTunnelLabel(label: string): boolean {
  const t = label.trim()
  if (!t) return false
  // No dots, no spaces; keep DNS-label-ish characters only.
  if (t.includes('.') || /\s/.test(t)) return false
  return /^[a-z0-9]([a-z0-9-]*[a-z0-9])?$/i.test(t)
}

/** Result of a `claim_subdomain` RPC. */
export interface K2ClaimResult {
  /** true = THIS device now holds the lease (also acts as a heartbeat). */
  claimed: boolean
  /** When `claimed:false`, the device id that currently holds it. */
  holder: string | null
  /** When `claimed:false`, the human label of the holding device. */
  holderLabel: string | null
}

/** An authenticated k2.dev session. The access token is short-lived and
 *  kept in memory; the refresh token is persisted to the OS keychain. */
export interface K2Session {
  accessToken: string
  refreshToken: string
  email: string
}

interface SupabaseTokenResponse {
  access_token?: string
  refresh_token?: string
  user?: { email?: string | null } | null
  error_description?: string
  error?: string
  msg?: string
  message?: string
}

/** Pull the best human-readable message out of a Supabase error body. */
function authErrorMessage(body: SupabaseTokenResponse, status: number): string {
  return (
    body.error_description ||
    body.msg ||
    body.message ||
    (typeof body.error === 'string' ? body.error : '') ||
    `Request failed (${status})`
  )
}

/** Map a Supabase token response into our K2Session shape, throwing if
 *  any required field is missing. */
function toSession(body: SupabaseTokenResponse, status: number): K2Session {
  if (!body.access_token || !body.refresh_token) {
    throw new Error(authErrorMessage(body, status))
  }
  return {
    accessToken: body.access_token,
    refreshToken: body.refresh_token,
    email: body.user?.email ?? '',
  }
}

/** Sign in with an email + password against Supabase Auth. */
export async function signIn(email: string, password: string): Promise<K2Session> {
  refuseAirgap()
  const base = await accountDbBase()
  await checkAccountDb(base)
  const res = await fetch(`${base}/auth/v1/token?grant_type=password`, {
    method: 'POST',
    redirect: 'error',
    headers: {
      ...anonKeyHeader(),
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({ email, password }),
  })
  const body = (await res.json().catch(() => ({}))) as SupabaseTokenResponse
  if (!res.ok) {
    await recheckAfterRefusal(base, res.status)
    throw new Error(authErrorMessage(body, res.status))
  }
  return toSession(body, res.status)
}

/** Exchange a refresh token for a fresh session. The refresh token may
 *  rotate — callers MUST persist the returned `refreshToken`. */
export async function refreshSession(refreshToken: string): Promise<K2Session> {
  refuseAirgap()
  const base = await accountDbBase()
  await checkAccountDb(base)
  const res = await fetch(`${base}/auth/v1/token?grant_type=refresh_token`, {
    method: 'POST',
    redirect: 'error',
    headers: {
      ...anonKeyHeader(),
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({ refresh_token: refreshToken }),
  })
  const body = (await res.json().catch(() => ({}))) as SupabaseTokenResponse
  if (!res.ok) {
    await recheckAfterRefusal(base, res.status)
    throw new Error(authErrorMessage(body, res.status))
  }
  return toSession(body, res.status)
}

/** List the subdomains the signed-in user owns. RLS scopes the rows to
 *  the caller. Client filters to **apex tunnel labels only** (no dots) so
 *  nested routing names never appear as tunnel-bind options even if the
 *  control plane returns them in the same table. */
/** GET a PostgREST path (e.g. `compute_machines?select=…`) as the
 *  signed-in user; rows are scoped by RLS. The raw response: callers read
 *  the status (a table the project doesn't have yet answers 404). */
export async function supabaseRestGet(pathAndQuery: string, accessToken: string): Promise<Response> {
  refuseAirgap()
  return fetch(`${await accountDbBase()}/rest/v1/${pathAndQuery}`, {
    method: 'GET',
    redirect: 'error',
    headers: {
      ...anonKeyHeader(),
      Authorization: `Bearer ${accessToken}`,
    },
  })
}

export async function listSubdomains(accessToken: string): Promise<K2Subdomain[]> {
  refuseAirgap()
  const base = await accountDbBase()
  const res = await fetch(
    `${base}/rest/v1/subdomains?select=label,status,tunnel_token,claimed_by,claimed_at,claimed_label`,
    {
      method: 'GET',
      redirect: 'error',
      headers: {
        ...anonKeyHeader(),
        Authorization: `Bearer ${accessToken}`,
      },
    },
  )
  if (!res.ok) {
    await recheckAfterRefusal(base, res.status)
    const body = (await res.json().catch(() => ({}))) as SupabaseTokenResponse
    throw new Error(authErrorMessage(body, res.status))
  }
  const rows = (await res.json()) as unknown
  if (!Array.isArray(rows)) return []
  return (rows as K2Subdomain[]).filter((row) => isApexTunnelLabel(row?.label ?? ''))
}

/** Claim (or heartbeat) a subdomain lease for this device. A successful
 *  claim (`claimed:true`) means THIS device now holds the lease — re-calling
 *  refreshes it. `claimed:false` means a *different* device holds a fresh
 *  claim (the `holder` / `holderLabel` identify who). Claims auto-expire
 *  server-side after 3 minutes without a heartbeat. */
export async function claimSubdomain(
  accessToken: string,
  label: string,
  deviceId: string,
  deviceLabel?: string,
): Promise<K2ClaimResult> {
  refuseAirgap()
  if (!isApexTunnelLabel(label)) {
    throw new Error(
      `Only apex subdomains can be claimed as tunnels (e.g. alice → alice${ZONE_SUFFIX}). Nested names are not tunnel roots.`,
    )
  }
  const base = await accountDbBase()
  const res = await fetch(`${base}/rest/v1/rpc/claim_subdomain`, {
    method: 'POST',
    redirect: 'error',
    headers: {
      ...anonKeyHeader(),
      Authorization: `Bearer ${accessToken}`,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({ p_label: label, p_device_id: deviceId, p_device_label: deviceLabel ?? null }),
  })
  if (!res.ok) {
    await recheckAfterRefusal(base, res.status)
    const body = (await res.json().catch(() => ({}))) as SupabaseTokenResponse
    throw new Error(authErrorMessage(body, res.status))
  }
  const rows = (await res.json()) as unknown
  const row = Array.isArray(rows) ? (rows[0] as Record<string, unknown> | undefined) : undefined
  return {
    claimed: !!row?.claimed,
    holder: (row?.holder as string | null) ?? null,
    holderLabel: (row?.holder_label as string | null) ?? null,
  }
}

/** Release this device's lease on a subdomain (best-effort). */
export async function releaseSubdomain(
  accessToken: string,
  label: string,
  deviceId: string,
): Promise<void> {
  refuseAirgap()
  const res = await fetch(`${await accountDbBase()}/rest/v1/rpc/release_subdomain`, {
    method: 'POST',
    redirect: 'error',
    headers: {
      ...anonKeyHeader(),
      Authorization: `Bearer ${accessToken}`,
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({ p_label: label, p_device_id: deviceId }),
  })
  if (!res.ok) {
    const body = (await res.json().catch(() => ({}))) as SupabaseTokenResponse
    throw new Error(authErrorMessage(body, res.status))
  }
}

/** True if `claimedAt` is within the last 3 minutes — i.e. a live lease
 *  (server-side claims expire after 3 min of no heartbeat). */
export function freshClaim(claimedAt: string | null | undefined): boolean {
  if (!claimedAt) return false
  const t = Date.parse(claimedAt)
  if (Number.isNaN(t)) return false
  return Date.now() - t < 3 * 60 * 1000
}

/** Best-effort sign-out. Revokes the session server-side; failures are
 *  swallowed (the local keychain clear is what actually logs the user
 *  out of the app). */
export async function signOut(accessToken: string): Promise<void> {
  if (isAirgap()) return
  try {
    await fetch(`${await accountDbBase()}/auth/v1/logout`, {
      method: 'POST',
      redirect: 'error',
      headers: {
        ...anonKeyHeader(),
        Authorization: `Bearer ${accessToken}`,
      },
    })
  } catch {
    /* best-effort — ignore */
  }
}

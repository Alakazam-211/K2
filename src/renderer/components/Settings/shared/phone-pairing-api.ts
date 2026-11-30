// Phone pairing (phone-web-off, 2026-10-24): Settings → K2 Companion (the
// owner's view) and the profile modal (your own phones). Thin over the
// daemon's
//   GET  /cli/auth/devices[?mine=1] → {devices[], pairAs}
//   POST /cli/auth/device/pair-code  → {code, user, expiresAt, pairUrl, …}
//   POST /cli/auth/device/revoke     → {revoked, username}
//   GET  /cli/auth/device/pair-code/status?id= → {codeId, state, user, deviceName, sessionId}
//        (0.46.6; the fallback for the `pair_code_changed` frame)
//   POST /cli/vault/confirm/finish   → {token} (0.46.20: the owner token's
//        code on a Linux server, confirmed with an owner login's password)
// The daemon decides who a code pairs as, which logins the owner may pick,
// whether a password is needed, and every refusal; this only carries it.

import { getDaemonWs, invalidateDaemonWs, daemonHttpBase } from '@/kessel/daemon-ws'
import { cliSearchParams, withDaemonFetch } from '@/web/session-token'
import type { ServerScope } from '@/kessel/server-scope'

export interface PairedPhone {
  id: string
  username: string
  deviceId: string
  name: string
  createdAt: string
  expiresAt: string
  maxExpiresAt: string
  pairedBy: string | null
  /** 0.46.20: paired with a person's own check (true from an older server). */
  pairedWithPresence: boolean
  /** 0.46.20: paired from the owner token without this computer's own
   *  check: chat, calls and remote desktop refuse it until it pairs again. */
  pairAgain: boolean
  /** 0.46.20: the owner's own phone, kept automatically at the update. */
  grandfathered: boolean
  /** About when the phone last used its sign-in (within a day). */
  lastUsedAt: string
  current: boolean
}

export interface DaemonError {
  code: string
  hint: string
}

/** The owner token's check before a code (0.46.20): the checks this
 *  computer offers (`local-auth` / `windows-hello`: asked on the request
 *  itself; `owner-login-password`: an owner login's password, sent first). */
export interface PairConfirm {
  action: string
  secretId: string | null
  methods: string[]
  /** The owner login to name, when the server has exactly one. */
  login: string | null
  ownerLogins: number
}

/** Who a new code pairs as (the daemon's answer), or why there is none. */
export interface PairAs {
  user: string | null
  source: string | null
  needsPassword: boolean
  /** Logins the caller may pick instead (an older server's owner token). */
  choices: string[] | null
  error: DaemonError | null
  /** 0.46.20: the owner token runs this computer's own check first. */
  needsConfirm: boolean
  confirm: PairConfirm | null
}

export interface DevicesView {
  devices: PairedPhone[]
  pairAs: PairAs
}

export interface PairCode {
  code: string
  /** The code's watch handle (0.46.6; null from an older server, which
   *  then has no success state). */
  codeId: string | null
  user: string
  expiresAt: string
  expiresInSecs: number
  host: string | null
  pairUrl: string | null
}

export type Result<T> = { ok: true; value: T } | { ok: false; error: DaemonError }

function str(v: unknown): string {
  return typeof v === 'string' ? v : ''
}

export function parseError(body: unknown, status: number): DaemonError {
  if (body && typeof body === 'object') {
    const e = (body as { error?: unknown }).error
    if (e && typeof e === 'object') {
      const r = e as Record<string, unknown>
      return { code: str(r.code) || String(status), hint: str(r.hint) || str(r.message) || `HTTP ${status}` }
    }
    if (typeof e === 'string') return { code: String(status), hint: e }
  }
  return { code: String(status), hint: `HTTP ${status}` }
}

export function parseDevices(body: unknown): DevicesView {
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>
  const raw = Array.isArray(b.devices) ? b.devices : []
  const devices: PairedPhone[] = []
  for (const d of raw) {
    if (!d || typeof d !== 'object') continue
    const r = d as Record<string, unknown>
    devices.push({
      id: str(r.id),
      username: str(r.username),
      deviceId: str(r.deviceId),
      name: str(r.name),
      createdAt: str(r.createdAt),
      expiresAt: str(r.expiresAt),
      maxExpiresAt: str(r.maxExpiresAt),
      pairedBy: typeof r.pairedBy === 'string' ? r.pairedBy : null,
      pairedWithPresence: r.pairedWithPresence !== false,
      pairAgain: r.pairAgain === true,
      grandfathered: r.grandfathered === true,
      lastUsedAt: str(r.lastUsedAt),
      current: r.current === true,
    })
  }
  const pa = (b.pairAs && typeof b.pairAs === 'object' ? b.pairAs : {}) as Record<string, unknown>
  const err = pa.error && typeof pa.error === 'object' ? (pa.error as Record<string, unknown>) : null
  const choices = Array.isArray(pa.choices) ? pa.choices.filter((c): c is string => typeof c === 'string') : null
  const c = pa.confirm && typeof pa.confirm === 'object' ? (pa.confirm as Record<string, unknown>) : null
  const confirm: PairConfirm | null = c
    ? {
        action: str(c.action) || 'owner-login',
        secretId: typeof c.secretId === 'string' && c.secretId ? c.secretId : null,
        methods: Array.isArray(c.methods) ? c.methods.filter((m): m is string => typeof m === 'string') : [],
        login: typeof c.login === 'string' && c.login ? c.login : null,
        ownerLogins: typeof c.ownerLogins === 'number' ? c.ownerLogins : 0,
      }
    : null
  return {
    devices,
    pairAs: {
      user: typeof pa.user === 'string' ? pa.user : null,
      source: typeof pa.source === 'string' ? pa.source : null,
      needsPassword: pa.needsPassword === true,
      choices,
      error: err ? { code: str(err.code), hint: str(err.hint) } : null,
      needsConfirm: pa.needsConfirm === true,
      confirm,
    },
  }
}

export function parsePairCode(body: unknown): PairCode {
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>
  return {
    code: str(b.code),
    codeId: typeof b.codeId === 'string' && b.codeId ? b.codeId : null,
    user: str(b.user),
    expiresAt: str(b.expiresAt),
    expiresInSecs: typeof b.expiresInSecs === 'number' ? b.expiresInSecs : 600,
    host: typeof b.host === 'string' ? b.host : null,
    pairUrl: typeof b.pairUrl === 'string' ? b.pairUrl : null,
  }
}

async function call(
  scope: ServerScope,
  path: string,
  params: Record<string, string>,
  init: RequestInit,
): Promise<{ status: number; body: unknown }> {
  try {
    return await callOnce(scope, path, params, init)
  } catch (err) {
    // Unreachable daemon / no credentials yet: an answer, never a throw.
    const hint = err instanceof Error ? err.message : 'the server did not answer'
    return { status: 0, body: { error: { code: 'unreachable', hint: `Couldn’t reach the server: ${hint}` } } }
  }
}

async function callOnce(
  scope: ServerScope,
  path: string,
  params: Record<string, string>,
  init: RequestInit,
): Promise<{ status: number; body: unknown }> {
  const send = async (): Promise<Response> => {
    const creds = await getDaemonWs(scope)
    const q = cliSearchParams(creds.token, params).toString()
    return fetch(`${daemonHttpBase(creds)}${path}${q ? `?${q}` : ''}`, withDaemonFetch(init))
  }
  let res = await send()
  // A rotated daemon token answers 401 login_required once: re-read creds.
  if (res.status === 401 && str(parseError(await res.clone().json().catch(() => null), 401).code) === 'login_required') {
    invalidateDaemonWs()
    res = await send()
  }
  const text = await res.text()
  let body: unknown = null
  try {
    body = text ? JSON.parse(text) : null
  } catch {
    body = { error: { code: String(res.status), hint: text.slice(0, 200) } }
  }
  return { status: res.status, body }
}

/** `mine`: only the phones of the login a new code pairs as (profile modal). */
export async function fetchPairedPhones(opts: { mine: boolean; scope: ServerScope }): Promise<Result<DevicesView>> {
  const { status, body } = await call(
    opts.scope,
    '/cli/auth/devices',
    opts.mine ? { mine: '1' } : {},
    { method: 'GET' },
  )
  if (status !== 200) return { ok: false, error: parseError(body, status) }
  return { ok: true, value: parseDevices(body) }
}

export async function makePairCode(opts: {
  password?: string
  user?: string
  /** 0.46.20: the owner token's check, from {@link confirmOwnerLogin}. */
  confirmToken?: string
  scope: ServerScope
}): Promise<Result<PairCode>> {
  const payload: Record<string, string> = {}
  if (opts.password) payload.password = opts.password
  if (opts.user) payload.user = opts.user
  if (opts.confirmToken) payload.confirmToken = opts.confirmToken
  const { status, body } = await call(opts.scope, '/cli/auth/device/pair-code', {}, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  })
  if (status !== 200) return { ok: false, error: parseError(body, status) }
  return { ok: true, value: parsePairCode(body) }
}

/** 0.46.20, a server with no prompt of its own (Linux): the owner token's
 *  check before a code is an owner login's sign-in password, traded for a
 *  one-time token bound to this code's login (`secretId`, `pair:<login>`). */
export async function confirmOwnerLogin(opts: {
  secretId: string
  username?: string
  password: string
  scope: ServerScope
}): Promise<Result<string>> {
  const payload: Record<string, string> = {
    action: 'owner-login',
    secretId: opts.secretId,
    method: 'owner-login-password',
    password: opts.password,
  }
  if (opts.username) payload.username = opts.username
  const { status, body } = await call(opts.scope, '/cli/vault/confirm/finish', {}, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  })
  if (status !== 200) return { ok: false, error: parseError(body, status) }
  const tok = body && typeof body === 'object' ? str((body as Record<string, unknown>).token) : ''
  if (!tok) return { ok: false, error: { code: 'bad_answer', hint: 'the server sent no confirm token' } }
  return { ok: true, value: tok }
}

export async function revokePairedPhone(id: string, scope: ServerScope, confirmToken?: string): Promise<Result<string>> {
  const { status, body } = await call(scope, '/cli/auth/device/revoke', {}, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(confirmToken ? { id, confirmToken } : { id }),
  })
  if (status !== 200) return { ok: false, error: parseError(body, status) }
  return { ok: true, value: id }
}

/** 0.46.20: the owner keeps a phone paired from the owner token (the
 *  daemon runs this computer's own check on the request, or takes
 *  `confirmToken` from {@link confirmOwnerLogin} on a Linux server). */
export async function keepPairedPhone(id: string, scope: ServerScope, confirmToken?: string): Promise<Result<string>> {
  const { status, body } = await call(scope, '/cli/auth/device/keep', {}, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(confirmToken ? { id, confirmToken } : { id }),
  })
  if (status !== 200) return { ok: false, error: parseError(body, status) }
  return { ok: true, value: id }
}

/** One code's state (0.46.6), from `GET /cli/auth/device/pair-code/status`
 *  or a `pair_code_changed` frame. */
export interface PairCodeStatus {
  codeId: string
  state: 'pending' | 'paired' | 'expired' | 'void'
  user: string
  deviceName: string | null
  sessionId: string | null
}

const CODE_STATES = new Set(['pending', 'paired', 'expired', 'void'])

export function parsePairCodeStatus(body: unknown): PairCodeStatus | null {
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>
  if (typeof b.codeId !== 'string' || typeof b.state !== 'string' || !CODE_STATES.has(b.state)) return null
  return {
    codeId: b.codeId,
    state: b.state as PairCodeStatus['state'],
    user: str(b.user),
    deviceName: typeof b.deviceName === 'string' ? b.deviceName : null,
    sessionId: typeof b.sessionId === 'string' ? b.sessionId : null,
  }
}

/** The fallback for the `pair_code_changed` frame: one code's state, for
 *  the caller that minted it. */
export async function fetchPairCodeStatus(codeId: string, scope: ServerScope): Promise<Result<PairCodeStatus>> {
  const { status, body } = await call(scope, '/cli/auth/device/pair-code/status', { id: codeId }, { method: 'GET' })
  if (status !== 200) return { ok: false, error: parseError(body, status) }
  const parsed = parsePairCodeStatus(body)
  if (!parsed) return { ok: false, error: { code: 'bad_answer', hint: 'the server sent an unreadable code status' } }
  return { ok: true, value: parsed }
}

/** Seconds left until `expiresAt` at `nowMs` (never negative). */
export function secondsLeft(expiresAt: string, nowMs: number): number {
  const t = Date.parse(expiresAt)
  if (Number.isNaN(t)) return 0
  return Math.max(0, Math.floor((t - nowMs) / 1000))
}

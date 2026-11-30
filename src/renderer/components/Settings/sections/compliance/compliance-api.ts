// Settings → Logs → Compliance: typed bindings for `/cli/compliance/*` and
// the card's check shape. Thin client: the daemon collects the evidence,
// applies the role filter and staleness, and
// owns every status; this file reads that truth and sends the two gestures
// (run the checks, turn collection on).
//
// Ids go in the query string (`check?id=`, `evidence?id=`): the daemon's
// route policy matches exact paths only.
//
// The card is held in memory only. Nothing here writes card or evidence JSON
// to localStorage, sessionStorage, IndexedDB or the Cache API.
//
// `ComplianceClient` is the seam the page reads through:
// `httpComplianceClientOn(scope)` talks to the server `scope` names (Settings
// passes the server the window shows); `fixtureComplianceClient` (compliance-
// fixtures.ts) serves the dev fixtures with no daemon.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { httpStatusOf, errorMessage } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'

// ── Route JSON ───────────────────────────────────────────────────────────

/** Three statuses; there is no `n/a`. */
export type ComplianceStatus = 'pass' | 'gap' | 'unknown'

export type ComplianceAreaId =
  | 'access'
  | 'change'
  | 'logging'
  | 'backups'
  | 'patching'
  | 'encryption'
  | 'availability'
  | 'agents'
  | 'vendors'

/** Who looks after a check. Self-hosted: every check is
 *  `platform`; rented: `alakazam` or `client`. */
export type ComplianceOwnerLabel = 'platform' | 'alakazam' | 'client' | 'operator' | 'inherited'

export type ComplianceSubjectKind = 'server' | 'login' | 'agent' | 'tool' | 'store' | 'grant' | 'vendor'

export type ComplianceViewerRole = 'owner' | 'admin' | 'member' | 'agent'

/** One line of a check: per agent, per store, per grant. */
export interface ComplianceItem {
  subjectKind: ComplianceSubjectKind
  subjectId: string
  subjectName: string
  status: ComplianceStatus
  reason: string
  /** Own-line fixes and per-item fixes; else the check's fix applies. */
  fix?: string | null
  selfReported?: boolean
  /** The item's own evidence when it differs from the check's. */
  evidenceId?: string | null
}

/** One check. Times are RFC 3339 UTC with `Z`. */
export interface ComplianceCheck {
  id: string
  area: ComplianceAreaId
  /** `setup` | `use` | `build` for Agents; null elsewhere. */
  group: string | null
  title: string
  status: ComplianceStatus
  reason: string
  /** Every gap has one. */
  fix: string | null
  ownerLabel: ComplianceOwnerLabel
  criteria: string[]
  evidenceId: string | null
  relatedEvidenceIds?: string[]
  collectedAt: string | null
  /** `<collector>@<version>`, e.g. `access.grants@1`. */
  collector: string
  staleAfter: string | null
  selfReported: boolean
  /** Always "unsigned snapshot" for now. */
  label: string
  items: ComplianceItem[]
}

export interface ComplianceStatusCounts {
  pass: number
  gap: number
  unknown: number
}

export interface ComplianceAreaResult {
  area: ComplianceAreaId
  title: string
  status: ComplianceStatus
  why: string
  counts: ComplianceStatusCounts
  checks: ComplianceCheck[]
}

export interface ComplianceFailedCollector {
  /** `<collector>@<version>`, matching `ComplianceCheck.collector`. */
  collector: string
  /** Short code + message from the fixed code list (R-9). */
  error: string
}

/** The latest run, as the card shows it. */
export interface ComplianceRun {
  runId: string
  trigger: 'schedule' | 'startup' | 'manual'
  state: 'running' | 'ok' | 'partial' | 'failed'
  startedAt: string
  finishedAt: string | null
  collectorsOk: number
  collectorsFailed: number
  /** Collectors in this run; with `collectorsOk + collectorsFailed` it gives
   *  "Checking… 12 of 24" while `state` is `running`. */
  collectorsTotal?: number
  /** Which collectors failed, so "1 collector failed" can filter the card
   *  to the checks they affected. */
  failedCollectors?: ComplianceFailedCollector[]
  /** Run-log warnings for the last-run line (1 GiB store, `-wal` over
   *  256 MiB). */
  warnings?: string[]
  /** False for an on-demand run while collection is off: the results were
   *  not saved (off by default). Absent = saved. */
  persisted?: boolean
}

export interface ComplianceViewer {
  role: ComplianceViewerRole
  /** `server`: the whole card; `own`: a Member's or agent's own lines. */
  scope: 'server' | 'own'
}

/** `GET /cli/compliance/card`. */
export interface ComplianceCard {
  server: string
  serverId: string
  asOf: string
  banner: string
  /** Whether this server collects and keeps compliance evidence. Off by
   *  default. Absent from an older body = on. */
  enabled?: boolean
  viewer: ComplianceViewer
  /** `unknown`: the login store is missing and logins were used here; the
   *  card makes no claim that needs "self-hosted". */
  ownerSplit: 'self' | 'hosted' | 'unknown'
  /** What the owner split can't tell apart (the server's own words). Absent
   *  from an older body. */
  notCovered?: string[]
  /** Why the server reads hosted when the reason is a fault (the login
   *  store missing or unreadable); the server's own words. Absent from an
   *  older body. */
  ownerSplitNote?: string | null
  lastRun: ComplianceRun | null
  summary: ComplianceStatusCounts
  areas: ComplianceAreaResult[]
}

/** `GET /cli/compliance/evidence?id=<id>[&raw=1]`. */
export interface ComplianceEvidence {
  id: string
  collector: string
  runId: string
  query: string
  source: { kind: 'file' | 'table' | 'route' | 'function' | 'command' | 'constant'; ref: string }
  collectedAt: string
  staleAfter: string
  outcome: 'ok' | 'failed' | 'timeout' | 'unavailable'
  /** Set when `outcome` isn't ok. The drawer shows it. */
  error?: string | null
  label: string
  selfReported: boolean
  rawSha256: string | null
  rawSize: number | null
  rawMediaType: string | null
  redactions: string[]
  /** Null for a Member or agent. */
  facts: unknown
  /** Only with `&raw=1`, Owner and Admin. */
  raw?: string | null
  /** Why raw is absent for a Member or agent. */
  rawNote?: string
}

/** `POST /cli/compliance/run` → 202. While collection is off the run
 *  is on demand and not saved (`persist: false`); the daemon answers with the
 *  results in `card`, which the page holds in memory only. */
export interface ComplianceRunStarted {
  runId: string
  state: 'running' | 'ok' | 'partial' | 'failed'
  scope: string
  persisted?: boolean
  card?: ComplianceCard
}

// ── Results ──────────────────────────────────────────────────────────────

export type ComplianceRead<T> =
  | { kind: 'ok'; value: T }
  /** 404: an older server without the routes, or an id the viewer can't see
   *  (the same body by design). */
  | { kind: 'not-found' }
  | { kind: 'forbidden'; message: string }
  /** The request never got an answer: the server can't be reached. */
  | { kind: 'unreachable'; message: string }
  | { kind: 'error'; status: number; message: string }

export interface ComplianceClient {
  getCard(opts?: { signal?: AbortSignal }): Promise<ComplianceRead<ComplianceCard>>
  getCheck(id: string, opts?: { signal?: AbortSignal }): Promise<ComplianceRead<ComplianceCheck>>
  getEvidence(id: string, opts?: { raw?: boolean; signal?: AbortSignal }): Promise<ComplianceRead<ComplianceEvidence>>
  /** `check`: one check id, else every check. `persist: false` while
   *  collection is off: an on-demand run whose results aren't saved. */
  run(opts?: { check?: string; persist?: boolean }): Promise<ComplianceRead<ComplianceRunStarted>>
  /** Turn collection on (Owner). */
  setEnabled(enabled: boolean): Promise<ComplianceRead<{ enabled: boolean }>>
  /** The clock the card is read against (staleness, ages). A fixture keeps
   *  the time it was shot at. */
  now(): number
}

// ── HTTP client ──────────────────────────────────────────────────────────

export const COMPLIANCE_ROUTES = {
  card: 'compliance/card',
  check: 'compliance/check',
  evidence: 'compliance/evidence',
  run: 'compliance/run',
  // Route name to confirm: the switch's route isn't settled yet (off by
  // default). Assumed POST {"enabled": true}.
  settings: 'compliance/settings',
} as const

function isAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === 'AbortError'
}

const isObject = (v: unknown): v is Record<string, unknown> => v !== null && typeof v === 'object' && !Array.isArray(v)

/** A body the card can be drawn from: areas of checks with items, a viewer
 *  and a summary. Anything else is an error, never a half-drawn card. */
export function isComplianceCard(v: unknown): v is ComplianceCard {
  if (!isObject(v) || !Array.isArray(v.areas) || !isObject(v.viewer) || typeof v.viewer.role !== 'string' || !isObject(v.summary)) return false
  if (v.lastRun !== null && v.lastRun !== undefined && !isObject(v.lastRun)) return false
  return v.areas.every((a) => isObject(a) && Array.isArray(a.checks) && a.checks.every(isComplianceCheck))
}

export function isComplianceCheck(v: unknown): v is ComplianceCheck {
  return isObject(v) && typeof v.id === 'string' && typeof v.status === 'string' && Array.isArray(v.items)
}

export function isComplianceEvidence(v: unknown): v is ComplianceEvidence {
  return isObject(v) && typeof v.id === 'string' && typeof v.collectedAt === 'string' && isObject(v.source)
}

function isRunStarted(v: unknown): v is ComplianceRunStarted {
  return isObject(v) && typeof v.runId === 'string' && (v.card === undefined || isComplianceCard(v.card))
}

function isEnabledBody(v: unknown): v is { enabled: boolean } {
  return isObject(v) && typeof v.enabled === 'boolean'
}

const UNEXPECTED = 'The server’s answer wasn’t a report card this page can read.'

/** One daemon answer, sorted by what the page does with it. Never throws
 *  except for an abort, which the caller started. `valid` checks the body's
 *  shape before the page draws from it. */
export async function readCompliance<T>(call: () => Promise<unknown>, valid: (v: unknown) => v is T, signal?: AbortSignal): Promise<ComplianceRead<T>> {
  try {
    const value = await call()
    return valid(value) ? { kind: 'ok', value } : { kind: 'error', status: 200, message: UNEXPECTED }
  } catch (err) {
    if (signal?.aborted || isAbortError(err)) throw err
    const status = httpStatusOf(err)
    const message = errorMessage(err)
    if (status === null) return { kind: 'unreachable', message }
    if (status === 404) return { kind: 'not-found' }
    if (status === 403) return { kind: 'forbidden', message }
    return { kind: 'error', status, message }
  }
}

/** The client for one server. Every call goes to `scope`, never to another
 *  server. */
export const httpComplianceClientOn = (scope: ServerScope): ComplianceClient => ({
  getCard(opts) {
    return readCompliance(
      () => daemonCliGet<unknown>(scope, COMPLIANCE_ROUTES.card, undefined, { signal: opts?.signal }),
      isComplianceCard,
      opts?.signal,
    )
  },
  getCheck(id, opts) {
    return readCompliance(
      () => daemonCliGet<unknown>(scope, COMPLIANCE_ROUTES.check, { id }, { signal: opts?.signal }),
      isComplianceCheck,
      opts?.signal,
    )
  },
  getEvidence(id, opts) {
    return readCompliance(
      () =>
        daemonCliGet<unknown>(
          scope,
          COMPLIANCE_ROUTES.evidence,
          { id, raw: opts?.raw ? 1 : undefined },
          { signal: opts?.signal },
        ),
      isComplianceEvidence,
      opts?.signal,
    )
  },
  run(opts) {
    const body: { check?: string; persist?: boolean } = {}
    if (opts?.check) body.check = opts.check
    if (opts?.persist === false) body.persist = false
    return readCompliance(() => daemonCliPost<unknown>(scope, COMPLIANCE_ROUTES.run, body), isRunStarted)
  },
  setEnabled(enabled) {
    return readCompliance(() => daemonCliPost<unknown>(scope, COMPLIANCE_ROUTES.settings, { enabled }), isEnabledBody)
  },
  now: () => Date.now(),
})

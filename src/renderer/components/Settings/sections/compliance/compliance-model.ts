// The report card's view model (build-k5-report-card-r0-v1 §7.3): pure
// functions over the card JSON. The daemon owns every status and applies
// staleness on read (§3.4); the page applies the same rule again against its
// own clock, so a card left open past an item's window never shows a stale
// pass. Area roll-ups and the filter counts follow what is shown.

import type { SettingsSection } from '@/stores/settings'
import type {
  ComplianceAreaResult,
  ComplianceCard,
  ComplianceCheck,
  ComplianceStatus,
  ComplianceStatusCounts,
} from './compliance-api'
import { GROUP_TITLE } from './compliance-copy'

const RANK: Record<ComplianceStatus, number> = { pass: 0, unknown: 1, gap: 2 }

/** Worst of (gap > unknown > pass). Nothing to roll up reads pass (§3.5). */
export function worstStatus(statuses: readonly ComplianceStatus[]): ComplianceStatus {
  let worst: ComplianceStatus = 'pass'
  for (const s of statuses) if (RANK[s] > RANK[worst]) worst = s
  return worst
}

function ms(value: string | null | undefined): number | null {
  if (!value) return null
  const t = Date.parse(value)
  return Number.isNaN(t) ? null : t
}

const HOUR_MS = 3_600_000

export function isStale(staleAfter: string | null | undefined, now: number): boolean {
  const t = ms(staleAfter)
  return t !== null && now > t
}

/** Whole hours, at least 1. */
function hours(n: number): number {
  return Math.max(1, Math.round(n / HOUR_MS))
}

/** How old the evidence is and the window it had, in hours, or null when the
 *  times aren't both readable. */
export function staleHours(
  collectedAt: string | null | undefined,
  staleAfter: string | null | undefined,
  now: number,
): { age: number; limit: number } | null {
  const c = ms(collectedAt)
  const s = ms(staleAfter)
  if (c === null || s === null) return null
  return { age: hours(now - c), limit: hours(s - c) }
}

/** §3.4's reason for a check past its window. */
export function staleReason(check: Pick<ComplianceCheck, 'collectedAt' | 'staleAfter'>, now: number): string {
  const h = staleHours(check.collectedAt, check.staleAfter, now)
  return h
    ? `Evidence is ${h.age} h old (limit ${h.limit} h). Run the checks again.`
    : 'Evidence is past its window. Run the checks again.'
}

/** A check as shown: past its window it reads unknown, with every item. */
export function effectiveCheck(check: ComplianceCheck, now: number): ComplianceCheck {
  if (!isStale(check.staleAfter, now)) return check
  const reason = staleReason(check, now)
  return {
    ...check,
    status: 'unknown',
    reason,
    items: check.items.map((it) => ({ ...it, status: 'unknown' as const, reason })),
  }
}

export interface CheckGroupView {
  kind: 'group'
  id: string
  title: string
  checks: ComplianceCheck[]
}

export interface CheckView {
  kind: 'check'
  check: ComplianceCheck
}

export interface AreaView {
  area: ComplianceAreaResult['area']
  title: string
  status: ComplianceStatus
  why: string
  /** Checks with no group first, then each group in card order. */
  entries: Array<CheckView | CheckGroupView>
  checks: ComplianceCheck[]
}

export function groupTitle(id: string): string {
  return GROUP_TITLE[id] ?? id
}

export function areaView(area: ComplianceAreaResult, now: number): AreaView {
  const checks = area.checks.map((c) => effectiveCheck(c, now))
  const status = worstStatus(checks.map((c) => c.status))
  const loose: CheckView[] = []
  const groups = new Map<string, CheckGroupView>()
  for (const check of checks) {
    if (!check.group) {
      loose.push({ kind: 'check', check })
      continue
    }
    let g = groups.get(check.group)
    if (!g) {
      g = { kind: 'group', id: check.group, title: groupTitle(check.group), checks: [] }
      groups.set(check.group, g)
    }
    g.checks.push(check)
  }
  // The daemon's line holds while its status does; a status the page moved
  // (staleness) takes the reason of the first check that set it.
  const why = status === area.status ? area.why : (checks.find((c) => c.status === status)?.reason ?? area.why)
  return { area: area.area, title: area.title, status, why, entries: [...loose, ...groups.values()], checks }
}

export function cardView(card: ComplianceCard, now: number): AreaView[] {
  return card.areas.map((a) => areaView(a, now))
}

export function countStatuses(areas: readonly AreaView[]): ComplianceStatusCounts {
  const counts: ComplianceStatusCounts = { pass: 0, gap: 0, unknown: 0 }
  for (const a of areas) for (const c of a.checks) counts[c.status] += 1
  return counts
}

/** The owner column shows only when the card has more than one value (§3.7). */
export function ownerColumnShown(card: ComplianceCard): boolean {
  const labels = new Set<string>()
  for (const a of card.areas) for (const c of a.checks) labels.add(c.ownerLabel)
  return labels.size > 1
}

// ── Filters (§7.3) ───────────────────────────────────────────────────────

export type ComplianceFilter = 'all' | 'gap' | 'unknown'

/** The status filter, or the failed-collector filter (the Segmented then
 *  shows no choice). */
export type CardFilter = { kind: 'status'; status: ComplianceFilter } | { kind: 'collector'; collectors: string[] }

export function checkMatches(check: ComplianceCheck, filter: CardFilter): boolean {
  if (filter.kind === 'collector') return filter.collectors.includes(check.collector)
  return filter.status === 'all' || check.status === filter.status
}

export function filterAreas(areas: readonly AreaView[], filter: CardFilter): AreaView[] {
  if (filter.kind === 'status' && filter.status === 'all') return [...areas]
  const out: AreaView[] = []
  for (const a of areas) {
    const entries: AreaView['entries'] = []
    for (const e of a.entries) {
      if (e.kind === 'check') {
        if (checkMatches(e.check, filter)) entries.push(e)
      } else {
        const checks = e.checks.filter((c) => checkMatches(c, filter))
        if (checks.length > 0) entries.push({ ...e, checks })
      }
    }
    if (entries.length > 0) out.push({ ...a, entries })
  }
  return out
}

// ── Rows ─────────────────────────────────────────────────────────────────

/** One accessible name per row (§7.3): "Access, gap: 5 standing grants …". */
export function rowName(title: string, status: ComplianceStatus, reason: string): string {
  return `${title}, ${status}: ${reason}`
}

/** "Checking… 12 of 24" while a run is going, else null. */
export function runProgress(card: ComplianceCard | null): { done: number; total: number | null } | null {
  const run = card?.lastRun
  if (!run || run.state !== 'running') return null
  return { done: run.collectorsOk + run.collectorsFailed, total: run.collectorsTotal ?? null }
}

export function collectionOff(card: ComplianceCard | null): boolean {
  return card?.enabled === false
}

export function resultsNotSaved(card: ComplianceCard | null): boolean {
  return card?.lastRun?.persisted === false
}

export function failedCollectors(card: ComplianceCard | null): string[] {
  return card?.lastRun?.failedCollectors?.map((f) => f.collector) ?? []
}

/** The Settings home chip's count: gaps in the viewer's card, only while
 *  collection is on (§7.5; off by default, Rosson 11-25). */
export function chipGapCount(card: ComplianceCard | null, now: number): number {
  if (!card || collectionOff(card)) return 0
  return countStatuses(cardView(card, now)).gap
}

// ── Fix lines that name a Settings page (§7.3, §7.4) ──────────────────────

/** The pages a fix may name, by the words after "Settings →". */
const FIX_PAGES: ReadonlyArray<{ words: RegExp; section: SettingsSection }> = [
  { words: /^General\b/, section: 'general' },
  { words: /^(Workspaces \/ Agents|Agents)\b/, section: 'projects' },
  { words: /^Access → Admin Access\b/, section: 'k2-access' },
  { words: /^Access → User Access\b/, section: 'people' },
  { words: /^Access → API Keys\b/, section: 'api-tokens' },
  { words: /^Access → Vault\b/, section: 'vault' },
  { words: /^Access → Permission Cards\b/, section: 'permission-cards' },
  { words: /^Network → Tunnel\b|^Connect\b/, section: 'k2-connect' },
  { words: /^Network → Custom Domains\b/, section: 'domains' },
  { words: /^Cores → Apps\b/, section: 'skin-access' },
  { words: /^Cores → Compute\b/, section: 'compute' },
  { words: /^Logs → Compliance\b/, section: 'compliance' },
]

export interface FixParts {
  before: string
  link: { text: string; section: SettingsSection } | null
  after: string
}

/** Split a fix line around the Settings page it names, if it names one this
 *  client has. "Settings → Agents" becomes a link to that page. */
export function fixParts(fix: string): FixParts {
  const at = fix.indexOf('Settings → ')
  if (at < 0) return { before: fix, link: null, after: '' }
  const rest = fix.slice(at + 'Settings → '.length)
  for (const page of FIX_PAGES) {
    const m = page.words.exec(rest)
    if (!m) continue
    const text = `Settings → ${m[0]}`
    return { before: fix.slice(0, at), link: { text, section: page.section }, after: rest.slice(m[0].length) }
  }
  return { before: fix, link: null, after: '' }
}

// The report card's view model: roll-up, staleness, filters, the location,
// fix links.

import { describe, expect, it } from 'vitest'
import {
  areaView,
  chipGapCount,
  effectiveCheck,
  filterAreas,
  fixParts,
  ownerColumnShown,
  rowName,
  runProgress,
  staleReason,
  worstStatus,
} from './compliance-model'
import { complianceHref, parseComplianceHref } from './compliance-location'
import type { ComplianceAreaResult, ComplianceCard, ComplianceCheck } from './compliance-api'

const H = 3_600_000
const T0 = Date.parse('2026-11-26T03:12:04Z')

function check(over: Partial<ComplianceCheck> = {}): ComplianceCheck {
  return {
    id: 'access.standing_grants',
    area: 'access',
    group: null,
    title: 'Standing grants have an expiry or a review',
    status: 'pass',
    reason: 'No standing grants.',
    fix: null,
    ownerLabel: 'platform',
    criteria: ['CC6.3'],
    evidenceId: 'ev_1',
    collectedAt: new Date(T0).toISOString(),
    collector: 'access.grants@1',
    staleAfter: new Date(T0 + 26 * H).toISOString(),
    selfReported: false,
    label: 'unsigned snapshot',
    items: [],
    ...over,
  }
}

function area(checks: ComplianceCheck[], status: ComplianceAreaResult['status'] = 'pass'): ComplianceAreaResult {
  return { area: 'access', title: 'Access', status, why: 'server line', counts: { pass: 0, gap: 0, unknown: 0 }, checks }
}

describe('roll-up (as the page shows it)', () => {
  it('gap > unknown > pass; nothing to roll up is pass, never n/a', () => {
    expect(worstStatus(['pass', 'unknown', 'gap'])).toBe('gap')
    expect(worstStatus(['pass', 'unknown'])).toBe('unknown')
    expect(worstStatus([])).toBe('pass')
  })

  it('an area is the worst of its checks', () => {
    const v = areaView(area([check(), check({ id: 'b', status: 'unknown', reason: 'no source' })], 'unknown'), T0)
    expect(v.status).toBe('unknown')
    expect(v.why).toBe('server line')
  })
})

describe('staleness on read', () => {
  it('a check past its window reads unknown with the staleness reason, and so do its items', () => {
    const c = check({ items: [{ subjectKind: 'grant', subjectId: 'g', subjectName: 'g', status: 'pass', reason: 'ok' }] })
    const now = T0 + 31 * H
    const e = effectiveCheck(c, now)
    expect(e.status).toBe('unknown')
    expect(e.reason).toBe('Evidence is 31 h old (limit 26 h). Run the checks again.')
    expect(e.items[0].status).toBe('unknown')
    expect(staleReason(c, now)).toBe(e.reason)
  })

  it('inside its window it is untouched', () => {
    const c = check({ status: 'gap' })
    expect(effectiveCheck(c, T0 + 25 * H)).toBe(c)
  })

  it('a stale area takes its reason from the check that moved it', () => {
    const v = areaView(area([check()], 'pass'), T0 + 30 * H)
    expect(v.status).toBe('unknown')
    expect(v.why).toMatch(/^Evidence is 30 h old/)
  })
})

describe('filters', () => {
  const areas = [
    areaView(
      area([
        check({ id: 'a', status: 'gap', collector: 'x@1' }),
        check({ id: 'b', status: 'unknown', collector: 'y@1' }),
        check({ id: 'c', group: 'setup', status: 'gap', collector: 'y@1' }),
      ]),
      T0,
    ),
  ]
  const ids = (f: Parameters<typeof filterAreas>[1]): string[] =>
    filterAreas(areas, f).flatMap((a) => a.entries.flatMap((e) => (e.kind === 'check' ? [e.check.id] : e.checks.map((c) => c.id))))

  it('by status, through groups', () => {
    expect(ids({ kind: 'status', status: 'all' })).toEqual(['a', 'b', 'c'])
    expect(ids({ kind: 'status', status: 'gap' })).toEqual(['a', 'c'])
    expect(ids({ kind: 'status', status: 'unknown' })).toEqual(['b'])
  })

  it('by failed collector', () => {
    expect(ids({ kind: 'collector', collectors: ['y@1'] })).toEqual(['b', 'c'])
  })
})

describe('the location carries the filter', () => {
  it('round-trips compliance, ?filter= and ?collector=', () => {
    expect(complianceHref({ filter: 'all', collectors: null })).toBe('compliance')
    expect(complianceHref({ filter: 'gap', collectors: null })).toBe('compliance?filter=gap')
    expect(parseComplianceHref('compliance?filter=gap')).toEqual({ filter: 'gap', collectors: null })
    expect(parseComplianceHref('compliance?filter=nonsense')).toEqual({ filter: 'all', collectors: null })
    const href = complianceHref({ filter: 'all', collectors: ['agents.privilege@1'] })
    expect(parseComplianceHref(href)).toEqual({ filter: 'all', collectors: ['agents.privilege@1'] })
  })
})

describe('rows and the card', () => {
  const card = (over: Partial<ComplianceCard> = {}): ComplianceCard => ({
    server: 'server-01',
    serverId: '3f9a0c7d21b84e65',
    asOf: new Date(T0).toISOString(),
    banner: '',
    viewer: { role: 'admin', scope: 'server' },
    ownerSplit: 'self',
    lastRun: null,
    summary: { pass: 0, gap: 1, unknown: 0 },
    areas: [area([check({ status: 'gap', fix: 'Fix it.' })], 'gap')],
    ...over,
  })

  it('one accessible name: "<title>, <status>: <reason>"', () => {
    expect(rowName('Access', 'gap', '5 standing grants have no expiry or review')).toBe('Access, gap: 5 standing grants have no expiry or review')
  })

  it('owner column only with more than one value', () => {
    expect(ownerColumnShown(card())).toBe(false)
    expect(ownerColumnShown(card({ areas: [area([check(), check({ id: 'b', ownerLabel: 'client' })])] }))).toBe(true)
  })

  it('run progress only while running', () => {
    const run = { runId: 'r', trigger: 'manual' as const, startedAt: '', finishedAt: null, collectorsOk: 10, collectorsFailed: 2, collectorsTotal: 24 }
    expect(runProgress(card({ lastRun: { ...run, state: 'running' } }))).toEqual({ done: 12, total: 24 })
    expect(runProgress(card({ lastRun: { ...run, state: 'ok' } }))).toBeNull()
  })

  it('the chip counts gaps only while collection is on (bite: dropping the off check fails here)', () => {
    expect(chipGapCount(card(), T0)).toBe(1)
    expect(chipGapCount(card({ enabled: true }), T0)).toBe(1)
    expect(chipGapCount(card({ enabled: false }), T0)).toBe(0)
    expect(chipGapCount(null, T0)).toBe(0)
  })
})

describe('fix lines name Settings pages', () => {
  it('"Settings → Agents" links to Workspaces / Agents', () => {
    expect(fixParts("Review each standing grant in Settings → Agents and turn off what isn't needed.")).toEqual({
      before: 'Review each standing grant in ',
      link: { text: 'Settings → Agents', section: 'projects' },
      after: " and turn off what isn't needed.",
    })
  })

  it('a two-step path and a page this client lacks', () => {
    expect(fixParts('Review it in Settings → Access → Vault.').link).toEqual({ text: 'Settings → Access → Vault', section: 'vault' })
    expect(fixParts('Turn on MFA in Settings → Access → Sign-in.').link).toBeNull()
    expect(fixParts('Keep each vendor’s report on file.').link).toBeNull()
  })

  it('guard: the server handle page is linked by its new name and by its old one', () => {
    for (const name of ['Server handle', 'Tunnel']) {
      const p = fixParts(`Turn off public sign-in in Settings → Network → ${name} → Policies.`)
      expect(p.link, name).toEqual({ text: `Settings → Network → ${name}`, section: 'k2-connect' })
      expect(p.after, name).toBe(' → Policies.')
    }
  })
})

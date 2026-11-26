// Where the Compliance page is, as a Settings location: `compliance`,
// `compliance?filter=gap`, `compliance?filter=unknown` or
// `compliance?collector=<id>` (build-k5-report-card-r0-v1 §7.3: "The URL
// carries the filter"). Settings has no address bar of its own, so the
// location lives here, in memory: the home chip opens it filtered, and the
// filter row writes it. Never browser storage (§2.8, T-UI-14).
//
// The data source sits beside it: the window's server, or one of the §7.8
// dev fixtures (dev builds pick one on the page; tests set it here).

import { create } from 'zustand'
import type { ComplianceFilter } from './compliance-model'
import type { ComplianceFixtureName } from './compliance-fixtures'

export const COMPLIANCE_SECTION = 'compliance'

export interface ComplianceLocation {
  filter: ComplianceFilter
  /** The failed-collector filter: the collectors whose checks to show. */
  collectors: string[] | null
}

const FILTERS: readonly ComplianceFilter[] = ['all', 'gap', 'unknown']

export function complianceHref(loc: ComplianceLocation): string {
  if (loc.collectors && loc.collectors.length > 0) {
    const q = new URLSearchParams()
    for (const c of loc.collectors) q.append('collector', c)
    return `${COMPLIANCE_SECTION}?${q.toString()}`
  }
  return loc.filter === 'all' ? COMPLIANCE_SECTION : `${COMPLIANCE_SECTION}?filter=${loc.filter}`
}

export function parseComplianceHref(href: string): ComplianceLocation {
  const q = href.indexOf('?')
  const params = new URLSearchParams(q < 0 ? '' : href.slice(q + 1))
  const collectors = params.getAll('collector').filter(Boolean)
  if (collectors.length > 0) return { filter: 'all', collectors }
  const f = params.get('filter')
  const filter = FILTERS.find((x) => x === f) ?? 'all'
  return { filter, collectors: null }
}

interface LocationState {
  href: string
  go: (href: string) => void
}

export const useComplianceLocation = create<LocationState>((set) => ({
  href: COMPLIANCE_SECTION,
  go: (href) => set({ href }),
}))

interface SourceState {
  /** null: the window's server. */
  fixture: ComplianceFixtureName | null
  setFixture: (fixture: ComplianceFixtureName | null) => void
}

export const useComplianceSource = create<SourceState>((set) => ({
  fixture: null,
  setFixture: (fixture) => set({ fixture }),
}))

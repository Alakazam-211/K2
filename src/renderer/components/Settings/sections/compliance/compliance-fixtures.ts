// The report card's dev fixtures (build-k5-report-card-r0-v1 §7.8), so every
// state can be shot in the Terminal and Glass themes without a live daemon.
// The JSON lives in `__fixtures__/` (the renderer's fixture convention, as in
// FileViewerPane/__fixtures__); each file is one route body plus the evidence
// it cites and the clock it was shot at. Loaded on demand: a build only
// fetches one when a dev picks it on the page.
//
// `fixtureComplianceClient` answers the same calls as the HTTP client from a
// fixture held in memory. Names in fixtures are neutral (`server-01`,
// `alex`, `dana`; §7.7 rule 12).

import type {
  ComplianceCard,
  ComplianceClient,
  ComplianceEvidence,
  ComplianceRead,
  ComplianceRunStarted,
} from './compliance-api'

export const COMPLIANCE_FIXTURE_NAMES = [
  'expected-current-build',
  'never-run',
  'running',
  'stale',
  'failed-collector',
  'member',
  'member-no-agents',
  'off',
  'off-with-on-demand-result',
] as const

export type ComplianceFixtureName = (typeof COMPLIANCE_FIXTURE_NAMES)[number]

export interface ComplianceFixture {
  fixture: ComplianceFixtureName
  /** What the fixture shows, for whoever shoots it. */
  shows: string
  /** The clock the card is read against (RFC 3339). */
  now: string
  card: ComplianceCard
  evidence: Record<string, ComplianceEvidence>
  /** The results an on-demand run gives while collection is off. */
  onDemand?: ComplianceCard
}

const LOADERS = import.meta.glob<ComplianceFixture>('./__fixtures__/*.json', { import: 'default' })

export async function loadComplianceFixture(name: ComplianceFixtureName): Promise<ComplianceFixture> {
  const load = LOADERS[`./__fixtures__/${name}.json`]
  if (!load) throw new Error(`no compliance fixture ${name}`)
  return structuredClone(await load())
}

const ok = <T>(value: T): ComplianceRead<T> => ({ kind: 'ok', value })

/** How far one card read moves a fixture's run along, in collectors. */
const RUN_STEP = 6

/** A client over one fixture: a name (loaded on first call) or the fixture
 *  itself. Its state (a run, the switch) lives in this client only. */
export function fixtureComplianceClient(source: ComplianceFixtureName | ComplianceFixture): ComplianceClient {
  let held: ComplianceFixture | null = typeof source === 'string' ? null : structuredClone(source)
  const fixture = async (): Promise<ComplianceFixture> => {
    if (!held) held = await loadComplianceFixture(source as ComplianceFixtureName)
    return held
  }
  const elevated = (card: ComplianceCard): boolean => card.viewer.role === 'owner' || card.viewer.role === 'admin'
  return {
    async getCard() {
      const fx = await fixture()
      const run = fx.card.lastRun
      const value = structuredClone(fx.card)
      // A run started from the page moves on with each read, as the
      // daemon's would.
      if (run && run.state === 'running' && run.runId.startsWith('cr_dev')) {
        const total = run.collectorsTotal ?? 24
        run.collectorsOk = Math.min(total, run.collectorsOk + RUN_STEP)
        if (run.collectorsOk >= total) {
          run.state = 'ok'
          run.finishedAt = fx.now
        }
      }
      return ok(value)
    },
    async getCheck(id) {
      const fx = await fixture()
      for (const a of fx.card.areas) for (const c of a.checks) if (c.id === id) return ok(structuredClone(c))
      return { kind: 'not-found' }
    },
    async getEvidence(id, opts) {
      const fx = await fixture()
      const ev = fx.evidence[id]
      if (!ev) return { kind: 'not-found' }
      const copy = structuredClone(ev)
      if (!opts?.raw || !elevated(fx.card)) delete copy.raw
      return ok(copy)
    },
    async run(opts) {
      const fx = await fixture()
      if (!elevated(fx.card)) return { kind: 'forbidden', message: 'admin_only' }
      const scope = opts?.check ?? 'all'
      if (fx.card.enabled === false) {
        const card = structuredClone(fx.onDemand ?? fx.card)
        const started: ComplianceRunStarted = { runId: card.lastRun?.runId ?? 'cr_dev_ondemand', state: 'ok', scope, persisted: false, card }
        return ok(started)
      }
      const prev = fx.card.lastRun
      fx.card.lastRun = {
        runId: 'cr_dev_run',
        trigger: 'manual',
        state: 'running',
        startedAt: fx.now,
        finishedAt: null,
        collectorsOk: 0,
        collectorsFailed: 0,
        collectorsTotal: prev?.collectorsTotal ?? 24,
        failedCollectors: [],
        warnings: [],
      }
      return ok({ runId: 'cr_dev_run', state: 'running', scope })
    },
    async setEnabled(enabled) {
      const fx = await fixture()
      if (fx.card.viewer.role !== 'owner') return { kind: 'forbidden', message: 'owner_only' }
      fx.card.enabled = enabled
      return ok({ enabled })
    },
    now: () => (held ? Date.parse(held.now) : Date.now()),
  }
}

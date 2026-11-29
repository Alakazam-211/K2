// Settings → Logs → Compliance: the SOC 2 report card, then three tabs that
// aren't in this version (Evidence ledger, Auditors, Devices). Desktop and
// web share it.

import React, { useEffect, useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import type { SettingEntry } from '../../searchManifest'
import { SETTING_ROW_HINT, SettingDropdown, SettingsLoadState } from '../../controls/SettingControls'
import {
  COMPLIANCE_MANIFEST_DESCRIPTION,
  COMPLIANCE_PAGE_HINT,
  COMPLIANCE_PAGE_TITLE,
  COMPLIANCE_TAB_LABEL,
  DEV_FIXTURE_LABEL,
  DEV_FIXTURE_LIVE,
  NOT_AVAILABLE_COPY,
  type ComplianceTab,
} from './compliance-copy'
import { COMPLIANCE_FIXTURE_NAMES, type ComplianceFixtureName } from './compliance-fixtures'
import { useComplianceLocation, useComplianceSource } from './compliance-location'
import { ReportCard } from './ReportCard'
import { useComplianceClient } from './use-compliance-client'

export const COMPLIANCE_MANIFEST: SettingEntry[] = [
  {
    id: 'logs.compliance',
    section: 'compliance',
    label: COMPLIANCE_PAGE_TITLE,
    description: COMPLIANCE_MANIFEST_DESCRIPTION,
    keywords: ['compliance', 'soc 2', 'soc2', 'report card', 'readiness', 'evidence', 'controls', 'gaps'],
  },
]

const TABS: readonly ComplianceTab[] = ['report', 'ledger', 'auditors', 'devices']

const LIVE = '__live__'

/** Dev builds only: show the card from a dev fixture, no daemon. */
function DevFixturePicker(): React.JSX.Element {
  const fixture = useComplianceSource((s) => s.fixture)
  const setFixture = useComplianceSource((s) => s.setFixture)
  return (
    <span className="flex items-center gap-2" data-testid="compliance-dev-fixture">
      <span className="type-hint text-[var(--color-text-secondary)]">{DEV_FIXTURE_LABEL}</span>
      <SettingDropdown
        ariaLabel={DEV_FIXTURE_LABEL}
        value={fixture ?? LIVE}
        onChange={(v) => setFixture(v === LIVE ? null : (v as ComplianceFixtureName))}
        options={[{ value: LIVE, label: DEV_FIXTURE_LIVE }, ...COMPLIANCE_FIXTURE_NAMES.map((n) => ({ value: n, label: n }))]}
      />
    </span>
  )
}

/** `scope`: the server this page shows. */
export function ComplianceSection({ scope }: { scope: ServerScope }): React.JSX.Element {
  const [tab, setTab] = useState<ComplianceTab>('report')
  const href = useComplianceLocation((s) => s.href)
  const fixture = useComplianceSource((s) => s.fixture)
  const client = useComplianceClient(scope)

  // A location with a filter (the home chip) is about the report card.
  useEffect(() => {
    if (href.includes('?')) setTab('report')
  }, [href])

  return (
    <div data-settings-id="compliance" className="w-full max-w-[60rem] space-y-5 pb-6" data-testid="compliance-section">
      <header className="min-w-0 flex flex-wrap items-start justify-between gap-3" data-settings-id="logs.compliance">
        <div className="min-w-0">
          <h2 className="type-title text-[var(--color-text-primary)]">{COMPLIANCE_PAGE_TITLE}</h2>
          <p className={SETTING_ROW_HINT}>{COMPLIANCE_PAGE_HINT}</p>
        </div>
        {import.meta.env.DEV ? <DevFixturePicker /> : null}
      </header>

      <div role="tablist" aria-label={COMPLIANCE_PAGE_TITLE} className="flex flex-wrap gap-0.5 border-b border-[var(--color-border)] w-full">
        {TABS.map((t) => {
          const active = tab === t
          return (
            <button
              key={t}
              type="button"
              role="tab"
              aria-selected={active}
              onClick={() => setTab(t)}
              data-k2-focus=""
              data-testid={`compliance-tab-${t}`}
              className={`relative px-3 py-2 type-control transition-colors no-drag cursor-pointer border-b-2 -mb-px outline-none ${
                active
                  ? 'border-[var(--color-accent)] text-[var(--color-text-primary)]'
                  : 'border-transparent text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
              }`}
            >
              {COMPLIANCE_TAB_LABEL[t]}
            </button>
          )
        })}
      </div>

      <div className="pt-1">
        {tab === 'report' ? (
          <ReportCard key={fixture ?? LIVE} client={client} />
        ) : (
          <SettingsLoadState kind="empty" title={COMPLIANCE_TAB_LABEL[tab]} testId={`compliance-${tab}-unavailable`}>
            {NOT_AVAILABLE_COPY}
          </SettingsLoadState>
        )}
      </div>
    </div>
  )
}

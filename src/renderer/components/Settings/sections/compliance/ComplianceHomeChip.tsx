// The Settings home chip: "SOC 2 readiness: N gaps", only when the viewer's
// (role-filtered) card has at least one gap and collection is on. Opens
// Compliance → SOC 2 report card filtered to gaps. A Tag (tone warn) inside a
// button, the gap glyph first.
//
// Settings has no other clickable tag, so the chip answers the pointer with
// the shared list-row band (--color-row-hover) as the tag's fill, on hover
// and held while pressed, and the controls' press spring (it only moves in a
// style with a press scale, Glass).

import React, { useEffect, useState } from 'react'
import { Tag, usePressSpring } from '@/components/ui'
import { ComplianceStatusGlyph } from '@/components/AgentStatus/ComplianceStatusGlyphs'
import { useConnectHostStore } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import type { ComplianceClient } from './compliance-api'
import { CHIP_LABEL, chipText } from './compliance-copy'
import { chipGapCount } from './compliance-model'
import { complianceHref, useComplianceLocation } from './compliance-location'
import { useComplianceClient } from './use-compliance-client'

/** The tag's fill under the pointer and while pressed: the shared row band. */
export const CHIP_HOVER =
  'transition-colors group-hover:[--k2-tag-fill:var(--color-row-hover)] group-active:[--k2-tag-fill:var(--color-row-hover)]'

export function ComplianceHomeChip({ client: given }: { client?: ComplianceClient } = {}): React.JSX.Element | null {
  const source = useComplianceClient()
  const client = given ?? source
  const hostKey = useConnectHostStore((s) => (s.activeHost === 'local' ? 'local' : s.activeHost.id))
  const [gaps, setGaps] = useState(0)
  const press = usePressSpring<HTMLButtonElement>()

  useEffect(() => {
    const ac = new AbortController()
    setGaps(0)
    void (async () => {
      // An older server, a refusal or no answer: no chip.
      const res = await client.getCard({ signal: ac.signal }).catch(() => null)
      if (ac.signal.aborted || !res || res.kind !== 'ok') return
      setGaps(chipGapCount(res.value, client.now()))
    })()
    return () => ac.abort()
  }, [client, hostKey])

  if (gaps < 1) return null
  return (
    <button
      ref={press}
      type="button"
      data-testid="compliance-home-chip"
      aria-label={`${chipText(gaps)}. ${CHIP_LABEL}`}
      onClick={() => {
        useComplianceLocation.getState().go(complianceHref({ filter: 'gap', collectors: null }))
        useSettingsStore.getState().setSection('compliance')
      }}
      data-k2-focus=""
      className="group flex-shrink-0 no-drag cursor-pointer outline-none"
    >
      {/* A count in a sentence, so it keeps its case (not the tag's capitals). */}
      <Tag tone="warn" data-case="as-written" className={`gap-1 ${CHIP_HOVER}`}>
        <ComplianceStatusGlyph status="gap" />
        {chipText(gaps)}
      </Tag>
    </button>
  )
}

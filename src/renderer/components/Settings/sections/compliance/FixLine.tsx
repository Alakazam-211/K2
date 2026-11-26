// A fix line (build-k5-report-card-r0-v1 §7.3, §7.4): every gap has one,
// and a fix that names a Settings page links to that page.

import React from 'react'
import { useSettingsStore } from '@/stores/settings'
import { FIX_PREFIX } from './compliance-copy'
import { fixParts } from './compliance-model'

/** A fix line; the Settings page it names is a link to that page. */
export function FixLine({ fix, indent }: { fix: string; indent: number }): React.JSX.Element {
  const parts = fixParts(fix)
  const setSection = useSettingsStore((s) => s.setSection)
  return (
    <p data-compliance-fix="" className="px-4 pb-2 type-hint text-[var(--color-text-primary)]" style={{ paddingLeft: 16 + indent }}>
      <span className="text-[var(--color-text-secondary)]">{FIX_PREFIX}</span> {parts.before}
      {parts.link ? (
        <button
          type="button"
          data-fix-link={parts.link.section}
          onClick={() => setSection(parts.link!.section)}
          className="underline text-[var(--color-accent-text)] no-drag cursor-pointer"
        >
          {parts.link.text}
        </button>
      ) : null}
      {parts.after}
    </p>
  )
}

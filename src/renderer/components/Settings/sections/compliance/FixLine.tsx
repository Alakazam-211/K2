// A fix line: every gap has one, and a fix that names a Settings page links
// to that page.

import React from 'react'
import { useSettingsStore } from '@/stores/settings'
import { FIX_PREFIX } from './compliance-copy'
import { fixParts } from './compliance-model'

/** A fix line; the Settings page it names is a link to that page. It has no
 *  padding of its own: the report card indents it under the check's lines,
 *  and the evidence drawer sets it flush with the facts above it. */
export function FixLine({ fix }: { fix: string }): React.JSX.Element {
  const parts = fixParts(fix)
  const setSection = useSettingsStore((s) => s.setSection)
  return (
    <p data-compliance-fix="" className="type-hint text-[var(--color-text-primary)] leading-relaxed max-w-[75ch]">
      <span className="text-[var(--color-text-secondary)]">{FIX_PREFIX}</span> {parts.before}
      {parts.link ? (
        <button
          type="button"
          data-fix-link={parts.link.section}
          data-k2-focus=""
          onClick={() => setSection(parts.link!.section)}
          className="relative px-0.5 -mx-0.5 underline underline-offset-2 text-[var(--color-accent-text)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer outline-none"
        >
          {parts.link.text}
        </button>
      ) : null}
      {parts.after}
    </p>
  )
}

// The compliance report card's three status glyphs (build-k5-report-card-r0
// §7.2, the design review 11-25): pass, gap and unknown. They are not agent states,
// so they don't reuse `StatusGlyph`; they share its 14px slot and its 24-unit
// box (ink inside x/y 5–19), and draw the same shapes in every theme.
//
// Each status is a word and a shape, never colour alone:
//   pass     filled circle with a tick        --color-status-ok
//   gap      filled triangle with "!"         --color-status-warn-amber (a finding, not an outage: never red)
//   unknown  hollow dashed circle with "?"    --color-text-muted (no evidence yet, not failing)

import { STATUS_SLOT_PX } from './StatusGlyphs'

export type ComplianceGlyphStatus = 'pass' | 'gap' | 'unknown'

/** Each status's colour token: the shape and its word share it. */
export const COMPLIANCE_STATUS_COLOR: Record<ComplianceGlyphStatus, string> = {
  pass: 'var(--color-status-ok)',
  gap: 'var(--color-status-warn-amber)',
  unknown: 'var(--color-text-muted)',
}

/** One status glyph at the status slot. Decorative: the word beside it
 *  carries the status for assistive tech. */
export function ComplianceStatusGlyph({
  status,
  size = STATUS_SLOT_PX,
}: {
  status: ComplianceGlyphStatus
  size?: number
}): React.JSX.Element {
  const common = {
    width: size,
    height: size,
    viewBox: '0 0 24 24',
    'aria-hidden': true as const,
    'data-compliance-glyph': status,
    style: { color: COMPLIANCE_STATUS_COLOR[status], flex: 'none' as const },
  }
  switch (status) {
    case 'pass':
      return (
        <svg {...common}>
          <circle data-glyph-shape="circle" data-glyph-fill="filled" cx="12" cy="12" r="7" fill="currentColor" />
          <path data-glyph-mark="tick" d="M8.75 12.25 L11 14.5 L15.25 9.75" fill="none" stroke="var(--color-bg)" strokeWidth="1.9" strokeLinecap="square" strokeLinejoin="miter" />
        </svg>
      )
    case 'gap':
      return (
        <svg {...common}>
          <path data-glyph-shape="triangle" data-glyph-fill="filled" d="M12 5 L19 18.5 L5 18.5 Z" fill="currentColor" />
          <path data-glyph-mark="bang" d="M12 9.5 V13.75 M12 15.5 V16.5" fill="none" stroke="var(--color-bg)" strokeWidth="1.9" strokeLinecap="square" />
        </svg>
      )
    case 'unknown':
      return (
        <svg {...common}>
          {/* pathLength 40: eight even dashes round the ring. */}
          <circle data-glyph-shape="circle" data-glyph-fill="hollow" cx="12" cy="12" r="6.25" pathLength={40} fill="none" stroke="currentColor" strokeWidth="1.75" strokeDasharray="3 2" />
          <path data-glyph-mark="question" d="M10.25 10.5 a1.75 1.75 0 1 1 2.6 1.5 c-0.6 0.35 -0.85 0.7 -0.85 1.35 M12 15.1 V15.9" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="square" />
        </svg>
      )
  }
}

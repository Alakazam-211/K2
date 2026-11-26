// The compliance report card's three status glyphs: pass, gap and unknown.
// They are not agent states, so they don't reuse `StatusGlyph`; they share
// its 14px slot and its 24-unit box (ink inside x/y 5–19), and draw the same
// shapes in every theme.
//
// Each status is a word and a shape, never colour alone:
//   pass     filled circle with a tick        --color-status-ok
//   gap      filled triangle with "!"         --color-status-warn-amber (a finding, not an outage: never red)
//   unknown  hollow dashed circle with "?"    --color-text-muted (no evidence yet, not failing)
// The word beside a shape takes the same hue in its readable -soft ink.

import { STATUS_SLOT_PX } from './StatusGlyphs'

export type ComplianceGlyphStatus = 'pass' | 'gap' | 'unknown'

/** Each status's shape colour: the status colour itself. A shape only needs
 *  3:1 against its ground, which the base status colours clear. */
export const COMPLIANCE_STATUS_COLOR: Record<ComplianceGlyphStatus, string> = {
  pass: 'var(--color-status-ok)',
  gap: 'var(--color-status-warn-amber)',
  unknown: 'var(--color-text-muted)',
}

/** Each status's word colour: the same hue in its -soft text ink, the house
 *  idiom for status words, because text needs 4.5:1 and the base ok and
 *  amber are too light for that on the light palettes. Muted text already
 *  reads as text. */
export const COMPLIANCE_STATUS_TEXT_COLOR: Record<ComplianceGlyphStatus, string> = {
  pass: 'var(--color-status-ok-soft)',
  gap: 'var(--color-status-warn-amber-soft)',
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
    // Centred on the line of the word beside it, in a row that lines its
    // items up by baseline (an SVG has no baseline of its own).
    style: { color: COMPLIANCE_STATUS_COLOR[status], flex: 'none' as const, alignSelf: 'center' as const },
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
          {/* pathLength 36: six even dashes round the ring. Muted ink is
              4.5:1 on every ground, but a thin ring of short dashes at this
              size is mostly anti-aliased edge and reads far fainter than its
              colour. Fewer, longer dashes on a heavier stroke let the ring's
              own pixels reach the ink (3:1 as drawn), with room inside for
              a "?" that still reads. */}
          <circle data-glyph-shape="circle" data-glyph-fill="hollow" cx="12" cy="12" r="6" pathLength={36} fill="none" stroke="currentColor" strokeWidth="2.1" strokeDasharray="4 2" />
          <path data-glyph-mark="question" d="M10.25 10.5 a1.75 1.75 0 1 1 2.6 1.5 c-0.6 0.35 -0.85 0.7 -0.85 1.35 M12 15.1 V15.9" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="square" />
        </svg>
      )
  }
}

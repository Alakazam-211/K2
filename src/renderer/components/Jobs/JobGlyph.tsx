import type { JobGlyph as Kind, JobTone } from '@/lib/job-words'

/** The status glyphs K2 Design's job rows use (as the report card draws
 *  them): a filled tick (ok), a filled triangle (failed), a dashed ring
 *  (skipped, stopped, interrupted). */
export function JobGlyph({ kind, size = 11 }: { kind: Kind; size?: number }): React.JSX.Element | null {
  if (!kind) return null
  const color = kind === 'ok' ? 'var(--color-status-ok)' : kind === 'fail' ? 'var(--color-status-warn-amber)' : 'var(--color-text-muted)'
  const common = { width: size, height: size, viewBox: '0 0 24 24', 'aria-hidden': true as const, style: { color, flexShrink: 0 }, 'data-job-glyph': kind }
  if (kind === 'ok') {
    return (
      <svg {...common}>
        <circle cx="12" cy="12" r="7" fill="currentColor" />
        <path d="M8.75 12.25 L11 14.5 L15.25 9.75" fill="none" stroke="var(--color-bg)" strokeWidth="1.9" strokeLinecap="square" />
      </svg>
    )
  }
  if (kind === 'fail') {
    return (
      <svg {...common}>
        <path d="M12 5 L19 18.5 L5 18.5 Z" fill="currentColor" />
        <path d="M12 9.5 V13.75 M12 15.5 V16.5" fill="none" stroke="var(--color-bg)" strokeWidth="1.9" strokeLinecap="square" />
      </svg>
    )
  }
  return (
    <svg {...common}>
      <circle cx="12" cy="12" r="6" pathLength={36} fill="none" stroke="currentColor" strokeWidth="2.1" strokeDasharray="4 2" />
    </svg>
  )
}

/** The text colour of a status line's lead words. */
export function toneColor(tone: JobTone): string {
  switch (tone) {
    case 'ok':
      return 'text-[var(--color-status-ok-soft)]'
    case 'fail':
      return 'text-[var(--color-status-error-soft)]'
    case 'muted':
      return 'text-[var(--color-text-muted)]'
    default:
      return 'text-[var(--color-text-secondary)]'
  }
}

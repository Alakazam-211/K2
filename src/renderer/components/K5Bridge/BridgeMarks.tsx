// The bridge moments' two marks, [K2] → [K5] (K2 Design: the sheet's
// header at 28px, the full-window screens at 64px), always the same size
// and corner radius. The K2 mark is the app's own logo. K5's logo stays
// private until 0.47.0 (never in this public repo), so its tile carries
// the name in text until then.
import { APP_LOGO } from '@/lib/app-logo'
import { NEW_APP } from '@/lib/k5-bridge/words'

export type BetweenGlyph = 'arrow' | 'warn'

export function BridgeMarks({ size, between = 'arrow' }: { size: 28 | 64; between?: BetweenGlyph }): React.JSX.Element {
  const glyph = size === 64 ? 20 : 12
  const radius = Math.round(size * 0.2)
  return (
    <div className="flex items-center gap-3" data-testid="k5-bridge-marks" aria-hidden="true">
      <img src={APP_LOGO} alt="" width={size} height={size} draggable={false} style={{ borderRadius: radius }} />
      {between === 'warn' ? (
        <svg width={glyph} height={glyph} viewBox="0 0 16 16" className="text-[var(--color-status-warn)]" data-testid="k5-bridge-warn">
          <path d="M8 1.5 15 14H1z" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinejoin="round" />
          <path d="M8 6v3.5M8 11.5v.5" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" />
        </svg>
      ) : (
        <svg width={glyph} height={glyph} viewBox="0 0 16 16" className="text-[var(--color-text-muted)]" data-testid="k5-bridge-arrow">
          <path d="M2 8h11M9 4l4 4-4 4" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      )}
      <span
        className="inline-flex items-center justify-center border border-[var(--color-border)] bg-[var(--color-bg-elevated)] font-semibold text-[var(--color-text-primary)]"
        style={{ width: size, height: size, borderRadius: radius, fontSize: Math.round(size * 0.38) }}
      >
        {NEW_APP}
      </span>
    </div>
  )
}

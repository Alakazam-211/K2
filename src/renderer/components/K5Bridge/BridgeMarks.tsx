// The bridge moments' two marks, [K2] → [K5] (K2 Design: the sheet's
// header at 28px, the full-window screens at 64px), always the same size
// and corner radius. The K2 mark is the app's own logo; the K5 mark is
// K5's app icon (brand/k5/icons/128x128.png, public since K5 0.47.0).
import { APP_LOGO } from '@/lib/app-logo'
import k5Logo from '../../assets/k5-logo.png'

export type BetweenGlyph = 'arrow' | 'warn'

export function BridgeMarks({ size, between = 'arrow' }: { size: 28 | 64; between?: BetweenGlyph }): React.JSX.Element {
  const glyph = size === 64 ? 20 : 12
  const radius = Math.round(size * 0.2)
  return (
    <div className="flex items-center gap-3" data-testid="k5-bridge-marks" aria-hidden="true">
      <img src={APP_LOGO} alt="" width={size} height={size} draggable={false} style={{ borderRadius: radius }} />
      {between === 'warn' ? (
        <svg width={glyph} height={glyph} viewBox="0 0 16 16" data-testid="k5-bridge-warn">
          <path d="M8 1.5 15 14H1z" fill="none" stroke="var(--color-status-warn)" strokeWidth="1.4" strokeLinejoin="round" />
          <path d="M8 6v3.5M8 11.5v.5" stroke="var(--color-status-warn)" strokeWidth="1.4" strokeLinecap="round" />
        </svg>
      ) : (
        <svg width={glyph} height={glyph} viewBox="0 0 16 16" className="text-[var(--color-text-muted)]" data-testid="k5-bridge-arrow">
          <path d="M2 8h11M9 4l4 4-4 4" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      )}
      <img
        src={k5Logo}
        alt=""
        width={size}
        height={size}
        draggable={false}
        style={{ borderRadius: radius }}
        data-testid="k5-bridge-k5-mark"
      />
    </div>
  )
}

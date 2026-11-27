// The small status pill pinned to the bottom of the window: the reconnect
// note for a remote server (ConnectionGate's RecoveryBanner) and the busy
// note for this computer's server (LocalHealthNote). Both sit over the live
// app and pass every click and key through, except where a pill holds a
// button (`interactive`).
//
// It is drawn on the toast's surface, so it reads in every look: the raised
// fill (--color-bg-elevated) with the primary text colour and the border.
// In Glass the floating material (floatMaterial('toast')) gives it the
// tile's edge, sheen and drop shadow; in Terminal it is a cut surface whose
// wrapper carries the drop shadow, as a toast's does.

import { useRef, type ReactElement, type ReactNode } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { useBrowserOverlay } from '@/lib/browser-overlay'

/** The dot before the words: amber while it retries on its own, red when it
 *  needs the user. */
export type StatusPillTone = 'warn' | 'error'

const DOT: Record<StatusPillTone, string> = {
  warn: 'var(--color-status-warn)',
  error: 'var(--color-status-error)',
}

/** The pill's paint, shared by every status pill (and read by its test). */
export const STATUS_PILL_SURFACE =
  'bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)] border border-[var(--color-border)] rounded-[var(--radius-box)] [box-shadow:var(--shadow-2)]'

export function StatusPill({
  tone,
  interactive = false,
  attrs,
  children,
}: {
  tone: StatusPillTone
  /** The pill takes input (it holds a button); the strip around it never does. */
  interactive?: boolean
  /** Extra attributes for the outer strip (test ids, state). */
  attrs?: Record<string, string | undefined>
  children: ReactNode
}): ReactElement {
  // The pill floats over the live app, a Browser page included: it claims
  // its own box (as a toast does), so the page gives way under it and never
  // draws over it. The full-width strip around it is not claimed.
  const pillRef = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: true, ref: pillRef, kind: 'toast' })
  return (
    <div
      role="status"
      aria-live="polite"
      data-k2-chamfer-float="menu"
      {...attrs}
      style={{
        // Pinned to the bottom-center, well clear of the top bar.
        position: 'fixed',
        left: 0,
        right: 0,
        bottom: '1.25rem',
        zIndex: 9999,
        display: 'flex',
        justifyContent: 'center',
        pointerEvents: 'none',
      }}
    >
      <div
        ref={pillRef}
        {...floatMaterial('toast')}
        data-k2-chamfer="surface"
        data-status-pill={tone}
        className={STATUS_PILL_SURFACE}
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: '0.5rem',
          padding: '0.4rem 0.85rem',
          // No font of its own: it inherits the look's --font-ui (monospaced
          // in Terminal), as the toast does.
          fontSize: '0.8rem',
          userSelect: 'none',
          WebkitUserSelect: 'none',
          pointerEvents: interactive ? 'auto' : 'none',
        }}
      >
        <span
          aria-hidden
          data-status-pill-dot=""
          style={{
            width: '8px',
            height: '8px',
            borderRadius: 'var(--radius-badge)',
            background: DOT[tone],
            flexShrink: 0,
          }}
        />
        {children}
      </div>
    </div>
  )
}

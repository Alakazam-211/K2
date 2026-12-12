/**
 * Hosted web: the small non-blocking bar for a web client version change
 * (see ./bundle-version). "K2 was updated · Reload" when the server moved
 * to a newer published bundle while this tab was open; a plain note when
 * the server's bundle isn't published. Clicks and keys fall through
 * everywhere except the bar's own buttons.
 *
 * It looks like the status pill it sits above (components/StatusPill): the
 * toast's surface and the shared Button, all from the theme's tokens. A page
 * with no theme chosen yet gets the tokens' own defaults (:root), where ground
 * and text still belong together. Only its place and layout are set here.
 */

import React from 'react'
import { STATUS_PILL_SURFACE } from '@/components/StatusPill'
import { Button } from '@/components/ui/Button'
import { floatMaterial } from '@/components/ui/float-material'
import { PRODUCT_NAME } from '@/lib/brand'
import { shortBox } from '@/lib/short-box'
import { reloadOntoOfferedBundle, useWebBundleBar, type BundleBar } from './bundle-version'

/** The bar's words (exported for tests). */
export function webBundleBarText(bar: BundleBar): string {
  if (bar.kind === 'updated') return `${PRODUCT_NAME} was updated to ${bar.version}.`
  return `This server runs ${PRODUCT_NAME} ${bar.version}, but its web client isn't published yet. You're on ${bar.bundleVersion || 'an older client'}, so some things may not work.`
}

export function WebBundleBar(): React.ReactElement | null {
  const bar = useWebBundleBar((s) => s.bar)
  const show = useWebBundleBar((s) => s.show)
  if (!bar) return null
  return <WebBundleBarView bar={bar} onDismiss={() => show(null)} />
}

/** The bar itself, for one state (exported for tests). */
export function WebBundleBarView({
  bar,
  onDismiss,
}: {
  bar: BundleBar
  onDismiss: () => void
}): React.ReactElement {
  return (
    <div
      role="status"
      aria-live="polite"
      data-testid="web-bundle-bar"
      data-k2-chamfer-float="menu"
      style={{
        position: 'fixed',
        left: 0,
        right: 0,
        // Clear of the RecoveryBanner pill (bottom 1.25rem, 41.3px tall with a
        // button in it), so both can show.
        bottom: '4rem',
        zIndex: 9999,
        display: 'flex',
        justifyContent: 'center',
        pointerEvents: 'none',
      }}
    >
      <div
        ref={shortBox}
        {...floatMaterial('toast')}
        data-k2-chamfer="surface"
        className={`${STATUS_PILL_SURFACE} type-control`}
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: '0.5rem',
          maxWidth: 'min(40rem, calc(var(--k2-vw) - 2rem))',
          padding: '0.4rem 0.85rem',
          pointerEvents: 'auto',
        }}
      >
        <span>{webBundleBarText(bar)}</span>
        {bar.kind === 'updated' && (
          <Button variant="accent" className="flex-shrink-0" onClick={() => reloadOntoOfferedBundle(bar.version, bar.via)}>
            Reload
          </Button>
        )}
        <Button variant="ghost" className="flex-shrink-0" aria-label="Dismiss" onClick={onDismiss}>
          ×
        </Button>
      </div>
    </div>
  )
}

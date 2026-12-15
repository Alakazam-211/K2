// Sign in, then back to a private site (0.46.20): when this window was opened
// from a private site's "Sign in" button (`?open=<site>`), ask once whether to
// open that site. Nothing happens without the click; the click asks this
// server for the site's one-time link and goes only there
// (lib/open-site-after-sign-in.ts). React escapes the site's name.

import React, { useRef, useState } from 'react'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { primaryScope } from '@/kessel/server-scope'
import { openPrivateSite, takeOpenParam } from '@/lib/open-site-after-sign-in'

export function OpenPrivateSitePrompt({
  initial = undefined,
  go = (url: string) => window.location.assign(url),
}: {
  /** The site to offer (tests); by default read once from the address bar. */
  initial?: string | null
  /** Where the link is followed (tests). */
  go?: (url: string) => void
}): React.JSX.Element | null {
  const [label] = useState<string | null>(() => (initial === undefined ? takeOpenParam() : initial))
  const [closed, setClosed] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const box = useRef<HTMLDivElement>(null)
  useBrowserOverlay({ active: Boolean(label) && !closed, ref: box, kind: 'modal' })
  if (!label || closed) return null

  const open = async (): Promise<void> => {
    setBusy(true)
    setError(null)
    const r = await openPrivateSite(primaryScope(), label)
    if (r.ok) {
      go(r.url)
      return
    }
    setBusy(false)
    setError(r.message)
  }

  return (
    <div
      ref={box}
      role="dialog"
      aria-label="Open private site"
      data-testid="open-private-site"
      className="fixed left-1/2 top-16 z-[1000] w-[min(26rem,calc(var(--k2-vw)-32px))] -translate-x-1/2 rounded-[var(--radius-box)] border border-[var(--color-border)] bg-[var(--color-bg-elevated)] p-4 text-sm text-[var(--color-text-primary)] shadow-[var(--shadow-3)]"
    >
      <p className="mb-3">
        You signed in to open the private site <strong>{label}</strong>.
      </p>
      {error && (
        <p role="alert" className="mb-3 text-[var(--color-status-error-soft)]">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <button data-dialog-action="cancel" type="button" className="rounded-[var(--radius-field)] px-3 py-1.5 hover:bg-[var(--color-bg-hover)]" onClick={() => setClosed(true)}>
          Not now
        </button>
        <button
          type="button"
          disabled={busy}
          className="rounded-[var(--radius-field)] bg-[var(--color-accent)] px-3 py-1.5 text-[var(--color-on-accent)] hover:opacity-90 disabled:opacity-60"
          onClick={() => void open()}
        >
          {busy ? 'Opening…' : `Open ${label}`}
        </button>
      </div>
    </div>
  )
}

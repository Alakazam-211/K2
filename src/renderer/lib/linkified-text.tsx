// Render plain text with clickable http(s) URLs. Used by Tickets + Project
// chat so threads stay selectable/copyable while links open in the in-app
// Browser (desktop) or the opener shim (web).

import React, { type CSSProperties } from 'react'
import { openOffOriginHttp } from '@/lib/open-off-origin-http'

/** An http(s) URL in plain text. Global: use it with `split` / `matchAll`
 *  (never `exec` / `test`, which keep `lastIndex`). Shared with the link
 *  preview's compose detection and its receiver check (`lib/link-preview`). */
export const URL_RE = /(https?:\/\/[^\s<>"'`]+)/gi

/** Split a matched URL from the sentence punctuation after it. */
export function trimTrailingPunct(url: string): { href: string; trail: string } {
  // Keep balanced path punctuation; strip common sentence closers.
  let href = url
  let trail = ''
  while (/[.,);:!?]$/.test(href) && !href.endsWith(')/')) {
    trail = href.slice(-1) + trail
    href = href.slice(0, -1)
  }
  return { href, trail }
}

/** Every http(s) link in `text`, after the trailing-punctuation trim, in
 *  order: what `LinkifiedText` makes clickable. */
export function linkHrefsIn(text: string): string[] {
  const out: string[] = []
  for (const m of text.matchAll(URL_RE)) {
    const { href } = trimTrailingPunct(m[0])
    if (href) out.push(href)
  }
  return out
}

/** Inline select styles — beats body.userSelect=none left by resize drags. */
export const SELECTABLE_TEXT_STYLE: CSSProperties = {
  userSelect: 'text',
  WebkitUserSelect: 'text',
  cursor: 'text',
}

export function LinkifiedText({
  text,
  className,
}: {
  text: string
  className?: string
}): React.JSX.Element {
  const parts = text.split(URL_RE)
  return (
    <span
      className={className ?? 'selectable-copy whitespace-pre-wrap break-words'}
      style={SELECTABLE_TEXT_STYLE}
    >
      {parts.map((part, i) => {
        if (i % 2 === 1 || /^https?:\/\//i.test(part)) {
          const { href, trail } = trimTrailingPunct(part)
          return (
            <React.Fragment key={i}>
              <a
                href={href}
                className="text-[var(--color-accent)] underline underline-offset-2 hover:opacity-90 cursor-pointer break-all selectable-copy"
                style={SELECTABLE_TEXT_STYLE}
                onClick={(e) => {
                  e.preventDefault()
                  e.stopPropagation()
                  openOffOriginHttp(href)
                }}
                // Keep link clicks from starting a selection drag that
                // parent panels would swallow; plain text still selects.
                onMouseDown={(e) => e.stopPropagation()}
              >
                {href}
              </a>
              {trail}
            </React.Fragment>
          )
        }
        return <React.Fragment key={i}>{part}</React.Fragment>
      })}
    </span>
  )
}

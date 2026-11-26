// The link preview card on a Thread message (prd-link-previews-v1 §6, §7.1;
// daemon feature `link-preview-v1`). Drawn in the message row directly above
// the bubble.
//
//   Glass (and Zen's themes): a rounded card in the look's raised surface.
//     The picture runs full width on top at about 1.91:1, no taller than
//     180 px, cropped to fill. Below it the title (2 lines, semibold), the
//     description (1 line, only on a wide column) and the host line.
//   Terminal (`html[data-style="terminal"]` inside the desktop Thread box,
//     LINK_PREVIEW_CSS): the look's chamfered box with a 1 px rule, a 72 px
//     square picture on the left, then the title and the host in the
//     monospace face as `↗ example.com`.
//   No picture: a compact card, title and host. No title: the path and host.
//
// Receiver rules (§6): everything in the preview is untrusted sender text,
// cleaned again here (`coerceLinkPreview`) and drawn as plain text only.
// The host line is the link's real host, taken from `url`, never from
// `siteName` or `title`. A tap opens `url` (its `canonicalUrl` only on the
// very same host) through the shared off-origin opener, never in K2's own
// webview. No card when the link isn't in the message's words, or the
// message was deleted. The picture is read only through the Thread's own
// door by `ref` once the card nears the viewport; a remote image URL is
// never loaded.

import { useEffect, useMemo, useRef, useState, type CSSProperties, type JSX, type MouseEvent } from 'react'
import { openOffOriginHttp } from '@/lib/open-off-origin-http'
import {
  LINK_PREVIEW_FEATURE,
  coerceLinkPreview,
  linkPreviewHost,
  linkPreviewInText,
  linkPreviewOpenUrl,
  linkPreviewPath,
  loadLinkPreviewImage,
  peekLinkPreviewImage,
} from '@/lib/link-preview'
import { ZEN_TILE_PROPS } from '@/lib/zen/zen-materials'
import { CHAMFER_CUT, CHAMFER_SCOPE, chamferVars } from './chamfer'
import { useThreadColumnNarrow } from './ThreadColumn'
import { useNearViewport, useThreadAttachmentSource } from './ThreadImageObjects'

/** Glass: the picture's shape and its tallest. */
export const LINK_PREVIEW_IMAGE_ASPECT = '1.91 / 1'
export const LINK_PREVIEW_IMAGE_MAX_PX = 180
/** Terminal: the square picture's side. */
export const LINK_PREVIEW_THUMB_PX = 72

/** The card's fill, edge and words: the Thread's raised surface, its rule,
 *  the primary text for the title and the secondary text (4.5:1 on the
 *  raised fill in every look) for the description and host. */
export const LINK_PREVIEW_TOKENS = {
  fill: 'var(--zen-surface-raised)',
  edge: 'var(--zen-border)',
  title: 'var(--zen-text)',
  quiet: 'var(--zen-text-secondary, var(--zen-text-muted))',
} as const

const CARD_STYLE: CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  width: 320,
  maxWidth: '100%',
  minWidth: 0,
  overflow: 'hidden',
  borderRadius: 'calc(var(--zen-radius, 14px) * 0.75)',
  border: `1px solid ${LINK_PREVIEW_TOKENS.edge}`,
  background: LINK_PREVIEW_TOKENS.fill,
  color: LINK_PREVIEW_TOKENS.title,
  textDecoration: 'none',
  cursor: 'pointer',
  ...chamferVars({ cut: CHAMFER_CUT.surface, fill: LINK_PREVIEW_TOKENS.fill, edge: LINK_PREVIEW_TOKENS.edge, border: 1 }),
}

const IMAGE_STYLE: CSSProperties = {
  display: 'block',
  width: '100%',
  aspectRatio: LINK_PREVIEW_IMAGE_ASPECT,
  maxHeight: LINK_PREVIEW_IMAGE_MAX_PX,
  objectFit: 'cover',
  background: 'var(--zen-surface)',
  flexShrink: 0,
}

const TEXT_STYLE: CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 2,
  minWidth: 0,
  padding: '8px 12px 9px',
}

const TITLE_STYLE: CSSProperties = {
  fontWeight: 600,
  lineHeight: 1.3,
  display: '-webkit-box',
  WebkitLineClamp: 2,
  WebkitBoxOrient: 'vertical',
  overflow: 'hidden',
  overflowWrap: 'anywhere',
}

const ONE_LINE: CSSProperties = {
  whiteSpace: 'nowrap',
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  minWidth: 0,
}

const DESC_STYLE: CSSProperties = { ...ONE_LINE, color: LINK_PREVIEW_TOKENS.quiet, fontSize: '0.92em' }
const HOST_STYLE: CSSProperties = { ...ONE_LINE, color: LINK_PREVIEW_TOKENS.quiet, fontSize: 'var(--zen-type-sm, 0.85em)' }

/** Terminal's layout (the Glass one is the inline style): a row, the square
 *  picture on the left, no description, the host in the monospace face
 *  after `↗`. Scoped like the chamfers, so Zen's themes keep the card. */
export const LINK_PREVIEW_CSS = `
[data-link-preview-arrow] { display: none; }
${CHAMFER_SCOPE} [data-link-preview-card] { flex-direction: row !important; align-items: center; gap: 10px; padding: 8px; }
${CHAMFER_SCOPE} [data-link-preview-image] { width: ${LINK_PREVIEW_THUMB_PX}px !important; height: ${LINK_PREVIEW_THUMB_PX}px !important; aspect-ratio: 1 / 1 !important; max-height: none !important; }
${CHAMFER_SCOPE} [data-link-preview-text] { padding: 0 !important; flex: 1 1 auto; }
${CHAMFER_SCOPE} [data-link-preview-desc] { display: none !important; }
${CHAMFER_SCOPE} [data-link-preview-host] { font-family: var(--font-code, ui-monospace, monospace); }
${CHAMFER_SCOPE} [data-link-preview-arrow] { display: inline; }
`

/** The picture, read through the Thread's door once the card is near. */
function useLinkPreviewImage(docId: string, ref: string | null, near: boolean): string | null {
  const source = useThreadAttachmentSource()
  // Only a Thread's own door (a ticket's source brings its own reader).
  const doorScope = source && source.addr && !source.read ? source.scope : null
  const doorAddr = doorScope ? (source?.addr ?? '') : ''
  const [url, setUrl] = useState<string | null>(() => (ref ? peekLinkPreviewImage(ref) : null))
  useEffect(() => {
    if (url || !ref || !near || !doorScope) return
    let live = true
    loadLinkPreviewImage(doorScope, doorAddr, docId, ref).then(
      (got) => {
        if (live) setUrl(got)
      },
      () => undefined, // No picture: the compact card.
    )
    return () => {
      live = false
    }
  }, [url, ref, near, doorScope, doorAddr, docId])
  return url
}

export function LinkPreviewCard({
  preview: raw,
  text,
  docId,
  deleted = false,
}: {
  /** The doc's `linkPreview`, as it arrived. */
  preview: unknown
  /** The message's words (the link must be in them). */
  text: string
  docId: string
  deleted?: boolean
}): JSX.Element | null {
  const source = useThreadAttachmentSource()
  const narrow = useThreadColumnNarrow()
  const preview = useMemo(() => coerceLinkPreview(raw), [raw])
  const boxRef = useRef<HTMLAnchorElement>(null)
  const near = useNearViewport(boxRef)
  const on = !!source && source.scope.serverSupports(LINK_PREVIEW_FEATURE)
  const shown = on && !deleted && !!preview && linkPreviewInText(preview.url, text)
  const imageUrl = useLinkPreviewImage(docId, shown && preview?.image ? preview.image.ref : null, near)
  if (!shown || !preview) return null

  const host = linkPreviewHost(preview.url)
  const href = linkPreviewOpenUrl(preview)
  const heading = preview.title ?? linkPreviewPath(preview.url)
  const label = heading ? `Link preview: ${heading}, ${host}` : `Link preview: ${host}`
  const onClick = (e: MouseEvent<HTMLAnchorElement>): void => {
    // The app's link handler (capture phase) may have opened it already.
    const handled = e.defaultPrevented
    e.preventDefault()
    e.stopPropagation()
    if (!handled) openOffOriginHttp(href)
  }
  return (
    <a
      ref={boxRef}
      href={href}
      onClick={onClick}
      // Keep the press from starting a selection drag in the list.
      onMouseDown={(e) => e.stopPropagation()}
      aria-label={label}
      title={href}
      rel="noopener noreferrer"
      className="k2-focus"
      data-link-preview-card=""
      data-link-preview-image-state={preview.image ? (imageUrl ? 'shown' : 'waiting') : 'none'}
      data-chamfer=""
      {...ZEN_TILE_PROPS}
      style={CARD_STYLE}
    >
      {imageUrl ? <img data-link-preview-image="" src={imageUrl} alt="" draggable={false} style={IMAGE_STYLE} /> : null}
      <span data-link-preview-text="" style={TEXT_STYLE}>
        {heading ? (
          <span data-link-preview-title="" style={TITLE_STYLE}>
            {heading}
          </span>
        ) : null}
        {preview.description && !narrow ? (
          <span data-link-preview-desc="" style={DESC_STYLE}>
            {preview.description}
          </span>
        ) : null}
        <span data-link-preview-host="" style={HOST_STYLE}>
          <span data-link-preview-arrow="" aria-hidden="true">
            {'↗ '}
          </span>
          {host}
        </span>
      </span>
    </a>
  )
}

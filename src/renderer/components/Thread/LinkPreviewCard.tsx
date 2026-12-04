// The link preview card on a Thread message (prd-link-previews-v1 §6, §7.1;
// daemon feature `link-preview-v1`). Drawn in the message row directly above
// the bubble, on the bubble's side (yours on the right, theirs on the left).
//
//   Glass (and Zen's themes): a card with the bubble's corner radius, in the
//     Thread's raised fill. On the desktop it is also Glass's raised tile
//     (`data-material="raised"`: the tile's sheen and soft shadow; its fill
//     and edge stay the Thread's). The picture runs full width on top at
//     about 1.91:1, no taller than 180 px, cropped to fill. Below it the
//     title (2 lines, semibold), the description (1 line, only on a wide
//     column) and the host line, padded like the bubble's words so the
//     title starts where they do.
//   Terminal (`html[data-style="terminal"]` inside the desktop Thread box,
//     LINK_PREVIEW_CSS): the look's chamfered box with a 1 px rule, a 72 px
//     square picture on the left (cut like the Thread's other pictures),
//     then the title and the host in the monospace face as `↗ example.com`.
//     K2's icon set has no up-right arrow, so the arrow is that one text
//     glyph everywhere.
//   No picture: a compact card, title and host. No title: the path and host.
//
// The picture's box is drawn from the start (a quiet placeholder while it
// is far away or loading), so nothing moves when it arrives. A picture
// that can't be had (the door refuses, or the bytes don't decode) leaves
// the compact card: never a broken-image icon.
//
// Hover rings the card in the control edge; keyboard focus rings it in the
// Thread's focus colour along its own shape (the radius in Glass, the cut
// in Terminal).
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
import { CHAMFER_CUT, CHAMFER_SCOPE, THREAD_ZEN_SCOPE_ATTR, chamferPolygon, chamferVars } from './chamfer'
import { THREAD_BUBBLE_PAD, useThreadColumnNarrow } from './ThreadColumn'
import { useNearViewport, useThreadAttachmentSource } from './ThreadImageObjects'
import { useTip } from '@/lib/tip'

/** The card's width (it never outgrows the message's column). */
export const LINK_PREVIEW_CARD_PX = 320
/** Glass: the picture's shape and its tallest. */
export const LINK_PREVIEW_IMAGE_ASPECT = '1.91 / 1'
export const LINK_PREVIEW_IMAGE_MAX_PX = 180
/** Terminal: the square picture's side, the card's inset around it and the
 *  space between it and the words. */
export const LINK_PREVIEW_THUMB_PX = 72
export const LINK_PREVIEW_THUMB_INSET_PX = 8
export const LINK_PREVIEW_THUMB_GAP_PX = 10

/** The card's fill, edge and words: the Thread's raised surface, its rule,
 *  the primary text for the title and the secondary text (4.5:1 on the
 *  raised fill in every look) for the description and host. Its corner is
 *  the bubble's, so card and bubble read as one message. The placeholder
 *  is the list's hover wash (a Garden: its surface), visible on the fill. */
export const LINK_PREVIEW_TOKENS = {
  fill: 'var(--zen-surface-raised)',
  edge: 'var(--zen-border)',
  title: 'var(--zen-text)',
  quiet: 'var(--zen-text-secondary, var(--zen-text-muted))',
  radius: 'var(--zen-bubble-radius)',
  placeholder: 'var(--color-row-hover, var(--zen-surface))',
  hoverEdge: 'var(--zen-control-edge, var(--zen-border))',
  focus: 'var(--zen-focus-ring)',
} as const

/** Whether the card shows a picture: none in the preview, its box waiting
 *  (far away or loading), shown, or failed (the compact card). */
export type LinkPreviewImageState = 'none' | 'waiting' | 'shown' | 'failed'

const CARD_STYLE: CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  width: LINK_PREVIEW_CARD_PX,
  maxWidth: '100%',
  minWidth: 0,
  overflow: 'hidden',
  borderRadius: LINK_PREVIEW_TOKENS.radius,
  border: `1px solid ${LINK_PREVIEW_TOKENS.edge}`,
  background: LINK_PREVIEW_TOKENS.fill,
  color: LINK_PREVIEW_TOKENS.title,
  textDecoration: 'none',
  cursor: 'pointer',
  ...chamferVars({ cut: CHAMFER_CUT.surface, fill: LINK_PREVIEW_TOKENS.fill, edge: LINK_PREVIEW_TOKENS.edge, border: 1 }),
}

/** The picture's box: the same for the picture and its placeholder. */
const IMAGE_BOX: CSSProperties = {
  display: 'block',
  width: '100%',
  aspectRatio: LINK_PREVIEW_IMAGE_ASPECT,
  maxHeight: LINK_PREVIEW_IMAGE_MAX_PX,
  flexShrink: 0,
}

const IMAGE_STYLE: CSSProperties = { ...IMAGE_BOX, objectFit: 'cover', background: 'var(--zen-surface)' }
const PLACEHOLDER_STYLE: CSSProperties = { ...IMAGE_BOX, background: LINK_PREVIEW_TOKENS.placeholder }

const TEXT_STYLE: CSSProperties = {
  display: 'flex',
  flexDirection: 'column',
  gap: 2,
  minWidth: 0,
  padding: `${THREAD_BUBBLE_PAD.y}px ${THREAD_BUBBLE_PAD.x}px`,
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

// The description reads at the body size, the host at the Thread's small size.
const DESC_STYLE: CSSProperties = { ...ONE_LINE, color: LINK_PREVIEW_TOKENS.quiet }
const HOST_STYLE: CSSProperties = { ...ONE_LINE, color: LINK_PREVIEW_TOKENS.quiet, fontSize: 'var(--zen-type-sm, 0.85em)' }

const THREAD_BOX = `[${THREAD_ZEN_SCOPE_ATTR}]`
const THUMB_CUT = CHAMFER_CUT.button
const THUMB_CORNERS = `--ch-tl: ${THUMB_CUT}px; --ch-tr: ${THUMB_CUT}px; --ch-br: ${THUMB_CUT}px; --ch-bl: ${THUMB_CUT}px;`

/** The desktop Thread's rules (a Garden draws the inline card only):
 *   - every look: the hover edge (the control edge, as the Thread's quick
 *     answers hover) with the Style's fast motion;
 *   - Terminal (scoped like the chamfers): a row, the square picture on
 *     the left cut at the controls' 5 px, no description, the host in the
 *     monospace face after `↗`. The cut edge is drawn inside the box (the
 *     card clips what paints outside it), so hover and keyboard focus
 *     recolour that edge, 2 px for focus, along the cut. */
export const LINK_PREVIEW_CSS = `
[data-link-preview-arrow] { display: none; }
${THREAD_BOX} [data-link-preview-card] { transition: border-color var(--motion-duration-fast) var(--motion-ease-standard); }
html:not([data-style="terminal"]) ${THREAD_BOX} [data-link-preview-card]:hover { border-color: ${LINK_PREVIEW_TOKENS.hoverEdge} !important; }
${CHAMFER_SCOPE} [data-link-preview-card] { flex-direction: row !important; align-items: center; gap: ${LINK_PREVIEW_THUMB_GAP_PX}px; --ch-outset: 0px; }
${CHAMFER_SCOPE} [data-link-preview-card][data-link-preview-has-image] { padding: ${LINK_PREVIEW_THUMB_INSET_PX}px; }
${CHAMFER_SCOPE} [data-link-preview-card]::after { inset: var(--ch-bw, 0px); }
${CHAMFER_SCOPE} [data-link-preview-card]:hover { --ch-edge: ${LINK_PREVIEW_TOKENS.hoverEdge} !important; }
${CHAMFER_SCOPE} [data-link-preview-card]:focus-visible { outline: none !important; --ch-edge: ${LINK_PREVIEW_TOKENS.focus} !important; --ch-bw: 2px !important; }
${CHAMFER_SCOPE} [data-link-preview-image], ${CHAMFER_SCOPE} [data-link-preview-placeholder] { width: ${LINK_PREVIEW_THUMB_PX}px !important; height: ${LINK_PREVIEW_THUMB_PX}px !important; aspect-ratio: 1 / 1 !important; max-height: none !important; flex: none; ${THUMB_CORNERS} clip-path: ${chamferPolygon('0px')}; }
${CHAMFER_SCOPE} [data-link-preview-card][data-link-preview-has-image] [data-link-preview-text] { padding: 0 !important; flex: 1 1 auto; }
${CHAMFER_SCOPE} [data-link-preview-desc] { display: none !important; }
${CHAMFER_SCOPE} [data-link-preview-host] { font-family: var(--font-code, ui-monospace, monospace); }
${CHAMFER_SCOPE} [data-link-preview-arrow] { display: inline; }
`

/** The picture, read through the Thread's door once the card is near.
 *  `failed`: the door refused or sent no picture. */
function useLinkPreviewImage(docId: string, ref: string | null, near: boolean): { url: string | null; failed: boolean } {
  const source = useThreadAttachmentSource()
  // Only a Thread's own door (a ticket's source brings its own reader).
  const doorScope = source && source.addr && !source.read ? source.scope : null
  const doorAddr = doorScope ? (source?.addr ?? '') : ''
  const [url, setUrl] = useState<string | null>(() => (ref ? peekLinkPreviewImage(ref) : null))
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    if (url || failed || !ref || !near || !doorScope) return
    let live = true
    loadLinkPreviewImage(doorScope, doorAddr, docId, ref).then(
      (got) => {
        if (live) setUrl(got)
      },
      () => {
        // No picture: the compact card.
        if (live) setFailed(true)
      },
    )
    return () => {
      live = false
    }
  }, [url, failed, ref, near, doorScope, doorAddr, docId])
  return { url, failed }
}

export function LinkPreviewCard({
  preview: raw,
  text,
  docId,
  deleted = false,
  mine = false,
}: {
  /** The doc's `linkPreview`, as it arrived. */
  preview: unknown
  /** The message's words (the link must be in them). */
  text: string
  docId: string
  deleted?: boolean
  /** Your message: the card sits on the right, with your bubble. */
  mine?: boolean
}): JSX.Element | null {
  const tip = useTip()
  const source = useThreadAttachmentSource()
  const narrow = useThreadColumnNarrow()
  const preview = useMemo(() => coerceLinkPreview(raw), [raw])
  const boxRef = useRef<HTMLAnchorElement>(null)
  const near = useNearViewport(boxRef)
  const on = !!source && source.scope.serverSupports(LINK_PREVIEW_FEATURE)
  const shown = on && !deleted && !!preview && linkPreviewInText(preview.url, text)
  const image = useLinkPreviewImage(docId, shown && preview?.image ? preview.image.ref : null, near)
  // The bytes came but don't draw (a bad picture): the compact card too.
  const [undrawable, setUndrawable] = useState<string | null>(null)
  if (!shown || !preview) return null

  const imageState: LinkPreviewImageState = !preview.image
    ? 'none'
    : image.failed || (image.url !== null && undrawable === image.url)
      ? 'failed'
      : image.url
        ? 'shown'
        : 'waiting'
  const hasImage = imageState === 'waiting' || imageState === 'shown'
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
      title={tip(href)}
      rel="noopener noreferrer"
      className="k2-focus"
      data-link-preview-card=""
      data-link-preview-side={mine ? 'mine' : 'theirs'}
      data-link-preview-image-state={imageState}
      data-link-preview-has-image={hasImage ? '' : undefined}
      data-chamfer=""
      data-material="raised"
      {...ZEN_TILE_PROPS}
      style={{ ...CARD_STYLE, alignSelf: mine ? 'flex-end' : 'flex-start' }}
    >
      {imageState === 'shown' && image.url ? (
        <img
          data-link-preview-image=""
          src={image.url}
          alt=""
          draggable={false}
          onError={() => setUndrawable(image.url)}
          style={IMAGE_STYLE}
        />
      ) : imageState === 'waiting' ? (
        <span data-link-preview-placeholder="" aria-hidden="true" style={PLACEHOLDER_STYLE} />
      ) : null}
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

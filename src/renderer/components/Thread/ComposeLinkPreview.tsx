// The link preview in a person's Thread message box (prd-link-previews-v1
// §7.2; the rules are in lib/link-preview-compose): a quiet "Show preview"
// action while the draft has a link (no network call), the chip with ×
// once the person asked and the server answered, and the field the send
// carries. Display and gesture only: the server fetches.
//
// The action and the chip share one slot at the front of the chips row
// above the box (with any file chips), at the chips' height, so asking
// for a preview never moves the box and the chip arriving doesn't make
// the bar jump. The chip is the shared attachment chip.

import { useCallback, useEffect, useRef, useState, type CSSProperties, type JSX } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { LinkIcon } from '@/components/icons/K2Icons'
import { linkPreviewHost, type LinkPreview } from '@/lib/link-preview'
import {
  SHOW_PREVIEW_HELP,
  fetchComposeLinkPreview,
  firstLinkInText,
  linkPreviewPostField,
  type ComposeLinkPreview,
} from '@/lib/link-preview-compose'
import { chamferCutFor, chamferVars } from './chamfer'
import { ThreadAttachmentChip } from './ThreadZenKit'
import { useTip } from '@/lib/tip'

type Status = 'idle' | 'loading' | 'shown' | 'failed'

interface LinkState {
  url: string | null
  status: Status
  chip: ComposeLinkPreview | null
}

export interface ComposeLinkPreviewState {
  /** The draft's first link (null: none, or previews are off here). */
  url: string | null
  /** Show the "Show preview" action. */
  offer: boolean
  /** The fetch is in flight. */
  loading: boolean
  /** The preview to draw as a chip. */
  chip: ComposeLinkPreview | null
  /** The person asked for the preview. */
  request: () => void
  /** × on the chip (or the action): no preview for this link in this draft. */
  dismiss: () => void
  /** The send's `linkPreview`: the kept chip's preview, `"auto"` for a link
   *  never asked about nor dismissed, else nothing. */
  postField: () => LinkPreview | 'auto' | undefined
}

/** The message box's link preview. `enabled`: a Thread post, a server that
 *  lists `link-preview-v1`, and this computer's setting on. */
export function useComposeLinkPreview({
  scope,
  draft,
  enabled,
}: {
  scope: ServerScope
  draft: string
  enabled: boolean
}): ComposeLinkPreviewState {
  const url = enabled ? firstLinkInText(draft) : null
  const [state, setState] = useState<LinkState>({ url: null, status: 'idle', chip: null })
  // Links dismissed in this draft (forgotten once the box is empty).
  const [dismissed, setDismissed] = useState<ReadonlySet<string>>(() => new Set())
  const urlRef = useRef(url)
  urlRef.current = url
  const chipRef = useRef<ComposeLinkPreview | null>(null)
  chipRef.current = state.chip

  // Another link (or none): start fresh, letting the old picture go.
  useEffect(() => {
    if (state.url === url) return
    if (state.chip?.imageUrl) URL.revokeObjectURL(state.chip.imageUrl)
    setState({ url, status: 'idle', chip: null })
  }, [url, state.url, state.chip])

  const empty = draft.trim().length === 0
  useEffect(() => {
    if (empty) setDismissed((cur) => (cur.size === 0 ? cur : new Set()))
  }, [empty])

  useEffect(
    () => () => {
      if (chipRef.current?.imageUrl) URL.revokeObjectURL(chipRef.current.imageUrl)
    },
    [],
  )

  const current: LinkState = state.url === url ? state : { url, status: 'idle', chip: null }
  const isDismissed = !!url && dismissed.has(url)

  const request = useCallback(() => {
    const asked = urlRef.current
    if (!asked) return
    setState({ url: asked, status: 'loading', chip: null })
    void fetchComposeLinkPreview(scope, asked).then((got) => {
      if (urlRef.current !== asked) {
        if (got?.imageUrl) URL.revokeObjectURL(got.imageUrl)
        return
      }
      setState((cur) => {
        if (cur.url !== asked || cur.status !== 'loading') {
          if (got?.imageUrl) URL.revokeObjectURL(got.imageUrl)
          return cur
        }
        // Nothing came (a refusal, a one-time link, previews off): no chip,
        // no toast.
        return got ? { url: asked, status: 'shown', chip: got } : { url: asked, status: 'failed', chip: null }
      })
    })
  }, [scope])

  const dismiss = useCallback(() => {
    const at = urlRef.current
    if (!at) return
    setDismissed((cur) => new Set(cur).add(at))
    setState((cur) => {
      if (cur.chip?.imageUrl) URL.revokeObjectURL(cur.chip.imageUrl)
      return { url: at, status: 'idle', chip: null }
    })
  }, [])

  const postField = useCallback((): LinkPreview | 'auto' | undefined => {
    if (!url || isDismissed) return undefined
    if (current.status === 'shown' && current.chip) return linkPreviewPostField(current.chip.preview)
    if (current.status === 'failed') return undefined
    return 'auto'
  }, [url, isDismissed, current.status, current.chip])

  return {
    url,
    offer: !!url && !isDismissed && current.status === 'idle',
    loading: !!url && !isDismissed && current.status === 'loading',
    chip: !isDismissed && current.status === 'shown' ? current.chip : null,
    request,
    dismiss,
    postField,
  }
}

/** The slot's height (px): the attachment chips' (a 1 px edge, 3 px of
 *  padding and the 18 px ×), so the chip takes the action's place with no
 *  jump. */
export const COMPOSE_LINK_SLOT_PX = 26

/** The action: quiet words with the link glyph, chip-sized and clear (no
 *  fill until hover), in the words colour that reads at 4.5:1 on the page
 *  behind the message box. Hover is the soft buttons' fill; the corner is
 *  the controls' (a pill in Glass, cut in Terminal). */
const OFFER_STYLE: CSSProperties = {
  display: 'inline-flex',
  alignItems: 'center',
  gap: 5,
  height: COMPOSE_LINK_SLOT_PX,
  padding: '0 10px 0 8px',
  border: 'none',
  borderRadius: 'var(--zen-control-radius, var(--radius-pill))',
  background: 'transparent',
  color: 'var(--zen-text-secondary, var(--zen-text-muted))',
  font: 'inherit',
  fontSize: '0.8em',
  whiteSpace: 'nowrap',
  ...chamferVars({ cut: chamferCutFor(COMPOSE_LINK_SLOT_PX), fill: 'transparent' }),
}

const THUMB_STYLE: CSSProperties = {
  display: 'block',
  width: 18,
  height: 18,
  flexShrink: 0,
  objectFit: 'cover',
  borderRadius: 'var(--radius-pill)',
  background: 'var(--zen-surface)',
}

/** The chip's words: the title (cut to fit) and the host, which always
 *  shows in full up to its own cap. */
const LABEL_STYLE: CSSProperties = { display: 'inline-flex', alignItems: 'baseline', gap: 6, minWidth: 0 }
const ONE_LINE: CSSProperties = { whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', minWidth: 0 }
const CHIP_TITLE: CSSProperties = { ...ONE_LINE, flex: '1 1 auto', fontWeight: 600 }
const CHIP_HOST: CSSProperties = {
  ...ONE_LINE,
  flex: '0 0 auto',
  maxWidth: '10rem',
  color: 'var(--zen-text-secondary, var(--zen-text-muted))',
}

/** The action or the chip, in the chips row above the message box; null
 *  when neither. */
export function ComposeLinkPreviewRow({ state }: { state: ComposeLinkPreviewState }): JSX.Element | null {
  if (state.chip) return <ComposeLinkPreviewChip chip={state.chip} onRemove={state.dismiss} />
  if (!state.offer && !state.loading) return null
  return <ComposeLinkPreviewOffer state={state} />
}

/** "Show preview" (and "Loading preview…" while the server fetches). Kept
 *  at full ink while loading: dimmed words would fall under 4.5:1. */
function ComposeLinkPreviewOffer({ state }: { state: ComposeLinkPreviewState }): JSX.Element {
  const tip = useTip()
  return (
    <button
      type="button"
      className="k2-focus"
      data-testid="compose-link-preview-show"
      data-compose-link-preview-offer=""
      data-zen-soft-button={state.loading ? undefined : ''}
      data-chamfer=""
      aria-disabled={state.loading || undefined}
      aria-busy={state.loading || undefined}
      title={tip(SHOW_PREVIEW_HELP)}
      onClick={state.loading ? undefined : state.request}
      style={{ ...OFFER_STYLE, cursor: state.loading ? 'default' : 'pointer' }}
    >
      <LinkIcon size={12} />
      {state.loading ? 'Loading preview…' : 'Show preview'}
    </button>
  )
}

/** The fetched preview as an attachment chip: its picture (from the
 *  answer's bytes), the title and the host, and × to drop it. */
export function ComposeLinkPreviewChip({ chip, onRemove }: { chip: ComposeLinkPreview; onRemove: () => void }): JSX.Element {
  const { preview, imageUrl } = chip
  const host = linkPreviewHost(preview.url)
  return (
    <span data-compose-link-preview="" style={{ display: 'contents' }}>
      <ThreadAttachmentChip
        name={host}
        title={preview.title ? `${preview.title}\n${preview.url}` : preview.url}
        onRemove={onRemove}
        removeLabel="Remove link preview"
        removeTestId="compose-link-preview-remove"
        leading={imageUrl ? <img data-compose-link-preview-image="" src={imageUrl} alt="" draggable={false} style={THUMB_STYLE} /> : undefined}
        label={
          <span style={LABEL_STYLE}>
            {preview.title ? (
              <span data-compose-link-preview-title="" style={CHIP_TITLE}>
                {preview.title}
              </span>
            ) : null}
            <span data-compose-link-preview-host="" style={CHIP_HOST}>
              {host}
            </span>
          </span>
        }
      />
    </span>
  )
}

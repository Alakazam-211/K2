// The link preview in a person's Thread message box (prd-link-previews-v1
// §7.2; the rules are in lib/link-preview-compose): a quiet "Show preview"
// action while the draft has a link (no network call), the chip with ×
// once the person asked and the server answered, and the field the send
// carries. Display and gesture only: the server fetches.

import { useCallback, useEffect, useRef, useState, type CSSProperties, type JSX } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { linkPreviewHost, type LinkPreview } from '@/lib/link-preview'
import {
  SHOW_PREVIEW_HELP,
  fetchComposeLinkPreview,
  firstLinkInText,
  linkPreviewPostField,
  type ComposeLinkPreview,
} from '@/lib/link-preview-compose'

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

const ROW: CSSProperties = { display: 'flex', alignItems: 'center', gap: 8, minWidth: 0, maxWidth: '100%' }

const CHIP: CSSProperties = {
  ...ROW,
  padding: 6,
  borderRadius: 'calc(var(--zen-radius, 12px) * 0.75)',
  border: '1px solid var(--zen-border, var(--color-border))',
  background: 'var(--zen-surface-raised, var(--color-bg-elevated))',
  color: 'var(--zen-text, var(--color-text-primary))',
  width: 320,
}

const QUIET: CSSProperties = {
  color: 'var(--zen-text-secondary, var(--color-text-secondary))',
  fontSize: 'var(--zen-type-sm, 0.85em)',
}

const ONE_LINE: CSSProperties = { whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', minWidth: 0 }

/** The action and the chip, above the message box; null when neither. */
export function ComposeLinkPreviewRow({ state }: { state: ComposeLinkPreviewState }): JSX.Element | null {
  if (state.chip) return <ComposeLinkPreviewChip chip={state.chip} onRemove={state.dismiss} />
  if (!state.offer && !state.loading) return null
  return (
    <div data-compose-link-preview-offer="" style={ROW}>
      <button
        type="button"
        className="k2-focus"
        data-testid="compose-link-preview-show"
        disabled={state.loading}
        title={SHOW_PREVIEW_HELP}
        onClick={state.request}
        style={{
          ...QUIET,
          padding: '2px 6px',
          border: 'none',
          background: 'transparent',
          cursor: state.loading ? 'default' : 'pointer',
          textDecoration: state.loading ? 'none' : 'underline',
          textUnderlineOffset: 2,
          font: 'inherit',
        }}
      >
        {state.loading ? 'Loading preview…' : 'Show preview'}
      </button>
    </div>
  )
}

/** The fetched preview: picture (from the answer's bytes), title, host, ×. */
export function ComposeLinkPreviewChip({ chip, onRemove }: { chip: ComposeLinkPreview; onRemove: () => void }): JSX.Element {
  const { preview, imageUrl } = chip
  const host = linkPreviewHost(preview.url)
  return (
    <div data-compose-link-preview="" data-chamfer="" style={CHIP}>
      {imageUrl ? (
        <img
          data-compose-link-preview-image=""
          src={imageUrl}
          alt=""
          draggable={false}
          style={{ width: 40, height: 40, objectFit: 'cover', flexShrink: 0, borderRadius: 4 }}
        />
      ) : null}
      <span style={{ display: 'flex', flexDirection: 'column', minWidth: 0, flex: '1 1 auto' }}>
        {preview.title ? (
          <span data-compose-link-preview-title="" style={{ ...ONE_LINE, fontWeight: 600 }}>
            {preview.title}
          </span>
        ) : null}
        <span data-compose-link-preview-host="" style={{ ...ONE_LINE, ...QUIET }}>
          {host}
        </span>
      </span>
      <button
        type="button"
        className="k2-focus"
        data-testid="compose-link-preview-remove"
        aria-label="Remove link preview"
        title="Remove link preview"
        onClick={onRemove}
        style={{
          ...QUIET,
          flexShrink: 0,
          width: 24,
          height: 24,
          border: 'none',
          background: 'transparent',
          cursor: 'pointer',
          font: 'inherit',
          lineHeight: 1,
        }}
      >
        ×
      </button>
    </div>
  )
}

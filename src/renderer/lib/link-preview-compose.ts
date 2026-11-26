// Link previews in a person's Thread message box (prd-link-previews-v1
// §7.2, daemon feature `link-preview-v1`).
//
// Nothing is fetched while the person types: a link can be one-time (a
// sign-in, reset or invite link) and fetching it would spend it. Instead:
//
//   - When the draft has an http(s) link (the same regex and trailing-
//     punctuation trim as the text links), a quiet "Show preview" action
//     sits above the box. No network call.
//   - Clicking it asks the Thread's server once:
//     `POST /cli/link-preview/fetch {url}`. A preview becomes a chip with ×;
//     any failure (a refusal, `sensitive_link`, `previews_off`, a timeout)
//     shows nothing: no chip and no toast.
//   - × sticks for that link in that draft; a different later link starts
//     fresh.
//   - On Send: a chip that was kept rides as `linkPreview` (the cleaned
//     preview, never its picture bytes). A link the person never asked
//     about and never dismissed rides as `linkPreview: "auto"`: the server
//     fetches at post time and skips links that look one-time. Dismissed,
//     or asked and nothing came: no field.
//   - The per-client setting "Show link previews for links I send" off: no
//     action and no "auto". A server without the feature: nothing at all.

import { daemonCliPost } from '@/lib/daemon-cli'
import { linkHrefsIn } from '@/lib/linkified-text'
import { coerceLinkPreview, linkPreviewBlobUrl, type LinkPreview } from '@/lib/link-preview'

/** The compose fetch route. */
export const LINK_PREVIEW_FETCH_ROUTE = 'link-preview/fetch'

/** The action's help text. */
export const SHOW_PREVIEW_HELP = 'The server fetches this page once to build the preview.'

/** The first http(s) link in a draft, trimmed; null when there is none. */
export function firstLinkInText(text: string): string | null {
  return linkHrefsIn(text)[0] ?? null
}

/** A preview the composer fetched: the field to send, and the chip's
 *  picture (a `blob:` URL the caller revokes) when its bytes came. */
export interface ComposeLinkPreview {
  preview: LinkPreview
  imageUrl: string | null
}

/** `POST /cli/link-preview/fetch {url}` on the Thread's server. Any failure
 *  (a refusal, a timeout, no answer, a preview for another URL) is null. */
export async function fetchComposeLinkPreview(
  scope: Parameters<typeof daemonCliPost>[0],
  url: string,
): Promise<ComposeLinkPreview | null> {
  let r: Record<string, unknown>
  try {
    r = await daemonCliPost<Record<string, unknown>>(scope, LINK_PREVIEW_FETCH_ROUTE, { url })
  } catch {
    return null
  }
  if (!r || r.ok !== true) return null
  const preview = coerceLinkPreview(r.preview)
  if (!preview || preview.url !== url) return null
  const rawImage = (r.preview as Record<string, unknown>).image
  const base64 = rawImage && typeof rawImage === 'object' ? (rawImage as Record<string, unknown>).base64 : undefined
  const imageUrl = preview.image ? linkPreviewBlobUrl(preview.image.mime, base64) : null
  return { preview, imageUrl }
}

/** The `linkPreview` a post carries: the cleaned preview, never bytes. */
export function linkPreviewPostField(p: LinkPreview): LinkPreview {
  const out: LinkPreview = { url: p.url }
  if (p.canonicalUrl) out.canonicalUrl = p.canonicalUrl
  if (p.title) out.title = p.title
  if (p.siteName) out.siteName = p.siteName
  if (p.description) out.description = p.description
  if (p.image) out.image = { ref: p.image.ref, width: p.image.width, height: p.image.height, mime: p.image.mime }
  return out
}

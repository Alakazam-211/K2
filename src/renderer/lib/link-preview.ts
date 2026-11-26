// Link previews on Thread messages (prd-link-previews-v1, daemon feature
// `link-preview-v1`). The sender's daemon fetches the page once, before
// sending; the preview rides the message as `linkPreview` (text fields plus
// an image *reference*). Receivers never contact the site.
//
// Everything here treats a preview as untrusted sender text (§6):
//
//   - `coerceLinkPreview` re-applies the §3 rules whatever the server sent:
//     http(s) URLs only (≤ 2048, no user:password), controls, bidi marks,
//     zero-width and tag characters stripped, whitespace squashed, fields
//     cut to their caps on a code-point boundary. Anything invalid is
//     dropped (a bad `url` drops the whole preview; a bad image drops the
//     image; an unknown image type draws the card without one).
//   - `linkPreviewHost` is the real host, from `url` (never `siteName`).
//   - `linkPreviewOpenUrl` opens `url`, or `canonicalUrl` only when both
//     have the same host.
//   - `linkPreviewInText` draws a card only when `url` is in the words.
//
// The picture is read only through the daemon's door
// (`GET /cli/thread/link-preview-image`), lazily, and kept as a `blob:` URL
// in a small cache keyed by `ref`. A remote image URL is never loaded.

import { daemonCliGet } from '@/lib/daemon-cli'
import { httpStatusOf } from '@/lib/daemon-http-error'
import { linkHrefsIn } from '@/lib/linkified-text'
import { REPORTED_FEATURES } from '@/lib/reported-features'
import type { ServerScope } from '@/kessel/server-scope'

/** The `/boot-status` feature: no card, chip or field without it. */
export const LINK_PREVIEW_FEATURE = REPORTED_FEATURES['link-preview-v1']

/** The image door. */
export const LINK_PREVIEW_IMAGE_ROUTE = 'thread/link-preview-image'

export const LINK_PREVIEW_CAPS = {
  url: 2048,
  title: 200,
  siteName: 80,
  description: 300,
  ref: 128,
  side: 600,
} as const

/** Image types a receiver draws (v1 writes JPEG; all three are accepted). */
export const LINK_PREVIEW_IMAGE_MIMES: ReadonlySet<string> = new Set(['image/jpeg', 'image/png', 'image/webp'])

export interface LinkPreviewImage {
  ref: string
  width: number
  height: number
  mime: string
}

/** The §3 field, after `coerceLinkPreview`. */
export interface LinkPreview {
  url: string
  canonicalUrl?: string
  title?: string
  siteName?: string
  description?: string
  image?: LinkPreviewImage
}

// The daemon's `strip_untrusted_controls` set, as code-point ranges: C0
// and C1 controls (and DEL), the Arabic letter mark, zero-width characters
// and the LTR/RTL marks, bidi embeddings and overrides, the word joiner,
// bidi isolates, the BOM, and tag characters. Written as numbers so no
// invisible character sits in this file.
const UNTRUSTED_RANGES: ReadonlyArray<readonly [number, number]> = [
  [0x0000, 0x001f],
  [0x007f, 0x009f],
  [0x061c, 0x061c],
  [0x200b, 0x200f],
  [0x202a, 0x202e],
  [0x2060, 0x2060],
  [0x2066, 0x2069],
  [0xfeff, 0xfeff],
  [0xe0000, 0xe007f],
]
// Line and paragraph breaks and tabs: they become spaces (before the
// controls go), so "a\nb" reads "a b", not "ab".
const BREAK_CODES: ReadonlySet<number> = new Set([0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x85, 0x2028, 0x2029])

function untrusted(cp: number): boolean {
  return UNTRUSTED_RANGES.some(([lo, hi]) => cp >= lo && cp <= hi)
}

/** Has `s` a character the clean would drop? */
export function hasUntrustedChar(s: string): boolean {
  for (const ch of s) if (untrusted(ch.codePointAt(0) ?? 0)) return true
  return false
}

/** One cleaned text field: breaks to spaces, untrusted characters gone,
 *  whitespace runs squashed, cut to `cap` code points. Empty is none. */
export function cleanLinkPreviewText(raw: unknown, cap: number): string | undefined {
  if (typeof raw !== 'string') return undefined
  let kept = ''
  for (const ch of raw) {
    const cp = ch.codePointAt(0) ?? 0
    if (BREAK_CODES.has(cp)) kept += ' '
    else if (!untrusted(cp)) kept += ch
  }
  const squashed = kept.replace(/\s+/g, ' ').trim()
  const cut = Array.from(squashed).slice(0, cap).join('').trim()
  return cut || undefined
}

/** A URL a preview may carry: http(s), ≤ 2048 chars, no user:password, and
 *  nothing invisible or whitespace in it (a URL parser would drop those
 *  silently). The URL as sent, else null. */
export function linkPreviewUrlOk(raw: unknown): string | null {
  if (typeof raw !== 'string' || !raw || raw.length > LINK_PREVIEW_CAPS.url) return null
  if (/\s/.test(raw) || hasUntrustedChar(raw)) return null
  let u: URL
  try {
    u = new URL(raw)
  } catch {
    return null
  }
  if (u.protocol !== 'http:' && u.protocol !== 'https:') return null
  if (u.username || u.password || !u.hostname) return null
  return raw
}

function coerceImage(raw: unknown): LinkPreviewImage | undefined {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return undefined
  const o = raw as Record<string, unknown>
  const ref = o.ref
  if (typeof ref !== 'string' || !ref || ref.length > LINK_PREVIEW_CAPS.ref || !/^[\x21-\x7e]+$/.test(ref)) return undefined
  const side = (v: unknown): number | null =>
    typeof v === 'number' && Number.isInteger(v) && v >= 1 && v <= LINK_PREVIEW_CAPS.side ? v : null
  const width = side(o.width)
  const height = side(o.height)
  if (width === null || height === null) return undefined
  // An unknown type: the card, without its picture (§9).
  const mime = typeof o.mime === 'string' ? o.mime.toLowerCase() : ''
  if (!LINK_PREVIEW_IMAGE_MIMES.has(mime)) return undefined
  return { ref, width, height, mime }
}

/** The doc's `linkPreview`, cleaned (§3, §6); null when it has no valid
 *  `url`. Never throws. */
export function coerceLinkPreview(raw: unknown): LinkPreview | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const o = raw as Record<string, unknown>
  const url = linkPreviewUrlOk(o.url)
  if (!url) return null
  const out: LinkPreview = { url }
  const canonicalUrl = linkPreviewUrlOk(o.canonicalUrl)
  if (canonicalUrl) out.canonicalUrl = canonicalUrl
  const title = cleanLinkPreviewText(o.title, LINK_PREVIEW_CAPS.title)
  if (title) out.title = title
  const siteName = cleanLinkPreviewText(o.siteName, LINK_PREVIEW_CAPS.siteName)
  if (siteName) out.siteName = siteName
  const description = cleanLinkPreviewText(o.description, LINK_PREVIEW_CAPS.description)
  if (description) out.description = description
  const image = coerceImage(o.image)
  if (image) out.image = image
  return out
}

/** A URL's host as the card shows it: lowercase, a leading `www.` gone, an
 *  IDN in its `xn--` form (the URL parser's own). '' when it isn't a URL. */
export function linkPreviewHost(url: string): string {
  try {
    return new URL(url).hostname.toLowerCase().replace(/^www\./, '')
  } catch {
    return ''
  }
}

/** The path (and query) shown when a preview has no title; '' for `/`. */
export function linkPreviewPath(url: string): string {
  try {
    const u = new URL(url)
    const p = `${u.pathname}${u.search}`
    return p === '/' ? '' : p
  } catch {
    return ''
  }
}

/** What a tap opens: `url`, or `canonicalUrl` only on the very same host. */
export function linkPreviewOpenUrl(p: Pick<LinkPreview, 'url' | 'canonicalUrl'>): string {
  if (!p.canonicalUrl) return p.url
  const host = linkPreviewHost(p.url)
  return host && host === linkPreviewHost(p.canonicalUrl) ? p.canonicalUrl : p.url
}

/** Is `url` one of the links in the message's words (after the same
 *  trailing-punctuation trim `LinkifiedText` does)? No card otherwise. */
export function linkPreviewInText(url: string, text: string | null | undefined): boolean {
  if (!text) return false
  return linkHrefsIn(text).includes(url)
}

// ── The image door ───────────────────────────────────────────────────────

/** How many pictures stay cached (object URLs) before the oldest goes. */
export const LINK_PREVIEW_IMAGE_CACHE_MAX = 64

/** ref → its picture (insertion order = recency). */
const images = new Map<string, Promise<string>>()
const resolved = new Map<string, string>()
/** Doors that answered `no_image` (or another refusal that won't change). */
const noImage = new Set<string>()

function decodeBase64(b64: string): Uint8Array {
  const bin = atob(b64)
  const out = new Uint8Array(bin.length)
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i)
  return out
}

/** A picture's bytes as a `blob:` URL; null when the answer isn't one. */
export function linkPreviewBlobUrl(mime: unknown, base64: unknown): string | null {
  const m = typeof mime === 'string' ? mime.toLowerCase() : ''
  if (!LINK_PREVIEW_IMAGE_MIMES.has(m) || typeof base64 !== 'string' || !base64) return null
  let bytes: Uint8Array
  try {
    bytes = decodeBase64(base64)
  } catch {
    return null
  }
  return URL.createObjectURL(new Blob([bytes as BlobPart], { type: m }))
}

function doorKey(scope: ServerScope, addr: string, docId: string): string {
  return [scope.hostKey, addr, docId].join('\u0000')
}

function evictOverflow(): void {
  while (images.size > LINK_PREVIEW_IMAGE_CACHE_MAX) {
    const oldest = images.keys().next().value as string
    images.delete(oldest)
    const url = resolved.get(oldest)
    resolved.delete(oldest)
    if (url) URL.revokeObjectURL(url)
  }
}

/** The cached picture for `ref`, or null. */
export function peekLinkPreviewImage(ref: string): string | null {
  return resolved.get(ref) ?? null
}

/** The picture of message `docId`'s preview, read through the Thread's
 *  door on `scope` and cached by `ref` (one fetch shared while in flight).
 *  Rejects when there is none; a 404/403 is remembered for that door. */
export function loadLinkPreviewImage(scope: ServerScope, addr: string, docId: string, ref: string): Promise<string> {
  const hit = images.get(ref)
  if (hit) {
    images.delete(ref)
    images.set(ref, hit)
    return hit
  }
  const door = doorKey(scope, addr, docId)
  if (noImage.has(door)) return Promise.reject(new Error('no_image'))
  const promise = daemonCliGet<Record<string, unknown>>(scope, LINK_PREVIEW_IMAGE_ROUTE, { addr, id: docId }).then(
    (r) => {
      const url = r && r.ok !== false ? linkPreviewBlobUrl(r.mime, r.base64) : null
      if (!url) throw new Error('the server sent no picture for this preview')
      if (images.get(ref) === promise) resolved.set(ref, url)
      else URL.revokeObjectURL(url)
      return url
    },
    (err: unknown) => {
      const status = httpStatusOf(err)
      if (status === 404 || status === 403) noImage.add(door)
      throw err
    },
  )
  promise.catch(() => {
    if (images.get(ref) === promise) images.delete(ref)
  })
  images.set(ref, promise)
  evictOverflow()
  return promise
}

/** Test-only: empty the picture cache (revoking what it held). */
export function __resetLinkPreviewImagesForTests(): void {
  for (const url of resolved.values()) URL.revokeObjectURL(url)
  images.clear()
  resolved.clear()
  noImage.clear()
}

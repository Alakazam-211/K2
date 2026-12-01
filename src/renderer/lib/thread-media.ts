// Which Thread attachments open in the Thread's pop-up viewer, and how a
// video or a sound reaches its player (Rosson 2026-12-01: "open everything
// from a Thread in a pop-up first"; this step: every image type, video and
// sound. A click in the Files drawer still opens a tab).
//
// The decision is by the file's extension AND the content type the daemon
// gave it, never by its bytes: both must name the same kind (an `.mp4`
// typed `text/html` is no video), and an unknown type
// (`application/octet-stream`, from a file sent before its type was in the
// daemon's table) leaves the extension to decide. Then the webview must be
// able to show it:
//   - an image: every type, except HEIC/HEIF and TIFF, which only Apple's
//     WebKit (the macOS app, Safari) decodes; elsewhere they open as a tab,
//     as before (their in-Thread picture is the daemon's JPEG, which every
//     webview draws);
//   - a video or a sound: `canPlayType` of its type says yes (a `.mov` in a
//     Chromium webview, a FLAC in an old WebKitGTK: a tab).
//
// Images reach the viewer as today (`lib/thread-image-thumbs`: the daemon's
// thumbnail, then the whole picture through `mode=preview`, drawn only via
// `<img src>` from a `blob:` URL, an SVG sanitized by the daemon). Video and
// sound are never read whole: the daemon mints a short-lived download token
// for the attachment (`POST /cli/thread/attachment/token`, the same rights
// as Download: a person, or an App guest with `files:download`) and the
// player streams the transfer door (`GET /_k2/transfers/downloads/<id>`,
// HTTP Range, 206/416) with the token in the query. The door's content type
// (the mint answer's `mime`) must be the same kind again. A ticket's files
// (no token route), a view-only room (never posts) and a server without the
// route get no player: the chip, and a tab on click.

import type { ThreadFileObject } from '@/components/SessionView/overlayThread'
import { mintAttachmentLink, type FileLink } from '@/lib/file-link'
import type { ThreadImageRef } from '@/lib/thread-image-thumbs'

export type ThreadMediaKind = 'image' | 'video' | 'audio'

/** Extension → the content type the daemon gives it, per kind. `.ogg` is
 *  sound (Vorbis or Opus); a video is `.ogv`. */
export const THREAD_MEDIA_EXTS: Readonly<Record<ThreadMediaKind, Readonly<Record<string, string>>>> = {
  image: {
    png: 'image/png',
    jpg: 'image/jpeg',
    jpeg: 'image/jpeg',
    gif: 'image/gif',
    webp: 'image/webp',
    avif: 'image/avif',
    bmp: 'image/bmp',
    ico: 'image/x-icon',
    svg: 'image/svg+xml',
    heic: 'image/heic',
    heif: 'image/heif',
    tif: 'image/tiff',
    tiff: 'image/tiff',
  },
  video: {
    mp4: 'video/mp4',
    m4v: 'video/mp4',
    webm: 'video/webm',
    mov: 'video/quicktime',
    ogv: 'video/ogg',
  },
  audio: {
    mp3: 'audio/mpeg',
    m4a: 'audio/mp4',
    aac: 'audio/aac',
    wav: 'audio/wav',
    ogg: 'audio/ogg',
    oga: 'audio/ogg',
    opus: 'audio/ogg',
    flac: 'audio/flac',
  },
}

/** Content types each kind accepts from the daemon (stored or served). */
const KIND_MIMES: Readonly<Record<ThreadMediaKind, ReadonlySet<string>>> = {
  image: new Set([
    'image/png',
    'image/jpeg',
    'image/gif',
    'image/webp',
    'image/avif',
    'image/bmp',
    'image/x-ms-bmp',
    'image/x-icon',
    'image/vnd.microsoft.icon',
    'image/svg+xml',
    'image/heic',
    'image/heif',
    'image/tiff',
  ]),
  video: new Set(['video/mp4', 'video/x-m4v', 'video/webm', 'video/quicktime', 'video/ogg']),
  audio: new Set([
    'audio/mpeg',
    'audio/mp3',
    'audio/mp4',
    'audio/x-m4a',
    'audio/aac',
    'audio/wav',
    'audio/x-wav',
    'audio/wave',
    'audio/ogg',
    'audio/opus',
    'audio/flac',
    'audio/x-flac',
  ]),
}

/** A type that says nothing: the extension decides. */
const UNKNOWN_MIMES: ReadonlySet<string> = new Set(['', 'application/octet-stream'])

/** Images only Apple's WebKit decodes. */
const APPLE_ONLY_IMAGE_EXTS: ReadonlySet<string> = new Set(['heic', 'heif', 'tif', 'tiff'])

/** `"Video/MP4; codecs=x"` → `"video/mp4"`. */
export function bareMime(mime: string | null | undefined): string {
  return (mime ?? '').toLowerCase().split(';')[0].trim()
}

/** The lower-case extension of a file's name (else its path). */
export function threadFileExt(f: Pick<ThreadFileObject, 'name' | 'path'>): string {
  const name = (f.name || f.path || '').split('/').pop() ?? ''
  const dot = name.lastIndexOf('.')
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : ''
}

/** What this attachment is (image, video, sound) by its extension and its
 *  content type together, or null. A type of another kind wins over the
 *  name: never media. */
export function threadMediaKind(f: Pick<ThreadFileObject, 'mime' | 'name' | 'path'>): ThreadMediaKind | null {
  const ext = threadFileExt(f)
  const mime = bareMime(f.mime)
  for (const kind of ['image', 'video', 'audio'] as const) {
    if (!(ext in THREAD_MEDIA_EXTS[kind])) continue
    if (UNKNOWN_MIMES.has(mime) || KIND_MIMES[kind].has(mime)) return kind
    return null
  }
  return null
}

/** The type a player is asked about: the daemon's when it is of the
 *  kind, else the extension's. */
export function threadMediaMime(f: Pick<ThreadFileObject, 'mime' | 'name' | 'path'>): string {
  const kind = threadMediaKind(f)
  if (!kind) return ''
  const mime = bareMime(f.mime)
  if (KIND_MIMES[kind].has(mime)) return mime
  return THREAD_MEDIA_EXTS[kind][threadFileExt(f)] ?? ''
}

/** What this webview can show. Injectable for tests. */
export interface ThreadMediaEnv {
  /** HEIC/HEIF and TIFF in an `<img>` (Apple's WebKit only). */
  appleImages: boolean
  /** `<video>` / `<audio>` `canPlayType(mime)` said "maybe" or "probably". */
  canPlay: (kind: 'video' | 'audio', mime: string) => boolean
}

/** Apple's WebKit (the macOS app's WKWebView, Safari on a Mac or an
 *  iPhone), not Chromium, Firefox or WebKitGTK (Linux). */
export function isAppleWebKit(ua: string, platform = ''): boolean {
  if (!/AppleWebKit/i.test(ua)) return false
  if (/Chrome|Chromium|CriOS|Edg|OPR|Firefox|FxiOS|Android|Linux|Windows/i.test(ua)) return false
  return /Mac|iPhone|iPad|iPod/i.test(`${platform} ${ua}`)
}

const playable = new Map<string, boolean>()

/** This webview, asked once per type. */
export function browserMediaEnv(): ThreadMediaEnv {
  const nav = typeof navigator === 'undefined' ? null : navigator
  return {
    appleImages: nav ? isAppleWebKit(nav.userAgent ?? '', nav.platform ?? '') : false,
    canPlay: (kind, mime) => {
      const key = `${kind}|${mime}`
      const hit = playable.get(key)
      if (hit !== undefined) return hit
      let ok = false
      try {
        if (typeof document !== 'undefined') {
          const el = document.createElement(kind)
          ok = typeof el.canPlayType === 'function' && el.canPlayType(mime) !== ''
        }
      } catch {
        ok = false
      }
      playable.set(key, ok)
      return ok
    },
  }
}

/** Does a click on this attachment (from a Thread) open the pop-up viewer?
 *  False: it opens as a tab, as before. */
export function threadMediaOpensInViewer(
  f: Pick<ThreadFileObject, 'mime' | 'name' | 'path'>,
  env: ThreadMediaEnv = browserMediaEnv(),
): ThreadMediaKind | null {
  const kind = threadMediaKind(f)
  if (!kind) return null
  if (kind === 'image') return APPLE_ONLY_IMAGE_EXTS.has(threadFileExt(f)) && !env.appleImages ? null : 'image'
  const mime = threadMediaMime(f)
  return mime && env.canPlay(kind, playerAsk(f, mime)) ? kind : null
}

/** What `canPlayType` is asked: the type, with Opus named for `.opus` (a
 *  webview with Vorbis but no Opus plays `.ogg`, not `.opus`). */
export function playerAsk(f: Pick<ThreadFileObject, 'name' | 'path'>, mime: string): string {
  return threadFileExt(f) === 'opus' && mime === 'audio/ogg' ? 'audio/ogg; codecs="opus"' : mime
}

/** Images the daemon can't thumbnail but a webview draws (AVIF: no
 *  decoder on the server): the card shows the whole picture instead, up to
 *  this size; larger, the chip. */
export const THREAD_CARD_FULL_MAX_BYTES = 8 * 1024 * 1024
const CARD_FROM_FULL_EXTS: ReadonlySet<string> = new Set(['avif'])

/** Does this picture's card draw from the whole image (no thumbnail)? */
export function threadCardUsesFull(f: Pick<ThreadFileObject, 'mime' | 'name' | 'path'>): boolean {
  return threadMediaKind(f) === 'image' && CARD_FROM_FULL_EXTS.has(threadFileExt(f))
}

// ── Players' links ───────────────────────────────────────────────────────

/** A player's link lives this long; a new one is minted when less than
 *  {@link LINK_RENEW_SECS} is left. */
export const PLAYER_LINK_TTL_SECS = 3600
const LINK_RENEW_SECS = 300

/** A link a player may use: its URL and the door's content type. */
export interface PlayerLink {
  url: string
  mime: string
}

/** Why there is no player: `door` = no token door for this attachment
 *  (a ticket); `type` = the door's content type isn't this kind. */
export class ThreadMediaLinkError extends Error {
  readonly reason: 'door' | 'type' | 'refused'
  constructor(message: string, reason: 'door' | 'type' | 'refused') {
    super(message)
    this.name = 'ThreadMediaLinkError'
    this.reason = reason
  }
}

type Mint = typeof mintAttachmentLink

interface LinkEntry {
  promise: Promise<PlayerLink>
  until: number
}

const links = new Map<string, LinkEntry>()
const LINKS_MAX = 64

function linkKey(ref: ThreadImageRef): string {
  return [ref.scope.hostKey, ref.addr ?? '', ref.docId, ref.n, ref.modifiedAt ?? ''].join('\u0000')
}

/** The streaming link for a video or sound attachment: one mint shared by
 *  the card and the viewer, kept until shortly before it expires. A
 *  refusal is not kept (the next ask mints again). */
export function threadMediaLink(
  ref: ThreadImageRef,
  file: Pick<ThreadFileObject, 'mime' | 'name' | 'path'>,
  kind: 'video' | 'audio',
  opts: { mint?: Mint; now?: () => number } = {},
): Promise<PlayerLink> {
  const now = opts.now ?? Date.now
  if (!ref.addr || ref.read) {
    return Promise.reject(new ThreadMediaLinkError('this attachment has no streaming door', 'door'))
  }
  const key = linkKey(ref)
  const hit = links.get(key)
  if (hit && hit.until > now()) return hit.promise
  const mint = opts.mint ?? mintAttachmentLink
  const entry: LinkEntry = { until: now() + (PLAYER_LINK_TTL_SECS - LINK_RENEW_SECS) * 1000, promise: Promise.resolve(null as never) }
  entry.promise = mint(ref.scope, { addr: ref.addr, docId: ref.docId, n: ref.n }, file.name ?? 'file', PLAYER_LINK_TTL_SECS).then(
    (link: FileLink) => {
      const served = bareMime(link.mime)
      // The door's type must be this kind (the served content type), or a
      // type that says nothing about a name that does.
      const ok = KIND_MIMES[kind].has(served) || (UNKNOWN_MIMES.has(served) && threadMediaKind(file) === kind)
      if (!ok) throw new ThreadMediaLinkError(`the server serves this file as ${served || 'an unknown type'}, not ${kind}`, 'type')
      return { url: link.url, mime: KIND_MIMES[kind].has(served) ? served : threadMediaMime(file) }
    },
    (err: unknown) => {
      throw err instanceof ThreadMediaLinkError
        ? err
        : new ThreadMediaLinkError(err instanceof Error ? err.message : String(err), 'refused')
    },
  )
  entry.promise.then(
    () => undefined,
    () => {
      if (links.get(key) === entry) links.delete(key)
    },
  )
  links.set(key, entry)
  while (links.size > LINKS_MAX) {
    const oldest = links.keys().next().value as string
    links.delete(oldest)
  }
  return entry.promise
}

/** A video's first frame as its poster: the media fragment makes WebKit
 *  paint a frame with `preload="metadata"` (it otherwise shows nothing
 *  until play). */
export function posterFrameUrl(url: string): string {
  return url.includes('#') ? url : `${url}#t=0.1`
}

/** Test-only. */
export function __resetThreadMediaForTests(): void {
  links.clear()
  playable.clear()
}

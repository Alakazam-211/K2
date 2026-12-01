// Which Thread attachments open in the pop-up viewer (0.46.20, Rosson
// 2026-12-01), and the streaming link of a video or a sound. Fail loud.
//
//   1. Each extension → image / video / sound, by extension AND content
//      type; a type of another kind is never media; an unknown type lets the
//      extension decide.
//   2. The viewer or a tab: HEIC/HEIF/TIFF only in Apple's WebKit; a video
//      or a sound only when the webview's `canPlayType` says so.
//   3. The streaming link: the Thread door only (a ticket has none), a
//      one-hour token, the door's content type checked, shared and renewed.
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
}))

import { fakeScope } from '@/test-utils/fake-scope'
import type { ThreadImageRef } from '@/lib/thread-image-thumbs'
import {
  PLAYER_LINK_TTL_SECS,
  THREAD_MEDIA_EXTS,
  ThreadMediaLinkError,
  __resetThreadMediaForTests,
  isAppleWebKit,
  playerAsk,
  posterFrameUrl,
  threadCardUsesFull,
  threadMediaKind,
  threadMediaLink,
  threadMediaOpensInViewer,
  type ThreadMediaEnv,
} from './thread-media'

beforeEach(() => __resetThreadMediaForTests())

const file = (name: string, mime = '') => ({ name, path: `media/${name}`, mime })

const APPLE: ThreadMediaEnv = { appleImages: true, canPlay: () => true }
const CHROMIUM: ThreadMediaEnv = {
  appleImages: false,
  canPlay: (_k, mime) => !['video/quicktime', 'audio/flac'].includes(mime),
}

describe('what a Thread attachment is', () => {
  const cases: Array<[string, string, 'image' | 'video' | 'audio']> = [
    ['a.png', 'image/png', 'image'],
    ['a.jpg', 'image/jpeg', 'image'],
    ['a.JPEG', 'image/jpeg', 'image'],
    ['a.gif', 'image/gif', 'image'],
    ['a.webp', 'image/webp', 'image'],
    ['a.avif', 'image/avif', 'image'],
    ['a.bmp', 'image/bmp', 'image'],
    ['a.ico', 'image/x-icon', 'image'],
    ['a.svg', 'image/svg+xml', 'image'],
    ['a.heic', 'image/heic', 'image'],
    ['a.heif', 'image/heif', 'image'],
    ['a.tiff', 'image/tiff', 'image'],
    ['a.mp4', 'video/mp4', 'video'],
    ['a.m4v', 'video/mp4', 'video'],
    ['a.webm', 'video/webm', 'video'],
    ['a.mov', 'video/quicktime', 'video'],
    ['a.ogv', 'video/ogg', 'video'],
    ['a.mp3', 'audio/mpeg', 'audio'],
    ['a.m4a', 'audio/mp4', 'audio'],
    ['a.aac', 'audio/aac', 'audio'],
    ['a.wav', 'audio/wav', 'audio'],
    ['a.ogg', 'audio/ogg', 'audio'],
    ['a.oga', 'audio/ogg', 'audio'],
    ['a.opus', 'audio/ogg', 'audio'],
    ['a.flac', 'audio/flac', 'audio'],
  ]
  for (const [name, mime, kind] of cases) {
    it(`${name} typed ${mime} is ${kind}; typed unknown too`, () => {
      expect(threadMediaKind(file(name, mime))).toBe(kind)
      expect(threadMediaKind(file(name, 'application/octet-stream'))).toBe(kind)
      expect(threadMediaKind(file(name))).toBe(kind)
      expect(THREAD_MEDIA_EXTS[kind][name.split('.').pop()!.toLowerCase()]).toBe(mime)
    })
  }

  it('a type of another kind wins over the name: never media', () => {
    expect(threadMediaKind(file('a.mp4', 'text/html'))).toBeNull()
    expect(threadMediaKind(file('a.png', 'application/javascript'))).toBeNull()
    expect(threadMediaKind(file('a.svg', 'text/html'))).toBeNull()
    expect(threadMediaKind(file('a.mp3', 'video/mp4'))).toBeNull()
  })

  it('a name that is no media type is never media, whatever its type says', () => {
    expect(threadMediaKind(file('run.js', 'video/mp4'))).toBeNull()
    expect(threadMediaKind(file('page.html', 'image/png'))).toBeNull()
    expect(threadMediaKind(file('noext', 'image/png'))).toBeNull()
    expect(threadMediaKind(file('a.mkv', 'video/x-matroska'))).toBeNull()
  })

  it('AVIF cards draw from the whole picture (no server decoder); others from a thumbnail', () => {
    expect(threadCardUsesFull(file('a.avif', 'image/avif'))).toBe(true)
    expect(threadCardUsesFull(file('a.png', 'image/png'))).toBe(false)
    expect(threadCardUsesFull(file('a.mp4', 'video/mp4'))).toBe(false)
  })
})

describe('the viewer, or a tab', () => {
  it('every image type opens in the viewer in Apple WebKit', () => {
    for (const ext of Object.keys(THREAD_MEDIA_EXTS.image)) {
      expect(threadMediaOpensInViewer(file(`a.${ext}`), APPLE), ext).toBe('image')
    }
  })

  it('HEIC, HEIF and TIFF open as a tab where the webview can’t decode them; the rest open in the viewer', () => {
    for (const ext of ['heic', 'heif', 'tif', 'tiff']) {
      expect(threadMediaOpensInViewer(file(`a.${ext}`), CHROMIUM), ext).toBeNull()
    }
    for (const ext of ['png', 'jpg', 'gif', 'webp', 'avif', 'bmp', 'ico', 'svg']) {
      expect(threadMediaOpensInViewer(file(`a.${ext}`), CHROMIUM), ext).toBe('image')
    }
  })

  it('a video or a sound opens in the viewer only when the webview plays its type', () => {
    expect(threadMediaOpensInViewer(file('a.mp4', 'video/mp4'), CHROMIUM)).toBe('video')
    expect(threadMediaOpensInViewer(file('a.webm'), CHROMIUM)).toBe('video')
    expect(threadMediaOpensInViewer(file('a.mov', 'video/quicktime'), CHROMIUM)).toBeNull()
    expect(threadMediaOpensInViewer(file('a.mov', 'video/quicktime'), APPLE)).toBe('video')
    expect(threadMediaOpensInViewer(file('a.mp3', 'audio/mpeg'), CHROMIUM)).toBe('audio')
    expect(threadMediaOpensInViewer(file('a.flac'), CHROMIUM)).toBeNull()
  })

  it('the player is asked about the daemon’s type, Opus by name', () => {
    const asked: string[] = []
    const env: ThreadMediaEnv = { appleImages: false, canPlay: (_k, m) => (asked.push(m), true) }
    threadMediaOpensInViewer(file('a.m4v', 'video/x-m4v'), env)
    threadMediaOpensInViewer(file('a.opus', 'application/octet-stream'), env)
    threadMediaOpensInViewer(file('a.ogg'), env)
    expect(asked).toEqual(['video/x-m4v', 'audio/ogg; codecs="opus"', 'audio/ogg'])
    expect(playerAsk(file('a.ogg'), 'audio/ogg')).toBe('audio/ogg')
  })

  it('Apple WebKit is the macOS app and Safari, never Chromium, Firefox or WebKitGTK', () => {
    expect(isAppleWebKit('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)', 'MacIntel')).toBe(true)
    expect(isAppleWebKit('Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1')).toBe(true)
    expect(isAppleWebKit('Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36', 'MacIntel')).toBe(false)
    expect(isAppleWebKit('Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36 Edg/131.0')).toBe(false)
    expect(isAppleWebKit('Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)', 'Linux x86_64')).toBe(false)
    expect(isAppleWebKit('Mozilla/5.0 (Macintosh; Intel Mac OS X 14.0; rv:133.0) Gecko/20100101 Firefox/133.0', 'MacIntel')).toBe(false)
  })

  it('a poster frame asks the first tenth of a second', () => {
    expect(posterFrameUrl('https://h/_k2/transfers/downloads/a?token=k2dn_x')).toBe('https://h/_k2/transfers/downloads/a?token=k2dn_x#t=0.1')
    expect(posterFrameUrl('https://h/x#t=2')).toBe('https://h/x#t=2')
  })
})

describe('the streaming link', () => {
  const scope = fakeScope('box.example')
  const ref: ThreadImageRef = { scope, addr: 'sales', docId: 'doc-1', n: 2, modifiedAt: 5 }
  const clip = file('clip.mp4', 'video/mp4')
  const answer = (mime: string) => ({ url: 'https://box.example/_k2/transfers/downloads/abc?token=k2dn_t', name: 'clip.mp4', size: 9, mime })

  it('mints a one-hour token through the Thread door and checks the served type', async () => {
    const mint = vi.fn(async () => answer('video/mp4'))
    const got = await threadMediaLink(ref, clip, 'video', { mint })
    expect(got).toEqual({ url: 'https://box.example/_k2/transfers/downloads/abc?token=k2dn_t', mime: 'video/mp4' })
    expect(mint).toHaveBeenCalledWith(scope, { addr: 'sales', docId: 'doc-1', n: 2 }, 'clip.mp4', PLAYER_LINK_TTL_SECS)
    expect(PLAYER_LINK_TTL_SECS).toBe(3600)
  })

  it('a served type of another kind is refused (never played)', async () => {
    const mint = vi.fn(async () => answer('text/html'))
    const err = await threadMediaLink(ref, clip, 'video', { mint }).catch((e: unknown) => e)
    expect(err).toBeInstanceOf(ThreadMediaLinkError)
    expect((err as ThreadMediaLinkError).reason).toBe('type')
  })

  it('an unknown served type passes only when the name is that kind', async () => {
    const mint = vi.fn(async () => answer('application/octet-stream'))
    await expect(threadMediaLink(ref, file('clip.webm'), 'video', { mint })).resolves.toEqual({
      url: 'https://box.example/_k2/transfers/downloads/abc?token=k2dn_t',
      mime: 'video/webm',
    })
    __resetThreadMediaForTests()
    await expect(threadMediaLink(ref, file('song.mp3'), 'video', { mint })).rejects.toMatchObject({ reason: 'type' })
  })

  it('a ticket (its own door) has no streaming link and mints nothing', async () => {
    const mint = vi.fn(async () => answer('video/mp4'))
    const ticketRef: ThreadImageRef = { scope, read: vi.fn(), sourceKey: 'ticket:t', docId: 'c', n: 0 }
    await expect(threadMediaLink(ticketRef, clip, 'video', { mint })).rejects.toMatchObject({ reason: 'door' })
    expect(mint).not.toHaveBeenCalled()
  })

  it('one mint is shared until shortly before it expires; a refusal is not kept', async () => {
    let t = 1_000_000
    const now = () => t
    const mint = vi.fn(async () => answer('video/mp4'))
    await threadMediaLink(ref, clip, 'video', { mint, now })
    await threadMediaLink(ref, clip, 'video', { mint, now })
    expect(mint).toHaveBeenCalledTimes(1)
    t += (PLAYER_LINK_TTL_SECS - 299) * 1000
    await threadMediaLink(ref, clip, 'video', { mint, now })
    expect(mint).toHaveBeenCalledTimes(2)

    __resetThreadMediaForTests()
    const refuse = vi.fn(async () => {
      throw new Error('403 cap_not_granted')
    })
    await expect(threadMediaLink(ref, clip, 'video', { mint: refuse, now })).rejects.toMatchObject({ reason: 'refused' })
    await expect(threadMediaLink(ref, clip, 'video', { mint: refuse, now })).rejects.toMatchObject({ reason: 'refused' })
    expect(refuse).toHaveBeenCalledTimes(2)
  })
})

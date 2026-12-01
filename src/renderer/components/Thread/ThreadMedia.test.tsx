// @vitest-environment jsdom
// Thread media in the pop-up viewer (0.46.20, Rosson 2026-12-01: "open
// everything from a Thread in a pop-up first"; this step: every image type,
// video and sound). Fail loud.
//
//   1. A video draws its first frame in the Thread (`preload="metadata"`,
//      muted, no controls, no autoplay) from the transfer door's streaming
//      link; a click opens the viewer's `<video controls>` (no autoplay).
//   2. A sound draws a compact `<audio controls preload="metadata">`; its
//      name opens the viewer's player.
//   3. A webview that can't play the type: the chip (and a tab on click).
//   4. No streaming link (refused, a ticket): the chip.
//   5. The viewer: name and size, ←/→ through the message's pictures and
//      videos (not while the player has focus), an error state that still
//      offers "Open in tab".
//   6. SVG only ever as `<img src="blob:…">` in the viewer too.
//   7. HEIC: the viewer in Apple's WebKit; a tab elsewhere (jsdom).
//   8. AVIF: the card draws from the whole picture (`mode=preview`).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  mint: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: h.daemonCliGet,
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/file-link', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/file-link')>()),
  mintAttachmentLink: h.mint,
}))

import type { JSX } from 'react'
import { act, cleanup, fireEvent, render, waitFor } from '@testing-library/react'
import type { ServerScope } from '@/kessel/server-scope'
import type { ThreadFileObject } from '@/components/SessionView/overlayThread'
import { fakeScope } from '@/test-utils/fake-scope'
import { __resetThreadThumbsForTests } from '@/lib/thread-image-thumbs'
import { __resetThreadMediaForTests } from '@/lib/thread-media'
import { ThreadFileActionsProvider, ThreadFileObjects, type ThreadFileActions } from './ThreadFileObjects'
import { ThreadAttachmentSourceProvider, ticketAttachmentSource, type ThreadAttachmentSource } from './ThreadImageObjects'

const ON = { ...fakeScope('box.example'), serverSupports: (f: string) => ['thread-attachments-v1', 'thread-images-v1'].includes(f) } as ServerScope
const DOOR = 'https://box.example/_k2/transfers/downloads/abc123?token=k2dn_tok'

let urlSeq = 0
const created: Blob[] = []
let playable: (type: string) => string
const realUA = navigator.userAgent

beforeEach(() => {
  __resetThreadThumbsForTests()
  __resetThreadMediaForTests()
  urlSeq = 0
  created.length = 0
  h.daemonCliGet.mockReset()
  h.mint.mockReset()
  h.daemonCliGet.mockImplementation(async (_s: unknown, _r: string, p: { mode: string; n: number }) => ({
    ok: true,
    kind: 'image',
    mime: 'image/png',
    width: 800,
    height: 600,
    base64: btoa(`${p.mode}-${p.n}`),
  }))
  h.mint.mockImplementation(async (_s: unknown, ref: { n: number }, name: string) => ({
    url: `${DOOR}-${ref.n}`,
    name,
    size: 10,
    mime: name.endsWith('.mp3') ? 'audio/mpeg' : 'video/mp4',
  }))
  // jsdom plays nothing; this webview plays MP4, WebM and MP3, not MOV.
  playable = (t) => (['video/mp4', 'video/webm', 'audio/mpeg'].includes(t) ? 'maybe' : '')
  vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockImplementation((t: string) => playable(t) as CanPlayTypeResult)
  ;(URL as unknown as { createObjectURL: (b: Blob) => string }).createObjectURL = (b: Blob) => {
    created.push(b)
    return `blob:m-${++urlSeq}`
  }
  ;(URL as unknown as { revokeObjectURL: (u: string) => void }).revokeObjectURL = () => undefined
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  Object.defineProperty(navigator, 'userAgent', { value: realUA, configurable: true })
})

function f(name: string, mime: string, extra: Partial<ThreadFileObject> = {}): ThreadFileObject {
  return { kind: 'file', state: 'ok', path: `media/${name}`, name, size: 2_202_009, mime, modifiedAt: 1, canDownload: true, ...extra }
}

function renderFiles(
  files: ThreadFileObject[],
  opts: { actions?: ThreadFileActions; source?: ThreadAttachmentSource } = {},
): ReturnType<typeof render> {
  let node: JSX.Element = <ThreadFileObjects files={files} mine={false} docId="doc-9" />
  if (opts.actions) node = <ThreadFileActionsProvider value={opts.actions}>{node}</ThreadFileActionsProvider>
  return render(
    <ThreadAttachmentSourceProvider value={opts.source ?? { scope: ON, addr: 'studio' }}>{node}</ThreadAttachmentSourceProvider>,
  )
}

const q = <T extends Element = HTMLElement>(sel: string): T | null => document.querySelector<T>(sel)

describe('a video in a Thread', () => {
  it('draws its first frame: preload metadata, muted, no controls, no autoplay, the streaming link', async () => {
    const { container } = renderFiles([f('demo.mp4', 'video/mp4')])
    await waitFor(() => expect(container.querySelector('[data-thread-video-poster]')).not.toBeNull())
    const v = container.querySelector('[data-thread-video-poster]') as HTMLVideoElement
    expect(v.getAttribute('src')).toBe(`${DOOR}-0#t=0.1`)
    expect(v.getAttribute('preload')).toBe('metadata')
    expect(v.muted).toBe(true)
    expect(v.hasAttribute('controls')).toBe(false)
    expect(v.hasAttribute('autoplay')).toBe(false)
    expect(h.mint).toHaveBeenCalledWith(ON, { addr: 'studio', docId: 'doc-9', n: 0 }, 'demo.mp4', 3600)
    // Name and size under it; never read whole through the JSON door.
    expect(container.querySelector('[data-thread-video] [data-thread-file-meta]')?.textContent).toBe('2.1 MB')
    expect(h.daemonCliGet).not.toHaveBeenCalled()
  })

  it('a click opens the viewer with the native player (controls, metadata only, no autoplay)', async () => {
    const { container } = renderFiles([f('demo.mp4', 'video/mp4')])
    await waitFor(() => expect(container.querySelector('[data-thread-video-poster]')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-video-open]') as HTMLElement)
    await waitFor(() => expect(q('[data-thread-media-viewer-video]')).not.toBeNull())
    const v = q<HTMLVideoElement>('[data-thread-media-viewer-video]')!
    expect(v.getAttribute('src')).toBe(`${DOOR}-0`)
    expect(v.hasAttribute('controls')).toBe(true)
    expect(v.getAttribute('preload')).toBe('metadata')
    expect(v.hasAttribute('autoplay')).toBe(false)
    expect(q('[data-thread-image-viewer-caption]')?.textContent).toBe('demo.mp4')
    expect(q('[data-thread-image-viewer-size]')?.textContent).toBe('2.1 MB')
    // One mint for the card and the viewer.
    expect(h.mint).toHaveBeenCalledTimes(1)
  })

  it('a type this webview can’t play stays the chip; a click opens its tab', async () => {
    const open = vi.fn()
    const { container } = renderFiles([f('take.mov', 'video/quicktime')], { actions: { open } })
    expect(container.querySelector('[data-thread-video]')).toBeNull()
    const chip = container.querySelector('[data-thread-file="media/take.mov"] [data-thread-file-open], button[data-thread-file="media/take.mov"]') as HTMLElement
    fireEvent.click(chip)
    expect(open).toHaveBeenCalledTimes(1)
    expect(q('[data-thread-image-viewer]')).toBeNull()
    expect(h.mint).not.toHaveBeenCalled()
  })

  it('a refused link (a guest without files:download, an older server) falls back to the chip', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    h.mint.mockRejectedValue(new Error('403 cap_not_granted'))
    const { container } = renderFiles([f('demo.mp4', 'video/mp4')])
    await waitFor(() => expect(container.querySelector('[data-thread-file="media/demo.mp4"]')).not.toBeNull())
    expect(container.querySelector('[data-thread-video]')).toBeNull()
  })

  it('a ticket has no streaming door: the chip, nothing minted', () => {
    const { container } = renderFiles([f('demo.mp4', 'video/mp4')], { source: ticketAttachmentSource(ON, 't-1') })
    expect(container.querySelector('[data-thread-video]')).toBeNull()
    expect(container.querySelector('[data-thread-file="media/demo.mp4"]')).not.toBeNull()
    expect(h.mint).not.toHaveBeenCalled()
  })

  it('a door that serves another type is never played: the chip', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    h.mint.mockResolvedValue({ url: DOOR, name: 'demo.mp4', size: 10, mime: 'text/html' })
    const { container } = renderFiles([f('demo.mp4', 'video/mp4')])
    await waitFor(() => expect(container.querySelector('[data-thread-file="media/demo.mp4"]')).not.toBeNull())
    expect(document.querySelector('video')).toBeNull()
  })
})

describe('a sound in a Thread', () => {
  it('draws a compact native player (controls, metadata only, no autoplay); its name opens the viewer', async () => {
    const { container } = renderFiles([f('note.mp3', 'audio/mpeg')])
    await waitFor(() => expect(container.querySelector('[data-thread-audio-player]')).not.toBeNull())
    const a = container.querySelector('[data-thread-audio-player]') as HTMLAudioElement
    expect(a.getAttribute('src')).toBe(`${DOOR}-0`)
    expect(a.hasAttribute('controls')).toBe(true)
    expect(a.getAttribute('preload')).toBe('metadata')
    expect(a.hasAttribute('autoplay')).toBe(false)
    fireEvent.click(container.querySelector('[data-thread-audio-open]') as HTMLElement)
    await waitFor(() => expect(q('[data-thread-media-viewer-audio]')).not.toBeNull())
    const big = q<HTMLAudioElement>('[data-thread-media-viewer-audio]')!
    expect(big.hasAttribute('controls')).toBe(true)
    expect(big.getAttribute('preload')).toBe('metadata')
    expect(big.hasAttribute('autoplay')).toBe(false)
  })

  it('a sound this webview can’t play stays the chip', () => {
    const { container } = renderFiles([f('take.flac', 'audio/flac')])
    expect(container.querySelector('[data-thread-audio]')).toBeNull()
    expect(container.querySelector('[data-thread-file="media/take.flac"]')).not.toBeNull()
  })
})

describe('the viewer with pictures and videos', () => {
  it('steps from a picture to a video with →; the arrows belong to a focused player', async () => {
    const { container } = renderFiles([f('a.png', 'image/png'), f('demo.webm', 'video/webm')])
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-image-open]') as HTMLElement)
    expect(q('[data-thread-image-viewer-count]')?.textContent).toBe('1 of 2')
    expect(q('[data-thread-image-viewer-next]')?.getAttribute('aria-label')).toBe('Next file')
    fireEvent.keyDown(window, { key: 'ArrowRight' })
    expect(q('[data-thread-image-viewer-count]')?.textContent).toBe('2 of 2')
    await waitFor(() => expect(q('[data-thread-media-viewer-video]')).not.toBeNull())
    const v = q<HTMLVideoElement>('[data-thread-media-viewer-video]')!
    fireEvent.keyDown(v, { key: 'ArrowLeft' })
    expect(q('[data-thread-image-viewer-count]')?.textContent).toBe('2 of 2')
    fireEvent.keyDown(window, { key: 'ArrowLeft' })
    expect(q('[data-thread-image-viewer-count]')?.textContent).toBe('1 of 2')
    // The strip shows from three; Esc closes.
    fireEvent.keyDown(window, { key: 'Escape' })
    await waitFor(() => expect(q('[data-thread-image-viewer]')).toBeNull())
  })

  it('a video that won’t load says so and still offers "Open in tab"', async () => {
    const open = vi.fn()
    const { container } = renderFiles([f('demo.mp4', 'video/mp4')], { actions: { open } })
    await waitFor(() => expect(container.querySelector('[data-thread-video-poster]')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-video-open]') as HTMLElement)
    await waitFor(() => expect(q('[data-thread-media-viewer-video]')).not.toBeNull())
    fireEvent.error(q('[data-thread-media-viewer-video]')!)
    const err = q('[data-thread-media-viewer-error]')!
    expect(err.textContent).toContain('Couldn’t load demo.mp4')
    expect(err.getAttribute('role')).toBe('alert')
    fireEvent.click(q('[data-thread-media-viewer-error-open-tab]')!)
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ path: 'media/demo.mp4' }))
    await waitFor(() => expect(q('[data-thread-image-viewer]')).toBeNull())
  })

  it('a picture that won’t load (no thumbnail, no whole picture) says so with "Open in tab"', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => undefined)
    const open = vi.fn()
    // The card's thumbnail comes; the whole picture is refused.
    h.daemonCliGet.mockImplementation(async (_s: unknown, _r: string, p: { mode: string }) => {
      if (p.mode === 'preview') throw new Error('500 io')
      return { ok: true, kind: 'image', mime: 'image/png', width: 8, height: 8, base64: btoa('t') }
    })
    const { container } = renderFiles([f('a.png', 'image/png')], { actions: { open } })
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-image-open]') as HTMLElement)
    // The thumbnail stays up while the whole picture failed.
    await waitFor(() => expect(q('[data-thread-image-viewer-picture]')).not.toBeNull())
    fireEvent.error(q('[data-thread-image-viewer-picture]')!)
    await waitFor(() => expect(q('[data-thread-media-viewer-error]')).not.toBeNull())
    fireEvent.click(q('[data-thread-media-viewer-error-open-tab]')!)
    expect(open).toHaveBeenCalledTimes(1)
  })

  it('an SVG in the viewer is only ever <img src="blob:…">, never markup', async () => {
    const svg = '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><rect width="9" height="9"/></svg>'
    h.daemonCliGet.mockResolvedValue({ ok: true, kind: 'image', mime: 'image/svg+xml', width: 9, height: 9, base64: btoa(svg), sanitized: true })
    const { container } = renderFiles([f('logo.svg', 'image/svg+xml')])
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-image-open]') as HTMLElement)
    await waitFor(() => expect(q('[data-thread-image-viewer-picture]')?.hasAttribute('data-full')).toBe(true))
    const img = q<HTMLImageElement>('[data-thread-image-viewer-picture]')!
    expect(img.tagName).toBe('IMG')
    expect(img.getAttribute('src')).toMatch(/^blob:m-\d+$/)
    expect(document.body.querySelector('svg rect, script')).toBeNull()
    expect(document.body.innerHTML).not.toContain('alert(1)')
    expect(created.every((b) => b.type === 'image/svg+xml')).toBe(true)
  })
})

describe('HEIC, ICO and AVIF', () => {
  it('HEIC outside Apple WebKit: the daemon’s JPEG thumbnail in the Thread, a tab on click (no viewer)', async () => {
    const open = vi.fn()
    const { container } = renderFiles([f('shot.heic', 'image/heic')], { actions: { open } })
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-image-open]') as HTMLElement)
    expect(q('[data-thread-image-viewer]')).toBeNull()
    expect(open).toHaveBeenCalledTimes(1)
    expect(open.mock.calls[0][0]).toMatchObject({ path: 'media/shot.heic' })
  })

  it('HEIC in Apple WebKit (the macOS app): the viewer', async () => {
    Object.defineProperty(navigator, 'userAgent', {
      value: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)',
      configurable: true,
    })
    const open = vi.fn()
    const { container } = renderFiles([f('shot.heic', 'image/heic')], { actions: { open } })
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    fireEvent.click(container.querySelector('[data-thread-image-open]') as HTMLElement)
    expect(q('[data-thread-image-viewer]')).not.toBeNull()
    expect(open).not.toHaveBeenCalled()
  })

  it('ICO: a thumbnail card that opens in the viewer', async () => {
    const { container } = renderFiles([f('favicon.ico', 'image/x-icon')])
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    expect(h.daemonCliGet.mock.calls[0][2]).toEqual({ addr: 'studio', id: 'doc-9', n: 0, mode: 'thumb', px: 512 })
    fireEvent.click(container.querySelector('[data-thread-image-open]') as HTMLElement)
    expect(q('[data-thread-image-viewer]')).not.toBeNull()
  })

  it('AVIF: the card draws from the whole picture (no thumbnail on the server); too big: the chip', async () => {
    h.daemonCliGet.mockResolvedValue({ ok: true, kind: 'image', mime: 'image/avif', width: 8, height: 8, base64: btoa('avif') })
    const { container } = renderFiles([f('photo.avif', 'image/avif', { size: 300_000 })])
    await waitFor(() => expect(container.querySelector('[data-thread-image] img')).not.toBeNull())
    expect(h.daemonCliGet.mock.calls[0][2]).toEqual({ addr: 'studio', id: 'doc-9', n: 0, mode: 'preview' })
    expect(created[0].type).toBe('image/avif')
    cleanup()
    h.daemonCliGet.mockClear()
    const big = renderFiles([f('huge.avif', 'image/avif', { size: 40 * 1024 * 1024 })])
    expect(big.container.querySelector('[data-thread-image]')).toBeNull()
    expect(big.container.querySelector('[data-thread-file="media/huge.avif"]')).not.toBeNull()
    expect(h.daemonCliGet).not.toHaveBeenCalled()
  })

  it('a .png the daemon typed as something else is no picture: the chip', async () => {
    await act(async () => {
      renderFiles([f('x.png', 'text/html')])
    })
    expect(q('[data-thread-image]')).toBeNull()
    expect(h.daemonCliGet).not.toHaveBeenCalled()
  })
})

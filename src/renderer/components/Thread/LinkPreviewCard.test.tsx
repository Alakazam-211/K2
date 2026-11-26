// @vitest-environment jsdom
// Link preview cards on Thread messages (prd-link-previews-v1 §6, §7.1,
// daemon feature `link-preview-v1`). Fail loud.
//
//   1. The field is cleaned again on every receiver: controls, bidi marks,
//      zero-width and tag characters stripped, caps cut on a code-point
//      boundary, a bad url drops the preview, a bad image drops the image.
//   2. The host line is the link's real host, never `siteName`.
//   3. A tap opens `url`; `canonicalUrl` only on the same host.
//   4. No card: url not in the words, a deleted message, no feature, no
//      Thread source.
//   5. The picture comes only through the Thread's door, cached by `ref`.
//   6. Glass and Terminal, light and dark: tokens, layout, 4.5:1.
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  opened: [] as string[],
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
vi.mock('@/lib/open-off-origin-http', () => ({
  openOffOriginHttp: (href: string) => {
    h.opened.push(href)
  },
}))

import { cleanup, fireEvent, render, waitFor } from '@testing-library/react'
import type { ServerScope } from '@/kessel/server-scope'
import { overlayItemFromThreadPost, type OverlayThreadItem } from '@/components/SessionView/overlayThread'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { fakeScope } from '@/test-utils/fake-scope'
import {
  LINK_PREVIEW_CAPS,
  LINK_PREVIEW_FEATURE,
  __resetLinkPreviewImagesForTests,
  coerceLinkPreview,
  linkPreviewHost,
  linkPreviewOpenUrl,
} from '@/lib/link-preview'
import { isReportedFeature } from '@/lib/reported-features'
import {
  LINK_PREVIEW_CSS,
  LINK_PREVIEW_IMAGE_ASPECT,
  LINK_PREVIEW_IMAGE_MAX_PX,
  LINK_PREVIEW_THUMB_PX,
  LINK_PREVIEW_TOKENS,
  LinkPreviewCard,
} from './LinkPreviewCard'
import { CHAMFER_CUT } from './chamfer'
import { THREAD_BUBBLE_PAD } from './ThreadColumn'
import { ThreadAttachmentSourceProvider, type ThreadAttachmentSource } from './ThreadImageObjects'
import { CHAMFER_SCOPE, THREAD_ZEN_DESKTOP_TOKENS, ThreadBubble } from './ThreadZenKit'

const cp = (n: number): string => String.fromCodePoint(n)
const JPEG_B64 = btoa('\xff\xd8\xff fake jpeg')
let urlSeq = 0

beforeEach(() => {
  __resetLinkPreviewImagesForTests()
  h.daemonCliGet.mockReset()
  h.opened.length = 0
  urlSeq = 0
  ;(URL as unknown as { createObjectURL: (b: Blob) => string }).createObjectURL = () => `blob:lp-${++urlSeq}`
  ;(URL as unknown as { revokeObjectURL: (u: string) => void }).revokeObjectURL = () => undefined
})

afterEach(() => {
  cleanup()
})

function scopeWith(features: string[]): ServerScope {
  return { ...fakeScope('box.example'), serverSupports: (f: string) => features.includes(f) } as ServerScope
}
const ON = scopeWith([LINK_PREVIEW_FEATURE])
const OFF = scopeWith([])

const URL1 = 'https://www.example.com/story?id=7'

function preview(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    url: URL1,
    canonicalUrl: 'https://example.com/story',
    title: 'The story title',
    siteName: 'Example News',
    description: 'First lines of the story',
    ...extra,
  }
}

function renderCard(
  raw: unknown,
  opts: { text?: string; source?: ThreadAttachmentSource | null; deleted?: boolean; docId?: string } = {},
): ReturnType<typeof render> {
  const source = opts.source === undefined ? { scope: ON, addr: 'sales' } : opts.source
  return render(
    <ThreadAttachmentSourceProvider value={source}>
      <LinkPreviewCard preview={raw} text={opts.text ?? `Read this: ${URL1}.`} docId={opts.docId ?? 'doc-1'} deleted={opts.deleted} />
    </ThreadAttachmentSourceProvider>,
  )
}

function card(container: HTMLElement): HTMLAnchorElement | null {
  return container.querySelector('[data-link-preview-card]')
}

describe('link-preview-v1: the feature key', () => {
  it('is in the typed registry', () => {
    expect(LINK_PREVIEW_FEATURE).toBe('link-preview-v1')
    expect(isReportedFeature('link-preview-v1')).toBe(true)
  })
})

describe('coerceLinkPreview: untrusted sender text, cleaned again', () => {
  it('strips C0/C1 controls, bidi overrides and isolates, marks, zero-width and tag characters', () => {
    const dirty =
      `Pay${cp(0x202e)}lapyap${cp(0x202c)} now${cp(0x0007)}${cp(0x0085)}${cp(0x009b)}` +
      `${cp(0x200b)}${cp(0x200d)}${cp(0x2060)}${cp(0xfeff)}${cp(0x2066)}x${cp(0x2069)}${cp(0x200e)}${cp(0x200f)}${cp(0x061c)}` +
      `${cp(0xe0041)}${cp(0xe007f)}!`
    const p = coerceLinkPreview(preview({ title: dirty, siteName: `Ex${cp(0x202a)}ample`, description: `a${cp(0x0000)}b` }))
    expect(p).not.toBeNull()
    expect(p!.title).toBe('Paylapyap now x!')
    expect(p!.siteName).toBe('Example')
    expect(p!.description).toBe('ab')
  })

  it('folds line breaks and whitespace runs to single spaces', () => {
    const p = coerceLinkPreview(preview({ title: 'one\ntwo\t\tthree', description: `line one\r\n\r\nline${cp(0x2028)}two   end` }))
    expect(p!.title).toBe('one two three')
    expect(p!.description).toBe('line one line two end')
  })

  it('cuts each field to its cap on a code-point boundary (never half an emoji)', () => {
    const face = cp(0x1f600)
    const p = coerceLinkPreview(preview({ title: face.repeat(250), siteName: 'x'.repeat(90), description: 'y'.repeat(400) }))
    expect(Array.from(p!.title!)).toHaveLength(LINK_PREVIEW_CAPS.title)
    expect(p!.title).toBe(face.repeat(LINK_PREVIEW_CAPS.title))
    expect(p!.siteName).toHaveLength(LINK_PREVIEW_CAPS.siteName)
    expect(p!.description).toHaveLength(LINK_PREVIEW_CAPS.description)
  })

  it('refuses a url that is not http(s), has user:password, is too long, or hides characters', () => {
    for (const url of [
      'javascript:alert(1)',
      'ftp://example.com/x',
      'data:text/html,hi',
      'https://user:pw@example.com/',
      'https://example.com/' + 'a'.repeat(2048),
      `https://exa${cp(0x200b)}mple.com/`,
      'https://example.com/a b',
      'not a url',
    ]) {
      expect(coerceLinkPreview(preview({ url }))).toBeNull()
    }
    expect(coerceLinkPreview(null)).toBeNull()
    expect(coerceLinkPreview([URL1])).toBeNull()
    expect(coerceLinkPreview({ title: 'no url' })).toBeNull()
  })

  it('drops a bad canonicalUrl and keeps the rest', () => {
    const p = coerceLinkPreview(preview({ canonicalUrl: 'javascript:alert(1)' }))
    expect(p!.url).toBe(URL1)
    expect('canonicalUrl' in p!).toBe(false)
  })

  it('keeps a good image ref; drops one with a bad side, ref or an unknown type', () => {
    const img = { ref: `lp:sha256-${'a'.repeat(64)}`, width: 600, height: 315, mime: 'image/jpeg' }
    expect(coerceLinkPreview(preview({ image: img }))!.image).toEqual(img)
    for (const mime of ['image/png', 'image/webp']) {
      expect(coerceLinkPreview(preview({ image: { ...img, mime } }))!.image?.mime).toBe(mime)
    }
    for (const bad of [
      { ...img, width: 0 },
      { ...img, height: 601 },
      { ...img, width: 1.5 },
      { ...img, ref: '' },
      { ...img, ref: 'x'.repeat(129) },
      { ...img, ref: 'has space' },
      { ...img, mime: 'image/svg+xml' },
      { ...img, mime: 'image/gif' },
      'https://evil.example/og.png',
    ]) {
      const p = coerceLinkPreview(preview({ image: bad }))
      expect(p).not.toBeNull()
      expect('image' in p!).toBe(false)
    }
  })
})

describe('receiver rules: host and where a tap goes', () => {
  it('shows the host lowercase, without a leading www., an IDN as punycode', () => {
    expect(linkPreviewHost('https://WWW.Example.COM/x')).toBe('example.com')
    expect(linkPreviewHost(`https://www.b${cp(0xfc)}cher.example/x`)).toBe('xn--bcher-kva.example')
    expect(linkPreviewHost('https://www2.example.com/')).toBe('www2.example.com')
  })

  it('opens canonicalUrl only on the same host (after the www. strip)', () => {
    expect(linkPreviewOpenUrl({ url: URL1, canonicalUrl: 'https://example.com/story' })).toBe('https://example.com/story')
    expect(linkPreviewOpenUrl({ url: URL1, canonicalUrl: 'https://evil.example/story' })).toBe(URL1)
    expect(linkPreviewOpenUrl({ url: URL1, canonicalUrl: 'https://sub.example.com/story' })).toBe(URL1)
    expect(linkPreviewOpenUrl({ url: URL1 })).toBe(URL1)
  })

  it('the card shows the real host when siteName claims another brand', () => {
    const { container } = renderCard(preview({ url: 'https://pay-pal-login.example.net/x', canonicalUrl: undefined, siteName: 'PayPal', title: 'PayPal: sign in' }), {
      text: 'see https://pay-pal-login.example.net/x',
    })
    const c = card(container)!
    expect(c.querySelector('[data-link-preview-host]')!.textContent).toBe('↗ pay-pal-login.example.net')
    // The siteName is never drawn as the host (nor anywhere else).
    expect(c.textContent).not.toContain('PayPal ')
    expect(c.getAttribute('aria-label')).toBe('Link preview: PayPal: sign in, pay-pal-login.example.net')
  })

  it('a tap opens url, not a canonicalUrl on another host, through the off-origin opener', () => {
    const { container } = renderCard(preview({ canonicalUrl: 'https://evil.example/story' }))
    const c = card(container)!
    expect(c.getAttribute('href')).toBe(URL1)
    fireEvent.click(c)
    expect(h.opened).toEqual([URL1])
  })

  it('a tap opens the canonicalUrl on the same host', () => {
    const { container } = renderCard(preview())
    fireEvent.click(card(container)!)
    expect(h.opened).toEqual(['https://example.com/story'])
  })

  it('a click the app link handler already took is not opened twice', () => {
    const { container } = renderCard(preview())
    const c = card(container)!
    const taken = (e: Event): void => e.preventDefault()
    document.addEventListener('click', taken, true)
    fireEvent.click(c)
    document.removeEventListener('click', taken, true)
    expect(h.opened).toEqual([])
  })

  it('draws plain text only: markup in a title stays text', () => {
    const { container } = renderCard(preview({ title: '<img src=x onerror=alert(1)><b>bold</b>' }))
    const title = container.querySelector('[data-link-preview-title]')!
    expect(title.textContent).toBe('<img src=x onerror=alert(1)><b>bold</b>')
    expect(title.querySelector('img, b')).toBeNull()
  })

  it('is one link, a Tab stop with the shared focus ring', () => {
    const { container } = renderCard(preview())
    const c = card(container)!
    expect(c.tagName).toBe('A')
    expect(c.classList.contains('k2-focus')).toBe(true)
    expect(c.tabIndex).toBe(0)
    expect(container.querySelectorAll('a, button')).toHaveLength(1)
    expect(c.getAttribute('aria-label')).toBe('Link preview: The story title, example.com')
  })

  it('no title: the path and the host', () => {
    const { container } = renderCard(preview({ title: undefined }))
    const c = card(container)!
    expect(c.querySelector('[data-link-preview-title]')!.textContent).toBe('/story?id=7')
    expect(c.getAttribute('aria-label')).toBe('Link preview: /story?id=7, example.com')
  })
})

describe('when there is no card', () => {
  it('the url is not in the message words', () => {
    const { container } = renderCard(preview(), { text: 'no link here, or https://other.example/ instead' })
    expect(card(container)).toBeNull()
  })

  it('the url matches only after the same trailing-punctuation trim as the text links', () => {
    const { container } = renderCard(preview(), { text: `(see ${URL1}),` })
    expect(card(container)).not.toBeNull()
  })

  it('the message was deleted', () => {
    const { container } = renderCard(preview(), { deleted: true })
    expect(card(container)).toBeNull()
  })

  it('the server does not list link-preview-v1', () => {
    const { container } = renderCard(preview(), { source: { scope: OFF, addr: 'sales' } })
    expect(card(container)).toBeNull()
  })

  it('there is no Thread source', () => {
    const { container } = renderCard(preview(), { source: null })
    expect(card(container)).toBeNull()
  })

  it('the preview has no valid url', () => {
    const { container } = renderCard(preview({ url: 'javascript:alert(1)' }), { text: 'javascript:alert(1)' })
    expect(card(container)).toBeNull()
  })
})

describe('the picture comes only through the Thread door', () => {
  const ref = `lp:sha256-${'b'.repeat(64)}`
  const img = { ref, width: 600, height: 315, mime: 'image/jpeg' }

  it('reads GET thread/link-preview-image by addr and doc id, draws a blob: <img alt="">', async () => {
    h.daemonCliGet.mockResolvedValue({ ok: true, mime: 'image/jpeg', width: 600, height: 315, ref, base64: JPEG_B64 })
    const { container } = renderCard(preview({ image: img }), { docId: 'doc-9' })
    await waitFor(() => expect(container.querySelector('[data-link-preview-image]')).not.toBeNull())
    expect(h.daemonCliGet).toHaveBeenCalledTimes(1)
    expect(h.daemonCliGet.mock.calls[0][0]).toBe(ON)
    expect(h.daemonCliGet.mock.calls[0][1]).toBe('thread/link-preview-image')
    expect(h.daemonCliGet.mock.calls[0][2]).toEqual({ addr: 'sales', id: 'doc-9' })
    const el = container.querySelector('[data-link-preview-image]') as HTMLImageElement
    expect(el.getAttribute('src')).toMatch(/^blob:lp-\d+$/)
    expect(el.getAttribute('alt')).toBe('')
  })

  it('is cached by ref: another card with the same ref never fetches again', async () => {
    h.daemonCliGet.mockResolvedValue({ ok: true, mime: 'image/jpeg', width: 600, height: 315, ref, base64: JPEG_B64 })
    const first = renderCard(preview({ image: img }), { docId: 'doc-1' })
    await waitFor(() => expect(first.container.querySelector('[data-link-preview-image]')).not.toBeNull())
    first.unmount()
    const second = renderCard(preview({ image: img }), { docId: 'doc-2' })
    expect(second.container.querySelector('[data-link-preview-image]')!.getAttribute('src')).toBe('blob:lp-1')
    expect(h.daemonCliGet).toHaveBeenCalledTimes(1)
  })

  it('404 no_image: the compact card, no <img>, and no remote URL is ever loaded', async () => {
    h.daemonCliGet.mockRejectedValue(new DaemonHttpError('no_image', 404, 'no_image'))
    const { container } = renderCard(preview({ image: { ...img, ref: 'https://evil.example/og.png' } }))
    // A ref that looks like a URL is still only a door key: no <img> of it.
    await waitFor(() => expect(h.daemonCliGet).toHaveBeenCalledTimes(1))
    await waitFor(() => expect(card(container)!.getAttribute('data-link-preview-image-state')).toBe('failed'))
    expect(container.querySelector('img')).toBeNull()
  })

  it('no image in the preview: nothing is fetched', () => {
    const { container } = renderCard(preview())
    expect(card(container)!.getAttribute('data-link-preview-image-state')).toBe('none')
    expect(h.daemonCliGet).not.toHaveBeenCalled()
  })
})

describe('the doc field (overlayThread DocExtras)', () => {
  it('a post answer carries the cleaned preview', () => {
    const item = overlayItemFromThreadPost(
      { ok: true, id: 'd1', seq: 3, kind: 'text', body: `Read ${URL1}`, linkPreview: preview({ title: `T${cp(0x202e)}itle` }) },
      '',
    )
    expect(item!.doc.linkPreview).toEqual({
      url: URL1,
      canonicalUrl: 'https://example.com/story',
      title: 'Title',
      siteName: 'Example News',
      description: 'First lines of the story',
    })
  })

  it('drops it on a tombstone and when its url is not in the body', () => {
    const tomb = overlayItemFromThreadPost({ ok: true, id: 'd1', seq: 3, kind: 'text', body: '', deleted: true, linkPreview: preview() }, '')
    expect('linkPreview' in tomb!.doc).toBe(false)
    const elsewhere = overlayItemFromThreadPost({ ok: true, id: 'd2', seq: 4, kind: 'text', body: 'other words', linkPreview: preview() }, '')
    expect('linkPreview' in elsewhere!.doc).toBe(false)
    const bad = overlayItemFromThreadPost({ ok: true, id: 'd3', seq: 5, kind: 'text', body: URL1, linkPreview: { url: 'file:///etc/passwd' } }, '')
    expect('linkPreview' in bad!.doc).toBe(false)
  })
})

describe('in the message row', () => {
  function item(doc: Record<string, unknown>): OverlayThreadItem {
    return { collection: 'thread', seq: 1, id: 'doc-1', conversation_id: null, doc: { id: 'doc-1', kind: 'text', from: 'sales', body: `Read ${URL1}`, ...doc } } as OverlayThreadItem
  }

  it('draws directly above the bubble', () => {
    const { container } = render(
      <ThreadAttachmentSourceProvider value={{ scope: ON, addr: 'sales' }}>
        <ThreadBubble item={item({ linkPreview: preview() })} mine={false} author="sales" timeLabel="now" viewer={null} />
      </ThreadAttachmentSourceProvider>,
    )
    const c = card(container)!
    const bubble = container.querySelector('[data-zen-bubble]')!
    expect(c).not.toBeNull()
    expect(c.compareDocumentPosition(bubble) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(c.nextElementSibling).toBe(bubble)
  })

  it('a deleted message draws no card', () => {
    const { container } = render(
      <ThreadAttachmentSourceProvider value={{ scope: ON, addr: 'sales' }}>
        <ThreadBubble item={item({ linkPreview: preview(), deleted: true, body: '' })} mine={false} author="sales" timeLabel="now" viewer={null} />
      </ThreadAttachmentSourceProvider>,
    )
    expect(card(container)).toBeNull()
  })
})

// ── Glass and Terminal, light and dark ───────────────────────────────────

const repo = join(__dirname, '..', '..', '..', '..')

type Rgb = [number, number, number]

function palette(style: string, id: string): Record<string, string> {
  const json = JSON.parse(readFileSync(join(repo, 'styles', style, 'palettes', `${id}.json`), 'utf8'))
  return Object.fromEntries(Object.entries(json.color as Record<string, { $value: string }>).map(([k, v]) => [k, v.$value]))
}

function slot(p: Record<string, string>, name: string): string {
  const v = p[name]
  if (v === undefined) throw new Error(`no slot ${name}`)
  const ref = /^var\(--color-([a-z0-9-]+)\)$/.exec(v)
  return ref ? slot(p, ref[1]) : v
}

function hex(value: string): Rgb {
  const m = /^#([0-9a-f]{6})$/i.exec(value)
  if (!m) throw new Error(`not a #rrggbb colour: ${value}`)
  return [0, 2, 4].map((i) => parseInt(m[1].slice(i, i + 2), 16)) as Rgb
}

function luminance([r, g, b]: Rgb): number {
  const lin = (v: number): number => {
    const s = v / 255
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
  }
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

function contrast(a: Rgb, b: Rgb): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x)
  return (hi + 0.05) / (lo + 0.05)
}

const LOOKS = [
  ['glass', 'obsidian', 'dark'],
  ['glass', 'veil', 'light'],
  ['terminal', 'charcoal', 'dark'],
  ['terminal', 'paper', 'light'],
] as const

describe('Glass and Terminal, light and dark', () => {
  it('the card reads the Thread tokens, and the desktop maps them to the Style', () => {
    const { container } = renderCard(preview())
    const c = card(container)!
    expect(c.style.background).toBe(LINK_PREVIEW_TOKENS.fill)
    expect(c.style.color).toBe(LINK_PREVIEW_TOKENS.title)
    expect(c.style.borderRadius).toBe(LINK_PREVIEW_TOKENS.radius)
    expect(c.hasAttribute('data-chamfer')).toBe(true)
    expect(c.style.getPropertyValue('--ch-fill')).toBe(LINK_PREVIEW_TOKENS.fill)
    expect(c.style.getPropertyValue('--ch-bw')).toBe('1px')
    const host = c.querySelector('[data-link-preview-host]') as HTMLElement
    expect(host.style.color).toBe(LINK_PREVIEW_TOKENS.quiet)
    const tokens = THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>
    expect(tokens['--zen-surface-raised']).toBe('var(--color-thread-raised, var(--color-bg-elevated))')
    expect(tokens['--zen-text']).toBe('var(--color-text-primary)')
    expect(tokens['--zen-text-secondary']).toBe('var(--color-text-secondary)')
  })

  it('Glass: the picture runs full width at about 1.91:1, at most 180px, cropped to fill', async () => {
    const ref = `lp:sha256-${'c'.repeat(64)}`
    h.daemonCliGet.mockResolvedValue({ ok: true, mime: 'image/jpeg', width: 600, height: 315, ref, base64: JPEG_B64 })
    const { container } = renderCard(preview({ image: { ref, width: 600, height: 315, mime: 'image/jpeg' } }))
    await waitFor(() => expect(container.querySelector('[data-link-preview-image]')).not.toBeNull())
    const el = container.querySelector('[data-link-preview-image]') as HTMLElement
    expect(el.style.width).toBe('100%')
    expect(el.style.aspectRatio).toBe('1.91 / 1')
    expect(el.style.maxHeight).toBe('180px')
    expect(el.style.objectFit).toBe('cover')
    expect(card(container)!.style.flexDirection).toBe('column')
  })

  it('Terminal: a row, the 72px square picture left, no description, host in mono after the arrow', () => {
    const rule = (sel: string): string => {
      const line = LINK_PREVIEW_CSS.split('\n').find((l) => l.startsWith(`${CHAMFER_SCOPE} ${sel}`))
      if (!line) throw new Error(`no Terminal rule for ${sel}`)
      return line
    }
    expect(CHAMFER_SCOPE).toContain('html[data-style="terminal"]')
    expect(rule('[data-link-preview-card]')).toContain('flex-direction: row')
    expect(rule('[data-link-preview-image]')).toContain(`width: ${LINK_PREVIEW_THUMB_PX}px`)
    expect(rule('[data-link-preview-image]')).toContain(`height: ${LINK_PREVIEW_THUMB_PX}px`)
    expect(rule('[data-link-preview-desc]')).toContain('display: none')
    expect(rule('[data-link-preview-host]')).toContain('--font-code')
    expect(rule('[data-link-preview-arrow]')).toContain('display: inline')
    // Outside Terminal the arrow is hidden.
    expect(LINK_PREVIEW_CSS).toContain('[data-link-preview-arrow] { display: none; }')
  })

  it('a wide column shows the one-line description', () => {
    const { container } = renderCard(preview())
    expect(container.querySelector('[data-link-preview-desc]')!.textContent).toBe('First lines of the story')
  })

  it.each(LOOKS)('title and host read at 4.5:1 on the card (%s %s, %s)', (style, id, scheme) => {
    const p = palette(style, id)
    const json = JSON.parse(readFileSync(join(repo, 'styles', style, 'palettes', `${id}.json`), 'utf8'))
    expect(json.schemes).toContain(scheme)
    // The card's fill: --color-thread-raised where the Style sets it, else
    // the elevated surface (THREAD_ZEN_DESKTOP_TOKENS).
    const fill = hex(slot(p, p['thread-raised'] !== undefined ? 'thread-raised' : 'bg-elevated'))
    expect(contrast(hex(slot(p, 'text-primary')), fill)).toBeGreaterThanOrEqual(4.5)
    expect(contrast(hex(slot(p, 'text-secondary')), fill)).toBeGreaterThanOrEqual(4.5)
  })
})

// ── Part of the message: side, shape, the picture's box, hover and focus ──

/** Terminal's rule for `sel` (the first line that starts with it). */
function terminalRule(sel: string): string {
  const line = LINK_PREVIEW_CSS.split('\n').find((l) => l.startsWith(`${CHAMFER_SCOPE} ${sel}`))
  if (!line) throw new Error(`no Terminal rule for ${sel}`)
  return line
}

describe('the card reads as part of its message', () => {
  function item(doc: Record<string, unknown>): OverlayThreadItem {
    return { collection: 'thread', seq: 1, id: 'doc-1', conversation_id: null, doc: { id: 'doc-1', kind: 'text', from: 'sales', body: `Read ${URL1}`, ...doc } } as OverlayThreadItem
  }

  it.each([
    [true, 'flex-end', 'mine'],
    [false, 'flex-start', 'theirs'],
  ] as const)('sits on its bubble side (mine=%s: %s), never stretching the bubble', (mine, side, attr) => {
    const { container } = render(
      <ThreadAttachmentSourceProvider value={{ scope: ON, addr: 'sales' }}>
        <ThreadBubble item={item({ linkPreview: preview() })} mine={mine} author="sales" timeLabel="now" viewer={null} />
      </ThreadAttachmentSourceProvider>,
    )
    const c = card(container)!
    expect(c.style.alignSelf).toBe(side)
    expect(c.getAttribute('data-link-preview-side')).toBe(attr)
    const row = container.querySelector('[data-zen-message]') as HTMLElement
    expect(row.style.alignSelf).toBe(side)
  })

  it('Glass: the bubble corner radius; Terminal: the bubbles cut (7px), its edge drawn inside the box', () => {
    const { container } = renderCard(preview())
    const c = card(container)!
    expect(LINK_PREVIEW_TOKENS.radius).toBe('var(--zen-bubble-radius)')
    expect(c.style.borderRadius).toBe('var(--zen-bubble-radius)')
    expect((THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>)['--zen-bubble-radius']).toBeTruthy()
    for (const k of ['--ch-tl', '--ch-tr', '--ch-br', '--ch-bl']) expect(c.style.getPropertyValue(k)).toBe(`${CHAMFER_CUT.surface}px`)
    // The card clips what paints outside it, so the cut edge must sit inside.
    expect(terminalRule('[data-link-preview-card]')).toContain('--ch-outset: 0px')
    expect(LINK_PREVIEW_CSS).toContain(`${CHAMFER_SCOPE} [data-link-preview-card]::after { inset: var(--ch-bw, 0px); }`)
  })

  it('Glass: the raised tile material (desktop) and the tile props (a Garden)', () => {
    const { container } = renderCard(preview())
    const c = card(container)!
    expect(c.getAttribute('data-material')).toBe('raised')
    expect(c.getAttribute('data-zen-material')).toBe('tile')
  })

  it('the words start where the bubble words do', () => {
    const { container } = renderCard(preview())
    const text = container.querySelector('[data-link-preview-text]') as HTMLElement
    expect(text.style.padding).toBe(`${THREAD_BUBBLE_PAD.y}px ${THREAD_BUBBLE_PAD.x}px`)
  })

  it('the description reads at the body size, the host at the Thread small size, both quiet', () => {
    const { container } = renderCard(preview())
    const desc = container.querySelector('[data-link-preview-desc]') as HTMLElement
    const host = container.querySelector('[data-link-preview-host]') as HTMLElement
    expect(desc.style.fontSize).toBe('')
    expect(desc.style.whiteSpace).toBe('nowrap')
    expect(desc.style.color).toBe(LINK_PREVIEW_TOKENS.quiet)
    expect(host.style.fontSize).toContain('--zen-type-sm')
    expect(host.style.color).toBe(LINK_PREVIEW_TOKENS.quiet)
    const title = container.querySelector('[data-link-preview-title]') as HTMLElement
    expect(title.style.webkitLineClamp ?? title.style.getPropertyValue('-webkit-line-clamp')).toBe('2')
  })
})

describe('the picture: a reserved box, a quiet placeholder, a clean fallback', () => {
  const ref = `lp:sha256-${'e'.repeat(64)}`
  const img = { ref, width: 600, height: 315, mime: 'image/jpeg' }

  it('reserves the picture box while it loads (no jump when it arrives)', async () => {
    let answer: (v: unknown) => void = () => undefined
    h.daemonCliGet.mockImplementation(() => new Promise((r) => (answer = r)))
    const { container } = renderCard(preview({ image: img }))
    const c = card(container)!
    expect(c.getAttribute('data-link-preview-image-state')).toBe('waiting')
    expect(c.hasAttribute('data-link-preview-has-image')).toBe(true)
    const hold = container.querySelector('[data-link-preview-placeholder]') as HTMLElement
    expect(hold).not.toBeNull()
    expect(hold.getAttribute('aria-hidden')).toBe('true')
    expect(hold.style.width).toBe('100%')
    expect(hold.style.aspectRatio).toBe(LINK_PREVIEW_IMAGE_ASPECT)
    expect(hold.style.maxHeight).toBe(`${LINK_PREVIEW_IMAGE_MAX_PX}px`)
    expect(hold.style.background).toBe(LINK_PREVIEW_TOKENS.placeholder)
    expect(container.querySelector('img')).toBeNull()
    answer({ ok: true, mime: 'image/jpeg', width: 600, height: 315, ref, base64: JPEG_B64 })
    await waitFor(() => expect(container.querySelector('[data-link-preview-image]')).not.toBeNull())
    const pic = container.querySelector('[data-link-preview-image]') as HTMLElement
    // The same box, so the card keeps its height.
    expect(pic.style.width).toBe(hold.style.width)
    expect(pic.style.aspectRatio).toBe(hold.style.aspectRatio)
    expect(pic.style.maxHeight).toBe(hold.style.maxHeight)
    expect(container.querySelector('[data-link-preview-placeholder]')).toBeNull()
    expect(c.getAttribute('data-link-preview-image-state')).toBe('shown')
  })

  it('Terminal: the placeholder and the picture take the same 72px square, cut like the Thread pictures', () => {
    const rule = terminalRule('[data-link-preview-image]')
    expect(rule).toContain(`${CHAMFER_SCOPE} [data-link-preview-placeholder]`)
    expect(rule).toContain(`width: ${LINK_PREVIEW_THUMB_PX}px`)
    expect(rule).toContain('clip-path: polygon(')
    expect(rule).toContain(`--ch-tl: ${CHAMFER_CUT.button}px`)
  })

  it('a picture whose bytes do not draw falls back to the compact card, never a broken image', async () => {
    h.daemonCliGet.mockResolvedValue({ ok: true, mime: 'image/jpeg', width: 600, height: 315, ref, base64: JPEG_B64 })
    const { container } = renderCard(preview({ image: img }))
    await waitFor(() => expect(container.querySelector('[data-link-preview-image]')).not.toBeNull())
    fireEvent.error(container.querySelector('[data-link-preview-image]')!)
    const c = card(container)!
    expect(c.getAttribute('data-link-preview-image-state')).toBe('failed')
    expect(c.hasAttribute('data-link-preview-has-image')).toBe(false)
    expect(container.querySelector('img, [data-link-preview-placeholder]')).toBeNull()
    // The words and the host stay.
    expect(c.querySelector('[data-link-preview-title]')!.textContent).toBe('The story title')
    expect(c.querySelector('[data-link-preview-host]')!.textContent).toContain('example.com')
  })

  it('a door that refuses leaves no placeholder behind', async () => {
    h.daemonCliGet.mockRejectedValue(new DaemonHttpError('no_image', 404, 'no_image'))
    const { container } = renderCard(preview({ image: img }))
    await waitFor(() => expect(card(container)!.getAttribute('data-link-preview-image-state')).toBe('failed'))
    expect(container.querySelector('[data-link-preview-placeholder]')).toBeNull()
  })
})

describe('hover and keyboard focus follow the card shape', () => {
  it('Glass: hover rings the card in the control edge; focus is the Thread ring on the rounded box', () => {
    expect(LINK_PREVIEW_CSS).toContain(
      `html:not([data-style="terminal"]) [data-k2-thread-zen] [data-link-preview-card]:hover { border-color: ${LINK_PREVIEW_TOKENS.hoverEdge} !important; }`,
    )
    expect(LINK_PREVIEW_CSS).toContain('[data-k2-thread-zen] [data-link-preview-card] { transition: border-color var(--motion-duration-fast) var(--motion-ease-standard); }')
    const { container } = renderCard(preview())
    // The shared ring (globals.css) is an outline, which follows border-radius.
    expect(card(container)!.classList.contains('k2-focus')).toBe(true)
  })

  it('Terminal: hover and focus recolour the cut edge (2px for focus), never a square outline', () => {
    expect(terminalRule('[data-link-preview-card]:hover')).toContain(`--ch-edge: ${LINK_PREVIEW_TOKENS.hoverEdge} !important`)
    const focus = terminalRule('[data-link-preview-card]:focus-visible')
    expect(focus).toContain('outline: none !important')
    expect(focus).toContain(`--ch-edge: ${LINK_PREVIEW_TOKENS.focus} !important`)
    expect(focus).toContain('--ch-bw: 2px !important')
    // Focus comes after hover, so a focused card under the pointer shows focus.
    expect(LINK_PREVIEW_CSS.indexOf(':focus-visible')).toBeGreaterThan(LINK_PREVIEW_CSS.indexOf('[data-link-preview-card]:hover { --ch-edge'))
  })
})

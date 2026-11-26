// @vitest-environment jsdom
// Link previews in the Thread's message box (prd-link-previews-v1 §7.2,
// daemon feature `link-preview-v1`). Fail loud.
//
//   1. Nothing is fetched while typing a link: a quiet "Show preview"
//      action shows instead (its help says the server fetches once).
//   2. The action fetches (`POST link-preview/fetch {url}`); the chip draws
//      the answer's picture; Send carries the preview without its bytes.
//   3. Send without asking carries `linkPreview: "auto"`.
//   4. × then Send carries no field; × sticks for that link in that draft,
//      a different link starts fresh.
//   5. A failed fetch (sensitive_link, previews_off, a timeout): no chip,
//      no toast, and Send carries no field.
//   6. No feature, or this computer's setting off: no action, no field.
//   7. The setting: on by default, stored on this computer.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'
import type { ServerScope } from '@/kessel/server-scope'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'terminal/compose-history') return { items: [] }
    return []
  }),
  daemonCliPost: vi.fn(),
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: h.daemonCliGet,
  daemonCliPost: h.daemonCliPost,
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => {
    throw new Error('no daemon in test')
  }),
  getLocalDaemonWs: vi.fn(async () => {
    throw new Error('no daemon in test')
  }),
  invalidateDaemonWs: () => {},
  daemonWsBase: () => 'ws://127.0.0.1:1',
  daemonHttpBase: () => 'http://127.0.0.1:1',
}))

import { TerminalComposeBar } from './TerminalComposeBar'
import { SessionViewChromeContext, type SessionViewChromeValue } from '@/components/SessionView/sessionViewChrome'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { fakeScope } from '@/test-utils/fake-scope'
import { renderInRoom, testRoom } from '@/test-utils/room'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { useToastStore } from '@/stores/toast'
import { LINK_PREVIEW_FETCH_ROUTE, SHOW_PREVIEW_HELP } from '@/lib/link-preview-compose'
import { LS_LINK_PREVIEWS_SEND, readLinkPreviewsSend } from '@/lib/link-preview-setting'
import { COMPOSE_LINK_SLOT_PX } from '@/components/Thread/ComposeLinkPreview'

const WS = '/Users/me/ai/sales'
const LINK = 'https://example.com/story?id=7'
const REF = `lp:sha256-${'d'.repeat(64)}`
const JPEG_B64 = btoa('\xff\xd8\xff fake jpeg')

function scopeOf(features: string[]): ServerScope {
  return { ...fakeScope('local', { remote: false }), serverSupports: (f: string) => features.includes(f) } as ServerScope
}
const ON = ['link-preview-v1']

const chrome: SessionViewChromeValue = {
  viewTab: 'thread',
  splitLeft: 'terminal',
  splitRight: 'thread',
  overlayAddr: 'sales',
  conversationId: null,
  agentName: 'sales',
} as unknown as SessionViewChromeValue

function renderBar(scope: ServerScope): void {
  const room = testRoom({
    tabs: {},
    scope,
    isPrimary: true,
    projects: [{ id: 'p', name: 'sales', path: WS } as unknown as ProjectWithWorkspaces],
    activeProjectId: 'p',
  })
  renderInRoom(
    room,
    <SessionViewChromeContext.Provider value={chrome}>
      <TerminalComposeBar sessionId="sess-1" workspacePath={WS} sendDestination="thread" />
    </SessionViewChromeContext.Provider>,
  )
}

function fetchCalls(): unknown[] {
  return h.daemonCliPost.mock.calls.filter((c) => c[1] === LINK_PREVIEW_FETCH_ROUTE).map((c) => c[2])
}

function threadPosts(): Record<string, unknown>[] {
  return h.daemonCliPost.mock.calls.filter((c) => c[1] === 'thread/post').map((c) => c[2] as Record<string, unknown>)
}

/** The daemon: a preview for the fetch route, an ok for the post. */
function daemonAnswers(fetchAnswer: () => Promise<unknown>): void {
  h.daemonCliPost.mockImplementation(async (_s: unknown, route: string) => {
    if (route === LINK_PREVIEW_FETCH_ROUTE) return fetchAnswer()
    if (route === 'thread/post') return { ok: true, id: 'd1', seq: 9, kind: 'text', from: 'owner' }
    throw new Error(`unexpected POST ${route}`)
  })
}

const PREVIEW = {
  url: LINK,
  canonicalUrl: 'https://example.com/story',
  title: 'The story title',
  siteName: 'Example News',
  description: 'First lines',
}

function okFetch(): Promise<unknown> {
  return Promise.resolve({
    ok: true,
    cached: false,
    preview: { ...PREVIEW, image: { ref: REF, width: 600, height: 315, mime: 'image/jpeg', base64: JPEG_B64 } },
  })
}

function box(): HTMLTextAreaElement {
  return screen.getByRole('textbox') as HTMLTextAreaElement
}

/** Type the draft one keystroke at a time, the way a person does. */
async function typeDraft(text: string): Promise<void> {
  for (let i = 1; i <= text.length; i++) {
    await act(async () => {
      fireEvent.change(box(), { target: { value: text.slice(0, i) } })
    })
  }
}

async function send(): Promise<void> {
  await act(async () => {
    fireEvent.click(screen.getByRole('button', { name: 'Send message' }))
  })
}

function showAction(): HTMLButtonElement | null {
  return document.querySelector('[data-testid="compose-link-preview-show"]')
}

let urlSeq = 0
const revoked: string[] = []

beforeEach(() => {
  cleanup()
  localStorage.clear()
  useSettingsStore.setState({ linkPreviewsSend: true })
  useToastStore.setState({ toasts: [] })
  h.daemonCliPost.mockReset()
  h.daemonCliGet.mockClear()
  urlSeq = 0
  revoked.length = 0
  ;(URL as unknown as { createObjectURL: (b: Blob) => string }).createObjectURL = () => `blob:chip-${++urlSeq}`
  ;(URL as unknown as { revokeObjectURL: (u: string) => void }).revokeObjectURL = (u: string) => {
    revoked.push(u)
  }
})

afterEach(() => {
  cleanup()
})

describe('link-preview-v1: the message box', () => {
  it('typing a link fetches nothing; a quiet "Show preview" action shows, with its help', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    await typeDraft(`Read ${LINK} now`)
    // Give any timer a chance to fire: still nothing fetched.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 700))
    })
    expect(fetchCalls()).toEqual([])
    const action = showAction()
    expect(action).not.toBeNull()
    expect(action!.textContent).toBe('Show preview')
    expect(action!.getAttribute('title')).toBe(SHOW_PREVIEW_HELP)
    expect(SHOW_PREVIEW_HELP).toBe('The server fetches this page once to build the preview.')
    expect(document.querySelector('[data-compose-link-preview]')).toBeNull()
  })

  it('no link in the draft: no action, and Send carries no field', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: 'no link here' } })
    expect(showAction()).toBeNull()
    await send()
    expect('linkPreview' in threadPosts()[0]).toBe(false)
  })

  it('the action fetches once; the chip draws the answer; Send carries the preview without its bytes', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}.` } })
    await act(async () => {
      fireEvent.click(showAction()!)
    })
    expect(fetchCalls()).toEqual([{ url: LINK }])
    await waitFor(() => expect(document.querySelector('[data-compose-link-preview]')).not.toBeNull())
    const chip = document.querySelector('[data-compose-link-preview]') as HTMLElement
    expect(chip.querySelector('[data-compose-link-preview-title]')!.textContent).toBe('The story title')
    expect(chip.querySelector('[data-compose-link-preview-host]')!.textContent).toBe('example.com')
    const img = chip.querySelector('[data-compose-link-preview-image]') as HTMLImageElement
    expect(img.getAttribute('src')).toBe('blob:chip-1')
    expect(img.getAttribute('alt')).toBe('')
    expect(showAction()).toBeNull()
    await send()
    expect(threadPosts()).toHaveLength(1)
    expect(threadPosts()[0].text).toBe(`Read ${LINK}.`)
    expect(threadPosts()[0].linkPreview).toEqual({
      ...PREVIEW,
      image: { ref: REF, width: 600, height: 315, mime: 'image/jpeg' },
    })
    expect(JSON.stringify(threadPosts()[0])).not.toContain(JPEG_B64)
    expect(fetchCalls()).toHaveLength(1)
  })

  it('Send without asking carries linkPreview "auto"', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    await send()
    expect(fetchCalls()).toEqual([])
    expect(threadPosts()[0].linkPreview).toBe('auto')
  })

  it('× removes the preview and the send carries no field', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    await act(async () => {
      fireEvent.click(showAction()!)
    })
    await waitFor(() => expect(document.querySelector('[data-compose-link-preview]')).not.toBeNull())
    fireEvent.click(screen.getByRole('button', { name: 'Remove link preview' }))
    expect(document.querySelector('[data-compose-link-preview]')).toBeNull()
    expect(revoked).toEqual(['blob:chip-1'])
    // × sticks for this link in this draft: no action comes back.
    fireEvent.change(box(), { target: { value: `Read ${LINK} please` } })
    expect(showAction()).toBeNull()
    await send()
    expect('linkPreview' in threadPosts()[0]).toBe(false)
  })

  it('× sticks only for that link: a different link offers a fresh preview', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    await act(async () => {
      fireEvent.click(showAction()!)
    })
    await waitFor(() => expect(document.querySelector('[data-compose-link-preview]')).not.toBeNull())
    fireEvent.click(screen.getByRole('button', { name: 'Remove link preview' }))
    fireEvent.change(box(), { target: { value: 'Read https://other.example/page' } })
    expect(showAction()).not.toBeNull()
    await send()
    expect(threadPosts()[0].linkPreview).toBe('auto')
  })

  for (const [what, err] of [
    ['422 sensitive_link', new DaemonHttpError('skipped', 422, 'no_preview', { reason: 'sensitive_link' })],
    ['403 previews_off', new DaemonHttpError('off', 403, 'previews_off')],
    ['504 timeout', new DaemonHttpError('timeout', 504, 'timeout')],
  ] as const) {
    it(`a failed fetch (${what}): no chip, no toast, and Send carries no field`, async () => {
      daemonAnswers(() => Promise.reject(err))
      renderBar(scopeOf(ON))
      fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
      await act(async () => {
        fireEvent.click(showAction()!)
      })
      expect(fetchCalls()).toEqual([{ url: LINK }])
      await waitFor(() => expect(showAction()).toBeNull())
      expect(document.querySelector('[data-compose-link-preview]')).toBeNull()
      expect(useToastStore.getState().toasts).toEqual([])
      await send()
      expect('linkPreview' in threadPosts()[0]).toBe(false)
    })
  }

  it('a server without link-preview-v1: no action, no chip, no field', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf([]))
    await typeDraft(`Go ${LINK} `)
    expect(showAction()).toBeNull()
    await send()
    expect(fetchCalls()).toEqual([])
    expect('linkPreview' in threadPosts()[0]).toBe(false)
  })

  it('the setting off: no action and no "auto"', async () => {
    useSettingsStore.getState().setLinkPreviewsSend(false)
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    expect(showAction()).toBeNull()
    await send()
    expect(fetchCalls()).toEqual([])
    expect('linkPreview' in threadPosts()[0]).toBe(false)
  })
})

describe('the action and the chip: one quiet slot above the box', () => {
  it('"Show preview" leads the chips row, chip-sized and quiet, and the chip takes its place', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    const action = showAction()!
    const row = action.closest('[data-zen-attachments]')
    expect(row).not.toBeNull()
    expect(row!.firstElementChild).toBe(action)
    // Not inside the box: asking never moves the field.
    expect(action.closest('[data-zen-compose-box]')).toBeNull()
    expect(action.style.height).toBe(`${COMPOSE_LINK_SLOT_PX}px`)
    expect(action.style.color).toContain('--zen-text-secondary')
    expect(action.style.background).toBe('transparent')
    expect(action.hasAttribute('data-zen-soft-button')).toBe(true)
    expect(action.classList.contains('k2-focus')).toBe(true)
    expect(action.querySelector('svg[data-k2-icon="link"]')).not.toBeNull()
    await act(async () => {
      fireEvent.click(action)
    })
    await waitFor(() => expect(document.querySelector('[data-compose-link-preview]')).not.toBeNull())
    const chipRow = document.querySelector('[data-compose-link-preview]')!.closest('[data-zen-attachments]')!
    expect(chipRow.firstElementChild!.matches('[data-compose-link-preview]')).toBe(true)
  })

  it('while the server fetches: "Loading preview…" at full ink, busy, and a click asks nothing more', async () => {
    let answer: (v: unknown) => void = () => undefined
    daemonAnswers(() => new Promise((r) => (answer = r)))
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    await act(async () => {
      fireEvent.click(showAction()!)
    })
    const busy = showAction()!
    expect(busy.textContent).toBe('Loading preview…')
    expect(busy.getAttribute('aria-busy')).toBe('true')
    expect(busy.getAttribute('aria-disabled')).toBe('true')
    // Not `disabled`: the soft buttons dim a disabled one under 4.5:1.
    expect(busy.disabled).toBe(false)
    await act(async () => {
      fireEvent.click(busy)
    })
    expect(fetchCalls()).toHaveLength(1)
    await act(async () => {
      answer(await okFetch())
    })
    await waitFor(() => expect(document.querySelector('[data-compose-link-preview]')).not.toBeNull())
  })

  it('the chip is the shared attachment chip: picture, title and host, and a labelled ×', async () => {
    daemonAnswers(okFetch)
    renderBar(scopeOf(ON))
    fireEvent.change(box(), { target: { value: `Read ${LINK}` } })
    await act(async () => {
      fireEvent.click(showAction()!)
    })
    await waitFor(() => expect(document.querySelector('[data-compose-link-preview]')).not.toBeNull())
    const wrap = document.querySelector('[data-compose-link-preview]') as HTMLElement
    const chip = wrap.querySelector('[data-zen-attachment]') as HTMLElement
    expect(chip).not.toBeNull()
    expect(chip.getAttribute('data-zen-attachment')).toBe('example.com')
    expect(chip.hasAttribute('data-chamfer')).toBe(true)
    const x = screen.getByTestId('compose-link-preview-remove')
    expect(x.getAttribute('aria-label')).toBe('Remove link preview')
    expect(chip.contains(x)).toBe(true)
    const host = chip.querySelector('[data-compose-link-preview-host]') as HTMLElement
    // The host never gives way to a long title.
    expect(host.style.flex).toBe('0 0 auto')
    expect(chip.querySelector('[data-compose-link-preview-image]')!.getAttribute('alt')).toBe('')
  })
})

describe('"Show link previews for links I send"', () => {
  it('is on by default and stored on this computer', () => {
    expect(readLinkPreviewsSend()).toBe(true)
    useSettingsStore.getState().setLinkPreviewsSend(false)
    expect(localStorage.getItem(LS_LINK_PREVIEWS_SEND)).toBe('false')
    expect(readLinkPreviewsSend()).toBe(false)
    expect(useSettingsStore.getState().linkPreviewsSend).toBe(false)
    useSettingsStore.getState().setLinkPreviewsSend(true)
    expect(readLinkPreviewsSend()).toBe(true)
  })
})

// @vitest-environment jsdom
// Where focus goes when the Thread's pop-up viewer closes (Rosson
// 2026-12-01: "after closing the image modal, the Thread's message box
// isn't focused"). Fail loud.
//
//   1. Esc, the × and a press outside each put focus in the Thread's
//      message box, the caret where it was (a picture, and a video).
//   2. A Thread chat's composer (Zen, Home, tickets) too.
//   3. No message box in that pane: back to the card that opened it; never
//      another pane's box.
//   4. A focus the person chose while closing stays.
//   5. "Open in tab" leaves focus to the tab.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ daemonCliGet: vi.fn(), mint: vi.fn() }))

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

import type { JSX, ReactNode } from 'react'
import { cleanup, fireEvent, render, waitFor } from '@testing-library/react'
import type { ServerScope } from '@/kessel/server-scope'
import type { ThreadFileObject } from '@/components/SessionView/overlayThread'
import { fakeScope } from '@/test-utils/fake-scope'
import { __resetThreadThumbsForTests } from '@/lib/thread-image-thumbs'
import { __resetThreadMediaForTests } from '@/lib/thread-media'
import { ThreadFileActionsProvider, ThreadFileObjects } from './ThreadFileObjects'
import { ThreadAttachmentSourceProvider } from './ThreadImageObjects'

const ON = { ...fakeScope('box.example'), serverSupports: (f: string) => ['thread-attachments-v1', 'thread-images-v1'].includes(f) } as ServerScope

beforeEach(() => {
  __resetThreadThumbsForTests()
  __resetThreadMediaForTests()
  h.daemonCliGet.mockReset()
  h.daemonCliGet.mockImplementation(async () => ({ ok: true, kind: 'image', mime: 'image/png', width: 8, height: 8, base64: btoa('p') }))
  h.mint.mockReset()
  h.mint.mockImplementation(async (_s: unknown, _r: unknown, name: string) => ({
    url: 'https://box.example/_k2/transfers/downloads/abc?token=k2dn_t',
    name,
    size: 10,
    mime: 'video/mp4',
  }))
  vi.spyOn(HTMLMediaElement.prototype, 'canPlayType').mockImplementation((t: string) => (t === 'video/mp4' ? 'maybe' : '') as CanPlayTypeResult)
  ;(URL as unknown as { createObjectURL: (b: Blob) => string }).createObjectURL = () => 'blob:x'
  ;(URL as unknown as { revokeObjectURL: (u: string) => void }).revokeObjectURL = () => undefined
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
})

const png: ThreadFileObject = { kind: 'file', state: 'ok', path: 'shots/a.png', name: 'a.png', size: 10, mime: 'image/png', modifiedAt: 1 }
const mp4: ThreadFileObject = { kind: 'file', state: 'ok', path: 'clips/b.mp4', name: 'b.mp4', size: 10, mime: 'video/mp4', modifiedAt: 1 }

function files(list: ThreadFileObject[], actions = { open: vi.fn() }): JSX.Element {
  return (
    <ThreadAttachmentSourceProvider value={{ scope: ON, addr: 'studio' }}>
      <ThreadFileActionsProvider value={actions}>
        <ThreadFileObjects files={list} mine={false} docId="doc-1" />
      </ThreadFileActionsProvider>
    </ThreadAttachmentSourceProvider>
  )
}

/** The desktop Thread pane: the messages, then the compose slot. */
function DesktopPane({ children, compose = true }: { children: ReactNode; compose?: boolean }): JSX.Element {
  return (
    <div data-testid="agent-session-thread">
      <div data-thread-column="">{children}</div>
      {compose && (
        <div data-thread-compose-slot="">
          <div data-compose-bar="">
            <textarea data-testid="box" defaultValue="hello there agent" />
          </div>
        </div>
      )}
    </div>
  )
}

const box = (): HTMLTextAreaElement => document.querySelector('[data-testid="box"]') as HTMLTextAreaElement

/** Type into the box, put the caret in the middle, then leave it. */
function caretAt(at: number): void {
  const t = box()
  t.focus()
  t.setSelectionRange(at, at)
  t.blur()
  expect(document.activeElement).toBe(document.body)
}

async function openFirst(selector: string): Promise<void> {
  await waitFor(() => expect(document.querySelector(selector)).not.toBeNull())
  fireEvent.click(document.querySelector(selector) as HTMLElement)
  await waitFor(() => expect(document.querySelector('[data-thread-image-viewer]')).not.toBeNull())
}

const closeBy: Record<string, () => void> = {
  Esc: () => fireEvent.keyDown(document.querySelector('[role="dialog"]') as HTMLElement, { key: 'Escape' }),
  'the ×': () => fireEvent.click(document.querySelector('[data-thread-image-viewer] [data-k2-dialog-close]') as HTMLElement),
  'a press outside': () => fireEvent.pointerDown(document.body, { button: 0 }),
}

describe('closing the viewer puts focus back in the Thread’s message box', () => {
  for (const [how, close] of Object.entries(closeBy)) {
    it(`${how}: a picture → the message box, the caret where it was`, async () => {
      render(<DesktopPane>{files([png])}</DesktopPane>)
      caretAt(6)
      await openFirst('[data-thread-image-open]')
      close()
      await waitFor(() => expect(document.querySelector('[data-thread-image-viewer]')).toBeNull())
      await waitFor(() => expect(document.activeElement).toBe(box()))
      expect([box().selectionStart, box().selectionEnd]).toEqual([6, 6])
      expect(box().value).toBe('hello there agent')
    })

    it(`${how}: a video → the message box`, async () => {
      render(<DesktopPane>{files([mp4])}</DesktopPane>)
      caretAt(3)
      await openFirst('[data-thread-video-open]')
      close()
      await waitFor(() => expect(document.querySelector('[data-thread-image-viewer]')).toBeNull())
      await waitFor(() => expect(document.activeElement).toBe(box()))
      expect(box().selectionStart).toBe(3)
    })
  }

  it('a Thread chat’s composer (Zen, Home, tickets) is the message box there', async () => {
    render(
      <div data-thread-chat="zen">
        <div data-thread-column="">{files([png])}</div>
        <div data-thread-chat-compose="">
          <textarea data-testid="box" defaultValue="hi" />
        </div>
      </div>,
    )
    await openFirst('[data-thread-image-open]')
    closeBy.Esc()
    await waitFor(() => expect(document.activeElement).toBe(box()))
  })

  it('no message box in that pane: back to the card that opened it, never another pane’s box', async () => {
    render(
      <div>
        <DesktopPane compose={false}>{files([png])}</DesktopPane>
        <div data-testid="agent-session-thread">
          <div data-thread-compose-slot="">
            <textarea data-testid="other" defaultValue="" />
          </div>
        </div>
      </div>,
    )
    await openFirst('[data-thread-image-open]')
    const card = document.querySelector('[data-thread-image-open]') as HTMLElement
    closeBy.Esc()
    await waitFor(() => expect(document.activeElement).toBe(card))
    expect(document.activeElement).not.toBe(document.querySelector('[data-testid="other"]'))
  })

  it('a disabled message box is passed over for the card', async () => {
    render(
      <div data-testid="agent-session-thread">
        {files([png])}
        <div data-thread-compose-slot="">
          <textarea data-testid="box" disabled />
        </div>
      </div>,
    )
    await openFirst('[data-thread-image-open]')
    closeBy['the ×']()
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector('[data-thread-image-open]')))
  })

  it('a focus the person chose while closing stays', async () => {
    render(
      <div>
        <input data-testid="search" />
        <DesktopPane>{files([png])}</DesktopPane>
      </div>,
    )
    await openFirst('[data-thread-image-open]')
    closeBy.Esc()
    // Before the viewer hands focus back, the person is already in a field.
    const search = document.querySelector('[data-testid="search"]') as HTMLInputElement
    search.focus()
    await new Promise((r) => setTimeout(r, 10))
    expect(document.activeElement).toBe(search)
  })

  it('"Open in tab" leaves focus to the tab', async () => {
    const actions = { open: vi.fn() }
    render(<DesktopPane>{files([png], actions)}</DesktopPane>)
    await openFirst('[data-thread-image-open]')
    fireEvent.click(document.querySelector('[data-thread-image-viewer-open-tab]') as HTMLElement)
    await new Promise((r) => setTimeout(r, 10))
    expect(actions.open).toHaveBeenCalledTimes(1)
    expect(document.activeElement).not.toBe(box())
  })
})

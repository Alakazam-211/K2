// @vitest-environment jsdom
//
// The centre title steps aside while it would touch either cluster. Pieces
// change after its first check without the title re-rendering: the people
// arrive, leave or grow a +N chip; the right cluster grows; a crumb inside the
// title gets a longer name. Each must make it check again, on both shapes of
// bar: a left cluster that hugs its pieces (TopBar, Settings) and a flex-1 one
// whose box never changes (Projects, Tickets, Mail, Org chart, Wiki).
//
// jsdom has no layout, so boxes come from a small model below, and the
// ResizeObserver here behaves as a browser's does: each frame it reports the
// boxes it watches whose size or place changed (and new ones once). The tests
// only advance frames; which boxes the title watches is up to the code.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))

import { useState } from 'react'
import { act, cleanup, render } from '@testing-library/react'
import NavTitle from './NavTitle'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

// ── The layout model (CSS px, a 1280px bar) ───────────────────────────────
// The tabs end at 460; the people start at 472 and are 40px plus 20px a face;
// the right cluster starts at 1070, 150px further left for each extra piece;
// the title is centred at 640 and 8px wide a character; a hugging left cluster
// ends at its last piece, a flex-1 one spans 60–1060 whatever it holds.
type Box = [number, number]
function modelBox(el: Element): Box {
  if (!el.isConnected) return [0, 0]
  const kind = el.getAttribute('data-box')
  if (el.hasAttribute('data-nav-title')) {
    const w = 8 * (el.textContent ?? '').length
    return [640 - w / 2, 640 + w / 2]
  }
  if (kind === 'tabs') return [270, 460]
  if (kind === 'people') return [472, 472 + 40 + 20 * Number(el.getAttribute('data-faces'))]
  if (kind === 'right') return [1070 - 150 * Number(el.getAttribute('data-extra')), 1270]
  if (kind === 'left-flex') return [60, 1060]
  if (kind === 'left-hug') {
    const ends = Array.from(el.children)
      .filter((c) => !c.hasAttribute('data-nav-title'))
      .map((c) => modelBox(c)[1])
    return [60, Math.max(60, ...ends)]
  }
  if (el.hasAttribute('data-chrome')) return [0, 1280]
  return [0, 0]
}

/** Every observer, what it watches and what it last reported for each box. */
const observers: FakeResizeObserver[] = []
class FakeResizeObserver {
  watched = new Map<Element, string | null>()
  constructor(public cb: () => void) {
    observers.push(this)
  }
  observe(el: Element): void {
    if (!this.watched.has(el)) this.watched.set(el, null)
  }
  unobserve(el: Element): void {
    this.watched.delete(el)
  }
  disconnect(): void {
    this.watched.clear()
  }
}
/** One rendering step: each observer reports once if any box it watches moved. */
function frame(): void {
  act(() => {
    for (const o of [...observers]) {
      let changed = false
      for (const [el, last] of o.watched) {
        const now = modelBox(el).join(',')
        if (now !== last) {
          o.watched.set(el, now)
          changed = true
        }
      }
      if (changed) o.cb()
    }
  })
}

// ── The bar ───────────────────────────────────────────────────────────────
// Each changing piece keeps its own state, as the real ones keep theirs in
// stores: changing it renders that piece only, never the title.
const set = {
  people: (_faces: number) => {},
  extra: (_n: number) => {},
  server: (_name: string) => {},
}
function People(): React.JSX.Element | null {
  const [faces, setFaces] = useState(0)
  set.people = setFaces
  return faces > 0 ? <div data-box="people" data-nav-people="" data-faces={faces} /> : null
}
function Right(): React.JSX.Element {
  const [extra, setExtra] = useState(0)
  set.extra = setExtra
  return <div data-box="right" data-extra={extra} />
}
function Server(): React.JSX.Element {
  const [name, setName] = useState('Studio')
  set.server = setName
  return <span>{name}</span>
}
const title = <NavTitle lead={<Server />} leaf="living-room" />

/** TopBar's shape: the left cluster hugs its pieces; the title sits between the clusters. */
function HuggingBar(): React.JSX.Element {
  return (
    <div data-chrome="bar">
      <div data-box="left-hug">
        <div data-box="tabs" />
        <People />
      </div>
      {title}
      <Right />
    </div>
  )
}
/** A page bar's shape (Projects and the rest): a flex-1 left cluster, the title inside it. */
function PageBar(): React.JSX.Element {
  return (
    <div data-chrome="bar">
      <div data-box="left-flex">
        <div data-box="tabs" />
        <People />
        {title}
      </div>
      <Right />
    </div>
  )
}

const hidden = (root: HTMLElement): boolean => (root.querySelector('[data-nav-title]') as HTMLElement).hasAttribute('data-nav-title-hidden')
/** A piece's own state changes (a React commit, then its microtasks). */
async function change(fn: () => void): Promise<void> {
  await act(async () => fn())
}

beforeEach(() => {
  observers.length = 0
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    const [l, r] = modelBox(this)
    return { left: l, right: r, width: r - l, top: 8, bottom: 40, height: 32, x: l, y: 8, toJSON: () => ({}) } as DOMRect
  })
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('the centre title keeps clear of the clusters', () => {
  // The title "Studio/living-room" spans 568–712.
  for (const [shape, Bar] of [
    ['a page bar (flex-1 left cluster)', PageBar],
    ['the agents bar (left cluster hugs its pieces)', HuggingBar],
  ] as const) {
    it(`guard: ${shape}: hides when the people arrive after first paint, shows again when they go`, async () => {
      const { container } = render(<Bar />)
      frame()
      expect(hidden(container)).toBe(false)
      // Three faces end at 572, within 8px of the title.
      await change(() => set.people(3))
      frame()
      expect(hidden(container)).toBe(true)
      await change(() => set.people(0))
      frame()
      expect(hidden(container)).toBe(false)
    })
  }

  it('guard: a page bar: hides when the people grow (a +N chip) into it', async () => {
    const { container } = render(<PageBar />)
    // Two faces end at 552: clear.
    await change(() => set.people(2))
    frame()
    expect(hidden(container)).toBe(false)
    await change(() => set.people(3))
    frame()
    expect(hidden(container)).toBe(true)
  })

  it('guard: hides when the right cluster grows into it, shows again when it shrinks', async () => {
    const { container } = render(<HuggingBar />)
    frame()
    expect(hidden(container)).toBe(false)
    // Three more pieces: it starts at 620, inside the title.
    await change(() => set.extra(3))
    frame()
    expect(hidden(container)).toBe(true)
    await change(() => set.extra(0))
    frame()
    expect(hidden(container)).toBe(false)
  })

  it('guard: hides when a crumb in it gets a longer name and would reach a cluster', async () => {
    const { container } = render(<HuggingBar />)
    frame()
    expect(hidden(container)).toBe(false)
    // 64 characters: 512px wide, from 384, over the tabs.
    await change(() => set.server('A server whose name runs on and on for quite a while'))
    frame()
    expect(hidden(container)).toBe(true)
  })
})

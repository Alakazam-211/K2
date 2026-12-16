// @vitest-environment jsdom
//
// The centre title steps aside while it would touch the left cluster. A piece
// that mounts in that cluster after the title's first check (the people, when
// someone arrives) must make it check again, without the title re-rendering.
// jsdom has no layout: boxes are stubbed, and the ResizeObserver here reports
// a size change only for the boxes it was asked to watch, as a browser does.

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

/** Each observer's callback and the boxes it watches. */
const observers: { cb: () => void; boxes: Set<Element> }[] = []
class FakeResizeObserver {
  boxes = new Set<Element>()
  constructor(cb: () => void) {
    observers.push({ cb, boxes: this.boxes })
  }
  observe(el: Element): void {
    this.boxes.add(el)
  }
  unobserve(el: Element): void {
    this.boxes.delete(el)
  }
  disconnect(): void {
    this.boxes.clear()
  }
}
/** The browser's report: `el` changed size. */
const resized = (el: Element): void => {
  for (const o of observers) if (o.boxes.has(el)) act(() => o.cb())
}

/** Left and right edges, by marker: the tabs end at 460, the people at 580,
 *  the title spans 560–720 (centred in a 1280 bar), the right cluster starts
 *  at 1070. */
const EDGES: Record<string, [number, number]> = {
  tabs: [270, 460],
  people: [472, 580],
  title: [560, 720],
  right: [1070, 1270],
}
function boxOf(el: Element): DOMRect {
  const key = el.getAttribute('data-box') ?? (el.hasAttribute('data-nav-title') ? 'title' : '')
  const [l, r] = EDGES[key] ?? [0, 0]
  return { left: l, right: r, width: r - l, top: 8, bottom: 40, height: 32, x: l, y: 8, toJSON: () => ({}) } as DOMRect
}

let showPeople: (on: boolean) => void = () => {}
function People(): React.JSX.Element | null {
  const [on, setOn] = useState(false)
  showPeople = setOn
  return on ? <div data-box="people" data-nav-people="" /> : null
}

function Bar(): React.JSX.Element {
  return (
    <div data-chrome="bar">
      <div data-box="left">
        <div data-box="tabs" />
        <People />
      </div>
      <NavTitle lead={<span>Studio</span>} leaf="living-room" />
      <div data-box="right" />
    </div>
  )
}

beforeEach(() => {
  observers.length = 0
  vi.stubGlobal('ResizeObserver', FakeResizeObserver)
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    return boxOf(this)
  })
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('the centre title and the left cluster', () => {
  it('guard: hides when the people mount after its first check and would touch it, and shows again when they go', () => {
    const { container } = render(<Bar />)
    const title = container.querySelector('[data-nav-title]') as HTMLElement
    const left = container.querySelector('[data-box="left"]') as HTMLElement
    // Clear of the tabs at first.
    expect(title.hasAttribute('data-nav-title-hidden')).toBe(false)
    // Someone arrives: only the people's own component renders; the cluster
    // widens, which is all the browser reports.
    act(() => showPeople(true))
    resized(left)
    expect(title.hasAttribute('data-nav-title-hidden')).toBe(true)
    // They leave: the cluster narrows and the title comes back.
    act(() => showPeople(false))
    resized(left)
    expect(title.hasAttribute('data-nav-title-hidden')).toBe(false)
  })
})

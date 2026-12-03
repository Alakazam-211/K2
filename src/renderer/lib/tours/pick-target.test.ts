// @vitest-environment jsdom
// The target picker: among the elements carrying a step's `data-tour` id,
// the one the person sees. A kept page that is covered keeps a real box, so
// the pick is by aria-hidden, display:none and what is topmost at the
// candidate's centre, never by size.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { TOUR_LAYER_ATTR, isHiddenElement, pickTourTarget, targetStillShown } from './pick-target'

type Rect = { left: number; top: number; width: number; height: number }

function place(el: Element, r: Rect): void {
  el.getBoundingClientRect = () =>
    ({ ...r, right: r.left + r.width, bottom: r.top + r.height, x: r.left, y: r.top, toJSON: () => r }) as DOMRect
}

function tab(id: string, parent: Element, r: Rect): HTMLButtonElement {
  const b = document.createElement('button')
  b.setAttribute('data-tour', id)
  parent.appendChild(b)
  place(b, r)
  return b
}

function page(name: string): HTMLDivElement {
  const d = document.createElement('div')
  d.dataset.page = name
  document.body.appendChild(d)
  return d
}

/** What the hit test sees: a stack of elements per point (top first). */
function stubHits(at: (x: number, y: number) => Element[]): void {
  ;(document as Document & { elementsFromPoint: (x: number, y: number) => Element[] }).elementsFromPoint = at
}

afterEach(() => {
  document.body.innerHTML = ''
  delete (document as Partial<Document> & { elementsFromPoint?: unknown }).elementsFromPoint
  vi.restoreAllMocks()
})

describe('pickTourTarget', () => {
  it('picks the bar on top when a page covers the Agents shell (both have real boxes)', () => {
    const shell = page('agents')
    const wiki = page('wiki')
    const covered = tab('nav-tab-agents', shell, { left: 100, top: 10, width: 24, height: 24 })
    const onTop = tab('nav-tab-agents', wiki, { left: 100, top: 10, width: 24, height: 24 })
    // Same place on screen: the Wiki page's bar is what's hit there.
    stubHits(() => [onTop, wiki, covered, shell])
    const pick = pickTourTarget('nav-tab-agents')
    expect(pick).toEqual({ kind: 'found', element: onTop })
  })

  it('skips a kept page that is hidden (aria-hidden and display:none)', () => {
    const kept = page('projects')
    kept.setAttribute('aria-hidden', 'true')
    kept.style.display = 'none'
    const shell = page('agents')
    tab('nav-tab-home', kept, { left: 10, top: 10, width: 24, height: 24 })
    const seen = tab('nav-tab-home', shell, { left: 10, top: 10, width: 24, height: 24 })
    stubHits(() => [seen])
    expect(pickTourTarget('nav-tab-home')).toEqual({ kind: 'found', element: seen })
  })

  it('a bigger box doesn’t win: the covered one is bigger, the visible one is picked', () => {
    const shell = page('agents')
    const over = page('wiki')
    const big = tab('x', shell, { left: 0, top: 0, width: 200, height: 40 })
    const small = tab('x', over, { left: 50, top: 5, width: 20, height: 20 })
    stubHits((x, y) => (x === 60 && y === 15 ? [small, over] : [over, big]))
    expect(pickTourTarget('x')).toEqual({ kind: 'found', element: small })
  })

  it('looks through the tour’s own layer', () => {
    const shell = page('agents')
    const el = tab('x', shell, { left: 0, top: 0, width: 20, height: 20 })
    const dim = document.createElement('div')
    dim.setAttribute(TOUR_LAYER_ATTR, '')
    document.body.appendChild(dim)
    stubHits(() => [dim, el])
    expect(pickTourTarget('x')).toEqual({ kind: 'found', element: el })
  })

  it('finds nothing when every candidate is covered by something else (a modal over it)', () => {
    const shell = page('agents')
    tab('x', shell, { left: 0, top: 0, width: 20, height: 20 })
    const modal = page('modal')
    stubHits(() => [modal])
    expect(pickTourTarget('x')).toEqual({ kind: 'none' })
  })

  it('finds nothing when the id is on no element, or only on hidden ones', () => {
    expect(pickTourTarget('missing')).toEqual({ kind: 'none' })
    const hidden = page('h')
    hidden.style.display = 'none'
    tab('y', hidden, { left: 0, top: 0, width: 20, height: 20 })
    expect(pickTourTarget('y')).toEqual({ kind: 'none' })
  })

  it('brings a candidate outside the window into view and looks again later', () => {
    const shell = page('agents')
    const row = tab('row', shell, { left: 10, top: 5000, width: 200, height: 30 })
    const scroll = vi.fn()
    row.scrollIntoView = scroll
    stubHits(() => [])
    expect(pickTourTarget('row')).toEqual({ kind: 'offscreen' })
    expect(scroll).toHaveBeenCalledWith({ block: 'nearest', inline: 'nearest' })
  })
})

describe('isHiddenElement / targetStillShown', () => {
  it('aria-hidden, display:none on an ancestor, visibility:hidden and detached all count as hidden', () => {
    const a = page('a')
    const b = tab('b', a, { left: 0, top: 0, width: 1, height: 1 })
    expect(isHiddenElement(b)).toBe(false)
    a.style.display = 'none'
    expect(isHiddenElement(b)).toBe(true)
    a.style.display = ''
    b.style.visibility = 'hidden'
    expect(isHiddenElement(b)).toBe(true)
    b.style.visibility = ''
    a.setAttribute('aria-hidden', 'true')
    expect(isHiddenElement(b)).toBe(true)
    a.removeAttribute('aria-hidden')
    expect(targetStillShown(b)).toBe(true)
    b.remove()
    expect(targetStillShown(b)).toBe(false)
    expect(targetStillShown(null)).toBe(false)
  })

  it('a target covered by a dialog its step opened is still the step’s target', () => {
    const a = page('a')
    const b = tab('b', a, { left: 0, top: 0, width: 20, height: 20 })
    stubHits(() => [page('dialog')])
    expect(targetStillShown(b)).toBe(true)
  })
})

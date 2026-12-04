// @vitest-environment jsdom
//
// A gesture on the DXF sheet carries on through other writers' versions.
// With several agents writing one drawing, a new version lands every
// fraction of a second, and each one is read again into a new drawing. That
// used to re-bind the sheet's listeners with a fresh, empty press, so a pan
// stopped at each new version (Rosson, live, five agents on one .dxf); a
// move lost its ghost and its drop, and Space-to-pan forgot Space.
// Here, versions arrive mid-gesture through the real paths:
//   - the model path: another writer's version announced on the bus, read
//     again through the change feed (`useCadChanges` → reload);
//   - the text path: FileViewerPane's poll hands the viewer new text.
// And each time: the pan equals the pointer's whole travel, pointer capture
// is taken once and never let go, the sheet and the SVG are the same nodes,
// and the drawing still updates live under the gesture.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react'

const bus = vi.hoisted(() => ({ handlers: new Set<(e: DocVersionChangedEvent) => void>() }))
vi.mock('@/stores/session-events', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-events')>()),
  onDocVersionChanged: (_scope: unknown, fn: (e: DocVersionChangedEvent) => void) => {
    bus.handlers.add(fn)
    return () => void bus.handlers.delete(fn)
  },
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import type { DocVersionChangedEvent } from '@/stores/session-events'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { DxfViewer } from './DxfViewer'
import { fakeCadWorld, type FakeWorld } from './dxf/edit/fake-world'
import type { ModelHeader, ModelPage } from './dxf/model/types'

const FIX = resolve(__dirname, '__fixtures__')
const json = <T,>(n: string): T => JSON.parse(readFileSync(`${FIX}/${n}`, 'utf8')) as T
const HEADER = json<ModelHeader>('drawing-model/sampler-header.json')
const PAGES = {
  model: [json<ModelPage>('drawing-model/sampler-page-model.json')],
  '@h:2D': [json<ModelPage>('drawing-model/sampler-page-door.json')],
  '@h:2E': [json<ModelPage>('drawing-model/sampler-page-nest.json')],
  '@h:2F': [json<ModelPage>('drawing-model/sampler-page-dimension.json')],
}
const BRACKET = readFileSync(`${FIX}/k2-bracket.dxf`, 'utf8')
const PATH = '/ws/sampler.dxf'
const W = 800
const H = 400
/** Versions per gesture: a burst, as five agents writing make. */
const BURST = 5

let world: FakeWorld
let rectSpy: { mockRestore(): void }
/** Pointer capture as the sheet asks for it (jsdom has none). */
const capture = { set: [] as number[], released: [] as number[], held: new Set<number>() }
const protoCapture = {
  set: Element.prototype.setPointerCapture,
  release: Element.prototype.releasePointerCapture,
  has: Element.prototype.hasPointerCapture,
}

beforeEach(() => {
  const rect = { x: 0, y: 0, left: 0, top: 0, width: W, height: H, right: W, bottom: H, toJSON: () => ({}) } as DOMRect
  rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(rect)
  capture.set = []
  capture.released = []
  capture.held = new Set()
  Element.prototype.setPointerCapture = function (id: number) {
    capture.set.push(id)
    capture.held.add(id)
  }
  Element.prototype.releasePointerCapture = function (id: number) {
    capture.released.push(id)
    capture.held.delete(id)
  }
  Element.prototype.hasPointerCapture = (id: number) => capture.held.has(id)
})
afterEach(() => {
  rectSpy.mockRestore()
  Element.prototype.setPointerCapture = protoCapture.set
  Element.prototype.releasePointerCapture = protoCapture.release
  Element.prototype.hasPointerCapture = protoCapture.has
  cleanup()
})

const sheet = () => screen.getByTestId('dxf-sheet')
const svg = () => screen.getByTestId('dxf-svg')
const shape = (h: string) => screen.getByTestId('dxf-shapes').querySelector(`[data-h="${h}"]`)!
const viewBox = (): number[] => svg().getAttribute('viewBox')!.split(' ').map(Number)
/** SVG units per screen pixel for a viewBox ("meet"-fitted). */
const unitsPerPx = (v: number[]): number => Math.max(v[2] / W, v[3] / H)

/** The model path, framed on the walls by the door (as the edit suite opens it). */
async function openModel(): Promise<void> {
  world = fakeCadWorld({ header: HEADER, pages: PAGES })
  renderInPrimaryRoom(<DxfViewer text={BRACKET} filePath={PATH} model={world.model} edits={world.edits} changes={world.changes} view="@h:51" />)
  await screen.findByTestId('dxf-shapes')
  await act(async () => {})
}

/** Another writer's version: '@h:42' moves up 1, the bus announces it, and the drawing is read again. */
async function remoteVersion(): Promise<void> {
  const y = Number(shape('@h:42').getAttribute('y1'))
  world.agentMove(['@h:42'], 0, 1)
  await act(async () => {
    for (const fn of bus.handlers) fn({ kind: 'doc_version_changed', projectId: 'p', workspace: '/ws', rel: 'sampler.dxf', version: world.version(), by: 'agent:w_atlas' })
    await new Promise((r) => setTimeout(r, 0))
  })
  // Live: the new version is drawn while the gesture goes on.
  await waitFor(() => expect(Number(shape('@h:42').getAttribute('y1'))).toBeCloseTo(y + 1, 6))
}

/** The sheet and SVG must be the very nodes the gesture started on. */
function expectSameNodes(nodes: { sheet: HTMLElement; svg: HTMLElement }): void {
  expect(sheet()).toBe(nodes.sheet)
  expect(svg()).toBe(nodes.svg)
}

describe('a pan carries on through other writers’ versions', () => {
  it('right-drag on the model path: the pan is the whole pointer travel; capture taken once, never let go; same nodes', async () => {
    await openModel()
    const start = viewBox()
    const k = unitsPerPx(start)
    const nodes = { sheet: sheet(), svg: svg() }
    fireEvent.pointerDown(sheet(), { pointerId: 7, button: 2, clientX: 100, clientY: 100 })
    let x = 100
    let y = 100
    for (let i = 0; i < BURST; i++) {
      x += 30
      y += 10
      fireEvent.pointerMove(sheet(), { pointerId: 7, buttons: 2, clientX: x, clientY: y })
      await remoteVersion()
      expectSameNodes(nodes)
      expect(capture.held.has(7)).toBe(true)
    }
    x += 30
    y += 10
    fireEvent.pointerMove(sheet(), { pointerId: 7, buttons: 2, clientX: x, clientY: y })
    fireEvent.pointerUp(sheet(), { pointerId: 7, button: 2, clientX: x, clientY: y })
    const end = viewBox()
    // Dragging right and down moves the view left and up by the pointer's whole travel.
    expect((start[0] - end[0]) / k).toBeCloseTo(x - 100, 6)
    expect((start[1] - end[1]) / k).toBeCloseTo(y - 100, 6)
    expect(end[2]).toBeCloseTo(start[2], 9)
    expect(end[3]).toBeCloseTo(start[3], 9)
    expect(capture.set).toEqual([7])
    expect(capture.released).toEqual([])
    expectSameNodes(nodes)
    // Over: a move with no button doesn't pan.
    fireEvent.pointerMove(sheet(), { pointerId: 7, clientX: x + 50, clientY: y })
    expect(viewBox()).toEqual(end)
  })

  it('Space held through a version: the left button still pans (it doesn’t start a selection box)', async () => {
    await openModel()
    const start = viewBox()
    const k = unitsPerPx(start)
    fireEvent.keyDown(window, { code: 'Space' })
    await remoteVersion()
    fireEvent.pointerDown(sheet(), { pointerId: 3, button: 0, clientX: 200, clientY: 200 })
    fireEvent.pointerMove(sheet(), { pointerId: 3, buttons: 1, clientX: 260, clientY: 200 })
    await remoteVersion()
    fireEvent.pointerMove(sheet(), { pointerId: 3, buttons: 1, clientX: 300, clientY: 200 })
    fireEvent.pointerUp(sheet(), { pointerId: 3, button: 0, clientX: 300, clientY: 200 })
    fireEvent.keyUp(window, { code: 'Space' })
    expect((start[0] - viewBox()[0]) / k).toBeCloseTo(100, 6)
    expect(screen.queryByTestId('dxf-edit-panel')).toBeNull()
  })

  it('the text path (the pane’s poll hands it new text, entities added): the pan is the whole travel; same nodes', async () => {
    // A line added per version, inside the bracket, as an agent drawing would.
    const eol = BRACKET.includes('\r\n') ? '\r\n' : '\n'
    const lines = BRACKET.split(eol)
    const at = lines.lastIndexOf('ENDSEC') - 1
    const withLines = (n: number): string => {
      const added = Array.from({ length: n }, (_, i) => ['0', 'LINE', '8', 'OUTLINE', '10', String(10 + i), '20', '10', '11', String(10 + i), '21', '40']).flat()
      return [...lines.slice(0, at), ...added, ...lines.slice(at)].join(eol)
    }
    const ui = (text: string) => <DxfViewer text={text} filePath="/ws/k2-bracket.dxf" model={null} changes={null} edits={null} />
    const r = renderInPrimaryRoom(ui(BRACKET))
    await screen.findByTestId('dxf-shapes')
    const count = () => screen.getByTestId('dxf-shapes').querySelectorAll('line').length
    const base = count()
    const start = viewBox()
    const k = unitsPerPx(start)
    const nodes = { sheet: sheet(), svg: svg() }
    fireEvent.pointerDown(sheet(), { pointerId: 1, button: 0, clientX: 100, clientY: 100 })
    let x = 100
    for (let i = 1; i <= BURST; i++) {
      x += 25
      fireEvent.pointerMove(sheet(), { pointerId: 1, buttons: 1, clientX: x, clientY: 100 })
      r.rerender(ui(withLines(i)))
      await waitFor(() => expect(count()).toBe(base + i))
      expectSameNodes(nodes)
    }
    x += 25
    fireEvent.pointerMove(sheet(), { pointerId: 1, buttons: 1, clientX: x, clientY: 100 })
    fireEvent.pointerUp(sheet(), { pointerId: 1, button: 0, clientX: x, clientY: 100 })
    expect((start[0] - viewBox()[0]) / k).toBeCloseTo(x - 100, 6)
    expect(viewBox()[1]).toBeCloseTo(start[1], 9)
    expect(capture.set).toEqual([1])
    expect(capture.released).toEqual([])
  })
})

describe('zoom carries on through other writers’ versions', () => {
  it('a wheel zoom is kept across a burst of versions, and the next wheel zooms from there', async () => {
    await openModel()
    const nodes = { sheet: sheet(), svg: svg() }
    fireEvent.wheel(sheet(), { deltaY: -200, clientX: 300, clientY: 150 })
    const zoomed = viewBox()
    for (let i = 0; i < BURST; i++) {
      await remoteVersion()
      expect(viewBox()).toEqual(zoomed)
    }
    expectSameNodes(nodes)
    fireEvent.wheel(sheet(), { deltaY: -200, clientX: 300, clientY: 150 })
    expect(viewBox()[2]).toBeLessThan(zoomed[2])
  })

  it('a trackpad pinch carries on through a version: its scale counts from where it was', async () => {
    await openModel()
    const start = viewBox()
    const pinch = (type: string, scale?: number) => {
      const e = new Event(type, { bubbles: true, cancelable: true }) as Event & { scale?: number; clientX?: number; clientY?: number }
      Object.assign(e, { scale, clientX: 400, clientY: 200 })
      sheet().dispatchEvent(e)
    }
    pinch('gesturestart')
    pinch('gesturechange', 2)
    await remoteVersion()
    // Mid-pinch, a wheel is the pinch's own echo: ignored.
    fireEvent.wheel(sheet(), { deltaY: -500, ctrlKey: true, clientX: 400, clientY: 200 })
    pinch('gesturechange', 4)
    pinch('gestureend')
    // 4× in all: from 2× to 4× is a factor of 2, not 4 again.
    expect(start[2] / viewBox()[2]).toBeCloseTo(4, 6)
  })
})

describe('a move carries on through other writers’ versions', () => {
  it('left-drag a selected line: the ghost stays and follows; the drop moves it by the whole travel', async () => {
    await openModel()
    // Select '@h:41' (another writer moves '@h:42').
    fireEvent.pointerDown(shape('@h:41'), { pointerId: 1, button: 0 })
    fireEvent.pointerUp(sheet(), { pointerId: 1 })
    expect(screen.queryAllByTestId('dxf-selected').map((r) => r.getAttribute('data-h'))).toEqual(['@h:41'])
    const nodes = { sheet: sheet(), svg: svg() }
    const view = viewBox()
    const k = unitsPerPx(view)
    const x1 = Number(shape('@h:41').getAttribute('x1'))
    // Press on the line itself (5, 2 in the drawing).
    const ox = view[0] + view[2] / 2 - (W * k) / 2
    const oy = view[1] + view[3] / 2 - (H * k) / 2
    const cx = (5 - ox) / k
    const cy = (-2 - oy) / k
    fireEvent.pointerDown(shape('@h:41'), { pointerId: 2, button: 0, clientX: cx, clientY: cy })
    let dx = 0
    for (let i = 0; i < BURST; i++) {
      dx += 4 / k
      fireEvent.pointerMove(sheet(), { pointerId: 2, buttons: 1, clientX: cx + dx, clientY: cy })
      await remoteVersion()
      expectSameNodes(nodes)
      // The ghost is drawn again from the new shapes, where the pointer has it.
      const ghost = screen.getByTestId('dxf-ghost')
      expect(ghost.querySelector('line')).not.toBeNull()
      expect(Number(ghost.getAttribute('data-d')!.split(' ')[0])).toBeCloseTo(4 * (i + 1), 0)
    }
    dx += 4 / k
    fireEvent.pointerMove(sheet(), { pointerId: 2, buttons: 1, clientX: cx + dx, clientY: cy })
    expect(Number(screen.getByTestId('dxf-ghost').getAttribute('data-d')!.split(' ')[0])).toBeCloseTo(24, 0)
    await act(async () => {
      fireEvent.pointerUp(sheet(), { pointerId: 2, button: 0, clientX: cx + dx, clientY: cy })
    })
    // The drop runs the move (a dry run, then the commit) by the whole travel.
    await waitFor(() => expect(world.edits.calls).toHaveLength(2))
    expect(world.edits.calls[1].slice(0, 4)).toEqual(['entity', 'move', '@h:41', '--by'])
    expect(Number(world.edits.calls[1][4].split(',')[0])).toBeCloseTo(24, 0)
    await waitFor(() => expect(Number(shape('@h:41').getAttribute('x1'))).toBeCloseTo(x1 + 24, 0))
    expect(capture.released).toEqual([])
  })

  it('a selection box carries on through a version', async () => {
    await openModel()
    const view = viewBox()
    const k = unitsPerPx(view)
    const ox = view[0] + view[2] / 2 - (W * k) / 2
    const oy = view[1] + view[3] / 2 - (H * k) / 2
    const at = (x: number, y: number) => ({ clientX: (x - ox) / k, clientY: (-y - oy) / k })
    // The window (left to right, wholly inside) the edit suite uses: the three walls and the door.
    fireEvent.pointerDown(sheet(), { pointerId: 4, button: 0, ...at(-1, -0.5) })
    fireEvent.pointerMove(sheet(), { pointerId: 4, buttons: 1, ...at(5, 1) })
    await remoteVersion()
    fireEvent.pointerMove(sheet(), { pointerId: 4, buttons: 1, ...at(11, 2.5) })
    fireEvent.pointerUp(sheet(), { pointerId: 4, button: 0, ...at(11, 2.5) })
    expect(screen.queryAllByTestId('dxf-selected').map((r) => r.getAttribute('data-h')).sort()).toEqual(['@h:41', '@h:61', '@h:A00', '@h:A01'])
  })
})

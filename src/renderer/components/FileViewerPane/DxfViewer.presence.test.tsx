// @vitest-environment jsdom
//
// 0.47.1 agent live docs: the DXF tab publishes what the person sees as the
// doc's presence region (`POST /cli/docs/view {path, region}`), in model
// units, while the drawing is a doc on its server (the CAD core, or the
// any-file core) and the tab is shown. A zoom sends the new view (at most
// once a second); a hidden window sends nothing; a file that isn't a doc
// there sends nothing.

import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, screen } from '@testing-library/react'

const daemon = vi.hoisted(() => ({
  core: { core: 'cad', on: true, liveView: false } as Record<string, unknown>,
  posts: [] as Array<{ route: string; body: unknown }>,
}))
vi.mock('@/lib/daemon-cli', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'docs/cores') return { file: daemon.core }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body: unknown) => {
    daemon.posts.push({ route, body })
    return { ok: true }
  }),
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import { __resetServerScopesForTests, noteServerVersion } from '@/kessel/server-scope'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { DxfViewer } from './DxfViewer'

const FIX = resolve(__dirname, '__fixtures__')
const PLAN = readFileSync(`${FIX}/dxf-change-plan.dxf`, 'utf8')
const PATH = '/ws/drawings/plan.dxf'
const RECT = { x: 0, y: 0, left: 0, top: 0, width: 800, height: 400, right: 800, bottom: 400, toJSON: () => ({}) } as DOMRect

const views = (): Array<{ path: string; region: string }> =>
  daemon.posts.filter((p) => p.route === 'docs/view').map((p) => p.body as { path: string; region: string })

/** `box:a,b,c,d` → its four numbers. */
const nums = (region: string): number[] => {
  expect(region).toMatch(/^box:-?[\d.]+,-?[\d.]+,-?[\d.]+,-?[\d.]+$/)
  return region.slice(4).split(',').map(Number)
}

let rectSpy: ReturnType<typeof vi.spyOn> | null = null

beforeEach(() => {
  daemon.posts.length = 0
  daemon.core = { core: 'cad', on: true, liveView: false }
  __resetServerScopesForTests()
  noteServerVersion(LOCAL_HOME_HOST, null, ['docs-cores-v1'])
  rectSpy = vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue(RECT)
})

afterEach(() => {
  cleanup()
  rectSpy?.mockRestore()
  vi.useRealTimers()
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' })
  __resetServerScopesForTests()
})

async function open(): Promise<SVGSVGElement> {
  renderInPrimaryRoom(<DxfViewer text={PLAN} filePath={PATH} changes={null} model={null} edits={null} />)
  const svg = (await screen.findByTestId('dxf-svg')) as unknown as SVGSVGElement
  await screen.findByTestId('dxf-shapes')
  return svg
}

describe('DxfViewer: the viewport in presence', () => {
  it('sends what is on screen, in model units, and the new view after a zoom', async () => {
    const svg = await open()
    await vi.waitFor(() => expect(views()).toHaveLength(1))
    const first = views()[0]
    expect(first.path).toBe(PATH)
    const [minX, minY, maxX, maxY] = nums(first.region)
    // The 800 x 400 pane shows twice as wide as tall: the region is too.
    expect((maxX - minX) / (maxY - minY)).toBeCloseTo(2, 2)
    // The viewBox in SVG space flips Y: model maxY = -viewBox.y (before widening).
    const [vx, vy, vw, vh] = svg.getAttribute('viewBox')!.split(' ').map(Number)
    expect(minX).toBeLessThanOrEqual(vx + 0.001)
    expect(maxX).toBeGreaterThanOrEqual(vx + vw - 0.001)
    expect(maxY).toBeCloseTo(-vy, 2)
    expect(minY).toBeCloseTo(-(vy + vh), 2)

    vi.useFakeTimers()
    act(() => {
      fireEvent.wheel(svg.parentElement!, { deltaY: -200, clientX: 400, clientY: 200 })
    })
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1100)
    })
    expect(views()).toHaveLength(2)
    const [a, b, c, d] = nums(views()[1].region)
    expect(c - a).toBeLessThan(maxX - minX)
    expect(d - b).toBeLessThan(maxY - minY)
  })

  it('sends nothing while the window is hidden, and the view at once when it shows', async () => {
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' })
    await open()
    await new Promise((r) => setTimeout(r, 50))
    expect(views()).toEqual([])
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'visible' })
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'))
    })
    await vi.waitFor(() => expect(views()).toHaveLength(1))
  })

  it('sends nothing for a file that is not a doc there', async () => {
    daemon.core = { core: 'cad', on: false, liveView: false }
    await open()
    await new Promise((r) => setTimeout(r, 50))
    expect(views()).toEqual([])
  })
})

// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const engine = vi.hoisted(() => ({ value: 'fallback' }))
vi.mock('./squircle-mode', async (orig) => ({ ...(await orig<typeof import('./squircle-mode')>()), squircleEngine: () => engine.value }))

type Cb = (entries: { target: Element; borderBoxSize?: { blockSize: number }[] }[]) => void
let fire: Cb
const watched = new Set<Element>()

beforeEach(() => {
  vi.resetModules()
  watched.clear()
  engine.value = 'fallback'
  vi.stubGlobal('ResizeObserver', class {
    constructor(cb: Cb) { fire = cb }
    observe(el: Element): void { watched.add(el) }
    unobserve(el: Element): void { watched.delete(el) }
  })
})
afterEach(() => vi.unstubAllGlobals())

const at = (el: HTMLElement, height: number): void => fire([{ target: el, borderBoxSize: [{ blockSize: height }] }])

describe('a box that may be short', () => {
  it('guard: is marked with its height while it is short, and carries nothing once it has room', async () => {
    const { shortBox, SHORT_BOX_PX } = await import('./short-box')
    const el = document.createElement('div')
    const stop = shortBox(el)
    at(el, 34.5)
    expect([el.hasAttribute('data-k2-short'), el.style.getPropertyValue('--k2-match-h')]).toEqual([true, '34.5px'])
    at(el, SHORT_BOX_PX)
    expect([el.hasAttribute('data-k2-short'), el.getAttribute('style') || '']).toEqual([false, ''])
    // Hidden (no box): nothing to draw, nothing to mark.
    at(el, 0)
    expect(el.hasAttribute('data-k2-short')).toBe(false)
    stop?.()
    expect(watched.size).toBe(0)
  })

  it('guard: an engine with corner-shape is never watched', async () => {
    const { shortBox } = await import('./short-box')
    for (const e of ['native', 'none']) {
      engine.value = e
      expect([e, shortBox(document.createElement('div')), watched.size]).toEqual([e, undefined, 0])
    }
  })

  it('guard: SHORT_BOX_PX has room for the largest box corner the Corners setting gives', async () => {
    const { SHORT_BOX_PX } = await import('./short-box')
    const repo = join(__dirname, '..', '..', '..')
    const max = /"token": "--radius-base",[^}]*"max": (\d+)/.exec(readFileSync(join(repo, 'styles/glass/style.json'), 'utf8'))
    const comp = JSON.parse(readFileSync(join(repo, 'styles/glass/tokens.json'), 'utf8')).corner['comp-squircle'].$value as number
    expect(Number(max?.[1]) * comp * 2).toBe(SHORT_BOX_PX)
  })

  it('guard: every callout, Settings card and load state is watched', () => {
    const dir = join(__dirname, '../components')
    expect(readFileSync(join(dir, 'ui/Callout.tsx'), 'utf8')).toMatch(/<div\s+ref=\{shortBox\}/)
    const controls = readFileSync(join(dir, 'Settings/controls/SettingControls.tsx'), 'utf8')
    expect(controls.match(/ref=\{shortBox\}/g)).toHaveLength(2)
    expect(controls).toContain('<Surface ref={shortBox} chamfer material="tile" data-settings-card=""')
  })
})

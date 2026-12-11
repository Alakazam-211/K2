// @vitest-environment jsdom
// The Thread's control edge (--zen-control-edge: card buttons and fields,
// the reply bar, the jump pill, link previews, Home chat chips) per Glass
// palette. The 3:1 control edge is Veil's only; dark Glass (Obsidian, Dusk)
// draws the soft tile edge, as the rest of its chrome does. Terminal keeps
// the control edge. Resolved from the shipped CSS (styles.generated.css).

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { THREAD_ZEN_DESKTOP_TOKENS } from './ThreadZenKit'

const repo = join(__dirname, '..', '..', '..', '..')
const css = readFileSync(join(repo, 'src/renderer/styles.generated.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, ' ')

/** Custom properties a `<html data-style data-palette>` gets from the
 *  plain style and palette blocks, in source order. */
function declsFor(style: string, palette: string): Map<string, string> {
  const want = new Set([':root', `[data-style="${style}"]`, `[data-style="${style}"][data-palette="${palette}"]`])
  const out = new Map<string, string>()
  for (const m of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const sels = m[1].split(',').map((s) => s.trim())
    if (!sels.some((s) => want.has(s))) continue
    for (const d of m[2].split(';')) {
      const i = d.indexOf(':')
      if (i < 0) continue
      const name = d.slice(0, i).trim()
      if (name.startsWith('--')) out.set(name, d.slice(i + 1).trim())
    }
  }
  return out
}

/** Resolve every var() in `value` against `decls`. */
function resolve(value: string, decls: Map<string, string>, depth = 0): string {
  if (depth > 20) throw new Error(`var() loop resolving ${value}`)
  const at = value.indexOf('var(')
  if (at < 0) return value
  let level = 0
  let comma = -1
  let end = -1
  for (let i = at + 4; i < value.length; i++) {
    const c = value[i]
    if (c === '(') level++
    else if (c === ')') {
      if (level === 0) {
        end = i
        break
      }
      level--
    } else if (c === ',' && level === 0 && comma < 0) comma = i
  }
  if (end < 0) throw new Error(`unclosed var() in ${value}`)
  const name = value.slice(at + 4, comma < 0 ? end : comma).trim()
  const fallback = comma < 0 ? null : value.slice(comma + 1, end).trim()
  const own = decls.get(name)
  const sub = own !== undefined ? resolve(own, decls, depth + 1) : fallback !== null ? resolve(fallback, decls, depth + 1) : `<unset ${name}>`
  return resolve(value.slice(0, at) + sub + value.slice(end + 1), decls, depth + 1)
}

const edgeIn = (style: string, palette: string): string =>
  resolve(String((THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>)['--zen-control-edge']), declsFor(style, palette))

const controlEdge = (style: string, palette: string): string => resolve('var(--color-control-edge)', declsFor(style, palette))
const tileEdge = (style: string, palette: string): string => resolve('var(--tile-edge)', declsFor(style, palette))

describe('guard: the Thread control edge per palette', () => {
  it('guard: Veil keeps the 3:1 control edge', () => {
    expect(controlEdge('glass', 'veil')).toMatch(/^#/)
    expect(edgeIn('glass', 'veil')).toBe(controlEdge('glass', 'veil'))
  })

  it('guard: Obsidian draws the tile edge, not the control edge', () => {
    expect(edgeIn('glass', 'obsidian')).not.toBe(controlEdge('glass', 'obsidian'))
    expect(edgeIn('glass', 'obsidian')).toBe(tileEdge('glass', 'obsidian'))
  })

  it('guard: Dusk draws the tile edge, not the control edge', () => {
    expect(edgeIn('glass', 'yellow')).not.toBe(controlEdge('glass', 'yellow'))
    expect(edgeIn('glass', 'yellow')).toBe(tileEdge('glass', 'yellow'))
  })

  it('Terminal keeps the control edge', () => {
    for (const p of ['charcoal', 'paper', 'yellow']) expect(edgeIn('terminal', p)).toBe(controlEdge('terminal', p))
  })
})

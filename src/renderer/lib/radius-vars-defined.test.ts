// Every corner radius the renderer reads (`var(--radius-…)`) must be a slot
// the style builder emits for every style. An undefined radius var makes the
// declaration invalid, so the corner silently falls back to square: the look
// is wrong in the rounded styles and nothing fails.

import { describe, expect, it } from 'vitest'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')
const REPO = join(RENDERER, '..', '..')
const GENERATED = join(RENDERER, 'styles.generated.css')

// Radius vars defined at run time somewhere other than the style builder,
// each with the reason. Keep it empty unless that is truly the case.
const DEFINED_ELSEWHERE = new Set<string>([])

function walk(dir: string, out: string[]): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) {
      if (e.name !== 'node_modules' && e.name !== 'public') walk(p, out)
    } else if (
      /\.(ts|tsx|css)$/.test(e.name) &&
      !/\.test\.(ts|tsx)$/.test(e.name) &&
      p !== GENERATED
    ) {
      out.push(p)
    }
  }
  return out
}

/** name → the files that read it */
function usedRadiusVars(): Map<string, string[]> {
  const used = new Map<string, string[]>()
  for (const file of walk(RENDERER, [])) {
    const src = readFileSync(file, 'utf8')
    for (const m of src.matchAll(/var\(\s*(--radius-[a-z0-9-]+)/g)) {
      const files = used.get(m[1]) ?? []
      const rel = relative(REPO, file)
      if (!files.includes(rel)) files.push(rel)
      used.set(m[1], files)
    }
  }
  return used
}

/** style id (and ':root') → radius vars declared in that style's own blocks */
function definedPerStyle(): Map<string, Set<string>> {
  const css = readFileSync(GENERATED, 'utf8')
  const out = new Map<string, Set<string>>()
  for (const m of css.matchAll(/^(:root|\[data-style="([a-z0-9-]+)"\]) \{\n([\s\S]*?)^\}/gm)) {
    const key = m[2] ?? ':root'
    const set = out.get(key) ?? new Set<string>()
    for (const d of m[3].matchAll(/^\s*(--radius-[a-z0-9-]+)\s*:/gm)) set.add(d[1])
    out.set(key, set)
  }
  return out
}

const STYLE_IDS = readdirSync(join(REPO, 'styles'))
  .filter((f) => statSync(join(REPO, 'styles', f)).isDirectory())
  .sort()

describe('radius vars the renderer reads', () => {
  it('guard: every var(--radius-*) used in the renderer is defined for every style', () => {
    const used = usedRadiusVars()
    expect(used.size).toBeGreaterThan(5)
    const defined = definedPerStyle()
    expect(STYLE_IDS.length).toBeGreaterThan(1)
    const missing: string[] = []
    for (const scope of [':root', ...STYLE_IDS]) {
      const set = defined.get(scope)
      expect([scope, set !== undefined]).toEqual([scope, true])
      for (const [name, files] of [...used].sort(([a], [b]) => a.localeCompare(b))) {
        if (DEFINED_ELSEWHERE.has(name)) continue
        if (!set!.has(name)) missing.push(`${scope}: ${name} (read in ${files.join(', ')})`)
      }
    }
    expect(missing).toEqual([])
  })
})

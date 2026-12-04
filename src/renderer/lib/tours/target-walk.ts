// Test helper (vitest, node): every `target` a tour uses must be on some
// component as a `data-tour` anchor, so a renamed or removed anchor fails a
// test instead of silently dropping a step.
//
// An id counts as present when a non-test source file under src/renderer
// (outside lib/tours, whose definitions name every id) has
//   - `data-tour="<id>"` (or `data-tour={'<id>'}`), or
//   - the id as a quoted string in a file that also sets `data-tour={…}`
//     (a component that picks its anchor from a table, as the page tabs do),
//   - or `dataTour: '<id>'` (a shared menu's row, OverflowMenuItem).
//
// Only for tests: it reads the source tree with node's fs.

import { readdirSync, readFileSync, statSync } from 'node:fs'
import { join, relative, sep } from 'node:path'
import type { Tour } from './types'

/** Anchors built from a template, which this walk can't read as a
 *  literal: the drawer tabs, `drawer-tab-${tab}` (TabbedPanel, from K2
 *  Design's drawer round; one per PanelTab). The drawer round's own test
 *  (`drawer-tour-anchors.test.tsx`) renders each and checks it is there
 *  once. Its literal anchors (`agent-panel`, `agent-panel-permissions`,
 *  `chats-list`) are walked like any other. */
export const EXTERNAL_TOUR_ANCHORS: readonly string[] = [
  'drawer-tab-files',
  'drawer-tab-workspace',
  'drawer-tab-history',
  'drawer-tab-agent',
]

const RENDERER_ROOT = join(__dirname, '..', '..')

function walk(dir: string, out: string[]): void {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) {
      if (name === 'node_modules') continue
      walk(p, out)
    } else if (/\.(ts|tsx)$/.test(name) && !/\.test\.(ts|tsx)$/.test(name)) {
      out.push(p)
    }
  }
}

let cache: { root: string; files: { path: string; src: string }[] } | null = null

function sources(root: string): { path: string; src: string }[] {
  if (cache?.root === root) return cache.files
  const paths: string[] = []
  walk(root, paths)
  const files = paths
    .map((p) => ({ path: relative(root, p).split(sep).join('/'), src: readFileSync(p, 'utf8') }))
    .filter((f) => !f.path.startsWith('lib/tours/'))
  cache = { root, files }
  return files
}

const esc = (s: string): string => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

/** Is `id` anchored somewhere in the renderer's source? */
export function tourAnchorPresent(id: string, root: string = RENDERER_ROOT): boolean {
  const literal = new RegExp(`data-tour=(?:"${esc(id)}"|\\{\\s*['"\`]${esc(id)}['"\`]\\s*\\})`)
  const quoted = new RegExp(`['"\`]${esc(id)}['"\`]`)
  const field = new RegExp(`\\bdataTour:\\s*['"\`]${esc(id)}['"\`]`)
  return sources(root).some(
    (f) => literal.test(f.src) || field.test(f.src) || (/data-tour=\{/.test(f.src) && quoted.test(f.src)),
  )
}

/** The target ids of `tour` that no component carries (allowlisted
 *  external anchors excepted), in step order. */
export function missingTourTargets(
  tour: Tour,
  opts: { root?: string; external?: readonly string[] } = {},
): string[] {
  const external = new Set(opts.external ?? EXTERNAL_TOUR_ANCHORS)
  const missing: string[] = []
  for (const step of tour.steps) {
    if (external.has(step.target)) continue
    if (!tourAnchorPresent(step.target, opts.root) && !missing.includes(step.target)) missing.push(step.target)
  }
  return missing
}

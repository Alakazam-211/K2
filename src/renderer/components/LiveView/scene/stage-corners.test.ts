// The 3D stage re-scopes the look on its own element (lib/live-view/scene/stage.ts)
// for its dark palette. Its corners are the page's.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { STAGE_CORNER_TOKENS, STAGE_CSS } from './stageCss'

describe("the 3D stage's corners", () => {
  it('guard: every corner token comes from the page, so the Corners and Corner shape settings and the matched corners reach the stage', () => {
    const tokens = JSON.parse(readFileSync(join(__dirname, '../../../../../styles/glass/tokens.json'), 'utf8')) as Record<'radius' | 'corner', Record<string, unknown>>
    const all = (['radius', 'corner'] as const).flatMap((g) => Object.keys(tokens[g]).map((k) => `--${g}-${k}`))
    expect(all.length).toBeGreaterThan(20)
    expect([...STAGE_CORNER_TOKENS].sort()).toEqual(all.sort())
    const rule = /\.lv-scene-hero \.lv-sstage\[data-style="glass"\] \{([^}]*--radius-base: inherit;[^}]*)\}/.exec(STAGE_CSS)?.[1] ?? ''
    for (const t of all) expect([t, rule.includes(`${t}: inherit;`)]).toEqual([t, true])
  })
})

// Times read from a stylesheet by script. The packed app's build rewrites them
// (320ms becomes .32s), which development never shows.
import { readFileSync, readdirSync } from 'node:fs'
import { createRequire } from 'node:module'
import { join, relative } from 'node:path'
import { describe, expect, it } from 'vitest'
import { cssTimeMs } from './motion-timing'

const RENDERER = join(__dirname, '..')

describe('cssTimeMs', () => {
  it('guard: reads ms and s, as written and as shortened, and nothing else', () => {
    const cases: [string, number | null][] = [['320ms', 320], [' 320ms ', 320], ['0.32s', 320], ['.32s', 320], ['2s', 2000], ['0s', 0], ['', null], ['fast', null], ['320', null], ['calc(1s * 2)', null]]
    for (const [raw, ms] of cases) expect([raw, cssTimeMs(raw)]).toEqual([raw, ms])
  })

  it('guard: every theme time reads the same from the packed stylesheet as from the source', () => {
    // The very minifier the app's build runs.
    const minifier = createRequire(createRequire(import.meta.url).resolve('vite'))('lightningcss') as { transform: (o: { filename: string; code: Buffer; minify: boolean }) => { code: Uint8Array } }
    const source = readFileSync(join(RENDERER, 'styles.generated.css'), 'utf8')
    const packed = Buffer.from(minifier.transform({ filename: 'styles.css', code: Buffer.from(source), minify: true }).code).toString()
    const times = (css: string): [string, string][] => Array.from(css.matchAll(/(--motion-duration-[a-z]+):\s*([^;}]+)/g), (m) => [m[1], m[2].trim()])
    const [a, b] = [times(source), times(packed)]
    // The control: the build does rewrite them.
    expect(a.some(([, v]) => v === '320ms')).toBe(true)
    expect(b.some(([, v]) => v === '.32s')).toBe(true)
    const read = (list: [string, string][]): string[] => [...new Set(list.map(([n, v]) => `${n} ${cssTimeMs(v)}`))].sort()
    expect(read(b)).toEqual(read(a))
    expect(read(a).join()).not.toContain('null')
  })
})

/** Read a time by themselves today; each comes off this list as it is moved over. */
const LEFT = [
  // Read it right, with a copy of the same reader.
  'components/SessionView/threadReveal.ts',
  // Read 320ms right and .32s wrong.
  'components/TopBar/pending-bar.ts',
  'components/TopBar/top-bar-merge-engine.ts',
]

it('guard: a script that reads a time from a stylesheet reads it with cssTimeMs', () => {
  const wrong: string[] = []
  const walk = (dir: string): void => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      const p = join(dir, e.name)
      if (e.isDirectory()) {
        if (!/^(node_modules|public|zen-lib|vendor)$/.test(e.name)) walk(p)
      } else if (/\.tsx?$/.test(e.name) && !/\.(test|wktest|mstest)\.tsx?$/.test(e.name)) {
        for (const m of readFileSync(p, 'utf8').matchAll(/([\w.]*)\((?:getComputedStyle\((?:[^()]|\([^()]*\))*\)|[\w.]+)\.getPropertyValue\(\s*['"`][^'"`]*(?:duration|delay|-ms\b)[^'"`]*['"`]/g)) {
          if (m[1] !== 'cssTimeMs') wrong.push(relative(RENDERER, p))
        }
      }
    }
  }
  walk(RENDERER)
  expect([...new Set(wrong)].sort()).toEqual(LEFT)
})

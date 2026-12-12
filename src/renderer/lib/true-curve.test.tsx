// @vitest-environment jsdom
//
// Large pictures on the squircle's true curve (lib/true-curve.tsx): which ones
// carry it, what it is, and that nothing reads it except where matched corners
// show. true-curve.wktest.tsx measures the edge in WebKit.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import type { ReactElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))

import { MATCH, N, TRUE_CURVE_MIN_PX, avatarLayers } from '@shared/shape-calc.mjs'
import { AgentPictureTile } from '@/components/AgentIdentity/AgentIdentityFields'
import { HomeChatPersonAvatar } from '@/components/HomeChat/HomeChatGlyphs'
import { PresenceChip } from '@/components/Presence/PresenceChip'
import { ThreadViewPicture } from '@/components/SessionView/ThreadViewIdentity'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import { takesTrueCurve, trueCurve } from './true-curve'

const read = (p: string): string => readFileSync(join(__dirname, '..', '..', '..', p), 'utf8')
const PHOTO = 'data:image/png;base64,iVBORw0KGgo='
const avatar = (size: number, iconUrl: string | null): ReactElement => (
  <ProjectAvatar projectPath="/srv/harbor" projectName="Harbor" projectColor="#0f766e" iconUrl={iconUrl} size={size} fetchIcon={false} />
)
const PICTURES: Record<string, (size: number) => ReactElement> = {
  'agent, letter': (size) => avatar(size, null),
  'agent, photo': (size) => avatar(size, PHOTO),
  'agent profile, letter': (size) => <AgentPictureTile project={{ name: 'Harbor', color: '#0f766e', iconUrl: null } as never} size={size} />,
  'agent profile, photo': (size) => <AgentPictureTile project={{ name: 'Harbor', color: '#0f766e', iconUrl: PHOTO } as never} size={size} />,
  'person, initials': (size) => <PresenceChip name="alice" role="owner" size={size} imageUrl={null} />,
  'person, photo': (size) => <PresenceChip name="alice" role="member" size={size} imageUrl={PHOTO} />,
  'chat person, initials': (size) => <HomeChatPersonAvatar username="alice" name="Alice" size={size} />,
  'chat person, photo': (size) => <HomeChatPersonAvatar username="alice" name="Alice" picture={PHOTO} size={size} />,
}
const MIN = TRUE_CURVE_MIN_PX

describe('which pictures take the true curve', () => {
  it('guard: the shared size rule decides, and nothing here repeats its number', () => {
    for (const [size, yes] of [[MIN - 1, false], [MIN, true], [56, true], [72, true], [40, false], [24, false]] as const) expect([size, takesTrueCurve(size)]).toEqual([size, yes])
    for (const f of ['lib/true-curve.tsx', 'components/Sidebar/ProjectAvatar.tsx', 'components/AgentIdentity/AgentIdentityFields.tsx', 'components/Presence/PresenceChip.tsx', 'components/HomeChat/HomeChatGlyphs.tsx']) {
      expect([f, new RegExp(`(>=|>)\\s*(${MIN}|${MIN - 1})\\b`).test(read(`src/renderer/${f}`))]).toEqual([f, false])
    }
  })

  it('guard: a smaller picture is marked in no way at all', () => {
    for (const [name, at] of Object.entries(PICTURES)) for (const size of [16, 24, 40, MIN - 1]) expect([name, size, renderToStaticMarkup(at(size)).includes('true-curve')]).toEqual([name, size, false])
  })

  it('guard: a large one carries the mark and the clip once, and keeps everything else it had', () => {
    for (const [name, at] of Object.entries(PICTURES)) {
      for (const size of [MIN, 56, 72]) {
        const html = renderToStaticMarkup(at(size))
        expect([name, size, html.match(/ data-k2-true-curve="/g)?.length, html.match(/--k2-true-curve:/g)?.length]).toEqual([name, size, 1, 1])
        // Take the mark, the clip and the border's drawing away, and it is the picture as it was.
        const bare = html
          .replace(/<svg data-k2-true-curve-border=.*?<\/svg>/, '')
          .replace(/ data-k2-true-curve="[^"]*"/, '')
          .replace(/--k2-true-curve:polygon\([^)]*\);?/, '')
          .replace(/--k2-true-curve-border:2px;?/, '')
        expect([name, bare.includes('true-curve')]).toEqual([name, false])
        expect([name, bare.includes('clip-path:polygon(20% 0')]).toEqual([name, name.startsWith('person')])
        expect([name, /border:2px solid #0f766e/.test(bare)]).toEqual([name, /^agent.*photo/.test(name)])
      }
    }
    expect(renderToStaticMarkup(PICTURES['person, initials'](72))).toContain('data-role-mark="owner"')
  })

  it("guard: only an agent's photo has a border, drawn with the shared drawing's rim and hidden until the clip is on", () => {
    for (const name of ['agent, photo', 'agent profile, photo']) {
      const html = renderToStaticMarkup(PICTURES[name](72))
      expect(html).toContain('data-k2-true-curve="border"')
      expect(html).toContain(`d="${avatarLayers({ size: 72, fill: '#0f766e', rim: { width: 2, color: '#0f766e' } }).rim?.d}"`)
      expect(html).toMatch(/<svg data-k2-true-curve-border="" aria-hidden="true"[^>]*style="display:none;/)
    }
    for (const name of ['agent, letter', 'agent profile, letter', 'person, initials', 'person, photo']) expect([name, renderToStaticMarkup(PICTURES[name](72)).includes('<svg')]).toEqual([name, false])
  })

  it("guard: the empty Thread's frame stops cutting a large picture, an agent's or a person's, and only a large one", () => {
    const frame = (size: number): string => renderToStaticMarkup(<ThreadViewPicture name="Alice" addr="person:alice" size={size} picture={(px) => <HomeChatPersonAvatar username="alice" name="Alice" size={px} />} />)
    for (const size of [56, 72]) expect([size, frame(size).includes('data-k2-true-curve-frame=""'), frame(size).includes('data-k2-true-curve=""')]).toEqual([size, true, true])
    for (const size of [20, 36]) expect([size, frame(size).includes('true-curve')]).toEqual([size, false])
  })
})

describe('the curve', () => {
  it('guard: every chord of the clip stays within 0.02px of the true curve at 72px', () => {
    const clip = (trueCurve(72).style as Record<string, string>)['--k2-true-curve']
    const pts = Array.from(clip.matchAll(/([\d.]+)% ([\d.]+)%/g), (m) => [(Number(m[1]) / 100) * 72 - 36, (Number(m[2]) / 100) * 72 - 36])
    expect(pts.length).toBeGreaterThan(100)
    let worst = 0
    pts.forEach(([x0, y0], i) => {
      const [x1, y1] = pts[(i + 1) % pts.length]
      for (let k = 0; k <= 8; k++) {
        const [x, y] = [Math.abs(x0 + ((x1 - x0) * k) / 8) / 36, Math.abs(y0 + ((y1 - y0) * k) / 8) / 36]
        const slope = Math.hypot(N * x ** (N - 1), N * y ** (N - 1))
        worst = Math.max(worst, (Math.abs(x ** N + y ** N - 1) / slope) * 36)
      }
    })
    expect(worst).toBeLessThan(0.02)
  })
})

describe('where it shows', () => {
  const css = read('src/renderer/corners-true-curve.css').replace(/\/\*[\s\S]*?\*\//g, ' ')
  const ROOT = 'html[data-style="glass"][data-squircle="fallback"][data-squircle-ready] '
  const EXCLUDE = ':not([data-zen-root], :is([data-zen-root], .xterm, .cm-editor, .textLayer, .annotationLayer) *)'
  const WRAPPER = '@supports (clip-path: polygon(0% 0%, 100% 0%, 50% 100%)) {'
  const rules = Array.from(css.replace(WRAPPER, '').matchAll(/([^{}]+)\{([^{}]*)\}/g), (m) => [m[1].trim().replace(/\s+/g, ' '), m[2].trim()])

  it('guard: every rule has the matched corners\' condition and exclusions, so Round, Terminal and a native engine draw what they drew', () => {
    expect(rules.length).toBe(4)
    for (const [selector] of rules) {
      expect([selector, selector.startsWith(ROOT)]).toEqual([selector, true])
      expect([selector, selector.endsWith(EXCLUDE)]).toEqual([selector, true])
      expect(selector).not.toContain(':has(')
    }
    expect(read('src/renderer/globals.css')).toContain('@import "./corners-squircle-match.css";\n@import "./corners-true-curve.css";')
  })

  it('guard: an engine that cannot read the clip gets none of it, so it keeps the matched corner', () => {
    const body = css.trim()
    expect(body.startsWith(WRAPPER)).toBe(true)
    // One block: the wrapper closes at the very end.
    let depth = 0
    const closes = Array.from(body).map((c, i) => (c === '{' ? (depth++, -1) : c === '}' && --depth === 0 ? i : -1)).filter((i) => i >= 0)
    expect(closes).toEqual([body.length - 1])
  })

  it('guard: without its clip a picture is still round: the corner under it is never 0, and lies outside the curve', () => {
    const own = rules.filter(([s]) => !s.includes('data-k2-true-curve-frame')).map(([, b]) => b).join(' ; ')
    expect(own).not.toMatch(/border-radius: 0|overflow/)
    expect(own).toContain('clip-path: var(--k2-true-curve, none) !important')
    const share = Number(/border-radius: calc\(var\(--corner-match\) \* (\d+)%\)/.exec(own)?.[1]) / 100
    const r = MATCH * share * 72
    for (let i = 0; i <= 2000; i++) {
      const t = ((Math.PI / 4) * i) / 2000
      const k = 36 / (Math.cos(t) ** N + Math.sin(t) ** N) ** (1 / N)
      const [x, y] = [36 - k * Math.cos(t), 36 - k * Math.sin(t)]
      // How far the curve is inside the round corner: never cut by it.
      expect(x < r && y < r ? r - Math.hypot(r - x, r - y) : Math.min(x, y)).toBeGreaterThanOrEqual(-1e-9)
    }
    expect(share).toBeGreaterThan(0.4)
  })

  it('guard: no other stylesheet reads the mark, and nothing is added to a flat picture', () => {
    for (const f of ['src/renderer/globals.css', 'styles/glass/overrides.css', 'src/renderer/corners-squircle.css', 'src/renderer/corners-squircle-match.css']) expect([f, read(f).replace('@import "./corners-true-curve.css";', '').includes('true-curve')]).toEqual([f, false])
    expect(css).not.toMatch(/box-shadow|filter|background|opacity|var\(--(?!k2-true-curve|corner-match)/)
  })
})

// The radius lint (scripts/radius-lint.mjs, the `radius` category of
// styles:lint): no corner size written as a number outside the allowlist, and
// the allowlist can only shrink. Plus the corners this round moved onto the
// roles, so Terminal draws them square and the Corners setting moves them.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import {
  RADIUS_REASONS,
  checkRadius,
  countRadius,
  readRadiusAllowlist,
  scanRadius,
  tightenRadiusAllowlist,
} from '../../../scripts/radius-lint.mjs'

const REPO = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..')
const read = (p: string): string => readFileSync(join(REPO, p), 'utf8')
const ts = (code: string): number => countRadius(code, 'fixture.tsx')
const css = (code: string): number => countRadius(code, 'fixture.css')

describe('what the radius lint counts', () => {
  it('guard: a fixed size in a Tailwind class, CSS, a TS template, JS or a custom property', () => {
    expect(ts('const a = <div className="rounded p-2" />')).toBe(1)
    expect(ts('const a = <div className="rounded-lg rounded-t-md rounded-[12px]" />')).toBe(3)
    expect(ts('const CSS = `.x { padding: 4px; border-radius: 12px; }`')).toBe(1)
    expect(ts('const CSS = `.x { border-bottom-right-radius: 14px !important; }`')).toBe(1)
    expect(ts("const s = { borderRadius: 6 }")).toBe(1)
    expect(ts("const s = { borderRadius: '4px', padding: 2 }")).toBe(1)
    expect(ts("const s = { borderBottomLeftRadius: mine ? 'var(--zen-bubble-radius)' : 6 }")).toBe(1)
    expect(ts("const s = { borderRadius: zenLook ? 12 : 0, minWidth: 180 }")).toBe(1)
    expect(ts("el.style.borderRadius = '8px'")).toBe(1)
    expect(ts("const t = { '--zen-radius': '14px' }")).toBe(1)
    expect(css('.x { --k2-wave-r: 8px; }')).toBe(1)
    expect(css('.x { clip-path: inset(0 round 8px); }')).toBe(1)
    expect(css('.x { border-radius: 10px; }')).toBe(1)
  })

  it('guard: roles, derived values, full rounds, 0 and inherit are fine', () => {
    expect(ts('const a = <div className="rounded-full rounded-none rounded-box rounded-t-field rounded-[var(--radius-box)] rounded-[calc(var(--radius-box)/2)] rounded-[50%]" />')).toBe(0)
    expect(ts("const s = { borderRadius: 999, width: 6, height: 6 }")).toBe(0)
    expect(ts("const s = { borderRadius: 'var(--radius-pill)' }")).toBe(0)
    expect(ts("const s = { borderRadius: 'calc(var(--zen-radius) * 0.75)' }")).toBe(0)
    expect(ts("const s = { borderRadius: zen ? 'calc(var(--radius-base) * 0.5)' : 0 }")).toBe(0)
    expect(ts('const s = { borderRadius: RADIUS }')).toBe(0)
    expect(ts("const t = { '--zen-radius': 'var(--radius-thread)' }")).toBe(0)
    expect(css('.x { border-radius: 50%; } .y { border-radius: 9999px; } .z { border-radius: inherit; } .w { border-radius: 0; }')).toBe(0)
    expect(css('.x { --k2-body-r: calc(var(--radius-box) - 1px); clip-path: inset(0 round calc(var(--radius-box) - 1px)); }')).toBe(0)
    // A search entry's keywords are words, not classes; a class list still counts.
    expect(ts("const e = { label: 'Corner shape', keywords: ['round', 'rounded', \"rounded\"] }")).toBe(0)
    expect(ts("const e = { keywords: ['rounded'], className: 'rounded p-2' }")).toBe(1)
    expect(ts('const e = { keywords: [`rounded`] }')).toBe(1)
    // A CSS attribute selector names the class; it isn't one.
    expect(css('html :where([class*="rounded"], [class^="rounded-"]) { corner-shape: round; }')).toBe(0)
    // Comments aren't code.
    expect(ts('// border-radius: 12px\nconst a = 1')).toBe(0)
    expect(css('/* border-radius: 12px */ .x { color: red; }')).toBe(0)
  })
})

describe('the radius ratchet', () => {
  it('guard: no fixed corner size outside the allowlist, and every entry has a reason', () => {
    const counts = scanRadius(REPO)
    const allow = readRadiusAllowlist(REPO)
    const { failures } = checkRadius(counts, allow)
    expect(failures).toEqual([])
    for (const [file, entry] of Object.entries(allow.files)) {
      expect([file, entry.reason in RADIUS_REASONS]).toEqual([file, true])
    }
  })

  it('guard: a new file fails, a grown count fails, and tightening only lowers', () => {
    const allow = { files: { 'a.tsx': { count: 2, reason: 'mark' as const } } }
    expect(checkRadius({ 'a.tsx': 2 }, allow).failures).toEqual([])
    expect(checkRadius({ 'a.tsx': 3 }, allow).failures).toHaveLength(1)
    expect(checkRadius({ 'b.tsx': 1 }, allow).failures).toHaveLength(1)
    expect(checkRadius({ 'a.tsx': 1 }, allow).improved).toEqual(['a.tsx'])
    expect(tightenRadiusAllowlist({ 'a.tsx': 1, 'b.tsx': 4 }, allow).files).toEqual({ 'a.tsx': { count: 1, reason: 'mark' } })
    expect(tightenRadiusAllowlist({}, allow).files).toEqual({})
  })

  it('guard: styles:lint runs the radius category', () => {
    expect(read('scripts/check-style-lint.mjs')).toMatch(/from '\.\/radius-lint\.mjs'/)
  })
})

describe('corners moved onto the roles this round', () => {
  const zero = (p: string): void => {
    expect([p, countRadius(read(p), p)]).toEqual([p, 0])
    expect([p, p in readRadiusAllowlist(REPO).files]).toEqual([p, false])
  }

  it('guard: the Thread (its roots, tails and bubble corners)', () => zero('src/renderer/components/Thread/ThreadZenKit.tsx'))

  it("guard: Glass's wave tab, the top nav toggle and card, and the group name tip", () => {
    zero('styles/glass/overrides.css')
    zero('src/renderer/components/TopBar/nav-home-server.css')
    zero('src/renderer/components/Home/groups/home-groups.css')
    expect(read('styles/glass/overrides.css')).toMatch(/--k2-wave-r:\s*var\(--radius-tab\)/)
  })

  it("guard: the Thread's slash menu follows the Thread (square in Terminal)", () => {
    expect(read('src/renderer/components/Terminal/TerminalComposeBar.tsx')).not.toMatch(/borderRadius:\s*zenLook \? \d/)
  })

  it("guard: Terminal's live editor roster chip is square (it reads the base)", () => {
    zero('src/renderer/components/LiveEditor/theme.ts')
    expect(read('src/renderer/components/LiveEditor/theme.ts')).toMatch(/\.mpc-roster button \{[^}]*border-radius: calc\(var\(--radius-base\) \* 0\.625\)/)
  })

  it("guard: Terminal's file drag ghost is square (it reads the base)", () => {
    zero('src/renderer/lib/file-drag.ts')
    expect(read('src/renderer/lib/file-drag.ts')).toMatch(/border-radius: calc\(var\(--radius-base\) \* 0\.25\);/)
  })

  it("guard: Terminal's phone-sim labels are square (they read the base)", () => {
    zero('src/renderer/components/Mobile/MobilePane.tsx')
    const src = read('src/renderer/components/Mobile/MobilePane.tsx')
    for (const tag of ['data-mobile-latency=""', 'data-mobile-latency-detail=""']) {
      const at = src.indexOf(tag)
      const open = src.lastIndexOf('<span', at)
      expect([tag, src.slice(open, at)]).toEqual([tag, expect.stringContaining('rounded-[calc(var(--radius-base)*0.25)]')])
    }
  })
})

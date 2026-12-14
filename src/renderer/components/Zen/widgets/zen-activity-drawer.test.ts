// @vitest-environment jsdom
// The activity bar's rules live in the app's stylesheet, not in a <style> the
// bar brings: one that comes and goes with it made the engine work out the
// whole page's styles again, twice a turn.
import { createElement } from 'react'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, expect, it } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { coerceThreadTurn } from '@/components/SessionView/overlayThread'
import { THREAD_ZEN_SCOPE_ATTR } from '@/components/Thread/chamfer'
import { ZEN_DRAWER_EASE_IN, ZEN_DRAWER_EASE_OUT, ZEN_DRAWER_MS, ZEN_DRAWER_PULSE_MS, ZenActivityDrawer } from './ZenActivityDrawer'

const css = readFileSync(join(__dirname, 'zen-activity-drawer.css'), 'utf8')
afterEach(cleanup)

it('guard: the bar comes and goes without a <style>', () => {
  const now = Date.now()
  const turn = coerceThreadTurn(
    { state: 'working', phase: 'tool', line: 'Running `npm test`', subagents: 1, background: 0, tally: { read: 1, cmd: 1 }, end: null, rev: 1, serverNow: now, turnId: 't', startedAt: now - 8_000, phaseSince: now - 3_000 },
    now,
  )
  const styles = (): number => document.querySelectorAll('style').length
  const before = styles()
  const view = render(createElement(ZenActivityDrawer, { turn }))
  expect(document.querySelector('[data-zen-drawer]')).not.toBeNull()
  expect(styles()).toBe(before)
  view.unmount()
  expect(styles()).toBe(before)
})

it('guard: the app’s stylesheet brings the bar’s rules', () => {
  const globals = readFileSync(join(__dirname, '../../../globals.css'), 'utf8')
  expect(globals).toContain('@import "./components/Zen/widgets/zen-activity-drawer.css";')
})

it('guard: the rules use the bar’s own times and curves, in a Garden and in the Thread', () => {
  const scope = `:is([data-zen-root], [${THREAD_ZEN_SCOPE_ATTR}])`
  expect(css).toContain(`${scope} [data-zen-drawer][data-phase="in"] { animation: zen-drawer-in ${ZEN_DRAWER_MS}ms ${ZEN_DRAWER_EASE_IN} both; }`)
  expect(css).toContain(`${scope} [data-zen-drawer][data-phase="out"] { animation: zen-drawer-out ${ZEN_DRAWER_MS}ms ${ZEN_DRAWER_EASE_OUT} both; }`)
  expect(css).toContain(`{ animation: zen-drawer-pulse ${ZEN_DRAWER_PULSE_MS}ms ease-in-out infinite; }`)
  // Every rule names the bar's own hooks: nothing here reaches the rest of the app.
  const rules = css.replace(/\/\*[\s\S]*?\*\//g, '').split('\n').filter((l) => l.includes('{ ') && !/@keyframes|@media/.test(l))
  expect(rules.length).toBeGreaterThan(15)
  for (const line of rules) for (const sel of line.slice(0, line.indexOf('{')).split(/,(?![^(]*\))/)) expect(sel).toMatch(/\[data-zen-root\].*\[data-k2-thread-zen\].*(zen-drawer|data-zen-pulse)|\[data-k2-thread-zen\] \.zen-drawer-count/)
})

it.each([
  ['the activity bar', css],
  ['the Home | Server cards', readFileSync(join(__dirname, '../../TopBar/nav-home-server.css'), 'utf8')],
])('guard: a rule mixes one colour at most: with two, WebKit 18 shows the second one unmixed in dev mode (%s)', (_name, sheet) => {
  const bodies = [...sheet.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/\{([^{}]*)\}/g)].map((m) => m[1])
  expect(bodies.filter((b) => b.includes('color-mix(')).length).toBeGreaterThanOrEqual(3)
  expect(bodies.filter((b) => (b.match(/color-mix\(/g) ?? []).length > 1)).toEqual([])
})

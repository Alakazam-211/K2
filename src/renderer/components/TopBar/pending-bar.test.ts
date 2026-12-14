// @vitest-environment jsdom
// The real bar's tabs come up from the connecting bar's dimmed look, over the
// theme's fast time as the packed app writes it (.14s), and not at all with
// reduced motion.
import { afterEach, expect, it, vi } from 'vitest'
import { __resetPendingBarForTests, fadeInAfterPending, notePendingBarGone } from './pending-bar'

const html = document.documentElement
const bar = (): { group: HTMLElement; played: KeyframeAnimationOptions[] } => {
  const group = document.createElement('div')
  group.innerHTML = '<button data-page-tab=""></button><button data-page-tab=""></button>'
  const played: KeyframeAnimationOptions[] = []
  for (const tab of group.children) (tab as HTMLElement).animate = ((_k: Keyframe[], o: KeyframeAnimationOptions) => played.push(o)) as never
  return { group, played }
}
afterEach(() => {
  vi.unstubAllGlobals()
  html.removeAttribute('style')
  __resetPendingBarForTests()
})

it.each([
  ['.14s', 140],
  ['140ms', 140],
  ['', 150],
])('guard: the theme’s fast time %j is a fade of %i ms', (written, ms) => {
  if (written) html.style.setProperty('--motion-duration-fast', written)
  notePendingBarGone()
  const { group, played } = bar()
  fadeInAfterPending(group)
  expect(played.map((o) => Math.round(Number(o.duration)))).toEqual([ms, ms])
})

it('guard: nothing moves with reduced motion, or with no connecting bar before it', () => {
  const { group, played } = bar()
  fadeInAfterPending(group)
  vi.stubGlobal('matchMedia', (q: string) => ({ matches: q.includes('reduce') }))
  notePendingBarGone()
  fadeInAfterPending(group)
  expect(played).toEqual([])
})

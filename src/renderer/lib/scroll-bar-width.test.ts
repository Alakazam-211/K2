// @vitest-environment jsdom
// Bars that take room are told from bars that hide, and again when the window
// comes back (lib/scroll-bar-width.ts).
import { afterEach, expect, it, vi } from 'vitest'
import { scrollBarWidth, stampScrollBars } from './scroll-bar-width'

afterEach(() => vi.restoreAllMocks())

it('guard: <html> says bars take room only while they do, and nothing is left behind', () => {
  let bar = 15
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(60)
  vi.spyOn(Element.prototype, 'clientWidth', 'get').mockImplementation(() => 60 - bar)
  const says = (): boolean => document.documentElement.hasAttribute('data-bars-take-room')
  const off = stampScrollBars()
  expect(scrollBarWidth()).toBe(15)
  expect(says()).toBe(true)
  bar = 0
  window.dispatchEvent(new Event('focus'))
  expect(says()).toBe(false)
  bar = 15
  window.dispatchEvent(new Event('focus'))
  expect(says()).toBe(true)
  off()
  bar = 0
  window.dispatchEvent(new Event('focus'))
  expect(says()).toBe(true)
  expect(document.body.childElementCount).toBe(0)
})

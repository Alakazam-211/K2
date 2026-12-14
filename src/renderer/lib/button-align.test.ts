// @vitest-environment jsdom
// An older WebKit doesn't stretch what is in a flex button; globals.css gives
// every button the standard value, under every class. The same thing in a real
// older engine: tests/parity/older-webkit.spec.ts.
import { expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const css = readFileSync(resolve(__dirname, '../globals.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')

it('guard: every button outside a Garden aligns as the standard says, in the lowest layer', () => {
  expect(css.match(/@layer ([^;{]+);/)?.[1].split(',').map((l) => l.trim())[0]).toBe('k2-button-base')
  const rule = /@layer k2-button-base\s*\{\s*([^{]+?)\s*\{\s*align-items: normal;\s*\}/.exec(css)
  expect(rule).not.toBeNull()
  document.body.innerHTML = '<button id="app"></button><div data-zen-root><button id="garden"></button></div><div id="box"></div>'
  expect([...document.querySelectorAll(rule![1])].map((e) => e.id)).toEqual(['app'])
  // No weight of its own, so even one class wins wherever it is.
  expect(rule![1]).toMatch(/^:where\(.*\)$/)
})

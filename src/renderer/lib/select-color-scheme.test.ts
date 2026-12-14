// @vitest-environment jsdom
// Dark-theme native <select> off macOS (0.45.6 Linux check): the rules in
// globals.css apply on Linux/Windows only, follow the app scheme, and leave
// macOS untouched.
import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

const css = readFileSync(resolve(__dirname, '../globals.css'), 'utf8')
const entry = readFileSync(resolve(__dirname, '../index.tsx'), 'utf8')

/** The selector list in front of the first `{` that contains `needle`. */
function ruleFor(needle: string): { selector: string; body: string } {
  const at = css.indexOf(needle)
  expect(at, `globals.css has a rule with ${needle}`).toBeGreaterThan(-1)
  const open = css.indexOf('{', at)
  const close = css.indexOf('}', open)
  const start = css.lastIndexOf('}', at) + 1
  const selector = css.slice(start, open).replace(/\/\*[\s\S]*?\*\//g, '').trim()
  return { selector, body: css.slice(open + 1, close) }
}

function matches(selector: string, os: string, scheme: string, el: 'select' | 'option'): boolean {
  document.documentElement.setAttribute('data-os', os)
  document.documentElement.setAttribute('data-scheme', scheme)
  document.body.innerHTML = '<select><option>a</option></select>'
  const node = document.querySelector(el)
  if (!node) throw new Error(`no ${el}`)
  return node.matches(selector)
}

describe('native select theming off macOS', () => {
  it('index.tsx stamps data-os from the shared OS check', () => {
    expect(entry).toContain("setAttribute('data-os', desktopOsFromNavigator(navigator))")
  })

  it('dark scheme gives selects color-scheme dark on Linux and Windows, never on macOS', () => {
    const dark = ruleFor('[data-scheme="dark"] select')
    expect(dark.body).toContain('color-scheme: dark')
    expect(matches(dark.selector, 'linux', 'dark', 'select')).toBe(true)
    expect(matches(dark.selector, 'windows', 'dark', 'select')).toBe(true)
    expect(matches(dark.selector, 'mac', 'dark', 'select')).toBe(false)
    expect(matches(dark.selector, 'linux', 'light', 'select')).toBe(false)

    const light = ruleFor('[data-scheme="light"] select')
    expect(light.body).toContain('color-scheme: light')
    expect(matches(light.selector, 'linux', 'light', 'select')).toBe(true)
    expect(matches(light.selector, 'mac', 'light', 'select')).toBe(false)
  })

  it('date and time fields follow the app scheme on every OS, outside Gardens', () => {
    const dark = ruleFor('[data-scheme="dark"] input:is(')
    expect(dark.body).toContain('color-scheme: dark')
    const light = ruleFor('[data-scheme="light"] input:is(')
    expect(light.body).toContain('color-scheme: light')
    for (const os of ['mac', 'linux', 'windows']) {
      document.documentElement.setAttribute('data-os', os)
      document.documentElement.setAttribute('data-scheme', 'dark')
      document.body.innerHTML = '<input type="time"><div data-zen-root><input type="date"></div><input type="text">'
      const [time, garden, text] = Array.from(document.querySelectorAll('input'))
      expect(time.matches(dark.selector)).toBe(true)
      expect(garden.matches(dark.selector)).toBe(false)
      expect(text.matches(dark.selector)).toBe(false)
    }
  })

  it('options take theme tokens off macOS only', () => {
    const opt = ruleFor('select option')
    expect(opt.body).toContain('background-color: var(--color-bg-elevated)')
    expect(opt.body).toContain('color: var(--color-text-primary)')
    expect(matches(opt.selector, 'linux', 'dark', 'option')).toBe(true)
    expect(matches(opt.selector, 'mac', 'dark', 'option')).toBe(false)
  })

  it('guard: the app names its scheme once, at the root; native fields, frames, Gardens and the live editor keep theirs', () => {
    const plain = css.replace(/\/\*[\s\S]*?\*\//g, '')
    for (const scheme of ['dark', 'light']) expect(plain).toContain(`html[data-scheme="${scheme}"] { color-scheme: ${scheme}; }`)
    const kept = /(:where\(:is\(select[^{]+?)\s*\{\s*color-scheme: normal;\s*\}/.exec(plain)?.[1]
    document.body.innerHTML = '<select id="a"></select><input id="b"><iframe id="c"></iframe><textarea></textarea><div></div><div data-zen-root><input><iframe></iframe></div><div class="mpc-editor"><input></div>'
    expect([...document.querySelectorAll(kept!)].map((e) => e.id)).toEqual(['a', 'b', 'c'])
    // No list of places: nothing else in the sheet names a scheme but native fields.
    for (const [, selector] of plain.matchAll(/([^{}]+)\{[^{}]*color-scheme:[^{}]*\}/g)) expect(selector.trim()).toMatch(/^html\[data-scheme="(dark|light)"\]$|select|input/)
  })
})

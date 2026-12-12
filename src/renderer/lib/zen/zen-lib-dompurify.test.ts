// @vitest-environment jsdom
//
// The widget library's DOMPurify, the checked-in file itself. A widget that
// turns SAFE_FOR_TEMPLATES on must get markup with no {{ }} in it after the
// browser parses it again: GHSA-hrxw-jjj6-2g2j and GHSA-qm7q-q8h9-jg8q, both
// live in 3.4.17 (fixed in 3.5.0 and 3.4.18). That version can't fall behind
// the app's again is scripts/ci/bundled-libs.py's check.
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { beforeAll, describe, expect, it } from 'vitest'
import { ZEN_LIB_MANIFEST, zenLibResolve } from './zen-lib-loader'

type Purify = { version: string; sanitize(html: string, cfg?: object): string }
let purify: Purify

beforeAll(() => {
  const [key] = zenLibResolve(['dompurify@3']).keys
  const e = ZEN_LIB_MANIFEST.libs.find((l) => `${l.id}@${l.version}` === key)
  if (!e) throw new Error(`no row for ${String(key)}`)
  for (const f of e.files) (0, eval)(readFileSync(resolve(__dirname, '../../zen-lib', String(key), f.name), 'utf8'))
  purify = (window as unknown as { DOMPurify: Purify }).DOMPurify
  expect(purify.version).toBe(e.version)
})

/** The text a template engine would compile: the output, parsed again. */
function reparsed(html: string, cfg?: object): string {
  const el = document.createElement('div')
  el.innerHTML = purify.sanitize(html, cfg)
  return el.textContent ?? ''
}

describe("the widget library's DOMPurify", () => {
  const evil = "constructor.constructor('alert(1)')()"
  it.each([
    ['a nested form', `<form><div>{</form><form>{${evil}}</form>}`],
    ['orphaned end tags', `<b><i>}<x></x>}{</i>{${evil}}</b>}`],
    ['a plain expression', `<p>{{${evil}}}</p>`],
  ])('SAFE_FOR_TEMPLATES leaves no expression after a second parse: %s', (_name, html) => {
    expect(reparsed(html, { SAFE_FOR_TEMPLATES: true })).not.toMatch(/\{\{|\}\}/)
  })

  it('takes out what runs code, with no options (as k2-thread calls it)', () => {
    const el = document.createElement('div')
    el.innerHTML = purify.sanitize(
      '<img src=x onerror=alert(1)><script>alert(1)</script><a href="javascript:alert(1)">x</a><svg><script>alert(1)</script></svg><b>ok</b>',
    )
    expect(el.querySelector('script')).toBeNull()
    for (const n of Array.from(el.querySelectorAll('*'))) {
      expect(Array.from(n.attributes).filter((a) => /^on/i.test(a.name) || /^\s*javascript:/i.test(a.value))).toEqual([])
    }
    expect(el.querySelector('b')?.textContent).toBe('ok')
  })
})

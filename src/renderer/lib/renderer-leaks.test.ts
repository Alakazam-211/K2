// scripts/brand/renderer-leaks.mjs: the scan that keeps our names out of a
// partner brand's web bundle (tests/garden/renderer-partner-leaks.sh runs
// it on brand/xy's real build). These run it on small made-up bundles.

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { afterAll, describe, expect, it } from 'vitest'
// @ts-expect-error a plain .mjs script, no types
import { DEFAULT_ALLOW, jsStrings, readAllow, scan, wordsIn } from '../../../scripts/brand/renderer-leaks.mjs'

const scratch = mkdtempSync(join(tmpdir(), 'renderer-leaks-'))
afterAll(() => rmSync(scratch, { recursive: true, force: true }))

type Row = { kind: string; word: string; holds: string; why: string; n: number }
type Hit = { file: string; word: string; text: string; allowedBy: Row | null }

/** A bundle folder holding `files` (path → text). */
function bundle(name: string, files: Record<string, string>): string {
  const dir = join(scratch, name)
  for (const [p, text] of Object.entries(files)) {
    mkdirSync(resolve(dir, p, '..'), { recursive: true })
    writeFileSync(join(dir, p), text)
  }
  return dir
}

/** An allow file of `rows`. */
function allow(name: string, rows: string[]): Row[] {
  const f = join(scratch, `${name}.txt`)
  writeFileSync(f, ['# made up', ...rows, ''].join('\n'))
  return readAllow(f)
}

describe('the words', () => {
  it('finds k2.dev, Kessel and a bare K2, and not the names a program reads', () => {
    expect(wordsIn('Sign in to your k2.dev account')).toEqual(['k2.dev'])
    expect(wordsIn('pairing with alex.K2.DEV…')).toEqual(['k2.dev'])
    expect(wordsIn('Meet Kessel')).toEqual(['Kessel'])
    expect(wordsIn('This computer’s K2 server is busy')).toEqual(['K2'])
    expect(wordsIn("K2's own")).toEqual(['K2'])
    expect(wordsIn('Restore pre-K2 state')).toEqual(['K2'])
    for (const s of ['K2_PORT', 'K2Loader', 'KesselSheet', '.k2', 'k2-daemon', '/K2/', '@k2/server', 'k2.devices', 'mk2.dev', 'X-K2-Client-IP', 'K2-Upload-Size: 5', 'the K2:MANAGED block']) {
      expect(wordsIn(s), s).toEqual([])
    }
  })
})

describe('the strings a person may read', () => {
  it('reads literals, template parts and JSX text; not console calls, imports or property names', () => {
    const got = jsStrings([
      'const a = "Meet Kessel"',
      'console.warn("K2 log line")',
      'const o = { "K2": 1 }',
      'const t = `Pairing with ${sub}.k2.dev…`',
      'import("K2-chunk")',
      'const j = <p>Allow sending feedback to K2</p>',
    ].join('\n')).map((s: { text: string }) => s.text)
    expect(got).toContain('Meet Kessel')
    expect(got).toContain('.k2.dev…')
    expect(got.some((s: string) => s.includes('Allow sending feedback to K2'))).toBe(true)
    expect(got).not.toContain('K2 log line')
    expect(got).not.toContain('K2')
    expect(got).not.toContain('K2-chunk')
  })
})

describe('the scan', () => {
  const files = {
    'assets/App-abc.js': 'const a = "Sign in to k2.dev"; const b = "K2 Security Droid sample"',
    'assets/Help-x1.js': 'const c = "What K2 is"',
    'notices/LICENSE.js': 'const d = "K2 is MIT"',
    'index.html': '<html><head><title>Globex Desk</title></head><body><p>K2</p></body></html>',
  }

  it('fails a leak, takes a row\'s string or chunk, skips notices/, and reads the page', () => {
    const dir = bundle('one', files)
    const { hits, stale } = scan(dir, allow('one', [
      'debt\tK2\tK2 Security Droid\ta made-up sample',
      'debt\tK2\tfile:assets/Help-\tthe made-up help chunk',
    ])) as { hits: Hit[]; stale: Row[] }
    const leaks = hits.filter((h) => !h.allowedBy).map((h) => `${h.file} ${h.word} ${h.text}`)
    expect(leaks).toEqual(['assets/App-abc.js k2.dev Sign in to k2.dev', 'index.html K2 K2'])
    expect(hits.filter((h) => h.allowedBy).map((h) => h.allowedBy!.kind)).toEqual(['debt', 'debt'])
    expect(hits.some((h) => h.file.startsWith('notices/'))).toBe(false)
    expect(stale).toEqual([])
  })

  it('a row no string uses is stale', () => {
    const dir = bundle('two', { 'assets/App-abc.js': 'const a = "Globex Desk"' })
    const { hits, stale } = scan(dir, allow('two', ['code\tK2\tK2_SOMETHING\tgone'])) as { hits: Hit[]; stale: Row[] }
    expect(hits).toEqual([])
    expect(stale.map((r) => r.holds)).toEqual(['K2_SOMETHING'])
  })

  it('refuses a malformed row, and a chunk row that is not debt', () => {
    expect(() => allow('bad1', ['K2\tthree\tfields'])).toThrow(/not <kind><TAB><word>/)
    expect(() => allow('bad2', ['code\tK2\tfile:assets/App-\ta whole chunk as code'])).toThrow(/not <kind><TAB><word>/)
    expect(() => allow('bad3', ['debt\tk2\tx\tthe word is K2, not k2'])).toThrow(/not <kind><TAB><word>/)
  })

  it('the repo\'s allow file reads', () => {
    const rows = readAllow(DEFAULT_ALLOW) as Row[]
    expect(rows.length).toBeGreaterThan(0)
    for (const r of rows) expect(r.why.trim().length, r.holds).toBeGreaterThan(10)
  })
})

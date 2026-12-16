// The page that was Tunnel is Server handle, and the sign-in's name is the
// brand's (LOGIN_NAME), never the product's name plus "Connect". A source
// read of every renderer file: words a person sees, outside comments, a
// line and the next read together so a wrapped phrase is found too.
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'

const here = dirname(fileURLToPath(import.meta.url))
const renderer = join(here, '../..')

/** Every .ts/.tsx file under `dir` that isn't a test. */
function sources(dir: string): string[] {
  const out: string[] = []
  for (const name of readdirSync(dir)) {
    const path = join(dir, name)
    if (statSync(path).isDirectory()) out.push(...sources(path))
    else if (/\.tsx?$/.test(name) && !name.includes('.test.')) out.push(path)
  }
  return out
}

const isComment = (line: string) => /^\s*(\/\/|\*|\/\*|\{\/\*)/.test(line)

/**
 * The file's code lines (not comments only), with their numbers, each with
 * the next code line joined on, so a phrase wrapped across two lines reads
 * as one.
 */
function codeLines(path: string): Array<[number, string, string]> {
  const lines = readFileSync(path, 'utf8')
    .split('\n')
    .map((line, i): [number, string] => [i + 1, line])
    .filter(([, line]) => !isComment(line))
  return lines.map(([n, line], i): [number, string, string] => [n, line, `${line.trimEnd()} ${(lines[i + 1]?.[1] ?? '').trimStart()}`])
}

/** Ways a screen names the old page or the old setup step. */
const OLD_PAGE = [/→\s*Tunnel\b/, /\bTunnel\s*→/, /Open Tunnel\b/, /\bin Tunnel\b/, /(label|title): 'Tunnel'/, /'Tunnel'/, /"Tunnel"/, /`Tunnel`/, /Link your subdomain/]

/** The lines of `files` where `re` (one of) matches, the line or it and the next. */
function scan(files: string[], res: RegExp[]): string[] {
  const found: string[] = []
  for (const f of files) {
    for (const [n, line, joined] of codeLines(f)) {
      if (res.some((re) => re.test(line) || re.test(joined))) found.push(`${relative(renderer, f)}:${n}: ${line.trim()}`)
    }
  }
  return found
}

describe('guard: the Server handle page', () => {
  it('guard: no screen names the Tunnel page or the Link your subdomain step', () => {
    const files = sources(renderer)
    // A scan that finds nothing would pass vacuously.
    expect(files.length).toBeGreaterThan(500)
    expect(scan(files, OLD_PAGE)).toEqual([])
  })

  it('guard: the scan finds the old name quoted either way and wrapped across lines', () => {
    const lines = (text: string) => text.split('\n')
    const hit = (text: string) => {
      const ls = lines(text)
      return ls.some((line, i) => OLD_PAGE.some((re) => re.test(line) || re.test(`${line.trimEnd()} ${(ls[i + 1] ?? '').trimStart()}`)))
    }
    expect(hit(`label: "Tunnel",`)).toBe(true)
    expect(hit(`Settings → Network →\n  Tunnel`)).toBe(true)
    expect(hit(`Tunnel\n→ Advanced`)).toBe(true)
    expect(hit(`panel: 'tunnel',`)).toBe(false)
    expect(hit(`Settings → Network → Server handle`)).toBe(false)
  })

  it('guard: the nav, the page title and the search name all say Server handle', () => {
    expect(readFileSync(join(here, 'Settings.tsx'), 'utf8')).toContain("{ id: 'k2-connect', label: 'Server handle',")
    expect(readFileSync(join(here, 'searchManifest.ts'), 'utf8')).toContain("'k2-connect': 'Server handle',")
    expect(readFileSync(join(here, 'sections/K2ConnectSettingsShell.tsx'), 'utf8')).toContain("title: 'Server handle',")
  })
})

describe('guard: the sign-in is named by the brand', () => {
  it('guard: no screen builds the product name plus "Connect"; LOGIN_NAME says it', () => {
    const files = sources(renderer)
    expect(files.length).toBeGreaterThan(500)
    // Any name put in before " Connect" (`${PRODUCT_NAME}`, `${OLD}`, …).
    expect(scan(files, [/\$\{[\w.]+\}\s+Connect\b/])).toEqual([])
  })
})

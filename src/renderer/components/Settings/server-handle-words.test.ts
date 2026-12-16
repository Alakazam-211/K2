// The page that was Tunnel is Server handle, and the sign-in's name is the
// brand's (LOGIN_NAME), never the product's name plus "Connect". A source
// read: words a person sees, in the files that show them, outside comments.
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

/** The file's lines that aren't comments only, with their numbers. */
function codeLines(path: string): Array<[number, string]> {
  return readFileSync(path, 'utf8')
    .split('\n')
    .map((line, i): [number, string] => [i + 1, line])
    .filter(([, line]) => !/^\s*(\/\/|\*|\/\*|\{\/\*)/.test(line))
}

/** Ways a screen names the old page or the old setup step. */
const OLD_PAGE = [/→ Tunnel\b/, /Open Tunnel\b/, /\bin Tunnel\b/, /(label|title): 'Tunnel'/, /'Tunnel'/, /Link your subdomain/]

/** Where the page's name, its links and the setup step are shown. */
const SHOWN = [
  here,
  join(renderer, 'components/AgentIdentity'),
  join(renderer, 'components/AgentPanel'),
  join(renderer, 'components/Help'),
  join(renderer, 'components/SetupChecklist'),
  join(renderer, 'lib/tours'),
  join(renderer, 'lib/federation.ts'),
  join(renderer, 'lib/published-subdomains.ts'),
]

describe('guard: the Server handle page', () => {
  it('guard: no screen names the Tunnel page or the Link your subdomain step', () => {
    const files = SHOWN.flatMap((p) => (statSync(p).isDirectory() ? sources(p) : [p]))
    // A scan that finds nothing would pass vacuously.
    expect(files.length).toBeGreaterThan(100)
    const found: string[] = []
    for (const f of files) {
      for (const [n, line] of codeLines(f)) {
        if (OLD_PAGE.some((re) => re.test(line))) found.push(`${relative(renderer, f)}:${n}: ${line.trim()}`)
      }
    }
    expect(found).toEqual([])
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
    const found: string[] = []
    for (const f of files) {
      for (const [n, line] of codeLines(f)) {
        if (/\{PRODUCT_NAME\} Connect\b/.test(line)) found.push(`${relative(renderer, f)}:${n}: ${line.trim()}`)
      }
    }
    expect(found).toEqual([])
  })
})

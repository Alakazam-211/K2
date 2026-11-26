// Copy rules for the Compliance UI: no product name in a UI string, the
// deny-list, and neutral names in the fixtures. A source scan: every string
// literal, template part and JSX text in the Compliance UI files, read with
// the TypeScript parser so comments and identifiers don't count.

import { describe, expect, it } from 'vitest'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const here = dirname(fileURLToPath(import.meta.url))
const renderer = join(here, '../../../..')

/** The Compliance UI files: this folder (not its tests) and the glyphs. */
function uiFiles(): string[] {
  const own = readdirSync(here)
    .filter((f) => /\.tsx?$/.test(f) && !f.includes('.test.'))
    .map((f) => join(here, f))
  return [...own, join(renderer, 'components/AgentStatus/ComplianceStatusGlyphs.tsx')]
}

interface Literal {
  file: string
  line: number
  text: string
}

/** Every string a file could show: literals, template parts, JSX text. */
function literalsOf(file: string, source = readFileSync(file, 'utf8')): Literal[] {
  const sf = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, file.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const out: Literal[] = []
  const add = (node: ts.Node, text: string): void => {
    // Blank text, and SVG geometry (path data, lengths), aren't copy.
    if (!text.trim() || GEOMETRY.test(text)) return
    out.push({ file: relative(renderer, file), line: sf.getLineAndCharacterOfPosition(node.getStart()).line + 1, text })
  }
  const visit = (node: ts.Node): void => {
    // Module paths aren't shown to anyone.
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) return
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) add(node, node.text)
    else if (ts.isTemplateHead(node) || ts.isTemplateMiddle(node) || ts.isTemplateTail(node)) add(node, node.text)
    else if (ts.isJsxText(node)) add(node, node.text)
    ts.forEachChild(node, visit)
  }
  visit(sf)
  return out
}

const PRODUCT_LITERAL = /\bK[25]\b/

/** SVG path data and plain numbers: drawing, not words. */
const GEOMETRY = /^\s*[MLHVCSQTAZmlhvcsqtaz][\d\s.,MLHVCSQTAZmlhvcsqtaz-]*$/

const DENY: RegExp[] = [
  /\bcompliant\b/i,
  /\bcertified\b/i,
  /\bcertification\b/i,
  /\bguaranteed\b/i,
  /\bworks today\b/i,
  /\bplanned\b/i,
  /\bcoming\b/i,
  /\bwill arrive\b/i,
  /\barrive\b/i,
  /\barrives\b/i,
  /\bships\b/i,
  /\bsoon\b/i,
  /\bSOC 2 ready\b/i,
  /\baudit-ready\b/i,
  /\battest\b/i,
  /\bR[01]\b/,
  // A release number like 0.47 or 0.46.18.
  /\b0\.\d{2}(\.\d+)?\b|\b\d+\.\d+\.\d+\b/,
]

function denied(text: string): RegExp | null {
  return DENY.find((re) => re.test(text)) ?? null
}

describe('no product name in Compliance UI strings', () => {
  const files = uiFiles()

  it('scans the files it should (a scan of nothing would pass)', () => {
    const names = files.map((f) => relative(here, f))
    for (const f of ['ReportCard.tsx', 'EvidenceDrawer.tsx', 'ComplianceSection.tsx', 'ComplianceHomeChip.tsx', 'compliance-copy.ts', 'FixLine.tsx']) {
      expect(names).toContain(f)
    }
    const all = files.flatMap((f) => literalsOf(f))
    expect(all.length).toBeGreaterThan(150)
    // The scan sees JSX text and template parts as well as plain strings.
    expect(all.some((l) => l.text === 'SOC 2 report card')).toBe(true)
    expect(all.some((l) => l.text.startsWith(' SOC 2 readiness, '))).toBe(true)
  })

  it('no string literal or JSX text spells "K2" or "K5"; the name comes from PRODUCT_NAME', () => {
    const hits = files.flatMap((f) => literalsOf(f)).filter((l) => PRODUCT_LITERAL.test(l.text))
    expect(hits).toEqual([])
    expect(readFileSync(join(here, 'compliance-copy.ts'), 'utf8')).toContain("import { PRODUCT_NAME } from '@/lib/brand'")
  })

  it('the scan catches a literal (the rule bites)', () => {
    expect(GEOMETRY.test('M8.75 12.25 L11 14.5')).toBe(true)
    expect(GEOMETRY.test('Run K2 checks')).toBe(false)
    const planted = literalsOf('planted.tsx', 'const a = "Run K2 checks"\nconst b = <p>About K5</p>\nconst c = `on ${x} K2`')
    expect(planted.filter((l) => PRODUCT_LITERAL.test(l.text)).map((l) => l.line)).toEqual([1, 2, 3])
  })
})

describe('deny-list (Compliance UI strings)', () => {
  it('no UI string uses a denied word or a release promise', () => {
    const hits = uiFiles()
      .flatMap((f) => literalsOf(f))
      .filter((l) => denied(l.text))
      .map((l) => `${l.file}:${l.line} ${l.text}`)
    expect(hits).toEqual([])
  })

  it('no "Audit" in a name: the nav label, page title and tabs', async () => {
    const copy = await import('./compliance-copy')
    // Whole word, as the deny-list matches: the tab "Auditors" names who it's for.
    for (const name of [copy.COMPLIANCE_PAGE_TITLE, ...Object.values(copy.COMPLIANCE_TAB_LABEL)]) expect(name).not.toMatch(/\baudit\b/i)
  })

  it('whole words: "SOC 2 readiness" is allowed; a planted promise is caught', () => {
    expect(denied('SOC 2 readiness: 3 gaps')).toBeNull()
    expect(denied('Vendor reviews arrive later.')).not.toBeNull()
    expect(denied('Vendor reviews in R1.')).not.toBeNull()
    expect(denied('Available from 0.47.')).not.toBeNull()
    expect(denied('0.46.18')).not.toBeNull()
    expect(GEOMETRY.test('0.47')).toBe(false)
  })
})

const FIXTURES = join(here, '__fixtures__')

/** The sample people the fixtures may name; anyone else is a slip. */
const SAMPLE_LOGINS = ['alex', 'sam', 'dana']

/** Every value under `key`, at any depth. */
function valuesOf(value: unknown, key: string, out: unknown[] = []): unknown[] {
  if (Array.isArray(value)) for (const v of value) valuesOf(v, key, out)
  else if (value && typeof value === 'object') {
    for (const [k, v] of Object.entries(value)) {
      if (k === key) out.push(v)
      valuesOf(v, key, out)
    }
  }
  return out
}

/** The names of every `login` line, at any depth. */
function loginNames(value: unknown, out: string[] = []): string[] {
  if (Array.isArray(value)) for (const v of value) loginNames(v, out)
  else if (value && typeof value === 'object') {
    const o = value as Record<string, unknown>
    if (o.subjectKind === 'login' && typeof o.subjectName === 'string') out.push(o.subjectName)
    for (const v of Object.values(o)) loginNames(v, out)
  }
  return out
}

function strings(value: unknown, out: string[] = []): string[] {
  if (typeof value === 'string') out.push(value)
  else if (Array.isArray(value)) for (const v of value) strings(v, out)
  else if (value && typeof value === 'object') for (const v of Object.values(value)) strings(v, out)
  return out
}

describe('fixtures copy', () => {
  const files = readdirSync(FIXTURES).filter((f) => f.endsWith('.json'))

  it('has every dev fixture, plus the off ones', () => {
    expect([...files].sort()).toEqual(
      ['expected-current-build', 'failed-collector', 'member', 'member-no-agents', 'never-run', 'off', 'off-with-on-demand-result', 'running', 'stale'].map((n) => `${n}.json`).sort(),
    )
  })

  it.each(files)('%s: neutral names, no denied words, no product name in shown text', (f) => {
    const raw = readFileSync(join(FIXTURES, f), 'utf8')
    const body = JSON.parse(raw) as { card: unknown; onDemand?: unknown }
    // One sample server name, and logins only from the sample people.
    expect(new Set(valuesOf(body, 'server'))).toEqual(new Set(['server-01']))
    for (const name of loginNames(body)) expect(SAMPLE_LOGINS).toContain(name)
    const shown = strings([body.card, body.onDemand ?? null])
    expect(shown.filter((s) => denied(s))).toEqual([])
    expect(shown.filter((s) => PRODUCT_LITERAL.test(s))).toEqual([])
  })

  it('every gap in every fixture has a fix', () => {
    for (const f of files) {
      const body = JSON.parse(readFileSync(join(FIXTURES, f), 'utf8')) as { card: { areas: Array<{ checks: Array<{ id: string; status: string; fix: string | null }> }> } }
      for (const a of body.card.areas) for (const c of a.checks) if (c.status === 'gap') expect(c.fix, `${f} ${c.id}`).toBeTruthy()
    }
  })
})

#!/usr/bin/env node
// What a partner brand's web bundle shows names that brand only: no k2.dev,
// no Kessel and no bare K2 in a string a person can read.
//
//   node scripts/brand/renderer-leaks.mjs <bundle dir> [--allow FILE] [--list]
//
// Every .js file under the bundle dir (out/web/app/<version>/, less its
// notices/ folder: the licence texts) is parsed as JavaScript
// (TypeScript's parser, a dependency already), and every string in it is
// read: string literals, template parts and JSX text. Strings that are
// only a program's are left out: the arguments of console.* calls, import
// and export specifiers, and property names. index.html is read too: its
// <title> and the text and attribute values outside its scripts.
//
// The words, each a whole word (so K2Loader, K2_PORT, .k2, k2-daemon and
// KesselSheet are not hits):
//   k2.dev   in any case, or a name under it
//   Kessel   our server agent's name and our crate family's
//   K2       the product's name, bare (not after . $ / @ or a letter or
//            digit, not before a letter, digit or _; after a dash it is a
//            word glued to another, pre-K2, which a person still reads;
//            not a header or marker name a program reads: X-K2-…,
//            K2-Upload-…, K2:MANAGED)
//
// The allow file (default scripts/brand/renderer-leaks-allow.txt) holds
// one row per reviewed string:
//   <kind><TAB><word><TAB><text the string holds><TAB><why>
// kind is code (a string only a program reads: a key, a script or a style
// sheet's source, a name another program matches), notice (a licence or
// attribution text, kept word for word) or debt (a string a person can
// read that still names us: a known leak, listed until it is fixed, never
// let through quietly). A hit is taken by the first row whose word it is
// and whose text its string holds. A debt row's text may instead be
// file:<path prefix> (a chunk of the bundle, as assets/HelpExplorer-): it
// takes every hit of its word in that chunk, for a chunk that is one family
// of text (the CLI's own pages, a sample's notes). A row no hit uses is
// stale and fails the run, so the file only shrinks.
//
// --list prints every hit, the taken ones too ("code: ...", "notice: ...",
// "debt: ..."). The last line counts them. Exit 0 when every hit is taken
// by a row and no row is stale, 1 otherwise, 2 for a usage error.

import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..')
export const DEFAULT_ALLOW = join(ROOT, 'scripts/brand/renderer-leaks-allow.txt')

/** The words, each with its pattern (global, for every place in a string). */
export const WORDS = {
  'k2.dev': /(?<![a-z0-9-])k2\.dev(?![a-z0-9-])/gi,
  Kessel: /(?<![A-Za-z0-9_$])Kessel(?![A-Za-z0-9_$])/g,
  K2: /(?<![A-Za-z0-9_.$/@])(?<!X-)K2(?![A-Za-z0-9_]|-[A-Z]|:[A-Z])/g,
}

/** The words `text` holds. */
export function wordsIn(text) {
  return Object.keys(WORDS).filter((w) => {
    WORDS[w].lastIndex = 0
    return WORDS[w].test(text)
  })
}

/** Whether `node` is an argument of a console.* call. */
function inConsoleCall(node) {
  for (let n = node.parent; n; n = n.parent) {
    if (ts.isCallExpression(n)) {
      const callee = n.expression
      if (ts.isPropertyAccessExpression(callee) && ts.isIdentifier(callee.expression) && callee.expression.text === 'console') return true
    }
    if (ts.isFunctionLike(n) || ts.isBlock(n)) return false
  }
  return false
}

/** Whether a string node is a program's name, not text: a module
 *  specifier, a property name, or an element access key. */
function isProgramName(node) {
  const p = node.parent
  if (!p) return false
  if (ts.isImportDeclaration(p) || ts.isExportDeclaration(p) || ts.isImportTypeNode?.(p)) return true
  if (ts.isCallExpression(p) && p.expression.kind === ts.SyntaxKind.ImportKeyword) return true
  if ((ts.isPropertyAssignment(p) || ts.isMethodDeclaration(p) || ts.isPropertyDeclaration(p)) && p.name === node) return true
  if (ts.isElementAccessExpression(p) && p.argumentExpression === node) return true
  return false
}

/** The strings of one JavaScript text a person may read: [{ text, line }]. */
export function jsStrings(text, name = 'bundle.js') {
  const sf = ts.createSourceFile(name, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.JS)
  const out = []
  const visit = (node) => {
    const k = node.kind
    let s = null
    if (k === ts.SyntaxKind.StringLiteral || k === ts.SyntaxKind.NoSubstitutionTemplateLiteral) s = node.text
    else if (k === ts.SyntaxKind.TemplateHead || k === ts.SyntaxKind.TemplateMiddle || k === ts.SyntaxKind.TemplateTail) s = node.text
    else if (k === ts.SyntaxKind.JsxText) s = node.text
    if (s !== null && s.trim() && !isProgramName(node) && !inConsoleCall(node)) {
      out.push({ text: s, line: sf.getLineAndCharacterOfPosition(node.getStart(sf)).line + 1 })
    }
    ts.forEachChild(node, visit)
  }
  visit(sf)
  return out
}

/** The strings of a page a person may read: its text and attribute values
 *  outside <script> and <style>. */
export function htmlStrings(html) {
  const body = html.replace(/<script[\s\S]*?<\/script>/gi, '').replace(/<style[\s\S]*?<\/style>/gi, '').replace(/<!--[\s\S]*?-->/g, '')
  const out = []
  for (const m of body.matchAll(/>([^<]+)</g)) if (m[1].trim()) out.push({ text: m[1].trim(), line: 0 })
  for (const m of body.matchAll(/\s[a-z-]+="([^"]*)"/gi)) if (m[1].trim()) out.push({ text: m[1], line: 0 })
  return out
}

/** The kinds of allow row. */
export const KINDS = ['code', 'notice', 'debt']

/** The allow file's rows: [{ kind, word, holds, why, n }]. */
export function readAllow(file) {
  const rows = []
  readFileSync(file, 'utf8').split('\n').forEach((line, i) => {
    if (!line.trim() || line.startsWith('#')) return
    const parts = line.split('\t')
    if (parts.length !== 4 || !KINDS.includes(parts[0]) || !(parts[1] in WORDS) || !parts[2] || !parts[3].trim() ||
      (parts[2].startsWith('file:') && (parts[0] !== 'debt' || parts[2].length < 6))) {
      throw new Error(`${relative(ROOT, file)}:${i + 1}: not <kind><TAB><word><TAB><text><TAB><why> (kinds: ${KINDS.join(', ')}; words: ${Object.keys(WORDS).join(', ')})`)
    }
    rows.push({ kind: parts[0], word: parts[1], holds: parts[2], why: parts[3], n: i + 1 })
  })
  return rows
}

/** Every .js and .html file under `dir`, less notices/. */
function bundleFiles(dir) {
  const out = []
  const walk = (d) => {
    for (const e of readdirSync(d).sort()) {
      const p = join(d, e)
      if (statSync(p).isDirectory()) {
        if (relative(dir, p) !== 'notices') walk(p)
      } else if (/\.(m?js|html)$/.test(e)) out.push(p)
    }
  }
  walk(dir)
  return out
}

/** The hits in the bundle at `dir`: [{ file, line, word, text, allowedBy }],
 *  and the stale allow rows. */
export function scan(dir, allow) {
  const hits = []
  const used = new Set()
  for (const file of bundleFiles(dir)) {
    const text = readFileSync(file, 'utf8')
    const rel = relative(dir, file)
    const strings = file.endsWith('.html') ? htmlStrings(text) : jsStrings(text, file)
    for (const s of strings) {
      for (const word of wordsIn(s.text)) {
        const row = allow.find((r) => r.word === word && (r.holds.startsWith('file:') ? rel.startsWith(r.holds.slice(5)) : s.text.includes(r.holds)))
        if (row) used.add(row)
        hits.push({ file: rel, line: s.line, word, text: s.text, allowedBy: row ?? null })
      }
    }
  }
  return { hits, stale: allow.filter((r) => !used.has(r)) }
}

function main(argv) {
  const args = argv.slice(2)
  let dir = ''
  let allowFile = DEFAULT_ALLOW
  let list = false
  while (args.length) {
    const a = args.shift()
    if (a === '--allow') allowFile = args.shift() ?? ''
    else if (a === '--list') list = true
    else if (!dir && !a.startsWith('-')) dir = a
    else {
      console.error(`renderer-leaks: unknown argument ${a}`)
      return 2
    }
  }
  if (!dir || !existsSync(dir) || !allowFile) {
    console.error('usage: renderer-leaks.mjs <bundle dir> [--allow FILE] [--list]')
    return 2
  }
  const { hits, stale } = scan(dir, readAllow(allowFile))
  const short = (t) => JSON.stringify(t.length > 200 ? `${t.slice(0, 200)}…` : t)
  const leaks = hits.filter((h) => !h.allowedBy)
  for (const h of list ? hits : leaks) {
    console.log(`${h.allowedBy ? h.allowedBy.kind : 'leak'}: ${h.word}: ${h.file}:${h.line}: ${short(h.text)}`)
  }
  for (const r of stale) console.log(`stale: allow row ${r.n} (${r.kind} ${r.word}, ${JSON.stringify(r.holds)}): no string holds it now; take it out`)
  const counts = Object.keys(WORDS).map((w) => `${w} ${leaks.filter((h) => h.word === w).length}`).join(', ')
  const taken = (k) => hits.filter((h) => h.allowedBy?.kind === k).length
  console.log(`renderer-leaks: ${leaks.length} new leak(s) (${counts}); taken: ${taken('code')} code, ${taken('notice')} notice, ${taken('debt')} debt; ${stale.length} stale row(s)`)
  return leaks.length || stale.length ? 1 : 0
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) process.exit(main(process.argv))

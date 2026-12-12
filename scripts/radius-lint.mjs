// Radius lint: corner sizes written as numbers instead of read from a role.
//
// Every corner in the app should read a radius role (var(--radius-box) and
// the rest, styles/<id>/tokens.json), so the Corners setting and a token edit
// move it. This finds the ones that don't, per file:
//   - Tailwind classes with a fixed size: rounded, rounded-lg, rounded-[12px]
//     (rounded-full, rounded-none, rounded-<role> and rounded-[var(...)] are fine);
//   - border-radius (and its longhands) in CSS, and in CSS written in TS strings;
//   - borderRadius (and its longhands) in JS, a ternary's numbers included;
//   - clip-path: inset(... round <size>);
//   - a custom property named *-radius or *-r set to a size (--x-radius: 14px).
// Allowed everywhere: anything that reads a var(), 0, a full round (50%,
// 999px and up) and inherit. Comments are not counted. Gardens theme
// themselves, so components/Zen/, lib/zen/ and zen-lib/ are not scanned.
//
// styles/radius-allowlist.json lists the files that still have such corners,
// each with a count and a reason. A count may only go down; a file not on the
// list may have none. scripts/check-style-lint.mjs runs this as its `radius`
// category.

import { readFileSync, readdirSync, statSync } from 'node:fs'
import { join, relative } from 'node:path'
import ts from 'typescript'

export const RADIUS_ALLOWLIST_FILE = 'styles/radius-allowlist.json'

/** Why a file may keep fixed corners. */
export const RADIUS_REASONS = {
  mark: 'a 1-3px mark (find hits, gutters, scrubbers, bars), not a corner the Corners setting should move',
  art: 'drawn art (a logo, a device frame), sized with its picture',
  debug: 'a debug overlay, never shown to people',
  later: 'not moved onto a role yet: due in the next round',
}

const SCAN_DIRS = ['src/renderer']
const EXEMPT_PREFIXES = [
  'src/renderer/components/Zen/',
  'src/renderer/lib/zen/',
  'src/renderer/zen-lib/',
  'src/renderer/public/',
]
/** The role names Tailwind knows (globals.css, @theme inline reference). */
const ROLE_CLASSES = new Set([
  'box', 'panel', 'dialog', 'menu', 'field', 'field-multiline', 'control', 'selector', 'tab', 'cell',
  'bubble', 'thread', 'pill', 'badge', 'status', 'avatar', 'full', 'none', 'inner',
])

/** Blank every comment. TS sources go through the real parser, so http:// in a
 *  string, // in JSX text and a quote inside a regex can't confuse it. */
export function stripComments(src, path) {
  if (path.endsWith('.css')) return src.replace(/\/\*[\s\S]*?\*\//g, ' ')
  if (!src.includes('//') && !src.includes('/*')) return src
  const kind = path.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS
  const file = ts.createSourceFile(path, src, ts.ScriptTarget.Latest, false, kind)
  const trivia = []
  const visit = (node) => {
    if (ts.isJSDoc(node)) return
    const kids = node.getChildren(file)
    if (kids.length > 0) {
      kids.forEach(visit)
      return
    }
    const start = node.getStart(file)
    if (start > node.pos) trivia.push([node.pos, start])
  }
  visit(file)
  let out = ''
  let at = 0
  for (const [from, to] of trivia) {
    out += src.slice(at, from) + ' '
    at = to
  }
  return out + src.slice(at)
}

/** Whether one radius value is a fixed size. Reading any var() is fine (it
 *  derives from something); so are 0, a full round and the CSS keywords. */
export function isRadiusLiteral(raw) {
  let v = String(raw).trim()
  v = v.replace(/^['"`]/, '').replace(/['"`]$/, '').replace(/!important\s*$/, '').trim()
  v = v.replace(/\$\{[^}]*\}/g, ' ')
  if (v === '' || /var\(/.test(v)) return false
  for (const tok of v.split(/[\s/]+/)) {
    if (!tok) continue
    if (/^(inherit|initial|unset|revert|revert-layer|none)$/.test(tok)) continue
    const m = /^(-?\d*\.?\d+)(px|rem|em|%)?$/.exec(tok)
    if (m) {
      const n = parseFloat(m[1])
      if (n === 0) continue
      if (m[2] === '%' && n >= 50) continue
      if ((m[2] === undefined || m[2] === 'px') && n >= 999) continue
      return true
    }
    if (/\d/.test(tok)) return true
  }
  return false
}

/** The JS expression after `borderRadius:` (to the next top-level , } ; ) or line end). */
function readExpression(code, from) {
  let depth = 0
  let quote = null
  let i = from
  for (; i < code.length; i++) {
    const ch = code[i]
    if (quote) {
      if (ch === '\\') i++
      else if (ch === quote) quote = null
      continue
    }
    if (ch === "'" || ch === '"' || ch === '`') quote = ch
    else if (ch === '(' || ch === '[' || ch === '{') depth++
    else if (ch === ')' || ch === ']' || ch === '}') {
      if (depth === 0) break
      depth--
    } else if (depth === 0 && (ch === ',' || ch === ';' || ch === '\n')) break
  }
  return code.slice(from, i)
}

/** A JS radius expression: any string in it that's a fixed size, or a bare
 *  number other than 0 and a full round (a ternary's `zen ? 8 : 0`). */
function isExpressionLiteral(expr) {
  const strings = []
  const rest = expr.replace(/'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*"|`(?:[^`\\]|\\.)*`/g, (s) => {
    strings.push(s)
    return ' '
  })
  if (strings.some((s) => isRadiusLiteral(s))) return true
  for (const m of rest.matchAll(/(?<![\w.$])(\d*\.?\d+)(?![\w$.])/g)) {
    const n = parseFloat(m[1])
    if (n !== 0 && n < 999) return true
  }
  return false
}

/** One CSS value (after the colon): a quoted string, or up to ; } or line end. */
function readCssValue(code, from) {
  const q = code[from]
  if (q === "'" || q === '"') {
    const end = code.indexOf(q, from + 1)
    return end < 0 ? code.slice(from) : code.slice(from, end + 1)
  }
  const m = /^[^;}\n"'`]*/.exec(code.slice(from))
  return m ? m[0] : ''
}

const PRE = '(?:^|[\\s"\'`:!{])'
const POST = '(?=[\\s"\'`}!]|$)'
const CORNER = '(?:-(?:t|r|b|l|s|e|ss|se|ee|es|tl|tr|br|bl))?'
const ROUNDED_RE = new RegExp(`${PRE}rounded${CORNER}(?:-(\\[[^\\]\\s]*\\]|[a-z0-9][a-z0-9-]*))?${POST}`, 'g')
/** A keywords array of plain quoted words: `keywords: ['a', "b"]`. */
const KEYWORDS_RE = /\bkeywords\s*:\s*\[(?:\s*(?:'[^'\n]*'|"[^"\n]*")\s*,?)*\s*\]/g
const CSS_RADIUS_RE = /(?<![\w-])border(?:-(?:top|bottom|start|end)-(?:left|right|start|end))?-radius['"]?\s*:\s*/g
const JS_RADIUS_RE = /\bborder(?:Top|Bottom|Start|End)?(?:Left|Right|Start|End)?Radius\s*(?::|=(?!=))\s*/g
const CUSTOM_RE = /(?<![\w-])(--[\w-]*(?:radius|-r))(?![\w-])['"]?\s*:\s*/g
const CLIP_RE = /(?<![\w-])(?:clip-path|clipPath)['"]?\s*:\s*/g

/** Each fixed-size radius in comment-free code: [index, text]. */
export function radiusSites(code) {
  const sites = []
  // A search entry's keywords (keywords: ['round', 'rounded']) are words people
  // type, not classes.
  const keywordSpans = Array.from(code.matchAll(KEYWORDS_RE), (k) => [k.index, k.index + k[0].length])
  for (const m of code.matchAll(ROUNDED_RE)) {
    // A CSS attribute selector ([class*="rounded"]) names the class, it isn't one.
    if (/[*^~|$]=$/.test(code.slice(Math.max(0, m.index - 2), m.index)) && /^['"]/.test(m[0])) continue
    if (keywordSpans.some(([from, to]) => m.index >= from && m.index < to)) continue
    const suffix = m[1]
    let literal
    if (suffix === undefined) literal = true
    else if (suffix.startsWith('[')) literal = isRadiusLiteral(suffix.slice(1, -1).replace(/_/g, ' '))
    else if (/^(xs|sm|md|lg|xl|2xl|3xl|4xl)$/.test(suffix)) literal = true
    else literal = false
    if (literal) sites.push([m.index, m[0].trim()])
  }
  for (const m of code.matchAll(CSS_RADIUS_RE)) {
    const value = readCssValue(code, m.index + m[0].length)
    if (isRadiusLiteral(value)) sites.push([m.index, `${m[0]}${value}`.trim()])
  }
  for (const m of code.matchAll(JS_RADIUS_RE)) {
    const expr = readExpression(code, m.index + m[0].length)
    if (isExpressionLiteral(expr)) sites.push([m.index, `${m[0]}${expr}`.trim()])
  }
  for (const m of code.matchAll(CUSTOM_RE)) {
    const value = readCssValue(code, m.index + m[0].length)
    if (isRadiusLiteral(value)) sites.push([m.index, `${m[0]}${value}`.trim()])
  }
  for (const m of code.matchAll(CLIP_RE)) {
    const value = readCssValue(code, m.index + m[0].length)
    const round = /\bround\s+(.*)$/.exec(value.replace(/\)\s*['"`]?\s*$/, ''))
    if (round && isRadiusLiteral(round[1])) sites.push([m.index, `${m[0]}${value}`.trim()])
  }
  return sites.sort((a, b) => a[0] - b[0])
}

/** Fixed-size radii in one source file (comments removed first). */
export function countRadius(src, path) {
  return radiusSites(stripComments(src, path)).length
}

function* walk(dir) {
  for (const entry of readdirSync(dir)) {
    if (entry === 'node_modules') continue
    const full = join(dir, entry)
    if (statSync(full).isDirectory()) yield* walk(full)
    else if (/\.(tsx?|css)$/.test(entry) && !/\.(test|wktest)\.tsx?$/.test(entry) && !/\.generated\./.test(entry)) yield full
  }
}

/** The files the lint reads: the renderer (no Gardens, tests, vendored or
 *  generated code) and each style's overrides.css. Repo-relative paths. */
export function radiusFiles(root) {
  const out = []
  for (const d of SCAN_DIRS) {
    for (const f of walk(join(root, d))) {
      const rel = relative(root, f).split('\\').join('/')
      if (!EXEMPT_PREFIXES.some((p) => rel.startsWith(p))) out.push(rel)
    }
  }
  for (const s of readdirSync(join(root, 'styles'))) {
    const p = join(root, 'styles', s, 'overrides.css')
    try {
      if (statSync(p).isFile()) out.push(`styles/${s}/overrides.css`)
    } catch {
      /* a style without overrides */
    }
  }
  return out.sort()
}

/** { file: count } for every file with a fixed-size radius. */
export function scanRadius(root) {
  const counts = {}
  for (const rel of radiusFiles(root)) {
    const n = countRadius(readFileSync(join(root, rel), 'utf8'), rel)
    if (n > 0) counts[rel] = n
  }
  return counts
}

export function readRadiusAllowlist(root) {
  return JSON.parse(readFileSync(join(root, RADIUS_ALLOWLIST_FILE), 'utf8'))
}

/** Counts against the allowlist: what fails (new or grown), what improved,
 *  and entries that are malformed. */
export function checkRadius(counts, allowlist) {
  const files = allowlist?.files ?? {}
  const failures = []
  const improved = []
  for (const [file, entry] of Object.entries(files)) {
    if (!entry || typeof entry.count !== 'number' || entry.count < 1) failures.push(`${file}: an allowlist entry needs a count of 1 or more`)
    if (!entry || !(entry.reason in RADIUS_REASONS)) failures.push(`${file}: an allowlist entry needs a reason (${Object.keys(RADIUS_REASONS).join(', ')})`)
  }
  for (const [file, n] of Object.entries(counts)) {
    const allowed = files[file]?.count ?? 0
    if (n > allowed) failures.push(`${file}: ${n} fixed corner sizes (allowed ${allowed}): read a radius role (var(--radius-box) and the rest) instead`)
    else if (n < allowed) improved.push(file)
  }
  for (const file of Object.keys(files)) if (!(file in counts)) improved.push(file)
  return { failures, improved }
}

/** The allowlist ratcheted down to today's counts: lower counts, drop files at
 *  0. Never raises a count or adds a file (that's a hand edit with a reason). */
export function tightenRadiusAllowlist(counts, allowlist) {
  const files = {}
  for (const [file, entry] of Object.entries(allowlist?.files ?? {})) {
    const n = Math.min(entry.count, counts[file] ?? 0)
    if (n > 0) files[file] = { ...entry, count: n }
  }
  return { ...allowlist, files }
}

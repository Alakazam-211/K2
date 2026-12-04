// Every hover tip goes through "Show hover tips" (lib/tip.ts). A guard on the
// renderer's source, with TypeScript's parser, over every non-test .ts and
// .tsx under src/renderer:
// - a `title` on a host element (a lowercase JSX tag) must be `tip(...)`,
//   or be on the host allow list below with its reason;
// - an SVG `<title>` element must sit behind `tipsShown && ...`;
// - code that sets a title by hand (`x.title = ...`, `setAttribute('title',
//   ...)`, a CodeMirror `attributes: { title }`) must pass a `tip` read
//   from tipNow(), or be on the allow list below with its reason.
// A `title` prop on a component isn't checked here: it is often a heading.
// A component that puts its prop on its own element wraps it there.

import { describe, expect, it } from 'vitest'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')

/** `file: left side` of a title set by hand that is not a hover tip. */
const ALLOWED: Record<string, string> = {
  'App.tsx: document.title': 'the window title, not a hover tip',
  'web/page-title.ts: document.title': 'the browser tab title, not a hover tip',
  'shims/tauri-window.ts: document.title': 'the browser tab title, not a hover tip',
  'stores/tabs-builders.ts: next.title': 'tab data, not an element',
  'lib/link-preview.ts: out.title': 'link preview data, not an element',
  'lib/link-preview-compose.ts: out.title': 'link preview data, not an element',
  'components/BrowserPane/BrowserPane.tsx: meta.title': 'page data from the browser pane, not an element',
  'components/Wiki/wiki-graph-data.ts: node.title': 'graph node data; the graph draws its own labels and its hover label is off',
  'dev/room-frame-probe.ts: f.title': "a dev-only probe frame's name",
  'dev/zen-spike-s0.ts: frame.title': "a dev-only spike frame's name",
  'lib/cut-off-title.ts: el.title': "a cut-off label's full text, shown whatever the setting: information, not a hint",
}

/** `file: <tag title={...}>` of a host element's title that is not a hover
 *  tip, so it shows whatever the setting. */
const ALLOWED_HOST: Record<string, string> = {
  'components/TabBar/TabBar.tsx: <div title={tab.title}>': "a name, not a hint: an icon-only tab's only readable name",
  'components/TopBar/PageTab.tsx: <button title={tip(title) ?? ariaLabel}>': "a name, not a hint: an icon-only page tab's name when tips are off",
  "components/TabBar/TabBar.tsx: <div title={kind === 'design' ? 'Design' : 'Mobile'}>": "a name, not a hint: the pinned Design or Mobile tab draws only an icon",
  'components/FileTree/MiddleEllipsisName.tsx: <span title={fullName}>': 'a name cut down in code: the full name, whatever the setting, while the text shows only part of it',
  'components/FileTree/FileTree.tsx: <div title={short !== dirPath ? dirPath : tip(dirPath)}>': 'a path cut down in code: the full path, whatever the setting, while the text shows only part of it',
  'components/Settings/sections/ProjectsSection.tsx: <div title={wt.path.length > 50 ? wt.path : tip(wt.path)}>': 'a path cut down in code: the full path, whatever the setting, while the text shows only its end',
  'components/Projects/ProjectSettings.tsx: <span title={short !== path ? path : tip(path)}>': 'a path cut down in code (~ for home): the full path, whatever the setting',
}

function walk(dir: string, out: string[]): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) {
      if (e.name !== 'node_modules' && e.name !== 'test' && e.name !== '__tests__') walk(p, out)
    } else if (/\.tsx?$/.test(e.name) && !/\.d\.ts$/.test(e.name) && !/\.(test|mstest|wktest|perf)\.tsx?$/.test(e.name)) out.push(p)
  }
  return out
}

function isTipCall(e: ts.Expression | undefined): boolean {
  return !!e && ts.isCallExpression(e) && ts.isIdentifier(e.expression) && e.expression.text === 'tip'
}

/** A value set by hand: `tip` (from tipNow) or a tipNow(...) call. */
function isTipValue(e: ts.Expression | undefined): boolean {
  if (!e) return false
  if (ts.isIdentifier(e)) return e.text === 'tip'
  return ts.isCallExpression(e) && ts.isIdentifier(e.expression) && e.expression.text === 'tipNow'
}

function behindTipsShown(node: ts.Node): boolean {
  let p: ts.Node = node.parent
  while (ts.isParenthesizedExpression(p)) p = p.parent
  return (
    ts.isBinaryExpression(p) &&
    p.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken &&
    ts.isIdentifier(p.left) &&
    p.left.text === 'tipsShown'
  )
}

/** The bare titles in one file. Host allow list entries it matches go in `used`. */
function findBareTips(file: string, text: string, used: Set<string> = new Set()): string[] {
  const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, file.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const found: string[] = []
  const at = (n: ts.Node, what: string): void => {
    found.push(`${file}:${src.getLineAndCharacterOfPosition(n.getStart(src)).line + 1}: ${what}`)
  }
  const visit = (node: ts.Node): void => {
    if (ts.isJsxAttribute(node) && node.name.getText(src) === 'title') {
      const open = node.parent.parent as ts.JsxOpeningLikeElement
      const tag = open.tagName.getText(src)
      if (/^[a-z]/.test(tag) && !tag.includes('.')) {
        const init = node.initializer
        const ok = !!init && ts.isJsxExpression(init) && isTipCall(init.expression)
        const key = `${file}: <${tag} ${node.getText(src)}>`
        if (!ok && key in ALLOWED_HOST) used.add(key)
        else if (!ok) at(node, `<${tag} ${node.getText(src).slice(0, 60)}> needs tip(...)`)
      }
    } else if ((ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node))) {
      const open = ts.isJsxElement(node) ? node.openingElement : node
      if (open.tagName.getText(src) === 'title' && !behindTipsShown(node)) at(node, 'an SVG <title> needs tipsShown && ...')
    } else if (
      ts.isBinaryExpression(node) &&
      node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
      ts.isPropertyAccessExpression(node.left) &&
      node.left.name.text === 'title' &&
      !isTipValue(node.right)
    ) {
      const key = `${file}: ${node.left.getText(src)}`
      if (!(key in ALLOWED)) at(node, `${node.left.getText(src)} = ... needs a tip from tipNow(), or an allow list entry`)
    } else if (
      ts.isCallExpression(node) &&
      ts.isPropertyAccessExpression(node.expression) &&
      node.expression.name.text === 'setAttribute' &&
      node.arguments[0] &&
      ts.isStringLiteralLike(node.arguments[0]) &&
      node.arguments[0].text === 'title' &&
      !isTipValue(node.arguments[1])
    ) {
      at(node, "setAttribute('title', ...) needs a tip from tipNow()")
    } else if (
      ts.isPropertyAssignment(node) &&
      node.name.getText(src) === 'title' &&
      ts.isObjectLiteralExpression(node.parent) &&
      ts.isPropertyAssignment(node.parent.parent) &&
      node.parent.parent.name.getText(src) === 'attributes' &&
      !isTipValue(node.initializer)
    ) {
      at(node, 'attributes: { title } needs a tip from tipNow()')
    }
    ts.forEachChild(node, visit)
  }
  visit(src)
  return found
}

describe('every hover tip goes through tip()', () => {
  it('the scan tells a wrapped tip from a bare one', () => {
    const bare = (code: string, file = 'x.tsx'): number => findBareTips(file, code).length
    expect(bare('const a = <button title="Open">x</button>')).toBe(1)
    expect(bare('const a = <button title={label}>x</button>')).toBe(1)
    expect(bare('const a = <button title={tip(label)}>x</button>')).toBe(0)
    expect(bare('const a = <Dialog title="Settings" />')).toBe(0)
    expect(bare('const a = <svg><title>Logo</title></svg>')).toBe(1)
    expect(bare('const a = <svg>{tipsShown && <title>Logo</title>}</svg>')).toBe(0)
    expect(bare('el.title = "Open"', 'x.ts')).toBe(1)
    expect(bare('if (tip !== undefined) el.title = tip', 'x.ts')).toBe(0)
    expect(bare('el.setAttribute("title", "Open")', 'x.ts')).toBe(1)
    expect(bare('Decoration.mark({ attributes: { title: name } })', 'x.ts')).toBe(1)
    // The host allow list: that file, that tag, that exact title.
    expect(bare('const a = <div title={tab.title}>x</div>', 'components/TabBar/TabBar.tsx')).toBe(0)
    expect(bare('const a = <div title={tab.title}>x</div>')).toBe(1)
    expect(bare('const a = <span title={tab.title}>x</span>', 'components/TabBar/TabBar.tsx')).toBe(1)
    expect(bare('const a = <div title={tab.name}>x</div>', 'components/TabBar/TabBar.tsx')).toBe(1)
    // A tip with a fallback name is always-on text: allowed only by entry.
    expect(bare('const a = <button title={tip(title) ?? ariaLabel}>x</button>', 'components/TopBar/PageTab.tsx')).toBe(0)
    expect(bare('const a = <button title={tip(title) ?? ariaLabel}>x</button>')).toBe(1)
  })

  it('no bare title in src/renderer, and every allow list entry is still used', () => {
    const found: string[] = []
    const used = new Set<string>()
    for (const path of walk(RENDERER, [])) {
      const rel = relative(RENDERER, path).split(sep).join('/')
      const text = readFileSync(path, 'utf8')
      if (!text.includes('title')) continue
      found.push(...findBareTips(rel, text, used))
      for (const key of Object.keys(ALLOWED)) if (key.startsWith(`${rel}: `) && text.includes(`${key.slice(rel.length + 2)} =`)) used.add(key)
    }
    expect(found, 'hover tips that skip "Show hover tips" (wrap in tip(), see lib/tip.ts)').toEqual([])
    expect([...Object.keys(ALLOWED), ...Object.keys(ALLOWED_HOST)].filter((k) => !used.has(k)), 'allow list entries with nothing left to allow').toEqual([])
  })
})

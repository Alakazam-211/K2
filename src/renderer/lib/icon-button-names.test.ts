// Icon-only buttons need a name a screen reader can read. A ratchet on the
// renderer's source: the number of `<button>`s (and `role="button"`
// elements) that draw only an icon and carry no aria-label or
// aria-labelledby may only go down.
//
// Static, over every non-test .tsx under src/renderer, with TypeScript's
// parser: rendering every surface isn't practical. "Icon only" means the
// children are only SVG, wrapper elements, an <img> without alt, and
// components named *Icon, *Glyph or *Spinner, with no text and no
// expression that could be text. Anything it can't be sure of (a spread
// of props, a child component with another name, `{label}`) isn't counted,
// so the count is a floor.
//
// A title does not count as a name: with "Show hover tips" off it is left
// out (lib/tip.ts). Give the button an aria-label, even when it has a title.
//
// When you name one of these buttons, lower ICON_BUTTONS_WITHOUT_NAME to
// the count this test prints.
//
// The same for switches: a <Toggle> draws no text, so one given a title
// needs an aria-label, aria-labelledby or a visible label (a <label> around
// it, or an id a label can point at). TOGGLES_NAMED_ONLY_BY_TITLE may only
// go down.

import { describe, expect, it } from 'vitest'
import { readFileSync, readdirSync } from 'node:fs'
import { dirname, join, relative, sep } from 'node:path'
import { fileURLToPath } from 'node:url'
import ts from 'typescript'

/** Today's count. It may only go down. */
const ICON_BUTTONS_WITHOUT_NAME = 0

/** Today's count of Toggles whose only name is a title. It may only go down. */
const TOGGLES_NAMED_ONLY_BY_TITLE = 0

const RENDERER = join(dirname(fileURLToPath(import.meta.url)), '..')

function walk(dir: string, out: string[]): string[] {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) {
      if (e.name !== 'node_modules' && e.name !== 'zen-lib' && e.name !== 'public') walk(p, out)
    } else if (e.name.endsWith('.tsx') && !/\.(test|mstest|wktest)\.tsx$/.test(e.name)) out.push(p)
  }
  return out
}

const SVG_TAGS = new Set([
  'svg', 'path', 'circle', 'line', 'rect', 'g', 'polyline', 'polygon', 'ellipse', 'use', 'defs',
  'clipPath', 'mask', 'linearGradient', 'radialGradient', 'stop', 'symbol',
])
const WRAPPERS = new Set(['span', 'div', 'i'])
const ICON_COMPONENT = /(Icon|Glyph|Spinner)$/

type Jsx = ts.JsxElement | ts.JsxSelfClosingElement

function tagOf(node: Jsx): string {
  const open = ts.isJsxElement(node) ? node.openingElement : node
  return open.tagName.getText()
}

function attrsOf(node: Jsx): ts.JsxAttributes {
  return (ts.isJsxElement(node) ? node.openingElement : node).attributes
}

function attr(node: Jsx, name: string): ts.JsxAttribute | undefined {
  return attrsOf(node).properties.find(
    (p): p is ts.JsxAttribute => ts.isJsxAttribute(p) && p.name.getText() === name,
  )
}

function hasSpread(node: Jsx): boolean {
  return attrsOf(node).properties.some((p) => ts.isJsxSpreadAttribute(p))
}

/** A JSX child that draws no text for sure. */
function iconOnlyChild(child: ts.Node): boolean {
  if (ts.isJsxText(child)) return child.getText().trim() === ''
  if (ts.isJsxExpression(child)) return !child.expression || iconOnlyExpr(child.expression)
  if (ts.isJsxElement(child) || ts.isJsxSelfClosingElement(child)) return iconOnlyElement(child)
  if (ts.isJsxFragment(child)) return child.children.every(iconOnlyChild)
  return false
}

function iconOnlyExpr(e: ts.Expression): boolean {
  if (ts.isParenthesizedExpression(e)) return iconOnlyExpr(e.expression)
  if (ts.isConditionalExpression(e)) return iconOnlyExpr(e.whenTrue) && iconOnlyExpr(e.whenFalse)
  if (ts.isBinaryExpression(e) && (e.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken)) return iconOnlyExpr(e.right)
  if (e.kind === ts.SyntaxKind.NullKeyword || e.kind === ts.SyntaxKind.FalseKeyword) return true
  if (ts.isIdentifier(e) && e.text === 'undefined') return true
  if (ts.isJsxElement(e) || ts.isJsxSelfClosingElement(e) || ts.isJsxFragment(e)) return iconOnlyChild(e)
  return false
}

function iconOnlyElement(node: Jsx): boolean {
  const tag = tagOf(node)
  if (tag === 'img') return !attr(node, 'alt')
  const isIcon = SVG_TAGS.has(tag) || ICON_COMPONENT.test(tag.split('.').pop() ?? '')
  if (!isIcon && !WRAPPERS.has(tag)) return false
  if (tag === 'svg' || isIcon) {
    // An SVG with a label of its own names the button.
    if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || attr(node, 'role')) return false
    return true
  }
  if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || hasSpread(node)) return false
  return ts.isJsxElement(node) ? node.children.every(iconOnlyChild) : false
}

function isButton(node: Jsx): boolean {
  if (tagOf(node) === 'button') return true
  const role = attr(node, 'role')?.initializer
  return !!role && ts.isStringLiteral(role) && role.text === 'button'
}

function scan(): string[] {
  const unnamed: string[] = []
  for (const file of walk(RENDERER, [])) {
    const text = readFileSync(file, 'utf8')
    if (!text.includes('<button') && !text.includes('role="button"')) continue
    const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    const rel = relative(RENDERER, file).split(sep).join('/')
    const visit = (node: ts.Node): void => {
      if ((ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) && isButton(node)) {
        const named = attr(node, 'aria-label') || attr(node, 'aria-labelledby') || hasSpread(node)
        const children = ts.isJsxElement(node) ? node.children : ts.factory.createNodeArray<ts.JsxChild>()
        const iconOnly = children.length > 0 && children.every(iconOnlyChild)
        if (!named && iconOnly) {
          unnamed.push(`${rel}:${src.getLineAndCharacterOfPosition(node.getStart()).line + 1}`)
        }
      }
      ts.forEachChild(node, visit)
    }
    visit(src)
  }
  return unnamed
}

/** A <Toggle> with a title and nothing else to name it. A spread or an id
 *  might name it, so they aren't counted (the count is a floor). */
function toggleNamedOnlyByTitle(node: Jsx): boolean {
  if (tagOf(node) !== 'Toggle' || !attr(node, 'title')) return false
  if (attr(node, 'aria-label') || attr(node, 'aria-labelledby') || attr(node, 'id') || hasSpread(node)) return false
  for (let p: ts.Node | undefined = node.parent; p; p = p.parent) {
    if (ts.isJsxElement(p) && tagOf(p) === 'label') return false
  }
  return true
}

function scanToggles(): string[] {
  const found: string[] = []
  for (const file of walk(RENDERER, [])) {
    const text = readFileSync(file, 'utf8')
    if (!text.includes('<Toggle')) continue
    const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
    const rel = relative(RENDERER, file).split(sep).join('/')
    const visit = (node: ts.Node): void => {
      if ((ts.isJsxElement(node) || ts.isJsxSelfClosingElement(node)) && toggleNamedOnlyByTitle(node)) {
        found.push(`${rel}:${src.getLineAndCharacterOfPosition(node.getStart()).line + 1}`)
      }
      ts.forEachChild(node, visit)
    }
    visit(src)
  }
  return found
}

describe('switches given a title have a name besides it', () => {
  it('the scan knows a named and a title-only Toggle apart', () => {
    const check = (code: string): boolean => {
      const src = ts.createSourceFile('x.tsx', code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
      let hit = false
      const visit = (n: ts.Node): void => {
        if ((ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n)) && toggleNamedOnlyByTitle(n)) hit = true
        ts.forEachChild(n, visit)
      }
      visit(src)
      return hit
    }
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" />')).toBe(true)
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" aria-label="Sync" />')).toBe(false)
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" aria-labelledby="sync-label" />')).toBe(false)
    expect(check('const a = <label>Sync <Toggle checked={on} onChange={f} title="Sync" /></label>')).toBe(false)
    expect(check('const a = <Toggle checked={on} onChange={f} aria-label="Sync" />')).toBe(false)
    expect(check('const a = <Toggle checked={on} onChange={f} title="Sync" {...rest} />')).toBe(false)
  })

  it(`no more than ${TOGGLES_NAMED_ONLY_BY_TITLE} Toggles named only by a title, and the count only goes down`, () => {
    const found = scanToggles()
    expect(
      found.length > TOGGLES_NAMED_ONLY_BY_TITLE ? found : [],
      `Toggles with a title but no aria-label, aria-labelledby or label, over the ceiling of ${TOGGLES_NAMED_ONLY_BY_TITLE}`,
    ).toEqual([])
    expect(
      found.length,
      `fewer title-only Toggles than the ceiling: lower TOGGLES_NAMED_ONLY_BY_TITLE to ${found.length}`,
    ).toBe(TOGGLES_NAMED_ONLY_BY_TITLE)
  })
})

describe('icon-only buttons have a name', () => {
  it('the scan knows a named and an unnamed icon button apart', () => {
    const check = (code: string): boolean => {
      const src = ts.createSourceFile('x.tsx', code, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX)
      let hit = false
      const visit = (n: ts.Node): void => {
        if ((ts.isJsxElement(n) || ts.isJsxSelfClosingElement(n)) && isButton(n)) {
          const named = attr(n, 'aria-label') || attr(n, 'aria-labelledby') || hasSpread(n)
          hit = !named && ts.isJsxElement(n) && n.children.length > 0 && n.children.every(iconOnlyChild)
        }
        ts.forEachChild(n, visit)
      }
      visit(src)
      return hit
    }
    expect(check('const a = <button onClick={f}><svg><path d="M0" /></svg></button>')).toBe(true)
    expect(check('const a = <button>{open ? <ChevronIcon /> : <CloseGlyph />}</button>')).toBe(true)
    expect(check('const a = <button aria-label="Close"><svg /></button>')).toBe(false)
    expect(check('const a = <button title={tip("Close")}><svg /></button>')).toBe(true)
    expect(check('const a = <button>Close</button>')).toBe(false)
    expect(check('const a = <button><svg />{label}</button>')).toBe(false)
    expect(check('const a = <button {...props}><svg /></button>')).toBe(false)
    expect(check('const a = <div role="button"><XIcon /></div>')).toBe(true)
  })

  it(`no more than ${ICON_BUTTONS_WITHOUT_NAME} icon-only buttons without a name, and the count only goes down`, () => {
    const unnamed = scan()
    // Over the ceiling: list them all, so the new one is easy to find.
    expect(
      unnamed.length > ICON_BUTTONS_WITHOUT_NAME ? unnamed : [],
      `icon-only buttons without aria-label, over the ceiling of ${ICON_BUTTONS_WITHOUT_NAME}`,
    ).toEqual([])
    expect(
      unnamed.length,
      `fewer icon-only buttons without a name than the ceiling: lower ICON_BUTTONS_WITHOUT_NAME to ${unnamed.length}`,
    ).toBe(ICON_BUTTONS_WITHOUT_NAME)
  })
})
